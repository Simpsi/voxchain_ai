//! Windows smoke test for the slot host (run under Wine or Windows):
//!   win_host.exe "C:\path\Some.vst3" [seconds]
//! Loads the plugin, plays a sine through it, opens its editor window, pumps messages,
//! resizes nothing, closes the window and releases everything.

#[cfg(windows)]
fn main() {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use voxchain::host::editor_win::EditorWindow;
    use voxchain::host::plugin::{Instance, Processor, Transport};
    use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE};

    let path = std::env::args().nth(1).expect("usage: win_host <plugin.vst3> [seconds]");
    let secs: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(5);

    let inst = Arc::new(Instance::create(Path::new(&path), None, None).expect("create"));
    println!("hosted: {} by {} | in {:?} out {:?}", inst.name, inst.vendor, inst.in_buses, inst.out_buses);
    inst.activate(48000.0, 64).expect("activate");
    let mut p = Processor::new(inst.clone(), 64);
    let t = Transport { sample_rate: 48000.0, tempo: 120.0, playing: true, pos_samples: Some(0), ..Default::default() };
    let mut phase = 0.0f64;
    let block = |p: &mut Processor, phase: &mut f64| -> f64 {
        let mut l = [0.0f32; 64];
        let mut r = [0.0f32; 64];
        for k in 0..64 {
            let v = 0.25 * (2.0 * std::f64::consts::PI * 440.0 * *phase / 48000.0).sin() as f32;
            *phase += 1.0;
            l[k] = v;
            r[k] = v;
        }
        p.process(&mut l, &mut r, &t, 0);
        l.iter().map(|v| (v * v) as f64).sum()
    };
    let mut sum = 0.0;
    for _ in 0..750 {
        sum += block(&mut p, &mut phase);
    }
    println!("audio rms after 1 s: {:.4} (input 0.1768), latency {}", (sum / (750.0 * 64.0)).sqrt(), inst.latency());

    let ed = EditorWindow::open(inst.clone(), "VoxChain Slot Test").expect("editor");
    println!("editor opened");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        block(&mut p, &mut phase); // keep audio running like a host would
        std::thread::sleep(Duration::from_millis(5));
    }
    println!("editor still open: {}", ed.is_open());
    drop(ed);
    println!("editor closed");
    let (c, k) = inst.get_state();
    println!("state bytes: {} / {}", c.len(), k.len());
    drop(p);
    drop(inst);
    println!("done");
}

#[cfg(not(windows))]
fn main() {
    eprintln!("win_host only runs on Windows");
}
