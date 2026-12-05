//! One hosted VST3 plugin: creation, bus setup, activation, audio processing and state.
//!
//! `Instance` holds the COM objects and is shared (GUI thread: state, editor, parameters).
//! `Processor` owns the audio buffers and is only used by the audio thread.

use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{ComPtr, ComWrapper};

use super::com::{guid, EditQueue, Handler, HostApp, MemStream, ParamChanges};
use super::module::{self, Module};

pub struct Instance {
    pub name: String,
    pub vendor: String,
    pub cid: [u8; 16],
    pub path: PathBuf,
    pub module: Arc<Module>,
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
        let handler = ComWrapper::new(Handler { edits: edits.clone(), dirty: dirty.clone(), restart: restart.clone() });

        // from here on Drop cleans up
        let mut inst = Instance {
            name: class.name.clone(),
            vendor: class.vendor.clone(),
            cid: class.cid,
            path: path.to_path_buf(),
            module,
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
            // controller starts from the processor's current state
            let s = MemStream::with_data(Vec::new());
            let sp = s.as_com_ref::<IBStream>().unwrap().as_ptr();
            if self.component.getState(sp) == kResultOk {
                s.rewind();
                ctrl.setComponentState(sp);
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

    /// Prepares for processing. Safe to call again (sample rate change).
    pub fn activate(&self, sample_rate: f64, max_block: usize) -> Result<(), String> {
        self.deactivate();
        unsafe {
            let mut setup = ProcessSetup {
                processMode: ProcessModes_::kRealtime as i32,
                symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
                maxSamplesPerBlock: max_block as i32,
                sampleRate: sample_rate,
            };
            if self.processor.setupProcessing(&mut setup) != kResultOk {
                return Err("Plugin lehnt die Sample-Rate ab".into());
            }
            if self.component.setActive(1) != kResultOk {
                return Err("Plugin lässt sich nicht aktivieren".into());
            }
            self.processor.setProcessing(1);
        }
        self.active.store(true, Ordering::Release);
        Ok(())
    }

    pub fn deactivate(&self) {
        if self.active.swap(false, Ordering::AcqRel) {
            unsafe {
                self.processor.setProcessing(0);
                self.component.setActive(0);
            }
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn latency(&self) -> u32 {
        unsafe { self.processor.getLatencySamples() }
    }

    /// (processor state, controller state)
    pub fn get_state(&self) -> (Vec<u8>, Vec<u8>) {
        unsafe {
            let cs = MemStream::with_data(Vec::new());
            let ok = self.component.getState(cs.as_com_ref::<IBStream>().unwrap().as_ptr()) == kResultOk;
            let comp = if ok { cs.data() } else { Vec::new() };
            let mut ctrl = Vec::new();
            if let Some(c) = &self.controller {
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
                if let Some(c) = &self.controller {
                    s.rewind();
                    c.setComponentState(sp);
                }
            }
            if !ctrl.is_empty() {
                if let Some(c) = &self.controller {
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
}

/// Audio-thread side of a hosted plugin.
pub struct Processor {
    pub inst: Arc<Instance>,
    /// latency as last reported by the plugin (read by the slot manager)
    pub latency: Arc<AtomicU32>,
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
        let latency = Arc::new(AtomicU32::new(inst.latency()));
        Processor {
            inst,
            latency,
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
        }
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
        self.inst.edits.drain(|id, v| changes.add(id, v));
        self.out_changes.clear();

        let mut ctx: ProcessContext = unsafe { std::mem::zeroed() };
        ctx.sampleRate = t.sample_rate;
        ctx.tempo = t.tempo;
        let mut state = ProcessContext_::StatesAndFlags_::kTempoValid;
        if t.playing {
            state |= ProcessContext_::StatesAndFlags_::kPlaying;
        }
        if let Some(p) = t.pos_samples {
            ctx.projectTimeSamples = p + offset as i64;
            ctx.continousTimeSamples = ctx.projectTimeSamples;
        }
        if let Some(b) = t.pos_beats {
            ctx.projectTimeMusic = b + offset as f64 / t.sample_rate.max(1.0) * t.tempo / 60.0;
            state |= ProcessContext_::StatesAndFlags_::kProjectTimeMusicValid;
        }
        if let Some(b) = t.bar_start_beats {
            ctx.barPositionMusic = b;
            state |= ProcessContext_::StatesAndFlags_::kBarPositionValid;
        }
        let (num, den) = t.time_sig.unwrap_or((4, 4));
        ctx.timeSigNumerator = num;
        ctx.timeSigDenominator = den;
        state |= ProcessContext_::StatesAndFlags_::kTimeSigValid;
        ctx.state = state as u32;

        let mut data = ProcessData {
            processMode: ProcessModes_::kRealtime as i32,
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
        let ok = unsafe { self.inst.processor.process(&mut data) } == kResultOk;

        let flags = self.inst.restart.swap(0, Ordering::AcqRel);
        if flags & RestartFlags_::kLatencyChanged as u32 != 0 {
            self.latency.store(self.inst.latency(), Ordering::Relaxed);
        }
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
}
