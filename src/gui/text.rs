//! Texts the surface makes from values: German numbers, keys, knob values.

use crate::dsp::analyzer::NOTE_NAMES;
use crate::model::{Key, Scale};
use crate::theme::*;

/// "Zurück zu „Knot Me“" (undo).
pub(super) fn undo_text(name: &str) -> String {
    if name.trim().is_empty() {
        "Zurück zum vorigen Stand".to_string()
    } else {
        format!("Zurück zu „{}“", name.trim())
    }
}

/// "Wiederholen: „Knot Me“" (redo).
pub(super) fn redo_text(name: &str) -> String {
    if name.trim().is_empty() {
        "Wiederholen".to_string()
    } else {
        format!("Wiederholen: „{}“", name.trim())
    }
}

/// "+3,5" / "−3,5" (dB values in German).
pub(super) fn db_text(v: f32) -> String {
    de_decimal(&format!("{v:+.1}")).replace('-', "−")
}

/// "1 Plugin" / "3 Plugins".
pub(super) fn plugin_count(n: usize) -> String {
    if n == 1 {
        "1 Plugin".to_string()
    } else {
        format!("{n} Plugins")
    }
}

fn key_label(root: usize, minor: bool) -> String {
    format!("{}-{}", NOTE_NAMES[root % 12], if minor { "Moll" } else { "Dur" })
}

/// "A-Moll", "C-Dur", "A harm. Moll": the same name as on the Tune module.
pub(super) fn key_text(root: usize, scale: Scale) -> String {
    tune_tag(Key::from_index(root % 12), scale)
}

/// Root to set in Tune so that the voice lands in `beat` after Pitch.
pub(super) fn sung_root(beat: usize, pitch: i32) -> usize {
    (beat as i32 - pitch).rem_euclid(12) as usize
}

/// ", Stimmton −28 ct" for the analysis key (nothing without a beat tuning).
pub(super) fn tuning_note(cents: Option<f32>) -> String {
    cents.map(|c| format!(", Stimmton {}", cents_text(c).replace('-', "−"))).unwrap_or_default()
}

/// "Knot Me · Lucy Bedroque Style" -> ("Knot Me", Some("Lucy Bedroque")).
pub(super) fn split_name(name: &str) -> (String, Option<String>) {
    match name.split_once(" · ") {
        Some((t, s)) => {
            let s = s.trim();
            let s = s.strip_suffix(" Style").unwrap_or(s);
            (t.trim().to_string(), Some(s.to_string()))
        }
        None => (name.trim().to_string(), None),
    }
}

/// Key and scale for the Tune module's display.
pub(super) fn tune_tag(key: Key, scale: Scale) -> String {
    let s = match scale {
        Scale::Chromatic => return "Chromatisch".into(),
        Scale::Major | Scale::Minor => return key_label(key.index(), scale == Scale::Minor),
        Scale::HarmonicMinor => "harm. Moll",
        Scale::MajorPentatonic => "Dur pent.",
        Scale::MinorPentatonic => "Moll pent.",
        Scale::Dorian => "Dorisch",
        Scale::Phrygian => "Phrygisch",
        Scale::Mixolydian => "Mixolydisch",
        Scale::Blues => "Blues",
    };
    format!("{} {s}", NOTE_NAMES[key.index()])
}

// Knob texts of the newer controls (decimal comma, ASCII minus like the other knobs).

/// Tune reference: "+5 ct", "0 ct", "-28 ct".
pub(super) fn cents_text(c: f32) -> String {
    match c.round() as i32 {
        0 => "0 ct".into(),
        n => format!("{n:+} ct"),
    }
}

/// Stack interval in semitones: "+12", "0", "-5".
pub(super) fn semi_text(v: f32) -> String {
    match v.round() as i32 {
        0 => "0".into(),
        n => format!("{n:+}"),
    }
}

/// Panorama: "L 50", "Mitte", "R 30".
pub(super) fn pan_text(v: f32) -> String {
    match v.round() as i32 {
        0 => "Mitte".into(),
        n if n < 0 => format!("L {}", -n),
        n => format!("R {n}"),
    }
}

/// Saturation tone: "Aus" at the top (the DSP's filter is off from 19,5 kHz), else "8,5 kHz".
pub(super) fn tone_text(hz: f32) -> String {
    if hz >= 19_500.0 {
        "Aus".into()
    } else {
        de_decimal(&format!("{:.1} kHz", hz / 1000.0))
    }
}

/// Throw length in beats: "1 Beat", "0,5 Beats", "2,25 Beats".
pub(super) fn beats_text(b: f32) -> String {
    match trim_num(b, 2).as_str() {
        "1" => "1 Beat".into(),
        n => format!("{n} Beats"),
    }
}

/// Bit depth: "8 Bit", "7,5 Bit".
pub(super) fn bits_text(b: f32) -> String {
    format!("{} Bit", trim_num(b, 1))
}

/// At most `digits` decimals without trailing zeros, decimal comma: 2.50 -> "2,5".
fn trim_num(v: f32, digits: usize) -> String {
    let s = format!("{v:.digits$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s.as_str() };
    de_decimal(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ranges;

    #[test]
    fn knob_texts_of_the_new_controls() {
        assert_eq!((cents_text(5.2), cents_text(-0.3), cents_text(-28.0)), ("+5 ct".into(), "0 ct".into(), "-28 ct".into()));
        assert_eq!((semi_text(12.0), semi_text(0.0), semi_text(-5.0)), ("+12".into(), "0".into(), "-5".into()));
        assert_eq!((pan_text(-50.0), pan_text(0.4), pan_text(30.0)), ("L 50".into(), "Mitte".into(), "R 30".into()));
        assert_eq!((tone_text(20_000.0), tone_text(8_500.0)), ("Aus".into(), "8,5 kHz".into()));
        assert_eq!((beats_text(1.0), beats_text(0.5), beats_text(2.25), beats_text(4.0)), ("1 Beat".into(), "0,5 Beats".into(), "2,25 Beats".into(), "4 Beats".into()));
        assert_eq!((bits_text(8.0), bits_text(7.5)), ("8 Bit".into(), "7,5 Bit".into()));
        // "Aus" exactly at the top of the range
        assert_eq!(tone_text(ranges::SAT_TONE.max), "Aus");
        assert_ne!(tone_text(ranges::SAT_TONE.min), "Aus");
    }

    #[test]
    fn analysis_key_names_scale_and_tuning() {
        assert_eq!(key_text(9, Scale::Minor), "A-Moll");
        assert_eq!(key_text(0, Scale::Major), "C-Dur");
        assert_eq!(key_text(9, Scale::HarmonicMinor), "A harm. Moll");
        assert_eq!(key_text(21, Scale::Dorian), "A Dorisch");
        assert_eq!(tuning_note(Some(-28.0)), ", Stimmton −28 ct");
        assert_eq!(tuning_note(None), "");
    }

    #[test]
    fn german_numbers_and_plurals() {
        assert_eq!(db_text(3.46), "+3,5");
        assert_eq!(db_text(-2.0), "−2,0");
        assert_eq!(plugin_count(1), "1 Plugin");
        assert_eq!(plugin_count(0), "0 Plugins");
        assert_eq!(undo_text("Knot Me"), "Zurück zu „Knot Me“");
    }
}
