# Patchnotes

Alle Änderungen an VoxChain AI, die neueste Version zuerst. Zurück zur [Übersicht](README.md).

## 1.8.3 · 31.12.2026

**Schneller**

- VoxChain braucht nur noch **etwa halb so viel CPU**, der Hall rund ein Drittel. Am Klang ändert das nichts: Alt und Neu wurden Sample für Sample verglichen

**Timing**

- Effekte und *Throw*, die du für einzelne Wörter automatisierst, treffen mit Tune jetzt genau das Wort (vorher 46 ms zu früh)
- Effekte im FL-Tempo bleiben auf dem Beat, auch mit einem Plugin im Post-Slot. Tempo-Plugins in Mid- und Post-Slots ebenso
- Stutter wiederholt nach einem Sprung im Song keine alten Wörter mehr
- Delay, Throw und Double starten sofort mit der eingestellten Zeit

**Speichern und Laden**

- FL fragt wieder nach dem Speichern, wenn du nur etwas an den Plugin-Slots geändert hast
- Änderungen im Fenster eines umgangenen Plugins gehen nicht mehr verloren
- Zwei Presets schnell hintereinander vermischen sich nicht mehr, lange Preset-Namen bleiben ganz

**Oberfläche**

- Alle Einstellungs-Fenster im selben Raster, Dropdowns einzeilig, Modulnamen gleich groß
- Preset-Menü passt wieder ins Fenster, Hinweis im Prompt-Feld ist lesbar
- **Esc** schließt das oberste Fenster, **Shift + Mausrad** stellt fein ein

**Außerdem**

- Eingefügte Claude-Antworten mit kleinen Formatfehlern werden gelesen, und *„12.000 Hz“* sind zwölftausend, nicht zwölf
- Sendet ein Plugin davor kaputtes Audio, erholt sich VoxChain von selbst
- Das Gate hält nach einem Stopp nicht mehr zu lange offen

## 1.8.2 · 30.12.2026

- Behoben: Ohne Beat am Sidechain meldeten Tipps und Mikro-Profil fälschlich *„Beat läuft über die Vocal-Spur“*, und *Einmessen* blieb gesperrt

## 1.8.1 · 30.12.2026

- **Neues Artist-Preset**: Nine Vicious – *My Speakers*, an der Stimme aus dem Song gemessen (harter Tune, heller Mono-Sound, dunkles 1/2-Echo)

## 1.8 · 30.12.2026

- **Mikro-Profil**: einmal einmessen, dann gleicht VoxChain dein Mikro und deinen Raum vor der Chain aus (Lautstärke, EQ, sanftes Gate). Presets, A/B und die KI ändern daran nichts, und jedes neue VoxChain startet damit
- Tipps und KI rechnen das Profil mit ein
- Alte Projekte klingen wie vorher, das Profil ist dort aus

## 1.7 · 28.12.2026

- **Effekte**: neues Modul mit zwei Plätzen und zwölf Effekten im FL-Tempo – Chorus, Flanger, Phaser, Wobble, Auto-Pan, Tremolo, Stutter, Filter-Sweep, Telefon, Robot, OTT und Tape-Stop. An/aus lässt sich für einzelne Wörter automatisieren
- **Ad-lib-Presets**: eigene Gruppe mit zwölf verschiedenen Sounds, z. B. Telefon-Ruf, Rage-Schrei, Chipmunk-Oktave, Dämon tief, Glitch-Stutter
- **Tipps ohne KI**: Nach dem Analysieren zeigt VoxChain, was an deiner Stimme auffällt (*„Mulmig um 300 Hz“*), und behebt es per Klick
- Die KI kennt die Effekte und nutzt sie für Ad-libs
- Behoben: *Entferntes hören* blieb an, wenn man das Fenster schloss
- Alte Projekte klingen wie vorher, die Effekte sind dort aus

## 1.6 · 26.12.2026

- **Analog neu gebaut**: Obertöne sind jetzt auch bei kleinen Anhebungen und dunklen Stimmen hörbar und passen sich an die Stimme an, statt sie auszudünnen. Neuer Wahlschalter **Klang**: Röhre (warm, offen) oder Trafo (dicht, dreckig)
- **Throw jetzt** (Delay): automatisierbarer Schalter für einzelne Wörter – nur was gesungen wird, solange er an ist, bekommt Echos. In FL: einmal klicken, dann *Tools › Last tweaked › Create automation clip*
- **Entferntes hören** (Smooth): spielt nur das ab, was Smooth wegnimmt, zum Einstellen nach Gehör
- **Stack mit Pitch**: Oktave und Quinte bleiben in der Tonart, auch wenn Pitch nicht 0 ist
- **Tonart-Klick** in der Analyse rechnet Pitch mit ein
- **Werks- und Artist-Presets** lassen Tonart, Skala, Stimmton und Input-Gain stehen (nur „Neutral (Reset)“ setzt alles zurück)
- **De-Esser**: „Folgt Stimme“ ist in neuen Instanzen von Anfang an an
- Mit Analog klingen Projekte aus älteren Versionen etwas obertonreicher

## 1.5 · 25.12.2026

- **Smooth** (in Tone & Air): zähmt schrille, pfeifende Stellen zwischen 1,8 und 12 kHz automatisch, nur solange sie herausstechen – ohne die Stimme dumpf zu machen
- **Artist-Presets aufgefrischt**: Lucy-Presets mit leiser Oktave und Quinte aus dem Stack, Delay- und Hall-Throws am Phrasenende, BA$$ mit Fuzz, Smooth in allen Artist-Presets
- **KI**: Claude kennt Smooth, im API-Modus gibt es jetzt Sonnet 5.6 und Opus 5.6
- Alte Projekte klingen wie vorher, Smooth ist dort aus

## 1.4.1 · 24.12.2026

- **De-Esser „Folgt Stimme“**: Der Threshold richtet sich nach der Lautstärke deiner Stimme, leise Zischlaute werden genauso erwischt wie laute. In den Presets und KI-Chains an, in alten Projekten aus (Schalter im De-Esser-Fenster)
- **Limiter** fängt auch Spitzen zwischen den Samples ab (True Peak), damit beim Umwandeln in MP3 oder beim Streaming nichts übersteuert
- **Abbrechen** stoppt eine KI-Anfrage jetzt wirklich, statt nur die Antwort zu verwerfen
- **Preset speichern** mit Plugin-Slots fragt die Plugins erst nach dem Zeichnen der Oberfläche ab – das konnte vorher zum Absturz führen

## 1.4 · 20.12.2026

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

## 1.3 · 05.12.2026

- Tune neu gebaut, angelehnt an Auto-Tune Pro:
  - die Korrektur sitzt genau auf dem Ton, statt ~20 ms hinterherzulaufen
  - reine Korrektur ohne Körnung, Phasing oder Klicks (Varispeed)
  - neue Regler Humanize (lange Töne behalten ihr Vibrato) und Flex (Slides und Bends bleiben frei), im Tune-Fenster
  - breites Vibrato springt auf gehaltenen Tönen nicht mehr zum Nachbarton
  - Pitch/Formant klingen sauberer
- Neuer Regler „Analog“ im EQ und in Tone & Air: angehobene Bänder bekommen Obertöne wie bei einem analogen EQ (Absenkungen bleiben sauber)
- Presets nutzen Humanize, Flex und Analog; die KI kennt die neuen Regler
- Alte Projekte laden wie gewohnt: Humanize, Flex und Analog stehen dort auf 0 %. Tune braucht jetzt ca. 46 statt 40 ms Vorlauf.

## 1.2.4

- Anleitung „Beat verbinden“ korrigiert: zuerst die Beat-Spur anwählen, dann an der Vocal-Spur rechtsklicken (stand vorher falsch herum)
- Die Analyse warnt, wenn der Beat auch über die Vocal-Spur läuft

## 1.2.3

- Analyse: Der Beat wurde verworfen, wenn auf der Vocal-Spur auch Beat mitklang (fertiger Song, Übersprechen). Jetzt wird er erkannt.
- Sidechain robuster: VoxChain bittet FL, es auch bei stiller Vocal-Spur weiterlaufen zu lassen, und liest den Beat-Eingang auch dann sicher, wenn FL ihn weglässt
- Maus auf den Beat-Balken zeigt, ob FL den Beat schickt
- Anleitung „Beat verbinden“: „Allow smart disable“ ausschalten

## 1.2.1 · 28.11.2026

- Neues Artist-Preset: Pz' – Havana
- Knöpfe mit Stufen (Sättigung „Modus“, Delay „Time“) schalten auch per Mausrad weiter
- Kleinere Korrekturen nach einem Review (z. B. zeigt das Spektrum „unter dem Beat“, wenn die Stimme leiser ist)

## 1.2 · 27.11.2026

- Neue Oberfläche „Clear Grape“: durchsichtiges Traubenlila, grüne Displays, schwarze Gummiknöpfe, orange Tasten
- Alle 12 Module gleich groß in einer Reihe, in Signal-Reihenfolge, jedes mit seinen drei wichtigsten Reglern. Klick auf den Modulnamen öffnet alle Einstellungen.
- Deine eigenen Plugins sitzen direkt in der Modulreihe (+ bei Pre, Mid, Post)
- Analyse-Ergebnisse per Klick anwenden (Tonart, Auto-Gain, Pegel an Beat)
- Weniger Text: Werte erscheinen, solange du einen Knopf berührst, Erklärungen stehen in der Hilfe (?)

## 1.1 · 27.11.2026

- Eigene Presets, A/B-Vergleich, Pitch & Formant, Live-Spektrum, Stimmprofil, Fenstergröße 70–150 %
