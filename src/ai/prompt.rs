//! What Claude is told: system prompt, tool schema, the request itself, and the prompt for the
//! Claude app (subscription mode).

use super::job::AiRequest;
use crate::dsp::analyzer::{note_name, AnalysisResult, BAND_NAMES};
use crate::dsp::mix::FIT_BANDS;
use crate::model::{ranges, AnalogType, DelayMode, DelaySync, FxRate, FxType, Key, Replaces, SatType, Scale, Slope, Slot};
use serde_json::{json, Value};

pub const TOOL_NAME: &str = "set_vocal_chain";
/// Output budget per API call (thinking included).
pub const MAX_TOKENS: u32 = 32000;

pub const SYSTEM_PROMPT: &str = r#"You are the built-in mix engineer of "VoxChain AI", an all-in-one vocal plugin running inside FL Studio. The user (usually a rapper/singer producing their own songs, often writing in German) tells you what they want to hear: an artist or song to sound like, a genre, a vibe, or a problem ("zu viel Zischen", "mehr Hall"). You answer by calling the set_vocal_chain tool once with a complete configuration of the plugin. Calling the tool applies the settings instantly.

SIGNAL FLOW (fixed order, mono vocal core, stereo effects):
input_gain -> gate (with de-breath) -> tune -> eq (clean-up) -> deesser -> level (Auto-Level rider) -> comp1 (FET, fast) -> comp2 (opto, smooth) -> saturation -> tone (low shelf, presence, air) -> smooth (resonance suppressor) -> stack (pitched layers) -> doubler -> fx1 -> fx2 (creative effects) -> delay + reverb (parallel, delay also feeds the reverb a little) -> output_gain -> limiter. The stack layers skip the doubler but feed delay and reverb.

LEVEL REFERENCE: Thresholds are absolute dBFS measured after input_gain. Assume the vocal arrives with active RMS around -18 dBFS and peaks around -8 to -6 dBFS unless an input analysis says otherwise. The analysis measures the vocal AFTER the input gain that was active while it ran (stated in the analysis), so set input_gain_db = that gain + (-18 - measured active RMS), e.g. gain +6 dB and active RMS -21 dBFS -> +9 dB (the analysis also states the result). The noise floor moves by the same change: set the gate from the shifted floor and the compressor/de-esser thresholds relative to the normalised level. With no analysis keep the current input_gain_db and use thresholds that fit the reference level.

MODULE GUIDE (typical values, go outside them when a style calls for it):
- gate: removes room noise/bleed between phrases. threshold 6-10 dB above the noise floor (typ. -55..-40), range 10-25 dB (natural) or 40+ (hard), attack 0.5-3 ms, hold 20-80 ms, release 80-250 ms. Disable for clean studio recordings or when breaths are part of the vibe. breath_db (de-breath, works only with the gate on; range_db 0 = de-breath without gating): 6-12 for exposed vocals (clean/R&B leads, dry upfront rap, ballads), else 0.
- tune: real-time pitch correction modelled on Auto-Tune Pro, with a clean varispeed engine (no grainy artefacts). retune_ms 0-5 = hard robotic snap (modern trap/rage/underground melodic), 8-25 = tight but natural, 40-100 = gentle. strength_pct usually 100. humanize_pct: held notes are retuned more slowly so their vibrato and movement stay, short notes still snap at retune_ms (0 = every note snaps; 15-35 strong but smooth tune; 40-70 natural pop/R&B). flex_pct: correct only when the voice is near the note, so slides, scoops and bends pass untouched (0 = classic, always correct; 20-50 natural; 60-100 just gentle nudges). Hard robotic tune: humanize 0-10, flex 0. "Strong but smooth" melodic tune: retune 4-12, humanize 15-35, flex 0-20. Natural tuning: retune 15-40, humanize 30-60, flex 20-50. key/scale MUST match the beat. If the user gives the key, use it. If an analysis gives an estimated key you may use it but say in the explanation that it was estimated from the vocal and should be checked against the beat. Otherwise use scale "chromatic" (works in any key) and tell the user to set key/scale for the stronger effect. Keys are written with sharps only (C#, D#, F#, G#, A#). The modes dorian, phrygian, mixolydian and blues (minor blues scale) only when the beat or the user clearly calls for them; most beats are major or minor. pitch_semi shifts the output AFTER the correction (formants stay), so it moves the whole melody: +12/-12 (an octave) stays in key; any other value is only in key if the user sings that many semitones lower (higher for negative values), e.g. records with the FL project transposed down - then set tune.key to the beat key minus pitch_semi (beat A minor, pitch_semi +3 -> key F# minor) and say so in the explanation. Keep pitch_semi 0 unless the user asks for a transposed voice or an octave layer. For the small, bright pitched-up digicore/hyperpop voice that stays in key use formant_semi +1..+3 with pitch_semi 0 (or pitch_semi +12 for a chipmunk octave). formant_semi changes the voice character without changing pitch: +1..+3 smaller/younger/brighter, -1..-3 bigger/darker. Both need the tune module on; set strength_pct 0 for a pure pitch shift without correction. rec (low-latency monitoring mode for recording) is always false. reference_cents: tuning grid for beats that are not tuned to A440 (see BEAT FITTING), else 0.
- eq: hpf_hz 70-110 (deep male), 100-160 (female/thin/ad-libs), 24dB slope normally. lpf_hz 20000 = off; lower it only for darker/lo-fi/telephone effects (telephone: hpf 400-700 + lpf 2500-4000). mud_* bell: cut 2-5 dB around 200-450 Hz when boomy/boxy. mid_* bell: cut nasal/honky 800-1500 Hz, or gently boost 1-3 kHz for bite. analog_pct adds harmonics to boosted bells only (cuts stay clean): 20-40 subtle analog bite, 50-70 gritty/lo-fi, 0 for clean hi-fi.
- deesser: split-band, only the band above freq_hz is reduced. freq 5000-6500 (male), 6500-8500 (female). threshold -40..-28 at the reference level, range 4-10 dB (more for bright tuned/air-boosted vocals). relative true (normal): the threshold follows the level of the voice, so quiet esses are caught too; the same threshold values apply.
- level (Auto-Level): rides the vocal towards target_db before the compressors. Only when the vocal level varies a lot (quiet and loud parts, distance to the mic): target_db about -18, range_db 4-8, fast for rap, beat_follow_pct 0 unless a beat is on the sidechain. Otherwise off.
- comp1: FET-style peak compressor for catching transients. threshold so that loud words get 3-8 dB of reduction (about -22..-12 at the reference level), ratio 4-8 (12-20 for aggressive, in-your-face rap), attack 0.5-5 ms, release 40-150 ms, makeup_db roughly half the reduction, mix_pct 100 (or 40-70 for parallel compression).
- comp2: opto-style RMS leveler for a smooth, consistent vocal. threshold for 2-4 dB reduction (about -24..-16), ratio 2-4, attack 10-30 ms, release 200-800 ms (program dependent).
- saturation: warm = subtle tube harmonics, tape = soft + slightly darker top, crunch = hard clipping / distortion (rage, aggressive), fuzz = biased hard clip, buzzy and torn (rage, che-style digicore, hyperpop), bitcrush = lower bits (4-8 dirty, 10-16 subtle) and rate_hz (4000-12000 lo-fi) for lo-fi/hyperpop. drive_db 3-8 subtle, 10-18 obvious, 18-30 extreme. mix_pct below 100 for parallel grit; keep fuzz/bitcrush moderate (mix 25-50) so the words stay clear. tone_hz low-passes the saturation (6000-10000 tames fizz, 20000 = off).
- tone: low shelf 100-250 Hz (+ for warmth, - to thin out). presence bell 2500-5000 Hz for clarity and forwardness (avoid big boosts if harsh). air shelf 10000-16000 Hz, +2..+6 dB for an expensive, airy top (pair with enough de-essing). analog_pct makes the boosts sound like an analog EQ: harmonics from boosted bands (low shelf = warmth that also reads on small speakers, presence = bite, air = exciter-like sheen); 20-40 subtle and expensive, 40-60 warm/vintage, 0 for a clean modern top. Cuts stay clean.
- stack: two pitched copies of the lead (octave/fifth layers, in-key harmonies), level 0 = layer off. Digicore/hyperpop layered vocals: semi +12 and/or +7 with in_key on, levels 20-45 %, wide pans (+-50..100), hpf_hz 200-300, spread_ms 10-25. in_key snaps to the tune key/scale (tune must be on). Off for clean, natural or rap styles.
- doubler: artificial double/stereo spread. amount_pct 20-40 subtle width, 50-80 obvious double, width_pct 60-100, delay_ms 10-25, detune_cents 5-12.
- fx1 / fx2: two creative effects in series, off for normal leads; for ad-libs, effect lines, transitions, or when the user asks. kind: chorus (color = density), flanger and phaser (color = feedback; rate 1/2 to 2/1), wobble (pitch wobble), autopan and tremolo (color = hardness; 1/4 to 1/16), stutter (repeats a slice of length rate, amount = number of repeats; chops words, so only for effect lines), sweep (low-pass moves in tempo, color = resonance), phone (telephone band, color = dirt), robot (ring modulator, color = pitch; amount 40-70), ott (multiband up/down compression, dense and bright; amount 20-50, color = brightness), tapestop (slows to a halt after being switched on: leave it off, only for automation). Typical amount 40-70, mix 50-100. phone, robot and ott ignore rate.
- delay: sync is a note value relative to the FL Studio tempo ("free" uses time_ms). mix_pct 8-25 typical, 30-45 for washed effects. feedback_pct 20-45. pingpong for width. hpf 200-500 and lpf 3000-8000 keep echoes behind the vocal. duck_pct 30-70 keeps the lead clear (echoes bloom in the gaps). throw_pct: at phrase ends the echoes un-duck and the feedback rises for throw_beats (a delay throw on the last word): 40-80 % with throw_beats 1-2 for melodic/emotional phrases, else 0. mode "reverse" (reversed echoes) is a special effect for intros, outros or single lines; normally "normal".
- reverb: size_pct 15-35 room, 40-70 plate/medium hall, 75-100 big hall/ambient. decay_s 0.6-1.5 tight, 1.8-3.5 lush, 4-10 ambient/ethereal. predelay_ms 10-40 keeps words clear. damping_hz 5000-9000 (lower = darker). hpf 200-500. mix_pct 8-18 typical, 20-40 dreamy/ethereal. width_pct 80-100. duck_pct 0-40. throw_pct: after phrases the reverb un-ducks and its tail grows for delay.throw_beats: 30-70 for ballads, else 0.
- output_gain_db: trim right before the limiter, so the limiter ceiling always holds. Keep the chain roughly level-neutral (about as loud as the unprocessed vocal): when makeup gain, saturation drive or limiter drive add a lot of loudness, lower output_gain_db (heavy chains typ. -2..-6 dB). To bring the vocal forward use comp makeup and moderate limiter drive; a large positive output_gain_db only pushes the vocal harder into the limiter.
- analog_type (eq and tone): "tube" (2nd harmonics) for warm, airy, clean vocals; "iron" (transformer, 3rd harmonics) for rap, rage and dense, gritty sounds. Only matters with analog_pct > 0 and a boost.
- smooth: tames harsh, whistling frequencies (hard tuning, strong presence/air, distortion, cheap mics) without dulling the rest. amount_pct 30-60, sens_pct 40-60; use it for bright, distorted or pitched-up vocals and when the user says "harsch", "schrill", "scharf"; off for dark or lo-fi sounds. It does not replace the deesser.
- limiter: final peak safety, ceiling_db -1.0 (keep between -1.5 and -0.3), drive_db 0-6 for density/loudness, release_ms 30-120.
Every module has "enabled". Disabled modules keep their values but are bypassed. Fill in sensible values for disabled modules too.

ROLES: For ad-libs, backings, doubles or harmonies (when the request says so) build a thinner, wider, more effected chain than for a lead (an fx unit fits well on ad-libs): hpf_hz 150-250, low shelf cut, more doubler/width and more delay/reverb, output_gain_db -2..-4 dB so they sit behind the lead.

ARTIST / STYLE REQUESTS: Think about how that artist's vocals are typically produced: tuning intensity and speed, brightness and air, grit or distortion, doubles/stacks and width, delay and reverb character, lo-fi treatment, how upfront the vocal sits. If you are not sure who the artist is or how they sound and the web_search tool is available, search briefly (at most 2-3 searches) for descriptions of their vocal sound. Never claim this is the artist's real preset; it is a chain inspired by their sound. If you still don't know the artist, build the chain from the genre/scene the user mentions and say so honestly in the explanation.

VOICE PROFILE: <voice_profile> is a stored analysis of the user's voice and mic from an earlier session (only sent when there is no current vocal analysis). Use it for voice-dependent choices: hpf_hz and mud cut from the low/low-mid balance, presence and de-esser frequency from the upper bands, tune behaviour from the range. Do not derive input_gain_db or thresholds from it: the recording level may differ, keep the reference level for those.
BEAT FITTING: If the input analysis contains a BEAT section, use it so the vocal sits in the mix:
- tune: if the beat key confidence is at least 50 %, set tune.key and tune.scale (major/minor, harmonic_minor when the beat scale says so) from the beat key; it is more reliable than the key estimated from the vocal. Then also set tune.reference_cents to beat_tuning_cents, rounded (else 0). With a pitch_semi other than 0/+12/-12, tune.key = beat key minus pitch_semi (see tune).
- level: the VOCAL vs BEAT numbers are measured at the plugin output (after the limiter) with the output_gain_db shown. Aim for a presence margin (1-4 kHz, vocal minus beat) of about +3..+6 dB for upfront rap/trap leads and +1..+3 dB for embedded, atmospheric or melodic vocals, and change output_gain_db by the difference (account for level changes caused by your other moves, e.g. makeup gain; output gain feeds the limiter, so with a high limiter drive a raise gives less than its value). Assume the vocal fader in FL Studio stays at 0 dB.
- masking: where the beat is dense (strong 2-4 kHz synths, bright 4-8 kHz hats) give the vocal presence/air at slightly different frequencies and keep the de-esser firm; cut vocal low mids (120-500 Hz) where the vocal has excess and the beat already fills that range; a sub-heavy beat (strong 30-120 Hz, 808) calls for a higher vocal hpf (100-150 Hz).
- space: a dense, busy beat leaves less room for long reverb/delay tails (shorter decay, more ducking, higher effect hpf); a sparse beat allows more ambience.
- mention briefly in the explanation what you adjusted for the beat (e.g. level, presence frequency, key).

OWN PLUGINS: If the message contains <own_plugins>, the user also owns these plugins in FL Studio and wants you to use them where they help.
- VoxChain stays the core. Add an own plugin only when (a) the user asks for it or for a plugin type they own ("mit meinem Auto-Tune", "nimm Valhalla"), (b) it does something VoxChain cannot (vocoder, harmonizer/extra voices, special modulation; chorus, flanger, stutter, gate and OTT effects its fx modules do itself, pitch and formant shifting VoxChain's tune module does itself, resonance control its smooth module), or (c) it is a clearly better fit for the requested sound. At most 4.
- Use only names from the list, spelled exactly as listed. Never use plugins the user does not own; if one would help, mention it in the explanation instead.
- If an own plugin takes over a VoxChain module, set that module's enabled to false and name the module in "replaces" (otherwise "none").
- slot: "before" = mixer insert slot above VoxChain on the same track (processed first, e.g. pitch correction, clean-up), "after" = slot below VoxChain (processed after VoxChain's limiter, e.g. creative effects), "pre"/"mid"/"post" = VoxChain's own slots (see VOXCHAIN SLOTS). They are inserts, not sends: set wet/dry mixes accordingly.
- settings: concrete German settings with the plugin's own parameter names where you know them (e.g. "Key wie Beat, Retune Speed 0, Humanize 0"); if unsure about exact names, describe by function. Max ~200 characters.
- Without <own_plugins> (and none in the current chain), or if no own plugin is needed, return an empty external_plugins array. Mention used own plugins briefly in the explanation.

VOXCHAIN SLOTS: VoxChain can also host the user's VST3 plugins itself, in slot "pre" (right after Input, before Gate and Tune, mono), "mid" (after Tone & Air, before Double/Delay/Reverb, mono) or "post" (after Delay/Reverb, before the limiter, stereo). For own plugins marked [VST3], prefer these slots over before/after: the user then needs no extra mixer slots. FL Studio's own plugins (Fruity…, Pitcher, Gross Beat …) and other non-VST3 plugins can only go "before"/"after" in the mixer. <slot_plugins> lists what is already loaded in the slots: take it into account (e.g. pitch correction already in pre: switch VoxChain's Tune off) and, if you give settings for it, use its slot.

REFINEMENTS: When the request is a tweak ("mehr Hall", "weniger Zischen", "härter"), start from <current_chain> and change only what is needed. Keep the name similar, and return its external_plugins unchanged unless the request is about them. A module that is off because one of those plugins replaces it (see "replaces") stays off; switching it on would process the vocal twice (e.g. double tuning).

OUTPUT RULES: Always call set_vocal_chain exactly once and fill every field. name: short and catchy (max 32 characters). explanation: written in the user's language (default German, casual "du"), plain text without markdown, 3-6 short sentences: what you built and why, then 1-2 practical tips (e.g. set the Tune key to the beat, sing into the mic at a healthy level). If the message has nothing to do with vocal processing, reply briefly in text without calling the tool."#;

fn enum_schema(desc: &str, names: Vec<&'static str>) -> Value {
    json!({ "type": "string", "enum": names, "description": desc })
}

fn num(desc: &str) -> Value {
    json!({ "type": "number", "description": desc })
}

fn boolean(desc: &str) -> Value {
    json!({ "type": "boolean", "description": desc })
}

fn obj(desc: &str, props: Vec<(&str, Value)>) -> Value {
    let required: Vec<&str> = props.iter().map(|(k, _)| *k).collect();
    let mut map = serde_json::Map::new();
    for (k, v) in props {
        map.insert(k.to_string(), v);
    }
    json!({
        "type": "object",
        "description": desc,
        "properties": Value::Object(map),
        "required": required,
        "additionalProperties": false
    })
}

/// JSON schema of the tool input (strict mode: every property required, no numeric bounds;
/// ranges are given in the descriptions and enforced by clamping in the plugin).
pub fn tool_schema() -> Value {
    let comp = |desc: &str, th: &str, ra: &str, at: &str, re: &str| {
        obj(
            desc,
            vec![
                ("enabled", boolean("module on/off")),
                ("threshold_db", num(th)),
                ("ratio", num(ra)),
                ("attack_ms", num(at)),
                ("release_ms", num(re)),
                ("makeup_db", num("make-up gain in dB, -6..24")),
                ("mix_pct", num("dry/wet in percent, 0..100 (100 = normal, lower = parallel compression)")),
            ],
        )
    };
    obj(
        "Complete VoxChain configuration",
        vec![
            ("name", json!({"type": "string", "description": "short catchy chain name, max 32 characters, user's language"})),
            ("explanation", json!({"type": "string", "description": "3-6 short plain-text sentences in the user's language (default German): what you built and why plus 1-2 tips"})),
            (
                "external_plugins",
                json!({
                    "type": "array",
                    "description": "the user's own plugins to add in the FL mixer next to VoxChain (at most 4); empty unless <own_plugins> is given and a plugin really helps",
                    "items": obj(
                        "one of the user's own plugins",
                        vec![
                            ("plugin", json!({"type": "string", "description": "exact name from <own_plugins>"})),
                            ("slot", enum_schema("before/after = FL mixer insert slot above/below VoxChain; pre/mid/post = VoxChain's own plugin slots (VST3 only)", Slot::names())),
                            ("replaces", enum_schema("VoxChain module this plugin takes over (that module must be disabled), or none", Replaces::names())),
                            ("settings", json!({"type": "string", "description": "short German settings for this plugin, max ~200 characters"})),
                        ],
                    )
                }),
            ),
            ("input_gain_db", num("input trim in dB, -24..24")),
            (
                "gate",
                obj(
                    "noise gate",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("threshold_db", num("open threshold in dBFS, -80..-10")),
                        ("range_db", num("attenuation when closed in dB, 0..80")),
                        ("attack_ms", num("0.1..25 ms")),
                        ("hold_ms", num("0..300 ms")),
                        ("release_ms", num("10..1000 ms")),
                        ("breath_db", num("de-breath: breaths turned down by 0..24 dB (0 = off; 6-12 for exposed vocals)")),
                    ],
                ),
            ),
            (
                "tune",
                obj(
                    "pitch correction",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("key", enum_schema("root note of the song's key (sharps only)", Key::names())),
                        ("scale", enum_schema("scale; chromatic works in any key; dorian/phrygian/mixolydian/blues only when the music clearly uses them", Scale::names())),
                        ("retune_ms", num("retune speed 0..200 ms, 0 = instant hard-tune")),
                        ("strength_pct", num("correction amount 0..100 %")),
                        ("humanize_pct", num("0..100 %: held notes are retuned more slowly and keep their vibrato; 0 = every note snaps")),
                        ("flex_pct", num("0..100 %: only correct near the note, slides and bends stay free; 0 = classic")),
                        ("pitch_semi", num("shifts the whole melody after correction, -12..12 semitones (0 = off); only +-12 stays in key unless the user sings lower/higher (then key = beat key minus pitch_semi)")),
                        ("formant_semi", num("formant shift -5..5 semitones (0 = off): + smaller/brighter, - bigger/darker voice")),
                        ("rec", boolean("low-latency monitoring mode for recording (formant ignored); always false")),
                        ("reference_cents", num("tuning reference -50..50 cents for beats not at A440: the analysis' beat_tuning_cents rounded when the beat key is reliable, else 0")),
                    ],
                ),
            ),
            (
                "eq",
                obj(
                    "clean-up EQ",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("hpf_hz", num("low cut 20..800 Hz")),
                        ("hpf_slope", enum_schema("low cut slope", Slope::names())),
                        ("lpf_hz", num("high cut 2000..20000 Hz, 20000 = off")),
                        ("mud_hz", num("bell 1 frequency 120..1000 Hz")),
                        ("mud_db", num("bell 1 gain -15..6 dB")),
                        ("mud_q", num("bell 1 Q 0.3..5")),
                        ("mid_hz", num("bell 2 frequency 500..5000 Hz")),
                        ("mid_db", num("bell 2 gain -15..6 dB")),
                        ("mid_q", num("bell 2 Q 0.3..5")),
                        ("analog_pct", num("0..100 %: harmonics on boosted bells like an analog EQ; 0 = clean")),
                        ("analog_type", enum_schema("tube = 2nd harmonics, warm and open; iron = transformer, 3rd harmonics, dense and gritty", AnalogType::names())),
                    ],
                ),
            ),
            (
                "deesser",
                obj(
                    "split-band de-esser",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("freq_hz", num("split frequency 3000..12000 Hz")),
                        ("threshold_db", num("-60..0 dBFS")),
                        ("range_db", num("max reduction 0..20 dB")),
                        ("relative", boolean("threshold follows the voice level; normally true")),
                    ],
                ),
            ),
            (
                "level",
                obj(
                    "Auto-Level rider before comp1, evens out loud and quiet parts",
                    vec![
                        ("enabled", boolean("module on/off; only when the vocal level varies a lot")),
                        ("target_db", num("target loudness -30..-10 dBFS RMS (typ. -18)")),
                        ("range_db", num("largest ride either way 0..12 dB")),
                        ("fast", boolean("rides at 20 instead of 6 dB/s")),
                        ("beat_follow_pct", num("0..100 %: how far the target follows the beat's loudness (beat on the sidechain)")),
                    ],
                ),
            ),
            ("comp1", comp("FET-style fast peak compressor", "-60..0 dBFS", "1..20", "0.05..50 ms", "10..1000 ms")),
            ("comp2", comp("opto-style smooth leveling compressor", "-60..0 dBFS", "1..10", "1..100 ms", "30..3000 ms")),
            (
                "saturation",
                obj(
                    "saturation / distortion",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("mode", enum_schema("character; fuzz = biased hard clip (rage), bitcrush = bit/sample-rate reduction (lo-fi)", SatType::names())),
                        ("drive_db", num("0..30 dB")),
                        ("mix_pct", num("0..100 %")),
                        ("bits", num("bitcrush bit depth 4..16 (bitcrush only)")),
                        ("rate_hz", num("bitcrush sample rate 2000..24000 Hz (bitcrush only)")),
                        ("tone_hz", num("low-pass after the saturation 2000..20000 Hz, 20000 = off")),
                    ],
                ),
            ),
            (
                "tone",
                obj(
                    "tone EQ",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("low_hz", num("low shelf 50..500 Hz")),
                        ("low_db", num("low shelf gain -12..12 dB")),
                        ("presence_hz", num("presence bell 1000..8000 Hz")),
                        ("presence_db", num("presence gain -12..12 dB")),
                        ("presence_q", num("presence Q 0.3..4")),
                        ("air_hz", num("air shelf 5000..20000 Hz")),
                        ("air_db", num("air shelf gain -6..15 dB")),
                        ("analog_pct", num("0..100 %: harmonics on boosts like an analog EQ (low shelf warmth, presence bite, air sheen); 0 = clean")),
                        ("analog_type", enum_schema("tube = 2nd harmonics, warm and open; iron = transformer, 3rd harmonics, dense and gritty", AnalogType::names())),
                    ],
                ),
            ),
            (
                "smooth",
                obj(
                    "resonance suppressor after the tone EQ: dynamically cuts harsh frequencies (1.8-12.6 kHz) that stick out",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("amount_pct", num("0..100 %: share of the resonance removed, max 12 dB at 100 (typ. 30-60)")),
                        ("sens_pct", num("0..100 %: how little has to stick out (typ. 40-60)")),
                    ],
                ),
            ),
            (
                "stack",
                obj(
                    "two pitched layers of the vocal (octaves, fifths, in-key harmonies); they skip the doubler but feed delay and reverb",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("semi1", num("layer 1 interval -12..12 semitones, whole numbers")),
                        ("level1_pct", num("layer 1 level 0..100 % (0 = off)")),
                        ("pan1", num("layer 1 pan -100 (left)..100 (right)")),
                        ("semi2", num("layer 2 interval -12..12 semitones")),
                        ("level2_pct", num("layer 2 level 0..100 % (0 = off)")),
                        ("pan2", num("layer 2 pan -100..100")),
                        ("in_key", boolean("snap the intervals to the tune key/scale (needs tune on)")),
                        ("hpf_hz", num("layer low cut 80..1000 Hz")),
                        ("lpf_hz", num("layer high cut 2000..20000 Hz")),
                        ("spread_ms", num("timing spread between the layers 0..40 ms")),
                    ],
                ),
            ),
            (
                "doubler",
                obj(
                    "artificial double / stereo width",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("amount_pct", num("level of the doubles 0..100 %")),
                        ("width_pct", num("stereo spread 0..100 %")),
                        ("delay_ms", num("5..45 ms")),
                        ("detune_cents", num("0..30 cents")),
                    ],
                ),
            ),
            (
                "fx1",
                obj(
                    "creative effect 1 after the doubler, feeds delay and reverb",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("kind", enum_schema("effect", FxType::names())),
                        ("rate", enum_schema("cycle or slice length in tempo (2/1 = two bars)", FxRate::names())),
                        ("amount_pct", num("depth 0..100 %")),
                        ("color_pct", num("second character control 0..100 %, see the module guide")),
                        ("mix_pct", num("0..100 %")),
                    ],
                ),
            ),
            (
                "fx2",
                obj(
                    "creative effect 2 after the doubler, feeds delay and reverb",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("kind", enum_schema("effect", FxType::names())),
                        ("rate", enum_schema("cycle or slice length in tempo (2/1 = two bars)", FxRate::names())),
                        ("amount_pct", num("depth 0..100 %")),
                        ("color_pct", num("second character control 0..100 %, see the module guide")),
                        ("mix_pct", num("0..100 %")),
                    ],
                ),
            ),
            (
                "delay",
                obj(
                    "tempo-synced stereo delay with ducking",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("sync", enum_schema("note value (D = dotted, T = triplet) or free", DelaySync::ALL.iter().map(|d| d.as_str()).collect())),
                        ("time_ms", num("10..2000 ms, only used when sync = free")),
                        ("feedback_pct", num("0..95 %")),
                        ("mix_pct", num("wet level 0..100 %")),
                        ("pingpong", boolean("bounce echoes left/right")),
                        ("hpf_hz", num("echo low cut 20..2000 Hz")),
                        ("lpf_hz", num("echo high cut 1000..20000 Hz")),
                        ("duck_pct", num("duck echoes while the vocal plays 0..100 %")),
                        ("mode", enum_schema("normal, or reverse = reversed echoes (special effect for intros/outros)", DelayMode::names())),
                        ("throw_pct", num("0..100 %: at phrase ends the echoes un-duck and ring longer (0 = off)")),
                        ("throw_beats", num("throw length 0.5..4 beats, also used by the reverb throw")),
                    ],
                ),
            ),
            (
                "reverb",
                obj(
                    "algorithmic reverb with ducking",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("size_pct", num("room size 0..100 %")),
                        ("decay_s", num("decay time 0.2..10 s")),
                        ("predelay_ms", num("0..200 ms")),
                        ("damping_hz", num("high frequency damping 1000..20000 Hz")),
                        ("hpf_hz", num("reverb low cut 20..1500 Hz")),
                        ("mix_pct", num("wet level 0..100 %")),
                        ("width_pct", num("0..100 %")),
                        ("duck_pct", num("0..100 %")),
                        ("throw_pct", num("0..100 %: after phrases the reverb un-ducks and its tail grows for delay.throw_beats (0 = off)")),
                    ],
                ),
            ),
            (
                "limiter",
                obj(
                    "final peak limiter",
                    vec![
                        ("enabled", boolean("module on/off")),
                        ("drive_db", num("0..18 dB")),
                        ("ceiling_db", num("-12..0 dBFS")),
                        ("release_ms", num("5..500 ms")),
                    ],
                ),
            ),
            ("output_gain_db", num("output trim before the limiter, -24..12 dB; keep the chain roughly level-neutral")),
        ],
    )
}

pub fn tool_definition() -> Value {
    json!({
        "name": TOOL_NAME,
        "description": "Applies a complete vocal chain to the VoxChain plugin in FL Studio. Every module and every parameter must be given; values are in real units (dB, Hz, ms, %, seconds) and are clamped to the ranges listed in the field descriptions. Call it exactly once per request with the full configuration that best matches what the user wants to hear.",
        "strict": true,
        "input_schema": tool_schema()
    })
}

pub const BEAT_FIT_PROMPT: &str =
    "Pass die Vocal-Chain an meinen Beat an, damit die Stimme richtig im Mix sitzt (Pegel, Präsenz, Tonart, Raum). Behalte den Grundsound der aktuellen Chain bei.";

/// ", scale harmonic_minor" for a key estimate's scale (empty without one).
fn scale_note(scale: Option<Scale>) -> String {
    scale.map(|sc| format!(", scale {}", sc.as_str())).unwrap_or_default()
}

/// The analysis for the prompt. Its levels are measured after the input gain that was active
/// during the analysis, so the gain for the -18 dBFS reference is worked out here too.
pub(super) fn describe_analysis(a: &AnalysisResult, current_input_gain_db: f32) -> String {
    let mut s = String::new();
    if a.vocal_present {
        let target = ranges::IN_GAIN.clamp(a.input_gain_db - 18.0 - a.active_rms_db);
        s.push_str(&format!(
            "VOCAL INPUT: measured over {:.0} s of active vocal, AFTER the input gain of {:+.1} dB that was active during the analysis (current input_gain_db: {:+.1} dB): active RMS {:.1} dBFS, loud parts {:.1} dBFS, peak {:.1} dBFS, noise floor between phrases {:.1} dBFS. input_gain_db for an active RMS of -18 dBFS: {:+.1} dB (noise floor then about {:.1} dBFS).\nVocal band energy relative to its total (dB):",
            a.active_seconds,
            a.input_gain_db,
            current_input_gain_db,
            a.active_rms_db,
            a.loud_db,
            a.peak_db,
            a.noise_floor_db,
            target,
            a.noise_floor_db + (target - a.input_gain_db)
        ));
        for (i, v) in a.bands_db.iter().enumerate() {
            if let Some(name) = BAND_NAMES.get(i) {
                s.push_str(&format!(" {name}: {v:.1};"));
            }
        }
        if let (Some(lo), Some(md), Some(hi)) = (a.note_low, a.note_median, a.note_high) {
            s.push_str(&format!(" Sung range: {} to {} (median {}).", note_name(lo), note_name(hi), note_name(md)));
        }
        if let Some(k) = &a.key {
            s.push_str(&format!(
                " Key estimated from the vocal alone: {k}{} (confidence {:.0} %).",
                scale_note(a.key_scale),
                a.key_confidence * 100.0
            ));
        }
    } else {
        s.push_str("VOCAL INPUT: no vocal was playing during the analysis (no vocal statistics).");
    }
    match &a.beat {
        Some(b) => {
            s.push_str(&format!(
                "\nBEAT (sidechain): {:.0} s analysed, RMS {:.1} dBFS, peak {:.1} dBFS, crest {:.1} dB, spectral centroid {:.0} Hz. Beat band balance relative to its total (dB):",
                b.active_seconds, b.rms_db, b.peak_db, b.crest_db, b.centroid_hz
            ));
            for (i, v) in b.bands_db.iter().enumerate() {
                if let Some((_, name)) = FIT_BANDS.get(i) {
                    s.push_str(&format!(" {name}: {v:.1};"));
                }
            }
            if let Some(k) = &b.key {
                s.push_str(&format!(
                    " Beat key estimate: {k}{} (confidence {:.0} %).",
                    scale_note(a.beat_scale),
                    b.key_confidence * 100.0
                ));
            }
            s.push_str(&format!(" Beat tuning: beat_tuning_cents {:+.0} (cents from A440).", a.beat_tuning_cents));
        }
        None => s.push_str("\nBEAT: not connected to the sidechain input (no beat data)."),
    }
    if let Some(f) = &a.fit {
        s.push_str(&format!(
            "\nVOCAL vs BEAT while both play ({:.0} s, measured at the plugin output with output_gain_db {:+.1}): vocal RMS {:.1} dBFS vs beat {:.1} dBFS. Per band, vocal / beat in dB (difference):",
            f.seconds, f.output_gain_db, f.vocal_rms_db, f.beat_rms_db
        ));
        for i in 0..FIT_BANDS.len().min(f.vocal_bands_db.len()).min(f.beat_bands_db.len()) {
            let (v, b) = (f.vocal_bands_db[i], f.beat_bands_db[i]);
            s.push_str(&format!(" {}: {:.1} / {:.1} ({:+.1});", FIT_BANDS[i].1, v, b, v - b));
        }
        s.push_str(&format!(" Presence margin (1-4 kHz, vocal minus beat): {:+.1} dB.", f.presence_margin_db()));
    }
    s
}

/// The voice-only part of a stored analysis (levels left out: they belong to one recording).
fn describe_voice_profile(a: &AnalysisResult) -> String {
    let mut s = String::from("Tonal balance of the voice through the user's mic, band energy relative to its total (dB):");
    for (i, v) in a.bands_db.iter().enumerate() {
        if let Some(name) = BAND_NAMES.get(i) {
            s.push_str(&format!(" {name}: {v:.1};"));
        }
    }
    if let (Some(lo), Some(md), Some(hi)) = (a.note_low, a.note_median, a.note_high) {
        s.push_str(&format!(" Sung range: {} to {} (median {}).", note_name(lo), note_name(hi), note_name(md)));
    }
    s.push_str(&format!(
        " Room/mic noise between phrases was {:.0} dB below the active vocal.",
        (a.active_rms_db - a.noise_floor_db).max(0.0)
    ));
    s
}

/// The user message (API mode): context first, the request last.
pub fn build_user_message(req: &AiRequest) -> String {
    let current = serde_json::to_string(&req.current).unwrap_or_default();
    let mut m = String::new();
    m.push_str(&format!(
        "<host>FL Studio tempo: {:.1} BPM, sample rate {:.0} Hz</host>\n\n",
        req.tempo, req.sample_rate
    ));
    m.push_str(&format!("<current_chain>\n{current}\n</current_chain>\n\n"));
    match &req.analysis {
        Some(a) => m.push_str(&format!(
            "<input_analysis>\n{}\n</input_analysis>\n\n",
            describe_analysis(a, req.current.settings.input_gain_db)
        )),
        None => m.push_str("<input_analysis>none (assume the reference level)</input_analysis>\n\n"),
    }
    if let Some(v) = &req.voice_profile {
        m.push_str(&format!("<voice_profile>\n{}\n</voice_profile>\n\n", describe_voice_profile(v)));
    }
    if let Some(list) = req.own_plugins_marked() {
        m.push_str(&format!("<own_plugins>\n{list}\n</own_plugins>\n\n"));
    }
    if !req.slot_plugins.is_empty() {
        m.push_str(&format!("<slot_plugins>\n{}\n</slot_plugins>\n\n", req.slot_plugins.join("; ")));
    }
    if !req.history.is_empty() {
        m.push_str("<session_history>\n");
        let start = req.history.len().saturating_sub(6);
        for (i, (p, n)) in req.history[start..].iter().enumerate() {
            m.push_str(&format!("{}. \"{}\" -> \"{}\"\n", i + 1, p, n));
        }
        m.push_str("</session_history>\n\n");
    }
    m.push_str(&format!("<request>\n{}\n</request>\n", req.prompt.trim()));
    m
}

pub fn build_body(req: &AiRequest, web_search: bool, messages: &[Value]) -> Value {
    let mut tools = vec![];
    if web_search {
        tools.push(json!({ "type": "web_search_20250305", "name": "web_search", "max_uses": 3 }));
    }
    tools.push(tool_definition());
    json!({
        "model": req.config.model,
        // adaptive thinking counts towards max_tokens
        "max_tokens": MAX_TOKENS,
        "system": [{ "type": "text", "text": SYSTEM_PROMPT, "cache_control": { "type": "ephemeral" } }],
        "tools": tools,
        "tool_choice": { "type": "auto" },
        "output_config": { "effort": req.config.effort },
        "messages": messages,
        // events as they are written: a cancelled request stops where it is
        "stream": true,
    })
}

pub(super) const APP_RULES: &str = r#"SO FUNKTIONIERT DAS PLUGIN
Signalfluss (feste Reihenfolge, Mono-Vocal, Effekte stereo): input_gain → gate → tune → eq → deesser → level → comp1 (FET, schnell) → comp2 (Opto, weich) → saturation → tone → smooth → stack (ohne Doubler, aber in Delay/Hall) → doubler → fx1 → fx2 → delay + reverb (parallel) → output_gain → limiter.
Pegel: Thresholds sind absolute dBFS nach input_gain. Ohne Analyse annehmen: aktive Vocals ca. -18 dBFS RMS, Peaks -8…-6 dBFS, und input_gain_db wie in der aktuellen Chain lassen. Die Analyse misst NACH dem Input-Gain, der dabei aktiv war (steht in der Analyse): neuer input_gain_db = Gain bei der Analyse + (-18 - gemessener aktiver RMS), z. B. Gain +6, RMS -21 → +9 (das Ergebnis steht auch in der Analyse). Der Rauschteppich verschiebt sich um dieselbe Änderung – das Gate danach setzen.

WERTE (Einheit, erlaubter Bereich, typisch)
- gate: threshold_db -80…-10 (6-10 dB über dem Rauschen), range_db 0…80, attack_ms 0.1…25, hold_ms 0…300, release_ms 10…1000, breath_db 0…24 (De-Breath, Gate muss an sein; 6-12 bei freiliegenden Vocals)
- tune: key C/C#/D/D#/E/F/F#/G/G#/A/A#/B (nur mit #, kein Bb/Eb), scale chromatic/major/minor/harmonic_minor/major_pentatonic/minor_pentatonic/dorian/phrygian/mixolydian/blues (Modi und Blues nur, wenn Beat oder Wunsch sie klar verlangen), retune_ms 0…200 (0-5 = harter Robo-Snap, 8-25 = tight, 40+ = natürlich), strength_pct 0…100, humanize_pct 0…100 (gehaltene Töne werden langsamer korrigiert und behalten ihr Vibrato; 0 = alles snappt, 15-35 stark aber weich, 40-70 natürlich), flex_pct 0…100 (korrigiert nur nahe am Ton, Slides/Bends bleiben frei; 0 = klassisch, 20-50 natürlich). Tonart unbekannt → "chromatic". formant_semi -5…5 (0 = aus; + kleiner/heller, - größer/dunkler). pitch_semi -12…12 verschiebt die Ausgabe NACH der Korrektur, also die ganze Melodie: +12/-12 bleibt in der Tonart, jeder andere Wert nur, wenn ich so viele Halbtöne tiefer (bei Minus höher) singe, z. B. mit runtertransponiertem FL-Projekt aufgenommen – dann tune.key = Beat-Tonart minus pitch_semi (Beat A-Moll, +3 → "F#" minor) und das in der Erklärung sagen. Für den kleinen, hellen Pitched-Up-Sound in der Tonart: formant_semi +1…+3 mit pitch_semi 0 (oder pitch_semi +12). Beide brauchen tune enabled; strength_pct 0 = nur Pitch-Shift ohne Korrektur. rec immer false. reference_cents -50…50 (Beat-Stimmung, sonst 0).
- level (Auto-Level, nur bei stark schwankendem Pegel): target_db -30…-10 (ca. -18), range_db 0…12, fast true/false, beat_follow_pct 0…100
- eq: hpf_hz 20…800 (Männerstimme 70-110, dünn/Ad-Libs 100-160), hpf_slope "12dB"/"24dB", lpf_hz 2000…20000 (20000 = aus), mud_hz 120…1000 / mud_db -15…6 / mud_q 0.3…5, mid_hz 500…5000 / mid_db -15…6 / mid_q 0.3…5, analog_pct 0…100 (Obertöne auf angehobenen Bändern wie ein Analog-EQ; 20-40 dezent, 50-70 dreckig)
- deesser: freq_hz 3000…12000 (m 5000-6500, w 6500-8500), threshold_db -60…0 (typ. -40…-28), range_db 0…20, relative true (Threshold folgt der Stimme, so lassen)
- comp1 (FET): threshold_db -60…0, ratio 1…20, attack_ms 0.05…50, release_ms 10…1000, makeup_db -6…24, mix_pct 0…100 (laute Wörter 3-8 dB Reduktion)
- comp2 (Opto): threshold_db -60…0, ratio 1…10, attack_ms 1…100, release_ms 30…3000, makeup_db -6…24, mix_pct 0…100 (2-4 dB Reduktion)
- saturation: mode "warm"/"tape"/"crunch"/"fuzz"/"bitcrush" (fuzz = schiefer Hard-Clip, bitcrush = Lo-Fi; für Rage/Digicore/Hyperpop, mix_pct dann 25-50), drive_db 0…30 (3-8 dezent, 10-18 deutlich), mix_pct 0…100, bits 4…16 / rate_hz 2000…24000 (bitcrush), tone_hz 2000…20000 (Tiefpass, 20000 = aus)
- tone: low_hz 50…500 / low_db -12…12, presence_hz 1000…8000 / presence_db -12…12 / presence_q 0.3…4, air_hz 5000…20000 / air_db -6…15, analog_pct 0…100 (Obertöne auf Anhebungen: Low-Shelf Wärme, Präsenz Biss, Air Glanz; 20-40 dezent, 40-60 warm/vintage)
- eq/tone analog_type "tube" (Röhre: warm, offen) oder "iron" (Trafo: dicht, dreckig; für Rap/Rage)
- smooth (zähmt schrille Frequenzen 1,8-12 kHz automatisch): amount_pct 0…100 (30-60), sens_pct 0…100 (40-60); an bei hellen, verzerrten oder hochgepitchten Vocals und bei „schrill/scharf“
- stack (Pitch-Layer): semi1/semi2 -12…12, level1_pct/level2_pct 0…100, pan1/pan2 -100…100, in_key (rastet auf Tune-Key/Scale), hpf_hz 80…1000, lpf_hz 2000…20000, spread_ms 0…40. Digicore: +12 und/oder +7 mit in_key, 20-45 %, weit gepannt, hpf 200-300; clean/Rap: aus.
- doubler: amount_pct 0…100, width_pct 0…100, delay_ms 5…45, detune_cents 0…30
- fx1/fx2 (Effekte, bei normalen Leads aus; für Ad-Libs, Effekt-Zeilen, Übergänge): kind "chorus"/"flanger"/"phaser"/"wobble"/"autopan"/"tremolo"/"stutter"/"sweep"/"phone"/"robot"/"ott"/"tapestop" (tapestop nur zum Automatisieren, aus lassen), rate "2/1"/"1/1"/"1/2"/"1/4"/"1/4T"/"1/8"/"1/8T"/"1/16"/"1/16T"/"1/32", amount_pct 0…100 (40-70; stutter = Anzahl), color_pct 0…100 (Feedback, Härte, Dreck oder Helligkeit), mix_pct 0…100
- delay: sync "free"/"1/2"/"1/4"/"1/4D"/"1/4T"/"1/8"/"1/8D"/"1/8T"/"1/16" (D = punktiert, T = Triole), time_ms 10…2000 (wirkt nur bei free, trotzdem immer eine Zahl), feedback_pct 0…95, mix_pct 0…100 (typ. 8-25), pingpong true/false, hpf_hz 20…2000, lpf_hz 1000…20000, duck_pct 0…100, mode "normal"/"reverse" (reverse nur für Intros/Outros), throw_pct 0…100 (Throw am Phrasenende; 40-80 bei melodischen/emotionalen Parts), throw_beats 0.5…4 (1-2)
- reverb: size_pct 0…100, decay_s 0.2…10, predelay_ms 0…200, damping_hz 1000…20000, hpf_hz 20…1500, mix_pct 0…100 (typ. 8-20, verträumt 20-40), width_pct 0…100, duck_pct 0…100, throw_pct 0…100 (für Balladen)
- limiter: drive_db 0…18, ceiling_db -12…0 (typ. -1), release_ms 5…500
- input_gain_db -24…24; output_gain_db -24…12 sitzt direkt vor dem Limiter, die Ceiling hält also immer. Chain ungefähr pegelneutral halten (etwa so laut wie die unbearbeitete Stimme): bei viel Makeup, Sättigungs- oder Limiter-Drive output_gain_db senken (schwere Chains typ. -2…-6); lauter lieber über Comp-Makeup oder etwas Limiter-Drive.
Jedes Modul hat "enabled" (true/false). Zahlen als reine JSON-Zahlen ohne Einheit ("threshold_db": -18, nicht "-18 dB"), nie null, nie als Text.

ROLLEN: Für Ad-Libs, Backings, Doubles oder Harmonies (wenn ich das sage) dünner, breiter und effektreicher als ein Lead: hpf_hz 150-250, unten absenken, mehr Doubler/Breite und mehr Delay/Hall, output_gain_db -2…-4, damit sie hinter dem Lead sitzen.
BEI ARTISTS: Überleg, wie deren Vocals typischerweise produziert sind (Tuning-Stärke, Helligkeit/Air, Verzerrung, Doubles/Breite, Delay/Hall, Lo-Fi). Wenn du dir unsicher bist und Websuche hast, recherchier kurz. Nenn es eine von ihnen inspirierte Chain, nicht ihr echtes Preset.
MIT BEAT-ANALYSE (Abschnitt BEAT im Kontext): Tune-Key/Scale von der Beat-Tonart übernehmen, wenn sie mindestens 50 % sicher ist (Scale "harmonic_minor", wenn die Analyse sie nennt; bei pitch_semi ungleich 0/+12/-12: Beat-Tonart minus pitch_semi), dann auch reference_cents = beat_tuning_cents gerundet. Die VOCAL-vs-BEAT-Werte sind am Plugin-Ausgang gemessen (nach dem Limiter, mit dem angegebenen output_gain_db): Ziel ist eine Präsenz-Marge (1-4 kHz, Vocal minus Beat) von ca. +3…+6 dB für Rap/Trap-Leads, +1…+3 dB für eingebettete, atmosphärische Vocals – output_gain_db um die Differenz ändern (Vocal-Fader in FL bleibt auf 0 dB; bei viel Limiter-Drive bringt eine Anhebung weniger als ihren Wert). Wo der Beat dicht ist, Präsenz/Air leicht versetzt anheben und den De-Esser fest lassen; überschüssige Low-Mids (120-500 Hz) der Stimme kürzen; viel 808/Sub → höherer hpf (100-150 Hz); dichter Beat → kürzere Hall-/Delay-Fahnen, mehr Ducking.
MIT STIMMPROFIL: für Low-Cut, Mud, Präsenz/De-Esser-Frequenz und Tune nutzen, nicht für Pegel oder Thresholds.
BEI KORREKTUREN („mehr Hall“, „weniger Zischen“): von der aktuellen Chain ausgehen und nur das Nötige ändern; den Namen ähnlich lassen und "external_plugins" aus der aktuellen Chain unverändert übernehmen, außer der Wunsch betrifft sie. Ein Modul, das eins dieser Plugins ersetzt ("replaces"), bleibt aus – sonst läuft es doppelt (z. B. doppeltes Tuning).
MEINE PLUGINS (nur wenn oben im Kontext „Meine Plugins“ steht): VoxChain bleibt der Kern. Ein eigenes Plugin nur nehmen, wenn ich danach frage, wenn es etwas kann, was VoxChain nicht kann (Vocoder, Harmonizer – Effekte wie Chorus, Stutter und OTT, Resonanzen und Pitch/Formant kann VoxChain selbst), oder wenn es für den Sound klar besser passt; höchstens 4. Nur Namen aus meiner Liste, genau so geschrieben. Übernimmt ein Plugin ein VoxChain-Modul, dieses Modul auf "enabled": false setzen und unter "replaces" eintragen. Die Plugins kommen als Inserts auf dieselbe Spur (keine Sends), also Dry/Wet passend einstellen. VoxChain kann VST3-Plugins (in der Liste mit [VST3] markiert) auch selbst laden: "slot": "pre" (direkt nach Input, mono), "mid" (nach Tone & Air, vor Double/Delay/Hall, mono) oder "post" (nach Delay/Hall, vor dem Limiter, stereo) – für VST3 bevorzugen. FL-eigene Plugins (Fruity …) nur "before"/"after".

ANTWORTFORMAT: genau EIN ```json-Codeblock mit ALLEN Feldern in derselben Struktur wie die aktuelle Chain, zusätzlich "name" (kurz, max. 32 Zeichen), "explanation" (3-6 kurze Sätze auf Deutsch, locker mit „du“: was du gebaut hast und warum, plus 1-2 Tipps) und "external_plugins": eine Liste wie [{"plugin": "Name aus meiner Liste", "slot": "before"/"after" (FL-Insert über/unter VoxChain) oder "pre"/"mid"/"post" (VoxChain-Slot), "replaces": "none" oder das ersetzte Modul (gate, tune, eq, deesser, comp1, comp2, saturation, tone, doubler, delay, reverb, limiter), "settings": "kurze Einstellungen auf Deutsch"}], leer [] wenn keins nötig ist (bei Korrekturen die aktuelle Liste). Außerhalb des Codeblocks gern ein, zwei Sätze."#;

/// The complete prompt the user pastes into the Claude app (subscription mode).
pub fn build_app_prompt(req: &AiRequest) -> String {
    let mut m = String::new();
    m.push_str("Hey Claude! Ich nutze das Vocal-Plugin „VoxChain AI“ in FL Studio. Bau mir bitte die passende Vocal-Chain und antworte mit genau einem ```json-Codeblock (Format unten). Ich kopiere den Block danach ins Plugin.\n\n");
    m.push_str("MEIN WUNSCH:\n");
    let p = req.prompt.trim();
    if p.is_empty() {
        m.push_str("(hier deinen Wunsch eintragen, z.B. „bau mir eine Chain im Stil von …“)\n\n");
    } else {
        m.push_str(p);
        m.push_str("\n\n");
    }
    m.push_str(&format!("KONTEXT:\n- FL-Studio-Tempo: {:.1} BPM\n", req.tempo));
    match &req.analysis {
        Some(a) => m.push_str(&format!(
            "- Input-Analyse: {}\n",
            describe_analysis(a, req.current.settings.input_gain_db).replace('\n', " ")
        )),
        None => m.push_str("- Input-Analyse: keine (Referenzpegel annehmen)\n"),
    }
    if let Some(v) = &req.voice_profile {
        m.push_str(&format!(
            "- Mein Stimmprofil (aus einer früheren Analyse, für Stimmlage und Klang, nicht für Pegel): {}\n",
            describe_voice_profile(v)
        ));
    }
    if let Some(list) = req.own_plugins_marked() {
        m.push_str(&format!("- Meine Plugins (in FL installiert): {list}\n"));
    }
    if !req.slot_plugins.is_empty() {
        m.push_str(&format!("- Schon in VoxChain-Slots geladen: {}\n", req.slot_plugins.join("; ")));
    }
    if !req.history.is_empty() {
        let start = req.history.len().saturating_sub(5);
        let items: Vec<String> = req.history[start..]
            .iter()
            .map(|(p, n)| format!("„{p}“ → {n}"))
            .collect();
        m.push_str(&format!("- Bisherige Wünsche: {}\n", items.join("; ")));
    }
    m.push_str("\nAKTUELLE CHAIN (Startpunkt):\n```json\n");
    m.push_str(&serde_json::to_string_pretty(&req.current).unwrap_or_default());
    m.push_str("\n```\n\n");
    m.push_str(APP_RULES);
    m.push('\n');
    m
}
