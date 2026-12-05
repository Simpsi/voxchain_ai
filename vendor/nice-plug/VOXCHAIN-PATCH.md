# nice-plug 0.4.2, patched for VoxChain

Copy of [nice-plug 0.4.2](https://crates.io/crates/nice-plug) (ISC, see `LICENSE`),
used through `[patch.crates-io]` in VoxChain's `Cargo.toml`. Changes, all in
`src/wrapper/vst3/wrapper.rs` and `src/lib.rs`, marked with `VoxChain patch`:

- The VST3 wrapper checked the index of an auxiliary input bus against the number of
  *output* busses (with `>`). A host that passes the main input alone then had the
  memory behind its input bus array read as the sidechain. Now `>= numInputs`.
  Auxiliary outputs: `>=` instead of `>`.
- `setBusArrangements` compared the auxiliary input's channel count with the wrong
  bus (index 0 instead of 1). Auxiliary inputs now accept any channel count; the
  buffer management already copies what the host passes and fills the rest with silence.
- `VST3_SIDECHAIN_PROBE` records what the host passed for the first auxiliary input
  (left out / no buffers / channel count), so VoxChain can tell the user whether FL
  Studio delivers the sidechain at all.

Drop this folder and the `[patch.crates-io]` entry once upstream has the fix.
