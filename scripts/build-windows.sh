#!/usr/bin/env bash
# Cross-compiles the Windows VST3 on Linux and packs the release ZIP.
#
# Needs: Rust 1.97.0 (what releases and CI use) with rustup component rust-src, mingw-w64
#        (x86_64-w64-mingw32-gcc, -objcopy, -objdump), zip, git.
#
# Writes to dist/:
#   VoxChain-AI-<ver>-Windows.zip          the release (plugin, LIESMICH, licences)
#   VoxChain-AI-<ver>-Windows.zip.sha256   its checksum
#   VoxChain-AI-<ver>-Windows.dbg          debug info of exactly this DLL (not in the ZIP):
#       turns a crash address into file and line, e.g.
#       x86_64-w64-mingw32-addr2line -f -C -i -e dist/VoxChain-AI-1.3-Windows.dbg 0x<ImageBase + Offset>
#       (ImageBase: x86_64-w64-mingw32-objdump -p on the DLL; the offset comes from the crash log)
#
# How std gets into the DLL (VOXCHAIN_STD):
#   build-std (default)  std is compiled from rust-src with -Zbuild-std. That is a nightly feature,
#                        so RUSTC_BOOTSTRAP=1 unlocks it on the pinned stable compiler.
#   prebuilt             the std that `rustup target add x86_64-pc-windows-gnu` installs; plain
#                        stable, no RUSTC_BOOTSTRAP.
# Why build-std: the 1.1 build introduced it with the note "so the DLL only imports Windows system
# libraries (no libgcc/libwinpthread)". In the environment where the releases are built the
# prebuilt Windows std cannot be installed (static.rust-lang.org is blocked there), so build-std is
# the variant that is verified to work: the 1.3 DLL imports only system DLLs. The prebuilt variant
# could not be tried there. Both link with the same mingw-w64 libraries (rustc links libgcc_eh and
# libpthread statically into a cdylib either way), so it should give the same imports; CI builds it
# as an extra, non-blocking job to find out. Whatever the variant, scripts/check-dll.sh below stops
# the build if the DLL needs a MinGW runtime DLL or misses a VST3 export.
set -euo pipefail
cd "$(dirname "$0")/.."

RUST_RELEASE=1.97.0
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2 | sed 's/\.0$//')
NAME="VoxChain AI ${VERSION}"
BASE="VoxChain-AI-${VERSION}-Windows"
OUT=dist
TARGET=x86_64-pc-windows-gnu
TARGET_DIR=${CARGO_TARGET_DIR:-target}
STD=${VOXCHAIN_STD:-build-std}

if ! rustc --version | grep -q "^rustc ${RUST_RELEASE} "; then
    echo "Hinweis: $(rustc --version) – Releases werden mit Rust ${RUST_RELEASE} gebaut." >&2
fi

export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
export CXX_x86_64_pc_windows_gnu=x86_64-w64-mingw32-g++
export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar

# Reproducible DLL: no build-machine paths in panic messages and debug info (cargo registry, rustc
# sources, this folder), no link timestamp in the PE header
CARGO_HOME_DIR=${CARGO_HOME:-$HOME/.cargo}
SYSROOT=$(rustc --print sysroot)
RUSTC_COMMIT=$(rustc -vV | sed -n 's/^commit-hash: //p')
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="\
--remap-path-prefix=${CARGO_HOME_DIR}=/cargo \
--remap-path-prefix=${SYSROOT}/lib/rustlib/src/rust=/rustc/${RUSTC_COMMIT} \
--remap-path-prefix=${PWD}=/voxchain \
-C link-arg=-Wl,--no-insert-timestamp"

# profile "dist" = release + line tables (for the .dbg file), see Cargo.toml
case "$STD" in
    build-std)
        export RUSTC_BOOTSTRAP=1
        cargo build --locked --profile dist --lib --target "$TARGET" -Zbuild-std=std,panic_unwind
        ;;
    prebuilt)
        cargo build --locked --profile dist --lib --target "$TARGET"
        ;;
    *)
        echo "VOXCHAIN_STD muss build-std oder prebuilt sein" >&2
        exit 1
        ;;
esac

DLL="$TARGET_DIR/$TARGET/dist/voxchain.dll"
PKG="$OUT/pkg/$NAME"
PLUGIN="$PKG/VoxChain AI.vst3/Contents/x86_64-win/VoxChain AI.vst3"
rm -rf "$PKG"
mkdir -p "$(dirname "$PLUGIN")" "$PKG/Lizenzen"

# time of the last commit: PE header timestamp (objcopy writes the current time otherwise) and
# file times in the ZIP
EPOCH=$(git log -1 --format=%ct 2>/dev/null || echo 315532800)
export SOURCE_DATE_EPOCH=$EPOCH

# debug info into its own file, the shipped DLL is stripped
x86_64-w64-mingw32-objcopy --only-keep-debug "$DLL" "$OUT/$BASE.dbg"
x86_64-w64-mingw32-objcopy --strip-all "$DLL" "$PLUGIN"
scripts/check-dll.sh "$PLUGIN"

# Windows line endings for Notepad
for f in assets/OFL-ChakraPetch.txt assets/OFL-VT323.txt packaging/Lizenzen/*.txt; do
    sed 's/$/\r/' "$f" > "$PKG/Lizenzen/$(basename "$f")"
done
sed 's/$/\r/' packaging/LIESMICH.txt > "$PKG/LIESMICH.txt"

# Deterministic ZIP: fixed order, permissions and timestamps (time of the last commit), no
# directory entries and no extra attributes, so the same sources give the same ZIP
find "$PKG" -type d -exec chmod 755 {} +
find "$PKG" -type f -exec chmod 644 {} +
find "$PKG" -exec touch -h -d "@$EPOCH" {} +
ZIP="$OUT/$BASE.zip"
rm -f "$ZIP" "$ZIP.sha256"
(cd "$OUT/pkg" && find "$NAME" -type f | LC_ALL=C sort | TZ=UTC zip -X -D -q "../$BASE.zip" -@)
(cd "$OUT" && sha256sum "$BASE.zip" > "$BASE.zip.sha256")
echo "fertig: $ZIP"
cat "$ZIP.sha256"
