//! One hosted VST3 plugin: creation, bus setup, activation, audio processing and state.
//!
//! `Instance` holds the COM objects and is shared (GUI thread: state, editor, parameters).
//! `Processor` owns the audio buffers and is only used by the audio thread.

use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{ComPtr, ComWrapper};

use super::com::{guid, EditQueue, Handler, HostApp, MemStream, ParamChanges, Waker, LATENCY_FLAG, RELOAD_FLAGS};
use super::module::{self, Module};

/// How the host runs VoxChain right now; hosted plugins get the same (an export is `Offline`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HostMode {
    #[default]
    Realtime,
    Prefetch,
    Offline,
}

impl HostMode {
    fn vst3(self) -> i32 {
        (match self {
            HostMode::Realtime => ProcessModes_::kRealtime,
            HostMode::Prefetch => ProcessModes_::kPrefetch,
            HostMode::Offline => ProcessModes_::kOffline,
        }) as i32
    }

    fn from_u8(v: u8) -> HostMode {
        match v {
            1 => HostMode::Prefetch,
            2 => HostMode::Offline,
            _ => HostMode::Realtime,
        }
    }
}

pub struct Instance {
    pub name: String,
    pub vendor: String,
    pub cid: [u8; 16],
    pub path: PathBuf,
    pub component: ComPtr<IComponent>,
    pub processor: ComPtr<IAudioProcessor>,
    pub controller: Option<ComPtr<IEditController>>,
    separate_controller: bool,
    connection: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    host: ComWrapper<HostApp>,
    handler: ComWrapper<Handler>,
    pub edits: Arc<EditQueue>,
    pub dirty: Arc<AtomicBool>,
    pub restart: Arc<AtomicU32>,
    /// channel count per audio bus (main bus first)
    pub in_buses: Vec<usize>,
    pub out_buses: Vec<usize>,
    active: AtomicBool,
    processing: AtomicBool,
    /// sample rate and mode of the current activation
    setup: Mutex<Option<(f64, HostMode)>>,
    mode: AtomicU8,
    wake: Arc<Mutex<Option<Waker>>>,
    /// last field: the library has to outlive all of the plugin's objects above
    pub module: Arc<Module>,
}

// All COM objects of a VST3 plugin may be called from several threads by contract
// (audio thread: processor; UI thread: controller, state).
unsafe impl Send for Instance {}
unsafe impl Sync for Instance {}

impl Instance {
    /// Loads the module at `path` and creates the effect class `cid` (or the one named
    /// `class_name`, or the first audio effect in the module).
    pub fn create(path: &Path, cid: Option<[u8; 16]>, class_name: Option<&str>) -> Result<Instance, String> {
        let module = module::load(path)?;
        let all = module.classes();
        let effects: Vec<_> = all.iter().filter(|c| c.is_audio_effect()).cloned().collect();
        let class = match (cid, class_name) {
            (Some(c), _) => all.iter().find(|x| x.cid == c).cloned(),
            (None, Some(n)) => effects.iter().find(|x| x.name.eq_ignore_ascii_case(n)).cloned().or_else(|| effects.first().cloned()),
            _ => effects.first().cloned(),
        }
        .ok_or_else(|| "Kein Audio-Effekt in dieser Datei (Instrument?)".to_string())?;

        let component: ComPtr<IComponent> =
            module.create(&class.cid).ok_or_else(|| "Plugin lässt sich nicht erzeugen".to_string())?;
        let host = ComWrapper::new(HostApp);
        let host_unknown = host.as_com_ref::<IHostApplication>().unwrap().as_ptr() as *mut FUnknown;
        if unsafe { component.initialize(host_unknown) } != kResultOk {
            return Err("Plugin-Initialisierung fehlgeschlagen".into());
        }
        let processor = match component.cast::<IAudioProcessor>() {
            Some(p) => p,
            None => {
                unsafe { component.terminate() };
                return Err("Kein Audio-Prozessor im Plugin".into());
            }
        };

        let edits = Arc::new(EditQueue::default());
        let dirty = Arc::new(AtomicBool::new(false));
        let restart = Arc::new(AtomicU32::new(0));
        let wake = Arc::new(Mutex::new(None));
        let handler = ComWrapper::new(Handler { edits: edits.clone(), dirty: dirty.clone(), restart: restart.clone(), wake: wake.clone() });

        // from here on Drop cleans up
        let mut inst = Instance {
            name: class.name.clone(),
            vendor: class.vendor.clone(),
            cid: class.cid,
            path: path.to_path_buf(),
            component,
            processor,
            controller: None,
            separate_controller: false,
            connection: None,
            host,
            handler,
            edits,
            dirty,
            restart,
            in_buses: Vec::new(),
            out_buses: Vec::new(),
            active: AtomicBool::new(false),
            processing: AtomicBool::new(false),
            setup: Mutex::new(None),
            mode: AtomicU8::new(0),
            wake,
            module,
        };
        inst.setup_controller();
        inst.setup_buses()?;
        Ok(inst)
    }

    fn host_unknown(&self) -> *mut FUnknown {
        self.host.as_com_ref::<IHostApplication>().unwrap().as_ptr() as *mut FUnknown
    }

    fn setup_controller(&mut self) {
        unsafe {
            if let Some(c) = self.component.cast::<IEditController>() {
                // single-component plugin: processor and controller are the same object
                self.controller = Some(c);
                self.separate_controller = false;
            } else {
                let mut t: TUID = [0; 16];
                if self.component.getControllerClassId(&mut t) == kResultOk && guid(&t) != [0u8; 16] {
                    if let Some(c) = self.module.create::<IEditController>(&guid(&t)) {
                        if c.initialize(self.host_unknown()) == kResultOk {
                            self.controller = Some(c);
                            self.separate_controller = true;
                        }
                    }
                }
            }
            let Some(ctrl) = &self.controller else { return };
            let h = self.handler.as_com_ref::<IComponentHandler>().unwrap().as_ptr();
            ctrl.setComponentHandler(h);
            if self.separate_controller {
                if let (Some(a), Some(b)) = (self.component.cast::<IConnectionPoint>(), ctrl.cast::<IConnectionPoint>()) {
                    a.connect(b.as_ptr());
                    b.connect(a.as_ptr());
                    self.connection = Some((a, b));
                }
            }
            // a separate controller starts from the processor's current state
            if self.separate_controller {
                let s = MemStream::with_data(Vec::new());
                let sp = s.as_com_ref::<IBStream>().unwrap().as_ptr();
                if self.component.getState(sp) == kResultOk {
                    s.rewind();
                    ctrl.setComponentState(sp);
                }
            }
        }
    }

    fn setup_buses(&mut self) -> Result<(), String> {
        unsafe {
            let audio = MediaTypes_::kAudio as MediaType;
            let (inp, outp) = (BusDirections_::kInput as BusDirection, BusDirections_::kOutput as BusDirection);
            let n_in = self.component.getBusCount(audio, inp).max(0);
            let n_out = self.component.getBusCount(audio, outp).max(0);
            if n_out < 1 {
                return Err("Plugin hat keinen Audio-Ausgang".into());
            }
            if self.processor.canProcessSampleSize(SymbolicSampleSizes_::kSample32 as i32) != kResultTrue {
                return Err("Plugin kann kein 32-Bit-Audio".into());
            }
            let current = |dir: BusDirection, n: i32| -> Vec<SpeakerArrangement> {
                (0..n)
                    .map(|i| {
                        let mut a: SpeakerArrangement = 0;
                        self.processor.getBusArrangement(dir, i, &mut a);
                        a
                    })
                    .collect()
            };
            let mut ins = current(inp, n_in);
            let mut outs = current(outp, n_out);
            for main in [SpeakerArr::kStereo, SpeakerArr::kMono] {
                if n_in > 0 {
                    ins[0] = main;
                }
                outs[0] = main;
                let r = self.processor.setBusArrangements(
                    if n_in > 0 { ins.as_mut_ptr() } else { ptr::null_mut() },
                    n_in,
                    outs.as_mut_ptr(),
                    n_out,
                );
                if r == kResultOk {
                    break;
                }
            }
            // only the main buses carry audio, sidechains stay off
            for i in 0..n_in {
                self.component.activateBus(audio, inp, i, (i == 0) as TBool);
            }
            for i in 0..n_out {
                self.component.activateBus(audio, outp, i, (i == 0) as TBool);
            }
            let channels = |dir: BusDirection, n: i32| -> Vec<usize> {
                (0..n)
                    .map(|i| {
                        let mut info: BusInfo = std::mem::zeroed();
                        if self.component.getBusInfo(audio, dir, i, &mut info) == kResultOk {
                            info.channelCount.clamp(0, 32) as usize
                        } else {
                            0
                        }
                    })
                    .collect()
            };
            self.in_buses = channels(inp, n_in);
            self.out_buses = channels(outp, n_out);
            if self.out_buses.first().copied().unwrap_or(0) == 0 {
                return Err("Plugin-Ausgang hat keine Kanäle".into());
            }
        }
        Ok(())
    }

    /// Runs `f` and forgets the restart requests the plugin makes meanwhile: they answer our own
    /// calls (a plugin that re-reports its latency on every activation would otherwise restart
    /// VoxChain, which re-activates the plugin, and so on). Requests made before stay, the
    /// latency too: not every caller reads it again (setProcessing, the host's reset), and the
    /// audio thread reads it once more at worst.
    fn quietly<R>(&self, f: impl FnOnce() -> R) -> R {
        let before = self.restart.swap(0, Ordering::AcqRel);
        let r = f();
        self.restart.store(before, Ordering::Release);
        r
    }

    /// Forgets every restart request made so far (right after VoxChain set the plugin up).
    pub fn swallow_restart(&self) {
        self.restart.store(0, Ordering::Release);
    }

    /// Prepares for processing and starts it. Safe to call again (sample rate change).
    pub fn activate(&self, sample_rate: f64, max_block: usize) -> Result<(), String> {
        self.activate_with(sample_rate, max_block, HostMode::Realtime)?;
        self.set_processing(true);
        Ok(())
    }

    /// `setupProcessing` + `setActive(true)`; processing is started separately.
    pub fn activate_with(&self, sample_rate: f64, max_block: usize, mode: HostMode) -> Result<(), String> {
        self.quietly(|| {
            self.deactivate();
            unsafe {
                let mut setup = ProcessSetup {
                    processMode: mode.vst3(),
                    symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
                    maxSamplesPerBlock: max_block as i32,
                    sampleRate: sample_rate,
                };
                if self.processor.setupProcessing(&mut setup) != kResultOk {
                    return Err("Plugin lehnt die Sample-Rate ab".to_string());
                }
                if self.component.setActive(1) != kResultOk {
                    return Err("Plugin lässt sich nicht aktivieren".to_string());
                }
            }
            self.mode.store(mode as u8, Ordering::Relaxed);
            *self.setup.lock() = Some((sample_rate, mode));
            self.active.store(true, Ordering::Release);
            Ok(())
        })
    }

    /// Whether the plugin is active for exactly this sample rate and mode.
    pub fn is_active_at(&self, sample_rate: f64, mode: HostMode) -> bool {
        self.is_active() && *self.setup.lock() == Some((sample_rate, mode))
    }

    /// `setProcessing`, only when the state changes. Any thread.
    pub fn set_processing(&self, on: bool) {
        if !self.is_active() || self.processing.load(Ordering::Acquire) == on {
            return;
        }
        self.quietly(|| unsafe {
            self.processor.setProcessing(on as TBool);
        });
        self.processing.store(on, Ordering::Release);
    }

    /// Clears the plugin's audio memory (reverb tails, delay lines): processing off and on again,
    /// which VST3 plugins treat as a reset. Any thread.
    pub fn reset_processing(&self) {
        if self.is_active() && self.processing.load(Ordering::Acquire) {
            self.quietly(|| unsafe {
                self.processor.setProcessing(0);
                self.processor.setProcessing(1);
            });
        }
    }

    pub fn deactivate(&self) {
        if self.active.swap(false, Ordering::AcqRel) {
            unsafe {
                if self.processing.swap(false, Ordering::AcqRel) {
                    self.processor.setProcessing(0);
                }
                self.component.setActive(0);
            }
            *self.setup.lock() = None;
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn is_processing(&self) -> bool {
        self.processing.load(Ordering::Acquire)
    }

    pub fn latency(&self) -> u32 {
        unsafe { self.processor.getLatencySamples() }
    }

    /// Whether the plugin asked to be set up again (`kIoChanged`/`kReloadComponent`); clears it.
    pub fn take_reload(&self) -> bool {
        self.restart.fetch_and(!RELOAD_FLAGS, Ordering::AcqRel) & RELOAD_FLAGS != 0
    }

    /// Called (from the plugin's thread) when it asks for something the main thread must do.
    pub fn set_waker(&self, wake: Option<Waker>) {
        *self.wake.lock() = wake;
    }

    pub fn is_single_component(&self) -> bool {
        self.controller.is_some() && !self.separate_controller
    }

    /// (processor state, controller state). A single-component plugin (processor and controller
    /// are one object) has its whole state in the first part.
    pub fn get_state(&self) -> (Vec<u8>, Vec<u8>) {
        unsafe {
            let cs = MemStream::with_data(Vec::new());
            let ok = self.component.getState(cs.as_com_ref::<IBStream>().unwrap().as_ptr()) == kResultOk;
            let comp = if ok { cs.data() } else { Vec::new() };
            let mut ctrl = Vec::new();
            if let Some(c) = self.controller.as_ref().filter(|_| self.separate_controller) {
                let ks = MemStream::with_data(Vec::new());
                if c.getState(ks.as_com_ref::<IBStream>().unwrap().as_ptr()) == kResultOk {
                    ctrl = ks.data();
                }
            }
            (comp, ctrl)
        }
    }

    pub fn set_state(&self, comp: &[u8], ctrl: &[u8]) {
        unsafe {
            if !comp.is_empty() {
                let s = MemStream::with_data(comp.to_vec());
                let sp = s.as_com_ref::<IBStream>().unwrap().as_ptr();
                self.component.setState(sp);
                if let Some(c) = self.controller.as_ref().filter(|_| self.separate_controller) {
                    s.rewind();
                    c.setComponentState(sp);
                }
            }
            if !ctrl.is_empty() {
                if let Some(c) = self.controller.as_ref().filter(|_| self.separate_controller) {
                    let s = MemStream::with_data(ctrl.to_vec());
                    c.setState(s.as_com_ref::<IBStream>().unwrap().as_ptr());
                }
            }
        }
    }

    pub fn has_editor(&self) -> bool {
        self.controller.is_some()
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.deactivate();
        unsafe {
            if let Some((a, b)) = self.connection.take() {
                a.disconnect(b.as_ptr());
                b.disconnect(a.as_ptr());
            }
            if let Some(c) = self.controller.take() {
                c.setComponentHandler(ptr::null_mut());
                if self.separate_controller {
                    c.terminate();
                }
            }
            self.component.terminate();
        }
    }
}

/// Host transport info passed on to hosted plugins.
#[derive(Clone, Copy, Debug, Default)]
pub struct Transport {
    pub sample_rate: f64,
    pub tempo: f64,
    pub playing: bool,
    pub pos_samples: Option<i64>,
    pub pos_beats: Option<f64>,
    pub bar_start_beats: Option<f64>,
    pub time_sig: Option<(i32, i32)>,
    /// latency in front of the plugin (samples): the audio it gets lags behind the host's
    /// position by this much
    pub behind: u32,
}

impl Transport {
    /// What the plugin is told, `offset` samples into the host's buffer: the song position of
    /// the audio it gets, so a tempo-synced plugin stays on the beat. Never negative unless the
    /// host's position is (count-in): not every plugin can handle that.
    fn context(&self, offset: usize) -> ProcessContext {
        let mut ctx: ProcessContext = unsafe { std::mem::zeroed() };
        ctx.sampleRate = self.sample_rate;
        ctx.tempo = self.tempo;
        let mut state = ProcessContext_::StatesAndFlags_::kTempoValid;
        if self.playing {
            state |= ProcessContext_::StatesAndFlags_::kPlaying;
        }
        let behind = if self.playing { self.behind } else { 0 };
        if let Some(p) = self.pos_samples {
            let host = p + offset as i64;
            let at = host - behind as i64;
            ctx.projectTimeSamples = if host >= 0 { at.max(0) } else { at };
            ctx.continousTimeSamples = ctx.projectTimeSamples;
        }
        let beats = |samples: f64| samples / self.sample_rate.max(1.0) * self.tempo / 60.0;
        if let Some(b) = self.pos_beats {
            let host = b + beats(offset as f64);
            let at = host - beats(behind as f64);
            ctx.projectTimeMusic = if host >= 0.0 { at.max(0.0) } else { at };
            state |= ProcessContext_::StatesAndFlags_::kProjectTimeMusicValid;
        }
        let (num, den) = self.time_sig.unwrap_or((4, 4));
        ctx.timeSigNumerator = num;
        ctx.timeSigDenominator = den;
        state |= ProcessContext_::StatesAndFlags_::kTimeSigValid;
        if let Some(b) = self.bar_start_beats {
            // the audio may still belong to the bar before
            let bar = 4.0 * num as f64 / den.max(1) as f64;
            let early = b - ctx.projectTimeMusic;
            ctx.barPositionMusic = if self.pos_beats.is_some() && behind > 0 && early > 0.0 && bar > 0.0 { b - (early / bar).ceil() * bar } else { b };
            state |= ProcessContext_::StatesAndFlags_::kBarPositionValid;
        }
        #[allow(clippy::unnecessary_cast)] // the flags are i32 on Windows
        let state = state as u32;
        ctx.state = state;
        ctx
    }
}

/// Audio-thread side of a hosted plugin.
pub struct Processor {
    pub inst: Arc<Instance>,
    /// latency as last reported by the plugin (read by the slot manager)
    pub latency: Arc<AtomicU32>,
    /// set when the plugin's own window changed its state (VoxChain tells the host)
    pub dirty_sink: Option<Arc<AtomicBool>>,
    max: usize,
    in_bufs: Vec<Vec<Vec<f32>>>,
    out_bufs: Vec<Vec<Vec<f32>>>,
    // channel pointer arrays the AudioBusBuffers point into (must outlive them)
    _in_ptrs: Vec<Vec<*mut f32>>,
    _out_ptrs: Vec<Vec<*mut f32>>,
    in_abb: Vec<AudioBusBuffers>,
    out_abb: Vec<AudioBusBuffers>,
    in_changes: ComWrapper<ParamChanges>,
    out_changes: ComWrapper<ParamChanges>,
    /// test helper: pass the main input bus alone, like a host that leaves the sidechain out
    main_input_only: bool,
    /// the input of the last blocks (ring), so a bypassed slot can delay its signal by the
    /// plugin's latency: switching bypass then doesn't change VoxChain's latency
    dry: Vec<[f32; 2]>,
    dry_pos: usize,
    /// the last block was bypassed: the plugin was not called and still holds old audio
    was_bypassed: bool,
}

// Only ever used by one thread at a time (behind the slot's mutex).
unsafe impl Send for Processor {}

impl Processor {
    pub fn new(inst: Arc<Instance>, max_block: usize) -> Processor {
        let alloc = |buses: &[usize]| -> Vec<Vec<Vec<f32>>> {
            buses.iter().map(|&ch| (0..ch).map(|_| vec![0.0f32; max_block]).collect()).collect()
        };
        let mut in_bufs = alloc(&inst.in_buses);
        let mut out_bufs = alloc(&inst.out_buses);
        let ptrs = |bufs: &mut Vec<Vec<Vec<f32>>>| -> Vec<Vec<*mut f32>> {
            bufs.iter_mut().map(|bus| bus.iter_mut().map(|c| c.as_mut_ptr()).collect()).collect()
        };
        let mut in_ptrs = ptrs(&mut in_bufs);
        let mut out_ptrs = ptrs(&mut out_bufs);
        let abb = |p: &mut Vec<Vec<*mut f32>>, silent_aux: bool| -> Vec<AudioBusBuffers> {
            p.iter_mut()
                .enumerate()
                .map(|(i, ch)| AudioBusBuffers {
                    numChannels: ch.len() as i32,
                    silenceFlags: if silent_aux && i > 0 && ch.len() < 64 { (1u64 << ch.len()) - 1 } else { 0 },
                    __field0: AudioBusBuffers__type0 { channelBuffers32: ch.as_mut_ptr() },
                })
                .collect()
        };
        let in_abb = abb(&mut in_ptrs, true);
        let out_abb = abb(&mut out_ptrs, false);
        let lat = inst.latency();
        let latency = Arc::new(AtomicU32::new(lat));
        // room for the latency plus one block; more than a second is rare, so that is the minimum
        // (a plugin that later reports more than fits is delayed by as much as fits)
        let ring = (lat as usize + max_block).max(1 << 16);
        Processor {
            inst,
            latency,
            dirty_sink: None,
            max: max_block,
            in_bufs,
            out_bufs,
            _in_ptrs: in_ptrs,
            _out_ptrs: out_ptrs,
            in_abb,
            out_abb,
            in_changes: ParamChanges::new(64),
            out_changes: ParamChanges::new(64),
            main_input_only: false,
            dry: vec![[0.0; 2]; ring],
            dry_pos: 0,
            was_bypassed: false,
        }
    }

    /// Picks up what the plugin reported since the last block: a new latency, a changed state.
    fn poll_plugin(&mut self) {
        if self.inst.restart.load(Ordering::Relaxed) & LATENCY_FLAG != 0
            && self.inst.restart.fetch_and(!LATENCY_FLAG, Ordering::AcqRel) & LATENCY_FLAG != 0
        {
            self.latency.store(self.inst.latency(), Ordering::Relaxed);
        }
        if self.inst.dirty.load(Ordering::Relaxed) && self.inst.dirty.swap(false, Ordering::AcqRel) {
            if let Some(d) = &self.dirty_sink {
                d.store(true, Ordering::Release);
            }
        }
    }

    /// Bypassed slot: the input comes out delayed by the plugin's latency.
    pub fn process_bypassed(&mut self, l: &mut [f32], r: &mut [f32], t: &Transport, offset: usize) {
        // knobs turned in the plugin's window reach it only through a process call; without one
        // they would be missing in a project saved now (what comes out is thrown away)
        if self.inst.edits.waiting() {
            self.call_plugin(l, r, t, offset);
        }
        self.poll_plugin();
        self.was_bypassed = true;
        let n = l.len().min(r.len());
        let cap = self.dry.len();
        let lat = (self.latency.load(Ordering::Relaxed) as usize).min(cap - 1);
        for k in 0..n {
            let w = (self.dry_pos + k) % cap;
            self.dry[w] = [l[k], r[k]];
            let [a, b] = self.dry[(w + cap - lat) % cap];
            l[k] = a;
            r[k] = b;
        }
        self.dry_pos = (self.dry_pos + n) % cap;
    }

    /// Host reset (stop, loop, jump): the plugin and the bypass delay forget the old audio.
    pub fn reset(&mut self) {
        self.inst.reset_processing();
        self.dry.iter_mut().for_each(|v| *v = [0.0; 2]);
    }

    /// Test helper: audio for the first auxiliary (sidechain) input of the next process calls.
    #[doc(hidden)]
    pub fn set_sidechain(&mut self, l: &[f32], r: &[f32]) {
        if let (Some(bus), Some(abb)) = (self.in_bufs.get_mut(1), self.in_abb.get_mut(1)) {
            for (ch, src) in bus.iter_mut().zip([l, r]) {
                let n = src.len().min(ch.len());
                ch[..n].copy_from_slice(&src[..n]);
            }
            abb.silenceFlags = 0;
        }
    }

    /// Test helper: pass only the main input bus (`numInputs = 1`).
    #[doc(hidden)]
    pub fn set_main_input_only(&mut self, on: bool) {
        self.main_input_only = on;
    }

    /// Processes `l`/`r` in place (`offset` = position inside the host buffer, for the transport).
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], t: &Transport, offset: usize) {
        let n = l.len().min(r.len()).min(self.max);
        if n == 0 || !self.inst.is_active() {
            return;
        }
        // back from bypass: what the plugin buffered before (delay lines, a reverb tail) is old
        if std::mem::take(&mut self.was_bypassed) {
            self.inst.reset_processing();
        }
        // keep the bypass delay filled, so switching to bypass continues smoothly
        let cap = self.dry.len();
        for k in 0..n {
            self.dry[(self.dry_pos + k) % cap] = [l[k], r[k]];
        }
        self.dry_pos = (self.dry_pos + n) % cap;
        let ok = self.call_plugin(l, r, t, offset);

        self.poll_plugin();
        if !ok {
            return; // keep the dry signal
        }
        let main_out = self.inst.out_buses.first().copied().unwrap_or(0);
        let (a, b) = if main_out >= 2 { (0, 1) } else { (0, 0) };
        if main_out >= 1 {
            // a misbehaving plugin must not poison VoxChain's filters with NaN/Inf
            let clean = |v: f32| if v.is_finite() { v.clamp(-8.0, 8.0) } else { 0.0 };
            for k in 0..n {
                l[k] = clean(self.out_bufs[0][a][k]);
                r[k] = clean(self.out_bufs[0][b][k]);
            }
        }
    }

    /// One process call with `l`/`r` as the main input and the waiting edits; the result is in
    /// `out_bufs`. False if the plugin is not active or refused.
    fn call_plugin(&mut self, l: &[f32], r: &[f32], t: &Transport, offset: usize) -> bool {
        let n = l.len().min(r.len()).min(self.max);
        if n == 0 || !self.inst.is_active() {
            return false;
        }
        let main_in = self.inst.in_buses.first().copied().unwrap_or(0);
        if main_in == 1 {
            for i in 0..n {
                self.in_bufs[0][0][i] = 0.5 * (l[i] + r[i]);
            }
        } else if main_in >= 2 {
            self.in_bufs[0][0][..n].copy_from_slice(&l[..n]);
            self.in_bufs[0][1][..n].copy_from_slice(&r[..n]);
        }

        self.in_changes.clear();
        let changes = &self.in_changes;
        // what doesn't fit into this block's 64 queues follows in the next block
        self.inst.edits.drain(|id, v| changes.add(id, v));
        self.out_changes.clear();

        let mut ctx = t.context(offset);

        let mut data = ProcessData {
            processMode: HostMode::from_u8(self.inst.mode.load(Ordering::Relaxed)).vst3(),
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            numSamples: n as i32,
            numInputs: if self.main_input_only { self.in_abb.len().min(1) } else { self.in_abb.len() } as i32,
            numOutputs: self.out_abb.len() as i32,
            inputs: if self.in_abb.is_empty() { ptr::null_mut() } else { self.in_abb.as_mut_ptr() },
            outputs: self.out_abb.as_mut_ptr(),
            inputParameterChanges: self.in_changes.as_com_ref::<IParameterChanges>().unwrap().as_ptr(),
            outputParameterChanges: self.out_changes.as_com_ref::<IParameterChanges>().unwrap().as_ptr(),
            inputEvents: ptr::null_mut(),
            outputEvents: ptr::null_mut(),
            processContext: &mut ctx,
        };
        unsafe { self.inst.processor.process(&mut data) == kResultOk }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_behind_a_latency_get_the_position_of_their_audio() {
        // 120 BPM, 48 kHz: 24000 samples per beat; bar 3 starts at beat 8
        let t = Transport { sample_rate: 48_000.0, tempo: 120.0, playing: true, pos_samples: Some(192_000), pos_beats: Some(8.0), bar_start_beats: Some(8.0), time_sig: Some((4, 4)), behind: 0 };
        let c = t.context(2400);
        assert_eq!((c.projectTimeSamples, c.projectTimeMusic, c.barPositionMusic), (194_400, 8.1, 8.0));
        // half a beat of latency in front (Tune, other slots): still in the bar before
        let late = Transport { behind: 12_000, ..t };
        let c = late.context(2400);
        assert_eq!((c.projectTimeSamples, c.barPositionMusic), (182_400, 4.0));
        assert!((c.projectTimeMusic - 7.6).abs() < 1e-9);
        // start of the song: not negative, unless the host counts in
        let c = Transport { pos_samples: Some(0), pos_beats: Some(0.0), bar_start_beats: Some(0.0), ..late }.context(64);
        assert_eq!((c.projectTimeSamples, c.projectTimeMusic, c.barPositionMusic), (0, 0.0, 0.0));
        let c = Transport { pos_samples: Some(-24_000), pos_beats: Some(-1.0), bar_start_beats: Some(-4.0), ..late }.context(0);
        assert_eq!((c.projectTimeSamples, c.projectTimeMusic, c.barPositionMusic), (-36_000, -1.5, -4.0));
        // standing still there is nothing to line up
        assert_eq!(Transport { playing: false, ..late }.context(0).projectTimeSamples, 192_000);
    }
}
