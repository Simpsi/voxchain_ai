//! Host-visible parameters (automatable in FL Studio) and their mapping to [`Settings`].

use crate::dsp::analyzer::AnalysisResult;
use crate::mic::{MicCurve, LIMITS, NO_GATE};
use crate::model::{ranges::*, AnalogType, DelayMode, DelaySync, FxRate, FxType, Key, SatType, Scale, Settings, Slope, R};
use nice_plug::prelude::*;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Saved state: a field that is missing or can't be read (older or newer version, damaged file)
/// becomes its default instead of failing the whole structure. Only for self-describing formats
/// (JSON), which is what projects and presets use.
pub(crate) fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(T::deserialize(v).unwrap_or_default())
}

/// Non-parameter state stored inside the FL project (chat history, last explanation...).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AiPersist {
    #[serde(deserialize_with = "lenient")]
    pub chain_name: String,
    #[serde(deserialize_with = "lenient")]
    pub explanation: String,
    #[serde(deserialize_with = "lenient")]
    pub sources: Vec<(String, String)>,
    #[serde(deserialize_with = "lenient")]
    pub history: Vec<HistoryItem>,
    #[serde(deserialize_with = "lenient")]
    pub analysis: Option<AnalysisResult>,
    /// own plugins the current chain asks for (shown as mixer instructions)
    #[serde(deserialize_with = "lenient")]
    pub external: Vec<crate::model::ExternalStep>,
    /// A/B compare: true while B is the live version
    #[serde(deserialize_with = "lenient")]
    pub ab_b: bool,
    /// the version that is not live right now (None until the user first switches)
    #[serde(deserialize_with = "lenient")]
    pub ab_other: Option<AbSide>,
}

/// One side of the A/B compare.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AbSide {
    #[serde(deserialize_with = "lenient")]
    pub settings: Settings,
    #[serde(deserialize_with = "lenient")]
    pub chain_name: String,
    #[serde(deserialize_with = "lenient")]
    pub explanation: String,
    #[serde(deserialize_with = "lenient")]
    pub external: Vec<crate::model::ExternalStep>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryItem {
    #[serde(deserialize_with = "lenient")]
    pub prompt: String,
    #[serde(deserialize_with = "lenient")]
    pub chain_name: String,
}

fn fmt(digits: usize) -> Arc<dyn Fn(f32) -> String + Send + Sync> {
    formatters::v2s_f32_rounded(digits)
}

fn p_db(name: &str, r: R) -> FloatParam {
    FloatParam::new(name, r.def, FloatRange::Linear { min: r.min, max: r.max })
        .with_unit(" dB")
        .with_step_size(0.1)
        .with_value_to_string(fmt(1))
}

fn p_semi(name: &str, r: R) -> FloatParam {
    FloatParam::new(name, r.def, FloatRange::Linear { min: r.min, max: r.max })
        .with_unit(" st")
        .with_step_size(0.1)
        .with_value_to_string(fmt(1))
}

fn p_hz(name: &str, r: R) -> FloatParam {
    FloatParam::new(
        name,
        r.def,
        FloatRange::Skewed {
            min: r.min,
            max: r.max,
            factor: FloatRange::skew_factor(-2.0),
        },
    )
    .with_value_to_string(formatters::v2s_f32_hz_then_khz(1))
    .with_string_to_value(formatters::s2v_f32_hz_then_khz())
}

fn p_ms(name: &str, r: R) -> FloatParam {
    FloatParam::new(
        name,
        r.def,
        FloatRange::Skewed {
            min: r.min,
            max: r.max,
            factor: FloatRange::skew_factor(-1.5),
        },
    )
    .with_unit(" ms")
    .with_value_to_string(fmt(1))
}

fn p_pct(name: &str, r: R, def: f32) -> FloatParam {
    FloatParam::new(name, def, FloatRange::Linear { min: r.min, max: r.max })
        .with_unit(" %")
        .with_step_size(1.0)
        .with_value_to_string(fmt(0))
}

/// Whole semitones (stack intervals).
fn p_interval(name: &str, r: R) -> FloatParam {
    FloatParam::new(name, r.def, FloatRange::Linear { min: r.min, max: r.max })
        .with_unit(" st")
        .with_step_size(1.0)
        .with_value_to_string(fmt(0))
}

fn p_linear(name: &str, r: R, unit: &'static str, step: f32, digits: usize) -> FloatParam {
    FloatParam::new(name, r.def, FloatRange::Linear { min: r.min, max: r.max })
        .with_unit(unit)
        .with_step_size(step)
        .with_value_to_string(fmt(digits))
}

fn p_skew(name: &str, r: R, def: f32, unit: &'static str, digits: usize) -> FloatParam {
    FloatParam::new(
        name,
        def,
        FloatRange::Skewed {
            min: r.min,
            max: r.max,
            factor: FloatRange::skew_factor(-1.0),
        },
    )
    .with_unit(unit)
    .with_value_to_string(fmt(digits))
}

#[derive(Params)]
pub struct VoxParams {
    /// the user's own VST3 plugins in VoxChain's slots (state captured on save)
    #[persist = "slots"]
    pub slots: crate::host::SlotsPersist,

    #[persist = "ai-state"]
    pub ai: Arc<RwLock<AiPersist>>,

    /// what `apply()` sent last (not saved)
    sent: Mutex<Option<Settings>>,

    #[id = "in_gain"]
    pub in_gain: FloatParam,
    #[id = "out_gain"]
    pub out_gain: FloatParam,

    #[id = "gate_on"]
    pub gate_on: BoolParam,
    #[id = "gate_thr"]
    pub gate_thresh: FloatParam,
    #[id = "gate_rng"]
    pub gate_range: FloatParam,
    #[id = "gate_att"]
    pub gate_attack: FloatParam,
    #[id = "gate_hld"]
    pub gate_hold: FloatParam,
    #[id = "gate_rel"]
    pub gate_release: FloatParam,
    #[id = "gate_breath"]
    pub gate_breath: FloatParam,

    #[id = "tune_on"]
    pub tune_on: BoolParam,
    #[id = "tune_key"]
    pub tune_key: EnumParam<Key>,
    #[id = "tune_scl"]
    pub tune_scale: EnumParam<Scale>,
    #[id = "tune_spd"]
    pub tune_speed: FloatParam,
    #[id = "tune_pitch"]
    pub tune_pitch: FloatParam,
    #[id = "tune_formant"]
    pub tune_formant: FloatParam,
    #[id = "tune_amt"]
    pub tune_amount: FloatParam,
    #[id = "tune_hum"]
    pub tune_humanize: FloatParam,
    #[id = "tune_flex"]
    pub tune_flex: FloatParam,
    #[id = "tune_rec"]
    pub tune_rec: BoolParam,
    #[id = "tune_ref"]
    pub tune_ref: FloatParam,

    #[id = "eq_on"]
    pub eq_on: BoolParam,
    #[id = "hpf"]
    pub hpf: FloatParam,
    #[id = "hpf_slp"]
    pub hpf_slope: EnumParam<Slope>,
    #[id = "lpf"]
    pub lpf: FloatParam,
    #[id = "mud_f"]
    pub mud_freq: FloatParam,
    #[id = "mud_g"]
    pub mud_gain: FloatParam,
    #[id = "mud_q"]
    pub mud_q: FloatParam,
    #[id = "mid_f"]
    pub mid_freq: FloatParam,
    #[id = "mid_g"]
    pub mid_gain: FloatParam,
    #[id = "mid_q"]
    pub mid_q: FloatParam,
    #[id = "eq_ana"]
    pub eq_analog: FloatParam,
    #[id = "eq_anat"]
    pub eq_analog_type: EnumParam<AnalogType>,

    #[id = "ds_on"]
    pub ds_on: BoolParam,
    #[id = "ds_f"]
    pub ds_freq: FloatParam,
    #[id = "ds_thr"]
    pub ds_thresh: FloatParam,
    #[id = "ds_rng"]
    pub ds_range: FloatParam,
    #[id = "ds_rel"]
    pub ds_relative: BoolParam,

    #[id = "sm_on"]
    pub sm_on: BoolParam,
    #[id = "sm_amount"]
    pub sm_amount: FloatParam,
    #[id = "sm_sens"]
    pub sm_sens: FloatParam,
    #[id = "lvl_on"]
    pub lvl_on: BoolParam,
    #[id = "lvl_target"]
    pub lvl_target: FloatParam,
    #[id = "lvl_range"]
    pub lvl_range: FloatParam,
    #[id = "lvl_fast"]
    pub lvl_fast: BoolParam,
    #[id = "lvl_beat"]
    pub lvl_beat: FloatParam,

    #[id = "c1_on"]
    pub c1_on: BoolParam,
    #[id = "c1_thr"]
    pub c1_thresh: FloatParam,
    #[id = "c1_rat"]
    pub c1_ratio: FloatParam,
    #[id = "c1_att"]
    pub c1_attack: FloatParam,
    #[id = "c1_rel"]
    pub c1_release: FloatParam,
    #[id = "c1_mk"]
    pub c1_makeup: FloatParam,
    #[id = "c1_mix"]
    pub c1_mix: FloatParam,

    #[id = "c2_on"]
    pub c2_on: BoolParam,
    #[id = "c2_thr"]
    pub c2_thresh: FloatParam,
    #[id = "c2_rat"]
    pub c2_ratio: FloatParam,
    #[id = "c2_att"]
    pub c2_attack: FloatParam,
    #[id = "c2_rel"]
    pub c2_release: FloatParam,
    #[id = "c2_mk"]
    pub c2_makeup: FloatParam,
    #[id = "c2_mix"]
    pub c2_mix: FloatParam,

    #[id = "sat_on"]
    pub sat_on: BoolParam,
    #[id = "sat_mode"]
    pub sat_mode: EnumParam<SatType>,
    #[id = "sat_drv"]
    pub sat_drive: FloatParam,
    #[id = "sat_mix"]
    pub sat_mix: FloatParam,
    #[id = "sat_bits"]
    pub sat_bits: FloatParam,
    #[id = "sat_rate"]
    pub sat_rate: FloatParam,
    #[id = "sat_tone"]
    pub sat_tone: FloatParam,

    #[id = "tone_on"]
    pub tone_on: BoolParam,
    #[id = "low_f"]
    pub low_freq: FloatParam,
    #[id = "low_g"]
    pub low_gain: FloatParam,
    #[id = "pres_f"]
    pub pres_freq: FloatParam,
    #[id = "pres_g"]
    pub pres_gain: FloatParam,
    #[id = "pres_q"]
    pub pres_q: FloatParam,
    #[id = "air_f"]
    pub air_freq: FloatParam,
    #[id = "air_g"]
    pub air_gain: FloatParam,
    #[id = "tone_ana"]
    pub tone_analog: FloatParam,
    #[id = "tone_anat"]
    pub tone_analog_type: EnumParam<AnalogType>,

    #[id = "stk_on"]
    pub stk_on: BoolParam,
    #[id = "stk1_semi"]
    pub stk1_semi: FloatParam,
    #[id = "stk1_lvl"]
    pub stk1_level: FloatParam,
    #[id = "stk1_pan"]
    pub stk1_pan: FloatParam,
    #[id = "stk2_semi"]
    pub stk2_semi: FloatParam,
    #[id = "stk2_lvl"]
    pub stk2_level: FloatParam,
    #[id = "stk2_pan"]
    pub stk2_pan: FloatParam,
    #[id = "stk_inkey"]
    pub stk_in_key: BoolParam,
    #[id = "stk_hpf"]
    pub stk_hpf: FloatParam,
    #[id = "stk_lpf"]
    pub stk_lpf: FloatParam,
    #[id = "stk_spread"]
    pub stk_spread: FloatParam,

    #[id = "dbl_on"]
    pub dbl_on: BoolParam,
    #[id = "dbl_amt"]
    pub dbl_amount: FloatParam,
    #[id = "dbl_wid"]
    pub dbl_width: FloatParam,
    #[id = "dbl_dly"]
    pub dbl_delay: FloatParam,
    #[id = "dbl_det"]
    pub dbl_detune: FloatParam,

    #[id = "fx1_on"]
    pub fx1_on: BoolParam,
    #[id = "fx1_type"]
    pub fx1_type: EnumParam<FxType>,
    #[id = "fx1_rate"]
    pub fx1_rate: EnumParam<FxRate>,
    #[id = "fx1_amt"]
    pub fx1_amount: FloatParam,
    #[id = "fx1_col"]
    pub fx1_color: FloatParam,
    #[id = "fx1_mix"]
    pub fx1_mix: FloatParam,

    #[id = "fx2_on"]
    pub fx2_on: BoolParam,
    #[id = "fx2_type"]
    pub fx2_type: EnumParam<FxType>,
    #[id = "fx2_rate"]
    pub fx2_rate: EnumParam<FxRate>,
    #[id = "fx2_amt"]
    pub fx2_amount: FloatParam,
    #[id = "fx2_col"]
    pub fx2_color: FloatParam,
    #[id = "fx2_mix"]
    pub fx2_mix: FloatParam,

    #[id = "dly_on"]
    pub dly_on: BoolParam,
    #[id = "dly_sync"]
    pub dly_sync: EnumParam<DelaySync>,
    #[id = "dly_time"]
    pub dly_time: FloatParam,
    #[id = "dly_fb"]
    pub dly_feedback: FloatParam,
    #[id = "dly_mix"]
    pub dly_mix: FloatParam,
    #[id = "dly_pp"]
    pub dly_pingpong: BoolParam,
    #[id = "dly_hpf"]
    pub dly_hpf: FloatParam,
    #[id = "dly_lpf"]
    pub dly_lpf: FloatParam,
    #[id = "dly_duck"]
    pub dly_duck: FloatParam,
    #[id = "dly_mode"]
    pub dly_mode: EnumParam<DelayMode>,
    #[id = "dly_throw"]
    pub dly_throw: FloatParam,
    /// the switch for single words; for automation, not part of the settings (presets, A/B and
    /// the AI leave it alone)
    #[id = "dly_tnow"]
    pub dly_throw_now: BoolParam,
    #[id = "dly_throw_beats"]
    pub dly_throw_beats: FloatParam,

    #[id = "rev_on"]
    pub rev_on: BoolParam,
    #[id = "rev_size"]
    pub rev_size: FloatParam,
    #[id = "rev_dec"]
    pub rev_decay: FloatParam,
    #[id = "rev_pre"]
    pub rev_predelay: FloatParam,
    #[id = "rev_damp"]
    pub rev_damp: FloatParam,
    #[id = "rev_hpf"]
    pub rev_hpf: FloatParam,
    #[id = "rev_mix"]
    pub rev_mix: FloatParam,
    #[id = "rev_wid"]
    pub rev_width: FloatParam,
    #[id = "rev_duck"]
    pub rev_duck: FloatParam,
    #[id = "rev_throw"]
    pub rev_throw: FloatParam,

    #[id = "lim_on"]
    pub lim_on: BoolParam,
    #[id = "lim_drv"]
    pub lim_drive: FloatParam,
    #[id = "lim_ceil"]
    pub lim_ceiling: FloatParam,
    #[id = "lim_rel"]
    pub lim_release: FloatParam,

    // the mic profile: belongs to the mic, not to the sound, so it is not in `Settings`
    #[id = "mic_on"]
    pub mic_on: BoolParam,
    #[id = "mic_gain"]
    pub mic_gain: FloatParam,
    #[id = "mic_hpf"]
    pub mic_hpf: FloatParam,
    #[id = "mic_eq1"]
    pub mic_eq1: FloatParam,
    #[id = "mic_eq2"]
    pub mic_eq2: FloatParam,
    #[id = "mic_eq3"]
    pub mic_eq3: FloatParam,
    #[id = "mic_eq4"]
    pub mic_eq4: FloatParam,
    #[id = "mic_eq5"]
    pub mic_eq5: FloatParam,
    #[id = "mic_eq6"]
    pub mic_eq6: FloatParam,
    #[id = "mic_gate"]
    pub mic_gate: FloatParam,
}

/// A value of the mic profile: saved with the project, but no knob for automation.
fn p_mic(name: &str, v: f32, min: f32, max: f32) -> FloatParam {
    FloatParam::new(name, v, FloatRange::Linear { min, max }).with_step_size(0.1).with_value_to_string(fmt(1)).non_automatable()
}

impl VoxParams {
    /// Parameters of a new instance that starts with a saved mic profile.
    pub fn with_mic(m: &MicCurve) -> Self {
        let m = m.sanitized();
        let eq = |i: usize| p_mic(&format!("Mic EQ {}", i + 1), m.eq_db[i], LIMITS[i].0, LIMITS[i].1);
        Self {
            mic_on: BoolParam::new("Mic Profile On", m.on),
            mic_gain: p_mic("Mic Gain", m.gain_db, -24.0, 24.0),
            mic_hpf: p_mic("Mic Low Cut", m.hpf_hz, 20.0, 120.0),
            mic_eq1: eq(0),
            mic_eq2: eq(1),
            mic_eq3: eq(2),
            mic_eq4: eq(3),
            mic_eq5: eq(4),
            mic_eq6: eq(5),
            mic_gate: p_mic("Mic Gate", m.gate_db, NO_GATE, -20.0),
            ..Self::base()
        }
    }

    pub fn mic_eq(&self) -> [&FloatParam; 6] {
        [&self.mic_eq1, &self.mic_eq2, &self.mic_eq3, &self.mic_eq4, &self.mic_eq5, &self.mic_eq6]
    }

    /// The mic profile of this instance.
    pub fn mic(&self) -> MicCurve {
        MicCurve {
            on: self.mic_on.value(),
            gain_db: self.mic_gain.value(),
            hpf_hz: self.mic_hpf.value(),
            eq_db: self.mic_eq().map(|p| p.value()),
            gate_db: self.mic_gate.value(),
        }
    }
}

impl Default for VoxParams {
    fn default() -> Self {
        Self::base()
    }
}

impl VoxParams {
    fn base() -> Self {
        let m = MicCurve::default();
        let d = Settings::default();
        Self {
            slots: crate::host::SlotsPersist::default(),
            ai: Arc::new(RwLock::new(AiPersist::default())),
            sent: Mutex::new(None),
            in_gain: p_db("Input Gain", IN_GAIN),
            out_gain: p_db("Output Gain", OUT_GAIN),

            gate_on: BoolParam::new("Gate On", d.gate.enabled),
            gate_thresh: p_db("Gate Threshold", GATE_THRESH),
            gate_range: p_db("Gate Range", GATE_RANGE),
            gate_attack: p_ms("Gate Attack", GATE_ATTACK),
            gate_hold: p_ms("Gate Hold", GATE_HOLD),
            gate_release: p_ms("Gate Release", GATE_RELEASE),
            gate_breath: p_db("Gate De-Breath", GATE_BREATH),

            // changes the latency: automating it would restart the plugin in the middle of a song
            tune_on: BoolParam::new("Tune On", d.tune.enabled).non_automatable(),
            tune_key: EnumParam::new("Tune Key", d.tune.key),
            tune_scale: EnumParam::new("Tune Scale", d.tune.scale),
            tune_speed: p_ms("Tune Speed", TUNE_SPEED),
            tune_amount: p_pct("Tune Amount", TUNE_AMOUNT, d.tune.strength_pct),
            tune_humanize: p_pct("Tune Humanize", TUNE_HUMANIZE, d.tune.humanize_pct),
            tune_flex: p_pct("Tune Flex", TUNE_FLEX, d.tune.flex_pct),
            tune_pitch: p_semi("Tune Pitch", TUNE_PITCH),
            tune_formant: p_semi("Tune Formant", TUNE_FORMANT),
            // REC changes the latency (14 instead of 46 ms): not automatable, like Tune On
            tune_rec: BoolParam::new("Tune REC", d.tune.rec).non_automatable(),
            tune_ref: p_linear("Tune Reference", TUNE_REF, " ct", 1.0, 0),

            eq_on: BoolParam::new("EQ On", d.eq.enabled),
            hpf: p_hz("Low Cut", HPF),
            hpf_slope: EnumParam::new("Low Cut Slope", d.eq.hpf_slope),
            lpf: p_hz("High Cut", LPF),
            mud_freq: p_hz("Mud Freq", MUD_F),
            mud_gain: p_db("Mud Gain", MUD_G),
            mud_q: p_skew("Mud Q", BELL_Q, d.eq.mud_q, "", 2),
            mid_freq: p_hz("Mid Freq", MID_F),
            mid_gain: p_db("Mid Gain", MID_G),
            mid_q: p_skew("Mid Q", BELL_Q, d.eq.mid_q, "", 2),
            eq_analog: p_pct("EQ Analog", ANALOG, d.eq.analog_pct),
            eq_analog_type: EnumParam::new("EQ Analog Type", d.eq.analog_type),

            ds_on: BoolParam::new("De-Esser On", d.deesser.enabled),
            ds_freq: p_hz("De-Ess Freq", DS_F),
            ds_thresh: p_db("De-Ess Threshold", DS_THRESH),
            ds_range: p_db("De-Ess Range", DS_RANGE),
            ds_relative: BoolParam::new("De-Ess Relative", d.deesser.relative),

            sm_on: BoolParam::new("Smooth On", d.smooth.enabled),
            sm_amount: p_pct("Smooth Amount", SM_AMOUNT, d.smooth.amount_pct),
            sm_sens: p_pct("Smooth Sensitivity", SM_SENS, d.smooth.sens_pct),
            lvl_on: BoolParam::new("Auto-Level On", d.level.enabled),
            lvl_target: p_db("Auto-Level Target", LVL_TARGET),
            lvl_range: p_db("Auto-Level Range", LVL_RANGE),
            lvl_fast: BoolParam::new("Auto-Level Fast", d.level.fast),
            lvl_beat: p_pct("Auto-Level Beat Follow", LVL_BEAT, d.level.beat_follow_pct),

            c1_on: BoolParam::new("Comp 1 On", d.comp1.enabled),
            c1_thresh: p_db("Comp 1 Threshold", C1_THRESH),
            c1_ratio: p_skew("Comp 1 Ratio", C1_RATIO, d.comp1.ratio, ":1", 1),
            c1_attack: p_ms("Comp 1 Attack", C1_ATTACK),
            c1_release: p_ms("Comp 1 Release", C1_RELEASE),
            c1_makeup: p_db("Comp 1 Makeup", MAKEUP),
            c1_mix: p_pct("Comp 1 Mix", PCT, 100.0),

            c2_on: BoolParam::new("Comp 2 On", d.comp2.enabled),
            c2_thresh: p_db("Comp 2 Threshold", C2_THRESH),
            c2_ratio: p_skew("Comp 2 Ratio", C2_RATIO, d.comp2.ratio, ":1", 1),
            c2_attack: p_ms("Comp 2 Attack", C2_ATTACK),
            c2_release: p_ms("Comp 2 Release", C2_RELEASE),
            c2_makeup: p_db("Comp 2 Makeup", MAKEUP),
            c2_mix: p_pct("Comp 2 Mix", PCT, 100.0),

            sat_on: BoolParam::new("Saturation On", d.saturation.enabled),
            sat_mode: EnumParam::new("Saturation Mode", d.saturation.mode),
            sat_drive: p_db("Saturation Drive", SAT_DRIVE),
            sat_mix: p_pct("Saturation Mix", PCT, 100.0),
            sat_bits: p_linear("Saturation Bits", SAT_BITS, " bit", 0.1, 1),
            sat_rate: p_hz("Saturation Rate", SAT_RATE),
            sat_tone: p_hz("Saturation Tone", SAT_TONE),

            tone_on: BoolParam::new("Tone On", d.tone.enabled),
            low_freq: p_hz("Low Shelf Freq", LOW_F),
            low_gain: p_db("Low Shelf Gain", SHELF_G),
            pres_freq: p_hz("Presence Freq", PRES_F),
            pres_gain: p_db("Presence Gain", SHELF_G),
            pres_q: p_skew("Presence Q", PRES_Q, d.tone.presence_q, "", 2),
            air_freq: p_hz("Air Freq", AIR_F),
            air_gain: p_db("Air Gain", AIR_G),
            tone_analog: p_pct("Tone Analog", ANALOG, d.tone.analog_pct),
            tone_analog_type: EnumParam::new("Tone Analog Type", d.tone.analog_type),

            stk_on: BoolParam::new("Stack On", d.stack.enabled),
            stk1_semi: p_interval("Stack 1 Interval", STK_SEMI),
            stk1_level: p_pct("Stack 1 Level", STK_LEVEL, d.stack.level1_pct),
            stk1_pan: p_pct("Stack 1 Pan", STK_PAN, d.stack.pan1),
            stk2_semi: p_interval("Stack 2 Interval", STK2_SEMI),
            stk2_level: p_pct("Stack 2 Level", STK2_LEVEL, d.stack.level2_pct),
            stk2_pan: p_pct("Stack 2 Pan", STK2_PAN, d.stack.pan2),
            stk_in_key: BoolParam::new("Stack In Key", d.stack.in_key),
            stk_hpf: p_hz("Stack Low Cut", STK_HPF),
            stk_lpf: p_hz("Stack High Cut", STK_LPF),
            stk_spread: p_ms("Stack Spread", STK_SPREAD),

            dbl_on: BoolParam::new("Double On", d.doubler.enabled),
            dbl_amount: p_pct("Double Amount", DBL_AMOUNT, d.doubler.amount_pct),
            dbl_width: p_pct("Double Width", DBL_WIDTH, d.doubler.width_pct),
            dbl_delay: p_ms("Double Delay", DBL_DELAY),
            dbl_detune: FloatParam::new(
                "Double Detune",
                d.doubler.detune_cents,
                FloatRange::Linear { min: DBL_DETUNE.min, max: DBL_DETUNE.max },
            )
            .with_unit(" ct")
            .with_value_to_string(fmt(1)),

            fx1_on: BoolParam::new("FX 1 On", d.fx1.enabled),
            fx1_type: EnumParam::new("FX 1 Type", d.fx1.kind),
            fx1_rate: EnumParam::new("FX 1 Rate", d.fx1.rate),
            fx1_amount: p_pct("FX 1 Amount", FX_AMOUNT, d.fx1.amount_pct),
            fx1_color: p_pct("FX 1 Color", FX_COLOR, d.fx1.color_pct),
            fx1_mix: p_pct("FX 1 Mix", FX_MIX, d.fx1.mix_pct),
            fx2_on: BoolParam::new("FX 2 On", d.fx2.enabled),
            fx2_type: EnumParam::new("FX 2 Type", d.fx2.kind),
            fx2_rate: EnumParam::new("FX 2 Rate", d.fx2.rate),
            fx2_amount: p_pct("FX 2 Amount", FX_AMOUNT, d.fx2.amount_pct),
            fx2_color: p_pct("FX 2 Color", FX_COLOR, d.fx2.color_pct),
            fx2_mix: p_pct("FX 2 Mix", FX_MIX, d.fx2.mix_pct),

            dly_on: BoolParam::new("Delay On", d.delay.enabled),
            dly_sync: EnumParam::new("Delay Sync", d.delay.sync),
            dly_time: p_ms("Delay Time", DLY_TIME),
            dly_feedback: p_pct("Delay Feedback", DLY_FB, d.delay.feedback_pct),
            dly_mix: p_pct("Delay Mix", DLY_MIX, d.delay.mix_pct),
            dly_pingpong: BoolParam::new("Delay Ping-Pong", d.delay.pingpong),
            dly_hpf: p_hz("Delay Low Cut", DLY_HPF),
            dly_lpf: p_hz("Delay High Cut", DLY_LPF),
            dly_duck: p_pct("Delay Ducking", DUCK, d.delay.duck_pct),
            dly_mode: EnumParam::new("Delay Mode", d.delay.mode),
            dly_throw: p_pct("Delay Throw", THROW, d.delay.throw_pct),
            dly_throw_now: BoolParam::new("Throw", false),
            dly_throw_beats: p_linear("Delay Throw Length", THROW_BEATS, " beats", 0.25, 2),

            rev_on: BoolParam::new("Reverb On", d.reverb.enabled),
            rev_size: p_pct("Reverb Size", REV_SIZE, d.reverb.size_pct),
            rev_decay: p_skew("Reverb Decay", REV_DECAY, d.reverb.decay_s, " s", 2),
            rev_predelay: p_ms("Reverb Pre-Delay", REV_PRE),
            rev_damp: p_hz("Reverb Damping", REV_DAMP),
            rev_hpf: p_hz("Reverb Low Cut", REV_HPF),
            rev_mix: p_pct("Reverb Mix", REV_MIX, d.reverb.mix_pct),
            rev_width: p_pct("Reverb Width", REV_WIDTH, d.reverb.width_pct),
            rev_duck: p_pct("Reverb Ducking", REV_DUCK, d.reverb.duck_pct),
            rev_throw: p_pct("Reverb Throw", THROW, d.reverb.throw_pct),

            lim_on: BoolParam::new("Limiter On", d.limiter.enabled),
            lim_drive: p_db("Limiter Drive", LIM_DRIVE),
            lim_ceiling: p_db("Limiter Ceiling", LIM_CEIL),
            lim_release: p_ms("Limiter Release", LIM_REL),

            mic_on: BoolParam::new("Mic Profile On", m.on),
            mic_gain: p_mic("Mic Gain", m.gain_db, -24.0, 24.0),
            mic_hpf: p_mic("Mic Low Cut", m.hpf_hz, 20.0, 120.0),
            mic_eq1: p_mic("Mic EQ 1", 0.0, LIMITS[0].0, LIMITS[0].1),
            mic_eq2: p_mic("Mic EQ 2", 0.0, LIMITS[1].0, LIMITS[1].1),
            mic_eq3: p_mic("Mic EQ 3", 0.0, LIMITS[2].0, LIMITS[2].1),
            mic_eq4: p_mic("Mic EQ 4", 0.0, LIMITS[3].0, LIMITS[3].1),
            mic_eq5: p_mic("Mic EQ 5", 0.0, LIMITS[4].0, LIMITS[4].1),
            mic_eq6: p_mic("Mic EQ 6", 0.0, LIMITS[5].0, LIMITS[5].1),
            mic_gate: p_mic("Mic Gate", m.gate_db, NO_GATE, -20.0),
        }
    }
}

/// Generates `settings()` (params -> Settings) and `apply()` (Settings -> params through the
/// host, so FL sees the changes and can undo/automate them) from one mapping table. `apply()`
/// only touches parameters whose value really changes (every gesture is an undo step in FL and,
/// while recording, an automation point).
macro_rules! param_map {
    ($( $field:ident => $($path:ident).+ );* $(;)?) => {
        impl VoxParams {
            pub fn settings(&self) -> Settings {
                let mut s = Settings::default();
                $( s.$($path).+ = self.$field.value(); )*
                s
            }

            pub fn apply(&self, setter: &ParamSetter, s: &Settings) {
                let s = s.sanitized();
                // the host brings changes with its next audio block, much later while VoxChain is
                // switched off in the mixer: what is still on its way has to be replaced too
                let sent = self.sent.lock().replace(s);
                $(
                    let on_its_way = sent.is_some_and(|o| o.$($path).+ != s.$($path).+ && changes(&self.$field, o.$($path).+));
                    if on_its_way || changes(&self.$field, s.$($path).+) {
                        setter.begin_set_parameter(&self.$field);
                        setter.set_parameter(&self.$field, s.$($path).+);
                        setter.end_set_parameter(&self.$field);
                    }
                )*
            }

            /// Sets every parameter from `s` the way the host restores a project: through the
            /// normalized value it stores (tests).
            #[cfg(test)]
            pub(crate) fn load_like_host(&self, s: &Settings) {
                $(
                    let p = &self.$field;
                    // SAFETY: the pointer points into `self`
                    unsafe { p.as_ptr()._internal_set_normalized_value(p.preview_normalized(s.$($path).+)) };
                )*
            }

            /// Names of the parameters `apply()` would change (for tests and diagnostics).
            pub fn changed_by(&self, s: &Settings) -> Vec<&'static str> {
                let s = s.sanitized();
                let mut out = Vec::new();
                $(
                    if changes(&self.$field, s.$($path).+) {
                        out.push(stringify!($field));
                    }
                )*
                out
            }
        }
    };
}

/// Whether setting `value` would change the parameter (compared after the parameter's own
/// rounding to its steps, as the host would store it).
fn changes<P: Param>(p: &P, value: P::Plain) -> bool {
    let stored = p.preview_normalized(p.preview_plain(p.preview_normalized(value)));
    (stored - p.unmodulated_normalized_value()).abs() > 1e-6
}

param_map! {
    in_gain => input_gain_db;
    out_gain => output_gain_db;
    gate_on => gate.enabled;
    gate_thresh => gate.threshold_db;
    gate_range => gate.range_db;
    gate_attack => gate.attack_ms;
    gate_hold => gate.hold_ms;
    gate_release => gate.release_ms;
    gate_breath => gate.breath_db;
    tune_on => tune.enabled;
    tune_key => tune.key;
    tune_scale => tune.scale;
    tune_speed => tune.retune_ms;
    tune_amount => tune.strength_pct;
    tune_pitch => tune.pitch_semi;
    tune_formant => tune.formant_semi;
    tune_humanize => tune.humanize_pct;
    tune_flex => tune.flex_pct;
    tune_rec => tune.rec;
    tune_ref => tune.reference_cents;
    eq_on => eq.enabled;
    hpf => eq.hpf_hz;
    hpf_slope => eq.hpf_slope;
    lpf => eq.lpf_hz;
    mud_freq => eq.mud_hz;
    mud_gain => eq.mud_db;
    mud_q => eq.mud_q;
    mid_freq => eq.mid_hz;
    mid_gain => eq.mid_db;
    mid_q => eq.mid_q;
    eq_analog => eq.analog_pct;
    eq_analog_type => eq.analog_type;
    ds_on => deesser.enabled;
    ds_freq => deesser.freq_hz;
    ds_thresh => deesser.threshold_db;
    ds_range => deesser.range_db;
    ds_relative => deesser.relative;
    sm_on => smooth.enabled;
    sm_amount => smooth.amount_pct;
    sm_sens => smooth.sens_pct;
    lvl_on => level.enabled;
    lvl_target => level.target_db;
    lvl_range => level.range_db;
    lvl_fast => level.fast;
    lvl_beat => level.beat_follow_pct;
    c1_on => comp1.enabled;
    c1_thresh => comp1.threshold_db;
    c1_ratio => comp1.ratio;
    c1_attack => comp1.attack_ms;
    c1_release => comp1.release_ms;
    c1_makeup => comp1.makeup_db;
    c1_mix => comp1.mix_pct;
    c2_on => comp2.enabled;
    c2_thresh => comp2.threshold_db;
    c2_ratio => comp2.ratio;
    c2_attack => comp2.attack_ms;
    c2_release => comp2.release_ms;
    c2_makeup => comp2.makeup_db;
    c2_mix => comp2.mix_pct;
    sat_on => saturation.enabled;
    sat_mode => saturation.mode;
    sat_drive => saturation.drive_db;
    sat_mix => saturation.mix_pct;
    sat_bits => saturation.bits;
    sat_rate => saturation.rate_hz;
    sat_tone => saturation.tone_hz;
    tone_on => tone.enabled;
    low_freq => tone.low_hz;
    low_gain => tone.low_db;
    pres_freq => tone.presence_hz;
    pres_gain => tone.presence_db;
    pres_q => tone.presence_q;
    air_freq => tone.air_hz;
    air_gain => tone.air_db;
    tone_analog => tone.analog_pct;
    tone_analog_type => tone.analog_type;
    stk_on => stack.enabled;
    stk1_semi => stack.semi1;
    stk1_level => stack.level1_pct;
    stk1_pan => stack.pan1;
    stk2_semi => stack.semi2;
    stk2_level => stack.level2_pct;
    stk2_pan => stack.pan2;
    stk_in_key => stack.in_key;
    stk_hpf => stack.hpf_hz;
    stk_lpf => stack.lpf_hz;
    stk_spread => stack.spread_ms;
    dbl_on => doubler.enabled;
    dbl_amount => doubler.amount_pct;
    dbl_width => doubler.width_pct;
    dbl_delay => doubler.delay_ms;
    dbl_detune => doubler.detune_cents;
    fx1_on => fx1.enabled;
    fx1_type => fx1.kind;
    fx1_rate => fx1.rate;
    fx1_amount => fx1.amount_pct;
    fx1_color => fx1.color_pct;
    fx1_mix => fx1.mix_pct;
    fx2_on => fx2.enabled;
    fx2_type => fx2.kind;
    fx2_rate => fx2.rate;
    fx2_amount => fx2.amount_pct;
    fx2_color => fx2.color_pct;
    fx2_mix => fx2.mix_pct;
    dly_on => delay.enabled;
    dly_sync => delay.sync;
    dly_time => delay.time_ms;
    dly_feedback => delay.feedback_pct;
    dly_mix => delay.mix_pct;
    dly_pingpong => delay.pingpong;
    dly_hpf => delay.hpf_hz;
    dly_lpf => delay.lpf_hz;
    dly_duck => delay.duck_pct;
    dly_mode => delay.mode;
    dly_throw => delay.throw_pct;
    dly_throw_beats => delay.throw_beats;
    rev_on => reverb.enabled;
    rev_size => reverb.size_pct;
    rev_decay => reverb.decay_s;
    rev_predelay => reverb.predelay_ms;
    rev_damp => reverb.damping_hz;
    rev_hpf => reverb.hpf_hz;
    rev_mix => reverb.mix_pct;
    rev_width => reverb.width_pct;
    rev_duck => reverb.duck_pct;
    rev_throw => reverb.throw_pct;
    lim_on => limiter.enabled;
    lim_drive => limiter.drive_db;
    lim_ceiling => limiter.ceiling_db;
    lim_release => limiter.release_ms;
}

#[cfg(test)]
mod tests {
    use super::*;
    use nice_plug::context::gui::GuiContextInner;
    use nice_plug::context::PluginApi;
    use nice_plug::params::internals::ParamPtr;

    #[test]
    fn mic_profile_starts_a_new_instance_but_stays_out_of_the_settings() {
        let m = MicCurve { on: true, gain_db: 6.5, hpf_hz: 82.0, eq_db: [-2.0, -4.5, 0.0, 1.5, 0.0, 3.0], gate_db: -48.0 };
        let p = VoxParams::with_mic(&m);
        let got = p.mic();
        assert!(got.on && (got.gain_db - 6.5).abs() < 0.06 && (got.hpf_hz - 82.0).abs() < 0.06 && (got.gate_db + 48.0).abs() < 0.06);
        assert!(got.eq_db.iter().zip(m.eq_db).all(|(a, b)| (a - b).abs() < 0.06), "{got:?}");
        assert_eq!(p.settings(), VoxParams::default().settings());
        assert_eq!(VoxParams::default().mic(), MicCurve::default());
    }

    #[test]
    fn defaults_match_settings_default() {
        let p = VoxParams::default();
        assert_eq!(p.settings(), Settings::default());
    }

    #[test]
    fn apply_touches_only_changed_parameters() {
        let p = VoxParams::default();
        assert!(p.changed_by(&p.settings()).is_empty());
        let mut s = p.settings();
        s.reverb.mix_pct = 33.0;
        s.tune.enabled = !s.tune.enabled;
        assert_eq!(p.changed_by(&s), vec!["tune_on", "rev_mix"]);
        // below the parameter's step: nothing to send
        let mut s = p.settings();
        s.output_gain_db += 0.01;
        assert!(p.changed_by(&s).is_empty());
        assert!(p.tune_on.flags().contains(ParamFlags::NON_AUTOMATABLE));
    }

    /// A host that hands parameter changes back later, with its next audio block.
    #[derive(Default)]
    struct SlowHost(Mutex<Vec<(ParamPtr, f32)>>);

    impl GuiContextInner for SlowHost {
        fn plugin_api(&self) -> PluginApi {
            PluginApi::Vst3
        }
        unsafe fn raw_begin_set_parameter(&self, _: ParamPtr) {}
        unsafe fn raw_set_parameter_normalized(&self, param: ParamPtr, normalized: f32) {
            self.0.lock().push((param, normalized));
        }
        unsafe fn raw_end_set_parameter(&self, _: ParamPtr) {}
        fn get_state(&self) -> PluginState {
            unimplemented!()
        }
        fn set_state(&self, _: PluginState) {}
        fn request_restart(&self) {}
    }

    impl SlowHost {
        /// The audio block; returns how many changes it brought.
        fn block(&self) -> usize {
            let edits = std::mem::take(&mut *self.0.lock());
            for (p, v) in &edits {
                // SAFETY: the test keeps the parameters alive
                unsafe { p._internal_set_normalized_value(*v) };
            }
            edits.len()
        }
    }

    #[test]
    fn a_second_preset_replaces_one_that_is_still_on_its_way() {
        // VoxChain is switched off in the mixer: FL keeps the changes until it runs again
        let (p, host) = (VoxParams::default(), SlowHost::default());
        let setter = ParamSetter::new(&host);
        let mut a = Settings::default();
        a.reverb.enabled = true;
        a.reverb.mix_pct = 40.0;
        a.saturation.mode = crate::model::SatType::Fuzz;
        let mut b = Settings::default();
        b.reverb.mix_pct = 25.0;
        b.delay.enabled = true;
        p.apply(&setter, &a);
        p.apply(&setter, &b);
        host.block();
        assert!(p.changed_by(&b).is_empty(), "left over from the first preset: {:?}", p.changed_by(&b));
        // nothing on its way: only what changes is sent (every change is an undo step in FL)
        p.apply(&setter, &b);
        assert_eq!(host.block(), 0);
        b.delay.mix_pct = 50.0;
        p.apply(&setter, &b);
        assert_eq!(host.block(), 1);
    }

    #[test]
    fn new_parameters_round_trip() {
        use crate::model::{AnalogType, DelayMode, FxRate, FxS, FxType, LevelS, SatType, SmoothS, StackS};
        // every parameter added since 1.4 reaches its field and keeps its value through the
        // normalized value the host stores
        let p = VoxParams::default();
        let mut s = Settings::default();
        s.gate.breath_db = 9.0;
        s.tune.rec = true;
        s.tune.reference_cents = -23.0;
        s.deesser.relative = false;
        (s.eq.analog_type, s.tone.analog_type) = (AnalogType::Iron, AnalogType::Iron);
        s.smooth = SmoothS { enabled: true, amount_pct: 70.0, sens_pct: 35.0 };
        s.level = LevelS { enabled: true, target_db: -14.0, range_db: 9.0, fast: true, beat_follow_pct: 40.0 };
        s.saturation.mode = SatType::Bitcrush;
        s.saturation.bits = 6.5;
        s.saturation.rate_hz = 11025.0;
        s.saturation.tone_hz = 7000.0;
        s.stack = StackS {
            enabled: true,
            semi1: -12.0,
            level1_pct: 60.0,
            pan1: -80.0,
            semi2: 4.0,
            level2_pct: 25.0,
            pan2: 30.0,
            in_key: false,
            hpf_hz: 300.0,
            lpf_hz: 9000.0,
            spread_ms: 22.0,
        };
        s.fx1 = FxS { enabled: true, kind: FxType::Stutter, rate: FxRate::Sixteenth, amount_pct: 25.0, color_pct: 10.0, mix_pct: 90.0 };
        s.fx2 = FxS { enabled: true, kind: FxType::TapeStop, rate: FxRate::ThirtySecond, amount_pct: 100.0, color_pct: 0.0, mix_pct: 35.0 };
        s.delay.mode = DelayMode::Reverse;
        s.delay.throw_pct = 70.0;
        s.delay.throw_beats = 2.5;
        s.reverb.throw_pct = 45.0;
        assert_eq!(
            p.changed_by(&s),
            vec![
                "gate_breath", "tune_rec", "tune_ref", "eq_analog_type", "ds_relative", "sm_on", "sm_amount", "sm_sens", "lvl_on", "lvl_target", "lvl_range", "lvl_fast", "lvl_beat", "sat_mode",
                "sat_bits", "sat_rate", "sat_tone", "tone_analog_type", "stk_on", "stk1_semi", "stk1_level", "stk1_pan", "stk2_semi", "stk2_level",
                "stk2_pan", "stk_in_key", "stk_hpf", "stk_lpf", "stk_spread",
                "fx1_on", "fx1_type", "fx1_rate", "fx1_amount", "fx1_color", "fx1_mix", "fx2_on", "fx2_type", "fx2_rate", "fx2_amount", "fx2_color", "fx2_mix", "dly_mode", "dly_throw", "dly_throw_beats", "rev_throw",
            ]
        );
        p.load_like_host(&s);
        assert!(p.changed_by(&s).is_empty(), "not restored: {:?}", p.changed_by(&s));
        let back = p.settings();
        assert_eq!((back.fx1, back.fx2), (s.fx1, s.fx2));
        let close = |a: f32, b: f32| (a - b).abs() <= 1e-3 * b.abs().max(1.0);
        let (k, b) = (&s.stack, &back.stack);
        for (a, b) in [
            (back.gate.breath_db, s.gate.breath_db),
            (back.tune.reference_cents, s.tune.reference_cents),
            (back.smooth.amount_pct, s.smooth.amount_pct),
            (back.smooth.sens_pct, s.smooth.sens_pct),
            (back.level.target_db, s.level.target_db),
            (back.level.range_db, s.level.range_db),
            (back.level.beat_follow_pct, s.level.beat_follow_pct),
            (back.saturation.bits, s.saturation.bits),
            (back.saturation.rate_hz, s.saturation.rate_hz),
            (back.saturation.tone_hz, s.saturation.tone_hz),
            (b.semi1, k.semi1),
            (b.level1_pct, k.level1_pct),
            (b.pan1, k.pan1),
            (b.semi2, k.semi2),
            (b.level2_pct, k.level2_pct),
            (b.pan2, k.pan2),
            (b.hpf_hz, k.hpf_hz),
            (b.lpf_hz, k.lpf_hz),
            (b.spread_ms, k.spread_ms),
            (back.delay.throw_pct, s.delay.throw_pct),
            (back.delay.throw_beats, s.delay.throw_beats),
            (back.reverb.throw_pct, s.reverb.throw_pct),
        ] {
            assert!(close(a, b), "{a} != {b}");
        }
        assert_eq!((back.eq.analog_type, back.tone.analog_type), (AnalogType::Iron, AnalogType::Iron));
        assert!(back.smooth.enabled && !back.deesser.relative && back.tune.rec && back.level.enabled && back.level.fast && b.enabled && !b.in_key);
        assert_eq!((back.saturation.mode, back.delay.mode), (SatType::Bitcrush, DelayMode::Reverse));
        // REC changes the latency: like Tune On, not automatable
        assert!(p.tune_rec.flags().contains(ParamFlags::NON_AUTOMATABLE));
        // and the same through JSON (presets, AI state)
        let js: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(js, s);
    }

    #[test]
    fn damaged_ai_state_keeps_what_is_readable() {
        // one unreadable field (here: the analysis from another version) costs only that field
        let js = r#"{"chain_name":"Lucy","explanation":"x","history":[{"prompt":"p","chain_name":"c"}],
                     "analysis":{"active_seconds":"lots"},"ab_b":true,"ab_other":{"chain_name":"A","settings":7}}"#;
        let a: AiPersist = serde_json::from_str(js).unwrap();
        assert_eq!(a.chain_name, "Lucy");
        assert_eq!(a.history.len(), 1);
        assert!(a.analysis.is_none());
        assert!(a.ab_b);
        let o = a.ab_other.unwrap();
        assert_eq!(o.chain_name, "A");
        assert_eq!(o.settings, Settings::default());
        let empty: AiPersist = serde_json::from_str("{}").unwrap();
        assert!(empty.history.is_empty() && empty.ab_other.is_none());
    }

    #[test]
    fn ai_state_ab_roundtrip_and_old_projects() {
        // projects saved by 1.0 have no A/B fields
        let old = r#"{"chain_name":"X","explanation":"","history":[],"analysis":null}"#;
        let a: AiPersist = serde_json::from_str(old).unwrap();
        assert!(!a.ab_b && a.ab_other.is_none());
        let mut s = Settings::default();
        s.reverb.mix_pct = 33.0;
        let a = AiPersist {
            ab_b: true,
            ab_other: Some(AbSide { settings: s, chain_name: "A-Seite".into(), explanation: String::new(), external: vec![] }),
            ..a
        };
        let back: AiPersist = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        assert!(back.ab_b);
        assert_eq!(back.ab_other.unwrap().settings, s);
    }
}
