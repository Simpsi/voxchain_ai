//! The plugin slots: shared between the audio thread, the GUI and the saved project.
//!
//! Audio thread: only `process()` (try-lock per slot, never blocks; a busy slot is skipped).
//! GUI / main thread: loading, unloading, editors, state.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;

use base64::Engine;
use nice_plug::params::persist::PersistentField;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::plugin::{Instance, Processor, Transport};

pub const NUM_SLOTS: usize = 4;
/// Hosted plugins are always called with at most this many samples (VoxChain's block size).
pub const HOST_BLOCK: usize = crate::BLOCK;

/// Where a slot sits in the VoxChain signal flow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlotPos {
    /// right after Input (mono)
    #[default]
    Pre,
    /// after Tone & Air, before Double/Delay/Reverb (mono)
    Mid,
    /// after the space effects, before the limiter (stereo)
    Post,
}

impl SlotPos {
    pub const ALL: [SlotPos; 3] = [SlotPos::Pre, SlotPos::Mid, SlotPos::Post];

    pub fn label(self) -> &'static str {
        match self {
            SlotPos::Pre => "Pre",
            SlotPos::Mid => "Mid",
            SlotPos::Post => "Post",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            SlotPos::Pre => "Direkt nach Input, vor Gate und Tune (mono)",
            SlotPos::Mid => "Nach Tone & Air, vor Double/Delay/Hall (mono)",
            SlotPos::Post => "Nach Delay/Hall, vor dem Limiter (stereo)",
        }
    }

    fn from_u8(v: u8) -> SlotPos {
        match v {
            1 => SlotPos::Mid,
            2 => SlotPos::Post,
            _ => SlotPos::Pre,
        }
    }
}

/// What gets saved in the FL project for one slot.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SlotConfig {
    /// .vst3 bundle or file, empty = slot unused
    pub path: String,
    /// class id (hex) of the effect inside the module
    pub cid: String,
    pub name: String,
    pub pos: SlotPos,
    pub bypass: bool,
    /// plugin state (base64)
    pub comp_state: String,
    pub ctrl_state: String,
}

pub struct SlotRuntime {
    proc: Mutex<Option<Processor>>,
    inst: Mutex<Option<Arc<Instance>>>,
    cfg: Mutex<SlotConfig>,
    pos: AtomicU8,
    bypass: AtomicBool,
    loaded: AtomicBool,
    latency: Arc<AtomicU32>,
    error: Mutex<Option<String>>,
    #[cfg(windows)]
    editor: Mutex<Option<super::editor_win::EditorWindow>>,
}

impl SlotRuntime {
    fn new() -> SlotRuntime {
        SlotRuntime {
            proc: Mutex::new(None),
            inst: Mutex::new(None),
            cfg: Mutex::new(SlotConfig::default()),
            pos: AtomicU8::new(0),
            bypass: AtomicBool::new(false),
            loaded: AtomicBool::new(false),
            latency: Arc::new(AtomicU32::new(0)),
            error: Mutex::new(None),
            #[cfg(windows)]
            editor: Mutex::new(None),
        }
    }

    fn processes_at(&self, pos: SlotPos) -> bool {
        self.loaded.load(Ordering::Acquire) && !self.bypass.load(Ordering::Relaxed) && self.pos.load(Ordering::Relaxed) == pos as u8
    }
}

/// What the GUI shows for one slot.
#[derive(Clone, Debug, Default)]
pub struct SlotView {
    pub used: bool,
    pub loaded: bool,
    pub name: String,
    pub vendor: String,
    pub pos: SlotPos,
    pub bypass: bool,
    pub latency: u32,
    pub has_editor: bool,
    pub editor_open: bool,
    pub error: Option<String>,
}

pub struct HostSlots {
    slots: Vec<SlotRuntime>,
    /// sample rate once the host initialized VoxChain
    setup: Mutex<Option<f64>>,
}

impl Default for HostSlots {
    fn default() -> Self {
        HostSlots { slots: (0..NUM_SLOTS).map(|_| SlotRuntime::new()).collect(), setup: Mutex::new(None) }
    }
}

fn b64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

fn unb64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode(s.trim()).unwrap_or_default()
}

fn hex(cid: &[u8; 16]) -> String {
    cid.iter().map(|b| format!("{b:02X}")).collect()
}

fn unhex(s: &str) -> Option<[u8; 16]> {
    let s = s.trim();
    if s.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

impl HostSlots {
    // ----------------------------------------------------------------------------- audio thread

    /// True if any slot processes at `pos` (lets the caller skip copying).
    pub fn active_at(&self, pos: SlotPos) -> bool {
        self.slots.iter().any(|s| s.processes_at(pos))
    }

    /// Runs every active slot at `pos`, in slot order, in place.
    pub fn process(&self, pos: SlotPos, l: &mut [f32], r: &mut [f32], t: &Transport, offset: usize) {
        for slot in &self.slots {
            if !slot.processes_at(pos) {
                continue;
            }
            if let Some(mut g) = slot.proc.try_lock() {
                if let Some(p) = g.as_mut() {
                    p.process(l, r, t, offset);
                }
            }
        }
    }

    /// Sum of the latencies of all running slots.
    pub fn latency(&self) -> u32 {
        self.slots
            .iter()
            .filter(|s| s.loaded.load(Ordering::Acquire) && !s.bypass.load(Ordering::Relaxed))
            .map(|s| s.latency.load(Ordering::Relaxed))
            .sum()
    }

    // ----------------------------------------------------------------------------- main / GUI

    /// Called from `Plugin::initialize`: (re)activates all loaded plugins for this sample rate.
    pub fn configure(&self, sample_rate: f64) {
        *self.setup.lock() = Some(sample_rate);
        for slot in &self.slots {
            let inst = slot.inst.lock().clone();
            if let Some(inst) = inst {
                let _audio_off = slot.proc.lock();
                match inst.activate(sample_rate, HOST_BLOCK) {
                    Ok(()) => *slot.error.lock() = None,
                    Err(e) => *slot.error.lock() = Some(e),
                }
                slot.latency.store(inst.latency(), Ordering::Relaxed);
            }
        }
    }

    /// Loads a plugin into slot `i` (replacing what was there).
    pub fn load(&self, i: usize, path: &Path, class_name: Option<&str>, pos: SlotPos) -> Result<String, String> {
        if i >= NUM_SLOTS {
            return Err("Ungültiger Slot".into());
        }
        let inst = Instance::create(path, None, class_name)?;
        self.install(i, Arc::new(inst), pos, false)
    }

    fn install(&self, i: usize, inst: Arc<Instance>, pos: SlotPos, bypass: bool) -> Result<String, String> {
        self.unload(i);
        let slot = &self.slots[i];
        let mut err = None;
        if let Some(sr) = *self.setup.lock() {
            if let Err(e) = inst.activate(sr, HOST_BLOCK) {
                err = Some(e);
            }
        }
        slot.latency.store(inst.latency(), Ordering::Relaxed);
        let mut p = Processor::new(inst.clone(), HOST_BLOCK);
        p.latency = slot.latency.clone();
        *slot.proc.lock() = Some(p);
        *slot.inst.lock() = Some(inst.clone());
        *slot.cfg.lock() = SlotConfig {
            path: inst.path.to_string_lossy().into_owned(),
            cid: hex(&inst.cid),
            name: inst.name.clone(),
            pos,
            bypass,
            comp_state: String::new(),
            ctrl_state: String::new(),
        };
        slot.pos.store(pos as u8, Ordering::Relaxed);
        slot.bypass.store(bypass, Ordering::Relaxed);
        slot.loaded.store(true, Ordering::Release);
        *slot.error.lock() = err.clone();
        match err {
            Some(e) => Err(e),
            None => Ok(inst.name.clone()),
        }
    }

    /// Empties slot `i` (closes the plugin window, stops and releases the plugin).
    pub fn unload(&self, i: usize) {
        let Some(slot) = self.slots.get(i) else { return };
        self.close_editor(i);
        slot.loaded.store(false, Ordering::Release);
        let p = slot.proc.lock().take(); // waits until the audio thread left this slot
        drop(p);
        let inst = slot.inst.lock().take();
        drop(inst); // last reference: deactivate + terminate here (main thread)
        *slot.cfg.lock() = SlotConfig::default();
        slot.latency.store(0, Ordering::Relaxed);
        *slot.error.lock() = None;
    }

    pub fn set_pos(&self, i: usize, pos: SlotPos) {
        if let Some(s) = self.slots.get(i) {
            s.pos.store(pos as u8, Ordering::Relaxed);
            s.cfg.lock().pos = pos;
        }
    }

    pub fn set_bypass(&self, i: usize, bypass: bool) {
        if let Some(s) = self.slots.get(i) {
            s.bypass.store(bypass, Ordering::Relaxed);
            s.cfg.lock().bypass = bypass;
        }
    }

    pub fn view(&self, i: usize) -> SlotView {
        let Some(s) = self.slots.get(i) else { return SlotView::default() };
        let cfg = s.cfg.lock().clone();
        let inst = s.inst.lock().clone();
        SlotView {
            used: !cfg.path.is_empty(),
            loaded: s.loaded.load(Ordering::Acquire),
            name: if cfg.name.is_empty() { inst.as_ref().map(|x| x.name.clone()).unwrap_or_default() } else { cfg.name },
            vendor: inst.as_ref().map(|x| x.vendor.clone()).unwrap_or_default(),
            pos: SlotPos::from_u8(s.pos.load(Ordering::Relaxed)),
            bypass: s.bypass.load(Ordering::Relaxed),
            latency: s.latency.load(Ordering::Relaxed),
            has_editor: inst.as_ref().map(|x| x.has_editor()).unwrap_or(false),
            editor_open: self.editor_open(i),
            error: s.error.lock().clone(),
        }
    }

    /// Names a loaded plugin goes by (class name and file name), for matching AI suggestions.
    pub fn loaded_aliases(&self) -> Vec<String> {
        let mut out = Vec::new();
        for s in &self.slots {
            if !s.loaded.load(Ordering::Acquire) {
                continue;
            }
            let cfg = s.cfg.lock();
            out.push(cfg.name.clone());
            if let Some(stem) = Path::new(&cfg.path).file_stem() {
                out.push(stem.to_string_lossy().into_owned());
            }
        }
        out
    }

    /// Loaded plugins for the AI prompt: (slot number, position, name).
    pub fn loaded_names(&self) -> Vec<(usize, SlotPos, String)> {
        (0..NUM_SLOTS)
            .filter_map(|i| {
                let v = self.view(i);
                (v.loaded && !v.bypass).then(|| (i + 1, v.pos, v.name))
            })
            .collect()
    }

    pub fn first_free(&self) -> Option<usize> {
        (0..NUM_SLOTS).find(|&i| self.slots[i].cfg.lock().path.is_empty())
    }

    // ----------------------------------------------------------------------------- editors

    #[cfg(windows)]
    pub fn open_editor(&self, i: usize) -> Result<(), String> {
        let slot = self.slots.get(i).ok_or("Ungültiger Slot")?;
        let inst = slot.inst.lock().clone().ok_or("Slot ist leer")?;
        let mut ed = slot.editor.lock();
        if let Some(e) = ed.as_ref() {
            if e.is_open() {
                e.focus();
                return Ok(());
            }
        }
        let title = format!("{} · VoxChain Slot {}", inst.name, i + 1);
        *ed = Some(super::editor_win::EditorWindow::open(inst, &title)?);
        Ok(())
    }

    #[cfg(not(windows))]
    pub fn open_editor(&self, _i: usize) -> Result<(), String> {
        Err("Plugin-Fenster gibt es nur unter Windows".into())
    }

    pub fn close_editor(&self, _i: usize) {
        #[cfg(windows)]
        if let Some(slot) = self.slots.get(_i) {
            // take it out first: closing runs the window procedure, which must not find us locked
            let e = slot.editor.lock().take();
            drop(e);
        }
    }

    pub fn editor_open(&self, _i: usize) -> bool {
        #[cfg(windows)]
        if let Some(slot) = self.slots.get(_i) {
            return slot.editor.lock().as_ref().map(|e| e.is_open()).unwrap_or(false);
        }
        false
    }

    // ----------------------------------------------------------------------------- project state

    /// Current state of every slot (asks the plugins for fresh state).
    pub fn snapshot(&self) -> Vec<SlotConfig> {
        self.slots
            .iter()
            .map(|slot| {
                let inst = slot.inst.lock().clone();
                let mut cfg = slot.cfg.lock().clone();
                if let Some(inst) = inst {
                    let (c, k) = inst.get_state();
                    if !c.is_empty() {
                        cfg.comp_state = b64(&c);
                    }
                    if !k.is_empty() {
                        cfg.ctrl_state = b64(&k);
                    }
                    cfg.pos = SlotPos::from_u8(slot.pos.load(Ordering::Relaxed));
                    cfg.bypass = slot.bypass.load(Ordering::Relaxed);
                    *slot.cfg.lock() = cfg.clone();
                }
                cfg
            })
            .collect()
    }

    /// Restores slots from a saved project. A plugin that can't be loaded keeps its saved
    /// config (so saving again doesn't lose it) and shows an error.
    pub fn restore(&self, cfgs: Vec<SlotConfig>) {
        for i in 0..NUM_SLOTS {
            let cfg = cfgs.get(i).cloned().unwrap_or_default();
            // unchanged plugin already loaded (e.g. state re-sent by the host): just apply state
            let same = {
                let cur = self.slots[i].cfg.lock();
                !cfg.path.is_empty() && cur.path == cfg.path && cur.cid == cfg.cid && self.slots[i].loaded.load(Ordering::Acquire)
            };
            if same {
                if let Some(inst) = self.slots[i].inst.lock().clone() {
                    inst.set_state(&unb64(&cfg.comp_state), &unb64(&cfg.ctrl_state));
                }
                self.set_pos(i, cfg.pos);
                self.set_bypass(i, cfg.bypass);
                let mut cur = self.slots[i].cfg.lock();
                cur.comp_state = cfg.comp_state.clone();
                cur.ctrl_state = cfg.ctrl_state.clone();
                continue;
            }
            if cfg.path.is_empty() {
                self.unload(i);
                continue;
            }
            let created = Instance::create(Path::new(&cfg.path), unhex(&cfg.cid), Some(cfg.name.as_str()));
            match created {
                Ok(inst) => {
                    inst.set_state(&unb64(&cfg.comp_state), &unb64(&cfg.ctrl_state));
                    let _ = self.install(i, Arc::new(inst), cfg.pos, cfg.bypass);
                    let mut cur = self.slots[i].cfg.lock();
                    cur.comp_state = cfg.comp_state.clone();
                    cur.ctrl_state = cfg.ctrl_state.clone();
                }
                Err(e) => {
                    self.unload(i);
                    let slot = &self.slots[i];
                    *slot.error.lock() = Some(format!("{} nicht geladen: {e}", cfg.name));
                    slot.pos.store(cfg.pos as u8, Ordering::Relaxed);
                    *slot.cfg.lock() = cfg;
                }
            }
        }
    }
}

impl Drop for HostSlots {
    fn drop(&mut self) {
        for i in 0..NUM_SLOTS {
            self.unload(i);
        }
    }
}

/// `#[persist]` adapter: plugin states are captured when the host saves.
pub struct SlotsPersist(pub Arc<HostSlots>);

impl Default for SlotsPersist {
    fn default() -> Self {
        SlotsPersist(Arc::new(HostSlots::default()))
    }
}

impl<'a> PersistentField<'a, Vec<SlotConfig>> for SlotsPersist {
    fn set(&self, new_value: Vec<SlotConfig>) {
        self.0.restore(new_value);
    }

    fn map<F, R>(&self, f: F) -> R
    where
        F: Fn(&Vec<SlotConfig>) -> R,
    {
        let snap = self.0.snapshot();
        f(&snap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_helpers() {
        let cid = [0xAB; 16];
        assert_eq!(unhex(&hex(&cid)), Some(cid));
        assert_eq!(unhex("zz"), None);
        assert_eq!(unb64(&b64(b"state")), b"state");
        let cfg = SlotConfig { path: "x.vst3".into(), pos: SlotPos::Post, ..Default::default() };
        let js = serde_json::to_string(&cfg).unwrap();
        assert!(js.contains("\"pos\":\"post\""));
        let back: SlotConfig = serde_json::from_str(r#"{"path":"y.vst3"}"#).unwrap();
        assert_eq!(back.pos, SlotPos::Pre);
    }

    #[test]
    fn missing_plugin_keeps_its_config() {
        let slots = HostSlots::default();
        let cfg = SlotConfig {
            path: "/does/not/exist/Gone.vst3".into(),
            cid: hex(&[1; 16]),
            name: "Gone".into(),
            pos: SlotPos::Mid,
            bypass: false,
            comp_state: b64(b"abc"),
            ctrl_state: String::new(),
        };
        slots.restore(vec![cfg.clone()]);
        let v = slots.view(0);
        assert!(v.used && !v.loaded);
        assert!(v.error.unwrap().contains("Gone"));
        assert_eq!(slots.snapshot()[0], cfg);
        assert_eq!(slots.latency(), 0);
        assert!(!slots.active_at(SlotPos::Mid));
    }
}
