# Entwicklung

Wie VoxChain AI klingt, rechnet und gebaut wird. Zurück zur [Übersicht](../README.md).

**Inhalt:** [Tune und Analog-EQ](#tune-und-analog-eq) · [Performance](#performance) · [Selbst bauen](#selbst-bauen)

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
| Alle Module an (mit Analog, Humanize, Flex und zwei Effekten) | ≈ 0,41 µs pro Sample · **2,0 % eines CPU-Kerns** |
| Alle Module an + laufende Analyse | ≈ 0,49 µs pro Sample · 2,4 % |
| Ein Effekt | ≈ 0,02–0,06 µs pro Sample, je nach Art |
| Teuerste Module | Tune ≈ 0,08 µs (mit Pitch/Formant ≈ 0,14 µs) · Hall ≈ 0,07 µs pro Sample |
| Weitere Module | Stack mit 2 Stimmen ≈ 0,05 µs (zusätzlich zu Tune) · Auto-Level, Fuzz, Bitcrush < 0,01 µs · Smooth ≈ 0,02 µs · REC etwas weniger als Tune |
| Langsamster Block (99,9 %) | ≈ 50 µs (mit Analyse ≈ 130 µs) von 1333 µs Zeitbudget |
| Speicher-Allokationen im Audio-Thread | **0**, auch am Ende einer Analyse |
| Live-Spektrum | < 1 ns pro Sample im Audio-Thread · ≈ 20 µs pro Bild in der Oberfläche |
| Oberfläche | ≈ 0,4–0,8 ms pro Bild · im Leerlauf ≈ 4 Bilder/s statt 30 |

Das fertige Plugin, von außen über VST3 gemessen, braucht mit allen Modulen 2,3 % eines Kerns (1.8.2: 4,5 %). Die Chain rechnet in Blöcken bis 64 Samples; ein Test (`block_lengths_do_not_change_the_sound`) stellt sicher, dass die Blockgröße am Klang kein Bit ändert.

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

Von Linux aus baut [`scripts/build-windows.sh`](../scripts/build-windows.sh) die Windows-Version: Release-ZIP, SHA256-Prüfsumme und eine Debug-Datei (`.dbg`, für Absturz-Adressen, nicht in der ZIP) landen in `dist/`. Einmalig einrichten:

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

`--features test-hooks` schaltet Test-Schalter im Plugin frei (z. B. für den Sidechain-Test); Release-Builds haben sie nicht. Bei jedem Push auf `main` und bei Pull Requests prüft GitHub Actions ([`ci.yml`](../.github/workflows/ci.yml)) die Tests, die Hosting-Tests und den Windows-Build.

<details>
<summary><b>Projektaufbau</b></summary>

```
src/
├── lib.rs             Plugin, Audio-Callback, Latenz
├── gui/               Oberfläche (egui)
│   ├── mod.rs         Zustand, Aufbau eines Bildes, Fenster auf/zu
│   ├── editor.rs      Editor-Fenster für den Host (Größe, DPI, Zoom)
│   ├── header.rs      Preset-Display, Undo, A/B, Prompt-Zeile, Chips
│   ├── preset_menu.rs Preset-Menü und „Preset speichern“
│   ├── rack.rs        Modulreihe mit den drei Hauptknöpfen
│   ├── slots.rs       eigene Plugins in der Modulreihe
│   ├── detail.rs      Einstellungs-Fenster der Module
│   ├── level.rs       Input/Output, Meter, Beat-Check, Auto-Level
│   ├── analysis.rs    Analyse-Display und Tipps
│   ├── mic_profile.rs Mikro-Profil
│   ├── info.rs        Chain-Info und eigene Plugins der Chain
│   ├── settings.rs    Einstellungen und „Meine Plugins“
│   ├── help.rs        Hilfe
│   ├── status.rs      Statuszeile und Meldung
│   ├── chain.rs       laden, anwenden, Undo, A/B, KI-Anfragen (ohne Zeichnen)
│   ├── text.rs        Zahlen, Tonarten und Werte als Text
│   └── widgets.rs     Bausteine: Raster, Dropdowns, Zeilen, Fokus
├── theme.rs           „Clear Grape“-Design: Gehäuse, Displays, Tasten, Knöpfe, Meter
├── check.rs           Tipps ohne KI
├── mic.rs             Mikro-Profil
├── ai/                Claude: Anfrage und Antwort (API), Einlesen aus der Claude-App, Prompts, Konfiguration
├── model.rs           alle Einstellungen und Wertebereiche
├── params.rs          automatisierbare Parameter, Projekt-Speicher, A/B
├── presets.rs         Werks- und Artist-Presets
├── user_presets.rs    eigene Presets (JSON)
├── spectrum.rs        Live-Spektrum Stimme vs. Beat
├── plugins.rs         „Meine Plugins“ (FL-Plugin-Datenbank)
├── dsp/               Gate, Tune (YIN, Varispeed + PSOLA), EQ mit Analog-Obertönen, Dynamik, Sättigung, Effekte, Raum, Analyse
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
