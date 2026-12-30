//! Built-in starting points (work offline, no API key needed).
//!
//! Grouped for the preset menu: factory presets named by style, plus artist-inspired chains.
//! The artist chains are our own approximations built from how the records are described;
//! they are not the artists' real settings.

use crate::model::*;

/// One entry in the preset menu.
pub struct Preset {
    /// Short text shown in the menu (the group header carries the artist).
    pub label: String,
    pub spec: ChainSpec,
}

/// A titled section of the preset menu.
pub struct Group {
    pub title: &'static str,
    pub presets: Vec<Preset>,
}

pub fn groups() -> Vec<Group> {
    vec![
        Group { title: "Werks-Presets", presets: factory() },
        Group { title: "Ad-libs", presets: adlibs() },
        Group { title: "Lucy Bedroque · Fête de la Vanille", presets: vanille() },
        Group { title: "che", presets: che() },
        Group { title: "Pz'", presets: pz() },
        Group { title: "Nine Vicious", presets: nine_vicious() },
    ]
}

/// Every preset as a flat list (tests, lookups).
pub fn all() -> Vec<ChainSpec> {
    groups().into_iter().flat_map(|g| g.presets.into_iter().map(|p| p.spec)).collect()
}

fn preset(name: &str, explanation: &str, settings: Settings) -> Preset {
    Preset {
        label: name.into(),
        spec: ChainSpec { name: name.into(), explanation: explanation.into(), settings, ..Default::default() },
    }
}

/// Artist-inspired preset: short menu label, full chain name "<Song> · <Artist> Style".
fn styled(label: &str, artist: &str, explanation: &str, settings: Settings) -> Preset {
    Preset {
        label: label.into(),
        spec: ChainSpec { name: format!("{label} · {artist} Style"), explanation: explanation.into(), settings, ..Default::default() },
    }
}

fn base() -> Settings {
    let mut s = Settings::default();
    s.eq.enabled = true;
    s.limiter.enabled = true;
    s
}

/// Resonance suppressor at a normal sensitivity.
fn smooth(amount: f32) -> SmoothS {
    SmoothS { enabled: true, amount_pct: amount, sens_pct: 50.0 }
}

/// Two quiet layers behind the lead, left and right: an octave and a fifth above.
fn layers(octave: f32, fifth: f32) -> StackS {
    StackS { enabled: true, semi1: 12.0, level1_pct: octave, pan1: -75.0, semi2: 7.0, level2_pct: fifth, pan2: 75.0, in_key: true, hpf_hz: 300.0, lpf_hz: 11000.0, spread_ms: 22.0 }
}

#[allow(clippy::too_many_arguments)]
fn comp(th: f32, ratio: f32, att: f32, rel: f32, mk: f32, mix: f32) -> CompS {
    CompS {
        enabled: true,
        threshold_db: th,
        ratio,
        attack_ms: att,
        release_ms: rel,
        makeup_db: mk,
        mix_pct: mix,
    }
}

fn factory() -> Vec<Preset> {
    let mut out = Vec::new();

    // ------------------------------------------------------------------ Neutral
    out.push(preset(
        "Neutral (Reset)",
        "Alles auf Anfang: nur Low-Cut bei 80 Hz und der Limiter als Sicherheit. Guter Startpunkt, um selbst zu schrauben oder der KI zu sagen, was du willst.",
        base(),
    ));

    // ------------------------------------------------------------------ Clean Pop Lead
    let mut s = base();
    s.tune = TuneS { enabled: true, key: Key::C, scale: Scale::Chromatic, retune_ms: 25.0, strength_pct: 100.0, pitch_semi: 0.0, formant_semi: 0.0, humanize_pct: 40.0, flex_pct: 30.0, ..Default::default() };
    s.eq.hpf_hz = 90.0;
    s.eq.mud_hz = 300.0;
    s.eq.mud_db = -2.5;
    s.deesser = DeEssS { enabled: true, freq_hz: 6500.0, threshold_db: -32.0, range_db: 6.0, relative: true };
    s.comp1 = comp(-16.0, 4.0, 3.0, 80.0, 3.0, 100.0);
    s.comp2 = comp(-20.0, 3.0, 15.0, 400.0, 2.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Warm, drive_db: 4.0, mix_pct: 60.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 150.0, low_db: 0.0, presence_hz: 3500.0, presence_db: 2.0, presence_q: 0.8, air_hz: 12000.0, air_db: 3.0, analog_pct: 25.0, analog_type: AnalogType::Tube };
    s.delay = DelayS { enabled: true, sync: DelaySync::Quarter, time_ms: 350.0, feedback_pct: 25.0, mix_pct: 10.0, pingpong: true, hpf_hz: 300.0, lpf_hz: 5000.0, duck_pct: 50.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 45.0, decay_s: 1.6, predelay_ms: 25.0, damping_hz: 7000.0, hpf_hz: 300.0, mix_pct: 12.0, width_pct: 100.0, duck_pct: 20.0, ..Default::default() };
    out.push(preset(
        "Clean Pop Lead",
        "Sauberer, polierter Lead: leichtes, natürliches Tuning (Humanize und Flex lassen Vibrato und Slides durch), zwei Kompressoren hintereinander für eine stabile Lautstärke, etwas Präsenz und Air obendrauf. Delay und Hall sind dezent und weichen dem Gesang aus. Tipp: Stell bei Tune die Tonart deines Beats ein.",
        s,
    ));

    // ------------------------------------------------------------------ Trap Hard-Tune
    let mut s = base();
    s.tune = TuneS { enabled: true, key: Key::C, scale: Scale::Chromatic, retune_ms: 0.0, strength_pct: 100.0, pitch_semi: 0.0, formant_semi: 0.0, humanize_pct: 0.0, flex_pct: 0.0, ..Default::default() };
    s.eq.hpf_hz = 100.0;
    s.eq.mud_hz = 280.0;
    s.eq.mud_db = -3.0;
    s.deesser = DeEssS { enabled: true, freq_hz: 6800.0, threshold_db: -34.0, range_db: 8.0, relative: true };
    s.comp1 = comp(-18.0, 8.0, 1.0, 60.0, 5.0, 100.0);
    s.comp2 = comp(-22.0, 3.0, 12.0, 300.0, 2.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Warm, drive_db: 6.0, mix_pct: 70.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 150.0, low_db: 0.0, presence_hz: 4000.0, presence_db: 2.5, presence_q: 0.9, air_hz: 12000.0, air_db: 4.0, analog_pct: 30.0, analog_type: AnalogType::Tube };
    s.doubler = DoubleS { enabled: true, amount_pct: 25.0, width_pct: 70.0, delay_ms: 15.0, detune_cents: 8.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::EighthDotted, time_ms: 300.0, feedback_pct: 30.0, mix_pct: 12.0, pingpong: true, hpf_hz: 350.0, lpf_hz: 5000.0, duck_pct: 60.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 35.0, decay_s: 1.2, predelay_ms: 20.0, damping_hz: 7000.0, hpf_hz: 300.0, mix_pct: 10.0, width_pct: 100.0, duck_pct: 20.0, ..Default::default() };
    s.limiter.drive_db = 2.0;
    out.push(preset(
        "Trap Hard-Tune Lead",
        "Moderner Trap-Lead: Tune mit 0 ms Speed für den harten, robotischen Snap, kräftige FET-Kompression, helle Höhen und ein Hauch Double für Breite. Dotted-1/8-Delay und kurzer Hall bleiben im Hintergrund. Tipp: Mit Tonart und Skala passend zum Beat klingt das Tuning am saubersten.",
        s,
    ));

    // ------------------------------------------------------------------ Dreamy underground melodic
    let mut s = base();
    s.tune = TuneS { enabled: true, key: Key::C, scale: Scale::Chromatic, retune_ms: 5.0, strength_pct: 100.0, pitch_semi: 0.0, formant_semi: 0.0, humanize_pct: 25.0, flex_pct: 10.0, ..Default::default() };
    s.eq.hpf_hz = 110.0;
    s.eq.mud_hz = 320.0;
    s.eq.mud_db = -3.0;
    s.eq.mid_hz = 1100.0;
    s.eq.mid_db = -2.0;
    s.eq.mid_q = 1.5;
    s.deesser = DeEssS { enabled: true, freq_hz: 7000.0, threshold_db: -36.0, range_db: 9.0, relative: true };
    s.comp1 = comp(-20.0, 6.0, 2.0, 90.0, 4.0, 100.0);
    s.comp2 = comp(-24.0, 3.0, 15.0, 500.0, 2.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Tape, drive_db: 5.0, mix_pct: 50.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 180.0, low_db: -1.0, presence_hz: 3200.0, presence_db: 1.5, presence_q: 0.8, air_hz: 13000.0, air_db: 5.0, analog_pct: 35.0, analog_type: AnalogType::Tube };
    s.doubler = DoubleS { enabled: true, amount_pct: 40.0, width_pct: 90.0, delay_ms: 18.0, detune_cents: 10.0 };
    // delay throw: the last word of each phrase rings out
    s.delay = DelayS { enabled: true, sync: DelaySync::Quarter, time_ms: 400.0, feedback_pct: 40.0, mix_pct: 22.0, pingpong: true, hpf_hz: 400.0, lpf_hz: 4500.0, duck_pct: 55.0, throw_pct: 60.0, throw_beats: 2.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 75.0, decay_s: 3.2, predelay_ms: 30.0, damping_hz: 6500.0, hpf_hz: 350.0, mix_pct: 24.0, width_pct: 100.0, duck_pct: 25.0, ..Default::default() };
    s.limiter.drive_db = 1.0;
    s.smooth = smooth(35.0);
    out.push(preset(
        "Dreamy Melodic",
        "Verträumter, melodischer Underground-Sound: schnelles, weiches Tuning (lange Töne behalten ihr Vibrato), viel Air, breite Doubles und ein großer, weicher Hall mit 1/4-Ping-Pong-Delay, die beim Singen abtauchen und in den Pausen aufblühen. Am Ende jeder Phrase wirft ein Delay-Throw (60 %, 2 Beats) das letzte Wort nach hinten. Tipp: Für noch mehr Engel-Vibe den Hall-Mix Richtung 30 % ziehen.",
        s,
    ));

    // ------------------------------------------------------------------ Rage / distorted
    let mut s = base();
    s.tune = TuneS { enabled: true, key: Key::C, scale: Scale::Chromatic, retune_ms: 0.0, strength_pct: 100.0, pitch_semi: 0.0, formant_semi: 0.0, humanize_pct: 0.0, flex_pct: 0.0, ..Default::default() };
    s.eq.hpf_hz = 120.0;
    s.eq.mud_hz = 300.0;
    s.eq.mud_db = -4.0;
    s.eq.mid_hz = 1800.0;
    s.eq.mid_db = 2.0;
    s.eq.analog_pct = 50.0;
    s.eq.analog_type = AnalogType::Iron;
    s.eq.mid_q = 1.0;
    s.deesser = DeEssS { enabled: true, freq_hz: 6000.0, threshold_db: -30.0, range_db: 6.0, relative: true };
    s.comp1 = comp(-24.0, 12.0, 0.5, 50.0, 8.0, 100.0);
    s.comp2 = comp(-20.0, 4.0, 10.0, 200.0, 2.0, 100.0);
    // fuzz (biased hard clip) is the rage sound; the tone low-pass takes the fizz off the wet part
    s.saturation = SatS { enabled: true, mode: SatType::Fuzz, drive_db: 16.0, mix_pct: 45.0, tone_hz: 9000.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 200.0, low_db: -2.0, presence_hz: 3000.0, presence_db: 3.0, presence_q: 0.9, air_hz: 10000.0, air_db: 2.0, analog_pct: 40.0, analog_type: AnalogType::Iron };
    s.doubler = DoubleS { enabled: true, amount_pct: 30.0, width_pct: 80.0, delay_ms: 14.0, detune_cents: 9.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::Eighth, time_ms: 220.0, feedback_pct: 35.0, mix_pct: 15.0, pingpong: true, hpf_hz: 400.0, lpf_hz: 5000.0, duck_pct: 60.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 50.0, decay_s: 1.8, predelay_ms: 20.0, damping_hz: 6000.0, hpf_hz: 350.0, mix_pct: 12.0, width_pct: 100.0, duck_pct: 30.0, ..Default::default() };
    s.limiter.drive_db = 4.0;
    // level-matched with the other presets (makeup and limiter drive make it louder; the
    // parallel fuzz is about 1.5 dB quieter than the old crunch)
    s.output_gain_db = -1.0;
    s.smooth = smooth(45.0);
    out.push(preset(
        "Rage Distorted",
        "Aggressiv und verzerrt: harter Autotune, sehr schnelle FET-Kompression mit hoher Ratio und Fuzz – ein schiefer Hard-Clip, der typische Rage-Dreck –, nur zu 45 % parallel beigemischt, damit die Wörter klar bleiben; der Tiefpass bei 9 kHz nimmt der Verzerrung das Kratzige. Die Mitten sind nach vorne geschoben, damit die Stimme durch laute Beats kommt.",
        s,
    ));

    // ------------------------------------------------------------------ Smooth R&B
    let mut s = base();
    s.tune = TuneS { enabled: true, key: Key::C, scale: Scale::Chromatic, retune_ms: 30.0, strength_pct: 100.0, pitch_semi: 0.0, formant_semi: 0.0, humanize_pct: 50.0, flex_pct: 40.0, ..Default::default() };
    s.eq.hpf_hz = 80.0;
    s.eq.mud_hz = 250.0;
    s.eq.mud_db = -2.0;
    s.deesser = DeEssS { enabled: true, freq_hz: 7000.0, threshold_db: -34.0, range_db: 7.0, relative: true };
    s.comp1 = comp(-18.0, 4.0, 5.0, 120.0, 3.0, 100.0);
    s.comp2 = comp(-22.0, 2.5, 20.0, 600.0, 2.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Warm, drive_db: 4.0, mix_pct: 50.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 150.0, low_db: 1.5, presence_hz: 3000.0, presence_db: 1.0, presence_q: 0.8, air_hz: 14000.0, air_db: 4.5, analog_pct: 40.0, analog_type: AnalogType::Tube };
    s.doubler = DoubleS { enabled: true, amount_pct: 20.0, width_pct: 60.0, delay_ms: 16.0, detune_cents: 6.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::Quarter, time_ms: 400.0, feedback_pct: 35.0, mix_pct: 14.0, pingpong: true, hpf_hz: 300.0, lpf_hz: 6000.0, duck_pct: 50.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 60.0, decay_s: 2.4, predelay_ms: 35.0, damping_hz: 8000.0, hpf_hz: 250.0, mix_pct: 18.0, width_pct: 100.0, duck_pct: 20.0, ..Default::default() };
    out.push(preset(
        "Smooth R&B",
        "Warm und seidig: natürliches Tuning mit 30 ms, bei dem Humanize und Flex Vibrato und Runs frei lassen, sanfte Opto-Kompression, etwas mehr Bauch unten und viel glänzende Air oben. Großzügiger Hall mit Pre-Delay, damit die Wörter trotzdem klar bleiben.",
        s,
    ));

    // ------------------------------------------------------------------ Pitched-up digicore
    let mut s = base();
    s.tune = TuneS { enabled: true, key: Key::C, scale: Scale::Chromatic, retune_ms: 0.0, strength_pct: 100.0, pitch_semi: 4.0, formant_semi: 2.0, humanize_pct: 0.0, flex_pct: 0.0, ..Default::default() };
    s.eq.hpf_hz = 140.0;
    s.eq.mud_hz = 320.0;
    s.eq.mud_db = -3.0;
    s.deesser = DeEssS { enabled: true, freq_hz: 7500.0, threshold_db: -36.0, range_db: 9.0, relative: true };
    s.comp1 = comp(-20.0, 6.0, 1.0, 60.0, 4.0, 100.0);
    s.comp2 = comp(-22.0, 3.0, 12.0, 300.0, 2.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Tape, drive_db: 6.0, mix_pct: 55.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 200.0, low_db: -2.0, presence_hz: 4000.0, presence_db: 2.0, presence_q: 0.9, air_hz: 13000.0, air_db: 5.0, analog_pct: 30.0, analog_type: AnalogType::Tube };
    s.doubler = DoubleS { enabled: true, amount_pct: 35.0, width_pct: 90.0, delay_ms: 16.0, detune_cents: 10.0 };
    // stacked layers: an octave left and a fifth right, thin and quiet behind the lead
    s.stack = StackS { enabled: true, semi1: 12.0, level1_pct: 30.0, pan1: -70.0, semi2: 7.0, level2_pct: 20.0, pan2: 70.0, in_key: true, hpf_hz: 250.0, lpf_hz: 12000.0, spread_ms: 18.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::EighthDotted, time_ms: 300.0, feedback_pct: 30.0, mix_pct: 14.0, pingpong: true, hpf_hz: 400.0, lpf_hz: 6000.0, duck_pct: 55.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 55.0, decay_s: 2.0, predelay_ms: 20.0, damping_hz: 7500.0, hpf_hz: 350.0, mix_pct: 15.0, width_pct: 100.0, duck_pct: 25.0, ..Default::default() };
    s.limiter.drive_db = 2.0;
    // level match: the layers add loudness
    s.output_gain_db = -1.0;
    s.smooth = smooth(45.0);
    out.push(preset(
        "Pitched-Up Digicore",
        "Hochgepitchter Digicore-/Hyperpop-Lead: Pitch +4 verschiebt die ganze Melodie um 4 Halbtöne nach oben – sing deshalb 4 Halbtöne tiefer (z. B. FL-Projekt beim Aufnehmen runtertransponieren, Tune-Key = Beat-Tonart minus 4) oder nimm Pitch 0 mit mehr Formant bzw. Pitch +12, dann bleibt alles in der Tonart. Formant +2 für den kleinen, hellen Charakter, harter Tune-Snap, viel Air und breite Doubles. Stack legt leise eine Oktave (links) und eine Quinte (rechts) darüber – der geschichtete Digicore-Sound. Mehr Formant = mehr Chipmunk.",
        s,
    ));

    // ------------------------------------------------------------------ Lo-fi telephone
    let mut s = base();
    s.eq.hpf_hz = 550.0;
    s.eq.lpf_hz = 3200.0;
    s.eq.mid_hz = 1500.0;
    s.eq.mid_db = 4.0;
    s.eq.analog_pct = 70.0;
    s.eq.analog_type = AnalogType::Iron;
    s.eq.mid_q = 1.0;
    s.comp1 = comp(-20.0, 6.0, 3.0, 80.0, 4.0, 100.0);
    s.comp2 = comp(-20.0, 3.0, 10.0, 300.0, 1.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Crunch, drive_db: 10.0, mix_pct: 60.0, ..Default::default() };
    s.delay = DelayS { enabled: true, sync: DelaySync::Eighth, time_ms: 220.0, feedback_pct: 25.0, mix_pct: 15.0, pingpong: true, hpf_hz: 600.0, lpf_hz: 3000.0, duck_pct: 40.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 25.0, decay_s: 0.8, predelay_ms: 10.0, damping_hz: 4000.0, hpf_hz: 500.0, mix_pct: 8.0, width_pct: 80.0, duck_pct: 0.0, ..Default::default() };
    out.push(preset(
        "Lo-Fi Telefon",
        "Telefon-/Radio-Effekt: alles unter 550 Hz und über 3,2 kHz weg, Mitten angehoben und angezerrt. Perfekt für Intros, Bridges oder einzelne Zeilen, die anders klingen sollen.",
        s,
    ));

    // ------------------------------------------------------------------ Dry rap
    let mut s = base();
    s.eq.hpf_hz = 90.0;
    s.eq.mud_hz = 280.0;
    s.eq.mud_db = -3.0;
    s.deesser = DeEssS { enabled: true, freq_hz: 6000.0, threshold_db: -32.0, range_db: 6.0, relative: true };
    s.comp1 = comp(-18.0, 6.0, 2.0, 60.0, 4.0, 100.0);
    s.comp2 = comp(-22.0, 3.0, 15.0, 300.0, 2.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Warm, drive_db: 5.0, mix_pct: 60.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 120.0, low_db: 1.0, presence_hz: 3500.0, presence_db: 2.0, presence_q: 0.9, air_hz: 12000.0, air_db: 2.0, analog_pct: 30.0, analog_type: AnalogType::Iron };
    s.delay = DelayS { enabled: true, sync: DelaySync::Eighth, time_ms: 220.0, feedback_pct: 15.0, mix_pct: 6.0, pingpong: true, hpf_hz: 400.0, lpf_hz: 5000.0, duck_pct: 70.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 25.0, decay_s: 0.9, predelay_ms: 15.0, damping_hz: 7000.0, hpf_hz: 300.0, mix_pct: 6.0, width_pct: 90.0, duck_pct: 30.0, ..Default::default() };
    s.limiter.drive_db = 2.0;
    out.push(preset(
        "Rap Dry & Upfront",
        "Trocken und direkt vorne: kein Tuning, solide Kompression, ein bisschen Wärme und Präsenz. Delay und Hall sind nur ganz leise da, damit die Stimme nicht steril klingt, aber jedes Wort klar bleibt.",
        s,
    ));

    out
}

// =============================================================================================
// Lucy Bedroque · Fête de la Vanille (inspired)
//
// Built from how the EP is described in reviews: bright, airy, ethereal, "washed out" vocals,
// lots of layering, strong but smooth auto-tune ("barely crackles"), lush space, party energy.
// =============================================================================================

/// Shared starting point: smooth hard tune, two-stage compression, tape warmth, big air,
/// wide doubles, ping-pong delay and a large ducked reverb.
fn vanille_base() -> Settings {
    let mut s = base();
    s.gate = GateS { enabled: true, threshold_db: -52.0, range_db: 10.0, attack_ms: 1.0, hold_ms: 60.0, release_ms: 220.0, ..Default::default() };
    s.tune = TuneS { enabled: true, key: Key::C, scale: Scale::Chromatic, retune_ms: 8.0, strength_pct: 100.0, pitch_semi: 0.0, formant_semi: 0.0, humanize_pct: 20.0, flex_pct: 0.0, ..Default::default() };
    s.eq.hpf_hz = 120.0;
    s.eq.mud_hz = 300.0;
    s.eq.mud_db = -3.0;
    s.eq.mud_q = 1.2;
    s.eq.mid_hz = 1000.0;
    s.eq.mid_db = -1.5;
    s.eq.mid_q = 1.4;
    s.deesser = DeEssS { enabled: true, freq_hz: 7200.0, threshold_db: -36.0, range_db: 9.0, relative: true };
    s.comp1 = comp(-20.0, 5.0, 2.5, 75.0, 4.0, 100.0);
    s.comp2 = comp(-24.0, 3.0, 15.0, 500.0, 2.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Tape, drive_db: 5.0, mix_pct: 45.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 180.0, low_db: -1.5, presence_hz: 3200.0, presence_db: 1.5, presence_q: 0.8, air_hz: 12500.0, air_db: 5.5, analog_pct: 35.0, analog_type: AnalogType::Tube };
    s.doubler = DoubleS { enabled: true, amount_pct: 45.0, width_pct: 95.0, delay_ms: 20.0, detune_cents: 11.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::Quarter, time_ms: 400.0, feedback_pct: 38.0, mix_pct: 20.0, pingpong: true, hpf_hz: 400.0, lpf_hz: 5000.0, duck_pct: 55.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 78.0, decay_s: 3.4, predelay_ms: 30.0, damping_hz: 7500.0, hpf_hz: 350.0, mix_pct: 25.0, width_pct: 100.0, duck_pct: 25.0, ..Default::default() };
    s.limiter.drive_db = 1.5;
    // much air on hard-tuned vocals: keep single frequencies from whistling
    s.smooth = smooth(40.0);
    // the EP's stacked voices
    s.stack = layers(20.0, 14.0);
    s
}

fn vanille() -> Vec<Preset> {
    const ARTIST: &str = "Lucy Bedroque";
    let mut out = Vec::new();

    // ------------------------------------------------------------------ whole EP
    out.push(Preset {
        label: "Fête de la Vanille – EP-Sound".into(),
        spec: ChainSpec {
            name: format!("Fête de la Vanille · {ARTIST} Style"),
            explanation: "Angelehnt an den Sound der ganzen EP, so wie er beschrieben wird: hell, luftig und ätherisch, die Vocals leicht „washed out“, mit vielen geschichteten Stimmen (oft mit Imogen Heap verglichen) und starkem, aber glattem Autotune. Die Chain: schnelles, weiches Tuning (8 ms, Humanize 20 % für lange Töne), zwei Kompressoren, Tape-Wärme, viel Air ab 12,5 kHz, breite Doubles, 1/4-Ping-Pong und ein großer Hall, die beim Singen abtauchen. Stack legt leise Oktave und Quinte dazu, Smooth hält die Höhen weich. Tipp: Für echte Lucy-Harmonien zusätzlich Backings einsingen.".into(),
            settings: vanille_base(),
            ..Default::default()
        },
    });

    // ------------------------------------------------------------------ 1 · I Am, She Is, We Are
    let mut s = vanille_base();
    s.tune.retune_ms = 6.0;
    s.deesser.range_db = 10.0;
    s.comp1 = comp(-20.0, 6.0, 2.0, 70.0, 4.5, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Warm, drive_db: 5.0, mix_pct: 50.0, ..Default::default() };
    s.tone.presence_hz = 3500.0;
    s.tone.presence_db = 2.5;
    s.tone.air_hz = 12000.0;
    s.tone.air_db = 7.0;
    s.doubler.amount_pct = 40.0;
    s.smooth.amount_pct = 50.0;
    s.delay.sync = DelaySync::EighthDotted;
    s.delay.feedback_pct = 32.0;
    s.delay.mix_pct = 16.0;
    s.reverb.size_pct = 65.0;
    s.reverb.decay_s = 2.6;
    s.reverb.mix_pct = 20.0;
    s.limiter.drive_db = 2.0;
    out.push(styled(
        "I Am, She Is, We Are",
        ARTIST,
        "Der Opener wird in Reviews mit einem Wort beschrieben: Helligkeit – hübscher, reiner Gesang mit Party-Feeling. Darum die meiste Air aller Lucy-Presets (+7 dB ab 12 kHz), mehr Präsenz, Warm-Sättigung für Energie und ein schnelles, weiches Tuning (6 ms). Smooth (50 %) hält das viele Air weich, Stack legt leise Oktave und Quinte dazu. Dotted-1/8-Delay für Bounce, eher kurzer Hall. Tipp: Im Song gibt es einen kleinen Tonartwechsel – mit Skala „Chromatisch“ folgt das Tuning von selbst; mit fester Tonart musst du sie an der Stelle umstellen.",
        s,
    ));

    // ------------------------------------------------------------------ 2 · How to Pretend
    let mut s = vanille_base();
    s.tune.retune_ms = 12.0;
    s.comp1 = comp(-18.0, 4.0, 4.0, 90.0, 3.5, 100.0);
    s.comp2 = comp(-24.0, 3.0, 20.0, 650.0, 2.5, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Tape, drive_db: 4.0, mix_pct: 40.0, ..Default::default() };
    s.tone.low_hz = 200.0;
    s.tone.low_db = -2.0;
    s.tone.presence_hz = 3000.0;
    s.tone.presence_db = 1.0;
    s.tone.air_hz = 13000.0;
    s.tone.air_db = 6.0;
    s.doubler = DoubleS { enabled: true, amount_pct: 50.0, width_pct: 100.0, delay_ms: 22.0, detune_cents: 12.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::Quarter, time_ms: 630.0, feedback_pct: 45.0, mix_pct: 24.0, pingpong: true, hpf_hz: 450.0, lpf_hz: 4500.0, duck_pct: 55.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 85.0, decay_s: 4.5, predelay_ms: 35.0, damping_hz: 6500.0, hpf_hz: 350.0, mix_pct: 30.0, width_pct: 100.0, duck_pct: 25.0, throw_pct: 40.0 };
    // the last word of each phrase floats away
    s.delay.throw_pct = 60.0;
    s.delay.throw_beats = 2.0;
    s.stack = layers(26.0, 18.0);
    s.limiter.drive_db = 1.0;
    out.push(styled(
        "How to Pretend",
        ARTIST,
        "Der meistgehörte Song der EP. Die Vocals werden als ätherisch beschrieben, wie eine ruhige Trance, in der man schwebt. Darum ein weiches Tuning (12 ms), sanftere Kompression, Tape-Wärme, viel Air und der größte Raum aller Presets: 4,5 s Hall mit 30 % Mix plus 1/4-Ping-Pong mit langen Wiederholungen – beides duckt, solange du singst; am Phrasenende wirft ein Throw das letzte Wort in den Raum. Stack legt Oktave und Quinte dazu. Das Original steht laut Tunebat in D-Dur bei rund 95 BPM; für deinen eigenen Beat lieber analysieren und auf „Tonart“ klicken.",
        s,
    ));

    // ------------------------------------------------------------------ 3 · Mimosa
    let mut s = vanille_base();
    s.tune.retune_ms = 5.0;
    s.comp1 = comp(-20.0, 6.0, 2.0, 65.0, 4.5, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Warm, drive_db: 5.0, mix_pct: 45.0, ..Default::default() };
    s.tone.presence_hz = 3400.0;
    s.tone.presence_db = 2.0;
    s.tone.air_hz = 12000.0;
    s.tone.air_db = 5.0;
    s.doubler.amount_pct = 32.0;
    s.doubler.width_pct = 85.0;
    s.delay = DelayS { enabled: true, sync: DelaySync::Eighth, time_ms: 250.0, feedback_pct: 30.0, mix_pct: 15.0, pingpong: true, hpf_hz: 450.0, lpf_hz: 5500.0, duck_pct: 60.0, ..Default::default() };
    s.reverb.size_pct = 60.0;
    s.reverb.decay_s = 2.2;
    s.reverb.mix_pct = 18.0;
    s.reverb.duck_pct = 30.0;
    // direct and playful: no layers, a short throw instead
    s.stack = StackS::default();
    s.delay.throw_pct = 40.0;
    s.limiter.drive_db = 2.0;
    out.push(styled(
        "Mimosa",
        ARTIST,
        "Mimosa wird vor allem für den catchy Flow und das nostalgische Gefühl gelobt, zum Vocal-Sound selbst gibt es kaum Beschreibungen. Das Preset ist deshalb aus dem EP-Sound abgeleitet, nur direkter und verspielter: schnelles Tuning (5 ms), weniger Doubles, damit der Flow klar bleibt, 1/8-Ping-Pong für Bounce mit kurzem Throw am Phrasenende und ein mittlerer, heller Raum. Ist es dir zu trocken, zieh den Hall-Mix Richtung 25 %.",
        s,
    ));

    // ------------------------------------------------------------------ 4 · Hot Boy
    let mut s = vanille_base();
    s.gate.enabled = false;
    s.tune.retune_ms = 2.0;
    s.eq.mud_db = -3.5;
    s.eq.mid_hz = 1800.0;
    s.eq.mid_db = 1.5;
    s.eq.analog_pct = 30.0;
    s.eq.mid_q = 1.0;
    s.deesser.threshold_db = -34.0;
    s.deesser.range_db = 8.0;
    s.comp1 = comp(-22.0, 8.0, 1.0, 50.0, 6.0, 100.0);
    s.comp2 = comp(-22.0, 3.0, 10.0, 250.0, 2.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Warm, drive_db: 8.0, mix_pct: 55.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 180.0, low_db: -1.0, presence_hz: 3500.0, presence_db: 3.0, presence_q: 0.9, air_hz: 12000.0, air_db: 4.5, analog_pct: 30.0, analog_type: AnalogType::Tube };
    s.doubler = DoubleS { enabled: true, amount_pct: 30.0, width_pct: 80.0, delay_ms: 15.0, detune_cents: 9.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::Eighth, time_ms: 250.0, feedback_pct: 25.0, mix_pct: 12.0, pingpong: true, hpf_hz: 450.0, lpf_hz: 5000.0, duck_pct: 70.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 50.0, decay_s: 1.8, predelay_ms: 20.0, damping_hz: 7500.0, hpf_hz: 350.0, mix_pct: 13.0, width_pct: 100.0, duck_pct: 35.0, ..Default::default() };
    s.limiter.drive_db = 3.0;
    s.stack = StackS::default();
    s.output_gain_db = -1.5; // level match
    out.push(styled(
        "Hot Boy",
        ARTIST,
        "Der kürzeste und wildeste Track: halb Rap, halb Indietronica, schnelle Zeilen, tanzbar, am Ende mit hochfliegenden Vocals. Darum ist die Chain direkter: härteres Tuning (2 ms), kräftige FET-Kompression, Warm-Sättigung und mehr Mitten und Präsenz, damit schnelle Silben durchkommen. Weniger Doubles, kurzes 1/8-Delay und ein kleinerer Raum, der stark duckt. Das Gate ist aus, damit Atmer drin bleiben (im Song gibt es sogar einen Atem-Part vor dem Drop). Tipp: Für den Schluss den Hall-Mix auf etwa 25 % automatisieren.",
        s,
    ));

    // ------------------------------------------------------------------ 5 · Knot Me
    let mut s = vanille_base();
    s.tune.retune_ms = 4.0;
    s.eq.hpf_hz = 90.0;
    s.eq.mud_hz = 280.0;
    s.eq.mud_db = -2.5;
    s.comp1 = comp(-20.0, 5.0, 3.0, 80.0, 4.0, 100.0);
    s.comp2 = comp(-24.0, 3.0, 20.0, 600.0, 2.0, 100.0);
    s.tone.low_hz = 150.0;
    s.tone.low_db = 0.0;
    s.tone.presence_hz = 3000.0;
    s.tone.presence_db = 2.0;
    s.tone.air_db = 5.0;
    s.doubler = DoubleS { enabled: true, amount_pct: 45.0, width_pct: 95.0, delay_ms: 20.0, detune_cents: 9.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::QuarterDotted, time_ms: 560.0, feedback_pct: 40.0, mix_pct: 20.0, pingpong: true, hpf_hz: 400.0, lpf_hz: 4800.0, duck_pct: 60.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 80.0, decay_s: 3.8, predelay_ms: 30.0, damping_hz: 7000.0, hpf_hz: 300.0, mix_pct: 26.0, width_pct: 100.0, duck_pct: 30.0, ..Default::default() };
    s.delay.throw_pct = 60.0;
    out.push(styled(
        "Knot Me",
        ARTIST,
        "Hier singt Lucy in einer tieferen Lage; Hörer beschreiben die Vocals als engelhaft, mit starkem Autotune, das gerade so nicht knackt. Darum mehr Körper als bei den anderen Lucy-Presets (Low-Cut erst bei 90 Hz, unten nichts abgesenkt) und schnelles Tuning mit 4 ms – knackt es bei dir zu sehr, Humanize hochdrehen oder auf 6–8 ms gehen. Breite Doubles, leise Oktave und Quinte aus dem Stack und ein großer Hall fürs Epische. Tipp: Im Breakdown bleibt im Song nur die Stimme übrig – der Delay-Throw am Phrasenende (Dotted-1/4) füllt genau solche Lücken.",
        s,
    ));

    // ------------------------------------------------------------------ 6 · Pretty Peach
    let mut s = vanille_base();
    s.tune.retune_ms = 14.0;
    s.comp1 = comp(-18.0, 4.0, 4.0, 90.0, 3.5, 100.0);
    s.comp2 = comp(-24.0, 3.0, 20.0, 600.0, 2.5, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Warm, drive_db: 4.0, mix_pct: 40.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 160.0, low_db: 0.5, presence_hz: 3000.0, presence_db: 1.5, presence_q: 0.8, air_hz: 14000.0, air_db: 4.5, analog_pct: 40.0, analog_type: AnalogType::Tube };
    s.doubler = DoubleS { enabled: true, amount_pct: 35.0, width_pct: 85.0, delay_ms: 18.0, detune_cents: 8.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::Quarter, time_ms: 400.0, feedback_pct: 35.0, mix_pct: 18.0, pingpong: true, hpf_hz: 400.0, lpf_hz: 5500.0, duck_pct: 55.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 70.0, decay_s: 3.0, predelay_ms: 40.0, damping_hz: 8000.0, hpf_hz: 300.0, mix_pct: 22.0, width_pct: 100.0, duck_pct: 25.0, throw_pct: 40.0 };
    s.stack = layers(14.0, 0.0);
    s.smooth.amount_pct = 30.0;
    s.limiter.drive_db = 1.0;
    out.push(styled(
        "Pretty Peach",
        ARTIST,
        "Der Closer der EP. Zum Vocal-Sound von Pretty Peach gibt es kaum konkrete Beschreibungen, deshalb ist das Preset aus dem Gesamtsound abgeleitet und als süße, warme Variante gedacht: natürlicheres Tuning (14 ms), weiche Kompression, Warm-Sättigung, etwas mehr Bauch und seidige Air ganz oben. Eine leise Oktave darüber, großer Raum mit langem Pre-Delay, der am Phrasenende aufgeht. Willst du näher ans Original, sag der KI nach dem Anhören z. B. „heller“ oder „mehr Hall“.",
        s,
    ));

    out
}

// =============================================================================================
// che (inspired)
//
// REST IN BASS is described as pure rage: screaming, heavily auto-tuned vocals "caked with
// effects", punchy compression, distortion over blown-out 808s. Para'dies is more melodic.
// =============================================================================================

/// Shared starting point: tight gate, 0 ms tune, crushing FET, parallel crunch, thin low end
/// for the 808s, mids pushed forward, short ducked space and a driven limiter.
fn che_base() -> Settings {
    let mut s = base();
    s.gate = GateS { enabled: true, threshold_db: -46.0, range_db: 20.0, attack_ms: 0.5, hold_ms: 40.0, release_ms: 120.0, ..Default::default() };
    s.tune = TuneS { enabled: true, key: Key::C, scale: Scale::Chromatic, retune_ms: 0.0, strength_pct: 100.0, pitch_semi: 0.0, formant_semi: 0.0, humanize_pct: 0.0, flex_pct: 0.0, ..Default::default() };
    s.eq.hpf_hz = 150.0;
    s.eq.mud_hz = 300.0;
    s.eq.mud_db = -4.0;
    s.eq.mud_q = 1.0;
    s.eq.mid_hz = 1900.0;
    s.eq.mid_db = 2.5;
    s.eq.analog_pct = 50.0;
    s.eq.analog_type = AnalogType::Iron;
    s.eq.mid_q = 1.0;
    s.deesser = DeEssS { enabled: true, freq_hz: 6500.0, threshold_db: -30.0, range_db: 8.0, relative: true };
    s.comp1 = comp(-26.0, 12.0, 0.5, 40.0, 9.0, 100.0);
    s.comp2 = comp(-20.0, 4.0, 5.0, 150.0, 2.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Crunch, drive_db: 18.0, mix_pct: 55.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 220.0, low_db: -3.0, presence_hz: 3000.0, presence_db: 3.5, presence_q: 0.9, air_hz: 10000.0, air_db: 2.5, analog_pct: 40.0, analog_type: AnalogType::Iron };
    s.doubler = DoubleS { enabled: true, amount_pct: 28.0, width_pct: 75.0, delay_ms: 13.0, detune_cents: 9.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::Eighth, time_ms: 220.0, feedback_pct: 30.0, mix_pct: 12.0, pingpong: true, hpf_hz: 450.0, lpf_hz: 5500.0, duck_pct: 65.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 45.0, decay_s: 1.4, predelay_ms: 15.0, damping_hz: 6500.0, hpf_hz: 400.0, mix_pct: 9.0, width_pct: 100.0, duck_pct: 40.0, ..Default::default() };
    s.limiter = LimS { enabled: true, drive_db: 5.0, ceiling_db: -1.0, release_ms: 40.0 };
    // level match: heavy makeup, crunch and limiter drive make these chains louder than the
    // other presets (measured with `preset_levels`; the trim sits before the limiter)
    s.output_gain_db = -4.0;
    // distortion and pushed mids: take the piercing spots out, the dirt stays
    s.smooth = smooth(45.0);
    s
}

fn che() -> Vec<Preset> {
    const ARTIST: &str = "che";
    let mut out = Vec::new();

    // ------------------------------------------------------------------ MARCELINE
    let mut s = che_base();
    s.eq.mid_db = 2.0;
    s.eq.analog_pct = 50.0;
    s.comp1 = comp(-24.0, 10.0, 0.8, 50.0, 8.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Crunch, drive_db: 12.0, mix_pct: 35.0, ..Default::default() };
    s.tone.presence_hz = 3200.0;
    s.tone.presence_db = 3.0;
    s.tone.air_hz = 11000.0;
    s.tone.air_db = 3.0;
    s.doubler.amount_pct = 30.0;
    s.delay = DelayS { enabled: true, sync: DelaySync::Quarter, time_ms: 400.0, feedback_pct: 35.0, mix_pct: 14.0, pingpong: true, hpf_hz: 450.0, lpf_hz: 5000.0, duck_pct: 65.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 60.0, decay_s: 2.4, predelay_ms: 20.0, damping_hz: 6500.0, hpf_hz: 400.0, mix_pct: 16.0, width_pct: 100.0, duck_pct: 40.0, ..Default::default() };
    s.delay.throw_pct = 45.0;
    s.limiter.drive_db = 4.0;
    out.push(styled(
        "MARCELINE",
        ARTIST,
        "Auf REST IN BASS gilt MARCELINE als der Moment, in dem che das Chaos etwas runterfährt und mehr Atmosphäre baut; die Stimme ist klarer als auf den anderen Tracks, aber immer noch aggressiv getunt. Darum: hartes Tuning (0 ms), kräftige FET-Kompression, aber nur dosierte Crunch-Verzerrung (12 dB, 35 % parallel), damit die Wörter verständlich bleiben. Mehr Raum als bei typischen Rage-Vocals: 1/4-Delay mit Throw am Phrasenende und mittelgroßer Hall. Low-Cut bei 150 Hz lässt den 808s Platz. Tipp: Tonart vom Beat übernehmen (analysieren, dann auf „Tonart“ klicken), dann ist der Autotune-Snap am deutlichsten.",
        s,
    ));

    // ------------------------------------------------------------------ BA$$
    let mut s = che_base();
    s.eq.hpf_hz = 160.0;
    s.comp1 = comp(-28.0, 14.0, 0.3, 35.0, 10.0, 100.0);
    s.comp2 = comp(-22.0, 5.0, 3.0, 120.0, 3.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Fuzz, drive_db: 20.0, mix_pct: 50.0, tone_hz: 8500.0, ..Default::default() };
    s.tone.presence_db = 3.0;
    s.tone.air_hz = 11000.0;
    s.tone.air_db = 3.5;
    s.doubler = DoubleS { enabled: true, amount_pct: 35.0, width_pct: 85.0, delay_ms: 14.0, detune_cents: 10.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::QuarterDotted, time_ms: 560.0, feedback_pct: 40.0, mix_pct: 16.0, pingpong: true, hpf_hz: 450.0, lpf_hz: 5000.0, duck_pct: 60.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 70.0, decay_s: 2.8, predelay_ms: 15.0, damping_hz: 6000.0, hpf_hz: 400.0, mix_pct: 18.0, width_pct: 100.0, duck_pct: 45.0, ..Default::default() };
    s.limiter = LimS { enabled: true, drive_db: 7.0, ceiling_db: -1.0, release_ms: 30.0 };
    out.push(styled(
        "BA$$",
        ARTIST,
        "Der Closer von REST IN BASS: ein verträumtes Beach-House-Sample unter Schichten von verkohlter Kompression und verzerrten Bässen, darüber der melodische che. Darum die härteste Chain: zwei Kompressoren am Anschlag, Fuzz mit 20 dB Drive, und der Limiter fährt 7 dB rein – absichtlich gequetscht und „fried“; Smooth nimmt nur das Schrille raus. Dotted-1/4-Delay und ein größerer Hall bringen das Verträumte zurück, ducken aber stark, solange du rappst. Low-Cut bei 160 Hz, weil der Bass im Beat alles darunter braucht. Klingt es dir zu kaputt, zuerst den Sättigungs-Mix auf etwa 35 % runter.",
        s,
    ));

    // ------------------------------------------------------------------ Tell U Sum
    let mut s = che_base();
    s.gate.range_db = 15.0;
    s.tune.retune_ms = 2.0;
    s.eq.hpf_hz = 130.0;
    s.eq.mud_db = -3.0;
    s.eq.mid_hz = 1600.0;
    s.eq.mid_db = 1.5;
    s.eq.analog_pct = 30.0;
    s.comp1 = comp(-22.0, 8.0, 1.0, 50.0, 7.0, 100.0);
    s.comp2 = comp(-22.0, 3.0, 10.0, 250.0, 2.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Crunch, drive_db: 12.0, mix_pct: 30.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 200.0, low_db: -2.0, presence_hz: 3200.0, presence_db: 2.5, presence_q: 0.9, air_hz: 12000.0, air_db: 5.0, analog_pct: 35.0, analog_type: AnalogType::Tube };
    s.doubler = DoubleS { enabled: true, amount_pct: 35.0, width_pct: 90.0, delay_ms: 16.0, detune_cents: 10.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::EighthDotted, time_ms: 330.0, feedback_pct: 35.0, mix_pct: 18.0, pingpong: true, hpf_hz: 400.0, lpf_hz: 6000.0, duck_pct: 55.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 60.0, decay_s: 2.2, predelay_ms: 25.0, damping_hz: 8000.0, hpf_hz: 350.0, mix_pct: 16.0, width_pct: 100.0, duck_pct: 30.0, ..Default::default() };
    s.stack = layers(15.0, 0.0);
    s.delay.throw_pct = 50.0;
    s.limiter.drive_db = 3.0;
    s.output_gain_db = -3.0;
    out.push(styled(
        "Tell U Sum",
        ARTIST,
        "Tell U Sum (Para'dies, 2026) ist fokussierter und melodischer als die REST-IN-BASS-Tracks: sehnsüchtig und sommerlich, mit Akkordeon-Loop von CXO, aber immer noch mit diesem Sprudeln im Kopf. Darum etwas weicheres Tuning (2 ms statt 0), weniger Kompression und Verzerrung – Crunch nur 30 % parallel als „Fizz“ obendrauf. Dafür mehr Air (+5 dB), breitere Doubles, eine leise Oktave darüber, ein Dotted-1/8-Delay mit Throw am Phrasenende und ein offener, heller Raum. Tipp: Der beste che-Startpunkt zum Singen; für Rap-Parts Tune auf 0 ms stellen.",
        s,
    ));

    out
}

// =============================================================================================
// Pz' (inspired)
//
// "Havana" (1 Jan 2026, prod. rue.de.sevres) is described as a dreamy beat (mellow piano,
// fluttering synth, an odd vocal sample, chill but punchy drums) under a patient, clear delivery
// whose lines cut cleanly through. Tunebat lists C major at 130 BPM; listeners call his voice
// nasal, with a melodic, pop-tinged sense for hooks.
// =============================================================================================

fn pz() -> Vec<Preset> {
    const ARTIST: &str = "Pz'";
    let mut out = Vec::new();

    // ------------------------------------------------------------------ Havana
    let mut s = base();
    s.gate = GateS { enabled: true, threshold_db: -48.0, range_db: 12.0, attack_ms: 1.0, hold_ms: 50.0, release_ms: 150.0, ..Default::default() };
    s.tune = TuneS { enabled: true, key: Key::C, scale: Scale::Major, retune_ms: 8.0, strength_pct: 90.0, pitch_semi: 0.0, formant_semi: 0.0, humanize_pct: 20.0, flex_pct: 10.0, ..Default::default() };
    s.eq.hpf_hz = 110.0;
    s.eq.mud_hz = 300.0;
    s.eq.mud_db = -3.0;
    s.eq.mid_hz = 1300.0;
    s.eq.mid_db = 1.5;
    s.eq.analog_pct = 30.0;
    s.eq.mid_q = 1.2;
    s.deesser = DeEssS { enabled: true, freq_hz: 6800.0, threshold_db: -32.0, range_db: 7.0, relative: true };
    s.comp1 = comp(-20.0, 5.0, 2.0, 70.0, 4.5, 100.0);
    s.comp2 = comp(-22.0, 3.0, 15.0, 400.0, 2.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Warm, drive_db: 5.0, mix_pct: 45.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 160.0, low_db: 0.0, presence_hz: 3500.0, presence_db: 2.5, presence_q: 0.9, air_hz: 12000.0, air_db: 3.5, analog_pct: 30.0, analog_type: AnalogType::Tube };
    s.doubler = DoubleS { enabled: true, amount_pct: 18.0, width_pct: 70.0, delay_ms: 14.0, detune_cents: 7.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::Quarter, time_ms: 460.0, feedback_pct: 30.0, mix_pct: 14.0, pingpong: true, hpf_hz: 400.0, lpf_hz: 4800.0, duck_pct: 65.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 60.0, decay_s: 2.2, predelay_ms: 35.0, damping_hz: 7000.0, hpf_hz: 350.0, mix_pct: 15.0, width_pct: 100.0, duck_pct: 35.0, ..Default::default() };
    s.delay.throw_pct = 45.0;
    s.smooth = smooth(35.0);
    s.limiter.drive_db = 2.0;
    out.push(styled(
        "Havana",
        ARTIST,
        "Havana (Neujahr 2026, prod. rue.de.sevres) lebt vom Kontrast: Der Beat ist verträumt – sanftes Piano, flatternder Synth, ein schräges Vocal-Sample –, Pz' liefert darüber geduldig und klar, jede Zeile schneidet sauber durch. Darum steht die Stimme vorn: Tuning in C-Dur (laut Tunebat, 130 BPM) mit 8 ms, etwas Mitten bei 1,3 kHz für den leicht nasalen Fokus, zwei Kompressoren und nur wenig Double. Das Verträumte kommt aus 1/4-Delay und Hall mit 35 ms Pre-Delay, die beim Rappen abtauchen; am Zeilenende wirft ein Throw das letzte Wort raus. Smooth glättet die nasale Schärfe. Auf einem anderen Beat: analysieren und auf „Tonart“ klicken. Mehr Snap: Tune auf 2–4 ms und Humanize auf 0.",
        s,
    ));

    out
}

// =============================================================================================
// Nine Vicious (measured)
//
// "My Speakers": the vocal was separated from the record and measured (18-100 s). 135 BPM,
// D# minor, notes within 1 cent of the grid (hard tune), nearly mono (sides 20 dB down), one
// clear echo at 889 ms = 1/2 note (-17.5 dB, dark above 4.5 kHz, about 28 % feedback, centred),
// hardly any reverb, thin below 200 Hz and 6-8 dB more top than an average voice. The chain was
// set by rendering an evened-out vocal through it until tone, echo and width matched.
// =============================================================================================

fn nine_vicious() -> Vec<Preset> {
    const ARTIST: &str = "Nine Vicious";
    let mut s = base();
    s.gate = GateS { enabled: true, threshold_db: -46.0, range_db: 16.0, attack_ms: 0.5, hold_ms: 40.0, release_ms: 120.0, ..Default::default() };
    s.tune = TuneS { enabled: true, key: Key::Ds, scale: Scale::Minor, retune_ms: 0.0, strength_pct: 100.0, ..Default::default() };
    s.eq.hpf_hz = 150.0;
    s.eq.mud_hz = 300.0;
    s.eq.mud_db = -3.0;
    s.eq.mud_q = 1.0;
    s.eq.mid_hz = 1500.0;
    s.eq.mid_db = 3.0;
    s.eq.mid_q = 0.8;
    s.eq.analog_pct = 25.0;
    s.deesser = DeEssS { enabled: true, freq_hz: 7000.0, threshold_db: -30.0, range_db: 5.0, relative: true };
    s.comp1 = comp(-22.0, 4.5, 3.0, 60.0, 5.0, 100.0);
    s.comp2 = comp(-22.0, 2.5, 10.0, 200.0, 2.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Warm, drive_db: 7.0, mix_pct: 50.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 170.0, low_db: -5.0, presence_hz: 3800.0, presence_db: 4.0, presence_q: 0.7, air_hz: 10000.0, air_db: 9.0, analog_pct: 35.0, analog_type: AnalogType::Tube };
    s.smooth = smooth(30.0);
    s.doubler = DoubleS { enabled: true, amount_pct: 10.0, width_pct: 60.0, delay_ms: 14.0, detune_cents: 6.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::Half, time_ms: 889.0, feedback_pct: 28.0, mix_pct: 16.0, pingpong: false, hpf_hz: 200.0, lpf_hz: 5000.0, duck_pct: 0.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 30.0, decay_s: 0.8, predelay_ms: 10.0, damping_hz: 7000.0, hpf_hz: 400.0, mix_pct: 4.0, width_pct: 60.0, duck_pct: 20.0, ..Default::default() };
    s.limiter = LimS { enabled: true, drive_db: 1.5, ceiling_db: -1.0, release_ms: 40.0 };
    s.output_gain_db = -2.0;
    vec![styled(
        "My Speakers",
        ARTIST,
        "Direkt an der Stimme aus „My Speakers“ gemessen (135 BPM, D#-Moll). Der Tune sitzt hart auf dem Ton (0 ms). Die Stimme ist fast mono, unten dünn und oben sehr hell: Low Cut bei 150 Hz, viel Mitten, Presence und Air. Das Markenzeichen ist ein einzelnes dunkles Echo in der Mitte, genau eine halbe Note später (889 ms), das auch beim Rappen weiterläuft; Hall ist kaum da. Kompression und Sättigung sind nach Gefühl gesetzt, die lassen sich am fertigen Song nicht messen. Auf einem anderen Beat: analysieren und auf „Tonart“ klicken. Zu scharf? Air auf 6 dB runter. Echo zu voll? Delay-Mix auf 10 %.",
        s,
    )]
}

// =============================================================================================
// Ad-libs: thinner and wider than a lead, each with its own effect, so they stand apart from it
// =============================================================================================

/// Shared starting point: no low end, firm compression, no doubles yet.
fn adlib_base() -> Settings {
    let mut s = base();
    s.gate = GateS { enabled: true, threshold_db: -46.0, range_db: 18.0, attack_ms: 1.0, hold_ms: 40.0, release_ms: 120.0, ..Default::default() };
    s.tune = TuneS { enabled: true, key: Key::C, scale: Scale::Chromatic, retune_ms: 4.0, strength_pct: 100.0, ..Default::default() };
    s.eq.hpf_hz = 180.0;
    s.eq.mud_hz = 320.0;
    s.eq.mud_db = -3.0;
    s.deesser = DeEssS { enabled: true, freq_hz: 6800.0, threshold_db: -34.0, range_db: 8.0, relative: true };
    s.comp1 = comp(-22.0, 6.0, 1.5, 60.0, 5.0, 100.0);
    s.tone = ToneS { enabled: true, low_hz: 220.0, low_db: -3.0, presence_hz: 3500.0, presence_db: 2.0, presence_q: 0.9, air_hz: 12000.0, air_db: 3.0, analog_pct: 25.0, analog_type: AnalogType::Tube };
    s
}

fn adlib_delay(sync: DelaySync, feedback: f32, mix: f32) -> DelayS {
    DelayS { enabled: true, sync, time_ms: 300.0, feedback_pct: feedback, mix_pct: mix, pingpong: true, hpf_hz: 500.0, lpf_hz: 5000.0, duck_pct: 30.0, ..Default::default() }
}

fn adlib_hall(size: f32, decay: f32, mix: f32) -> ReverbS {
    ReverbS { enabled: true, size_pct: size, decay_s: decay, predelay_ms: 15.0, damping_hz: 7000.0, hpf_hz: 400.0, mix_pct: mix, width_pct: 100.0, duck_pct: 10.0, ..Default::default() }
}

fn adlibs() -> Vec<Preset> {
    let mut out = Vec::new();

    let mut s = base();
    s.tune = TuneS { enabled: true, key: Key::C, scale: Scale::Chromatic, retune_ms: 0.0, strength_pct: 100.0, pitch_semi: 0.0, formant_semi: 0.0, humanize_pct: 0.0, flex_pct: 0.0, ..Default::default() };
    s.eq.hpf_hz = 160.0;
    s.eq.mud_hz = 350.0;
    s.eq.mud_db = -3.0;
    s.deesser = DeEssS { enabled: true, freq_hz: 7000.0, threshold_db: -34.0, range_db: 8.0, relative: true };
    s.comp1 = comp(-20.0, 6.0, 2.0, 70.0, 4.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Warm, drive_db: 8.0, mix_pct: 60.0, ..Default::default() };
    s.tone = ToneS { enabled: true, low_hz: 200.0, low_db: -3.0, presence_hz: 3500.0, presence_db: 2.0, presence_q: 0.9, air_hz: 12000.0, air_db: 3.0, analog_pct: 25.0, analog_type: AnalogType::Tube };
    s.doubler = DoubleS { enabled: true, amount_pct: 60.0, width_pct: 100.0, delay_ms: 20.0, detune_cents: 14.0 };
    s.delay = DelayS { enabled: true, sync: DelaySync::Eighth, time_ms: 220.0, feedback_pct: 30.0, mix_pct: 20.0, pingpong: true, hpf_hz: 500.0, lpf_hz: 5000.0, duck_pct: 30.0, ..Default::default() };
    s.reverb = ReverbS { enabled: true, size_pct: 40.0, decay_s: 1.5, predelay_ms: 15.0, damping_hz: 7000.0, hpf_hz: 400.0, mix_pct: 15.0, width_pct: 100.0, duck_pct: 10.0, ..Default::default() };
    out.push(preset(
        "Ad-Libs Wide",
        "Für Ad-Libs und Backings: dünner gemacht (Low-Cut 160 Hz, weniger Bass), stark gedoppelt und ganz breit, damit sie um den Lead herum sitzen statt ihn zu verdecken. Mehr Delay als beim Lead, weil Ad-Libs davon leben.",
        s,
    ));

    // ------------------------------------------------------------------ phone
    let mut s = adlib_base();
    s.fx1 = FxS { amount_pct: 70.0, color_pct: 40.0, ..FxType::Phone.start() };
    s.delay = adlib_delay(DelaySync::Eighth, 35.0, 22.0);
    s.reverb = adlib_hall(25.0, 0.8, 8.0);
    s.output_gain_db = 0.0;
    out.push(preset(
        "Telefon-Ruf",
        "Klingt wie aus dem Handy: nur Mitten, leicht angezerrt, mit 1/8-Echo. Setzt sich klar vom Lead ab, ohne ihm Platz zu nehmen. Mehr Dreck: Effekt-Fenster, Regler „Dreck“.",
        s,
    ));

    // ------------------------------------------------------------------ rage shout
    let mut s = adlib_base();
    s.tune.retune_ms = 0.0;
    s.comp1 = comp(-26.0, 12.0, 0.5, 40.0, 7.0, 100.0);
    s.saturation = SatS { enabled: true, mode: SatType::Fuzz, drive_db: 18.0, mix_pct: 45.0, tone_hz: 8000.0, ..Default::default() };
    s.smooth = smooth(50.0);
    s.fx1 = FxS { amount_pct: 45.0, ..FxType::Ott.start() };
    s.doubler = DoubleS { enabled: true, amount_pct: 45.0, width_pct: 100.0, delay_ms: 14.0, detune_cents: 12.0 };
    s.delay = adlib_delay(DelaySync::QuarterDotted, 40.0, 20.0);
    s.reverb = adlib_hall(45.0, 1.6, 12.0);
    s.limiter.drive_db = 3.0;
    s.output_gain_db = 1.0;
    out.push(preset(
        "Rage-Schrei",
        "Für Schreie und kurze „ey“, „what“: Fuzz, OTT und harte Kompression machen sie dicht und kaputt, das punktierte Echo trägt sie in den Beat. Smooth nimmt nur das Schrille raus.",
        s,
    ));

    // ------------------------------------------------------------------ flanger space
    let mut s = adlib_base();
    s.fx1 = FxS { amount_pct: 70.0, color_pct: 60.0, mix_pct: 85.0, ..FxType::Flanger.start() };
    s.doubler = DoubleS { enabled: true, amount_pct: 40.0, width_pct: 100.0, delay_ms: 18.0, detune_cents: 9.0 };
    s.delay = adlib_delay(DelaySync::Quarter, 45.0, 22.0);
    s.reverb = adlib_hall(85.0, 4.0, 28.0);
    s.delay.throw_pct = 50.0;
    s.output_gain_db = -0.5;
    out.push(preset(
        "Space-Flanger",
        "Ein langsamer Flanger zieht durch die Stimme, dahinter ein riesiger Hall. Gut für gezogene Wörter und Melodien im Hintergrund; am Ende der Phrase fliegt das Echo weiter.",
        s,
    ));

    // ------------------------------------------------------------------ robot
    let mut s = adlib_base();
    s.tune.retune_ms = 0.0;
    s.fx1 = FxS { amount_pct: 55.0, color_pct: 45.0, mix_pct: 75.0, ..FxType::Robot.start() };
    s.fx2 = FxS { amount_pct: 35.0, ..FxType::Ott.start() };
    s.delay = adlib_delay(DelaySync::Sixteenth, 45.0, 18.0);
    s.reverb = adlib_hall(30.0, 1.0, 9.0);
    s.output_gain_db = 3.0;
    out.push(preset(
        "Robot",
        "Metallische Maschinenstimme: harter Tune, dazu ein Ringmodulator und schnelle 1/16-Echos. Der Regler „Tonhöhe“ im Effekt-Fenster ändert den Charakter von brummend bis glockig.",
        s,
    ));

    // ------------------------------------------------------------------ chipmunk
    let mut s = adlib_base();
    s.tune.retune_ms = 0.0;
    s.tune.pitch_semi = 12.0;
    s.tune.formant_semi = 2.0;
    s.eq.hpf_hz = 250.0;
    s.tone.air_db = 4.0;
    s.smooth = smooth(50.0);
    s.fx1 = FxS { amount_pct: 55.0, mix_pct: 60.0, ..FxType::Chorus.start() };
    s.doubler = DoubleS { enabled: true, amount_pct: 40.0, width_pct: 100.0, delay_ms: 16.0, detune_cents: 10.0 };
    s.delay = adlib_delay(DelaySync::EighthDotted, 35.0, 20.0);
    s.reverb = adlib_hall(50.0, 1.8, 16.0);
    s.output_gain_db = -1.0;
    out.push(preset(
        "Chipmunk-Oktave",
        "Eine Oktave hoch und klein wie bei Digicore und Hyperpop. Bleibt in der Tonart, du singst ganz normal. Chorus und Double machen sie weich und breit.",
        s,
    ));

    // ------------------------------------------------------------------ demon
    let mut s = adlib_base();
    s.tune.pitch_semi = -12.0;
    s.tune.formant_semi = -3.0;
    s.eq.hpf_hz = 90.0;
    s.eq.mud_db = -2.0;
    s.saturation = SatS { enabled: true, mode: SatType::Crunch, drive_db: 12.0, mix_pct: 40.0, tone_hz: 6000.0, ..Default::default() };
    s.tone.low_db = 0.0;
    s.tone.presence_db = 4.0;
    s.fx1 = FxS { rate: FxRate::Bar, amount_pct: 55.0, mix_pct: 60.0, ..FxType::Phaser.start() };
    s.delay = adlib_delay(DelaySync::Half, 30.0, 18.0);
    s.delay.lpf_hz = 2500.0;
    s.reverb = adlib_hall(70.0, 3.0, 20.0);
    s.reverb.damping_hz = 3500.0;
    s.output_gain_db = 1.5;
    out.push(preset(
        "Dämon tief",
        "Eine Oktave tiefer mit dunkler, großer Stimme und finsterem Hall. Leise unter den Lead legen oder allein für Intro und Drop. Die Tonart bleibt gleich.",
        s,
    ));

    // ------------------------------------------------------------------ whisper
    let mut s = adlib_base();
    s.gate.enabled = false;
    s.tune.enabled = false;
    s.eq.hpf_hz = 260.0;
    s.tone.air_db = 6.0;
    s.tone.presence_db = 1.0;
    s.smooth = smooth(45.0);
    s.fx1 = FxS { amount_pct: 60.0, color_pct: 60.0, ..FxType::Ott.start() };
    s.doubler = DoubleS { enabled: true, amount_pct: 70.0, width_pct: 100.0, delay_ms: 24.0, detune_cents: 6.0 };
    s.reverb = adlib_hall(55.0, 2.2, 18.0);
    s.output_gain_db = 0.0;
    out.push(preset(
        "Flüstern",
        "Für geflüsterte Dopplungen: OTT holt jedes Detail nach vorne, viel Air und ganz breit links und rechts. Kein Tune, weil Flüstern keinen Ton hat. Sprich nah ans Mikro.",
        s,
    ));

    // ------------------------------------------------------------------ panner
    let mut s = adlib_base();
    s.fx1 = FxS { rate: FxRate::Eighth, amount_pct: 90.0, color_pct: 25.0, ..FxType::AutoPan.start() };
    s.delay = adlib_delay(DelaySync::EighthDotted, 45.0, 25.0);
    s.reverb = adlib_hall(40.0, 1.5, 12.0);
    s.output_gain_db = 0.0;
    out.push(preset(
        "Links-Rechts",
        "Die Stimme springt im Takt zwischen links und rechts, das Echo hinterher. Am besten auf Kopfhörern und für kurze Einwürfe, der Lead bleibt in der Mitte.",
        s,
    ));

    // ------------------------------------------------------------------ stutter glitch
    let mut s = adlib_base();
    s.tune.retune_ms = 0.0;
    s.saturation = SatS { enabled: true, mode: SatType::Bitcrush, drive_db: 4.0, mix_pct: 35.0, bits: 7.0, rate_hz: 9000.0, tone_hz: 9000.0 };
    s.fx1 = FxS { rate: FxRate::Sixteenth, amount_pct: 15.0, ..FxType::Stutter.start() };
    s.fx2 = FxS { rate: FxRate::Bar, amount_pct: 45.0, mix_pct: 60.0, ..FxType::Phaser.start() };
    s.delay = adlib_delay(DelaySync::Eighth, 30.0, 15.0);
    s.reverb = adlib_hall(35.0, 1.2, 10.0);
    s.output_gain_db = 1.5;
    out.push(preset(
        "Glitch-Stutter",
        "Zerhackt die Stimme im 1/16-Raster und wiederholt die Stücke, dazu etwas Bitcrush. Für einzelne Wörter: FX 1 ausschalten und nur dort per Automation an.",
        s,
    ));

    // ------------------------------------------------------------------ trance gate
    let mut s = adlib_base();
    s.fx1 = FxS { rate: FxRate::Sixteenth, amount_pct: 95.0, color_pct: 60.0, ..FxType::Tremolo.start() };
    s.fx2 = FxS { rate: FxRate::Bars2, amount_pct: 60.0, color_pct: 25.0, ..FxType::Sweep.start() };
    s.doubler = DoubleS { enabled: true, amount_pct: 50.0, width_pct: 100.0, delay_ms: 20.0, detune_cents: 10.0 };
    s.delay = adlib_delay(DelaySync::Quarter, 35.0, 16.0);
    s.reverb = adlib_hall(75.0, 3.2, 24.0);
    s.output_gain_db = 3.0;
    out.push(preset(
        "Trance-Gate",
        "Lange Töne werden im 1/16-Takt gehackt, während ein Filter langsam auf- und zugeht. Für gehaltene „ahh“ und „ohh“ hinter der Hook.",
        s,
    ));

    // ------------------------------------------------------------------ underwater
    let mut s = adlib_base();
    s.eq.lpf_hz = 3000.0;
    s.eq.hpf_hz = 140.0;
    s.tone.enabled = false;
    s.fx1 = FxS { rate: FxRate::Quarter, amount_pct: 45.0, color_pct: 60.0, ..FxType::Wobble.start() };
    s.doubler = DoubleS { enabled: true, amount_pct: 45.0, width_pct: 90.0, delay_ms: 22.0, detune_cents: 10.0 };
    s.delay = adlib_delay(DelaySync::Quarter, 40.0, 18.0);
    s.reverb = adlib_hall(80.0, 3.8, 30.0);
    s.reverb.damping_hz = 4000.0;
    s.output_gain_db = 1.5;
    out.push(preset(
        "Unterwasser",
        "Dumpf, wabernd und weit weg, als käme die Stimme aus dem Pool. Gut für Intros, Bridges und Antworten hinter einem trockenen Lead.",
        s,
    ));

    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    #[test]
    fn presets_are_in_range() {
        for p in super::all() {
            assert_eq!(p.settings, p.settings.sanitized(), "{} has out-of-range values", p.name);
        }
    }

    #[test]
    fn preset_names_are_unique_and_labeled() {
        let mut names = HashSet::new();
        for g in super::groups() {
            assert!(!g.presets.is_empty(), "group {} is empty", g.title);
            for p in g.presets {
                assert!(!p.label.trim().is_empty());
                assert!(names.insert(p.spec.name.clone()), "duplicate preset name {}", p.spec.name);
                assert!(p.spec.explanation.chars().count() < 700, "{} explanation too long", p.spec.name);
            }
        }
        assert_eq!(names.len(), 9 + 12 + 7 + 3 + 1 + 1);
    }

    #[test]
    fn new_features_only_where_they_fit() {
        use crate::model::{DelayMode, SatType};
        // presets apply every field: REC and the tuning reference stay off everywhere, the newer
        // features only in the presets whose style calls for them
        for p in super::all() {
            let s = &p.settings;
            assert!(!s.tune.rec && s.tune.reference_cents == 0.0, "{}: REC or tuning reference", p.name);
            assert!(s.deesser.relative, "{}: the de-esser follows the voice", p.name);
            let used: Vec<&str> = [
                (s.stack.enabled, "stack"),
                (s.level.enabled, "level"),
                (s.delay.throw_pct > 0.0 || s.reverb.throw_pct > 0.0, "throw"),
                (s.delay.mode != DelayMode::Normal, "reverse"),
                (matches!(s.saturation.mode, SatType::Fuzz | SatType::Bitcrush), "fuzz/bitcrush"),
                (s.gate.breath_db > 0.0, "de-breath"),
                (s.smooth.enabled, "smooth"),
                (s.fx1.enabled || s.fx2.enabled, "fx"),
            ]
            .into_iter()
            .filter_map(|(on, name)| on.then_some(name))
            .collect();
            let song = p.name.split(" · ").next().unwrap();
            let want: &[&str] = match song {
                "Pitched-Up Digicore" => &["stack", "smooth"],
                "Rage Distorted" | "BA$$" => &["fuzz/bitcrush", "smooth"],
                "Dreamy Melodic" | "Mimosa" | "MARCELINE" | "Havana" => &["throw", "smooth"],
                "Fête de la Vanille" | "I Am, She Is, We Are" => &["stack", "smooth"],
                "How to Pretend" | "Knot Me" | "Pretty Peach" | "Tell U Sum" => &["stack", "throw", "smooth"],
                "Hot Boy" | "My Speakers" => &["smooth"],
                "Rage-Schrei" => &["fuzz/bitcrush", "smooth", "fx"],
                "Space-Flanger" => &["throw", "fx"],
                "Chipmunk-Oktave" | "Flüstern" => &["smooth", "fx"],
                "Glitch-Stutter" => &["fuzz/bitcrush", "fx"],
                "Telefon-Ruf" | "Robot" | "Dämon tief" | "Links-Rechts" | "Trance-Gate" | "Unterwasser" => &["fx"],
                _ => &[],
            };
            assert_eq!(used, want, "{}", p.name);
        }
    }

    /// Vocal-like test signal at the reference level (active RMS -18 dBFS): a buzzy voice with
    /// formants, vibrato, a melody, syllables, "s" bursts and pauses between phrases.
    pub(super) fn test_vocal(sr: f32) -> Vec<f32> {
        let n = (sr * 8.0) as usize;
        let notes = [57.0f32, 59.0, 60.0, 62.0, 64.0, 62.0, 60.0, 59.0];
        let mut seed = 0x1234_5678u32;
        let mut noise_prev = 0.0f32;
        let (mut phase, mut out, mut active) = (0.0f32, Vec::with_capacity(n), Vec::with_capacity(n));
        for i in 0..n {
            let t = i as f32 / sr;
            let tp = t % 2.0; // 1.7 s phrase, 0.3 s pause
            let on = tp < 1.7;
            let edge = (tp / 0.02).min((1.7 - tp) / 0.02).clamp(0.0, 1.0);
            let note = notes[((t / 0.4) as usize) % notes.len()];
            let f0 = 440.0 * ((note - 69.0) / 12.0).exp2() * (1.0 + 0.012 * (std::f32::consts::TAU * 5.5 * t).sin());
            phase = (phase + f0 / sr).fract();
            let mut v = 0.0;
            let mut k = 1;
            while k as f32 * f0 < 9000.0 {
                let f = k as f32 * f0;
                let formant = 1.0
                    + 2.0 * (-((f - 700.0) / 150.0).powi(2)).exp()
                    + 1.5 * (-((f - 1200.0) / 200.0).powi(2)).exp()
                    + 1.0 * (-((f - 2800.0) / 400.0).powi(2)).exp();
                v += formant / k as f32 * (std::f32::consts::TAU * phase * k as f32).sin();
                k += 1;
            }
            let syll = 0.55 + 0.45 * (std::f32::consts::PI * 4.5 * tp).sin().powi(2);
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let white = (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
            let hiss = white - noise_prev; // crude high-pass: sibilance
            noise_prev = white;
            let s_burst = if (tp % 0.85) < 0.07 { 1.2 * hiss } else { 0.0 };
            let x = if on { edge * (syll * v * 0.25 + s_burst) } else { 0.0 } + 0.0005 * white;
            out.push(x);
            active.push(on);
        }
        let (sum, cnt) = out.iter().zip(&active).filter(|(_, a)| **a).fold((0.0f64, 0usize), |(s, c), (x, _)| (s + (*x as f64).powi(2), c + 1));
        let g = (10f64.powf(-18.0 / 20.0) / (sum / cnt as f64).sqrt()) as f32;
        out.iter().map(|x| x * g).collect()
    }

    /// Ungated BS.1770 loudness (K-weighting for 48 kHz) of a stereo signal, skipping 0.5 s.
    pub(super) fn loudness(x: &[(f32, f32)]) -> f64 {
        fn kw(x: impl Iterator<Item = f32>) -> f64 {
            let st = |b: [f64; 3], a: [f64; 2]| move |s: &mut [f64; 4], x: f64| {
                let y = b[0] * x + b[1] * s[0] + b[2] * s[1] - a[0] * s[2] - a[1] * s[3];
                *s = [x, s[0], y, s[2]];
                y
            };
            let shelf = st([1.53512485958697, -2.69169618940638, 1.19839281085285], [-1.69065929318241, 0.73248077421585]);
            let hp = st([1.0, -2.0, 1.0], [-1.99004745483398, 0.99007225036621]);
            let (mut s1, mut s2, mut sum, mut n) = ([0.0; 4], [0.0; 4], 0.0, 0usize);
            for (i, v) in x.enumerate() {
                let y = hp(&mut s2, shelf(&mut s1, v as f64));
                if i >= 24_000 {
                    sum += y * y;
                    n += 1;
                }
            }
            sum / n.max(1) as f64
        }
        let z = kw(x.iter().map(|p| p.0)) + kw(x.iter().map(|p| p.1));
        -0.691 + 10.0 * z.max(1e-12).log10()
    }

    /// The chain over `input` (latency and settling included, tails rendered).
    pub(super) fn render(s: &crate::model::Settings, input: &[f32], sr: f32) -> Vec<(f32, f32)> {
        let mut dsp = crate::dsp::VoxDsp::new(sr);
        dsp.set(s, 140.0);
        for _ in 0..(sr as usize / 10) {
            dsp.process(0.0, 0.0, (0.0, 0.0));
            dsp.set(s, 140.0);
        }
        let mut out = Vec::with_capacity(input.len() + sr as usize);
        for (i, &x) in input.iter().chain(std::iter::repeat_n(&0.0, sr as usize)).enumerate() {
            out.push(dsp.process(x, x, (0.0, 0.0)));
            if i % 64 == 0 {
                dsp.set(s, 140.0);
            }
        }
        out
    }

    /// Prints each preset's loudness relative to the unprocessed test vocal; the presets should
    /// stay within a few dB of each other. Run with
    /// `cargo test --release --lib -- --ignored preset_levels --nocapture`.
    #[test]
    #[ignore]
    fn preset_levels() {
        let sr = 48000.0;
        let input = test_vocal(sr);
        let dry = loudness(&input.iter().map(|&x| (x, x)).collect::<Vec<_>>());
        let mut levels = Vec::new();
        for p in super::all() {
            let l = loudness(&render(&p.settings, &input, sr)) - dry;
            eprintln!("{l:+6.1} dB  (output_gain_db {:+.1})  {}", p.settings.output_gain_db, p.name);
            // "Neutral (Reset)" is the unprocessed reference, not a style to match
            if !p.name.starts_with("Neutral") {
                levels.push(l);
            }
        }
        let lo = levels.iter().cloned().fold(f64::MAX, f64::min);
        let hi = levels.iter().cloned().fold(f64::MIN, f64::max);
        eprintln!("spread {:.1} dB", hi - lo);
        assert!(hi - lo < 4.0, "presets differ by {:.1} dB", hi - lo);
    }

    #[test]
    fn artist_presets_round_trip_through_json() {
        // the same path the AI uses: a preset pasted back as JSON must restore exactly
        for p in super::all() {
            let json = serde_json::to_string(&p).unwrap();
            let back = crate::ai::parse_pasted_chain(&json, &crate::model::Settings::default()).unwrap();
            assert_eq!(back.settings, p.settings, "{} did not survive JSON", p.name);
        }
    }
}
