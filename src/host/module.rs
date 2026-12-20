//! Loading `.vst3` modules and reading their factories.
//!
//! Modules stay loaded for the lifetime of the host process: many plugins crash when their
//! library is unloaded while background threads are still running, so hosts usually keep them.

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::thread::ThreadId;

use parking_lot::{Condvar, Mutex};
use vst3::Steinberg::*;
use vst3::{ComPtr, Interface};

use super::com::{guid, read_cstr};

pub struct Module {
    pub path: PathBuf,
    pub factory: ComPtr<IPluginFactory>,
    _lib: libloading::Library,
}

// The factory is a thread-safe COM object by VST3 contract.
unsafe impl Send for Module {}
unsafe impl Sync for Module {}

#[derive(Clone, Debug)]
pub struct ClassInfo {
    pub cid: [u8; 16],
    pub name: String,
    pub category: String,
    pub sub_categories: String,
    pub vendor: String,
}

impl ClassInfo {
    pub fn is_audio_effect(&self) -> bool {
        self.category == "Audio Module Class" && !self.sub_categories.contains("Instrument")
    }
}

fn cache() -> &'static OnceMap<Arc<Module>> {
    static C: OnceLock<OnceMap<Arc<Module>>> = OnceLock::new();
    C.get_or_init(OnceMap::new)
}

/// A library: loaded, or being loaded by a thread.
enum Entry<T> {
    Loading(ThreadId),
    Ready(T),
}

/// Loads each key once. The lock is held only to look up and insert, never while plugin code
/// runs: `LoadLibrary`, `InitDll` and `GetPluginFactory` may run a message loop (a licence
/// prompt), another VoxChain instance on the same thread may load meanwhile, and parking_lot
/// locks are not re-entrant (that froze the host).
struct OnceMap<T> {
    map: Mutex<HashMap<PathBuf, Entry<T>>>,
    done: Condvar,
}

impl<T: Clone> OnceMap<T> {
    fn new() -> Self {
        OnceMap { map: Mutex::new(HashMap::new()), done: Condvar::new() }
    }

    fn get_or_load(&self, key: PathBuf, load: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let me = std::thread::current().id();
        let mut map = self.map.lock();
        loop {
            match map.get(&key) {
                Some(Entry::Ready(v)) => return Ok(v.clone()),
                // the same library again from inside its own initialisation
                Some(Entry::Loading(t)) if *t == me => return Err("Plugin wird gerade geladen, bitte gleich noch einmal".into()),
                // another thread loads it: wait (the entry points run only once per library)
                Some(Entry::Loading(_)) => self.done.wait(&mut map),
                None => break,
            }
        }
        map.insert(key.clone(), Entry::Loading(me));
        drop(map);

        /// Ends the loading state, also on a panic; a failed load is tried again next time.
        struct Pending<'a, T> {
            m: &'a OnceMap<T>,
            key: PathBuf,
        }
        impl<T> Drop for Pending<'_, T> {
            fn drop(&mut self) {
                let mut map = self.m.map.lock();
                if matches!(map.get(&self.key), Some(Entry::Loading(_))) {
                    map.remove(&self.key);
                }
                drop(map);
                self.m.done.notify_all();
            }
        }
        let pending = Pending { m: self, key };
        let r = load();
        if let Ok(v) = &r {
            self.map.lock().insert(pending.key.clone(), Entry::Ready(v.clone()));
        }
        drop(pending);
        r
    }
}

/// The binary inside a bundle (`X.vst3/Contents/<arch>/X.vst3|.so`), or the path itself.
pub fn binary_path(path: &Path) -> PathBuf {
    if !path.is_dir() {
        return path.to_path_buf();
    }
    #[cfg(windows)]
    let (arch, ext) = ("x86_64-win", "vst3");
    #[cfg(target_os = "macos")]
    let (arch, ext) = ("MacOS", "");
    #[cfg(all(unix, not(target_os = "macos")))]
    let (arch, ext) = ("x86_64-linux", "so");
    let dir = path.join("Contents").join(arch);
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let direct = if ext.is_empty() { dir.join(&stem) } else { dir.join(format!("{stem}.{ext}")) };
    if direct.is_file() {
        return direct;
    }
    // bundle whose binary has a different name
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            let ok = p.is_file()
                && (ext.is_empty() || p.extension().map(|x| x.to_string_lossy().eq_ignore_ascii_case(ext)).unwrap_or(false));
            if ok {
                return p;
            }
        }
    }
    direct
}

/// Cache key: the binary's real path, so a bundle and the binary inside it, or two spellings of
/// one path, share one module (`InitDll`/`ModuleEntry` must run only once per library).
fn cache_key(bin: &Path) -> PathBuf {
    std::fs::canonicalize(bin).unwrap_or_else(|_| bin.to_path_buf())
}

/// Loads a module (cached).
pub fn load(path: &Path) -> Result<Arc<Module>, String> {
    let bin = binary_path(path);
    if !bin.is_file() {
        return Err(format!("Plugin-Datei nicht gefunden: {}", bin.display()));
    }
    cache().get_or_load(cache_key(&bin), || open_module(path, &bin))
}

/// Loads the library and runs its entry points (plugin code; no lock held).
fn open_module(path: &Path, bin: &Path) -> Result<Arc<Module>, String> {
    let lib = open_library(bin)?;

    unsafe {
        #[cfg(windows)]
        if let Ok(init) = lib.get::<unsafe extern "system" fn() -> bool>(b"InitDll") {
            if !init() {
                return Err("Plugin hat die Initialisierung abgelehnt (InitDll)".into());
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        let lib = {
            let raw = libloading::os::unix::Library::from(lib).into_raw();
            let lib = libloading::Library::from(libloading::os::unix::Library::from_raw(raw));
            if let Ok(entry) = lib.get::<unsafe extern "system" fn(*mut c_void) -> bool>(b"ModuleEntry") {
                if !entry(raw) {
                    return Err("Plugin hat die Initialisierung abgelehnt (ModuleEntry)".into());
                }
            }
            lib
        };

        let get = lib
            .get::<unsafe extern "system" fn() -> *mut IPluginFactory>(b"GetPluginFactory")
            .map_err(|_| "Keine VST3-Datei (GetPluginFactory fehlt)".to_string())?;
        let factory = ComPtr::from_raw(get()).ok_or_else(|| "Plugin liefert keine Factory".to_string())?;
        Ok(Arc::new(Module { path: path.to_path_buf(), factory, _lib: lib }))
    }
}

/// Windows: with the plugin's own folder first in the DLL search path, so helper DLLs that ship
/// next to the plugin binary are found (`LOAD_WITH_ALTERED_SEARCH_PATH`, needs a full path).
#[cfg(windows)]
fn open_library(bin: &Path) -> Result<libloading::Library, String> {
    use libloading::os::windows::{Library, LOAD_WITH_ALTERED_SEARCH_PATH};
    let full = if bin.is_absolute() { bin.to_path_buf() } else { std::env::current_dir().map(|d| d.join(bin)).unwrap_or_else(|_| bin.to_path_buf()) };
    unsafe { Library::load_with_flags(&full, LOAD_WITH_ALTERED_SEARCH_PATH) }
        .map(libloading::Library::from)
        .map_err(|e| format!("Plugin lässt sich nicht laden: {e}"))
}

#[cfg(not(windows))]
fn open_library(bin: &Path) -> Result<libloading::Library, String> {
    unsafe { libloading::Library::new(bin) }.map_err(|e| format!("Plugin lässt sich nicht laden: {e}"))
}

impl Module {
    pub fn classes(&self) -> Vec<ClassInfo> {
        let mut out = Vec::new();
        unsafe {
            let n = self.factory.countClasses();
            let f2 = self.factory.cast::<IPluginFactory2>();
            for i in 0..n {
                if let Some(f2) = &f2 {
                    let mut info: PClassInfo2 = std::mem::zeroed();
                    if f2.getClassInfo2(i, &mut info) == kResultOk {
                        out.push(ClassInfo {
                            cid: guid(&info.cid),
                            name: read_cstr(&info.name),
                            category: read_cstr(&info.category),
                            sub_categories: read_cstr(&info.subCategories),
                            vendor: read_cstr(&info.vendor),
                        });
                        continue;
                    }
                }
                let mut info: PClassInfo = std::mem::zeroed();
                if self.factory.getClassInfo(i, &mut info) == kResultOk {
                    out.push(ClassInfo {
                        cid: guid(&info.cid),
                        name: read_cstr(&info.name),
                        category: read_cstr(&info.category),
                        sub_categories: String::new(),
                        vendor: String::new(),
                    });
                }
            }
        }
        out
    }

    pub fn effect_classes(&self) -> Vec<ClassInfo> {
        self.classes().into_iter().filter(|c| c.is_audio_effect()).collect()
    }

    /// Creates an object of class `cid` and returns interface `I`.
    pub fn create<I: Interface>(&self, cid: &[u8; 16]) -> Option<ComPtr<I>> {
        let c = super::com::tuid(cid);
        let iid = super::com::tuid(&I::IID);
        let mut obj: *mut c_void = std::ptr::null_mut();
        unsafe {
            if self.factory.createInstance(c.as_ptr(), iid.as_ptr(), &mut obj) == kResultOk && !obj.is_null() {
                ComPtr::from_raw(obj as *mut I)
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::Duration;

    #[test]
    fn loads_once_and_a_nested_load_fails_instead_of_freezing() {
        let m: OnceMap<u32> = OnceMap::new();
        let a = PathBuf::from("/x/A.vst3");
        let calls = Cell::new(0);
        let r = m.get_or_load(a.clone(), || {
            calls.set(calls.get() + 1);
            // a message loop inside the plugin's init: another instance wants the same library…
            let nested = m.get_or_load(a.clone(), || Ok(99));
            assert!(nested.unwrap_err().contains("gerade geladen"));
            // …or a different one
            assert_eq!(m.get_or_load(PathBuf::from("/x/B.vst3"), || Ok(2)), Ok(2));
            Ok(1)
        });
        assert_eq!(r, Ok(1));
        assert_eq!(m.get_or_load(a, || Ok(5)), Ok(1), "cached");
        assert_eq!(calls.get(), 1);
        // a failed load is tried again next time
        let c = PathBuf::from("/x/C.vst3");
        assert!(m.get_or_load(c.clone(), || Err("kaputt".into())).is_err());
        assert_eq!(m.get_or_load(c, || Ok(3)), Ok(3));
        // another thread waits for a load in progress and gets its result
        let d = PathBuf::from("/x/D.vst3");
        let started = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            let first = s.spawn(|| {
                m.get_or_load(d.clone(), || {
                    started.wait();
                    std::thread::sleep(Duration::from_millis(50));
                    Ok(4)
                })
            });
            started.wait();
            assert_eq!(m.get_or_load(d.clone(), || Ok(7)), Ok(4));
            assert_eq!(first.join().unwrap(), Ok(4));
        });
    }
}
