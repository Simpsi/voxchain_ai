//! The plugin slots: shared between the audio thread, the GUI and the saved project.
//!
//! Audio thread: only `process()`, `reset()`, `take_dirty()` (try-lock per slot, never blocks; a
//! busy slot is skipped).
//! GUI / main thread: loading, unloading, editors, state. The GUI never calls into a hosted plugin
//! while it draws: it queues a [`SlotJob`], which runs from the host's message loop (Windows) or
//! at the start of the next frame (`run_deferred()`), and no slot lock is held while a plugin runs
//! (a plugin may run a message loop, e.g. for a licence dialog, and VoxChain's GUI draws meanwhile).

use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use base64::Engine;
use nice_plug::params::persist::PersistentField;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::plugin::{HostMode, Instance, Processor, Transport};
use crate::model::ChainSpec;
use crate::user_presets;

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
    #[serde(deserialize_with = "crate::params::lenient")]
    pub path: String,
    /// class id (hex) of the effect inside the module
    #[serde(deserialize_with = "crate::params::lenient")]
    pub cid: String,
    #[serde(deserialize_with = "crate::params::lenient")]
    pub name: String,
    #[serde(deserialize_with = "crate::params::lenient")]
    pub pos: SlotPos,
    #[serde(deserialize_with = "crate::params::lenient")]
    pub bypass: bool,
    /// plugin state (base64)
    #[serde(deserialize_with = "crate::params::lenient")]
    pub comp_state: String,
    #[serde(deserialize_with = "crate::params::lenient")]
    pub ctrl_state: String,
}

/// The few things the GUI reads every frame (the saved config holds megabytes of plugin state).
#[derive(Clone, Debug, Default)]
struct SlotInfo {
    used: bool,
    name: String,
    vendor: String,
    has_editor: bool,
}

pub struct SlotRuntime {
    proc: Mutex<Option<Processor>>,
    inst: Mutex<Option<Arc<Instance>>>,
    /// saved config incl. the plugin state: only touched on save, restore, load, unload
    cfg: Mutex<SlotConfig>,
    info: Mutex<SlotInfo>,
    pos: AtomicU8,
    bypass: AtomicBool,
    loaded: AtomicBool,
    latency: Arc<AtomicU32>,
    error: Mutex<Option<String>>,
    /// when the plugin last asked to be set up again (stops one that asks in a loop)
    reloads: Mutex<Vec<Instant>>,
    #[cfg(windows)]
    editor: Mutex<Option<super::editor_win::EditorWindow>>,
}

impl SlotRuntime {
    fn new() -> SlotRuntime {
        SlotRuntime {
            proc: Mutex::new(None),
            inst: Mutex::new(None),
            cfg: Mutex::new(SlotConfig::default()),
            info: Mutex::new(SlotInfo::default()),
            pos: AtomicU8::new(0),
            bypass: AtomicBool::new(false),
            loaded: AtomicBool::new(false),
            latency: Arc::new(AtomicU32::new(0)),
            error: Mutex::new(None),
            reloads: Mutex::new(Vec::new()),
            #[cfg(windows)]
            editor: Mutex::new(None),
        }
    }

    /// Loaded at `pos`. A bypassed slot still runs: it delays its signal by the plugin's latency.
    fn runs_at(&self, pos: SlotPos) -> bool {
        self.loaded.load(Ordering::Acquire) && self.pos.load(Ordering::Relaxed) == pos as u8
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

/// Work on the slots that calls into hosted plugins. The GUI queues it with [`HostSlots::post`]
/// instead of doing it while it draws.
#[derive(Clone, Debug)]
pub enum SlotJob {
    /// load a plugin into the first free slot; `label` names it in an error message
    Load { path: PathBuf, class_name: Option<String>, pos: SlotPos, label: String },
    Unload(usize),
    OpenEditor(usize),
    /// replace all slots (`label` = preset name for the status message, None = quiet)
    Restore { cfgs: Vec<SlotConfig>, label: Option<String> },
    /// ask the plugins for their state and write `spec` with it as a preset file into `dir`
    SavePreset { spec: Box<ChainSpec>, dir: PathBuf },
}

/// Result of a finished job for the GUI's status line.
#[derive(Clone, Debug, PartialEq)]
pub struct SlotNotice {
    pub text: String,
    pub ok: bool,
    /// name of the preset that was just written ([`SlotJob::SavePreset`])
    pub saved_preset: Option<String>,
}

pub struct HostSlots {
    slots: Vec<SlotRuntime>,
    /// sample rate and mode once the host activated VoxChain
    setup: Mutex<Option<(f64, HostMode)>>,
    /// VoxChain is processing (between activate and deactivate)
    processing: AtomicBool,
    /// the slots or the state of a hosted plugin changed: the project needs saving
    dirty: Arc<AtomicBool>,
    jobs: Mutex<VecDeque<SlotJob>>,
    /// the latest queued restore, until it ran (a save in between stores this)
    pending_restore: Mutex<Option<Vec<SlotConfig>>>,
    /// jobs are running (a nested message loop must not start the next one)
    running: AtomicBool,
    notices: Mutex<Vec<SlotNotice>>,
    /// the thread the GUI runs queued jobs on, once known
    ui_thread: Mutex<Option<ThreadId>>,
    /// native window VoxChain's editor sits in (owner of the plugin windows)
    owner_window: Mutex<Option<Arc<dyn Fn() -> usize + Send + Sync>>>,
    me: OnceLock<Weak<HostSlots>>,
    /// queue window handle (0 = none yet), shared with the hosted plugins' wakers
    wake_hwnd: Arc<AtomicIsize>,
    wake_posted: Arc<AtomicBool>,
    #[cfg(windows)]
    queue: Mutex<Option<super::editor_win::MessageWindow>>,
    /// asks the GUI for a frame (queued jobs finish while no audio runs)
    repaint: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

/// Clears the `running` flag when dropped.
struct Done<'a>(&'a AtomicBool);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Default for HostSlots {
    fn default() -> Self {
        HostSlots {
            slots: (0..NUM_SLOTS).map(|_| SlotRuntime::new()).collect(),
            setup: Mutex::new(None),
            processing: AtomicBool::new(false),
            dirty: Arc::new(AtomicBool::new(false)),
            jobs: Mutex::new(VecDeque::new()),
            pending_restore: Mutex::new(None),
            running: AtomicBool::new(false),
            notices: Mutex::new(Vec::new()),
            ui_thread: Mutex::new(None),
            owner_window: Mutex::new(None),
            me: OnceLock::new(),
            wake_hwnd: Arc::new(AtomicIsize::new(0)),
            wake_posted: Arc::new(AtomicBool::new(false)),
            #[cfg(windows)]
            queue: Mutex::new(None),
            repaint: Mutex::new(None),
        }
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
    if s.len() != 32 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

// ------------------------------------------------------------------------------- installed plugins

/// Folders VST3 plugins are installed in: the one VoxChain's picker lists and the standard ones.
fn vst3_roots() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = crate::plugins::vst3_dir().into_iter().collect();
    #[cfg(windows)]
    {
        if let Some(c) = std::env::var_os("CommonProgramFiles") {
            v.push(PathBuf::from(c).join("VST3"));
        }
        v.push(PathBuf::from(r"C:\Program Files\Common Files\VST3"));
        if let Some(l) = dirs::data_local_dir() {
            v.push(l.join("Programs").join("Common").join("VST3"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        v.push(PathBuf::from("/Library/Audio/Plug-Ins/VST3"));
        if let Some(h) = dirs::home_dir() {
            v.push(h.join("Library/Audio/Plug-Ins/VST3"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(h) = dirs::home_dir() {
            v.push(h.join(".vst3"));
        }
        v.push(PathBuf::from("/usr/lib/vst3"));
        v.push(PathBuf::from("/usr/local/lib/vst3"));
    }
    v
}

/// Plugins the user picked from the list in this session (they are installed ones).
fn approved() -> &'static Mutex<Vec<PathBuf>> {
    static A: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();
    A.get_or_init(|| Mutex::new(Vec::new()))
}

fn same_component(a: Component, b: Component) -> bool {
    if cfg!(windows) {
        a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// `p` lies inside `root` (compared by components; case-insensitive on Windows).
fn inside(p: &Path, root: &Path) -> bool {
    let mut pc = p.components();
    for rc in root.components() {
        match pc.next() {
            Some(c) if same_component(c, rc) => {}
            _ => return false,
        }
    }
    pc.next().is_some()
}

/// A network share or device path (`\\server\share`, `\\?\UNC\…`, `\\.\…`).
fn is_remote(p: &Path) -> bool {
    let s = p.as_os_str().to_string_lossy();
    if cfg!(windows) {
        use std::path::Prefix;
        if let Some(Component::Prefix(pre)) = p.components().next() {
            return !matches!(pre.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_));
        }
        s.starts_with("\\\\") || s.starts_with("//")
    } else {
        s.starts_with("//")
    }
}

/// Whether a slot may load the plugin at `path` from saved data (project, shared preset): only
/// installed VST3 plugins, never a path elsewhere (a preset file from someone else could otherwise
/// make VoxChain load any library).
pub fn is_installed_plugin(path: &Path) -> bool {
    if path.as_os_str().is_empty() || !path.is_absolute() || is_remote(path) {
        return false;
    }
    if path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        return false;
    }
    if approved().lock().iter().any(|a| a.as_path() == path) {
        return true;
    }
    vst3_roots().iter().any(|root| root.is_absolute() && inside(path, root))
}

fn approve(path: &Path) {
    let mut a = approved().lock();
    if !a.iter().any(|x| x == path) {
        a.push(path.to_path_buf());
    }
}

fn display_name(cfg: &SlotConfig) -> String {
    if !cfg.name.trim().is_empty() {
        return cfg.name.clone();
    }
    Path::new(&cfg.path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Plugin".into())
}

impl HostSlots {
    /// The slot manager of one VoxChain instance (queued jobs need the shared handle).
    pub fn new_shared() -> Arc<HostSlots> {
        let s = Arc::new(HostSlots::default());
        let _ = s.me.set(Arc::downgrade(&s));
        s
    }

    // ----------------------------------------------------------------------------- audio thread

    /// True if a plugin (not bypassed) processes at `pos`.
    pub fn active_at(&self, pos: SlotPos) -> bool {
        self.slots.iter().any(|s| s.runs_at(pos) && !s.bypass.load(Ordering::Relaxed))
    }

    /// True if anything runs at `pos`, bypassed slots included (lets the caller skip copying).
    pub fn runs_at(&self, pos: SlotPos) -> bool {
        self.slots.iter().any(|s| s.runs_at(pos))
    }

    /// Runs every slot at `pos`, in slot order, in place. Bypassed slots delay by their latency.
    /// `t.behind` is the latency in front of the first one.
    pub fn process(&self, pos: SlotPos, l: &mut [f32], r: &mut [f32], t: &Transport, offset: usize) {
        let mut t = *t;
        for slot in &self.slots {
            if !slot.runs_at(pos) {
                continue;
            }
            let bypass = slot.bypass.load(Ordering::Relaxed);
            if let Some(mut g) = slot.proc.try_lock() {
                if let Some(p) = g.as_mut() {
                    if bypass {
                        p.process_bypassed(l, r, &t, offset);
                    } else {
                        p.process(l, r, &t, offset);
                    }
                }
            }
            t.behind += slot.latency.load(Ordering::Relaxed);
        }
    }

    /// Sum of the latencies of all loaded slots (bypassed ones included: they delay instead).
    pub fn latency(&self) -> u32 {
        self.slots
            .iter()
            .filter(|s| s.loaded.load(Ordering::Acquire))
            .map(|s| s.latency.load(Ordering::Relaxed))
            .sum()
    }

    /// The part of [`latency`](Self::latency) that lies in front of the slots at `pos`.
    pub fn latency_before(&self, pos: SlotPos) -> u32 {
        self.slots
            .iter()
            .filter(|s| s.loaded.load(Ordering::Acquire) && s.pos.load(Ordering::Relaxed) < pos as u8)
            .map(|s| s.latency.load(Ordering::Relaxed))
            .sum()
    }

    /// Host reset: the hosted plugins forget their audio (reverb tails, delays). Never blocks.
    pub fn reset(&self) {
        for slot in &self.slots {
            if let Some(mut g) = slot.proc.try_lock() {
                if let Some(p) = g.as_mut() {
                    p.reset();
                }
            }
        }
    }

    /// Whether the user changed the slots or a hosted plugin's own window its state since the
    /// last call.
    pub fn take_dirty(&self) -> bool {
        self.dirty.load(Ordering::Relaxed) && self.dirty.swap(false, Ordering::AcqRel)
    }

    // ----------------------------------------------------------------------------- main / GUI

    /// Called from `Plugin::activate`. Plugins already running at this rate and mode keep
    /// running: re-activating them would make some report their latency again, which restarts
    /// VoxChain, which activates them again, and so on.
    pub fn configure(&self, sample_rate: f64) {
        self.configure_with(sample_rate, HostMode::Realtime);
    }

    pub fn configure_with(&self, sample_rate: f64, mode: HostMode) {
        *self.setup.lock() = Some((sample_rate, mode));
        self.processing.store(true, Ordering::Release);
        // a plugin that runs a message loop here must not start queued jobs (they could unload
        // the slot being set up); inside a running job (the host re-activates VoxChain from a
        // plugin's message loop) the flag is taken already
        let guard = self.exclusive();
        for slot in &self.slots {
            let inst = slot.inst.lock().clone();
            let Some(inst) = inst else { continue };
            if inst.is_active_at(sample_rate, mode) {
                inst.set_processing(true);
                continue;
            }
            // VoxChain is not processing during activate, so neither is this slot
            let res = inst.activate_with(sample_rate, HOST_BLOCK, mode);
            if res.is_ok() {
                inst.set_processing(true);
            }
            inst.swallow_restart();
            slot.latency.store(if res.is_ok() { inst.latency() } else { 0 }, Ordering::Relaxed);
            *slot.error.lock() = res.err();
        }
        if guard.is_some() {
            drop(guard);
            self.wake_if_pending();
        }
    }

    /// Called from `Plugin::deactivate`: the plugins stop processing but stay set up.
    pub fn deactivate(&self) {
        self.processing.store(false, Ordering::Release);
        for slot in &self.slots {
            let inst = slot.inst.lock().clone();
            if let Some(inst) = inst {
                inst.set_processing(false);
            }
        }
    }

    /// Loads a plugin into slot `i` now (replacing what was there). The GUI uses [`SlotJob::Load`].
    pub fn load(&self, i: usize, path: &Path, class_name: Option<&str>, pos: SlotPos) -> Result<String, String> {
        if i >= NUM_SLOTS {
            return Err("Ungültiger Slot".into());
        }
        let inst = Instance::create(path, None, class_name)?;
        // picked by the user from the installed plugins: may come back from saved data
        approve(path);
        self.install(i, Arc::new(inst), pos, false)
    }

    fn install(&self, i: usize, inst: Arc<Instance>, pos: SlotPos, bypass: bool) -> Result<String, String> {
        self.unload(i);
        let slot = &self.slots[i];
        let mut err = None;
        // a plugin may run a message loop while it is activated, and the host may re-activate
        // VoxChain meanwhile: follow the newest setup
        let mut done = None;
        for _ in 0..3 {
            let setup = *self.setup.lock();
            let Some((sr, mode)) = setup else { break };
            if done == setup {
                break;
            }
            err = inst.activate_with(sr, HOST_BLOCK, mode).err();
            done = setup;
        }
        if err.is_none() && self.processing.load(Ordering::Acquire) {
            inst.set_processing(true);
        }
        // whatever the plugin asked for while we set it up answers our own calls
        inst.swallow_restart();
        slot.latency.store(if err.is_none() && inst.is_active() { inst.latency() } else { 0 }, Ordering::Relaxed);
        let mut p = Processor::new(inst.clone(), HOST_BLOCK);
        p.latency = slot.latency.clone();
        p.dirty_sink = Some(self.dirty.clone());
        inst.set_waker(Some(self.waker()));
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
        *slot.info.lock() = SlotInfo { used: true, name: inst.name.clone(), vendor: inst.vendor.clone(), has_editor: inst.has_editor() };
        slot.pos.store(pos as u8, Ordering::Relaxed);
        slot.bypass.store(bypass, Ordering::Relaxed);
        slot.loaded.store(true, Ordering::Release);
        *slot.error.lock() = err.clone();
        match err {
            Some(e) => Err(e),
            None => Ok(inst.name.clone()),
        }
    }

    /// Empties slot `i` now (closes the plugin window, stops and releases the plugin).
    pub fn unload(&self, i: usize) {
        let Some(slot) = self.slots.get(i) else { return };
        self.close_editor(i);
        slot.loaded.store(false, Ordering::Release);
        let p = slot.proc.lock().take(); // waits until the audio thread left this slot
        drop(p);
        let inst = slot.inst.lock().take();
        *slot.cfg.lock() = SlotConfig::default();
        *slot.info.lock() = SlotInfo::default();
        slot.latency.store(0, Ordering::Relaxed);
        *slot.error.lock() = None;
        if let Some(inst) = &inst {
            inst.set_waker(None);
        }
        drop(inst); // last reference: deactivate + terminate here (main thread, no lock held)
    }

    /// A saved plugin that can't be loaded: keeps its config (saving again doesn't lose it).
    fn fail(&self, i: usize, cfg: SlotConfig, e: &str) {
        self.unload(i);
        let slot = &self.slots[i];
        let name = display_name(&cfg);
        *slot.error.lock() = Some(format!("{name} nicht geladen: {e}"));
        slot.pos.store(cfg.pos as u8, Ordering::Relaxed);
        slot.bypass.store(cfg.bypass, Ordering::Relaxed);
        *slot.info.lock() = SlotInfo { used: true, name, vendor: String::new(), has_editor: false };
        *slot.cfg.lock() = cfg;
    }

    /// GUI: the user moved the slot.
    pub fn set_pos(&self, i: usize, pos: SlotPos) {
        if let Some(s) = self.slots.get(i) {
            s.pos.store(pos as u8, Ordering::Relaxed);
            s.cfg.lock().pos = pos;
            self.changed();
        }
    }

    /// GUI: the user switched the slot off or on.
    pub fn set_bypass(&self, i: usize, bypass: bool) {
        if let Some(s) = self.slots.get(i) {
            s.bypass.store(bypass, Ordering::Relaxed);
            s.cfg.lock().bypass = bypass;
            self.changed();
        }
    }

    /// The user changed the slots. They are no parameters, so FL only asks to save the project
    /// if it is told (the audio thread does that, see [`take_dirty`](Self::take_dirty)).
    fn changed(&self) {
        self.dirty.store(true, Ordering::Release);
    }

    /// Cheap (called several times per frame): copies only small fields.
    pub fn view(&self, i: usize) -> SlotView {
        let Some(s) = self.slots.get(i) else { return SlotView::default() };
        let info = s.info.lock().clone();
        let loaded = s.loaded.load(Ordering::Acquire);
        SlotView {
            used: info.used,
            loaded,
            name: info.name,
            vendor: info.vendor,
            pos: SlotPos::from_u8(s.pos.load(Ordering::Relaxed)),
            bypass: s.bypass.load(Ordering::Relaxed),
            latency: s.latency.load(Ordering::Relaxed),
            has_editor: loaded && info.has_editor,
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
            out.push(s.info.lock().name.clone());
            let stem = Path::new(&s.cfg.lock().path).file_stem().map(|x| x.to_string_lossy().into_owned());
            out.extend(stem);
        }
        out
    }

    /// Loaded plugins for the AI prompt: (slot number, position, name).
    pub fn loaded_names(&self) -> Vec<(usize, SlotPos, String)> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.loaded.load(Ordering::Acquire) && !s.bypass.load(Ordering::Relaxed))
            .map(|(i, s)| (i + 1, SlotPos::from_u8(s.pos.load(Ordering::Relaxed)), s.info.lock().name.clone()))
            .collect()
    }

    pub fn first_free(&self) -> Option<usize> {
        (0..NUM_SLOTS).find(|&i| !self.slots[i].info.lock().used)
    }

    // ----------------------------------------------------------------------------- queued jobs

    /// GUI: queues a job (it runs outside of the frame being drawn, see the module docs). Call
    /// from the GUI thread: on Windows the first call there creates the queue window.
    pub fn post(&self, job: SlotJob) {
        *self.ui_thread.lock() = Some(std::thread::current().id());
        self.ensure_queue();
        self.enqueue(job);
    }

    /// Windows: creates the queue window on this thread (the main thread) unless it exists.
    /// Without it the hosted plugins' requests (`kIoChanged`, `kReloadComponent`) and restores
    /// queued from other threads would wait for the first slot action of the session.
    fn ensure_queue(&self) {
        #[cfg(windows)]
        if self.wake_hwnd.load(Ordering::Acquire) == 0 {
            let mut q = self.queue.lock();
            if q.is_none() {
                let me = self.me.get().cloned();
                let posted = self.wake_posted.clone();
                *q = super::editor_win::MessageWindow::new(Box::new(move || {
                    posted.store(false, Ordering::Release);
                    if let Some(s) = me.as_ref().and_then(Weak::upgrade) {
                        s.run_deferred();
                    }
                }));
                if let Some(w) = q.as_ref() {
                    self.wake_hwnd.store(w.handle(), Ordering::Release);
                }
            }
        }
    }

    /// Takes the `running` flag for plugin calls outside of a job: a plugin that runs a message
    /// loop meanwhile can't start queued jobs. None if a job runs already.
    fn exclusive(&self) -> Option<Done<'_>> {
        (!self.running.swap(true, Ordering::AcqRel)).then(|| Done(&self.running))
    }

    /// After [`exclusive`](Self::exclusive): jobs queued meanwhile run from the next wake-up
    /// (Windows; elsewhere the next GUI frame runs them).
    fn wake_if_pending(&self) {
        if !self.jobs.lock().is_empty() {
            wake(&self.wake_hwnd, &self.wake_posted);
        }
    }

    /// Queues a job and wakes the queue (never creates the queue window).
    fn enqueue(&self, job: SlotJob) {
        if let SlotJob::Restore { cfgs, .. } = &job {
            *self.pending_restore.lock() = Some(cfgs.clone());
        }
        self.jobs.lock().push_back(job);
        wake(&self.wake_hwnd, &self.wake_posted);
    }

    /// For the hosted plugins: asks for a run of the queue from the host's message loop.
    fn waker(&self) -> super::com::Waker {
        let hwnd = self.wake_hwnd.clone();
        let posted = self.wake_posted.clone();
        Arc::new(move || wake(&hwnd, &posted))
    }

    /// Whether jobs are waiting or running.
    pub fn pending(&self) -> bool {
        self.running.load(Ordering::Acquire) || !self.jobs.lock().is_empty()
    }

    /// Results of finished jobs (for the status line).
    pub fn take_notices(&self) -> Vec<SlotNotice> {
        std::mem::take(&mut *self.notices.lock())
    }

    fn notice(&self, text: String, ok: bool) {
        self.notices.lock().push(SlotNotice { text, ok, saved_preset: None });
    }

    /// Runs the queued jobs. Windows: called by the queue window from the host's message loop;
    /// elsewhere call it at the start of every GUI frame (before anything is drawn).
    pub fn run_deferred(&self) {
        *self.ui_thread.lock() = Some(std::thread::current().id());
        // a plugin runs a message loop inside a job: the outer run continues afterwards
        let Some(done) = self.exclusive() else { return };
        let mut ran = false;
        loop {
            ran |= self.service();
            let job = self.jobs.lock().pop_front();
            let Some(job) = job else { break };
            self.execute(job);
            ran = true;
        }
        drop(done);
        // the status line shows the result even while no audio runs (nothing else redraws then)
        if ran {
            let repaint = self.repaint.lock().clone();
            if let Some(f) = repaint {
                f();
            }
        }
    }

    /// Called when queued jobs finished (the GUI's repaint request).
    pub fn set_repaint(&self, f: Arc<dyn Fn() + Send + Sync>) {
        *self.repaint.lock() = Some(f);
    }

    fn execute(&self, job: SlotJob) {
        match job {
            SlotJob::Load { path, class_name, pos, label } => match self.first_free() {
                None => self.notice("Alle 4 Plugin-Slots sind belegt".into(), false),
                Some(i) => match self.load(i, &path, class_name.as_deref(), pos) {
                    Ok(name) => {
                        self.changed();
                        self.notice(format!("✔ {name} geladen ({})", pos.label()), true)
                    }
                    Err(e) => self.notice(format!("{label}: {e}"), false),
                },
            },
            SlotJob::Unload(i) => {
                self.unload(i);
                self.changed();
            }
            SlotJob::SavePreset { spec, dir } => match user_presets::save_in(&dir, &spec, self.collect()) {
                Ok(_) => self.notices.lock().push(SlotNotice {
                    text: format!("✔ Preset „{}“ gespeichert", spec.name),
                    ok: true,
                    saved_preset: Some(spec.name),
                }),
                Err(e) => self.notice(format!("Nicht gespeichert: {e}"), false),
            },
            SlotJob::OpenEditor(i) => {
                if let Err(e) = self.open_editor(i) {
                    self.notice(e, false);
                }
            }
            SlotJob::Restore { cfgs, label } => {
                let n = cfgs.iter().filter(|c| !c.path.is_empty()).count();
                self.restore(cfgs);
                {
                    let jobs = self.jobs.lock();
                    if !jobs.iter().any(|j| matches!(j, SlotJob::Restore { .. })) {
                        *self.pending_restore.lock() = None;
                    }
                }
                if let Some(name) = label {
                    self.changed();
                    let failed = self.slots.iter().filter(|s| s.error.lock().is_some()).count();
                    if failed > 0 {
                        self.notice(format!("„{name}“ geladen, {failed} von {n} Plugins fehlen"), false);
                    } else {
                        self.notice(format!("✔ „{name}“ geladen (mit {n} Plugin{})", if n == 1 { "" } else { "s" }), true);
                    }
                }
            }
        }
    }

    /// Requests the hosted plugins made meanwhile (`kIoChanged`, `kReloadComponent`). True if
    /// a plugin was set up again.
    fn service(&self) -> bool {
        let mut any = false;
        for i in 0..NUM_SLOTS {
            let inst = self.slots[i].inst.lock().clone();
            if let Some(inst) = inst {
                if inst.take_reload() {
                    self.reinstall(i, inst);
                    any = true;
                }
            }
        }
        any
    }

    /// The plugin changed its inputs/outputs or wants to be reloaded: set it up again from its
    /// current state (a new instance, same position, bypass and window).
    fn reinstall(&self, i: usize, inst: Arc<Instance>) {
        let slot = &self.slots[i];
        {
            let now = Instant::now();
            let mut r = slot.reloads.lock();
            r.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
            if r.len() >= 3 {
                *slot.error.lock() = Some("Plugin will ständig neu starten – ignoriert".into());
                return;
            }
            r.push(now);
        }
        let (comp, ctrl) = inst.get_state();
        let mut cfg = slot.cfg.lock().clone();
        if !comp.is_empty() {
            cfg.comp_state = b64(&comp);
        }
        cfg.ctrl_state = if ctrl.is_empty() { String::new() } else { b64(&ctrl) };
        cfg.pos = SlotPos::from_u8(slot.pos.load(Ordering::Relaxed));
        cfg.bypass = slot.bypass.load(Ordering::Relaxed);
        let reopen = self.editor_open(i);
        drop(inst);
        self.unload(i);
        match Instance::create(Path::new(&cfg.path), unhex(&cfg.cid), Some(cfg.name.as_str())) {
            Ok(new) => {
                new.set_state(&unb64(&cfg.comp_state), &unb64(&cfg.ctrl_state));
                let _ = self.install(i, Arc::new(new), cfg.pos, cfg.bypass);
                let mut cur = slot.cfg.lock();
                cur.comp_state = cfg.comp_state;
                cur.ctrl_state = cfg.ctrl_state;
                drop(cur);
                if reopen {
                    let _ = self.open_editor(i);
                }
            }
            Err(e) => self.fail(i, cfg, &e),
        }
    }

    /// Source of the native window VoxChain's editor sits in (0 = closed).
    /// Called when the host creates VoxChain (main thread): on Windows the queue window is
    /// created here, so the hosted plugins' requests are handled from the start.
    pub fn set_owner_window(&self, f: Arc<dyn Fn() -> usize + Send + Sync>) {
        *self.owner_window.lock() = Some(f);
        #[cfg(windows)]
        {
            *self.ui_thread.lock() = Some(std::thread::current().id());
            self.ensure_queue();
        }
    }

    // ----------------------------------------------------------------------------- editors

    #[cfg(windows)]
    pub fn open_editor(&self, i: usize) -> Result<(), String> {
        let slot = self.slots.get(i).ok_or("Ungültiger Slot")?;
        let inst = slot.inst.lock().clone().ok_or("Slot ist leer")?;
        let open = slot.editor.lock().as_ref().filter(|e| e.is_open()).map(|e| e.handle());
        if let Some(hwnd) = open {
            super::editor_win::focus_window(hwnd);
            return Ok(());
        }
        let title = format!("{} · VoxChain Slot {}", inst.name, i + 1);
        let parent = self.owner_window.lock().clone().map(|f| f()).unwrap_or(0);
        // no slot lock while the plugin creates its window (it may run a message loop)
        let win = super::editor_win::EditorWindow::open(inst, &title, parent)?;
        let old = slot.editor.lock().replace(win);
        drop(old);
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
        let pending = self.pending_restore.lock().clone();
        if let Some(mut p) = pending {
            // a restore is queued but has not run yet: that is what the project holds
            p.resize(NUM_SLOTS, SlotConfig::default());
            return p;
        }
        self.collect()
    }

    /// What the slots hold right now, whatever is queued. Calls into the plugins.
    fn collect(&self) -> Vec<SlotConfig> {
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
                    } else if inst.is_single_component() {
                        cfg.ctrl_state.clear(); // its whole state is in comp_state
                    }
                    cfg.pos = SlotPos::from_u8(slot.pos.load(Ordering::Relaxed));
                    cfg.bypass = slot.bypass.load(Ordering::Relaxed);
                    *slot.cfg.lock() = cfg.clone();
                }
                cfg
            })
            .collect()
    }

    /// Restores slots from saved data now. A plugin that can't be loaded (or is not an installed
    /// VST3) keeps its saved config (so saving again doesn't lose it) and shows an error.
    pub fn restore(&self, cfgs: Vec<SlotConfig>) {
        for i in 0..NUM_SLOTS {
            let cfg = cfgs.get(i).cloned().unwrap_or_default();
            // unchanged plugin already loaded (e.g. state re-sent by the host): just apply state
            let same = {
                let cur = self.slots[i].cfg.lock();
                !cfg.path.is_empty() && cur.path == cfg.path && cur.cid == cfg.cid && self.slots[i].loaded.load(Ordering::Acquire)
            };
            if same {
                let inst = self.slots[i].inst.lock().clone();
                if let Some(inst) = inst {
                    inst.set_state(&unb64(&cfg.comp_state), &unb64(&cfg.ctrl_state));
                }
                self.slots[i].pos.store(cfg.pos as u8, Ordering::Relaxed);
                self.slots[i].bypass.store(cfg.bypass, Ordering::Relaxed);
                let mut cur = self.slots[i].cfg.lock();
                (cur.pos, cur.bypass) = (cfg.pos, cfg.bypass);
                cur.comp_state = cfg.comp_state.clone();
                cur.ctrl_state = cfg.ctrl_state.clone();
                continue;
            }
            if cfg.path.is_empty() {
                self.unload(i);
                continue;
            }
            if !is_installed_plugin(Path::new(&cfg.path)) {
                self.fail(i, cfg, "Plugin nicht installiert");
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
                Err(e) => self.fail(i, cfg, &e),
            }
        }
    }

    /// Restore requested by the host (project load). Runs now, unless that would nest into a
    /// running job, come from another thread than the GUI's, or overtake a queued restore.
    pub fn restore_from_host(&self, cfgs: Vec<SlotConfig>) {
        let elsewhere = self.ui_thread.lock().is_some_and(|t| t != std::thread::current().id());
        let queued = self.jobs.lock().iter().any(|j| matches!(j, SlotJob::Restore { .. }));
        // as a job: a plugin's message loop (licence dialog) can't run queued jobs inside it
        let guard = if elsewhere || queued { None } else { self.exclusive() };
        match guard {
            None => self.enqueue(SlotJob::Restore { cfgs, label: None }),
            Some(done) => {
                self.restore(cfgs);
                drop(done);
                self.wake_if_pending();
            }
        }
    }
}

/// Posts one wake-up to the queue window (repeated calls before it ran are folded into one).
fn wake(hwnd: &AtomicIsize, posted: &AtomicBool) {
    #[cfg(windows)]
    {
        let h = hwnd.load(Ordering::Acquire);
        if h != 0 && !posted.swap(true, Ordering::AcqRel) && !super::editor_win::post_wake(h) {
            posted.store(false, Ordering::Release);
        }
    }
    #[cfg(not(windows))]
    let _ = (hwnd, posted);
}

impl Drop for HostSlots {
    fn drop(&mut self) {
        for i in 0..NUM_SLOTS {
            self.unload(i);
        }
        self.wake_hwnd.store(0, Ordering::Release);
    }
}

/// `#[persist]` adapter: plugin states are captured when the host saves.
pub struct SlotsPersist(pub Arc<HostSlots>);

impl Default for SlotsPersist {
    fn default() -> Self {
        SlotsPersist(HostSlots::new_shared())
    }
}

impl<'a> PersistentField<'a, Vec<SlotConfig>> for SlotsPersist {
    fn set(&self, new_value: Vec<SlotConfig>) {
        self.0.restore_from_host(new_value);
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
    fn presets_are_saved_by_a_queued_job() {
        let dir = std::env::temp_dir().join(format!("voxchain-save-job-{}", std::process::id()));
        let slots = HostSlots::default();
        // a plugin that can't be loaded here keeps its saved state, so there is one to write
        let cfg = SlotConfig { path: "/does/not/exist/Gone.vst3".into(), name: "Gone".into(), comp_state: b64(b"abc"), ..Default::default() };
        slots.restore(vec![cfg]);
        slots.take_notices();
        let spec = ChainSpec { name: "Mein Lead".into(), ..Default::default() };
        slots.post(SlotJob::SavePreset { spec: Box::new(spec), dir: dir.clone() });
        // queued before the save ran: must not end up in the preset
        slots.post(SlotJob::Restore { cfgs: Vec::new(), label: None });
        assert!(!dir.exists(), "nothing happens while the GUI draws");
        slots.run_deferred();
        let n = slots.take_notices();
        assert_eq!(n.len(), 1);
        assert!(n[0].ok && n[0].saved_preset.as_deref() == Some("Mein Lead"), "{n:?}");
        let saved = user_presets::list_in(&dir);
        assert_eq!(saved.len(), 1);
        assert_eq!((saved[0].spec.name.as_str(), saved[0].slots[0].name.as_str()), ("Mein Lead", "Gone"));
        assert_eq!(unb64(&saved[0].slots[0].comp_state), b"abc");
        // a folder that can't be created is reported, not swallowed
        let blocked = dir.join("Mein Lead.json").join("x");
        slots.post(SlotJob::SavePreset { spec: Box::default(), dir: blocked });
        slots.run_deferred();
        let n = slots.take_notices();
        assert!(!n[0].ok && n[0].saved_preset.is_none(), "{n:?}");
        std::fs::remove_dir_all(&dir).unwrap();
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

    #[test]
    fn saved_paths_must_be_installed_plugins() {
        assert!(!is_installed_plugin(Path::new("")));
        assert!(!is_installed_plugin(Path::new("relative/Thing.vst3")));
        assert!(!is_installed_plugin(Path::new("//server/share/Evil.vst3")));
        let root = vst3_roots().into_iter().find(|r| r.is_absolute()).unwrap();
        assert!(is_installed_plugin(&root.join("Vendor").join("Good.vst3")));
        assert!(!is_installed_plugin(&root.join("..").join("Evil.vst3")));
        assert!(!is_installed_plugin(&root), "the folder itself is no plugin");
        // picked from the list once: may come back from saved data
        let picked = std::env::temp_dir().join("voxchain-picked").join("Picked.vst3");
        assert!(!is_installed_plugin(&picked));
        approve(&picked);
        assert!(is_installed_plugin(&picked));
        if cfg!(windows) {
            assert!(!is_installed_plugin(Path::new(r"\\server\share\Evil.vst3")));
            assert!(inside(Path::new(r"c:\program files\common files\vst3\a.vst3"), Path::new(r"C:\Program Files\Common Files\VST3")));
        }
    }

    #[test]
    fn broken_slot_fields_fall_back_to_defaults() {
        let v: Vec<SlotConfig> = serde_json::from_str(r#"[{"path":"a.vst3","pos":"sideways","bypass":"yes"},{"path":"b.vst3","pos":"post","bypass":true}]"#).unwrap();
        assert_eq!((v[0].path.as_str(), v[0].pos, v[0].bypass), ("a.vst3", SlotPos::Pre, false));
        assert_eq!((v[1].pos, v[1].bypass), (SlotPos::Post, true));
    }

    #[test]
    fn queued_jobs_run_later_in_order() {
        let slots = HostSlots::new_shared();
        let gone = SlotConfig {
            path: "/nowhere/Gone.vst3".into(),
            name: "Gone".into(),
            bypass: true,
            pos: SlotPos::Post,
            ..Default::default()
        };
        slots.post(SlotJob::Restore { cfgs: vec![gone.clone()], label: Some("Mein Preset".into()) });
        // nothing ran yet, but a save meanwhile already stores the preset's slots
        assert!(!slots.view(0).used);
        assert!(slots.pending());
        assert_eq!(slots.snapshot()[0], gone);
        assert_eq!(slots.snapshot().len(), NUM_SLOTS);
        slots.post(SlotJob::Unload(0));
        slots.run_deferred();
        assert!(!slots.pending());
        assert!(!slots.view(0).used, "unload ran after the restore");
        let notes = slots.take_notices();
        assert_eq!(notes.len(), 1);
        assert!(!notes[0].ok && notes[0].text.contains("1 von 1"), "{notes:?}");
        assert!(slots.take_notices().is_empty());

        // a missing plugin keeps bypass and position for the GUI
        slots.restore_from_host(vec![gone.clone()]);
        let v = slots.view(0);
        assert!(v.used && !v.loaded && v.bypass && v.pos == SlotPos::Post);
        assert!(v.error.unwrap().contains("nicht installiert"));
        assert_eq!(slots.first_free(), Some(1));
        assert_eq!(slots.loaded_names(), vec![]);
    }

    #[test]
    fn host_calls_hold_the_queue_and_jobs_ask_for_a_frame() {
        let slots = HostSlots::new_shared();
        let frames = Arc::new(AtomicU32::new(0));
        let f = frames.clone();
        slots.set_repaint(Arc::new(move || {
            f.fetch_add(1, Ordering::Relaxed);
        }));
        slots.run_deferred();
        assert_eq!(frames.load(Ordering::Relaxed), 0, "nothing ran, no frame");
        let gone = SlotConfig { path: "/nowhere/Gone.vst3".into(), name: "Gone".into(), ..Default::default() };
        // while a job runs (a plugin's message loop), a restore from the host waits in the queue
        let job = slots.exclusive().expect("free");
        assert!(slots.exclusive().is_none());
        slots.restore_from_host(vec![gone.clone()]);
        slots.run_deferred(); // nested: runs nothing
        assert!(!slots.view(0).used && slots.pending());
        drop(job);
        slots.run_deferred();
        assert!(slots.view(0).used && !slots.pending());
        assert_eq!(frames.load(Ordering::Relaxed), 1, "the GUI hears of the finished job");
        // otherwise it runs at once and gives the flag back, like configure
        slots.restore_from_host(vec![]);
        assert!(!slots.view(0).used && !slots.pending());
        slots.configure(48000.0);
        assert!(slots.exclusive().is_some());
    }

    #[test]
    fn latency_before_a_position() {
        let slots = HostSlots::default();
        for (i, (pos, lat)) in [(SlotPos::Post, 2048), (SlotPos::Pre, 100), (SlotPos::Mid, 30)].into_iter().enumerate() {
            slots.slots[i].pos.store(pos as u8, Ordering::Relaxed);
            slots.slots[i].latency.store(lat, Ordering::Relaxed);
            slots.slots[i].loaded.store(true, Ordering::Release);
        }
        assert_eq!(slots.latency(), 2178);
        assert_eq!(SlotPos::ALL.map(|p| slots.latency_before(p)), [0, 100, 130]);
    }

    #[test]
    fn slot_changes_by_the_user_mark_the_project_as_changed() {
        let slots = HostSlots::new_shared();
        let gone = SlotConfig { path: "/nowhere/Gone.vst3".into(), name: "Gone".into(), bypass: true, pos: SlotPos::Post, ..Default::default() };
        // the host loads a project: nothing to save
        slots.restore_from_host(vec![gone.clone()]);
        assert!(!slots.take_dirty());
        // the user changes something: FL has to ask before it closes the project
        slots.set_bypass(0, false);
        assert!(slots.take_dirty() && !slots.take_dirty());
        slots.set_pos(0, SlotPos::Mid);
        assert!(slots.take_dirty());
        slots.post(SlotJob::Unload(0));
        slots.run_deferred();
        assert!(slots.take_dirty());
        // a preset brings its plugins
        slots.post(SlotJob::Restore { cfgs: vec![gone.clone()], label: Some("Lead".into()) });
        slots.run_deferred();
        assert!(slots.take_dirty());
        // a project load that had to wait, and a load that failed
        slots.enqueue(SlotJob::Restore { cfgs: vec![gone], label: None });
        slots.post(SlotJob::Load { path: "/nowhere/Else.vst3".into(), class_name: None, pos: SlotPos::Pre, label: "Else".into() });
        slots.run_deferred();
        assert!(!slots.take_dirty());
    }

    #[test]
    fn knobs_turned_while_bypassed_reach_the_plugin() {
        // needs a built VoxChain bundle, like tests/hosting.rs
        let Some(path) = std::env::var_os("VOXCHAIN_TEST_VST3").map(PathBuf::from) else {
            eprintln!("VOXCHAIN_TEST_VST3 not set, skipping");
            return;
        };
        use vst3::Steinberg::Vst::IEditControllerTrait;
        let gain = |inst: &Instance, set: Option<f64>| {
            let c = inst.controller.as_ref().unwrap();
            let id = (0..unsafe { c.getParameterCount() })
                .find_map(|i| unsafe {
                    let mut info = std::mem::zeroed::<vst3::Steinberg::Vst::ParameterInfo>();
                    c.getParameterInfo(i, &mut info);
                    (crate::host::com::read_wstr(&info.title) == "Output Gain").then_some(info.id)
                })
                .expect("Output Gain");
            if let Some(v) = set {
                inst.edits.push(id, v);
            }
            unsafe { c.getParamNormalized(id) }
        };
        let slots = HostSlots::new_shared();
        slots.configure(48000.0);
        slots.load(0, &path, None, SlotPos::Post).expect("load");
        slots.set_bypass(0, true);
        let inst = slots.slots[0].inst.lock().clone().unwrap();
        let t = Transport { sample_rate: 48000.0, tempo: 120.0, ..Default::default() };
        let run = |x: f32| {
            let (mut l, mut r) = ([x; 64], [x; 64]);
            slots.process(SlotPos::Post, &mut l, &mut r, &t, 0);
            l
        };
        let lat = slots.latency() as usize;
        for _ in 0..(lat / 64 + 2) {
            run(0.25);
        }
        gain(&inst, Some(0.1));
        // the bypassed slot stays a plain delay while the plugin takes the change
        assert!(run(0.25).iter().all(|v| *v == 0.25));
        let saved = slots.snapshot();
        let again = Instance::create(&path, unhex(&saved[0].cid), None).expect("create");
        again.set_state(&unb64(&saved[0].comp_state), &unb64(&saved[0].ctrl_state));
        assert!((gain(&again, None) - 0.1).abs() < 0.01, "saved {}", gain(&again, None));
    }

    #[test]
    fn latency_request_survives_quiet_calls() {
        use crate::host::com::LATENCY_FLAG;
        let Some(path) = std::env::var_os("VOXCHAIN_TEST_VST3").map(PathBuf::from) else {
            eprintln!("VOXCHAIN_TEST_VST3 not set, skipping");
            return;
        };
        let inst = Instance::create(&path, None, None).expect("create");
        inst.activate(48000.0, 64).expect("activate");
        // the plugin reported a new latency that the audio thread has not read yet; calls that
        // don't read it again (VoxChain stops, the host resets) must leave the request
        inst.restart.fetch_or(LATENCY_FLAG, Ordering::AcqRel);
        inst.reset_processing();
        inst.set_processing(false);
        inst.set_processing(true);
        assert_ne!(inst.restart.load(Ordering::Acquire) & LATENCY_FLAG, 0);
    }

    #[test]
    fn hosted_voxchain_bypass_keeps_latency() {
        // needs a built VoxChain bundle, like tests/hosting.rs
        let Some(path) = std::env::var_os("VOXCHAIN_TEST_VST3").map(PathBuf::from) else {
            eprintln!("VOXCHAIN_TEST_VST3 not set, skipping");
            return;
        };
        let slots = HostSlots::new_shared();
        slots.configure(48000.0);
        slots.load(0, &path, None, SlotPos::Post).expect("load");
        let lat = slots.latency() as usize;
        assert!(lat > 0, "VoxChain reports its limiter look-ahead");
        let t = Transport { sample_rate: 48000.0, tempo: 120.0, ..Default::default() };
        let run = |slots: &HostSlots| -> Vec<f32> {
            let mut out = Vec::new();
            for b in 0..((lat + 640) / 64) {
                let mut l = [0.0f32; 64];
                let mut r = [0.0f32; 64];
                if b == 0 {
                    l[0] = 0.5;
                    r[0] = 0.5;
                }
                slots.process(SlotPos::Post, &mut l, &mut r, &t, 0);
                out.extend_from_slice(&l);
            }
            out
        };
        slots.set_bypass(0, true);
        assert!(!slots.active_at(SlotPos::Post) && slots.runs_at(SlotPos::Post), "a bypassed slot still delays");
        assert_eq!(slots.latency() as usize, lat, "bypass keeps the latency");
        // flush, then an impulse comes out exactly `lat` samples later
        run(&slots);
        let out = run(&slots);
        let peak = out.iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap();
        assert_eq!(peak.0, lat);
        assert!((peak.1 - 0.5).abs() < 1e-6);
        // a queued preset save asks the running plugin for its state
        let dir = std::env::temp_dir().join(format!("voxchain-save-hosted-{}", std::process::id()));
        slots.post(SlotJob::SavePreset { spec: Box::new(ChainSpec { name: "Live".into(), ..Default::default() }), dir: dir.clone() });
        slots.run_deferred();
        let saved = user_presets::list_in(&dir);
        assert!(saved[0].slots[0].bypass && !saved[0].slots[0].comp_state.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
        // the host's reset reaches the plugin and the delay
        slots.reset();
        slots.deactivate();
        slots.configure(48000.0);
        assert_eq!(slots.latency() as usize, lat);
        slots.unload(0);
        assert_eq!(slots.latency(), 0);
    }
}
