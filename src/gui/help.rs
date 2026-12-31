//! The help window. Everything explanatory lives here, not on the surface.

use super::VoxGui;
use crate::theme::*;
use egui::{vec2, Align, Align2, Color32, RichText};

/// Help window: (section, bullet points). Everything explanatory lives here, not in the main UI.
const HELP: &[(&str, &[&str])] = &[
    (
        "Schnellstart",
        &[
            "VoxChain als Insert auf deine Vocal-Spur im FL-Mixer legen.",
            "Oben im Display ein Preset wählen oder in die grüne Zeile schreiben, wie es klingen soll.",
            "Mit kurzen Sätzen oder den Chips nachschärfen („mehr Hall“). Der Pfeil neben A/B nimmt den letzten Preset-/KI-Wechsel zurück, Rechtsklick holt ihn wieder.",
        ],
    ),
    (
        "Bedienung",
        &[
            "Jedes Modul zeigt seine drei wichtigsten Regler. Ein Klick auf den Modulnamen öffnet alle Einstellungen.",
            "Knöpfe: ziehen zum Drehen, Shift = fein, Doppelklick = Standardwert, Mausrad geht auch. Der Wert erscheint, solange du den Knopf berührst.",
            "Knöpfe mit Stufen (Sättigung „Modus“, Delay „Time“) schalten per Klick oder Mausrad weiter. Esc schließt das oberste Fenster.",
            "Die orange LED unten im Modul schaltet es an und aus.",
            "Gelber Punkt unter „In“: Die Stimme kommt zu leise oder zu laut an. Ein Klick stellt den Input auf ca. −18 dBFS.",
            "A/B: zwei Versionen vergleichen. Beim ersten Klick auf B startet B als Kopie von A, Rechtsklick kopiert die aktive Version auf die andere Seite. Beide werden mit dem Projekt gespeichert.",
            "Das i neben dem Preset zeigt, was die Chain macht und welche deiner Plugins sie nutzt. Ein Punkt darauf heißt: Da steht etwas Neues.",
            "Fenster zu groß oder zu klein: ⚙ › Fenstergröße. Wächst das FL-Fenster nicht mit, Plugin-Fenster schließen und neu öffnen.",
            "Wenn Tippen im Plugin-Fenster nicht geht: Im API-Modus den Text woanders schreiben, kopieren und „Einfügen“ drücken. Im Abo-Modus den Wunsch einfach in der Claude-App dazuschreiben.",
        ],
    ),
    (
        "KI: Abo oder API",
        &[
            "Abo: „Prompt kopieren“, in der Claude-App einfügen und senden, die Antwort kopieren (der ```json-Block reicht) und „Antwort einfügen“ drücken.",
            "API: „Chain bauen“ läuft direkt aus dem Plugin und braucht einen API-Key (⚙). Die API wird getrennt vom Abo abgerechnet, meist ein paar Cent pro Chain. Max-, Ultra- und Team-Pläne enthalten monatliche API-Credits (in der Claude Console mit dem Abo verknüpfen).",
            "Der API-Key liegt nur lokal auf deinem PC, nicht im FL-Projekt.",
        ],
    ),
    (
        "Analyse & Beat",
        &[
            "„Analysieren“ drücken und den Song in FL abspielen (bis 30 s).",
            "Das Display darunter zeigt Tonart, Pegel der Stimme und wie weit sie über dem Beat liegt. Ein Klick auf eine Zeile wendet sie an: Tonart › Tune (mit Skala und Stimmton), Stimme › Auto-Gain auf −18 dBFS, Über Beat › Stimme ca. 4 dB über den Beat.",
            "„An den Beat anpassen“: Die KI stimmt Pegel, Präsenz, Tonart und Raum auf den Song ab.",
            "Stimmprofil: ⚙ › Stimmprofil › „Aus Analyse speichern“. Die KI kennt deine Stimme dann auch in neuen Projekten.",
            "Spektrum: die dunkle Linie ist deine Stimme nach VoxChain, die Fläche der Beat. Die große Zahl zeigt, wie weit die Stimme bei 1–4 kHz über dem Beat liegt.",
        ],
    ),
    (
        "Mikro-Profil",
        &[
            "Gleicht dein Mikro und deinen Raum aus, bevor die Chain anfängt: Lautstärke, EQ und ein sanftes Gate. So bekommt jedes Preset eine ausgeglichene Stimme.",
            "Einmessen: „Analysieren“, 20 Sekunden trockene Vocals abspielen, unten links „Mikro“ anklicken und „Einmessen“ drücken. Der Input-Knopf geht dabei auf 0.",
            "Presets und die KI ändern daran nichts. Jedes neue VoxChain startet damit; in alten Projekten „Gespeichertes laden“. Neues Mikro oder anderer Raum: neu einmessen. Für Aufnahmen von anderen ausschalten.",
        ],
    ),
    (
        "Tipps (Stimme prüfen)",
        &[
            "Nach dem Analysieren steht neben dem Knopf, wie viele Tipps es gibt. Sie zeigen, was an deiner Aufnahme auffällt, z. B. „Mulmig um 300 Hz“, und beheben es per Klick. Ohne KI und ohne Internet.",
            "Ein Preset überschreibt diese Einstellungen (das Mikro-Profil nicht): erst das Preset wählen, dann die Tipps übernehmen.",
        ],
    ),
    (
        "Beat verbinden (Sidechain)",
        &[
            "Beat und Vocals liegen auf eigenen Mixer-Tracks, VoxChain sitzt auf dem Vocal-Track.",
            "Die Beat-Spur im Mixer anklicken, dann unten an der Vocal-Spur den kleinen Pfeil rechtsklicken und „Sidechain to this track“ wählen. Der Regler, der dort erscheint, bleibt auf 0 % – sonst läuft der Beat auch durch VoxChain. Auf den Master läuft der Beat normal weiter.",
            "In FLs Plugin-Fenster oben links aufs Zahnrad (nicht das ⚙ von VoxChain), dann Processing › Connections: bei „Beat (Sidechain)“ statt „--“ die 1 wählen.",
            "Im selben Processing-Tab „Allow smart disable“ ausschalten. Sonst pausiert FL VoxChain, solange die Vocal-Spur still ist.",
            "Play drücken: Der Beat-Balken unten links muss sich bewegen. Steht darunter „Beat?“, kommt nichts an; die Maus auf dem Balken zeigt, woran es liegt.",
        ],
    ),
    (
        "Presets",
        &[
            "Ad-libs haben eine eigene Gruppe: VoxChain auf die Ad-lib-Spur legen und dort eins davon wählen.",
            "Werks-Presets sind nach Sound benannt. Die Artist-Presets sind eigene Annäherungen, keine Original-Settings.",
            "Eigene Presets: Preset-Display › „+ Aktuelle speichern…“. Mit „Plugin-Slots mitspeichern“ kommen deine geladenen VST3s samt Einstellungen mit (🔌). ✖ zweimal klicken = Löschen.",
            "Die Dateien liegen in %APPDATA%\\VoxChain\\Presets. Ihr Inhalt lässt sich auch mit „Antwort einfügen“ als Chain laden.",
        ],
    ),
    (
        "Tune (Autotune)",
        &[
            "Tonart und Skala vom Beat übernehmen (analysieren, dann auf „Tonart“ klicken). Chromatisch passt immer, snappt aber auf jeden Halbton.",
            "Speed: wie schnell ein Ton auf die richtige Höhe gezogen wird. 0–5 ms = harter Robo-Snap, 8–25 ms = tight, ab 40 ms natürlich.",
            "Humanize: gehaltene Töne werden langsamer korrigiert und behalten ihr Vibrato, kurze Töne snappen weiter. Gegen den „Roboter“ auf langen Tönen.",
            "Flex: korrigiert nur, wenn du nah am Ton bist. Slides, Scoops und Bends bleiben natürlich. 0 % = klassisch, alles wird korrigiert.",
            "Breites Vibrato: Auf gehaltenen Tönen erkennt Tune das Vibrato und bleibt auf dem Ton. Nur am Tonanfang kann es bei Speed 0 kurz zum Nachbarton springen; mit der Skala vom Beat passiert das kaum.",
        ],
    ),
    (
        "REC (Einsingen)",
        &[
            "REC im Tune-Fenster: Tune hört mit ca. 14 statt 46 ms Verzögerung, so kannst du mit Autotune im Kopfhörer einsingen.",
            "Dafür arbeitet Tune einfacher (Formant wird ignoriert). Zum Mixen REC wieder ausschalten.",
        ],
    ),
    (
        "Stimmton",
        &[
            "Viele Beats sind nicht genau auf 440 Hz gestimmt (gepitchte Samples, Loops). Stimmton im Tune-Fenster verschiebt das Raster um bis zu ±50 Cent.",
            "Am einfachsten: analysieren und auf „Tonart“ klicken. Tonart, Skala und Stimmton kommen dann vom Beat.",
        ],
    ),
    (
        "Analog (EQ, Tone & Air)",
        &[
            "Der Analog-Regler im EQ und in Tone & Air gibt Anhebungen Obertöne dazu, wie ein analoger EQ: Low-Shelf klingt wärmer und ist auch auf kleinen Boxen zu hören, Präsenz bekommt Biss, Air glänzt.",
            "Klang: Röhre = warm und offen, Trafo = dichter und dreckiger. Ohne Anhebung passiert nichts.",
            "Nur angehobene Bänder bekommen Obertöne, Absenkungen bleiben sauber. Lautere Stellen färben etwas mehr, wie bei echter Hardware.",
            "20–40 % = dezent, 50–70 % = deutlich bis dreckig. 0 % = sauberer, moderner EQ.",
        ],
    ),
    (
        "Pitch & Formant",
        &[
            "Im Tune-Modul: Pitch (±12 Halbtöne) ist einer der drei Regler. Formant macht die Stimme kleiner und heller (+) oder größer und dunkler (−) und steckt in den Einstellungen (Klick auf „Tune“).",
            "Beides braucht Tune an. Amount 0 % = nur Pitch/Formant ohne Autotune. Startpunkt: Preset „Pitched-Up Digicore“.",
        ],
    ),
    (
        "Stack (Oktaven & Harmonien)",
        &[
            "Legt bis zu zwei gepitchte Kopien deiner Stimme dazu: +12 = Oktave hoch, −12 = Oktave tief, +7 = Quinte. An/aus mit „Stack“ im Double-Modul, alles Weitere per Klick auf „Double“.",
            "In Tonart (mit Tune an): Die Intervalle bleiben in der Skala, so entstehen saubere Harmonien. Lautstärke 0 % schaltet eine Stimme aus.",
        ],
    ),
    (
        "Smooth (scharfe Stellen)",
        &[
            "Sucht zwischen 1,8 und 12 kHz nach Frequenzen, die schrill herausstechen, und senkt nur sie ab, solange sie da sind. An/aus mit „Smooth“ im Modul Tone & Air, Regler per Klick auf „Tone & Air“.",
            "Stärke = wie viel weg kommt, Empfindlich = ab wann. Mit „Entferntes hören“ hörst du nur, was wegkommt.",
        ],
    ),
    (
        "Auto-Level",
        &[
            "Fährt die Stimme automatisch auf gleiche Lautstärke, wie eine Hand am Fader. Die Pille unter „Input“ zeigt, wie weit gerade gefahren wird.",
            "Klick auf die Pille: Ziel, Bereich, Schnell und „Folgt Beat“ (die Stimme geht mit, wenn der Beat lauter wird). Rechtsklick: an/aus.",
        ],
    ),
    (
        "Effekte",
        &[
            "Zwölf Effekte in zwei Plätzen, FX 1 läuft in FX 2: Chorus, Flanger, Phaser, Wobble, Auto-Pan, Tremolo, Stutter, Filter-Sweep, Telefon, Robot, OTT und Tape-Stop. Klick auf „Effekt“ öffnet beide.",
            "Sie laufen im Tempo von FL. Delay und Hall hören den Effekt mit.",
            "Nur für ein Wort: den Schalter FX 1 oder FX 2 einmal klicken, dann in FL Tools › Last tweaked › Create automation clip.",
        ],
    ),
    (
        "Throw & Rückwärts (Delay, Hall)",
        &[
            "Throw: Am Ende jeder Phrase werden die Echos bzw. der Hall frei und länger, wie ein Delay-Throw von Hand. Die Throw-Länge im Delay gilt für beide.",
            "Throw jetzt (Delay-Fenster): für einzelne Wörter. Nur was gesungen wird, solange es an ist, bekommt Echos. Automatisieren: einmal klicken, dann in FL Tools › Last tweaked › Create automation clip.",
            "Delay-Modus „Rückwärts“: Die Echos laufen rückwärts, gut für Übergänge und Ad-libs.",
        ],
    ),
    (
        "Fuzz & Bitcrush (Sättigung)",
        &[
            "Fuzz = harte, kaputte Verzerrung. Bitcrush = Lo-Fi, digitaler Dreck.",
            "Bits und Rate wirken nur bei Bitcrush. Ton rundet die Höhen danach ab (ganz rechts = aus).",
        ],
    ),
    (
        "De-Breath (Gate)",
        &["Im Gate-Fenster: macht Atmer zwischen den Phrasen leiser, ohne sie ganz wegzuschneiden. 6–12 dB klingen natürlich, 0 = aus."],
    ),
    (
        "Eigene Plugins",
        &[
            "Die + in der Modulreihe sind Einschübe: Pre (vor Gate und Tune), Mid (nach Tone & Air) und Post (vor dem Limiter). Ein Klick lädt dort ein VST3-Plugin.",
            "Geladene Plugins stehen als schmale Streifen in der Reihe: LED = an/aus, Klick auf den Namen = Fenster, Position, Entfernen.",
            "Bis zu 4 Plugins, alles wird mit dem FL-Projekt gespeichert. Nur VST3: FL-eigene Plugins (Fruity …) und VST2 gehen nicht. Stürzt ein geladenes Plugin ab, reißt es FL mit.",
            "⚙ › Meine Plugins: Die KI darf deine Plugins dann in Chains einbauen. Was wohin gehört, steht unter i.",
        ],
    ),
    (
        "Latenz",
        &[
            "Tune braucht ca. 46 ms Vorlauf, mit REC nur ca. 14 ms. FL gleicht das beim Abspielen aus.",
            "Beim Einsingen REC einschalten (oder Tune aus), sonst hörst du dich verzögert. Zum Mixen REC wieder aus.",
        ],
    ),
];

impl VoxGui {
    pub(super) fn help_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_help;
        // opened from elsewhere (e.g. "Beat?"): that section open and in view, once
        let focus = self.help_section.take();
        egui::Window::new("Hilfe")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(540.0)
            .max_height(560.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().min_scrolled_height(480.0).max_height(520.0).show(ui, |ui| {
                    for (i, (title, lines)) in HELP.iter().enumerate() {
                        let mut header = egui::CollapsingHeader::new(RichText::new(*title).font(bold(14.0)).color(Color32::WHITE))
                            .id_salt(("help", i))
                            .default_open(i == 0);
                        if let Some(f) = focus {
                            header = header.open(Some(i == f));
                        }
                        let r = header.show(ui, |ui| {
                            for l in *lines {
                                ui.horizontal_top(|ui| {
                                    ui.label(RichText::new("•").color(CANDY_LIGHT));
                                    ui.add(egui::Label::new(RichText::new(*l).size(13.0).color(TEXT_DIM)).wrap());
                                });
                            }
                            ui.add_space(4.0);
                        });
                        if focus == Some(i) {
                            r.header_response.scroll_to_me(Some(Align::TOP));
                        }
                    }
                });
            });
        self.show_help = open;
    }
}

/// Index of the help section whose title starts with `title`.
pub(super) fn help_index(title: &str) -> Option<usize> {
    HELP.iter().position(|(t, _)| t.starts_with(title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_covers_the_new_features_briefly() {
        for t in ["REC", "Stimmton", "Tipps", "Mikro-Profil", "Effekte", "Stack", "Smooth", "Auto-Level", "Throw", "Fuzz", "De-Breath"] {
            let i = help_index(t).unwrap_or_else(|| panic!("help section {t}"));
            assert!(HELP[i].1.len() <= 3, "{t}: at most 3 lines");
        }
        let lat = help_index("Latenz").unwrap();
        assert!(HELP[lat].1[0].contains("46 ms") && HELP[lat].1[0].contains("14 ms"));
    }

    #[test]
    fn beat_check_links_to_its_help_section() {
        let i = help_index("Beat verbinden").expect("section");
        assert!(HELP[i].1.iter().any(|l| l.contains("Beat?")));
    }
}
