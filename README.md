<div align="center">

# VOXCHAIN AI

**Das KI-Vocal-Rack für FL Studio**

Eine komplette Vocal-Chain in einem Plugin – und Claude stellt sie für dich ein.

![Version](https://img.shields.io/badge/Version-1.1-d6dbe2?style=for-the-badge&labelColor=0b0c0f)
![VST3](https://img.shields.io/badge/VST3-Effekt-d6dbe2?style=for-the-badge&labelColor=0b0c0f)
![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-d6dbe2?style=for-the-badge&labelColor=0b0c0f)
![FL Studio](https://img.shields.io/badge/FL%20Studio-21-d6dbe2?style=for-the-badge&labelColor=0b0c0f)
![Rust](https://img.shields.io/badge/Rust-d6dbe2?style=for-the-badge&labelColor=0b0c0f&logo=rust&logoColor=d6dbe2)

![VoxChain AI](docs/screenshot.png)

**[⬇ Download für Windows](release/VoxChain-AI-1.1-Windows.zip)** · [Installation](#installation) · [Schnellstart](#schnellstart) · [Selbst bauen](#selbst-bauen)

</div>

---

## Was ist VoxChain AI?

VoxChain AI ersetzt die typische Vocal-Kette aus zehn einzelnen Plugins durch **ein** Rack: Gate, Autotune, EQ, De-Esser, zwei Kompressoren, Sättigung, Tone & Air, Double, Delay, Hall und Limiter, fertig verkabelt in der richtigen Reihenfolge.

Du beschreibst, wie es klingen soll – *„bau mir eine Lucy-Bedroque-Chain“*, *„mehr Hall“*, *„weniger Zischen“* – und Claude stellt alle Module passend ein. Hört VoxChain deinen Beat über den Sidechain mit, stimmt die KI Pegel, Präsenz und Tonart direkt auf den Song ab.

## Features

| Modul | Was es macht |
|---|---|
| **Gate** | macht Rauschen und Atmer zwischen den Phrasen leiser |
| **Tune** | Echtzeit-Autotune mit Key, Scale und Retune-Speed bis zum harten Robo-Snap · **Pitch** ±12 Halbtöne · **Formant** ±5 |
| **EQ** | Low-Cut (12/24 dB), Mud-Cut, Mitten-Band, High-Cut |
| **De-Esser** | zähmt S- und Zischlaute |
| **Comp 1 · FET** | schnell, fängt Spitzen ab |
| **Comp 2 · Opto** | weich, macht die Lautstärke gleichmäßig |
| **Sättigung** | Warm, Tape oder Crunch, parallel mischbar |
| **Tone & Air** | Bauch, Präsenz und Glanz |
| **Double** | breite, leicht verstimmte Doppelung |
| **Delay** | tempo-synchron, Ping-Pong, weicht dem Gesang aus |
| **Hall** | großer, weicher Raum mit Pre-Delay, duckt unter der Stimme weg |
| **Limiter** | Sicherheitsnetz am Ende |
| **4 Plugin-Slots** | deine eigenen VST3-Plugins direkt im Rack (Pre, Mid oder Post) |

Dazu kommen:

- **KI-Chains mit Claude** – mit deinem Claude-Abo (Copy & Paste) oder automatisch über die API
- **Beat-Analyse** über den Sidechain: Tonart, Pegel, Frequenzbalance, „Stimme über Beat“
- **Live-Spektrum** deiner Stimme gegen den Beat
- **Eigene Presets** (auf Wunsch samt Slot-Plugins) und **A/B-Vergleich**
- **Stimmprofil**: Die KI merkt sich Stimmlage und Klang deiner Stimme für alle Projekte
- **Artist-Presets** zu Lucy Bedroque (*Fête de la Vanille*) und che
- Chrome-/Cybersigilism-Oberfläche, skalierbar von 70 bis 150 %

## Installation

> Voraussetzung: Windows 10/11 (64 Bit) und FL Studio 21 oder neuer.

1. **[VoxChain-AI-1.1-Windows.zip](release/VoxChain-AI-1.1-Windows.zip)** herunterladen und entpacken.
   Blockiert Windows die Datei: Rechtsklick auf die ZIP → *Eigenschaften* → unten *Zulassen* → *OK*.
2. Den Ordner **`VoxChain AI.vst3`** komplett nach `C:\Program Files\Common Files\VST3\` kopieren.
3. In FL Studio: *Options* → *Manage plugins* → *Find installed plugins*.
4. **VoxChain AI** liegt danach unter *Effects*. Auf einen freien Insert-Slot deiner Vocal-Spur im Mixer ziehen.

Die ausführliche Anleitung liegt als `LIESMICH.txt` in der ZIP, die Kurzfassung steckt im Plugin hinter dem **?**-Knopf.

## Schnellstart

1. VoxChain auf die Vocal-Spur legen.
2. Oben ein **Preset** wählen *oder* links beschreiben, wie es klingen soll.
3. Mit kurzen Sätzen oder den Chips nachschärfen (*„mehr Hall“*, *„wärmer“*). **⟲** nimmt die letzte Änderung zurück, **A/B** vergleicht zwei Versionen.

## Die KI: Abo oder API

|  | Claude-App (Abo) | API |
|---|---|---|
| **Ablauf** | *Prompt kopieren* → in Claude einfügen → Antwort kopieren → *Chain einfügen* | *Chain bauen* – läuft direkt im Plugin |
| **Kosten** | über dein Claude-Abo | getrennt abgerechnet, meist ein paar Cent pro Chain |
| **Braucht** | nichts weiter | einen API-Key von [platform.claude.com](https://platform.claude.com) (⚙ → *API-Key*) |

Im API-Modus wählst du unter ⚙ das Modell (Sonnet 5.5, Opus 5.5 oder Haiku 5.5) und ob Claude bei Artist-Wünschen kurz im Web recherchieren darf. Der API-Key liegt nur lokal auf deinem PC, nicht im FL-Projekt.

<details>
<summary><b>Einstellungen ansehen</b></summary>
<br>
<img src="docs/settings.png" width="420" alt="Einstellungen">
</details>

## Beat verbinden (Sidechain)

Damit VoxChain deinen Beat hört, einmal pro Projekt:

1. Beat und Vocals auf eigene Mixer-Tracks, VoxChain sitzt auf dem Vocal-Track.
2. Vocal-Track im Mixer anklicken.
3. Auf dem Beat-Track den Routing-Pfeil rechtsklicken → **Sidechain to this track**. Der Beat läuft normal weiter auf den Master.
4. In FLs Plugin-Fenster oben links aufs Zahnrad (nicht das ⚙ von VoxChain) → *Processing* → *Connections* → bei **Beat (Sidechain)** die **1** wählen.
5. Play drücken: Die **BEAT**-Anzeige oben im Plugin muss sich bewegen.

Danach **Analysieren** drücken und den Song abspielen (bis 30 s). Mit dem Ergebnis kannst du:

- **Tonart übernehmen** – Tune auf die Tonart des Beats stellen
- **Pegel an Beat** – die Stimme ca. 4 dB über den Beat setzen (1–4 kHz)
- **Auto-Gain** – den Input auf etwa −18 dBFS bringen
- **An Beat anpassen** – die KI stimmt Pegel, Präsenz, Tonart und Raum auf den Song ab
- **Stimmprofil speichern** – die KI kennt deine Stimme dann auch in neuen Projekten

Das **Spektrum** links unten läuft immer mit: weiß deine Stimme nach VoxChain, blau der Beat. Die Zahl daneben zeigt, wie weit die Stimme im Präsenzbereich über dem Beat liegt.

## Presets

![Preset-Menü](docs/presets.png)

- **Werks-Presets** nach Sound: Clean Pop Lead, Trap Hard-Tune, Dreamy Melodic, Rage Distorted, Smooth R&B, Ad-Libs Wide, Pitched-Up Digicore, Lo-Fi Telefon, Rap Dry & Upfront
- **Lucy Bedroque · Fête de la Vanille**: der EP-Sound plus ein Preset pro Song
- **che**: MARCELINE, BA$$, Tell U Sum
- **Meine Presets**: *+ Aktuelle speichern…* legt die aktuelle Chain ab, auf Wunsch mit den Plugins in den Slots (🔌). Die Dateien liegen in `%APPDATA%\VoxChain\Presets` und lassen sich weitergeben.

> Die Artist-Presets sind eigene Annäherungen, gebaut aus Beschreibungen der Songs – keine Original-Einstellungen und keine Verbindung zu den Künstlern.

## Eigene Plugins

**Plugin-Slots:** *+ Plugin laden* holt bis zu vier VST3-Plugins aus deinem VST3-Ordner direkt ins Rack. Jeder Slot sitzt an einer von drei Stellen in der Kette, hat einen Bypass-Schalter und öffnet auf Wunsch das Plugin-Fenster. Plugins und ihre Einstellungen werden mit dem FL-Projekt gespeichert.

**Meine Plugins für die KI:** ⚙ → *Meine Plugins* → *Liste…* → *Scannen* liest FLs Plugin-Datenbank und den VST3-Ordner. Danach darf Claude deine Plugins einbauen (*„che-Chain mit meinem Auto-Tune“*): VST3s landen per Klick in einem Slot, FL-eigene Plugins zeigt VoxChain dir als Anleitung für den Mixer an.

## Signalfluss

```mermaid
flowchart TD
    IN([Vocal-Spur]) --> PRE[[Slot Pre]]
    PRE --> A["Gate → Tune → EQ → De-Esser"]
    A --> B["Comp 1 · FET → Comp 2 · Opto → Sättigung → Tone & Air"]
    B --> MID[[Slot Mid]]
    MID --> C["Double → Delay + Hall"]
    C --> POST[[Slot Post]]
    POST --> LIM[Limiter] --> OUT([Mixer])
    BEAT([Beat über Sidechain]) -.-> AN["Analyse · Spektrum · Meter"]
```

Die Stimme läuft bis zum Mid-Slot mono, ab Double, Delay und Hall stereo.

## Performance

Gemessen mit `cargo run --release --example perf` (48 kHz, 64-Sample-Blöcke, 2-Kern-Cloud-VM):

| Messung | Ergebnis |
|---|---|
| Alle Module an | ≈ 0,77 µs pro Sample · **3,7 % eines CPU-Kerns** |
| Alle Module an + laufende Analyse | ≈ 1,07 µs pro Sample · 5,1 % |
| Teuerste Module | Hall ≈ 0,22 µs · Tune ≈ 0,15 µs pro Sample |
| Langsamster Block (99,9 %) | ≈ 105 µs von 1333 µs Zeitbudget |
| Speicher-Allokationen im Audio-Thread | **0** |
| Live-Spektrum | < 1 ns pro Sample im Audio-Thread · ≈ 22 µs pro Bild in der Oberfläche |
| Oberfläche im Leerlauf | ≈ 4 Bilder/s statt 30 |

Ausgeschaltete Module kosten praktisch nichts. Tune braucht ca. 40 ms Vorlauf, den FL beim Abspielen automatisch ausgleicht.

## Selbst bauen

Voraussetzung: [Rust](https://rustup.rs) (stable). Unter Windows mit dem MSVC-Toolchain.

```bash
cargo build --release --lib        # Plugin bauen
cargo test --release               # Tests
cargo run --release --features standalone --bin voxchain_standalone   # Oberfläche ohne DAW
cargo run --release --example perf # Performance-Bericht
```

Unter Windows entsteht `target\release\voxchain.dll`. Als VST3 einbinden:

```
VoxChain AI.vst3\Contents\x86_64-win\VoxChain AI.vst3   ← die umbenannte DLL
```

Von Linux aus baut [`scripts/build-windows.sh`](scripts/build-windows.sh) die Windows-Version samt Release-ZIP (braucht `mingw-w64` und `rustup component add rust-src`).

<details>
<summary><b>Projektaufbau</b></summary>

```
src/
├── lib.rs             Plugin, Audio-Callback, Latenz
├── gui.rs             Oberfläche (egui)
├── theme.rs           Chrome-/Sigil-Design, Knöpfe, Meter
├── ai.rs              Claude: API- und Abo-Modus, Prompts, Antworten einlesen
├── model.rs           alle Einstellungen und Wertebereiche
├── params.rs          automatisierbare Parameter, Projekt-Speicher, A/B
├── presets.rs         Werks- und Artist-Presets
├── user_presets.rs    eigene Presets (JSON)
├── spectrum.rs        Live-Spektrum Stimme vs. Beat
├── plugins.rs         „Meine Plugins“ (FL-Plugin-Datenbank)
├── dsp/               Gate, Tune (YIN + PSOLA), EQ, Dynamik, Sättigung, Raum, Analyse
├── host/              VST3-Hosting für die Plugin-Slots
└── bin/standalone.rs  Oberfläche ohne DAW testen
examples/perf.rs       Performance-Bericht
tests/hosting.rs       lädt ein echtes VST3 und schickt Audio durch
packaging/             LIESMICH für die Release-ZIP
scripts/               Windows-Build von Linux aus
```

</details>

## Status

- Unter Linux getestet, inklusive Laden echter VST3-Plugins in die Slots.
- Die Windows-Version wird cross-kompiliert und ist noch **nicht in FL Studio selbst getestet** – besonders die Plugin-Fenster der Slots und das Umschalten der Fenstergröße.
- Das Plugin ist nicht digital signiert.
- Plugin-Parameter in den Slots lassen sich nicht in FL automatisieren. Stürzt ein geladenes Plugin ab, reißt es FL mit, wie in jedem Host.

## Credits & Lizenzen

- Gebaut mit [nice-plug](https://crates.io/crates/nice-plug) (Plugin-Framework), [egui](https://github.com/emilk/egui) (Oberfläche), [realfft](https://crates.io/crates/realfft), [vst3](https://crates.io/crates/vst3), [ureq](https://crates.io/crates/ureq), [serde](https://serde.rs) und weiteren Open-Source-Bibliotheken.
- Logo-Schrift **Metal Mania** von Open Window, SIL Open Font License 1.1 ([`assets/OFL-MetalMania.txt`](assets/OFL-MetalMania.txt)).
- Die KI-Funktionen nutzen **Claude** von Anthropic.
- VoxChain AI © 2026 Simpsi. Alle Rechte vorbehalten – der Code ist zum Anschauen da, eine Open-Source-Lizenz gibt es nicht.
