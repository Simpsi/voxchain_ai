<div align="center">

# VoxChain AI

**Eine komplette Vocal-Chain in einem Plugin. Du sagst, wie es klingen soll, Claude stellt sie ein.**

[![Version](https://img.shields.io/badge/Version-1.8.3-FF8A3D?style=flat-square&labelColor=2E1D66)](CHANGELOG.md)
[![CI](https://img.shields.io/github/actions/workflow/status/Simpsi/voxchain_ai/ci.yml?branch=main&style=flat-square&labelColor=2E1D66&label=Tests)](https://github.com/Simpsi/voxchain_ai/actions/workflows/ci.yml)
![Rust](https://img.shields.io/badge/Rust-BCCAA2?style=flat-square&labelColor=2E1D66&logo=rust&logoColor=BCCAA2)
![Claude API](https://img.shields.io/badge/KI-Claude_API-BCCAA2?style=flat-square&labelColor=2E1D66)
![VST3](https://img.shields.io/badge/VST3-Windows_10_%7C_11-BCCAA2?style=flat-square&labelColor=2E1D66)

![VoxChain AI mit laufendem Spektrum von Stimme und Beat](docs/screenshot.png)

**[⬇ Download für Windows](release/VoxChain-AI-1.8.3-Windows.zip)** · [Anleitung](docs/ANLEITUNG.md) · [Entwicklung](docs/ENTWICKLUNG.md) · [Patchnotes](CHANGELOG.md)

</div>

> **In short:** VoxChain AI is a VST3 vocal effects rack for FL Studio, written in Rust. You describe a sound in plain language, and Claude returns a validated, structured chain that sets every module. All audio processing runs locally in real time.

## Was ist VoxChain AI?

Vocals mischt man normalerweise mit rund zehn einzelnen Plugins, und jedes davon muss man verstehen. VoxChain packt sie in **ein** Rack, fertig verkabelt in der richtigen Reihenfolge.

Du schreibst *„melodische Digicore-Chain, mehr Air, weniger Zischen“*, und Claude stellt alle Module passend ein. Hört VoxChain deinen Beat mit, stimmt die KI Pegel, Präsenz und Tonart auf den Song ab.

## Highlights

- **KI-Chains in normaler Sprache**, mit eigenem Claude-Abo (Copy & Paste) oder direkt über die API
- **13 Module** von Echtzeit-Autotune bis Hall, dazu 12 kreative Effekte und 4 Slots für eigene VST3-Plugins
- **Hört auf den Song:** erkennt Tonart, Pegel und Frequenzbalance von Stimme und Beat
- **Hilft auch ohne KI:** Tipps zur Aufnahme mit Klick zum Beheben und ein Mikro-Profil, das Mikro und Raum ausgleicht
- **33 Presets** für Leads und Ad-libs, eigene Presets und A/B-Vergleich

## So arbeitet die KI

```mermaid
flowchart LR
    U(["„mehr Air, weniger Zischen“"]) --> P["Prompt<br/>Wunsch + aktuelle Chain<br/>+ Messwerte von Stimme und Beat"]
    P --> C{{Claude}}
    C -->|strukturierte Antwort| V["Prüfung<br/>Schema, Wertebereiche,<br/>vorhandene Plugins"]
    V --> R["Rack stellt sich ein"]
    R -.->|nachschärfen| U
```

- **Messwerte statt Audio:** Claude bekommt Zahlen wie Lautstärke, Frequenzbalance, Stimmlage und Tonart. Die Aufnahme selbst verlässt den Rechner nicht.
- **Feste Struktur:** Im API-Modus antwortet Claude über ein striktes JSON-Schema statt mit Fließtext.
- **Der KI wird nicht blind vertraut:** Jeder Wert wird auf seinen erlaubten Bereich begrenzt, und Plugins, die der Nutzer nicht hat, fliegen raus.
- **Web-Recherche auf Wunsch:** Bei unbekannten Artists darf Claude kurz nachschlagen.
- **API-Key:** liegt nur lokal, unter Windows verschlüsselt, und nie im FL-Projekt.

## Technik im Überblick

| Bereich | Umsetzung |
|---|---|
| **Echtzeit-Audio** | Rust, keine Speicher-Allokation im Audio-Thread, alle Module zusammen ca. 2,5 % eines CPU-Kerns ([Messung](docs/ENTWICKLUNG.md#performance)) |
| **Autotune** | eigene Tonhöhen-Erkennung (YIN), Korrektur per Varispeed, Pitch und Formant per PSOLA |
| **Oberfläche** | eigenes Design mit egui, skalierbar von 70 bis 150 % |
| **VST3-Hosting** | lädt fremde Plugins direkt ins Rack |
| **Qualität** | über 230 automatische Tests, darunter ein echter VST3-Ladetest und alte Projektdateien |
| **CI** | GitHub Actions testet jeden Push und baut die Windows-Version |

<details>
<summary><b>Alle Module</b></summary>
<br>

| Modul | Was es macht |
|---|---|
| **Gate** | macht Rauschen zwischen den Phrasen leiser · **De-Breath** für Atmer |
| **Tune** | Echtzeit-Autotune nach dem Vorbild von Auto-Tune Pro: Key, Scale, Speed bis zum harten Robo-Snap · **Humanize** und **Flex** für natürliche lange Töne und Slides · **Pitch** ±12 Halbtöne · **Formant** ±5 |
| **EQ** | Low-Cut (12/24 dB), Mud-Cut, Mitten-Band, High-Cut · **Analog**: Obertöne auf Anhebungen |
| **De-Esser** | zähmt S- und Zischlaute · **Folgt Stimme**: gleich stark bei leisen und lauten Stellen |
| **Comp 1 · FET** | schnell, fängt Spitzen ab |
| **Comp 2 · Opto** | weich, macht die Lautstärke gleichmäßig |
| **Sättigung** | Warm, Tape, Crunch, Fuzz oder Bitcrush, parallel mischbar |
| **Tone & Air** | Bauch, Präsenz und Glanz · **Analog**: Obertöne wie ein analoger EQ · **Smooth** zähmt schrille Frequenzen |
| **Double** | breite, leicht verstimmte Doppelung |
| **Effekt** | zwei Plätze, zwölf Effekte: Chorus, Flanger, Phaser, Wobble, Auto-Pan, Tremolo, Stutter, Filter-Sweep, Telefon, Robot, OTT, Tape-Stop |
| **Delay** | tempo-synchron, Ping-Pong, weicht dem Gesang aus · Reverse und Throw |
| **Hall** | großer, weicher Raum mit Pre-Delay, duckt unter der Stimme weg · Throw |
| **Limiter** | Sicherheitsnetz am Ende (True Peak) |
| **4 Plugin-Slots** | deine eigenen VST3-Plugins direkt im Rack (Pre, Mid oder Post) |

</details>

<details>
<summary><b>Signalfluss</b></summary>
<br>

```mermaid
flowchart TD
    IN([Vocal-Spur]) --> MIC["Mikro-Profil → Input"] --> PRE[[Slot Pre]]
    PRE --> A["Gate → Tune → EQ → De-Esser"]
    A --> B["Auto-Level → Comp 1 · FET → Comp 2 · Opto → Sättigung → Tone & Air → Smooth"]
    B --> MID[[Slot Mid]]
    MID --> C["Stack + Double → Effekte → Delay + Hall"]
    C --> POST[[Slot Post]]
    POST --> LIM[Limiter] --> OUT([Mixer])
    BEAT([Beat über Sidechain]) -.-> AN["Analyse · Spektrum · Meter"]
```

Die Stimme läuft bis zum Mid-Slot mono, ab Stack, Double, Delay und Hall stereo.

</details>

## Installation

> Voraussetzung: Windows 10/11 (64 Bit) und FL Studio 21 oder neuer.

1. **[VoxChain-AI-1.8.3-Windows.zip](release/VoxChain-AI-1.8.3-Windows.zip)** herunterladen und entpacken.
   Blockiert Windows die Datei: Rechtsklick auf die ZIP → *Eigenschaften* → unten *Zulassen* → *OK*.
2. Den Ordner **`VoxChain AI.vst3`** komplett nach `C:\Program Files\Common Files\VST3\` kopieren. Eine ältere Version einfach überschreiben, Projekte und Presets bleiben erhalten.
3. In FL Studio: *Options* → *Manage plugins* → *Find installed plugins*.
4. **VoxChain AI** liegt danach unter *Effects*. Auf einen freien Insert-Slot deiner Vocal-Spur im Mixer ziehen.

**Loslegen:** Preset wählen oder in die grüne Zeile schreiben, wie es klingen soll. Alles Weitere steht in der [Anleitung](docs/ANLEITUNG.md), die Kurzfassung im Plugin hinter dem **?**-Knopf.

## Wie das Projekt entstanden ist

VoxChain ist ein privates Projekt: Ich mache eigene Musik in FL Studio und wollte ein Plugin, das die ganze Vocal-Chain abdeckt.

Umgesetzt ist es mit **Claude Code** als Coding-Agent. Von mir kommen Idee, Anforderungen, Design-Entscheidungen und das Testen in FL Studio, den Rust-Code hat größtenteils Claude geschrieben. Tests und CI sichern ab, dass neue Versionen alte Projekte nicht kaputt machen.

## Status

- Läuft in FL Studio 21 unter Windows. Andere DAWs sind nicht getestet.
- Das Plugin ist nicht digital signiert, Windows kann beim Herunterladen warnen.
- Parameter von Plugins in den Slots lassen sich nicht in FL automatisieren. Stürzt ein geladenes Plugin ab, reißt es FL mit, wie in jedem Host.

## Lizenz und Credits

VoxChain AI © 2026 Simpsi. Alle Rechte vorbehalten: Der Code ist zum Anschauen da, eine Open-Source-Lizenz gibt es nicht.

<details>
<summary><b>Verwendete Bibliotheken und Schriften</b></summary>
<br>

- Gebaut mit [nice-plug](https://crates.io/crates/nice-plug) (Plugin-Framework, mit einem kleinen Fix für den VST3-Sidechain in [`vendor/nice-plug`](vendor/nice-plug/VOXCHAIN-PATCH.md)), [egui](https://github.com/emilk/egui) (Oberfläche), [realfft](https://crates.io/crates/realfft), [vst3](https://crates.io/crates/vst3), [ureq](https://crates.io/crates/ureq), [serde](https://serde.rs) und weiteren Open-Source-Bibliotheken.
- Schriften **Chakra Petch** (The Chakra Petch Project Authors) und **VT323** (The VT323 Project Authors), SIL Open Font License 1.1 ([`assets/OFL-ChakraPetch.txt`](assets/OFL-ChakraPetch.txt), [`assets/OFL-VT323.txt`](assets/OFL-VT323.txt)).
- Die Bibliotheken stehen unter MIT, Apache-2.0, ISC, BSD-3-Clause, BSL-1.0, Zlib, Unicode-3.0, CDLA-Permissive-2.0 und MPL-2.0 (option-ext); egui bringt die Schriften Ubuntu Light, Noto Emoji und Hack mit. Liste und Lizenztexte: [`packaging/Lizenzen/`](packaging/Lizenzen/Drittanbieter.txt), in der ZIP unter `Lizenzen/`.
- Die KI-Funktionen nutzen **Claude** von Anthropic.

</details>
