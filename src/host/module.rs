//! Loading `.vst3` modules and reading their factories.
//!
//! Modules stay loaded for the lifetime of the host process: many plugins crash when their
//! library is unloaded while background threads are still running, so hosts usually keep them.

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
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

fn cache() -> &'static Mutex<HashMap<PathBuf, Arc<Module>>> {
    static C: OnceLock<Mutex<HashMap<PathBuf, Arc<Module>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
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

/// Loads a module (cached).
pub fn load(path: &Path) -> Result<Arc<Module>, String> {
    let key = path.to_path_buf();
    if let Some(m) = cache().lock().get(&key) {
        return Ok(m.clone());
    }
    let bin = binary_path(path);
    if !bin.is_file() {
        return Err(format!("Plugin-Datei nicht gefunden: {}", bin.display()));
    }
    let lib = unsafe { libloading::Library::new(&bin) }.map_err(|e| format!("Plugin lässt sich nicht laden: {e}"))?;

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
        let m = Arc::new(Module { path: key.clone(), factory, _lib: lib });
        cache().lock().insert(key, m.clone());
        Ok(m)
    }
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
