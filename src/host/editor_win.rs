//! Windows: a top-level window that shows a hosted plugin's own editor.
//!
//! Created and destroyed on the GUI thread; the host's message loop drives it.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Arc, OnceLock};

use vst3::Steinberg::Vst::IEditControllerTrait;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::plugin::Instance;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Frame {
    hwnd: AtomicPtr<c_void>,
    resizing: AtomicBool,
    style: u32,
}

impl Class for Frame {
    type Interfaces = (IPlugFrame,);
}

impl IPlugFrameTrait for Frame {
    unsafe fn resizeView(&self, view: *mut IPlugView, new_size: *mut ViewRect) -> tresult {
        let hwnd = self.hwnd.load(Ordering::Acquire) as HWND;
        if hwnd.is_null() || new_size.is_null() {
            return kInvalidArgument;
        }
        let r = *new_size;
        let mut rc = RECT { left: 0, top: 0, right: r.right - r.left, bottom: r.bottom - r.top };
        AdjustWindowRectEx(&mut rc, self.style, 0, 0);
        self.resizing.store(true, Ordering::Release);
        SetWindowPos(hwnd, null_mut(), 0, 0, rc.right - rc.left, rc.bottom - rc.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        self.resizing.store(false, Ordering::Release);
        if let Some(v) = ComRef::from_raw(view) {
            v.onSize(new_size);
        }
        kResultOk
    }
}

/// Lives in the window's user data. Field order = drop order: the view goes before the plugin.
struct WindowState {
    view: ComPtr<IPlugView>,
    frame: ComWrapper<Frame>,
    attached: AtomicBool,
    resizable: bool,
    open: Arc<AtomicBool>,
    _inst: Arc<Instance>,
}

pub struct EditorWindow {
    hwnd: HWND,
    open: Arc<AtomicBool>,
}

// Only touched from the GUI thread; stored behind a mutex in the slot.
unsafe impl Send for EditorWindow {}

fn class_name() -> Option<&'static Vec<u16>> {
    static NAME: OnceLock<Option<Vec<u16>>> = OnceLock::new();
    NAME.get_or_init(|| unsafe {
        // unique per loaded copy of VoxChain (the class points at this copy's window procedure)
        let name = wide(&format!("VoxChainPluginWindow{:x}", wndproc as *const () as usize));
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: GetModuleHandleW(null()),
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: name.as_ptr(),
        };
        if RegisterClassW(&wc) == 0 {
            None
        } else {
            Some(name)
        }
    })
    .as_ref()
}

impl EditorWindow {
    pub fn open(inst: Arc<Instance>, title: &str) -> Result<EditorWindow, String> {
        unsafe {
            let ctrl = inst.controller.as_ref().ok_or("Plugin hat kein eigenes Fenster")?;
            let view = ComPtr::from_raw(ctrl.createView(Vst::ViewType::kEditor)).ok_or("Plugin hat kein eigenes Fenster")?;
            if view.isPlatformTypeSupported(kPlatformTypeHWND) != kResultTrue {
                return Err("Plugin-Fenster wird unter Windows nicht unterstützt".into());
            }
            let resizable = view.canResize() == kResultTrue;
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | if resizable { WS_THICKFRAME | WS_MAXIMIZEBOX } else { 0 };
            let frame = ComWrapper::new(Frame { hwnd: AtomicPtr::new(null_mut()), resizing: AtomicBool::new(false), style });
            view.setFrame(frame.as_com_ref::<IPlugFrame>().unwrap().as_ptr());

            let mut vr: ViewRect = std::mem::zeroed();
            view.getSize(&mut vr);
            let (w, h) = ((vr.right - vr.left).max(160), (vr.bottom - vr.top).max(80));
            let mut rc = RECT { left: 0, top: 0, right: w, bottom: h };
            AdjustWindowRectEx(&mut rc, style, 0, 0);

            let Some(class) = class_name() else {
                view.setFrame(null_mut());
                return Err("Fensterklasse konnte nicht registriert werden".into());
            };
            // owned by FL's main window: stays above it, closes with it
            let owner = GetAncestor(GetForegroundWindow(), GA_ROOTOWNER);
            let title_w = wide(title);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title_w.as_ptr(),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                rc.right - rc.left,
                rc.bottom - rc.top,
                owner,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                view.setFrame(null_mut());
                return Err("Fenster konnte nicht erstellt werden".into());
            }
            frame.hwnd.store(hwnd, Ordering::Release);
            let open = Arc::new(AtomicBool::new(true));
            let state = Box::new(WindowState {
                view: Clone::clone(&view),
                frame,
                attached: AtomicBool::new(false),
                resizable,
                open: open.clone(),
                _inst: inst,
            });
            let state_ptr = Box::into_raw(state);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            if view.attached(hwnd as *mut c_void, kPlatformTypeHWND) != kResultOk {
                DestroyWindow(hwnd); // WM_DESTROY frees the state
                return Err("Plugin-Fenster ließ sich nicht öffnen".into());
            }
            (*state_ptr).attached.store(true, Ordering::Release);
            ShowWindow(hwnd, SW_SHOW);
            Ok(EditorWindow { hwnd, open })
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }

    pub fn focus(&self) {
        if self.is_open() {
            unsafe {
                ShowWindow(self.hwnd, SW_RESTORE);
                SetForegroundWindow(self.hwnd);
            }
        }
    }

    pub fn close(&self) {
        if self.is_open() {
            unsafe {
                SendMessageW(self.hwnd, WM_CLOSE, 0, 0);
            }
        }
    }
}

impl Drop for EditorWindow {
    fn drop(&mut self) {
        self.close();
    }
}

/// Detaches the plugin view and frees the window state (idempotent).
unsafe fn teardown(hwnd: HWND) {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
    if state.is_null() {
        return;
    }
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    let st = Box::from_raw(state);
    if st.attached.load(Ordering::Acquire) {
        st.view.removed();
    }
    st.view.setFrame(null_mut());
    st.frame.hwnd.store(null_mut(), Ordering::Release);
    st.open.store(false, Ordering::Release);
    drop(st);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
            if !state.is_null() {
                let st = &*state;
                if st.resizable && st.attached.load(Ordering::Acquire) && !st.frame.resizing.load(Ordering::Acquire) {
                    let mut rc: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut rc);
                    let mut vr = ViewRect { left: 0, top: 0, right: rc.right - rc.left, bottom: rc.bottom - rc.top };
                    st.view.checkSizeConstraint(&mut vr);
                    st.view.onSize(&mut vr);
                }
            }
            0
        }
        WM_CLOSE => {
            teardown(hwnd);
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            teardown(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
