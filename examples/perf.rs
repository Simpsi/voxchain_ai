//! Performance and real-time-safety report for the audio path.
//!   cargo run --release --example perf [-- --vst3 /path/Plugin.vst3]
//!
//! Measures ns per sample per module, worst-case 64-sample block times (deadline at 48 kHz:
//! 1333 µs), the beat-analysis spikes, parameter read cost and heap allocations on the audio path.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use voxchain::dsp::VoxDsp;
use voxchain::model::{SatType, Scale, Settings};

struct Counting;
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static TRACK: AtomicBool = AtomicBool::new(false);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if TRACK.load(Ordering::Relaxed) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if TRACK.load(Ordering::Relaxed) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.realloc(p, l, n)
    }
}

#[global_allocator]
static A: Counting = Counting;

const BLOCK: usize = 64;

/// Voice-like test signal: glottal pulse train with vibrato, phrases with pauses, a little noise.
struct Voice {
    t: u64,
    sr: f32,
    phase: f32,
    rng: u32,
}

impl Voice {
    fn new(sr: f32) -> Self {
        Voice { t: 0, sr, phase: 0.0, rng: 1 }
    }
    fn next(&mut self) -> f32 {
        let t = self.t as f32 / self.sr;
        self.t += 1;
        let f = 196.0 * (1.0 + 0.01 * (t * 5.5 * std::f32::consts::TAU).sin()) * if (t as u32 / 2) % 2 == 0 { 1.0 } else { 1.26 };
        self.phase = (self.phase + f / self.sr).fract();
        let pulse = (-(self.phase * 30.0)).exp() - 0.12;
        self.rng = self.rng.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = (self.rng >> 9) as f32 / (1 << 23) as f32 - 0.5;
        let phrase = if (t % 3.0) < 2.4 { 1.0 } else { 0.0 };
        0.3 * phrase * pulse + 0.003 * noise
    }
}

/// Beat-like test signal: kick (decaying 50 Hz sine) on quarters plus hats (noise bursts).
struct Beat {
    t: u64,
    sr: f32,
    rng: u32,
}

impl Beat {
    fn next(&mut self) -> f32 {
        let t = self.t as f32 / self.sr;
        self.t += 1;
        let q = (t * 2.333).fract(); // ~140 BPM quarters
        let kick = (std::f32::consts::TAU * 50.0 * q / 2.333).sin() * (-q * 8.0).exp();
        let e = (t * 4.666).fract();
        self.rng = self.rng.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = (self.rng >> 9) as f32 / (1 << 23) as f32 - 0.5;
        0.5 * kick + 0.1 * noise * (-e * 40.0).exp()
    }
}

struct Stats {
    ns_per_sample: f64,
    max_block_us: f64,
    p999_block_us: f64,
    allocs: usize,
}

/// The next block of voice (left, right) and beat.
fn material(voice: &mut Voice, beat: &mut Beat) -> ([f32; BLOCK], [f32; BLOCK], [(f32, f32); BLOCK]) {
    let x = std::array::from_fn(|_| voice.next());
    let b = std::array::from_fn(|_| {
        let b = beat.next();
        (b, b)
    });
    (x, x, b)
}

fn run(sr: f32, s: &Settings, secs: f32, analysis: bool) -> Stats {
    let mut dsp = VoxDsp::new(sr);
    dsp.set(s, 140.0);
    let mut voice = Voice::new(sr);
    let mut beat = Beat { t: 0, sr, rng: 7 };
    // warm-up (fills delay lines, settles smoothers and the tune switch)
    for _ in 0..(sr as usize / BLOCK) {
        dsp.set(s, 140.0);
        let (mut l, mut r, b) = material(&mut voice, &mut beat);
        dsp.process_block(&mut l, &mut r, &b);
    }
    if analysis {
        dsp.analysis_start(0.0, 0.0);
    }
    let blocks = (sr * secs) as usize / BLOCK;
    let mut times = Vec::with_capacity(blocks);
    let mut acc = 0.0f32;
    ALLOCS.store(0, Ordering::Relaxed);
    TRACK.store(true, Ordering::Relaxed);
    for _ in 0..blocks {
        // (the test signal is made outside of the measured time)
        let (mut l, mut r, b) = material(&mut voice, &mut beat);
        let t0 = Instant::now();
        dsp.set(s, 140.0);
        dsp.process_block(&mut l, &mut r, &b);
        dsp.update_meters();
        times.push(t0.elapsed().as_nanos() as f64 / 1000.0);
        acc += l[0] + r[BLOCK - 1];
    }
    let total = times.iter().sum::<f64>() * 1000.0;
    TRACK.store(false, Ordering::Relaxed);
    let allocs = ALLOCS.load(Ordering::Relaxed);
    std::hint::black_box(acc);
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    Stats {
        ns_per_sample: total / (blocks * BLOCK) as f64,
        max_block_us: *times.last().unwrap_or(&0.0),
        p999_block_us: times[(times.len() as f64 * 0.999) as usize % times.len()],
        allocs,
    }
}

fn base() -> Settings {
    let mut s = Settings::default();
    s.eq.enabled = false;
    s.limiter.enabled = false;
    s
}

fn all_on() -> Settings {
    let mut s = Settings::default();
    s.fx1 = voxchain::model::FxType::Chorus.start();
    s.fx2 = voxchain::model::FxType::Ott.start();
    s.gate.enabled = true;
    s.tune.enabled = true;
    s.tune.scale = Scale::Minor;
    s.tune.retune_ms = 0.0;
    s.eq.enabled = true;
    s.deesser.enabled = true;
    s.comp1.enabled = true;
    s.comp2.enabled = true;
    s.saturation.enabled = true;
    s.tone.enabled = true;
    s.tone.presence_db = 3.0;
    s.tone.air_db = 4.0;
    s.tone.analog_pct = 40.0;
    s.tune.humanize_pct = 30.0;
    s.tune.flex_pct = 20.0;
    s.doubler.enabled = true;
    s.delay.enabled = true;
    s.reverb.enabled = true;
    s.limiter.enabled = true;
    s
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let vst3 = args.iter().position(|a| a == "--vst3").and_then(|i| args.get(i + 1)).cloned();
    let secs = 6.0;

    println!("VoxChain performance report ({} s per case, {BLOCK}-sample blocks)\n", secs);
    for sr in [48000.0f32, 96000.0] {
        let deadline = BLOCK as f64 / sr as f64 * 1e6;
        println!("== {} kHz (block deadline {:.0} µs) ==", sr / 1000.0, deadline);
        println!("{:<22} {:>9} {:>10} {:>10} {:>9} {:>7}", "case", "ns/smp", "p99.9 µs", "max µs", "% core", "allocs");
        let b = run(sr, &base(), secs, false);
        let mut cases: Vec<(&str, Settings)> = Vec::new();
        let mut s = base();
        s.gate.enabled = true;
        cases.push(("gate", s));
        let mut s = base();
        s.tune.enabled = true;
        s.tune.retune_ms = 0.0;
        cases.push(("tune", s));
        let mut s = base();
        s.tune.enabled = true;
        s.tune.retune_ms = 0.0;
        s.tune.pitch_semi = 4.0;
        s.tune.formant_semi = 2.0;
        cases.push(("tune +pitch/formant", s));
        let mut s = base();
        s.eq.enabled = true;
        cases.push(("eq", s));
        let mut s = base();
        s.eq.enabled = true;
        s.eq.mud_db = 2.0;
        s.eq.mid_db = 3.0;
        s.eq.analog_pct = 50.0;
        cases.push(("eq +analog", s));
        let mut s = base();
        s.deesser.enabled = true;
        cases.push(("de-esser", s));
        let mut s = base();
        s.comp1.enabled = true;
        cases.push(("comp1 fet", s));
        let mut s = base();
        s.comp2.enabled = true;
        cases.push(("comp2 opto", s));
        let mut s = base();
        s.tune.enabled = true;
        s.tune.retune_ms = 0.0;
        s.tune.rec = true;
        cases.push(("tune REC", s));
        // the stack takes its pitch from Tune: compare with "tune"
        let mut s = base();
        s.tune.enabled = true;
        s.tune.retune_ms = 0.0;
        s.stack.enabled = true;
        s.stack.level1_pct = 60.0;
        s.stack.level2_pct = 60.0;
        cases.push(("tune+stack 2 layers", s));
        let mut s = base();
        s.smooth.enabled = true;
        cases.push(("smooth", s));
        for &kind in voxchain::model::FxType::ALL {
            let mut s = Settings::default();
            s.fx1 = kind.start();
            cases.push((kind.as_str(), s));
        }
        let mut s = base();
        s.level.enabled = true;
        s.level.beat_follow_pct = 50.0;
        cases.push(("auto-level", s));
        for (name, m) in [
            ("sat warm", SatType::Warm),
            ("sat tape", SatType::Tape),
            ("sat crunch", SatType::Crunch),
            ("sat fuzz", SatType::Fuzz),
            ("sat bitcrush", SatType::Bitcrush),
        ] {
            let mut s = base();
            s.saturation.enabled = true;
            s.saturation.mode = m;
            cases.push((name, s));
        }
        let mut s = base();
        s.tone.enabled = true;
        cases.push(("tone", s));
        let mut s = base();
        s.tone.enabled = true;
        s.tone.low_db = 2.0;
        s.tone.presence_db = 3.0;
        s.tone.air_db = 4.0;
        s.tone.analog_pct = 50.0;
        cases.push(("tone +analog", s));
        let mut s = base();
        s.doubler.enabled = true;
        cases.push(("doubler", s));
        let mut s = base();
        s.delay.enabled = true;
        cases.push(("delay", s));
        let mut s = base();
        s.reverb.enabled = true;
        cases.push(("reverb", s));
        let mut s = base();
        s.limiter.enabled = true;
        cases.push(("limiter", s));
        let show = |name: &str, st: &Stats, sub: f64| {
            println!(
                "{:<22} {:>9.1} {:>10.1} {:>10.1} {:>8.2}% {:>7}",
                name,
                st.ns_per_sample - sub,
                st.p999_block_us,
                st.max_block_us,
                st.ns_per_sample * sr as f64 / 1e7,
                st.allocs
            );
        };
        show("(all off)", &b, 0.0);
        for (name, s) in &cases {
            let st = run(sr, s, secs, false);
            show(&format!("+ {name}"), &st, b.ns_per_sample);
        }
        let full = run(sr, &all_on(), secs, false);
        show("ALL ON", &full, 0.0);
        let an = run(sr, &all_on(), secs, true);
        show("ALL ON + analysis", &an, 0.0);
        println!();
    }

    // parameter read cost (done once per 64 samples in process())
    let params = voxchain::params::VoxParams::default();
    let n = 200_000;
    let t0 = Instant::now();
    let mut sink = 0.0f32;
    TRACK.store(true, Ordering::Relaxed);
    ALLOCS.store(0, Ordering::Relaxed);
    for _ in 0..n {
        let s = params.settings();
        sink += s.output_gain_db;
    }
    TRACK.store(false, Ordering::Relaxed);
    std::hint::black_box(sink);
    println!(
        "params.settings(): {:.0} ns per call ({:.1} ns per sample at 64-sample blocks), allocs {}",
        t0.elapsed().as_nanos() as f64 / n as f64,
        t0.elapsed().as_nanos() as f64 / n as f64 / 64.0,
        ALLOCS.load(Ordering::Relaxed)
    );
    let mut dsp = VoxDsp::new(48000.0);
    let s = all_on();
    let t0 = Instant::now();
    TRACK.store(true, Ordering::Relaxed);
    ALLOCS.store(0, Ordering::Relaxed);
    for _ in 0..n {
        dsp.set(&s, 140.0);
    }
    TRACK.store(false, Ordering::Relaxed);
    println!(
        "dsp.set():         {:.0} ns per call, allocs {}",
        t0.elapsed().as_nanos() as f64 / n as f64,
        ALLOCS.load(Ordering::Relaxed)
    );
    TRACK.store(true, Ordering::Relaxed);
    ALLOCS.store(0, Ordering::Relaxed);
    dsp.analysis_start(0.0, 0.0);
    let a_start = ALLOCS.load(Ordering::Relaxed);
    TRACK.store(false, Ordering::Relaxed);
    println!("analysis_start():  allocs {a_start}");

    // end of an analysis on the audio thread: 5 s of voice and beat with the analysis running
    // (as process() does it: analysis_tick() once per block), then analysis_stop(), which is what
    // the "Stop" button or the automatic end after 30 s triggers (key, statistics, beat and fit
    // results are computed right there, inside one audio block)
    {
        let sr = 48000.0;
        let s = all_on();
        let mut dsp = VoxDsp::new(sr);
        dsp.set(&s, 140.0);
        let mut voice = Voice::new(sr);
        let mut beat = Beat { t: 0, sr, rng: 7 };
        TRACK.store(true, Ordering::Relaxed);
        ALLOCS.store(0, Ordering::Relaxed);
        dsp.analysis_start(0.0, 0.0);
        let mut worst_block = 0.0f64;
        for _ in 0..(5.0 * sr) as usize / BLOCK {
            let (mut l, mut r, b) = material(&mut voice, &mut beat);
            let t0 = Instant::now();
            dsp.set(&s, 140.0);
            dsp.process_block(&mut l, &mut r, &b);
            dsp.update_meters();
            dsp.analysis_tick();
            worst_block = worst_block.max(t0.elapsed().as_secs_f64() * 1e6);
        }
        let running = ALLOCS.load(Ordering::Relaxed);
        ALLOCS.store(0, Ordering::Relaxed);
        let t0 = Instant::now();
        dsp.analysis_stop();
        let stop_us = t0.elapsed().as_secs_f64() * 1e6;
        let at_stop = ALLOCS.load(Ordering::Relaxed);
        TRACK.store(false, Ordering::Relaxed);
        assert!(!dsp.analysis_active(), "analysis should have stopped");
        println!(
            "analysis start->stop: 5 s running: allocs {running}, slowest block {worst_block:.0} µs · analysis_stop(): {stop_us:.0} µs, allocs {at_stop}"
        );
    }

    // live spectrum: what the audio thread pays per block while the editor is open
    let scope = voxchain::spectrum::Scope::default();
    let v = [0.25f32; 64];
    let blocks = 2_000_000;
    TRACK.store(true, Ordering::Relaxed);
    ALLOCS.store(0, Ordering::Relaxed);
    let t0 = Instant::now();
    for _ in 0..blocks {
        scope.push(std::hint::black_box(&v), std::hint::black_box(&v));
    }
    let el = t0.elapsed();
    TRACK.store(false, Ordering::Relaxed);
    println!(
        "scope.push():      {:.2} ns per sample, allocs {}",
        el.as_nanos() as f64 / (blocks * 64) as f64,
        ALLOCS.load(Ordering::Relaxed)
    );
    // and what the GUI pays per frame (two 4096-point FFTs + smoothing)
    let mut view = voxchain::spectrum::SpectrumView::default();
    let frames = 2000;
    let t0 = Instant::now();
    for _ in 0..frames {
        scope.push(&v, &v);
        view.update(&scope, 48000.0);
    }
    println!("spectrum update:   {:.0} µs per GUI frame", t0.elapsed().as_secs_f64() * 1e6 / frames as f64);

    // hosted plugin in a slot: cost per block size
    if let Some(path) = vst3 {
        use std::sync::Arc;
        use voxchain::host::plugin::{Instance, Processor, Transport};
        let inst = Arc::new(Instance::create(std::path::Path::new(&path), None, None).expect("load"));
        println!("\nhosted plugin: {}", inst.name);
        for blk in [64usize, 256, 1024] {
            inst.activate(48000.0, blk).unwrap();
            let mut p = Processor::new(inst.clone(), blk);
            let t = Transport { sample_rate: 48000.0, tempo: 140.0, playing: true, ..Default::default() };
            let mut l = vec![0.0f32; blk];
            let mut r = vec![0.0f32; blk];
            let mut v = Voice::new(48000.0);
            let total = 48000 * 4;
            for _ in 0..(48000 / blk) {
                p.process(&mut l, &mut r, &t, 0);
            }
            ALLOCS.store(0, Ordering::Relaxed);
            TRACK.store(true, Ordering::Relaxed);
            let t0 = Instant::now();
            let mut max = 0.0f64;
            for _ in 0..(total / blk) {
                for k in 0..blk {
                    let x = v.next();
                    l[k] = x;
                    r[k] = x;
                }
                let tb = Instant::now();
                p.process(&mut l, &mut r, &t, 0);
                max = max.max(tb.elapsed().as_nanos() as f64 / 1000.0);
            }
            let ns = t0.elapsed().as_nanos() as f64 / total as f64;
            TRACK.store(false, Ordering::Relaxed);
            println!(
                "  block {:>4}: {:>6.1} ns/sample incl. signal gen, max call {:>7.1} µs, allocs {}",
                blk,
                ns,
                max,
                ALLOCS.load(Ordering::Relaxed)
            );
            drop(p);
        }
    }
}
