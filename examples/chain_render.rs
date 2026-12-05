//! Offline render of the whole VoxDsp chain for listening tests.
//!   cargo run --release --example chain_render -- in.f32 out.f32 <sr> chain.json
//! `in.f32` is raw little-endian f32 mono; `out.f32` is interleaved stereo with the latency
//! removed. `chain.json` is a chain (preset/AI answer format).

use std::io::{Read, Write};
use voxchain::dsp::VoxDsp;
use voxchain::model::ChainSpec;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 {
        eprintln!("usage: chain_render in.f32 out.f32 sr chain.json");
        std::process::exit(2);
    }
    let sr: f32 = a[3].parse().unwrap();
    let spec: ChainSpec = serde_json::from_str(&std::fs::read_to_string(&a[4]).unwrap()).unwrap();
    let s = spec.sanitized().settings;
    let mut bytes = Vec::new();
    std::fs::File::open(&a[1]).unwrap().read_to_end(&mut bytes).unwrap();
    let x: Vec<f32> = bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let mut dsp = VoxDsp::new(sr);
    dsp.set(&s, 120.0);
    // settle the tune switch (it fades in over a few ms) before the audio starts
    for _ in 0..(sr as usize / 10) {
        dsp.process(0.0, 0.0, (0.0, 0.0));
        dsp.set(&s, 120.0);
    }
    let lat = dsp.latency();
    let mut out = Vec::with_capacity((x.len() + lat) * 2);
    for (i, &v) in x.iter().chain(std::iter::repeat_n(&0.0, lat + (sr as usize * 2))).enumerate() {
        let (l, r) = dsp.process(v, v, (0.0, 0.0));
        out.push(l);
        out.push(r);
        if i % 64 == 0 {
            dsp.set(&s, 120.0);
        }
    }
    let out = &out[lat * 2..];
    let mut f = std::fs::File::create(&a[2]).unwrap();
    for v in out {
        f.write_all(&v.to_le_bytes()).unwrap();
    }
    eprintln!("rendered {} frames, latency {}", out.len() / 2, lat);
}
