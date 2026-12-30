# Anleitung

Alles zur Bedienung von VoxChain AI. Zurück zur [Übersicht](../README.md).

**Inhalt:** [Bedienung](#bedienung) · [Abo oder API](#die-ki-abo-oder-api) · [Mikro-Profil und Tipps](#mikro-profil-und-tipps) · [Beat verbinden](#beat-verbinden-sidechain) · [Presets](#presets) · [Eigene Plugins](#eigene-plugins)

## Bedienung

Alle dreizehn Module stehen in Signal-Reihenfolge nebeneinander, jedes mit seinen drei wichtigsten Knöpfen. Ein Klick auf den **Modulnamen** öffnet alle Einstellungen, die **orange LED** unten schaltet das Modul an und aus.

![Alle Einstellungen eines Moduls](module.png)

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
<img src="settings.png" width="420" alt="Einstellungen">
</details>

## Mikro-Profil und Tipps

Beides braucht keine KI, nur eine Analyse: **Analysieren** drücken und ca. 20 Sekunden trockene Vocals abspielen.

- **Tipps** (Knopf neben *Analysieren*) zeigen, was an der Aufnahme auffällt, z. B. *„Mulmig um 300 Hz“*, und beheben es per Klick.
- **Mikro-Profil** (**Mikro** unten links → *Einmessen*) gleicht Mikro und Raum vor der Chain aus: Lautstärke, EQ und ein sanftes Gate. Presets, A/B und die KI ändern daran nichts, und jedes neue VoxChain startet damit. In älteren Projekten holst du es mit *Gespeichertes laden*.

Neues Mikro oder anderer Raum: neu einmessen. Nimmst du jemand anderen auf, schalte es aus.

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

![Preset-Menü](presets.png)

- **Werks-Presets** nach Sound: Neutral (Reset), Clean Pop Lead, Trap Hard-Tune Lead, Dreamy Melodic, Rage Distorted, Smooth R&B, Pitched-Up Digicore, Lo-Fi Telefon, Rap Dry & Upfront
- **Ad-libs**: Ad-Libs Wide, Telefon-Ruf, Rage-Schrei, Space-Flanger, Robot, Chipmunk-Oktave, Dämon tief, Flüstern, Links-Rechts, Glitch-Stutter, Trance-Gate, Unterwasser
- **Lucy Bedroque · Fête de la Vanille**: der EP-Sound plus ein Preset pro Song
- **che**: MARCELINE, BA$$, Tell U Sum
- **Pz'**: Havana
- **Nine Vicious**: My Speakers
- **Meine Presets**: *+ Aktuelle speichern…* legt die aktuelle Chain ab, auf Wunsch mit den Plugins in den Slots (🔌). Die Dateien liegen in `%APPDATA%\VoxChain\Presets` und lassen sich weitergeben.

> Die Artist-Presets sind eigene Annäherungen, gebaut aus Beschreibungen der Songs oder, bei *My Speakers*, nach Messungen an der Aufnahme. Es sind keine Original-Einstellungen, und es gibt keine Verbindung zu den Künstlern.

## Eigene Plugins

**Plugin-Slots:** Die drei **+** in der Modulreihe (Pre, Mid, Post) holen bis zu vier VST3-Plugins aus deinem VST3-Ordner direkt ins Rack. Ein geladenes Plugin steht als schmaler Streifen zwischen den Modulen: LED = an/aus, Klick auf den Namen = Fenster öffnen, Position ändern, Entfernen. Plugins und ihre Einstellungen werden mit dem FL-Projekt gespeichert.

**Meine Plugins für die KI:** ⚙ → *Meine Plugins* → *Liste…* → *Scannen* liest FLs Plugin-Datenbank und den VST3-Ordner. Danach darf Claude deine Plugins einbauen (*„che-Chain mit meinem Auto-Tune“*). Unter **i** steht, was wohin kommt: VST3s landen per Klick in einem Slot, FL-eigene Plugins zeigt VoxChain dir als Anleitung für den Mixer an.
