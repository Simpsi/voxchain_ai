//! Host-visible parameters (automatable in FL Studio) and their mapping to [`Settings`].

use crate::dsp::analyzer::AnalysisResult;
use crate::model::{ranges::*, DelaySync, Key, SatType, Scale, Settings, Slope, R};
use nice_plug::prelude::*;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Non-parameter state stored inside the FL project (chat history, last explanation...).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AiPersist {
    pub chain_name: String,
    pub explanation: String,
    #[serde(default)]
    pub sources: Vec<(String, String)>,
    pub history: Vec<HistoryItem>,
    pub analysis: Option<AnalysisResult>,
    /// own plugins the current chain asks for (shown as mixer instructions)
    #[serde(default)]
    pub external: Vec<crate::model::ExternalStep>,
    /// A/B compare: true while B is the live version
    #[serde(default)]
    pub ab_b: bool,
    /// the version that is not live right now (None until the user first switches)
    #[serde(default)]
    pub ab_other: Option<AbSide>,
}

/// One side of the A/B compare.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AbSide {
    pub settings: Settings,
    pub chain_name: String,
    pub explanation: String,
    #[serde(default)]
    pub external: Vec<crate::model::ExternalStep>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HistoryItem {
    pub prompt: String,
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

    #[id = "ds_on"]
    pub ds_on: BoolParam,
    #[id = "ds_f"]
    pub ds_freq: FloatParam,
    #[id = "ds_thr"]
    pub ds_thresh: FloatParam,
    #[id = "ds_rng"]
    pub ds_range: FloatParam,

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

    #[id = "lim_on"]
    pub lim_on: BoolParam,
    #[id = "lim_drv"]
    pub lim_drive: FloatParam,
    #[id = "lim_ceil"]
    pub lim_ceiling: FloatParam,
    #[id = "lim_rel"]
    pub lim_release: FloatParam,
}

impl Default for VoxParams {
    fn default() -> Self {
        let d = Settings::default();
        Self {
            slots: crate::host::SlotsPersist::default(),
            ai: Arc::new(RwLock::new(AiPersist::default())),
            in_gain: p_db("Input Gain", IN_GAIN),
            out_gain: p_db("Output Gain", OUT_GAIN),

            gate_on: BoolParam::new("Gate On", d.gate.enabled),
            gate_thresh: p_db("Gate Threshold", GATE_THRESH),
            gate_range: p_db("Gate Range", GATE_RANGE),
            gate_attack: p_ms("Gate Attack", GATE_ATTACK),
            gate_hold: p_ms("Gate Hold", GATE_HOLD),
            gate_release: p_ms("Gate Release", GATE_RELEASE),

            tune_on: BoolParam::new("Tune On", d.tune.enabled),
            tune_key: EnumParam::new("Tune Key", d.tune.key),
            tune_scale: EnumParam::new("Tune Scale", d.tune.scale),
            tune_speed: p_ms("Tune Speed", TUNE_SPEED),
            tune_amount: p_pct("Tune Amount", TUNE_AMOUNT, d.tune.strength_pct),
            tune_humanize: p_pct("Tune Humanize", TUNE_HUMANIZE, d.tune.humanize_pct),
            tune_flex: p_pct("Tune Flex", TUNE_FLEX, d.tune.flex_pct),
            tune_pitch: p_semi("Tune Pitch", TUNE_PITCH),
            tune_formant: p_semi("Tune Formant", TUNE_FORMANT),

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

            ds_on: BoolParam::new("De-Esser On", d.deesser.enabled),
            ds_freq: p_hz("De-Ess Freq", DS_F),
            ds_thresh: p_db("De-Ess Threshold", DS_THRESH),
            ds_range: p_db("De-Ess Range", DS_RANGE),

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

            tone_on: BoolParam::new("Tone On", d.tone.enabled),
            low_freq: p_hz("Low Shelf Freq", LOW_F),
            low_gain: p_db("Low Shelf Gain", SHELF_G),
            pres_freq: p_hz("Presence Freq", PRES_F),
            pres_gain: p_db("Presence Gain", SHELF_G),
            pres_q: p_skew("Presence Q", PRES_Q, d.tone.presence_q, "", 2),
            air_freq: p_hz("Air Freq", AIR_F),
            air_gain: p_db("Air Gain", AIR_G),
            tone_analog: p_pct("Tone Analog", ANALOG, d.tone.analog_pct),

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

            dly_on: BoolParam::new("Delay On", d.delay.enabled),
            dly_sync: EnumParam::new("Delay Sync", d.delay.sync),
            dly_time: p_ms("Delay Time", DLY_TIME),
            dly_feedback: p_pct("Delay Feedback", DLY_FB, d.delay.feedback_pct),
            dly_mix: p_pct("Delay Mix", DLY_MIX, d.delay.mix_pct),
            dly_pingpong: BoolParam::new("Delay Ping-Pong", d.delay.pingpong),
            dly_hpf: p_hz("Delay Low Cut", DLY_HPF),
            dly_lpf: p_hz("Delay High Cut", DLY_LPF),
            dly_duck: p_pct("Delay Ducking", DUCK, d.delay.duck_pct),

            rev_on: BoolParam::new("Reverb On", d.reverb.enabled),
            rev_size: p_pct("Reverb Size", REV_SIZE, d.reverb.size_pct),
            rev_decay: p_skew("Reverb Decay", REV_DECAY, d.reverb.decay_s, " s", 2),
            rev_predelay: p_ms("Reverb Pre-Delay", REV_PRE),
            rev_damp: p_hz("Reverb Damping", REV_DAMP),
            rev_hpf: p_hz("Reverb Low Cut", REV_HPF),
            rev_mix: p_pct("Reverb Mix", REV_MIX, d.reverb.mix_pct),
            rev_width: p_pct("Reverb Width", REV_WIDTH, d.reverb.width_pct),
            rev_duck: p_pct("Reverb Ducking", REV_DUCK, d.reverb.duck_pct),

            lim_on: BoolParam::new("Limiter On", d.limiter.enabled),
            lim_drive: p_db("Limiter Drive", LIM_DRIVE),
            lim_ceiling: p_db("Limiter Ceiling", LIM_CEIL),
            lim_release: p_ms("Limiter Release", LIM_REL),
        }
    }
}

/// Generates `settings()` (params -> Settings) and `apply()` (Settings -> params through the
/// host, so FL sees the changes and can undo/automate them) from one mapping table.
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
                $(
                    setter.begin_set_parameter(&self.$field);
                    setter.set_parameter(&self.$field, s.$($path).+);
                    setter.end_set_parameter(&self.$field);
                )*
            }
        }
    };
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
    tune_on => tune.enabled;
    tune_key => tune.key;
    tune_scale => tune.scale;
    tune_speed => tune.retune_ms;
    tune_amount => tune.strength_pct;
    tune_pitch => tune.pitch_semi;
    tune_formant => tune.formant_semi;
    tune_humanize => tune.humanize_pct;
    tune_flex => tune.flex_pct;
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
    ds_on => deesser.enabled;
    ds_freq => deesser.freq_hz;
    ds_thresh => deesser.threshold_db;
    ds_range => deesser.range_db;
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
    tone_on => tone.enabled;
    low_freq => tone.low_hz;
    low_gain => tone.low_db;
    pres_freq => tone.presence_hz;
    pres_gain => tone.presence_db;
    pres_q => tone.presence_q;
    air_freq => tone.air_hz;
    air_gain => tone.air_db;
    tone_analog => tone.analog_pct;
    dbl_on => doubler.enabled;
    dbl_amount => doubler.amount_pct;
    dbl_width => doubler.width_pct;
    dbl_delay => doubler.delay_ms;
    dbl_detune => doubler.detune_cents;
    dly_on => delay.enabled;
    dly_sync => delay.sync;
    dly_time => delay.time_ms;
    dly_feedback => delay.feedback_pct;
    dly_mix => delay.mix_pct;
    dly_pingpong => delay.pingpong;
    dly_hpf => delay.hpf_hz;
    dly_lpf => delay.lpf_hz;
    dly_duck => delay.duck_pct;
    rev_on => reverb.enabled;
    rev_size => reverb.size_pct;
    rev_decay => reverb.decay_s;
    rev_predelay => reverb.predelay_ms;
    rev_damp => reverb.damping_hz;
    rev_hpf => reverb.hpf_hz;
    rev_mix => reverb.mix_pct;
    rev_width => reverb.width_pct;
    rev_duck => reverb.duck_pct;
    lim_on => limiter.enabled;
    lim_drive => limiter.drive_db;
    lim_ceiling => limiter.ceiling_db;
    lim_release => limiter.release_ms;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_settings_default() {
        let p = VoxParams::default();
        assert_eq!(p.settings(), Settings::default());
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
            ab_other: Some(AbSide { settings: s.clone(), chain_name: "A-Seite".into(), explanation: String::new(), external: vec![] }),
            ..a
        };
        let back: AiPersist = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        assert!(back.ab_b);
        assert_eq!(back.ab_other.unwrap().settings, s);
    }
}
