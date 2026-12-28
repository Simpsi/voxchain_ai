//! Shared data model: the complete vocal chain settings in real units. This is what the DSP
//! consumes, what the AI produces (as JSON) and what presets are made of.

use nice_plug::prelude::Enum;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Case-insensitive string enums that are shared by the parameter system (nice-plug `Enum`)
/// and the JSON model (serde).
///
/// The JSON string of a variant is also its stable parameter id (`#[id]`): the host state stores
/// that id instead of the variant index, so variants can be added later without breaking saved
/// projects. States saved before ids existed hold the index and still load, because existing
/// variants never change their order (new ones are only appended).
macro_rules! string_enum {
    ($name:ident { $( $(#[$m:meta])* $var:ident => $s:literal ),+ $(,)? }) => {
        #[derive(Enum, Clone, Copy, Debug, PartialEq, Eq, Default)]
        pub enum $name {
            $( $(#[$m])* #[id = $s] $var ),+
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

// The variant order is the DSP's scale index (`dsp::pitch::scale_mask`): only append.
string_enum!(Scale {
    #[default]
    #[name = "Chromatisch"] Chromatic => "chromatic",
    #[name = "Dur"] Major => "major",
    #[name = "Moll"] Minor => "minor",
    #[name = "Harmonisch Moll"] HarmonicMinor => "harmonic_minor",
    #[name = "Dur-Pentatonik"] MajorPentatonic => "major_pentatonic",
    #[name = "Moll-Pentatonik"] MinorPentatonic => "minor_pentatonic",
    #[name = "Dorisch"] Dorian => "dorian",
    #[name = "Phrygisch"] Phrygian => "phrygian",
    #[name = "Mixolydisch"] Mixolydian => "mixolydian",
    #[name = "Blues"] Blues => "blues",
});

string_enum!(Slope {
    #[name = "12 dB/Okt."] Db12 => "12dB",
    #[default]
    #[name = "24 dB/Okt."] Db24 => "24dB",
});

// Only append (the DSP maps the variants, old states may hold the index).
string_enum!(SatType {
    #[default]
    #[name = "Warm"] Warm => "warm",
    #[name = "Tape"] Tape => "tape",
    #[name = "Crunch"] Crunch => "crunch",
    #[name = "Fuzz"] Fuzz => "fuzz",
    #[name = "Bitcrush"] Bitcrush => "bitcrush",
});

string_enum!(DelaySync {
    #[name = "Frei (ms)"] Free => "free",
    #[name = "1/2"] Half => "1/2",
    #[default]
    #[name = "1/4"] Quarter => "1/4",
    #[name = "1/4 punktiert"] QuarterDotted => "1/4D",
    #[name = "1/4 Triole"] QuarterTriplet => "1/4T",
    #[name = "1/8"] Eighth => "1/8",
    #[name = "1/8 punktiert"] EighthDotted => "1/8D",
    #[name = "1/8 Triole"] EighthTriplet => "1/8T",
    #[name = "1/16"] Sixteenth => "1/16",
});

string_enum!(DelayMode {
    #[default]
    #[name = "Normal"] Normal => "normal",
    #[name = "Rückwärts"] Reverse => "reverse",
});

string_enum!(AnalogType {
    #[default]
    #[name = "Röhre"] Tube => "tube",
    #[name = "Trafo"] Iron => "iron",
});

// Effects of the two FX units: only append.
string_enum!(FxType {
    #[default]
    #[name = "Chorus"] Chorus => "chorus",
    #[name = "Flanger"] Flanger => "flanger",
    #[name = "Phaser"] Phaser => "phaser",
    #[name = "Wobble"] Wobble => "wobble",
    #[name = "Auto-Pan"] AutoPan => "autopan",
    #[name = "Tremolo"] Tremolo => "tremolo",
    #[name = "Stutter"] Stutter => "stutter",
    #[name = "Filter-Sweep"] Sweep => "sweep",
    #[name = "Telefon"] Phone => "phone",
    #[name = "Robot"] Robot => "robot",
    #[name = "OTT"] Ott => "ott",
    #[name = "Tape-Stop"] TapeStop => "tapestop",
});

string_enum!(FxRate {
    #[name = "2 Takte"] Bars2 => "2/1",
    #[name = "1 Takt"] Bar => "1/1",
    #[name = "1/2"] Half => "1/2",
    #[default]
    #[name = "1/4"] Quarter => "1/4",
    #[name = "1/4 Triole"] QuarterTriplet => "1/4T",
    #[name = "1/8"] Eighth => "1/8",
    #[name = "1/8 Triole"] EighthTriplet => "1/8T",
    #[name = "1/16"] Sixteenth => "1/16",
    #[name = "1/16 Triole"] SixteenthTriplet => "1/16T",
    #[name = "1/32"] ThirtySecond => "1/32",
});

impl FxRate {
    /// Length in quarter-note beats.
    pub fn beats(self) -> f32 {
        match self {
            FxRate::Bars2 => 8.0,
            FxRate::Bar => 4.0,
            FxRate::Half => 2.0,
            FxRate::Quarter => 1.0,
            FxRate::QuarterTriplet => 2.0 / 3.0,
            FxRate::Eighth => 0.5,
            FxRate::EighthTriplet => 1.0 / 3.0,
            FxRate::Sixteenth => 0.25,
            FxRate::SixteenthTriplet => 1.0 / 6.0,
            FxRate::ThirtySecond => 0.125,
        }
    }
}

impl FxType {
    /// Whether the rate does anything.
    pub fn uses_rate(self) -> bool {
        !matches!(self, FxType::Phone | FxType::Robot | FxType::Ott)
    }

    /// A good starting point: what the effect is set to when it is picked in the window.
    pub fn start(self) -> FxS {
        let (rate, amount_pct, color_pct, mix_pct) = match self {
            FxType::Chorus => (FxRate::Half, 50.0, 40.0, 60.0),
            FxType::Flanger => (FxRate::Bar, 60.0, 55.0, 70.0),
            FxType::Phaser => (FxRate::Half, 60.0, 45.0, 80.0),
            FxType::Wobble => (FxRate::Eighth, 45.0, 30.0, 100.0),
            FxType::AutoPan => (FxRate::Quarter, 80.0, 0.0, 100.0),
            FxType::Tremolo => (FxRate::Sixteenth, 90.0, 60.0, 100.0),
            FxType::Stutter => (FxRate::Sixteenth, 30.0, 0.0, 100.0),
            FxType::Sweep => (FxRate::Bar, 70.0, 30.0, 100.0),
            FxType::Phone => (FxRate::Quarter, 60.0, 35.0, 100.0),
            FxType::Robot => (FxRate::Quarter, 60.0, 40.0, 70.0),
            FxType::Ott => (FxRate::Quarter, 40.0, 55.0, 100.0),
            FxType::TapeStop => (FxRate::Quarter, 100.0, 50.0, 100.0),
        };
        FxS { enabled: true, kind: self, rate, amount_pct, color_pct, mix_pct }
    }
}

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
#[serde(default)]
pub struct GateS {
    pub enabled: bool,
    pub threshold_db: f32,
    pub range_db: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
    /// de-breath: breaths turned down by this much (0..24 dB, 0 = off)
    pub breath_db: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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
    /// REC mode for monitoring while recording: ~14 ms instead of 46 ms latency, varispeed only
    /// (Formant is ignored). Changes the latency, so it is not automatable.
    pub rec: bool,
    /// tuning reference in cents (-50..+50): the scale grid sits at A4 = 440 Hz * 2^(cents/1200)
    pub reference_cents: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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
    /// tube: mostly 2nd harmonics; iron (transformer): mostly 3rd
    pub analog_type: AnalogType,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeEssS {
    pub enabled: bool,
    pub freq_hz: f32,
    pub threshold_db: f32,
    pub range_db: f32,
    /// the threshold follows the level of the voice (off: absolute dBFS, as up to 1.4; saved
    /// chains without this field are from then)
    #[serde(default)]
    pub relative: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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
#[serde(default)]
pub struct SatS {
    pub enabled: bool,
    pub mode: SatType,
    pub drive_db: f32,
    pub mix_pct: f32,
    /// Bitcrush: bit depth (4..16)
    pub bits: f32,
    /// Bitcrush: sample-and-hold rate (2..24 kHz)
    pub rate_hz: f32,
    /// low-pass after the curve (2..20 kHz, 20 kHz = off)
    pub tone_hz: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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
    /// tube: mostly 2nd harmonics; iron (transformer): mostly 3rd
    pub analog_type: AnalogType,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DoubleS {
    pub enabled: bool,
    pub amount_pct: f32,
    pub width_pct: f32,
    pub delay_ms: f32,
    pub detune_cents: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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
    /// normal or reverse echoes
    pub mode: DelayMode,
    /// auto-throw: at the end of a phrase the echoes open up and ring longer (0..100 %, 0 = off)
    pub throw_pct: f32,
    /// length of a throw in quarter notes (0.5..4); also used by the reverb throw
    pub throw_beats: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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
    /// auto-throw: at the end of a phrase the reverb opens up and its tail grows
    /// (0..100 %, 0 = off; length = the delay's `throw_beats`)
    pub throw_pct: f32,
}

/// One FX unit (after Double + Stack, before Delay and Reverb).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FxS {
    pub enabled: bool,
    pub kind: FxType,
    /// cycle or slice length, in tempo
    pub rate: FxRate,
    /// depth of the effect (0..100 %)
    pub amount_pct: f32,
    /// the effect's second character control, e.g. feedback or hardness (0..100 %)
    pub color_pct: f32,
    pub mix_pct: f32,
}

/// Auto-Level: rides the vocal towards a target loudness (before Comp 1).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LevelS {
    pub enabled: bool,
    /// target loudness, RMS dBFS (-30..-10)
    pub target_db: f32,
    /// largest ride either way (0..12 dB)
    pub range_db: f32,
    /// 20 instead of 6 dB/s
    pub fast: bool,
    /// how far the target follows the beat's loudness (0..100 %)
    pub beat_follow_pct: f32,
}

/// Smooth: resonance suppressor after Tone & Air, turns down single harsh frequencies
/// (1.8-12.6 kHz) while they stick out.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmoothS {
    pub enabled: bool,
    /// share of what sticks out that is removed (0..100 %, at most 12 dB at 100 %)
    pub amount_pct: f32,
    /// how little a frequency has to stick out to count (0..100 %)
    pub sens_pct: f32,
}

/// Stack: two pitched copies of the vocal (octaves, fifths, harmonies), added in stereo before
/// Double, Delay and Reverb.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StackS {
    pub enabled: bool,
    /// layer 1: interval in semitones (-12..+12, whole steps), level (0..100 %, 0 = off),
    /// pan (-100 = left .. +100 = right)
    pub semi1: f32,
    pub level1_pct: f32,
    pub pan1: f32,
    /// layer 2, same as layer 1
    pub semi2: f32,
    pub level2_pct: f32,
    pub pan2: f32,
    /// with Tune on: intervals snap to the key and scale (a third stays in key)
    pub in_key: bool,
    /// band-pass of the layers
    pub hpf_hz: f32,
    pub lpf_hz: f32,
    /// timing spread between the layers (0..40 ms)
    pub spread_ms: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimS {
    pub enabled: bool,
    pub drive_db: f32,
    pub ceiling_db: f32,
    pub release_ms: f32,
}

/// The complete chain. Field order = signal flow.
///
/// Every persisted struct here uses `#[serde(default)]`: a file or project state that lacks a
/// field (older or newer version, hand-edited) loads with the default for that field instead of
/// failing as a whole. The container attribute takes the module's default (`Settings::default()`);
/// a field-level `#[serde(default)]` would take the type's (0.0) instead, e.g. a 0 Hz tone filter.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub input_gain_db: f32,
    pub gate: GateS,
    pub tune: TuneS,
    pub eq: EqS,
    pub deesser: DeEssS,
    pub level: LevelS,
    pub comp1: CompS,
    pub comp2: CompS,
    pub saturation: SatS,
    pub tone: ToneS,
    pub smooth: SmoothS,
    pub stack: StackS,
    pub doubler: DoubleS,
    pub fx1: FxS,
    pub fx2: FxS,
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
#[serde(default)]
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
#[serde(default)]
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
    /// Clamps settings and trims the plugin list to something the UI can show. The same plugin
    /// twice in the same place is dropped, and a module an own plugin `replaces` is switched off
    /// (it would otherwise process twice, e.g. double tuning).
    pub fn sanitized(mut self) -> Self {
        self.settings = self.settings.sanitized();
        self.external_plugins.retain(|e| !e.plugin.trim().is_empty());
        for e in &mut self.external_plugins {
            e.plugin = e.plugin.trim().chars().take(60).collect();
            e.settings = e.settings.trim().chars().take(300).collect();
        }
        let mut seen: Vec<(String, Slot)> = Vec::new();
        self.external_plugins.retain(|e| {
            let k = (crate::plugins::name_key(&e.plugin), e.slot);
            let dup = seen.contains(&k);
            seen.push(k);
            !dup
        });
        self.external_plugins.truncate(MAX_EXTERNAL);
        for e in &self.external_plugins {
            self.settings.set_module_enabled(e.replaces, false);
        }
        self
    }

    /// Checks the own plugins against the user's list ("Meine Plugins", `config.my_plugins`)
    /// before a chain is applied: names are snapped to the user's spelling, plugins the user
    /// does not have are removed, and a module that only a removed plugin replaced is switched
    /// back on. An empty list means "unknown", then nothing is removed.
    /// Returns the removed plugin names (for a status message).
    pub fn match_own_plugins(&mut self, my_plugins: &[String]) -> Vec<String> {
        if my_plugins.is_empty() || self.external_plugins.is_empty() {
            return Vec::new();
        }
        let mut kept: Vec<ExternalStep> = Vec::new();
        let mut removed: Vec<ExternalStep> = Vec::new();
        for mut e in std::mem::take(&mut self.external_plugins) {
            match crate::plugins::best_match(&e.plugin, my_plugins) {
                Some(real) => {
                    e.plugin = real.to_string();
                    kept.push(e);
                }
                None => removed.push(e),
            }
        }
        for r in &removed {
            if r.replaces != Replaces::Nothing && !kept.iter().any(|k| k.replaces == r.replaces) {
                self.settings.set_module_enabled(r.replaces, true);
            }
        }
        self.external_plugins = kept;
        // two spellings may have snapped to the same plugin
        *self = std::mem::take(self).sanitized();
        removed.into_iter().map(|e| e.plugin).collect()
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
    pub const GATE_BREATH: R = r(0.0, 24.0, 0.0);

    pub const TUNE_SPEED: R = r(0.0, 200.0, 20.0);
    pub const TUNE_AMOUNT: R = r(0.0, 100.0, 100.0);
    pub const TUNE_PITCH: R = r(-12.0, 12.0, 0.0);
    pub const TUNE_FORMANT: R = r(-5.0, 5.0, 0.0);
    pub const TUNE_HUMANIZE: R = r(0.0, 100.0, 0.0);
    pub const TUNE_FLEX: R = r(0.0, 100.0, 0.0);
    pub const TUNE_REF: R = r(-50.0, 50.0, 0.0);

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
    pub const SAT_BITS: R = r(4.0, 16.0, 8.0);
    pub const SAT_RATE: R = r(2000.0, 24000.0, 8000.0);
    /// 20 kHz = off
    pub const SAT_TONE: R = r(2000.0, 20000.0, 20000.0);

    pub const SM_AMOUNT: R = r(0.0, 100.0, 50.0);
    pub const SM_SENS: R = r(0.0, 100.0, 50.0);
    pub const LVL_TARGET: R = r(-30.0, -10.0, -18.0);
    pub const LVL_RANGE: R = r(0.0, 12.0, 6.0);
    pub const LVL_BEAT: R = r(0.0, 100.0, 0.0);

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

    pub const STK_SEMI: R = r(-12.0, 12.0, 12.0);
    pub const STK_LEVEL: R = r(0.0, 100.0, 35.0);
    pub const STK_PAN: R = r(-100.0, 100.0, -50.0);
    pub const STK2_SEMI: R = r(-12.0, 12.0, 7.0);
    pub const STK2_LEVEL: R = r(0.0, 100.0, 0.0);
    pub const STK2_PAN: R = r(-100.0, 100.0, 50.0);
    pub const STK_HPF: R = r(80.0, 1000.0, 150.0);
    pub const STK_LPF: R = r(2000.0, 20000.0, 12000.0);
    pub const STK_SPREAD: R = r(0.0, 40.0, 15.0);

    pub const FX_AMOUNT: R = r(0.0, 100.0, 50.0);
    pub const FX_COLOR: R = r(0.0, 100.0, 40.0);
    pub const FX_MIX: R = r(0.0, 100.0, 60.0);

    pub const DLY_TIME: R = r(10.0, 2000.0, 350.0);
    pub const DLY_FB: R = r(0.0, 95.0, 30.0);
    pub const DLY_MIX: R = r(0.0, 100.0, 15.0);
    pub const DLY_HPF: R = r(20.0, 2000.0, 250.0);
    pub const DLY_LPF: R = r(1000.0, 20000.0, 6000.0);
    pub const DUCK: R = r(0.0, 100.0, 40.0);
    pub const THROW: R = r(0.0, 100.0, 0.0);
    pub const THROW_BEATS: R = r(0.5, 4.0, 1.0);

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
                breath_db: GATE_BREATH.def,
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
                rec: false,
                reference_cents: TUNE_REF.def,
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
                analog_type: AnalogType::Tube,
            },
            deesser: DeEssS {
                enabled: false,
                freq_hz: DS_F.def,
                threshold_db: DS_THRESH.def,
                range_db: DS_RANGE.def,
                relative: true,
            },
            level: LevelS {
                enabled: false,
                target_db: LVL_TARGET.def,
                range_db: LVL_RANGE.def,
                fast: false,
                beat_follow_pct: LVL_BEAT.def,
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
                bits: SAT_BITS.def,
                rate_hz: SAT_RATE.def,
                tone_hz: SAT_TONE.def,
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
                analog_type: AnalogType::Tube,
            },
            smooth: SmoothS { enabled: false, amount_pct: SM_AMOUNT.def, sens_pct: SM_SENS.def },
            stack: StackS {
                enabled: false,
                semi1: STK_SEMI.def,
                level1_pct: STK_LEVEL.def,
                pan1: STK_PAN.def,
                semi2: STK2_SEMI.def,
                level2_pct: STK2_LEVEL.def,
                pan2: STK2_PAN.def,
                in_key: true,
                hpf_hz: STK_HPF.def,
                lpf_hz: STK_LPF.def,
                spread_ms: STK_SPREAD.def,
            },
            doubler: DoubleS {
                enabled: false,
                amount_pct: DBL_AMOUNT.def,
                width_pct: DBL_WIDTH.def,
                delay_ms: DBL_DELAY.def,
                detune_cents: DBL_DETUNE.def,
            },
            fx1: FxS { enabled: false, kind: FxType::Chorus, rate: FxRate::Half, amount_pct: FX_AMOUNT.def, color_pct: FX_COLOR.def, mix_pct: FX_MIX.def },
            fx2: FxS { enabled: false, kind: FxType::Chorus, rate: FxRate::Half, amount_pct: FX_AMOUNT.def, color_pct: FX_COLOR.def, mix_pct: FX_MIX.def },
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
                mode: DelayMode::Normal,
                throw_pct: THROW.def,
                throw_beats: THROW_BEATS.def,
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
                throw_pct: THROW.def,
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

// Defaults of the single modules (a missing field in a module loads with these).
macro_rules! module_default {
    ($($t:ident => $f:ident),+ $(,)?) => {
        $(impl Default for $t {
            fn default() -> Self {
                Settings::default().$f
            }
        })+
    };
}

module_default!(GateS => gate, TuneS => tune, EqS => eq, DeEssS => deesser, LevelS => level, SmoothS => smooth, CompS => comp1,
    SatS => saturation, ToneS => tone, StackS => stack, DoubleS => doubler, FxS => fx1, DelayS => delay, ReverbS => reverb,
    LimS => limiter);

impl Settings {
    /// Switches the module an own plugin takes over on or off (`Replaces::Nothing`: no-op).
    pub fn set_module_enabled(&mut self, m: Replaces, on: bool) {
        match m {
            Replaces::Nothing => {}
            Replaces::Gate => self.gate.enabled = on,
            Replaces::Tune => self.tune.enabled = on,
            Replaces::Eq => self.eq.enabled = on,
            Replaces::Deesser => self.deesser.enabled = on,
            Replaces::Comp1 => self.comp1.enabled = on,
            Replaces::Comp2 => self.comp2.enabled = on,
            Replaces::Saturation => self.saturation.enabled = on,
            Replaces::Tone => self.tone.enabled = on,
            Replaces::Doubler => self.doubler.enabled = on,
            Replaces::Delay => self.delay.enabled = on,
            Replaces::Reverb => self.reverb.enabled = on,
            Replaces::Limiter => self.limiter.enabled = on,
        }
    }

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
        s.gate.breath_db = GATE_BREATH.clamp(s.gate.breath_db);
        s.tune.retune_ms = TUNE_SPEED.clamp(s.tune.retune_ms);
        s.tune.strength_pct = TUNE_AMOUNT.clamp(s.tune.strength_pct);
        s.tune.pitch_semi = TUNE_PITCH.clamp(s.tune.pitch_semi);
        s.tune.formant_semi = TUNE_FORMANT.clamp(s.tune.formant_semi);
        s.tune.humanize_pct = TUNE_HUMANIZE.clamp(s.tune.humanize_pct);
        s.tune.flex_pct = TUNE_FLEX.clamp(s.tune.flex_pct);
        s.tune.reference_cents = TUNE_REF.clamp(s.tune.reference_cents);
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
        s.smooth.amount_pct = SM_AMOUNT.clamp(s.smooth.amount_pct);
        s.smooth.sens_pct = SM_SENS.clamp(s.smooth.sens_pct);
        s.level.target_db = LVL_TARGET.clamp(s.level.target_db);
        s.level.range_db = LVL_RANGE.clamp(s.level.range_db);
        s.level.beat_follow_pct = LVL_BEAT.clamp(s.level.beat_follow_pct);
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
        s.saturation.bits = SAT_BITS.clamp(s.saturation.bits);
        s.saturation.rate_hz = SAT_RATE.clamp(s.saturation.rate_hz);
        s.saturation.tone_hz = SAT_TONE.clamp(s.saturation.tone_hz);
        s.tone.low_hz = LOW_F.clamp(s.tone.low_hz);
        s.tone.low_db = SHELF_G.clamp(s.tone.low_db);
        s.tone.presence_hz = PRES_F.clamp(s.tone.presence_hz);
        s.tone.presence_db = SHELF_G.clamp(s.tone.presence_db);
        s.tone.presence_q = PRES_Q.clamp(s.tone.presence_q);
        s.tone.air_hz = AIR_F.clamp(s.tone.air_hz);
        s.tone.air_db = AIR_G.clamp(s.tone.air_db);
        s.tone.analog_pct = ANALOG.clamp(s.tone.analog_pct);
        let k = &mut s.stack;
        k.semi1 = STK_SEMI.clamp(k.semi1).round();
        k.semi2 = STK2_SEMI.clamp(k.semi2).round();
        k.level1_pct = STK_LEVEL.clamp(k.level1_pct);
        k.level2_pct = STK2_LEVEL.clamp(k.level2_pct);
        k.pan1 = STK_PAN.clamp(k.pan1);
        k.pan2 = STK2_PAN.clamp(k.pan2);
        k.hpf_hz = STK_HPF.clamp(k.hpf_hz);
        k.lpf_hz = STK_LPF.clamp(k.lpf_hz);
        k.spread_ms = STK_SPREAD.clamp(k.spread_ms);
        s.doubler.amount_pct = DBL_AMOUNT.clamp(s.doubler.amount_pct);
        s.doubler.width_pct = DBL_WIDTH.clamp(s.doubler.width_pct);
        s.doubler.delay_ms = DBL_DELAY.clamp(s.doubler.delay_ms);
        s.doubler.detune_cents = DBL_DETUNE.clamp(s.doubler.detune_cents);
        for f in [&mut s.fx1, &mut s.fx2] {
            f.amount_pct = FX_AMOUNT.clamp(f.amount_pct);
            f.color_pct = FX_COLOR.clamp(f.color_pct);
            f.mix_pct = FX_MIX.clamp(f.mix_pct);
        }
        s.delay.time_ms = DLY_TIME.clamp(s.delay.time_ms);
        s.delay.feedback_pct = DLY_FB.clamp(s.delay.feedback_pct);
        s.delay.mix_pct = DLY_MIX.clamp(s.delay.mix_pct);
        s.delay.hpf_hz = DLY_HPF.clamp(s.delay.hpf_hz);
        s.delay.lpf_hz = DLY_LPF.clamp(s.delay.lpf_hz);
        s.delay.duck_pct = DUCK.clamp(s.delay.duck_pct);
        s.delay.throw_pct = THROW.clamp(s.delay.throw_pct);
        s.delay.throw_beats = THROW_BEATS.clamp(s.delay.throw_beats);
        s.reverb.size_pct = REV_SIZE.clamp(s.reverb.size_pct);
        s.reverb.decay_s = REV_DECAY.clamp(s.reverb.decay_s);
        s.reverb.predelay_ms = REV_PRE.clamp(s.reverb.predelay_ms);
        s.reverb.damping_hz = REV_DAMP.clamp(s.reverb.damping_hz);
        s.reverb.hpf_hz = REV_HPF.clamp(s.reverb.hpf_hz);
        s.reverb.mix_pct = REV_MIX.clamp(s.reverb.mix_pct);
        s.reverb.width_pct = REV_WIDTH.clamp(s.reverb.width_pct);
        s.reverb.duck_pct = REV_DUCK.clamp(s.reverb.duck_pct);
        s.reverb.throw_pct = THROW.clamp(s.reverb.throw_pct);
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
    fn enums_have_stable_ids_and_appended_scales() {
        use nice_plug::prelude::Enum;
        // the JSON strings are the parameter ids; existing variants keep their index
        assert_eq!(Scale::ids().unwrap(), Scale::names().as_slice());
        assert_eq!(DelaySync::ids().unwrap()[4], "1/4T");
        assert_eq!(Key::ids().unwrap()[10], "A#");
        assert_eq!(Slope::ids().unwrap(), &["12dB", "24dB"]);
        assert_eq!(SatType::ids().unwrap(), &["warm", "tape", "crunch", "fuzz", "bitcrush"]);
        assert_eq!(&SatType::variants()[3..], &["Fuzz", "Bitcrush"]);
        assert_eq!(DelayMode::ids().unwrap(), &["normal", "reverse"]);
        assert_eq!(DelayMode::variants(), &["Normal", "Rückwärts"]);
        assert_eq!(Scale::MinorPentatonic.index(), 5);
        assert_eq!(
            [Scale::Dorian, Scale::Phrygian, Scale::Mixolydian, Scale::Blues].map(|s| (s.index(), s.as_str())),
            [(6, "dorian"), (7, "phrygian"), (8, "mixolydian"), (9, "blues")]
        );
        assert_eq!(&Scale::variants()[6..], &["Dorisch", "Phrygisch", "Mixolydisch", "Blues"]);
        assert_eq!(DelaySync::variants()[0], "Frei (ms)");
        assert_eq!(DelaySync::variants()[6], "1/8 punktiert");
        assert_eq!(DelaySync::variants()[7], "1/8 Triole");
        assert_eq!(Slope::variants()[0], "12 dB/Okt.");
    }

    #[test]
    fn missing_fields_load_with_defaults() {
        // a module without its newer fields, a chain without whole modules
        let js = r#"{"name": "Alt", "tune": {"enabled": true, "key": "A", "scale": "minor"}, "eq": {"hpf_hz": 120}}"#;
        let spec: ChainSpec = serde_json::from_str(js).unwrap();
        let d = Settings::default();
        assert!(spec.settings.tune.enabled);
        assert_eq!(spec.settings.tune.strength_pct, d.tune.strength_pct);
        assert_eq!(spec.settings.eq.hpf_hz, 120.0);
        assert_eq!(spec.settings.eq.mid_q, d.eq.mid_q);
        assert_eq!(spec.settings.reverb, d.reverb);
        assert!(spec.explanation.is_empty() && spec.external_plugins.is_empty());
        let step: ExternalStep = serde_json::from_str(r#"{"plugin": "Soothe2"}"#).unwrap();
        assert_eq!((step.slot, step.replaces), (Slot::Before, Replaces::Nothing));
    }

    #[test]
    fn new_features_are_off_by_default_and_in_old_files() {
        // a 1.3 chain (no 1.4 fields at all) and the defaults: every new feature is off
        let js = r#"{"name": "1.3", "gate": {"enabled": true, "threshold_db": -40}, "tune": {"enabled": true, "pitch_semi": 4},
                     "saturation": {"enabled": true, "mode": "tape"}, "delay": {"enabled": true}, "reverb": {"enabled": true}, "deesser": {"enabled": true}}"#;
        let old: ChainSpec = serde_json::from_str(js).unwrap();
        assert!(!old.settings.deesser.relative, "older projects keep the absolute threshold");
        assert!(Settings::default().deesser.relative);
        for s in [old.settings, Settings::default()] {
            assert_eq!(s.gate.breath_db, 0.0);
            assert!(!s.tune.rec && s.tune.reference_cents == 0.0);
            assert!(!s.fx1.enabled && !s.fx2.enabled, "older projects have no effects");
            assert!(!s.smooth.enabled, "older projects have no resonance suppressor");
            assert_eq!(s.level, LevelS { enabled: false, target_db: -18.0, range_db: 6.0, fast: false, beat_follow_pct: 0.0 });
            assert_eq!((s.saturation.bits, s.saturation.rate_hz, s.saturation.tone_hz), (8.0, 8000.0, 20000.0));
            assert_eq!(
                s.stack,
                StackS {
                    enabled: false,
                    semi1: 12.0,
                    level1_pct: 35.0,
                    pan1: -50.0,
                    semi2: 7.0,
                    level2_pct: 0.0,
                    pan2: 50.0,
                    in_key: true,
                    hpf_hz: 150.0,
                    lpf_hz: 12000.0,
                    spread_ms: 15.0,
                }
            );
            assert_eq!((s.delay.mode, s.delay.throw_pct, s.delay.throw_beats, s.reverb.throw_pct), (DelayMode::Normal, 0.0, 1.0, 0.0));
            assert_eq!(s, s.sanitized());
        }
        assert_eq!(old.settings.saturation.mode, SatType::Tape);
        assert_eq!(old.settings.tune.pitch_semi, 4.0);
        // a missing field inside a new struct takes that struct's default
        let s: Settings = serde_json::from_str(r#"{"stack": {"enabled": true, "level2_pct": 50}}"#).unwrap();
        assert!(s.stack.enabled && s.stack.level2_pct == 50.0 && s.stack.semi2 == 7.0 && s.stack.pan2 == 50.0);
        // stack intervals are whole semitones
        let mut s = Settings::default();
        s.stack.semi1 = 4.4;
        s.stack.semi2 = -30.0;
        let s = s.sanitized();
        assert_eq!((s.stack.semi1, s.stack.semi2), (4.0, -12.0));
    }

    #[test]
    fn replaced_modules_are_disabled_and_duplicates_removed() {
        let step = |p: &str, slot, replaces| ExternalStep { plugin: p.into(), slot, replaces, settings: String::new() };
        let mut s = Settings::default();
        s.tune.enabled = true;
        s.reverb.enabled = true;
        let spec = ChainSpec {
            name: "x".into(),
            external_plugins: vec![
                step("Auto-Tune Pro", Slot::Before, Replaces::Tune),
                step("auto-tune pro ", Slot::Before, Replaces::Tune),
                step("Valhalla VintageVerb", Slot::Post, Replaces::Nothing),
                step("Valhalla VintageVerb", Slot::After, Replaces::Nothing),
            ],
            settings: s,
            ..Default::default()
        }
        .sanitized();
        assert!(!spec.settings.tune.enabled, "an external tuner replaces VoxChain's tune");
        assert!(spec.settings.reverb.enabled);
        let names: Vec<_> = spec.external_plugins.iter().map(|e| (e.plugin.as_str(), e.slot)).collect();
        assert_eq!(names, vec![("Auto-Tune Pro", Slot::Before), ("Valhalla VintageVerb", Slot::Post), ("Valhalla VintageVerb", Slot::After)]);
    }

    #[test]
    fn own_plugins_are_snapped_or_removed() {
        let step = |p: &str, replaces| ExternalStep { plugin: p.into(), slot: Slot::Before, replaces, settings: "x".into() };
        let mine: Vec<String> = ["Antares Auto-Tune Pro", "FabFilter Pro-Q 3", "Soothe2"].iter().map(|s| s.to_string()).collect();
        let mut spec = ChainSpec {
            external_plugins: vec![
                step("Auto-Tune Pro", Replaces::Tune),
                step("Pro-Q 3", Replaces::Eq),
                step("Waves CLA-2A", Replaces::Comp2),
                step("soothe 2", Replaces::Nothing),
            ],
            ..Default::default()
        }
        .sanitized();
        spec.settings.comp2.enabled = true;
        spec = spec.sanitized();
        assert!(!spec.settings.comp2.enabled, "CLA-2A takes over comp2");
        let removed = spec.match_own_plugins(&mine);
        assert_eq!(removed, vec!["Waves CLA-2A"]);
        let names: Vec<&str> = spec.external_plugins.iter().map(|e| e.plugin.as_str()).collect();
        assert_eq!(names, vec!["Antares Auto-Tune Pro", "FabFilter Pro-Q 3", "Soothe2"]);
        assert!(spec.settings.comp2.enabled, "nothing replaces comp2 any more");
        assert!(!spec.settings.tune.enabled && !spec.settings.eq.enabled);
        // unknown list: nothing removed
        let mut spec2 = ChainSpec { external_plugins: vec![step("Whatever", Replaces::Nothing)], ..Default::default() };
        assert!(spec2.match_own_plugins(&[]).is_empty());
        assert_eq!(spec2.external_plugins.len(), 1);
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
