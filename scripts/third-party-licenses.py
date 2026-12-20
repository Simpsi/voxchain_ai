#!/usr/bin/env python3
"""Regenerates the third-party licence notices in packaging/Lizenzen/ (they go into the release ZIP).

    python3 scripts/third-party-licenses.py

Run it after every dependency change (Cargo.lock) and commit the result; CI fails when the
files are out of date. Needs cargo and the downloaded crate sources (any cargo build/metadata
call fetches them).

Which crates: everything that is compiled into the Windows DLL, i.e. the normal dependencies
of the plugin for x86_64-pc-windows-gnu without build scripts, proc macros and dev-dependencies
(`cargo tree -e normal,no-proc-macro`). Writes:

    Drittanbieter.txt        crate, version, licence and source of every crate, plus the
                             MPL-2.0 source notice
    Lizenztexte.txt          the licence and copyright texts of these crates, each text once
    egui-Schrift-*.txt       licences of the fonts egui embeds (copied from epaint_default_fonts)
"""

import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "packaging", "Lizenzen")
TARGET = "x86_64-pc-windows-gnu"

# For "A OR B" the first licence of this list that is offered is used
PREFERRED = ["MIT", "Apache-2.0", "Zlib", "ISC", "BSD-3-Clause", "BSD-2-Clause", "0BSD", "Unlicense", "BSL-1.0"]

# Recognises licence texts by content (for files without a telling name)
MARKERS = {
    "MIT": "permission is hereby granted, free of charge",
    "Apache-2.0": "apache license",
    "ISC": "permission to use, copy, modify, and/or distribute this software",
    "BSD-3-Clause": "redistribution and use in source and binary forms",
    "BSD-2-Clause": "redistribution and use in source and binary forms",
    "0BSD": "permission to use, copy, modify, and/or distribute this software",
    "Zlib": "this software is provided 'as-is'",
    "BSL-1.0": "boost software license",
    "MPL-2.0": "mozilla public license",
    "CDLA-Permissive-2.0": "community data license agreement",
    "Unicode-3.0": "unicode",
    "Unlicense": "this is free and unencumbered software",
}

MIT_TEXT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software
and associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute,
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT
OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
"""

# Licence texts without a copyright line: a crate without its own file may use another crate's copy
REUSABLE = {"Apache-2.0", "MPL-2.0", "BSL-1.0", "CDLA-Permissive-2.0", "Unicode-3.0"}

# Licences of the egui fonts, written as separate files (see FONT_FILES)
FONT_LICENCES = {"OFL-1.1", "Ubuntu-font-1.0"}

# Fonts egui embeds (default_fonts + monochrome_emoji_fonts): licence file -> output name
FONT_FILES = [
    ("UFL.txt", "egui-Schrift-Ubuntu-Light-UFL.txt"),
    ("OFL.txt", "egui-Schrift-NotoEmoji-OFL.txt"),
    ("Hack-Regular.txt", "egui-Schrift-Hack.txt"),
    ("emoji-icon-font-mit-license.txt", "egui-Schrift-emoji-icon-font-MIT.txt"),
    ("egui-icons.txt", "egui-Schrift-egui-icons.txt"),
]


def cargo(*args):
    return subprocess.run(["cargo", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read()


def normalize(text):
    lines = [l.rstrip() for l in text.replace("\r\n", "\n").strip("\n").split("\n")]
    out = []
    for l in lines:
        if l or (out and out[-1]):
            out.append(l)
    return "\n".join(out) + "\n"


def chosen_licences(expr):
    """Licences that apply when the crate is used under the preferred choice of `expr`."""
    expr = expr.replace("/", " OR ")
    result = []
    for term in re.split(r"\s+AND\s+", expr):
        options = [o.strip(" ()") for o in re.split(r"\s+OR\s+", term.strip(" ()"))]
        best = next((p for p in PREFERRED if p in options), options[0])
        result.append(best)
    return result


def licence_files(crate_dir):
    return sorted(
        f
        for f in os.listdir(crate_dir)
        if re.match(r"(?i)^(licen[cs]e|copying|notice|unlicense|copyright)", f)
        and os.path.isfile(os.path.join(crate_dir, f))
    )


def files_for(lic, crate_dir, files):
    """Files of the crate that hold the text of licence `lic`."""
    key = {"Apache-2.0": "apache", "BSD-3-Clause": "bsd", "BSD-2-Clause": "bsd", "Unicode-3.0": "unicode"}.get(
        lic, lic.lower().split("-")[0]
    )
    named = [f for f in files if key in f.lower()]
    if named:
        return named
    # a single LICENSE/COPYING file: take it if its content is this licence
    generic = [f for f in files if not re.search(r"(?i)mit|apache|zlib|bsd|isc|unicode|gpl|boring|other|third|libm", f)]
    marker = MARKERS.get(lic)
    return [f for f in generic if marker and marker in read(os.path.join(crate_dir, f)).lower()]


def main():
    meta = json.loads(cargo("metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET))
    packages = {(p["name"], p["version"]): p for p in meta["packages"]}
    tree = cargo("tree", "--locked", "-e", "normal,no-proc-macro", "--target", TARGET, "--prefix", "none", "-f", "{p}")
    crates = set()
    for line in tree.splitlines():
        m = re.match(r"^(\S+) v([^\s(]+)", line)
        if m and m.group(1) != "voxchain":
            crates.add((m.group(1), m.group(2)))
    crates = sorted(crates)

    # Some crates ship no licence file. Their text comes from a crate of the same repository
    # (e.g. nice-plug-core from nice-plug), else from the standard text of the licence.
    standard = {}
    same_repo = {}
    for name, version in crates:
        p = packages[(name, version)]
        d = os.path.dirname(p["manifest_path"])
        for lic in chosen_licences(p["license"] or ""):
            f = files_for(lic, d, licence_files(d))
            if f:
                same_repo.setdefault((p.get("repository"), lic), [read(os.path.join(d, x)) for x in f])
            if len(f) == 1 and lic in REUSABLE:
                standard.setdefault(lic, read(os.path.join(d, f[0])))

    groups = {}  # normalized text -> (licence, [crate labels])
    table = []
    mpl = []
    for name, version in crates:
        p = packages[(name, version)]
        d = os.path.dirname(p["manifest_path"])
        expr = p["license"] or "?"
        repo = p.get("repository") or p.get("homepage") or f"https://crates.io/crates/{name}"
        table.append((name, version, expr, repo))
        files = licence_files(d)
        label = f"{name} {version}"
        if name == "ring":
            # Apache-2.0 AND ISC, spread over several files: take all of them
            for f in files:
                groups.setdefault(normalize(read(os.path.join(d, f))), (expr, []))[1].append(label)
            continue
        for lic in chosen_licences(expr):
            if lic in FONT_LICENCES:
                continue  # the font licences of epaint_default_fonts: egui-Schrift-*.txt
            if lic == "MPL-2.0":
                mpl.append((name, version, repo))
            found = files_for(lic, d, files)
            if found:
                texts = [read(os.path.join(d, f)) for f in found]
            elif (p.get("repository"), lic) in same_repo:
                texts = same_repo[(p.get("repository"), lic)]
            elif lic == "MIT":
                authors = ", ".join(re.sub(r"\s*<[^>]*>", "", a) for a in p.get("authors") or []) or f"the {name} authors"
                texts = [f"Copyright (c) {authors}\n\n" + MIT_TEXT]
            elif lic in standard:
                texts = [standard[lic]]
            else:
                sys.exit(f"no licence text for {label} ({lic}) - add it by hand to this script")
            # NOTICE files must travel with Apache-2.0 code
            if lic == "Apache-2.0":
                texts += [read(os.path.join(d, f)) for f in files if f.lower().startswith("notice")]
            for t in texts:
                key = normalize(t)
                groups.setdefault(key, (lic, []))[1].append(label)

    os.makedirs(OUT, exist_ok=True)
    w = max(len(n) for n, *_ in table)
    lines = [
        "DRITTANBIETER-SOFTWARE IN VOXCHAIN AI",
        "=====================================",
        "",
        "VoxChain AI enthält die folgenden Open-Source-Bibliotheken (Rust-Crates). Jede steht unter",
        "der genannten Lizenz. „A OR B“ heißt: wahlweise A oder B (VoxChain nutzt die erste Lizenz",
        "aus MIT, Apache-2.0, Zlib, ISC, BSD, Unlicense, die angeboten wird); „A AND B“: beide gelten.",
        "",
        "Die vollständigen Lizenz- und Copyright-Texte stehen in Lizenztexte.txt. Die Lizenzen der",
        "Schriften, die die Oberflächen-Bibliothek egui mitbringt (Ubuntu Light, Noto Emoji, Hack,",
        "emoji-icon-font), stehen in den Dateien egui-Schrift-*.txt.",
        "",
    ]
    for name, version, repo in mpl:
        lines += [
            f"Mozilla Public License 2.0: {name} {version} steht unter der MPL-2.0 (Text in",
            "Lizenztexte.txt). Den Quellcode dieser Bibliothek gibt es unter",
            f"  {repo}",
            f"  https://crates.io/crates/{name}/{version}",
            "",
        ]
    lines += [
        f"Erzeugt mit scripts/third-party-licenses.py aus Cargo.lock (Windows-Build, {TARGET}).",
        "",
        f"{'Crate':<{w}}  {'Version':<10}  Lizenz",
        f"{'':<{w}}  {'':<10}  Quelle",
        "-" * 100,
    ]
    for name, version, expr, repo in table:
        lines.append(f"{name:<{w}}  {version:<10}  {expr}")
        lines.append(f"{'':<{w}}  {'':<10}  {repo}")
    write("Drittanbieter.txt", "\n".join(lines) + "\n")

    texts = [
        "LIZENZTEXTE DER DRITTANBIETER-BIBLIOTHEKEN",
        "==========================================",
        "",
        "Zu jeder Bibliothek aus Drittanbieter.txt der Text ihrer Lizenz, so wie er dem Quellcode",
        "beiliegt. Gleiche Texte stehen nur einmal da, mit allen Bibliotheken, für die sie gelten.",
        "",
    ]
    for key, (lic, labels) in sorted(groups.items(), key=lambda kv: (kv[1][0], kv[1][1][0], kv[0])):
        texts += ["", "=" * 100, f"{lic}: " + ", ".join(labels), "=" * 100, "", key]
    write("Lizenztexte.txt", "\n".join(texts))

    fonts = next(
        os.path.dirname(packages[c]["manifest_path"]) for c in packages if c[0] == "epaint_default_fonts" and c in crates
    )
    for src, dst in FONT_FILES:
        write(dst, normalize(read(os.path.join(fonts, "fonts", src))))
    print(f"{len(table)} Crates, {len(groups)} Lizenztexte -> {os.path.relpath(OUT, ROOT)}")


def write(name, text):
    with open(os.path.join(OUT, name), "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


if __name__ == "__main__":
    main()
