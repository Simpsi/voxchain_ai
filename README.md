<div align="center">

# VoxChain AI

**Das KI-Vocal-Rack für FL Studio**

Eine komplette Vocal-Chain in einem Plugin – und Claude stellt sie für dich ein.

![Version](https://img.shields.io/badge/Version-1.8.2-FF8A3D?style=for-the-badge&labelColor=2E1D66)
![VST3](https://img.shields.io/badge/VST3-Effekt-BCCAA2?style=for-the-badge&labelColor=2E1D66)
![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-BCCAA2?style=for-the-badge&labelColor=2E1D66)
![FL Studio](https://img.shields.io/badge/FL%20Studio-21-BCCAA2?style=for-the-badge&labelColor=2E1D66)
![Rust](https://img.shields.io/badge/Rust-BCCAA2?style=for-the-badge&labelColor=2E1D66&logo=rust&logoColor=BCCAA2)

![VoxChain AI](docs/screenshot.png)

**[⬇ Download für Windows](release/VoxChain-AI-1.8.2-Windows.zip)** · [Installation](#installation) · [Schnellstart](#schnellstart) · [Selbst bauen](#selbst-bauen)

</div>

---

## Was ist VoxChain AI?

VoxChain AI ersetzt die typische Vocal-Kette aus zehn einzelnen Plugins durch **ein** Rack: Gate, Autotune, EQ, De-Esser, zwei Kompressoren, Sättigung, Tone & Air, Double, Delay, Hall und Limiter, fertig verkabelt in der richtigen Reihenfolge.

Du beschreibst, wie es klingen soll – *„bau mir eine Lucy-Bedroque-Chain“*, *„mehr Hall“*, *„weniger Zischen“* – und Claude stellt alle Module passend ein. Hört VoxChain deinen Beat über den Sidechain mit, stimmt die KI Pegel, Präsenz und Tonart direkt auf den Song ab.

## Neu in 1.8.2

- Behoben: Ohne Beat am Sidechain meldeten Tipps und Mikro-Profil fälschlich *„Beat läuft über die Vocal-Spur“*, und *Einmessen* blieb gesperrt

## Neu in 1.8.1

- **Neues Artist-Preset**: Nine Vicious – *My Speakers*, an der Stimme aus dem Song gemessen (harter Tune, heller Mono-Sound, dunkles 1/2-Echo)

## Neu in 1.8

- **Mikro-Profil**: einmal einmessen, dann gleicht VoxChain dein Mikro und deinen Raum vor der Chain aus (Lautstärke, EQ, sanftes Gate). Presets, A/B und die KI ändern daran nichts, und jedes neue VoxChain startet damit
- Tipps und KI rechnen das Profil mit ein
- Alte Projekte klingen wie vorher, das Profil ist dort aus

## Neu in 1.7

- **Effekte**: neues Modul mit zwei Plätzen und zwölf Effekten im FL-Tempo – Chorus, Flanger, Phaser, Wobble, Auto-Pan, Tremolo, Stutter, Filter-Sweep, Telefon, Robot, OTT und Tape-Stop. An/aus lässt sich für einzelne Wörter automatisieren
- **Ad-lib-Presets**: eigene Gruppe mit zwölf verschiedenen Sounds, z. B. Telefon-Ruf, Rage-Schrei, Chipmunk-Oktave, Dämon tief, Glitch-Stutter
- **Tipps ohne KI**: Nach dem Analysieren zeigt VoxChain, was an deiner Stimme auffällt (*„Mulmig um 300 Hz“*), und behebt es per Klick
- Die KI kennt die Effekte und nutzt sie für Ad-libs
- Behoben: *Entferntes hören* blieb an, wenn man das Fenster schloss
- Alte Projekte klingen wie vorher, die Effekte sind dort aus

## Neu in 1.6

- **Analog neu gebaut**: Obertöne sind jetzt auch bei kleinen Anhebungen und dunklen Stimmen hörbar und passen sich an die Stimme an, statt sie auszudünnen. Neuer Wahlschalter **Klang**: Röhre (warm, offen) oder Trafo (dicht, dreckig)
- **Throw jetzt** (Delay): automatisierbarer Schalter für einzelne Wörter – nur was gesungen wird, solange er an ist, bekommt Echos. In FL: einmal klicken, dann *Tools › Last tweaked › Create automation clip*
- **Entferntes hören** (Smooth): spielt nur das ab, was Smooth wegnimmt, zum Einstellen nach Gehör
- **Stack mit Pitch**: Oktave und Quinte bleiben in der Tonart, auch wenn Pitch nicht 0 ist
- **Tonart-Klick** in der Analyse rechnet Pitch mit ein
- **Werks- und Artist-Presets** lassen Tonart, Skala, Stimmton und Input-Gain stehen (nur „Neutral (Reset)“ setzt alles zurück)
- **De-Esser**: „Folgt Stimme“ ist in neuen Instanzen von Anfang an an
- Mit Analog klingen Projekte aus älteren Versionen etwas obertonreicher

## Neu in 1.5

- **Smooth** (in Tone & Air): zähmt schrille, pfeifende Stellen zwischen 1,8 und 12 kHz automatisch, nur solange sie herausstechen – ohne die Stimme dumpf zu machen
- **Artist-Presets aufgefrischt**: Lucy-Presets mit leiser Oktave und Quinte aus dem Stack, Delay- und Hall-Throws am Phrasenende, BA$$ mit Fuzz, Smooth in allen Artist-Presets
- **KI**: Claude kennt Smooth, im API-Modus gibt es jetzt Sonnet 5.6 und Opus 5.6
- Alte Projekte klingen wie vorher, Smooth ist dort aus

## Neu in 1.4.1

- **De-Esser „Folgt Stimme“**: Der Threshold richtet sich nach der Lautstärke deiner Stimme, leise Zischlaute werden genauso erwischt wie laute. In den Presets und KI-Chains an, in alten Projekten aus (Schalter im De-Esser-Fenster)
- **Limiter** fängt auch Spitzen zwischen den Samples ab (True Peak), damit beim Umwandeln in MP3 oder beim Streaming nichts übersteuert
- **Abbrechen** stoppt eine KI-Anfrage jetzt wirklich, statt nur die Antwort zu verwerfen
- **Preset speichern** mit Plugin-Slots fragt die Plugins erst nach dem Zeichnen der Oberfläche ab – das konnte vorher zum Absturz führen

## Neu in 1.4

- **Stack**: zwei gepitchte Layer deiner Stimme (Oktave, Quinte, Harmonien in der Tonart) – der geschichtete Digicore-Sound ohne extra Spuren
- **Auto-Level**: gleicht schwankende Vocals vor dem Kompressor auf einen Zielpegel aus, auf Wunsch dem Beat folgend
- **Throw**: am Ende einer Phrase geht das Delay (oder der Hall) auf und klingt länger nach · **Reverse-Delay** für Intros und Outros
- **Fuzz** (Rage-Verzerrung) und **Bitcrush** (Lo-Fi) in der Sättigung, mit Tiefpass gegen Kratzen
- **De-Breath** im Gate macht Atmer leiser
- **Tune**: **REC**-Modus mit ca. 14 ms Latenz zum Einsingen, **Stimmton** für Beats, die nicht auf 440 Hz gestimmt sind
- Die Analyse erkennt Harmonisch Moll und die Stimmung des Beats; KI und Presets kennen alle neuen Funktionen

Behoben:

- **Plugin öffnete sich 100x / Lag**: VoxChain holt sich nicht mehr ständig den Fokus, FL startet es nicht mehr in einer Schleife neu, das Fenster wächst beim Öffnen nicht mehr
- **Digicore zu leise**: Pitch und Formant zusammen machten die Stimme bis zu 16 dB leiser
- **Sidechain und Mono**: Mono-Vocals kommen ohne −6 dB an, ein Mono-Beat landet auf beiden Kanälen
- Stürzt VoxChain ab, steht der Grund in `%APPDATA%\VoxChain\absturz.log`

## Features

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

Dazu kommen:

- **KI-Chains mit Claude** – mit deinem Claude-Abo (Copy & Paste) oder automatisch über die API
- **Beat-Analyse** über den Sidechain: Tonart, Pegel, Frequenzbalance, „Stimme über Beat“
- **Mikro-Profil**: gleicht Mikro und Raum vor der Chain aus, für alle neuen Projekte
- **Tipps ohne KI**: was an der Aufnahme auffällt, mit Klick zum Beheben
- **Live-Spektrum** deiner Stimme gegen den Beat
- **Eigene Presets** (auf Wunsch samt Slot-Plugins) und **A/B-Vergleich**
- **Stimmprofil**: Die KI merkt sich Stimmlage und Klang deiner Stimme für alle Projekte
- **Artist-Presets** zu Lucy Bedroque (*Fête de la Vanille*), che, Pz' und Nine Vicious
- Oberfläche im „Clear Grape“-Look: durchsichtiges Traubenlila, grüne Displays, Gummiknöpfe – alle Module gleich groß, skalierbar von 70 bis 150 %

## Installation

> Voraussetzung: Windows 10/11 (64 Bit) und FL Studio 21 oder neuer.

1. **[VoxChain-AI-1.8.2-Windows.zip](release/VoxChain-AI-1.8.2-Windows.zip)** herunterladen und entpacken.
   Blockiert Windows die Datei: Rechtsklick auf die ZIP → *Eigenschaften* → unten *Zulassen* → *OK*.
2. Den Ordner **`VoxChain AI.vst3`** komplett nach `C:\Program Files\Common Files\VST3\` kopieren. Eine ältere Version einfach überschreiben, Projekte und Presets bleiben erhalten.
3. In FL Studio: *Options* → *Manage plugins* → *Find installed plugins*.
4. **VoxChain AI** liegt danach unter *Effects*. Auf einen freien Insert-Slot deiner Vocal-Spur im Mixer ziehen.

Die ausführliche Anleitung liegt als `LIESMICH.txt` in der ZIP, die Kurzfassung steckt im Plugin hinter dem **?**-Knopf.

## Schnellstart

1. VoxChain auf die Vocal-Spur legen.
2. Oben im grünen Display ein **Preset** wählen *oder* in die grüne Zeile darunter schreiben, wie es klingen soll.
3. Mit kurzen Sätzen oder den Chips nachschärfen (*„Mehr Hall“*, *„Wärmer“*). Der Pfeil nimmt die letzte Änderung zurück, **A/B** vergleicht zwei Versionen.

## Bedienung

Alle dreizehn Module stehen in Signal-Reihenfolge nebeneinander, jedes mit seinen drei wichtigsten Knöpfen. Ein Klick auf den **Modulnamen** öffnet alle Einstellungen, die **orange LED** unten schaltet das Modul an und aus.

![Alle Einstellungen eines Moduls](docs/module.png)

- **Knöpfe:** ziehen, Shift = fein, Doppelklick = Standardwert, Mausrad geht auch. Knöpfe mit Stufen (Sättigung *Modus*, Delay *Time*) schalten per Klick oder Mausrad weiter. Der Wert erscheint, solange du den Knopf berührst.
- **i** neben dem Preset zeigt, was die Chain macht und welche deiner Plugins sie nutzt.
- **?** öffnet die Hilfe direkt im Plugin, **⚙** die Einstellungen.

## Die KI: Abo oder API

|  | Abo (Claude-App) | API |
|---|---|---|
| **Ablauf** | *Prompt kopieren* → in Claude einfügen → Antwort kopieren → *Antwort einfügen* | *Chain bauen* – läuft direkt im Plugin |
| **Kosten** | über dein Claude-Abo | getrennt abgerechnet, meist ein paar Cent pro Chain |
| **Braucht** | nichts weiter | einen API-Key von [platform.claude.com](https://platform.claude.com) (⚙ → *API-Key*) |

Im API-Modus wählst du unter ⚙ das Modell (Sonnet 5.6, Opus 5.6 oder Haiku 5.5) und ob Claude bei Artist-Wünschen kurz im Web recherchieren darf. Der API-Key liegt nur lokal auf deinem PC, nicht im FL-Projekt.

<details>
<summary><b>Einstellungen ansehen</b></summary>
<br>
<img src="docs/settings.png" width="420" alt="Einstellungen">
</details>

## Beat verbinden (Sidechain)

Damit VoxChain deinen Beat hört, einmal pro Projekt:

1. Beat und Vocals auf eigene Mixer-Tracks, VoxChain sitzt auf dem Vocal-Track.
2. Die **Beat-Spur** im Mixer anklicken.
3. Unten an der **Vocal-Spur** den kleinen Pfeil rechtsklicken → **Sidechain to this track**. Der Regler, der dort erscheint, bleibt auf **0 %** – sonst läuft der Beat auch durch VoxChain. Auf den Master läuft der Beat normal weiter.
4. In FLs Plugin-Fenster oben links aufs Zahnrad (nicht das ⚙ von VoxChain) → *Processing* → *Connections* → bei **Beat (Sidechain)** die **1** wählen.
5. Im selben Tab unter *Options* **Allow smart disable** ausschalten. Sonst pausiert FL das Plugin, solange die Vocal-Spur still ist.
6. Play drücken: Der **Beat**-Balken unten links im Plugin muss sich bewegen. Fährst du mit der Maus darüber, steht dort, ob FL den Beat überhaupt an VoxChain schickt.

Danach unten rechts **Analysieren** drücken und den Song abspielen (bis 30 s). Das Display darunter zeigt drei Werte, ein Klick auf eine Zeile wendet sie an:

- **Tonart** – stellt Tune auf die Tonart des Beats
- **Stimme** – Auto-Gain, bringt den Input auf etwa −18 dBFS
- **Über Beat** – setzt die Stimme ca. 4 dB über den Beat (1–4 kHz)

**An den Beat anpassen** lässt die KI Pegel, Präsenz, Tonart und Raum auf den Song abstimmen. Unter ⚙ → *Stimmprofil* → *Aus Analyse speichern* merkt sich VoxChain deine Stimme für alle Projekte.

Das **Spektrum** unten in der Mitte läuft immer mit: die Linie ist deine Stimme nach VoxChain, die Fläche der Beat. Die große Zahl zeigt, wie weit die Stimme im Präsenzbereich über dem Beat liegt.

## Presets

![Preset-Menü](docs/presets.png)

- **Werks-Presets** nach Sound: Neutral (Reset), Clean Pop Lead, Trap Hard-Tune Lead, Dreamy Melodic, Rage Distorted, Smooth R&B, Pitched-Up Digicore, Lo-Fi Telefon, Rap Dry & Upfront
- **Ad-libs**: Ad-Libs Wide, Telefon-Ruf, Rage-Schrei, Space-Flanger, Robot, Chipmunk-Oktave, Dämon tief, Flüstern, Links-Rechts, Glitch-Stutter, Trance-Gate, Unterwasser
- **Lucy Bedroque · Fête de la Vanille**: der EP-Sound plus ein Preset pro Song
- **che**: MARCELINE, BA$$, Tell U Sum
- **Pz'**: Havana
- **Nine Vicious**: My Speakers
- **Meine Presets**: *+ Aktuelle speichern…* legt die aktuelle Chain ab, auf Wunsch mit den Plugins in den Slots (🔌). Die Dateien liegen in `%APPDATA%\VoxChain\Presets` und lassen sich weitergeben.

> Die Artist-Presets sind eigene Annäherungen, gebaut aus Beschreibungen der Songs – keine Original-Einstellungen und keine Verbindung zu den Künstlern.

## Eigene Plugins

**Plugin-Slots:** Die drei **+** in der Modulreihe (Pre, Mid, Post) holen bis zu vier VST3-Plugins aus deinem VST3-Ordner direkt ins Rack. Ein geladenes Plugin steht als schmaler Streifen zwischen den Modulen: LED = an/aus, Klick auf den Namen = Fenster öffnen, Position ändern, Entfernen. Plugins und ihre Einstellungen werden mit dem FL-Projekt gespeichert.

**Meine Plugins für die KI:** ⚙ → *Meine Plugins* → *Liste…* → *Scannen* liest FLs Plugin-Datenbank und den VST3-Ordner. Danach darf Claude deine Plugins einbauen (*„che-Chain mit meinem Auto-Tune“*). Unter **i** steht, was wohin kommt: VST3s landen per Klick in einem Slot, FL-eigene Plugins zeigt VoxChain dir als Anleitung für den Mixer an.

## Signalfluss

```mermaid
flowchart TD
    IN([Vocal-Spur]) --> PRE[[Slot Pre]]
    PRE --> A["Gate → Tune → EQ → De-Esser"]
    A --> B["Auto-Level → Comp 1 · FET → Comp 2 · Opto → Sättigung → Tone & Air → Smooth"]
    B --> MID[[Slot Mid]]
    MID --> C["Stack + Double → Effekte → Delay + Hall"]
    C --> POST[[Slot Post]]
    POST --> LIM[Limiter] --> OUT([Mixer])
    BEAT([Beat über Sidechain]) -.-> AN["Analyse · Spektrum · Meter"]
```

Die Stimme läuft bis zum Mid-Slot mono, ab Stack, Double, Delay und Hall stereo.

## Tune und Analog-EQ

**Tune** misst die Tonhöhe alle 5 ms und weiß bei jedem Wert, zu welcher Stelle im Audio er gehört. Die Korrektur trifft dadurch genau den Ton, auf dem sie gemessen wurde, statt hinterherzulaufen. Bei reiner Korrektur liest Tune die Stimme einfach etwas schneller oder langsamer (Varispeed, wie die klassischen Hardware-Tuner) – keine Körnung, kein Phasing, keine Klicks. Nur Pitch und Formant laufen über PSOLA, das die Formanten hält.

- **Speed** – wie schnell ein Ton auf die richtige Höhe gezogen wird (0 ms = Robo-Snap)
- **Humanize** – gehaltene Töne werden langsamer korrigiert und behalten ihr Vibrato, kurze Töne snappen weiter
- **Flex** – korrigiert nur nahe am Ton, Slides, Scoops und Bends bleiben frei
- Breites Vibrato auf gehaltenen Tönen wird erkannt und springt nicht mehr zum Nachbarton

**Analog** im EQ und in Tone & Air gibt Anhebungen Obertöne dazu, wie die Röhren- oder Übertragerstufe eines analogen EQs: Was ein Band anhebt, bekommt 2. und 3. Harmonische, nur was über dem Band liegt, wird beigemischt. **Röhre** betont die 2., **Trafo** die 3. Harmonische. Die Stärke folgt der Lautstärke der Stimme (Atmer und Rauschen bekommen fast nichts), und die Polarität richtet sich nach den vorhandenen Obertönen, damit die Stimme insgesamt voller wird statt dünner. Air funktioniert wie ein Exciter aus der Oktave darunter, damit nichts über die Nyquist-Grenze rutscht. Absenkungen bleiben sauber.

## Performance

Gemessen mit `cargo run --release --example perf` (48 kHz, 64-Sample-Blöcke, 2-Kern-Cloud-VM):

| Messung | Ergebnis |
|---|---|
| Alle Module an (mit Analog, Humanize, Flex und zwei Effekten) | ≈ 1,3 µs pro Sample · **6,3 % eines CPU-Kerns** |
| Alle Module an + laufende Analyse | ≈ 1,4 µs pro Sample · 6,6 % |
| Ein Effekt | ≈ 0,03–0,12 µs pro Sample, je nach Art |
| Teuerste Module | Hall ≈ 0,21 µs · Tune ≈ 0,11 µs (mit Pitch/Formant ≈ 0,30 µs) pro Sample |
| Neu seit 1.4 | Stack mit 2 Stimmen ≈ 0,10 µs (zusätzlich zu Tune) · Auto-Level, Fuzz, Bitcrush < 0,01 µs · Smooth ≈ 0,06 µs · REC kostet so viel wie Tune |
| Langsamster Block (99,9 %) | ≈ 90 µs (mit Analyse ≈ 175 µs) von 1333 µs Zeitbudget |
| Speicher-Allokationen im Audio-Thread | **0**, auch am Ende einer Analyse |
| Live-Spektrum | < 1 ns pro Sample im Audio-Thread · ≈ 20 µs pro Bild in der Oberfläche |
| Oberfläche | ≈ 0,4–0,8 ms pro Bild · im Leerlauf ≈ 4 Bilder/s statt 30 |

Ausgeschaltete Module kosten praktisch nichts. Tune braucht ca. 46 ms Vorlauf, den FL beim Abspielen automatisch ausgleicht.

## Selbst bauen

Voraussetzung: [Rust](https://rustup.rs) 1.97 (damit werden Releases und CI gebaut; mindestens 1.95). Unter Windows mit dem MSVC-Toolchain.

```bash
cargo build --release --lib        # Plugin bauen
cargo test --release               # Tests
cargo run --release --features standalone --bin voxchain_standalone   # Oberfläche ohne DAW
cargo run --release --example perf # Performance-Bericht
```

Für die Oberfläche ohne DAW braucht es unter Linux die ALSA- und JACK-Pakete: `sudo apt install pkg-config libasound2-dev libjack-jackd2-dev`.

Unter Windows entsteht `target\release\voxchain.dll`. Als VST3 einbinden:

```
VoxChain AI.vst3\Contents\x86_64-win\VoxChain AI.vst3   ← die umbenannte DLL
```

Von Linux aus baut [`scripts/build-windows.sh`](scripts/build-windows.sh) die Windows-Version: Release-ZIP, SHA256-Prüfsumme und eine Debug-Datei (`.dbg`, für Absturz-Adressen, nicht in der ZIP) landen in `dist/`. Einmalig einrichten:

```bash
sudo apt install mingw-w64 zip
rustup component add rust-src                # Standard: std wird für Windows mitgebaut
rustup target add x86_64-pc-windows-gnu      # nur für VOXCHAIN_STD=prebuilt
```

Nach Änderungen an den Abhängigkeiten `python3 scripts/third-party-licenses.py` ausführen und das Ergebnis committen – das erneuert die Lizenzliste (`packaging/Lizenzen/`), die in die ZIP kommt.

**Hosting-Tests:** `tests/hosting.rs` lädt VoxChain selbst als VST3-Plugin und schickt Audio durch. Ohne Plugin-Bundle werden diese Tests übersprungen (*ignored*). So laufen sie:

```bash
cargo build --release --lib --features test-hooks
mkdir -p /tmp/vc/VoxChain.vst3/Contents/x86_64-linux
cp target/release/libvoxchain.so /tmp/vc/VoxChain.vst3/Contents/x86_64-linux/VoxChain.so
VOXCHAIN_TEST_VST3=/tmp/vc/VoxChain.vst3 cargo test --release --features test-hooks --test hosting -- --ignored
```

`--features test-hooks` schaltet Test-Schalter im Plugin frei (z. B. für den Sidechain-Test); Release-Builds haben sie nicht. Bei jedem Push auf `main` und bei Pull Requests prüft GitHub Actions ([`ci.yml`](.github/workflows/ci.yml)) die Tests, die Hosting-Tests und den Windows-Build.

<details>
<summary><b>Projektaufbau</b></summary>

```
src/
├── lib.rs             Plugin, Audio-Callback, Latenz
├── gui.rs             Oberfläche (egui)
├── theme.rs           „Clear Grape“-Design: Gehäuse, Displays, Tasten, Knöpfe, Meter
├── ai.rs              Claude: API- und Abo-Modus, Prompts, Antworten einlesen
├── model.rs           alle Einstellungen und Wertebereiche
├── params.rs          automatisierbare Parameter, Projekt-Speicher, A/B
├── presets.rs         Werks- und Artist-Presets
├── user_presets.rs    eigene Presets (JSON)
├── spectrum.rs        Live-Spektrum Stimme vs. Beat
├── plugins.rs         „Meine Plugins“ (FL-Plugin-Datenbank)
├── dsp/               Gate, Tune (YIN, Varispeed + PSOLA), EQ mit Analog-Obertönen, Dynamik, Sättigung, Raum, Analyse
├── host/              VST3-Hosting für die Plugin-Slots
└── bin/standalone.rs  Oberfläche ohne DAW testen
examples/perf.rs       Performance-Bericht
examples/*_render.rs   Tune bzw. ganze Chain offline auf eine Datei rechnen (Hörtests)
tests/hosting.rs       lädt ein echtes VST3 und schickt Audio durch
tests/old_projects.rs  alte Projekte (1.1–1.3) laden weiter, Beispieldaten in tests/fixtures/
packaging/             LIESMICH und Lizenzen für die Release-ZIP
scripts/               Windows-Build von Linux aus, DLL-Prüfung, Lizenzliste
```

</details>

## Status

- Unter Linux getestet, inklusive Laden echter VST3-Plugins in die Slots.
- Die Windows-Version wird cross-kompiliert und ist noch **nicht in FL Studio selbst getestet** – besonders die Plugin-Fenster der eigenen Plugins und das Umschalten der Fenstergröße.
- Das Plugin ist nicht digital signiert.
- Plugin-Parameter in den Slots lassen sich nicht in FL automatisieren. Stürzt ein geladenes Plugin ab, reißt es FL mit, wie in jedem Host.

## Credits & Lizenzen

- Gebaut mit [nice-plug](https://crates.io/crates/nice-plug) (Plugin-Framework, mit einem kleinen Fix für den VST3-Sidechain in [`vendor/nice-plug`](vendor/nice-plug/VOXCHAIN-PATCH.md)), [egui](https://github.com/emilk/egui) (Oberfläche), [realfft](https://crates.io/crates/realfft), [vst3](https://crates.io/crates/vst3), [ureq](https://crates.io/crates/ureq), [serde](https://serde.rs) und weiteren Open-Source-Bibliotheken.
- Schriften **Chakra Petch** (The Chakra Petch Project Authors) und **VT323** (The VT323 Project Authors), SIL Open Font License 1.1 ([`assets/OFL-ChakraPetch.txt`](assets/OFL-ChakraPetch.txt), [`assets/OFL-VT323.txt`](assets/OFL-VT323.txt)).
- Die Bibliotheken stehen unter MIT, Apache-2.0, ISC, BSD-3-Clause, BSL-1.0, Zlib, Unicode-3.0, CDLA-Permissive-2.0 und MPL-2.0 (option-ext); egui bringt die Schriften Ubuntu Light, Noto Emoji und Hack mit. Liste und Lizenztexte: [`packaging/Lizenzen/`](packaging/Lizenzen/Drittanbieter.txt), in der ZIP unter `Lizenzen/`.
- Die KI-Funktionen nutzen **Claude** von Anthropic.
- VoxChain AI © 2026 Simpsi. Alle Rechte vorbehalten – der Code ist zum Anschauen da, eine Open-Source-Lizenz gibt es nicht.
