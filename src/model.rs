//! Shared data model: the complete vocal chain settings in real units. This is what the DSP
//! consumes, what the AI produces (as JSON) and what presets are made of.

use nice_plug::prelude::Enum;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Case-insensitive string enums that are shared by the parameter system (nice-plug `Enum`)
/// and the JSON model (serde).
macro_rules! string_enum {
    ($name:ident { $( $(#[$m:meta])* $var:ident => $s:literal ),+ $(,)? }) => {
        #[derive(Enum, Clone, Copy, Debug, PartialEq, Eq, Default)]
        pub enum $name {
            $( $(#[$m])* $var ),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$var),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$var => $s),+ }
            }

            pub fn from_str_ci(s: &str) -> Option<Self> {
                let t = s.trim().to_ascii_lowercase();
                $( if t == $s.to_ascii_lowercase() { return Some($name::$var); } )+
                None
            }

            pub fn names() -> Vec<&'static str> {
                vec![$($s),+]
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                $name::from_str_ci(&s).ok_or_else(|| serde::de::Error::custom(format!(
                    "unknown value '{}' for {}", s, stringify!($name))))
            }
        }
    };
}

string_enum!(Key {
    #[default]
    #[name = "C"] C => "C",
    #[name = "C#"] Cs => "C#",
    #[name = "D"] D => "D",
    #[name = "D#"] Ds => "D#",
    #[name = "E"] E => "E",
    #[name = "F"] F => "F",
    #[name = "F#"] Fs => "F#",
    #[name = "G"] G => "G",
    #[name = "G#"] Gs => "G#",
    #[name = "A"] A => "A",
    #[name = "A#"] As => "A#",
    #[name = "B"] B => "B",
});

string_enum!(Scale {
    #[default]
    #[name = "Chromatic"] Chromatic => "chromatic",
    #[name = "Major"] Major => "major",
    #[name = "Minor"] Minor => "minor",
    #[name = "Harmonic Minor"] HarmonicMinor => "harmonic_minor",
    #[name = "Major Pentatonic"] MajorPentatonic => "major_pentatonic",
    #[name = "Minor Pentatonic"] MinorPentatonic => "minor_pentatonic",
});

string_enum!(Slope {
    #[name = "12 dB/oct"] Db12 => "12dB",
    #[default]
    #[name = "24 dB/oct"] Db24 => "24dB",
});

string_enum!(SatType {
    #[default]
    #[name = "Warm"] Warm => "warm",
    #[name = "Tape"] Tape => "tape",
    #[name = "Crunch"] Crunch => "crunch",
});

string_enum!(DelaySync {
    #[name = "Free (ms)"] Free => "free",
    #[name = "1/2"] Half => "1/2",
    #[default]
    #[name = "1/4"] Quarter => "1/4",
    #[name = "1/4 dotted"] QuarterDotted => "1/4D",
    #[name = "1/4 triplet"] QuarterTriplet => "1/4T",
    #[name = "1/8"] Eighth => "1/8",
    #[name = "1/8 dotted"] EighthDotted => "1/8D",
    #[name = "1/8 triplet"] EighthTriplet => "1/8T",
    #[name = "1/16"] Sixteenth => "1/16",
});

impl DelaySync {
    /// Length in quarter-note beats (None for free time).
    pub fn beats(self) -> Option<f32> {
        Some(match self {
            DelaySync::Free => return None,
            DelaySync::Half => 2.0,
            DelaySync::Quarter => 1.0,
            DelaySync::QuarterDotted => 1.5,
            DelaySync::QuarterTriplet => 2.0 / 3.0,
            DelaySync::Eighth => 0.5,
            DelaySync::EighthDotted => 0.75,
            DelaySync::EighthTriplet => 1.0 / 3.0,
            DelaySync::Sixteenth => 0.25,
        })
    }
}

impl Key {
    pub fn index(self) -> usize {
        Key::ALL.iter().position(|k| *k == self).unwrap_or(0)
    }
    pub fn from_index(i: usize) -> Self {
        Key::ALL[i % 12]
    }
}

impl Scale {
    pub fn index(self) -> usize {
        Scale::ALL.iter().position(|k| *k == self).unwrap_or(0)
    }
}

// ---------------------------------------------------------------------------------------------
// Module settings
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GateS {
    pub enabled: bool,
    pub threshold_db: f32,
    pub range_db: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TuneS {
    pub enabled: bool,
    pub key: Key,
    pub scale: Scale,
    pub retune_ms: f32,
    pub strength_pct: f32,
    /// transpose in semitones (formants stay, like a different singer in the same body)
    #[serde(default)]
    pub pitch_semi: f32,
    /// formant shift in semitones (+ = smaller, brighter voice; - = bigger, darker)
    #[serde(default)]
    pub formant_semi: f32,
    /// held notes are retuned more slowly, so they keep their natural movement (0..100 %)
    #[serde(default)]
    pub humanize_pct: f32,
    /// only correct when the voice is near the note: slides and bends stay free (0..100 %)
    #[serde(default)]
    pub flex_pct: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EqS {
    pub enabled: bool,
    pub hpf_hz: f32,
    pub hpf_slope: Slope,
    pub lpf_hz: f32,
    pub mud_hz: f32,
    pub mud_db: f32,
    pub mud_q: f32,
    pub mid_hz: f32,
    pub mid_db: f32,
    pub mid_q: f32,
    /// harmonics on boosting bells, like an analog EQ (0..100 %)
    #[serde(default)]
    pub analog_pct: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeEssS {
    pub enabled: bool,
    pub freq_hz: f32,
    pub threshold_db: f32,
    pub range_db: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompS {
    pub enabled: bool,
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_db: f32,
    pub mix_pct: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SatS {
    pub enabled: bool,
    pub mode: SatType,
    pub drive_db: f32,
    pub mix_pct: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToneS {
    pub enabled: bool,
    pub low_hz: f32,
    pub low_db: f32,
    pub presence_hz: f32,
    pub presence_db: f32,
    pub presence_q: f32,
    pub air_hz: f32,
    pub air_db: f32,
    /// harmonics on boosts, like an analog EQ (0..100 %)
    #[serde(default)]
    pub analog_pct: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DoubleS {
    pub enabled: bool,
    pub amount_pct: f32,
    pub width_pct: f32,
    pub delay_ms: f32,
    pub detune_cents: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DelayS {
    pub enabled: bool,
    pub sync: DelaySync,
    pub time_ms: f32,
    pub feedback_pct: f32,
    pub mix_pct: f32,
    pub pingpong: bool,
    pub hpf_hz: f32,
    pub lpf_hz: f32,
    pub duck_pct: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReverbS {
    pub enabled: bool,
    pub size_pct: f32,
    pub decay_s: f32,
    pub predelay_ms: f32,
    pub damping_hz: f32,
    pub hpf_hz: f32,
    pub mix_pct: f32,
    pub width_pct: f32,
    pub duck_pct: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LimS {
    pub enabled: bool,
    pub drive_db: f32,
    pub ceiling_db: f32,
    pub release_ms: f32,
}

/// The complete chain. Field order = signal flow.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub input_gain_db: f32,
    pub gate: GateS,
    pub tune: TuneS,
    pub eq: EqS,
    pub deesser: DeEssS,
    pub comp1: CompS,
    pub comp2: CompS,
    pub saturation: SatS,
    pub tone: ToneS,
    pub doubler: DoubleS,
    pub delay: DelayS,
    pub reverb: ReverbS,
    pub limiter: LimS,
    pub output_gain_db: f32,
}

string_enum!(Slot {
    #[default]
    #[name = "Vor VoxChain"] Before => "before",
    #[name = "Nach VoxChain"] After => "after",
    #[name = "Slot Pre"] Pre => "pre",
    #[name = "Slot Mid"] Mid => "mid",
    #[name = "Slot Post"] Post => "post",
});

impl Slot {
    /// Inside VoxChain (a plugin slot) rather than in the FL mixer.
    pub fn is_internal(self) -> bool {
        matches!(self, Slot::Pre | Slot::Mid | Slot::Post)
    }

    /// Also accepts German words from pasted answers ("vor", "danach").
    pub fn parse_loose(s: &str) -> Option<Self> {
        let t = s.trim().to_lowercase();
        Self::from_str_ci(&t).or(match t.as_str() {
            "vor" | "davor" | "vorher" | "above" => Some(Slot::Before),
            "nach" | "danach" | "nachher" | "below" => Some(Slot::After),
            "slot pre" | "slot_pre" => Some(Slot::Pre),
            "slot mid" | "slot_mid" | "mitte" => Some(Slot::Mid),
            "slot post" | "slot_post" => Some(Slot::Post),
            _ => None,
        })
    }
}

// VoxChain module an external plugin takes over (that module is then switched off).
string_enum!(Replaces {
    #[default]
    #[name = "none"] Nothing => "none",
    #[name = "Gate"] Gate => "gate",
    #[name = "Tune"] Tune => "tune",
    #[name = "EQ"] Eq => "eq",
    #[name = "De-Esser"] Deesser => "deesser",
    #[name = "Comp 1"] Comp1 => "comp1",
    #[name = "Comp 2"] Comp2 => "comp2",
    #[name = "Saturation"] Saturation => "saturation",
    #[name = "Tone & Air"] Tone => "tone",
    #[name = "Double"] Doubler => "doubler",
    #[name = "Delay"] Delay => "delay",
    #[name = "Reverb"] Reverb => "reverb",
    #[name = "Limiter"] Limiter => "limiter",
});

impl Replaces {
    /// German label for the UI, `None` for "none".
    pub fn label(self) -> Option<&'static str> {
        match self {
            Replaces::Nothing => None,
            Replaces::Gate => Some("Gate"),
            Replaces::Tune => Some("Tune"),
            Replaces::Eq => Some("EQ"),
            Replaces::Deesser => Some("De-Esser"),
            Replaces::Comp1 => Some("Comp 1"),
            Replaces::Comp2 => Some("Comp 2"),
            Replaces::Saturation => Some("Saturation"),
            Replaces::Tone => Some("Tone & Air"),
            Replaces::Doubler => Some("Double"),
            Replaces::Delay => Some("Delay"),
            Replaces::Reverb => Some("Reverb"),
            Replaces::Limiter => Some("Limiter"),
        }
    }
}

/// One of the user's own plugins, placed by hand in the FL mixer next to VoxChain.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExternalStep {
    pub plugin: String,
    pub slot: Slot,
    pub replaces: Replaces,
    pub settings: String,
}

/// At most this many own plugins per chain.
pub const MAX_EXTERNAL: usize = 4;

/// What the AI returns: a named chain plus an explanation for the user.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChainSpec {
    pub name: String,
    pub explanation: String,
    /// The user's own plugins to add in the FL mixer (empty for most chains).
    #[serde(default)]
    pub external_plugins: Vec<ExternalStep>,
    #[serde(flatten)]
    pub settings: Settings,
}

impl ChainSpec {
    /// Clamps settings and trims the plugin list to something the UI can show.
    pub fn sanitized(mut self) -> Self {
        self.settings = self.settings.sanitized();
        self.external_plugins.retain(|e| !e.plugin.trim().is_empty());
        self.external_plugins.truncate(MAX_EXTERNAL);
        for e in &mut self.external_plugins {
            e.plugin = e.plugin.trim().chars().take(60).collect();
            e.settings = e.settings.trim().chars().take(300).collect();
        }
        self
    }
}

// ---------------------------------------------------------------------------------------------
// Ranges (single source of truth for parameters, clamping and the AI schema)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct R {
    pub min: f32,
    pub max: f32,
    pub def: f32,
}

const fn r(min: f32, max: f32, def: f32) -> R {
    R { min, max, def }
}

pub mod ranges {
    use super::{r, R};
    pub const IN_GAIN: R = r(-24.0, 24.0, 0.0);
    pub const OUT_GAIN: R = r(-24.0, 12.0, 0.0);

    pub const GATE_THRESH: R = r(-80.0, -10.0, -50.0);
    pub const GATE_RANGE: R = r(0.0, 80.0, 18.0);
    pub const GATE_ATTACK: R = r(0.1, 25.0, 1.0);
    pub const GATE_HOLD: R = r(0.0, 300.0, 40.0);
    pub const GATE_RELEASE: R = r(10.0, 1000.0, 150.0);

    pub const TUNE_SPEED: R = r(0.0, 200.0, 20.0);
    pub const TUNE_AMOUNT: R = r(0.0, 100.0, 100.0);
    pub const TUNE_PITCH: R = r(-12.0, 12.0, 0.0);
    pub const TUNE_FORMANT: R = r(-5.0, 5.0, 0.0);
    pub const TUNE_HUMANIZE: R = r(0.0, 100.0, 0.0);
    pub const TUNE_FLEX: R = r(0.0, 100.0, 0.0);

    pub const HPF: R = r(20.0, 800.0, 80.0);
    pub const LPF: R = r(2000.0, 20000.0, 20000.0);
    pub const MUD_F: R = r(120.0, 1000.0, 300.0);
    pub const MUD_G: R = r(-15.0, 6.0, 0.0);
    pub const BELL_Q: R = r(0.3, 5.0, 1.2);
    pub const MID_F: R = r(500.0, 5000.0, 1200.0);
    pub const MID_G: R = r(-15.0, 6.0, 0.0);
    pub const ANALOG: R = r(0.0, 100.0, 0.0);

    pub const DS_F: R = r(3000.0, 12000.0, 6500.0);
    pub const DS_THRESH: R = r(-60.0, 0.0, -32.0);
    pub const DS_RANGE: R = r(0.0, 20.0, 8.0);

    pub const C1_THRESH: R = r(-60.0, 0.0, -20.0);
    pub const C1_RATIO: R = r(1.0, 20.0, 4.0);
    pub const C1_ATTACK: R = r(0.05, 50.0, 2.0);
    pub const C1_RELEASE: R = r(10.0, 1000.0, 80.0);
    pub const C2_THRESH: R = r(-60.0, 0.0, -24.0);
    pub const C2_RATIO: R = r(1.0, 10.0, 3.0);
    pub const C2_ATTACK: R = r(1.0, 100.0, 10.0);
    pub const C2_RELEASE: R = r(30.0, 3000.0, 300.0);
    pub const MAKEUP: R = r(-6.0, 24.0, 0.0);
    pub const PCT: R = r(0.0, 100.0, 100.0);

    pub const SAT_DRIVE: R = r(0.0, 30.0, 6.0);

    pub const LOW_F: R = r(50.0, 500.0, 150.0);
    pub const SHELF_G: R = r(-12.0, 12.0, 0.0);
    pub const PRES_F: R = r(1000.0, 8000.0, 3500.0);
    pub const PRES_Q: R = r(0.3, 4.0, 0.9);
    pub const AIR_F: R = r(5000.0, 20000.0, 12000.0);
    pub const AIR_G: R = r(-6.0, 15.0, 0.0);

    pub const DBL_AMOUNT: R = r(0.0, 100.0, 35.0);
    pub const DBL_WIDTH: R = r(0.0, 100.0, 80.0);
    pub const DBL_DELAY: R = r(5.0, 45.0, 16.0);
    pub const DBL_DETUNE: R = r(0.0, 30.0, 8.0);

    pub const DLY_TIME: R = r(10.0, 2000.0, 350.0);
    pub const DLY_FB: R = r(0.0, 95.0, 30.0);
    pub const DLY_MIX: R = r(0.0, 100.0, 15.0);
    pub const DLY_HPF: R = r(20.0, 2000.0, 250.0);
    pub const DLY_LPF: R = r(1000.0, 20000.0, 6000.0);
    pub const DUCK: R = r(0.0, 100.0, 40.0);

    pub const REV_SIZE: R = r(0.0, 100.0, 50.0);
    pub const REV_DECAY: R = r(0.2, 10.0, 1.8);
    pub const REV_PRE: R = r(0.0, 200.0, 25.0);
    pub const REV_DAMP: R = r(1000.0, 20000.0, 7000.0);
    pub const REV_HPF: R = r(20.0, 1500.0, 250.0);
    pub const REV_MIX: R = r(0.0, 100.0, 12.0);
    pub const REV_WIDTH: R = r(0.0, 100.0, 100.0);
    pub const REV_DUCK: R = r(0.0, 100.0, 20.0);

    pub const LIM_DRIVE: R = r(0.0, 18.0, 0.0);
    pub const LIM_CEIL: R = r(-12.0, 0.0, -1.0);
    pub const LIM_REL: R = r(5.0, 500.0, 60.0);
}

impl R {
    #[inline]
    pub fn clamp(&self, v: f32) -> f32 {
        if v.is_finite() {
            v.clamp(self.min, self.max)
        } else {
            self.def
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        use ranges::*;
        Settings {
            input_gain_db: IN_GAIN.def,
            gate: GateS {
                enabled: false,
                threshold_db: GATE_THRESH.def,
                range_db: GATE_RANGE.def,
                attack_ms: GATE_ATTACK.def,
                hold_ms: GATE_HOLD.def,
                release_ms: GATE_RELEASE.def,
            },
            tune: TuneS {
                enabled: false,
                key: Key::C,
                scale: Scale::Chromatic,
                retune_ms: TUNE_SPEED.def,
                strength_pct: TUNE_AMOUNT.def,
                pitch_semi: TUNE_PITCH.def,
                formant_semi: TUNE_FORMANT.def,
                humanize_pct: TUNE_HUMANIZE.def,
                flex_pct: TUNE_FLEX.def,
            },
            eq: EqS {
                enabled: true,
                hpf_hz: HPF.def,
                hpf_slope: Slope::Db24,
                lpf_hz: LPF.def,
                mud_hz: MUD_F.def,
                mud_db: 0.0,
                mud_q: BELL_Q.def,
                mid_hz: MID_F.def,
                mid_db: 0.0,
                mid_q: 1.5,
                analog_pct: ANALOG.def,
            },
            deesser: DeEssS {
                enabled: false,
                freq_hz: DS_F.def,
                threshold_db: DS_THRESH.def,
                range_db: DS_RANGE.def,
            },
            comp1: CompS {
                enabled: false,
                threshold_db: C1_THRESH.def,
                ratio: C1_RATIO.def,
                attack_ms: C1_ATTACK.def,
                release_ms: C1_RELEASE.def,
                makeup_db: 0.0,
                mix_pct: 100.0,
            },
            comp2: CompS {
                enabled: false,
                threshold_db: C2_THRESH.def,
                ratio: C2_RATIO.def,
                attack_ms: C2_ATTACK.def,
                release_ms: C2_RELEASE.def,
                makeup_db: 0.0,
                mix_pct: 100.0,
            },
            saturation: SatS {
                enabled: false,
                mode: SatType::Warm,
                drive_db: SAT_DRIVE.def,
                mix_pct: 100.0,
            },
            tone: ToneS {
                enabled: false,
                low_hz: LOW_F.def,
                low_db: 0.0,
                presence_hz: PRES_F.def,
                presence_db: 0.0,
                presence_q: PRES_Q.def,
                air_hz: AIR_F.def,
                air_db: 0.0,
                analog_pct: ANALOG.def,
            },
            doubler: DoubleS {
                enabled: false,
                amount_pct: DBL_AMOUNT.def,
                width_pct: DBL_WIDTH.def,
                delay_ms: DBL_DELAY.def,
                detune_cents: DBL_DETUNE.def,
            },
            delay: DelayS {
                enabled: false,
                sync: DelaySync::Quarter,
                time_ms: DLY_TIME.def,
                feedback_pct: DLY_FB.def,
                mix_pct: DLY_MIX.def,
                pingpong: true,
                hpf_hz: DLY_HPF.def,
                lpf_hz: DLY_LPF.def,
                duck_pct: DUCK.def,
            },
            reverb: ReverbS {
                enabled: false,
                size_pct: REV_SIZE.def,
                decay_s: REV_DECAY.def,
                predelay_ms: REV_PRE.def,
                damping_hz: REV_DAMP.def,
                hpf_hz: REV_HPF.def,
                mix_pct: REV_MIX.def,
                width_pct: REV_WIDTH.def,
                duck_pct: REV_DUCK.def,
            },
            limiter: LimS {
                enabled: true,
                drive_db: LIM_DRIVE.def,
                ceiling_db: LIM_CEIL.def,
                release_ms: LIM_REL.def,
            },
            output_gain_db: OUT_GAIN.def,
        }
    }
}

impl Settings {
    /// Clamps every value into its valid range (protects against odd AI output / NaN).
    pub fn sanitized(mut self) -> Self {
        use ranges::*;
        let s = &mut self;
        s.input_gain_db = IN_GAIN.clamp(s.input_gain_db);
        s.output_gain_db = OUT_GAIN.clamp(s.output_gain_db);
        s.gate.threshold_db = GATE_THRESH.clamp(s.gate.threshold_db);
        s.gate.range_db = GATE_RANGE.clamp(s.gate.range_db);
        s.gate.attack_ms = GATE_ATTACK.clamp(s.gate.attack_ms);
        s.gate.hold_ms = GATE_HOLD.clamp(s.gate.hold_ms);
        s.gate.release_ms = GATE_RELEASE.clamp(s.gate.release_ms);
        s.tune.retune_ms = TUNE_SPEED.clamp(s.tune.retune_ms);
        s.tune.strength_pct = TUNE_AMOUNT.clamp(s.tune.strength_pct);
        s.tune.pitch_semi = TUNE_PITCH.clamp(s.tune.pitch_semi);
        s.tune.formant_semi = TUNE_FORMANT.clamp(s.tune.formant_semi);
        s.tune.humanize_pct = TUNE_HUMANIZE.clamp(s.tune.humanize_pct);
        s.tune.flex_pct = TUNE_FLEX.clamp(s.tune.flex_pct);
        s.eq.hpf_hz = HPF.clamp(s.eq.hpf_hz);
        s.eq.lpf_hz = LPF.clamp(s.eq.lpf_hz);
        s.eq.mud_hz = MUD_F.clamp(s.eq.mud_hz);
        s.eq.mud_db = MUD_G.clamp(s.eq.mud_db);
        s.eq.mud_q = BELL_Q.clamp(s.eq.mud_q);
        s.eq.mid_hz = MID_F.clamp(s.eq.mid_hz);
        s.eq.mid_db = MID_G.clamp(s.eq.mid_db);
        s.eq.mid_q = BELL_Q.clamp(s.eq.mid_q);
        s.eq.analog_pct = ANALOG.clamp(s.eq.analog_pct);
        s.deesser.freq_hz = DS_F.clamp(s.deesser.freq_hz);
        s.deesser.threshold_db = DS_THRESH.clamp(s.deesser.threshold_db);
        s.deesser.range_db = DS_RANGE.clamp(s.deesser.range_db);
        for (c, th, ra, at, re) in [
            (&mut s.comp1, C1_THRESH, C1_RATIO, C1_ATTACK, C1_RELEASE),
            (&mut s.comp2, C2_THRESH, C2_RATIO, C2_ATTACK, C2_RELEASE),
        ] {
            c.threshold_db = th.clamp(c.threshold_db);
            c.ratio = ra.clamp(c.ratio);
            c.attack_ms = at.clamp(c.attack_ms);
            c.release_ms = re.clamp(c.release_ms);
            c.makeup_db = MAKEUP.clamp(c.makeup_db);
            c.mix_pct = PCT.clamp(c.mix_pct);
        }
        s.saturation.drive_db = SAT_DRIVE.clamp(s.saturation.drive_db);
        s.saturation.mix_pct = PCT.clamp(s.saturation.mix_pct);
        s.tone.low_hz = LOW_F.clamp(s.tone.low_hz);
        s.tone.low_db = SHELF_G.clamp(s.tone.low_db);
        s.tone.presence_hz = PRES_F.clamp(s.tone.presence_hz);
        s.tone.presence_db = SHELF_G.clamp(s.tone.presence_db);
        s.tone.presence_q = PRES_Q.clamp(s.tone.presence_q);
        s.tone.air_hz = AIR_F.clamp(s.tone.air_hz);
        s.tone.air_db = AIR_G.clamp(s.tone.air_db);
        s.tone.analog_pct = ANALOG.clamp(s.tone.analog_pct);
        s.doubler.amount_pct = DBL_AMOUNT.clamp(s.doubler.amount_pct);
        s.doubler.width_pct = DBL_WIDTH.clamp(s.doubler.width_pct);
        s.doubler.delay_ms = DBL_DELAY.clamp(s.doubler.delay_ms);
        s.doubler.detune_cents = DBL_DETUNE.clamp(s.doubler.detune_cents);
        s.delay.time_ms = DLY_TIME.clamp(s.delay.time_ms);
        s.delay.feedback_pct = DLY_FB.clamp(s.delay.feedback_pct);
        s.delay.mix_pct = DLY_MIX.clamp(s.delay.mix_pct);
        s.delay.hpf_hz = DLY_HPF.clamp(s.delay.hpf_hz);
        s.delay.lpf_hz = DLY_LPF.clamp(s.delay.lpf_hz);
        s.delay.duck_pct = DUCK.clamp(s.delay.duck_pct);
        s.reverb.size_pct = REV_SIZE.clamp(s.reverb.size_pct);
        s.reverb.decay_s = REV_DECAY.clamp(s.reverb.decay_s);
        s.reverb.predelay_ms = REV_PRE.clamp(s.reverb.predelay_ms);
        s.reverb.damping_hz = REV_DAMP.clamp(s.reverb.damping_hz);
        s.reverb.hpf_hz = REV_HPF.clamp(s.reverb.hpf_hz);
        s.reverb.mix_pct = REV_MIX.clamp(s.reverb.mix_pct);
        s.reverb.width_pct = REV_WIDTH.clamp(s.reverb.width_pct);
        s.reverb.duck_pct = REV_DUCK.clamp(s.reverb.duck_pct);
        s.limiter.drive_db = LIM_DRIVE.clamp(s.limiter.drive_db);
        s.limiter.ceiling_db = LIM_CEIL.clamp(s.limiter.ceiling_db);
        s.limiter.release_ms = LIM_REL.clamp(s.limiter.release_ms);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_roundtrip_and_case_insensitive_enums() {
        let spec = ChainSpec {
            name: "Test".into(),
            explanation: "x".into(),
            external_plugins: vec![ExternalStep {
                plugin: "Auto-Tune Pro".into(),
                slot: Slot::Before,
                replaces: Replaces::Tune,
                settings: "Retune 0".into(),
            }],
            settings: Settings::default(),
        };
        let js = serde_json::to_string(&spec).unwrap();
        assert!(js.contains("\"external_plugins\":[{\"plugin\":\"Auto-Tune Pro\",\"slot\":\"before\",\"replaces\":\"tune\""));
        assert!(js.contains("\"gate\":{"));
        assert!(js.contains("\"sync\":\"1/4\""));
        let back: ChainSpec = serde_json::from_str(&js).unwrap();
        assert_eq!(back, spec);
        let js2 = js.replace("\"chromatic\"", "\"Chromatic\"").replace("\"24dB\"", "\"24DB\"");
        let back2: ChainSpec = serde_json::from_str(&js2).unwrap();
        assert_eq!(back2.settings.tune.scale, Scale::Chromatic);
        assert_eq!(back2.settings.eq.hpf_slope, Slope::Db24);
    }

    #[test]
    fn sanitize_clamps() {
        let mut s = Settings::default();
        s.comp1.ratio = 999.0;
        s.reverb.decay_s = f32::NAN;
        let s = s.sanitized();
        assert_eq!(s.comp1.ratio, 20.0);
        assert_eq!(s.reverb.decay_s, ranges::REV_DECAY.def);
    }
}
