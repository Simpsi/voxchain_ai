//! Offline render of the Tune module for listening tests and measurements.
//!   cargo run --release --example tune_render -- in.f32 out.f32 <sr> <key 0-11> <scale 0-5> <retune ms> <amount %>
//!       [humanize %] [flex %] [pitch st] [formant st] [rec 0/1] [reference cents]
//! Files are raw little-endian f32 mono. The output is aligned to the input (latency removed).

use std::io::{Read, Write};
use voxchain::dsp::tune::Tuner;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 8 {
        eprintln!("usage: tune_render in.f32 out.f32 sr key scale retune_ms amount_pct [humanize flex pitch formant rec reference]");
        std::process::exit(2);
    }
    let num = |i: usize, d: f32| a.get(i).and_then(|s| s.parse::<f32>().ok()).unwrap_or(d);
    let sr = num(3, 44100.0);
    let mut bytes = Vec::new();
    std::fs::File::open(&a[1]).unwrap().read_to_end(&mut bytes).unwrap();
    let x: Vec<f32> = bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();

    let mut t = Tuner::new(sr);
    t.set_params(num(4, 0.0) as usize, num(5, 0.0) as usize, num(6, 20.0), num(7, 100.0) / 100.0);
    t.set_humanize(num(8, 0.0) / 100.0, num(9, 0.0) / 100.0);
    t.set_shift(num(10, 0.0), num(11, 0.0));
    t.set_live(num(12, 0.0) != 0.0);
    t.set_reference(num(13, 0.0));
    let lat = t.latency();
    let mut y = Vec::with_capacity(x.len() + lat);
    for &v in x.iter().chain(std::iter::repeat_n(&0.0, lat)) {
        y.push(t.process(v));
    }
    let y = &y[lat..];
    let mut f = std::fs::File::create(&a[2]).unwrap();
    for v in y {
        f.write_all(&v.to_le_bytes()).unwrap();
    }
    eprintln!("rendered {} samples, latency {} ({:.1} ms)", y.len(), lat, lat as f32 / sr * 1000.0);
}
