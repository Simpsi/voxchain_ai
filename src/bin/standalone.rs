//! Standalone build (used for GUI testing): `cargo run --features standalone --bin voxchain_standalone`
use nice_plug::prelude::*;
use voxchain::VoxChain;

fn main() {
    nice_export_standalone::<VoxChain>();
}
