//! "Tipps": what stands out in the analysed voice and how to fix it, without the AI. Rules on
//! the numbers of the last analysis (raw voice before the chain); a tip disappears once the
//! chain takes care of it.

use crate::dsp::analyzer::AnalysisResult;
use crate::mic::{as_if, MicCurve};
use crate::model::{ranges, Key, Scale, Settings};

/// One finding, most important first.
#[derive(Clone, Debug, PartialEq)]
pub struct Tip {
    pub title: String,
    /// what it means, in one or two sentences
    pub text: String,
    /// button text and the settings with the fix (None: something to do outside the plugin)
    pub fix: Option<(String, Settings)>,
}

/// Band levels of an average voice (`bands_db` layout), worked out from the long-term average
/// speech spectrum of Byrne et al. 1994. Mics and voices differ by several dB, so only clear
/// deviations count.
pub(crate) const VOICE: [f32; 6] = [-5.9, -3.2, -4.6, -13.7, -19.0, -22.3];

/// Most tips shown at once.
const MAX_TIPS: usize = 5;

fn num(v: f32) -> String {
    format!("{v:.0}").replace('-', "−")
}

fn signed(v: f32) -> String {
    format!("{v:+.0}").replace('-', "−")
}

/// How far each band sticks out from the voice's own overall balance (dB).
pub fn balance(bands_db: &[f32]) -> Option<[f32; 6]> {
    let b: [f32; 6] = bands_db.try_into().ok()?;
    if b.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let mut dev = [0.0; 6];
    for i in 0..6 {
        dev[i] = b[i] - VOICE[i];
    }
    let mut s = dev;
    s.sort_by(f32::total_cmp);
    let mid = 0.5 * (s[2] + s[3]);
    Some(dev.map(|d| d - mid))
}

/// The tips for an analysis and the current settings (empty: nothing stands out).
pub fn tips(a: &AnalysisResult, now: &Settings, mic: &MicCurve) -> Vec<Tip> {
    // the raw recording: not known once the profile changed its level
    let clipped = !a.mic.on && a.peak_db - a.input_gain_db > -0.2;
    let a = &as_if(a, mic);
    let mut out = Vec::new();
    if !a.vocal_present {
        return out;
    }
    if a.beat_in_vocal() {
        out.push(Tip {
            title: "Beat läuft über die Vocal-Spur".into(),
            text: "Die Messung enthält den Beat, darum gibt es keine Tipps zur Stimme. Regler unter der Vocal-Spur auf 0 % stellen und neu analysieren.".into(),
            fix: None,
        });
        return out;
    }
    let mut tip = |title: String, text: String, button: &str, change: &dyn Fn(&mut Settings)| {
        let mut s = *now;
        change(&mut s);
        out.push(Tip { title, text, fix: Some((button.to_string(), s.sanitized())) });
    };

    // levels as they are now: the input gain may have changed since the analysis
    let moved = now.input_gain_db - a.input_gain_db;
    let rms = a.active_rms_db + moved;
    let off = -18.0 - rms;

    if off.abs() > 4.0 {
        let gain = ranges::IN_GAIN.clamp((now.input_gain_db + off).round());
        tip(
            format!("Zu {} ({} dB)", if off > 0.0 { "leise" } else { "laut" }, num(rms)),
            "Die Module sind auf ca. −18 dB eingestellt. Weicht die Stimme stark ab, greifen Kompressor, Gate und De-Esser falsch.".into(),
            &format!("Input auf {} dB", signed(gain)),
            &|s| s.input_gain_db = gain,
        );
    }
    let snr = a.active_rms_db - a.noise_floor_db;
    if snr < 32.0 && !now.gate.enabled {
        // above the noise, but well below the voice; as measured at the current gain
        let th = (a.noise_floor_db + moved + 8.0).min(rms - 12.0).round();
        tip(
            if snr < 20.0 { "Raum ist sehr laut".into() } else { "Rauschen in den Pausen".into() },
            format!("Zwischen den Worten bleibt es nur {} dB leiser als die Stimme.{}", num(snr), if snr < 20.0 { " Näher ans Mikro hilft mehr als jedes Gate." } else { "" }),
            "Gate an",
            &|s| {
                s.gate.enabled = true;
                s.gate.threshold_db = th;
                s.gate.range_db = 14.0;
                s.gate.hold_ms = 60.0;
                s.gate.release_ms = 180.0;
            },
        );
    }

    if let Some(d) = balance(&a.bands_db) {
        let eq = now.eq.enabled;
        if d[0] > 5.0 {
            // up to just under the lowest note that was sung
            let low = a.note_low.map_or(110.0, |n| 440.0 * ((n - 69.0) / 12.0).exp2());
            let hz = (0.85 * low).clamp(90.0, 140.0).round();
            if !(eq && now.eq.hpf_hz >= hz - 5.0) {
                tip(
                    "Zu viel Bass".into(),
                    format!("Unter 200 Hz sind es ca. {} dB mehr als üblich, oft weil man sehr nah am Mikro ist. Das nimmt dem 808 den Platz.", num(d[0])),
                    &format!("Low Cut auf {hz:.0} Hz"),
                    &|s| {
                        s.eq.enabled = true;
                        s.eq.hpf_hz = hz;
                    },
                );
            }
        }
        if d[1] > 3.5 && !(eq && now.eq.mud_db <= -2.0) {
            let cut = -(d[1] - 1.0).clamp(2.5, 5.0).round();
            tip(
                "Mulmig um 300 Hz".into(),
                format!("Zwischen 200 und 500 Hz sind es ca. {} dB zu viel. Die Stimme klingt dadurch dumpf und nach Zimmer.", num(d[1])),
                &format!("Mud {} dB", signed(cut)),
                &|s| {
                    s.eq.enabled = true;
                    s.eq.mud_hz = 300.0;
                    s.eq.mud_db = cut;
                    s.eq.mud_q = 1.0;
                },
            );
        }
        if d[2] > 3.5 && !(eq && now.eq.mid_db <= -1.5) {
            tip(
                "Nasal um 1 kHz".into(),
                format!("Zwischen 500 Hz und 2 kHz sind es ca. {} dB zu viel. Das klingt schnell nach Nase oder Telefon.", num(d[2])),
                "Mitten −3 dB",
                &|s| {
                    s.eq.enabled = true;
                    s.eq.mid_hz = 1000.0;
                    s.eq.mid_db = -3.0;
                    s.eq.mid_q = 1.0;
                },
            );
        }
        if d[3] > 4.5 && !now.smooth.enabled {
            tip(
                "Schrill bei 2–5 kHz".into(),
                format!("Hier sind es ca. {} dB zu viel, das tut auf Dauer in den Ohren weh.", num(d[3])),
                "Smooth an",
                &|s| {
                    s.smooth.enabled = true;
                    s.smooth.amount_pct = 55.0;
                    s.smooth.sens_pct = 55.0;
                },
            );
        }
        if d[4] > 5.0 && !now.deesser.enabled {
            tip(
                "Scharfe S-Laute".into(),
                format!("Zwischen 5 und 10 kHz sind es ca. {} dB zu viel.", num(d[4])),
                "De-Esser an",
                &|s| {
                    s.deesser.enabled = true;
                    s.deesser.relative = true;
                    s.deesser.freq_hz = 6500.0;
                    s.deesser.threshold_db = -34.0;
                    s.deesser.range_db = 8.0;
                },
            );
        }
        if d[3] < -5.0 && !(now.tone.enabled && now.tone.presence_db >= 2.0) {
            tip(
                "Wenig Präsenz".into(),
                format!("Bei 2–5 kHz fehlen ca. {} dB. Die Worte gehen im Beat leicht unter.", num(-d[3])),
                "Presence +3 dB",
                &|s| {
                    s.tone.enabled = true;
                    s.tone.presence_hz = 3500.0;
                    s.tone.presence_db = 3.0;
                },
            );
        } else if d[5] < -7.0 && !(now.tone.enabled && now.tone.air_db >= 2.0) {
            tip(
                "Oben fehlt Glanz".into(),
                format!("Über 10 kHz fehlen ca. {} dB, die Aufnahme klingt matt.", num(-d[5])),
                "Air +4 dB",
                &|s| {
                    s.tone.enabled = true;
                    s.tone.air_hz = 12_000.0;
                    s.tone.air_db = 4.0;
                },
            );
        }
    }
    if a.peak_db - a.active_rms_db > 18.0 && !now.comp1.enabled && !now.level.enabled {
        tip(
            "Einzelne Worte springen raus".into(),
            format!("Die lautesten Spitzen liegen {} dB über dem Durchschnitt.", num(a.peak_db - a.active_rms_db)),
            "Kompressor an",
            &|s| {
                s.comp1.enabled = true;
                // relative to -18 dB: the input tip above brings the voice there
                s.comp1.threshold_db = -16.0;
                s.comp1.ratio = 4.0;
                s.comp1.attack_ms = 2.0;
                s.comp1.release_ms = 90.0;
                s.comp1.makeup_db = 2.0;
            },
        );
    }
    let key = match &a.beat {
        Some(b) if b.key_confidence >= 0.5 => b.key_root.zip(b.key_minor).map(|(r, m)| (r, a.beat_scale, m)),
        _ => None,
    };
    if let Some((root, scale, minor)) = key.filter(|_| now.tune.enabled && now.tune.scale == Scale::Chromatic) {
        let scale = scale.unwrap_or(if minor { Scale::Minor } else { Scale::Major });
        let root = (root as i32 - now.tune.pitch_semi.round() as i32).rem_euclid(12) as usize;
        tip(
            "Tune kennt die Tonart nicht".into(),
            "Es zieht auf jeden Halbton, auch auf falsche. Mit der Tonart vom Beat trifft es die richtigen Töne.".into(),
            "Tonart vom Beat",
            &|s| {
                s.tune.key = Key::from_index(root);
                s.tune.scale = scale;
                s.tune.reference_cents = a.beat_tuning_cents.round();
            },
        );
    }
    if clipped {
        // nothing in the plugin brings a cut-off wave back
        out.insert(0, Tip {
            title: "Aufnahme übersteuert".into(),
            text: "Die Spitzen stoßen oben an. Das Mikro am Interface leiser drehen und neu aufnehmen, reparieren lässt sich das hier nicht.".into(),
            fix: None,
        });
    }
    out.truncate(MAX_TIPS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tips_(a: &AnalysisResult, s: &Settings) -> Vec<Tip> {
        tips(a, s, &MicCurve::default())
    }

    fn voice() -> AnalysisResult {
        AnalysisResult {
            active_seconds: 20.0,
            active_rms_db: -18.0,
            loud_db: -13.0,
            peak_db: -4.0,
            noise_floor_db: -65.0,
            bands_db: VOICE.to_vec(),
            note_low: Some(45.0),
            vocal_present: true,
            ..Default::default()
        }
    }

    fn titles(a: &AnalysisResult, s: &Settings) -> Vec<String> {
        tips_(a, s).into_iter().map(|t| t.title).collect()
    }

    #[test]
    fn a_normal_voice_gets_no_tips() {
        assert!(tips_(&voice(), &Settings::default()).is_empty());
        // nor does no voice at all, or a result without usable bands
        assert!(tips_(&AnalysisResult::default(), &Settings::default()).is_empty());
        for bands in [vec![], vec![f32::NAN; 6], vec![0.0; 3]] {
            assert!(tips_(&AnalysisResult { bands_db: bands, ..voice() }, &Settings::default()).is_empty());
        }
    }

    #[test]
    fn every_tip_fits_its_problem_and_goes_away_once_applied() {
        let d = Settings::default();
        let bands = |i: usize, db: f32| {
            let mut b = VOICE.to_vec();
            b[i] += db;
            b
        };
        let cases: Vec<(AnalysisResult, &str)> = vec![
            (AnalysisResult { active_rms_db: -30.0, peak_db: -16.0, noise_floor_db: -75.0, ..voice() }, "Zu leise (−30 dB)"),
            (AnalysisResult { active_rms_db: -8.0, ..voice() }, "Zu laut (−8 dB)"),
            (AnalysisResult { noise_floor_db: -45.0, ..voice() }, "Rauschen in den Pausen"),
            (AnalysisResult { noise_floor_db: -34.0, ..voice() }, "Raum ist sehr laut"),
            (AnalysisResult { bands_db: bands(0, 8.0), ..voice() }, "Zu viel Bass"),
            (AnalysisResult { bands_db: bands(1, 5.0), ..voice() }, "Mulmig um 300 Hz"),
            (AnalysisResult { bands_db: bands(2, 5.0), ..voice() }, "Nasal um 1 kHz"),
            (AnalysisResult { bands_db: bands(3, 7.0), ..voice() }, "Schrill bei 2–5 kHz"),
            (AnalysisResult { bands_db: bands(4, 8.0), ..voice() }, "Scharfe S-Laute"),
            (AnalysisResult { bands_db: bands(3, -7.0), ..voice() }, "Wenig Präsenz"),
            (AnalysisResult { bands_db: bands(5, -10.0), ..voice() }, "Oben fehlt Glanz"),
            (AnalysisResult { peak_db: -1.0, active_rms_db: -20.0, ..voice() }, "Einzelne Worte springen raus"),
        ];
        for (a, want) in cases {
            let t = tips_(&a, &d);
            assert_eq!(t.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), vec![want]);
            let (_, fixed) = t[0].fix.clone().unwrap();
            assert_ne!(fixed, d, "{want}: the fix changes something");
            assert!(tips_(&a, &fixed).is_empty(), "{want} stays after the fix: {:?}", titles(&a, &fixed));
        }
    }

    #[test]
    fn low_cut_stays_below_the_lowest_note() {
        let mut b = VOICE.to_vec();
        b[0] += 9.0;
        let hz = |note: f32| {
            let a = AnalysisResult { bands_db: b.clone(), note_low: Some(note), ..voice() };
            tips_(&a, &Settings::default())[0].fix.as_ref().unwrap().1.eq.hpf_hz
        };
        assert_eq!((hz(41.0), hz(57.0)), (90.0, 140.0));
        assert!((93.0..=94.0).contains(&hz(45.0)));
    }

    #[test]
    fn recording_and_routing_problems_come_first() {
        let a = AnalysisResult { peak_db: 0.0, active_rms_db: -10.0, ..voice() };
        let t = tips_(&a, &Settings::default());
        assert!(t[0].title == "Aufnahme übersteuert" && t[0].fix.is_none() && t.len() == 2);
        // a high peak that only comes from VoxChain's own input gain is no clipped recording
        let a = AnalysisResult { peak_db: 2.0, input_gain_db: 8.0, active_rms_db: -14.5, ..voice() };
        let s = Settings { input_gain_db: 8.0, ..Default::default() };
        assert!(!titles(&a, &s).contains(&"Aufnahme übersteuert".to_string()));
        let a = AnalysisResult { sidechain_corr: 0.9, beat: Some(Default::default()), noise_floor_db: -20.0, ..voice() };
        assert_eq!(titles(&a, &s), vec!["Beat läuft über die Vocal-Spur"]);
    }

    #[test]
    fn beat_key_for_a_chromatic_tune() {
        use crate::dsp::mix::BeatResult;
        let beat = BeatResult { key_root: Some(9), key_minor: Some(true), key_confidence: 0.8, ..Default::default() };
        let a = AnalysisResult { beat: Some(beat), beat_scale: Some(Scale::Minor), beat_tuning_cents: -12.4, ..voice() };
        let mut s = Settings::default();
        assert!(tips_(&a, &s).is_empty(), "Tune is off");
        s.tune.enabled = true;
        s.tune.pitch_semi = 3.0;
        let f = tips_(&a, &s)[0].fix.clone().unwrap().1;
        assert_eq!((f.tune.key, f.tune.scale, f.tune.reference_cents), (Key::Fs, Scale::Minor, -12.0));
        assert!(tips_(&a, &f).is_empty());
    }
}
