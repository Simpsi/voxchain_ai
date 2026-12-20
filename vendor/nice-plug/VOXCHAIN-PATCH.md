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

- `vst3_sidechain_probe()`: the same value per process call (thread-local, set right before
  `Plugin::process`), because hosts run several instances on parallel threads.
- Auxiliary inputs: a mono signal on a stereo input goes to both channels (upstream left the
  second one silent), and `getBusArrangement`/`getBusInfo` report the arrangement the host set up.
- `setupProcessing` stored the previous call's process mode in `BufferConfig`; now the current one.
- `Vst3Plugin::VST3_INFINITE_TAIL`: report `kInfiniteTail` before the first process call.
- `Vst3Plugin::vst3_host_hooks()`: per-instance handles for the plugin: `mark_dirty()`
  (`IComponentHandler2::setDirty`) and `editor_parent()` (the window the editor sits in).

Changes are in `src/lib.rs`, `src/wrapper/vst3.rs`, `src/wrapper/vst3/{wrapper,inner,view}.rs`
and `src/wrapper/util/buffer_management.rs`. Drop this folder and the `[patch.crates-io]` entry
once upstream has the fixes.
