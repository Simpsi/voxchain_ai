//! Hosts a real VST3 plugin (VoxChain's own Linux build) through the slot code.
//!
//! The tests need a VoxChain bundle and are skipped (ignored) without one. Build it with the
//! test hooks (the sidechain test needs them), then run the ignored tests:
//!
//!   cargo build --release --lib --features test-hooks
//!   mkdir -p /tmp/vc/VoxChain.vst3/Contents/x86_64-linux
//!   cp target/release/libvoxchain.so /tmp/vc/VoxChain.vst3/Contents/x86_64-linux/VoxChain.so
//!   VOXCHAIN_TEST_VST3=/tmp/vc/VoxChain.vst3 cargo test --release --test hosting -- --ignored --nocapture

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use vst3::Steinberg::Vst::*;
use voxchain::host::com::read_wstr;
use voxchain::host::plugin::{Instance, Processor, Transport};
use voxchain::host::{HostSlots, SlotPos};

const NEEDS_BUNDLE: &str = "VOXCHAIN_TEST_VST3 must point to a VoxChain .vst3 bundle (see the top of tests/hosting.rs)";

/// Test hook the plugin reads when its object is created (only in builds with `--features
/// test-hooks`): the sidechain is mixed into the output.
const BEAT_THRU: &str = "VOXCHAIN_TEST_BEAT_THRU";

fn bundle() -> PathBuf {
    PathBuf::from(std::env::var_os("VOXCHAIN_TEST_VST3").expect(NEEDS_BUNDLE))
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

fn transport(sr: f64) -> Transport {
    Transport { sample_rate: sr, tempo: 120.0, playing: true, pos_samples: Some(0), ..Default::default() }
}

/// Runs `secs` of a 440 Hz sine (-12 dBFS peak) at `sr` through `p`, returns the output (left).
fn run_at(p: &mut Processor, sr: f64, secs: f64, phase: &mut f64) -> Vec<f32> {
    let n = (sr * secs) as usize;
    let mut out = Vec::with_capacity(n);
    let t = transport(sr);
    let mut pos = 0;
    while pos < n {
        let len = 64.min(n - pos);
        let mut l = [0.0f32; 64];
        let mut r = [0.0f32; 64];
        for k in 0..len {
            let v = 0.25 * (2.0 * std::f64::consts::PI * 440.0 * *phase / sr).sin() as f32;
            *phase += 1.0;
            l[k] = v;
            r[k] = v;
        }
        p.process(&mut l[..len], &mut r[..len], &t, pos);
        out.extend_from_slice(&l[..len]);
        pos += len;
    }
    out
}

/// [`run_at`] at 48 kHz.
fn run(p: &mut Processor, secs: f32, phase: &mut f64) -> Vec<f32> {
    run_at(p, 48000.0, secs as f64, phase)
}

fn find_param(inst: &Instance, title: &str) -> Option<u32> {
    let c = inst.controller.as_ref()?;
    unsafe {
        for i in 0..c.getParameterCount() {
            let mut info: ParameterInfo = std::mem::zeroed();
            if c.getParameterInfo(i, &mut info) == vst3::Steinberg::kResultOk && read_wstr(&info.title) == title {
                return Some(info.id);
            }
        }
    }
    None
}

#[test]
#[ignore = "needs VOXCHAIN_TEST_VST3"]
fn host_a_real_vst3() {
    let path = bundle();

    // ---- instance, buses, processing
    let inst = Arc::new(Instance::create(&path, None, None).expect("create"));
    eprintln!("hosted: {} by {} · in {:?} out {:?}", inst.name, inst.vendor, inst.in_buses, inst.out_buses);
    assert_eq!(inst.out_buses[0], 2);
    inst.activate(48000.0, 64).expect("activate");
    let mut p = Processor::new(inst.clone(), 64);
    let mut phase = 0.0;
    let warm = run(&mut p, 0.5, &mut phase);
    let base = rms(&warm[12000..]);
    eprintln!("default chain rms {base:.4} (input 0.1768), latency {}", inst.latency());
    assert!(base > 0.08 && base < 0.3, "signal should pass the default chain");

    // ---- a parameter change from the "editor" reaches the processor
    let id = find_param(&inst, "Output Gain").expect("Output Gain param");
    let norm = unsafe { inst.controller.as_ref().unwrap().plainParamToNormalized(id, -12.0) };
    inst.edits.push(id, norm);
    let after = run(&mut p, 0.5, &mut phase);
    let quiet = rms(&after[12000..]);
    let drop_db = 20.0 * (quiet / base).log10();
    eprintln!("after -12 dB output gain: rms {quiet:.4} ({drop_db:.1} dB)");
    assert!((drop_db + 12.0).abs() < 1.5, "expected about -12 dB, got {drop_db:.1}");

    // ---- state round trip into a second instance
    let (comp, ctrl) = inst.get_state();
    assert!(!comp.is_empty(), "processor state");
    let second = Arc::new(Instance::create(&path, Some(inst.cid), None).expect("second"));
    second.set_state(&comp, &ctrl);
    let id2 = find_param(&second, "Output Gain").unwrap();
    let v2 = unsafe { second.controller.as_ref().unwrap().getParamNormalized(id2) };
    eprintln!("restored normalized output gain {v2:.4} (want {norm:.4})");
    assert!((v2 - norm).abs() < 1e-3);
    second.activate(48000.0, 64).unwrap();
    let mut p2 = Processor::new(second.clone(), 64);
    let mut ph2 = 0.0;
    let o2 = run(&mut p2, 0.5, &mut ph2);
    assert!((20.0 * (rms(&o2[12000..]) / base).log10() + 12.0).abs() < 1.5, "restored instance plays quieter too");
    drop(p2);
    drop(second);
    drop(p);
    drop(inst);

    // ---- the slot manager: load, process at a position, snapshot, restore
    let slots = HostSlots::default();
    slots.configure(48000.0);
    let name = slots.load(2, &path, None, SlotPos::Post).expect("slot load");
    assert!(slots.active_at(SlotPos::Post) && !slots.active_at(SlotPos::Pre));
    let t = transport(48000.0);
    let mut l = vec![0.1f32; 64];
    let mut r = vec![0.1f32; 64];
    for _ in 0..50 {
        l.iter_mut().for_each(|v| *v = 0.1);
        r.iter_mut().for_each(|v| *v = 0.1);
        slots.process(SlotPos::Post, &mut l, &mut r, &t, 0);
    }
    let v = slots.view(2);
    eprintln!("slot 3: {name} · latency {} · editor {}", v.latency, v.has_editor);
    assert!(v.loaded && v.pos == SlotPos::Post);
    slots.set_bypass(2, true);
    assert!(!slots.active_at(SlotPos::Post));
    let snap = slots.snapshot();
    assert_eq!(snap[2].name, name);
    assert!(!snap[2].comp_state.is_empty());
    let other = HostSlots::default();
    other.configure(48000.0);
    other.restore(snap.clone());
    let v = other.view(2);
    assert!(v.loaded && v.bypass && v.pos == SlotPos::Post, "restored slot");
    assert!(other.view(0).error.is_none() && !other.view(0).used);
    // restoring the same project again only re-applies state
    other.restore(snap);
    assert!(other.view(2).loaded);
    slots.unload(2);
    assert!(!slots.view(2).used);
}

/// The beat on VoxChain's sidechain bus reaches the plugin through the VST3 interface, and a host
/// that passes the main input alone gets no beat (and no read past its bus array).
#[test]
#[ignore = "needs VOXCHAIN_TEST_VST3"]
fn sidechain_reaches_voxchain() {
    // The plugin reads the hook variable when its object is created. Setting it here with
    // set_var would race with the other tests, which load plugins (and read the environment) in
    // parallel threads, so the check runs in a child process that has the variable from the start.
    if std::env::var_os(BEAT_THRU).is_some() {
        sidechain_check();
        return;
    }
    let exe = std::env::current_exe().expect("path of the test binary");
    let out = std::process::Command::new(exe)
        .args(["sidechain_reaches_voxchain", "--exact", "--include-ignored", "--nocapture", "--test-threads=1"])
        .env(BEAT_THRU, "1")
        .output()
        .expect("start the test binary again");
    let stdout = String::from_utf8_lossy(&out.stdout);
    eprint!("{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "sidechain check failed (child process):\n{stdout}");
    assert!(stdout.contains("1 passed"), "the child process did not run the sidechain check:\n{stdout}");
}

fn sidechain_check() {
    let path = bundle();
    let inst = Arc::new(Instance::create(&path, None, None).expect("create"));
    eprintln!("buses: in {:?} out {:?}", inst.in_buses, inst.out_buses);
    assert_eq!(inst.in_buses, vec![2, 2], "vocal + beat sidechain");
    inst.activate(48000.0, 64).expect("activate");
    let mut p = Processor::new(inst.clone(), 64);
    let t = transport(48000.0);

    // silent vocal, 100 Hz beat at -12 dBFS peak on the sidechain
    let run_beat = |p: &mut Processor, blocks: usize| -> f32 {
        let mut out = Vec::new();
        for b in 0..blocks {
            let beat: Vec<f32> =
                (0..64).map(|k| 0.25 * (2.0 * std::f32::consts::PI * 100.0 * (b * 64 + k) as f32 / 48000.0).sin()).collect();
            p.set_sidechain(&beat, &beat);
            let mut l = [0.0f32; 64];
            let mut r = [0.0f32; 64];
            p.process(&mut l, &mut r, &t, 0);
            out.extend_from_slice(&l);
        }
        rms(&out[out.len() / 2..])
    };
    let with_beat = run_beat(&mut p, 400);
    eprintln!("sidechain passed: output rms {with_beat:.4} (beat rms 0.1768)");
    assert!(
        with_beat > 0.1,
        "the beat should arrive in VoxChain (was the bundle built with --features test-hooks?)"
    );

    p.set_main_input_only(true);
    let without = run_beat(&mut p, 400);
    eprintln!("main input only: output rms {without:.5}");
    assert!(without < 0.01, "no sidechain bus, no beat");
}

/// A host that changes the sample rate deactivates the plugin, calls setupProcessing with the new
/// rate and activates it again; VoxChain must rebuild its DSP for the new rate.
#[test]
#[ignore = "needs VOXCHAIN_TEST_VST3"]
fn reactivate_at_96k() {
    let inst = Arc::new(Instance::create(&bundle(), None, None).expect("create"));
    inst.activate(48000.0, 64).expect("activate at 48 kHz");
    let mut p = Processor::new(inst.clone(), 64);
    let mut phase = 0.0;
    let at48 = rms(&run_at(&mut p, 48000.0, 0.5, &mut phase)[12000..]);
    let lat48 = inst.latency();

    inst.activate(96000.0, 64).expect("activate again at 96 kHz");
    assert!(inst.is_active());
    let mut phase = 0.0;
    let at96 = rms(&run_at(&mut p, 96000.0, 0.5, &mut phase)[24000..]);
    let lat96 = inst.latency();
    eprintln!("48 kHz: rms {at48:.4}, latency {lat48} · 96 kHz: rms {at96:.4}, latency {lat96}");
    assert!(at96 > 0.08 && at96 < 0.3, "signal should pass after re-activation, rms {at96:.4}");
    assert!((20.0 * (at96 / at48).log10()).abs() < 1.0, "same level at 96 kHz");
    // the latency is a time (limiter look-ahead), so it doubles in samples
    assert!(lat96.abs_diff(2 * lat48) <= 2, "latency {lat48} at 48 kHz, {lat96} at 96 kHz");
}

/// Switching Tune on (a parameter change from the host) adds Tune's look-ahead of about 46 ms to
/// the reported latency, and the host is told through restartComponent(kLatencyChanged).
#[test]
#[ignore = "needs VOXCHAIN_TEST_VST3"]
fn tune_on_raises_latency() {
    let sr = 48000.0;
    let inst = Arc::new(Instance::create(&bundle(), None, None).expect("create"));
    inst.activate(sr, 64).expect("activate");
    let mut p = Processor::new(inst.clone(), 64);
    let mut phase = 0.0;
    run_at(&mut p, sr, 0.2, &mut phase);
    let off = inst.latency();

    let id = find_param(&inst, "Tune On").expect("Tune On param");
    inst.edits.push(id, 1.0);
    // the host hears of a new latency only after it held for 0.2 s (LatencyGate)
    run_at(&mut p, sr, 0.5, &mut phase);
    let on = inst.latency();
    let added = on as f64 - off as f64;
    eprintln!("latency tune off {off}, tune on {on} (+{added}, expected about {:.0})", 0.046 * sr);
    assert!((added - 0.046 * sr).abs() < 0.005 * sr, "tune should add about 46 ms, added {added} samples");
    assert_eq!(p.latency.load(Ordering::Relaxed), on, "the host should have been told about the new latency");
}
