//! Host-side COM objects that VoxChain hands to the plugins it hosts.

use std::collections::HashMap;
use std::ffi::{c_void, CStr, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComWrapper, Interface};

type AttrID = vst3::Steinberg::Vst::IAttributeList_::AttrID;

/// TUID (signed chars) -> plain bytes.
pub fn guid(t: &TUID) -> [u8; 16] {
    let mut g = [0u8; 16];
    for (d, s) in g.iter_mut().zip(t.iter()) {
        *d = *s as u8;
    }
    g
}

/// Plain bytes -> TUID.
pub fn tuid(g: &[u8; 16]) -> TUID {
    let mut t: TUID = [0; 16];
    for (d, s) in t.iter_mut().zip(g.iter()) {
        *d = *s as _;
    }
    t
}

/// Writes a Rust string into a VST3 UTF-16 string buffer (always null-terminated).
pub fn write_wstr(src: &str, dst: &mut [TChar]) {
    let mut n = 0;
    for (d, s) in dst.iter_mut().zip(src.encode_utf16()) {
        *d = s as TChar;
        n += 1;
    }
    let end = n.min(dst.len().saturating_sub(1));
    if !dst.is_empty() {
        dst[end] = 0;
    }
}

/// Reads a null-terminated VST3 UTF-16 string.
pub fn read_wstr(src: &[TChar]) -> String {
    let len = src.iter().position(|c| *c == 0).unwrap_or(src.len());
    String::from_utf16_lossy(&src[..len])
}

/// Reads a fixed-size, null-terminated 8-bit string (class names, categories).
pub fn read_cstr(src: &[char8]) -> String {
    let len = src.iter().position(|c| *c == 0).unwrap_or(src.len());
    let bytes: Vec<u8> = src[..len].iter().map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

// ---------------------------------------------------------------------------------------------
// IHostApplication
// ---------------------------------------------------------------------------------------------

pub struct HostApp;

impl Class for HostApp {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApp {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        if name.is_null() {
            return kInvalidArgument;
        }
        write_wstr("VoxChain", &mut *name);
        kResultOk
    }

    unsafe fn createInstance(&self, cid: *mut TUID, _iid: *mut TUID, obj: *mut *mut c_void) -> tresult {
        if cid.is_null() || obj.is_null() {
            return kInvalidArgument;
        }
        let c = guid(&*cid);
        if c == IMessage::IID {
            let m = ComWrapper::new(Message::new());
            *obj = m.to_com_ptr::<IMessage>().unwrap().into_raw() as *mut c_void;
            return kResultOk;
        }
        if c == IAttributeList::IID {
            let a = ComWrapper::new(AttrList::default());
            *obj = a.to_com_ptr::<IAttributeList>().unwrap().into_raw() as *mut c_void;
            return kResultOk;
        }
        *obj = ptr::null_mut();
        kResultFalse
    }
}

// ---------------------------------------------------------------------------------------------
// IComponentHandler: parameter edits from the plugin's own window
// ---------------------------------------------------------------------------------------------

/// Edits made in a hosted plugin's window, waiting for the audio thread.
#[derive(Default)]
pub struct EditQueue {
    edits: Mutex<Vec<(u32, f64)>>,
}

impl EditQueue {
    pub fn push(&self, id: u32, value: f64) {
        let mut q = self.edits.lock();
        if let Some(e) = q.iter_mut().find(|e| e.0 == id) {
            e.1 = value;
        } else if q.len() < 1024 {
            q.push((id, value));
        }
    }

    /// Audio thread: hands the pending edits to `f` in order until it returns false (no room
    /// left in this block); the rest stays queued for the next block. Never blocks.
    pub fn drain(&self, mut f: impl FnMut(u32, f64) -> bool) {
        if let Some(mut q) = self.edits.try_lock() {
            let mut taken = 0;
            for &(id, v) in q.iter() {
                if !f(id, v) {
                    break;
                }
                taken += 1;
            }
            q.drain(..taken);
        }
    }

    /// Audio thread: whether edits are waiting. Never blocks (false while the plugin adds one).
    pub fn waiting(&self) -> bool {
        self.edits.try_lock().is_some_and(|q| !q.is_empty())
    }

    pub fn len(&self) -> usize {
        self.edits.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Called when a hosted plugin asks for something only the main thread can do.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Restart requests that need the plugin to be set up again on the main thread.
pub const RELOAD_FLAGS: u32 = (RestartFlags_::kIoChanged | RestartFlags_::kReloadComponent) as u32;
/// The latency request, handled by the audio thread.
pub const LATENCY_FLAG: u32 = RestartFlags_::kLatencyChanged as u32;

pub struct Handler {
    pub edits: Arc<EditQueue>,
    /// set when the user finished an edit (state worth saving changed)
    pub dirty: Arc<AtomicBool>,
    /// RestartFlags requested by the plugin (e.g. latency changed)
    pub restart: Arc<AtomicU32>,
    /// wakes the slot manager for requests the main thread handles (see [`RELOAD_FLAGS`])
    pub wake: Arc<Mutex<Option<Waker>>>,
}

impl Class for Handler {
    type Interfaces = (IComponentHandler, IComponentHandler2);
}

impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }

    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        self.edits.push(id, value);
        kResultOk
    }

    unsafe fn endEdit(&self, _id: ParamID) -> tresult {
        self.dirty.store(true, Ordering::Relaxed);
        kResultOk
    }

    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        let flags = flags as u32;
        self.restart.fetch_or(flags, Ordering::AcqRel);
        // a preset picked in the plugin's own window; a latency change alone is nothing to save
        if flags & RestartFlags_::kParamValuesChanged as u32 != 0 {
            self.dirty.store(true, Ordering::Relaxed);
        }
        if flags & RELOAD_FLAGS != 0 {
            let wake = self.wake.lock().clone();
            if let Some(w) = wake {
                w();
            }
        }
        kResultOk
    }
}

impl IComponentHandler2Trait for Handler {
    unsafe fn setDirty(&self, state: TBool) -> tresult {
        if state != 0 {
            self.dirty.store(true, Ordering::Relaxed);
        }
        kResultOk
    }

    unsafe fn requestOpenEditor(&self, _name: FIDString) -> tresult {
        kResultFalse
    }

    unsafe fn startGroupEdit(&self) -> tresult {
        kResultOk
    }

    unsafe fn finishGroupEdit(&self) -> tresult {
        kResultOk
    }
}

// ---------------------------------------------------------------------------------------------
// IBStream in memory (plugin state)
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
pub struct MemStream {
    inner: Mutex<(Vec<u8>, usize)>,
}

impl MemStream {
    pub fn with_data(data: Vec<u8>) -> ComWrapper<MemStream> {
        ComWrapper::new(MemStream { inner: Mutex::new((data, 0)) })
    }

    pub fn data(&self) -> Vec<u8> {
        self.inner.lock().0.clone()
    }

    pub fn rewind(&self) {
        self.inner.lock().1 = 0;
    }
}

impl Class for MemStream {
    type Interfaces = (IBStream,);
}

impl IBStreamTrait for MemStream {
    unsafe fn read(&self, buffer: *mut c_void, num_bytes: int32, num_read: *mut int32) -> tresult {
        if buffer.is_null() || num_bytes < 0 {
            return kInvalidArgument;
        }
        let mut g = self.inner.lock();
        let (data, pos) = &mut *g;
        let n = (num_bytes as usize).min(data.len().saturating_sub(*pos));
        ptr::copy_nonoverlapping(data.as_ptr().add(*pos), buffer as *mut u8, n);
        *pos += n;
        if !num_read.is_null() {
            *num_read = n as int32;
        }
        kResultOk
    }

    unsafe fn write(&self, buffer: *mut c_void, num_bytes: int32, num_written: *mut int32) -> tresult {
        if buffer.is_null() || num_bytes < 0 {
            return kInvalidArgument;
        }
        let mut g = self.inner.lock();
        let (data, pos) = &mut *g;
        let n = num_bytes as usize;
        if *pos + n > data.len() {
            data.resize(*pos + n, 0);
        }
        ptr::copy_nonoverlapping(buffer as *const u8, data.as_mut_ptr().add(*pos), n);
        *pos += n;
        if !num_written.is_null() {
            *num_written = n as int32;
        }
        kResultOk
    }

    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        let mut g = self.inner.lock();
        let (data, p) = &mut *g;
        let base: i64 = match mode {
            m if m == IBStream_::IStreamSeekMode_::kIBSeekSet as int32 => 0,
            m if m == IBStream_::IStreamSeekMode_::kIBSeekCur as int32 => *p as i64,
            m if m == IBStream_::IStreamSeekMode_::kIBSeekEnd as int32 => data.len() as i64,
            _ => return kInvalidArgument,
        };
        let new = base + pos;
        if new < 0 {
            return kInvalidArgument;
        }
        *p = new as usize;
        if !result.is_null() {
            *result = new;
        }
        kResultOk
    }

    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        if pos.is_null() {
            return kInvalidArgument;
        }
        *pos = self.inner.lock().1 as int64;
        kResultOk
    }
}

// ---------------------------------------------------------------------------------------------
// IParameterChanges / IParamValueQueue (preallocated, reused every block)
// ---------------------------------------------------------------------------------------------

pub struct ParamQueue {
    id: AtomicU32,
    points: Mutex<Vec<(i32, f64)>>,
}

impl Class for ParamQueue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for ParamQueue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id.load(Ordering::Relaxed)
    }

    unsafe fn getPointCount(&self) -> int32 {
        self.points.lock().len() as int32
    }

    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        let p = self.points.lock();
        match p.get(index as usize) {
            Some(&(o, v)) => {
                if !offset.is_null() {
                    *offset = o;
                }
                if !value.is_null() {
                    *value = v;
                }
                kResultOk
            }
            None => kInvalidArgument,
        }
    }

    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        let mut p = self.points.lock();
        if p.len() >= 64 {
            return kResultFalse;
        }
        p.push((offset, value));
        if !index.is_null() {
            *index = p.len() as int32 - 1;
        }
        kResultOk
    }
}

pub struct ParamChanges {
    queues: Vec<ComWrapper<ParamQueue>>,
    used: AtomicUsize,
}

impl ParamChanges {
    pub fn new(capacity: usize) -> ComWrapper<ParamChanges> {
        let queues = (0..capacity)
            .map(|_| ComWrapper::new(ParamQueue { id: AtomicU32::new(0), points: Mutex::new(Vec::with_capacity(8)) }))
            .collect();
        ComWrapper::new(ParamChanges { queues, used: AtomicUsize::new(0) })
    }

    pub fn clear(&self) {
        let n = self.used.swap(0, Ordering::Relaxed);
        for q in &self.queues[..n] {
            q.points.lock().clear();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.used.load(Ordering::Relaxed) == 0
    }

    /// Index of the queue for `id`, creating one if needed.
    fn queue_for(&self, id: u32) -> Option<usize> {
        let n = self.used.load(Ordering::Relaxed);
        if let Some(i) = self.queues[..n].iter().position(|q| q.id.load(Ordering::Relaxed) == id) {
            return Some(i);
        }
        if n >= self.queues.len() {
            return None;
        }
        self.queues[n].id.store(id, Ordering::Relaxed);
        self.queues[n].points.lock().clear();
        self.used.store(n + 1, Ordering::Relaxed);
        Some(n)
    }

    /// Host side: a value change at the start of the block. False when all queues are taken.
    pub fn add(&self, id: u32, value: f64) -> bool {
        match self.queue_for(id) {
            Some(i) => {
                let mut p = self.queues[i].points.lock();
                p.clear();
                p.push((0, value));
                true
            }
            None => false,
        }
    }

    fn queue_ptr(&self, i: usize) -> *mut IParamValueQueue {
        self.queues[i].as_com_ref::<IParamValueQueue>().map(|r| r.as_ptr()).unwrap_or(ptr::null_mut())
    }
}

impl Class for ParamChanges {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for ParamChanges {
    unsafe fn getParameterCount(&self) -> int32 {
        self.used.load(Ordering::Relaxed) as int32
    }

    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        if index < 0 || index as usize >= self.used.load(Ordering::Relaxed) {
            return ptr::null_mut();
        }
        self.queue_ptr(index as usize)
    }

    unsafe fn addParameterData(&self, id: *const ParamID, index: *mut int32) -> *mut IParamValueQueue {
        if id.is_null() {
            return ptr::null_mut();
        }
        match self.queue_for(*id) {
            Some(i) => {
                if !index.is_null() {
                    *index = i as int32;
                }
                self.queue_ptr(i)
            }
            None => ptr::null_mut(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// IMessage / IAttributeList (processor <-> controller talk through these)
// ---------------------------------------------------------------------------------------------

enum Attr {
    Int(i64),
    Float(f64),
    Str(Vec<u16>),
    Bin(Vec<u8>),
}

#[derive(Default)]
pub struct AttrList {
    map: Mutex<HashMap<String, Attr>>,
}

unsafe fn attr_key(id: AttrID) -> Option<String> {
    if id.is_null() {
        None
    } else {
        Some(CStr::from_ptr(id).to_string_lossy().into_owned())
    }
}

impl Class for AttrList {
    type Interfaces = (IAttributeList,);
}

impl IAttributeListTrait for AttrList {
    unsafe fn setInt(&self, id: AttrID, value: int64) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        self.map.lock().insert(k, Attr::Int(value));
        kResultOk
    }

    unsafe fn getInt(&self, id: AttrID, value: *mut int64) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        match self.map.lock().get(&k) {
            Some(Attr::Int(v)) if !value.is_null() => {
                *value = *v;
                kResultOk
            }
            _ => kResultFalse,
        }
    }

    unsafe fn setFloat(&self, id: AttrID, value: f64) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        self.map.lock().insert(k, Attr::Float(value));
        kResultOk
    }

    unsafe fn getFloat(&self, id: AttrID, value: *mut f64) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        match self.map.lock().get(&k) {
            Some(Attr::Float(v)) if !value.is_null() => {
                *value = *v;
                kResultOk
            }
            _ => kResultFalse,
        }
    }

    unsafe fn setString(&self, id: AttrID, string: *const TChar) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        if string.is_null() {
            return kInvalidArgument;
        }
        let mut v = Vec::new();
        let mut i = 0;
        while *string.add(i) != 0 && i < 1 << 16 {
            v.push(*string.add(i));
            i += 1;
        }
        self.map.lock().insert(k, Attr::Str(v));
        kResultOk
    }

    unsafe fn getString(&self, id: AttrID, string: *mut TChar, size_in_bytes: uint32) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        let cap = size_in_bytes as usize / std::mem::size_of::<TChar>();
        if string.is_null() || cap == 0 {
            return kInvalidArgument;
        }
        match self.map.lock().get(&k) {
            Some(Attr::Str(v)) => {
                let n = v.len().min(cap - 1);
                for (i, c) in v[..n].iter().enumerate() {
                    *string.add(i) = *c as TChar;
                }
                *string.add(n) = 0;
                kResultOk
            }
            _ => kResultFalse,
        }
    }

    unsafe fn setBinary(&self, id: AttrID, data: *const c_void, size: uint32) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        let bytes = if data.is_null() || size == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(data as *const u8, size as usize).to_vec()
        };
        self.map.lock().insert(k, Attr::Bin(bytes));
        kResultOk
    }

    unsafe fn getBinary(&self, id: AttrID, data: *mut *const c_void, size: *mut uint32) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        if data.is_null() || size.is_null() {
            return kInvalidArgument;
        }
        match self.map.lock().get(&k) {
            // the Vec's heap buffer stays put until the entry is replaced
            Some(Attr::Bin(v)) => {
                *data = v.as_ptr() as *const c_void;
                *size = v.len() as uint32;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
}

pub struct Message {
    id: Mutex<CString>,
    attrs: ComWrapper<AttrList>,
}

impl Default for Message {
    fn default() -> Self {
        Self::new()
    }
}

impl Message {
    pub fn new() -> Message {
        Message { id: Mutex::new(CString::default()), attrs: ComWrapper::new(AttrList::default()) }
    }
}

impl Class for Message {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for Message {
    unsafe fn getMessageID(&self) -> FIDString {
        // pointer stays valid until the id is replaced
        self.id.lock().as_ptr()
    }

    unsafe fn setMessageID(&self, id: FIDString) {
        let s = if id.is_null() { CString::default() } else { CStr::from_ptr(id).to_owned() };
        *self.id.lock() = s;
    }

    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.attrs.as_com_ref::<IAttributeList>().map(|r| r.as_ptr()).unwrap_or(ptr::null_mut())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vst3::ComPtr;

    #[test]
    fn mem_stream_round_trip() {
        let s = MemStream::with_data(Vec::new());
        let p: ComPtr<IBStream> = s.to_com_ptr().unwrap();
        unsafe {
            let mut data = *b"hello voxchain";
            let mut n = 0;
            assert_eq!(p.write(data.as_mut_ptr() as *mut c_void, 14, &mut n), kResultOk);
            assert_eq!(n, 14);
            let mut pos = 0;
            p.seek(0, IBStream_::IStreamSeekMode_::kIBSeekSet as i32, &mut pos);
            let mut out = [0u8; 20];
            p.read(out.as_mut_ptr() as *mut c_void, 20, &mut n);
            assert_eq!(n, 14);
            assert_eq!(&out[..14], b"hello voxchain");
        }
        assert_eq!(s.data(), b"hello voxchain");
    }

    #[test]
    fn param_changes_and_attributes() {
        let pc = ParamChanges::new(4);
        pc.add(7, 0.25);
        pc.add(9, 0.5);
        pc.add(7, 0.75);
        let p: ComPtr<IParameterChanges> = pc.to_com_ptr().unwrap();
        unsafe {
            assert_eq!(p.getParameterCount(), 2);
            let q = vst3::ComRef::from_raw(p.getParameterData(0)).unwrap();
            assert_eq!(q.getParameterId(), 7);
            let (mut o, mut v) = (0, 0.0);
            q.getPoint(0, &mut o, &mut v);
            assert_eq!((o, v), (0, 0.75));
        }
        pc.clear();
        assert!(pc.is_empty());

        // more edits than one block takes: the rest waits for the next block, nothing is lost
        let q = EditQueue::default();
        for id in 0..10 {
            q.push(id, id as f64 / 10.0);
        }
        let small = ParamChanges::new(4);
        q.drain(|id, v| small.add(id, v));
        assert_eq!(small.used.load(Ordering::Relaxed), 4);
        assert_eq!(q.len(), 6);
        small.clear();
        q.drain(|id, v| small.add(id, v));
        small.clear();
        q.drain(|id, v| small.add(id, v));
        assert!(q.is_empty());
        let p: ComPtr<IParameterChanges> = small.to_com_ptr().unwrap();
        unsafe {
            let last = vst3::ComRef::from_raw(p.getParameterData(1)).unwrap();
            assert_eq!(last.getParameterId(), 9);
        }

        let host = ComWrapper::new(HostApp);
        let h: ComPtr<IHostApplication> = host.to_com_ptr().unwrap();
        unsafe {
            let mut cid = tuid(&IMessage::IID);
            let mut iid = cid;
            let mut obj = ptr::null_mut();
            assert_eq!(h.createInstance(&mut cid, &mut iid, &mut obj), kResultOk);
            let m = ComPtr::<IMessage>::from_raw(obj as *mut IMessage).unwrap();
            m.setMessageID(c"hi".as_ptr());
            assert_eq!(CStr::from_ptr(m.getMessageID()).to_str().unwrap(), "hi");
            let a = vst3::ComRef::from_raw(m.getAttributes()).unwrap();
            let blob = [1u8, 2, 3];
            a.setBinary(c"b".as_ptr(), blob.as_ptr() as *const c_void, 3);
            let (mut d, mut n) = (ptr::null(), 0u32);
            assert_eq!(a.getBinary(c"b".as_ptr(), &mut d, &mut n), kResultOk);
            assert_eq!(std::slice::from_raw_parts(d as *const u8, n as usize), &blob);
        }
    }
}
