//! Windows: a top-level window that shows a hosted plugin's own editor, and a hidden message-only
//! window that runs the slot manager's queued work from the host's message loop.
//!
//! Created and destroyed on the GUI thread; the host's message loop drives both.

use std::cell::Cell;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Arc, OnceLock};

use vst3::Steinberg::Vst::IEditControllerTrait;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper};
use windows_sys::Win32::Foundation::{GetLastError, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleExW, GetModuleHandleW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::plugin::Instance;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// VoxChain's own DLL (not the host's exe): window classes belong to the module that owns the
/// window procedure.
fn dll_instance() -> HINSTANCE {
    static H: OnceLock<usize> = OnceLock::new();
    *H.get_or_init(|| unsafe {
        let mut h: HMODULE = null_mut();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        if GetModuleHandleExW(flags, wndproc as *const () as *const u16, &mut h) == 0 || h.is_null() {
            h = GetModuleHandleW(null());
        }
        h as usize
    }) as HINSTANCE
}

/// Registers a window class of this DLL (an existing one of the same name counts as success).
unsafe fn register_class(name: &[u16], proc_: WNDPROC, cursor: bool) -> bool {
    let wc = WNDCLASSW {
        style: if cursor { CS_HREDRAW | CS_VREDRAW } else { 0 },
        lpfnWndProc: proc_,
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: dll_instance(),
        hIcon: null_mut(),
        hCursor: if cursor { LoadCursorW(null_mut(), IDC_ARROW) } else { null_mut() },
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: name.as_ptr(),
    };
    RegisterClassW(&wc) != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS
}

/// `prefix` + this copy's window procedure address: unique per loaded copy of VoxChain.
fn class(prefix: &str, proc_: WNDPROC, cursor: bool, cell: &'static OnceLock<Option<Vec<u16>>>) -> Option<&'static Vec<u16>> {
    cell.get_or_init(|| unsafe {
        let addr = proc_.map(|p| p as usize).unwrap_or(0);
        let name = wide(&format!("{prefix}{addr:x}"));
        register_class(&name, proc_, cursor).then_some(name)
    })
    .as_ref()
}

fn editor_class() -> Option<&'static Vec<u16>> {
    static NAME: OnceLock<Option<Vec<u16>>> = OnceLock::new();
    class("VoxChainPluginWindow", Some(wndproc), true, &NAME)
}

fn queue_class() -> Option<&'static Vec<u16>> {
    static NAME: OnceLock<Option<Vec<u16>>> = OnceLock::new();
    class("VoxChainSlotQueue", Some(queue_wndproc), false, &NAME)
}

unsafe fn in_this_process(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    !hwnd.is_null() && IsWindow(hwnd) != 0 && GetWindowThreadProcessId(hwnd, &mut pid) != 0 && pid == GetCurrentProcessId()
}

/// The top-level window that owns the plugin windows: the one VoxChain's own editor sits in
/// (`parent`), else the active window of this thread, and only if it belongs to this process
/// (another process's window would join both input queues and can hang both).
unsafe fn owner_window(parent: usize) -> HWND {
    for w in [parent as HWND, GetActiveWindow()] {
        if in_this_process(w) {
            let root = GetAncestor(w, GA_ROOT);
            if in_this_process(root) {
                return root;
            }
        }
    }
    null_mut()
}

struct Frame {
    hwnd: AtomicPtr<c_void>,
    resizing: AtomicBool,
    style: u32,
}

impl Class for Frame {
    type Interfaces = (IPlugFrame,);
}

/// Outer window size for a client (plugin view) size.
unsafe fn outer_size(style: u32, w: i32, h: i32) -> (i32, i32) {
    let mut rc = RECT { left: 0, top: 0, right: w, bottom: h };
    AdjustWindowRectEx(&mut rc, style, 0, 0);
    (rc.right - rc.left, rc.bottom - rc.top)
}

impl IPlugFrameTrait for Frame {
    unsafe fn resizeView(&self, view: *mut IPlugView, new_size: *mut ViewRect) -> tresult {
        let hwnd = self.hwnd.load(Ordering::Acquire) as HWND;
        if hwnd.is_null() || new_size.is_null() {
            return kInvalidArgument;
        }
        let r = *new_size;
        let (w, h) = outer_size(self.style, r.right - r.left, r.bottom - r.top);
        self.resizing.store(true, Ordering::Release);
        SetWindowPos(hwnd, null_mut(), 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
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

impl EditorWindow {
    /// `parent` = the native window VoxChain's own editor sits in (0 if unknown).
    pub fn open(inst: Arc<Instance>, title: &str, parent: usize) -> Result<EditorWindow, String> {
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
            let (w, h) = outer_size(style, (vr.right - vr.left).max(160), (vr.bottom - vr.top).max(80));

            let Some(class) = editor_class() else {
                view.setFrame(null_mut());
                return Err("Fensterklasse konnte nicht registriert werden".into());
            };
            // owned by VoxChain's window: stays above it, closes with it
            let owner = owner_window(parent);
            let title_w = wide(title);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title_w.as_ptr(),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                w,
                h,
                owner,
                null_mut(),
                dll_instance(),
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

    /// The window, for [`focus_window`] (so the slot's lock is not held meanwhile).
    pub fn handle(&self) -> usize {
        self.hwnd as usize
    }

    pub fn focus(&self) {
        if self.is_open() {
            focus_window(self.handle());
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

/// Brings a window to the front (restores it when minimized).
pub fn focus_window(hwnd: usize) {
    unsafe {
        let hwnd = hwnd as HWND;
        if IsWindow(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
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

/// The plugin decides which client sizes it accepts; returns the accepted size.
unsafe fn constrain(st: &WindowState, w: i32, h: i32) -> (i32, i32) {
    let mut vr = ViewRect { left: 0, top: 0, right: w, bottom: h };
    if st.view.checkSizeConstraint(&mut vr) == kResultTrue {
        ((vr.right - vr.left).max(1), (vr.bottom - vr.top).max(1))
    } else {
        (w, h)
    }
}

unsafe fn on_size(hwnd: HWND, wparam: WPARAM) {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
    if state.is_null() || wparam as u32 == SIZE_MINIMIZED {
        return; // a minimized window is 0 x 0: not a size for the plugin
    }
    let st = &*state;
    if !st.resizable || !st.attached.load(Ordering::Acquire) || st.frame.resizing.load(Ordering::Acquire) {
        return;
    }
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let (cw, ch) = (rc.right - rc.left, rc.bottom - rc.top);
    let (w, h) = constrain(st, cw, ch);
    if (w, h) != (cw, ch) && wparam as u32 != SIZE_MAXIMIZED {
        // the window follows what the plugin accepts
        let (ow, oh) = outer_size(st.frame.style, w, h);
        st.frame.resizing.store(true, Ordering::Release);
        SetWindowPos(hwnd, null_mut(), 0, 0, ow, oh, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        st.frame.resizing.store(false, Ordering::Release);
    }
    let mut vr = ViewRect { left: 0, top: 0, right: w, bottom: h };
    st.view.onSize(&mut vr);
}

/// While the user drags the border: snap the outline to a size the plugin accepts.
unsafe fn on_sizing(hwnd: HWND, edge: WPARAM, rect: LPARAM) {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
    if state.is_null() || rect == 0 {
        return;
    }
    let st = &*state;
    if !st.resizable || !st.attached.load(Ordering::Acquire) {
        return;
    }
    let r = &mut *(rect as *mut RECT);
    let (fw, fh) = outer_size(st.frame.style, 0, 0);
    let (w, h) = constrain(st, (r.right - r.left - fw).max(1), (r.bottom - r.top - fh).max(1));
    let edge = edge as u32;
    if matches!(edge, WMSZ_LEFT | WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT) {
        r.left = r.right - (w + fw);
    } else {
        r.right = r.left + w + fw;
    }
    if matches!(edge, WMSZ_TOP | WMSZ_TOPLEFT | WMSZ_TOPRIGHT) {
        r.top = r.bottom - (h + fh);
    } else {
        r.bottom = r.top + h + fh;
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // a panic must not unwind into the host's message loop
    catch_unwind(AssertUnwindSafe(|| match msg {
        WM_SIZE => {
            on_size(hwnd, wparam);
            0
        }
        WM_SIZING => {
            on_sizing(hwnd, wparam, lparam);
            1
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
    }))
    .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// Message-only window: runs queued slot work from the host's message loop
// ---------------------------------------------------------------------------------------------

const WM_WAKE: u32 = WM_APP + 0x5C;

thread_local! {
    /// > 0 while a queue window's callback runs on this thread
    static IN_CALLBACK: Cell<u32> = const { Cell::new(0) };
}

type Callback = Box<dyn Fn()>;

/// A hidden message-only window on the thread that created it. Every [`post_wake`] makes that
/// thread's message loop call `on_wake` once, outside of whatever is running now (for example the
/// drawing of VoxChain's own editor, which must not call into other plugins).
pub struct MessageWindow {
    hwnd: HWND,
    thread: u32,
}

// The handle may be posted to from any thread; it is destroyed on its own thread.
unsafe impl Send for MessageWindow {}

impl MessageWindow {
    pub fn new(on_wake: Callback) -> Option<MessageWindow> {
        unsafe {
            let class = queue_class()?;
            let hwnd = CreateWindowExW(0, class.as_ptr(), null(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), dll_instance(), null());
            if hwnd.is_null() {
                return None;
            }
            let cb: *mut Callback = Box::into_raw(Box::new(on_wake));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cb as isize);
            Some(MessageWindow { hwnd, thread: GetCurrentThreadId() })
        }
    }

    /// The raw handle for [`post_wake`] (0 = none).
    pub fn handle(&self) -> isize {
        self.hwnd as isize
    }
}

/// Asks the queue window's thread to run its callback soon. Any thread.
pub fn post_wake(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { PostMessageW(hwnd as HWND, WM_WAKE, 0, 0) } != 0
}

impl Drop for MessageWindow {
    fn drop(&mut self) {
        unsafe {
            let here = GetCurrentThreadId() == self.thread;
            if here && IN_CALLBACK.with(|c| c.get()) == 0 {
                DestroyWindow(self.hwnd);
            } else {
                // from the callback itself or another thread: let its own message loop close it
                PostMessageW(self.hwnd, WM_CLOSE, 0, 0);
            }
        }
    }
}

unsafe extern "system" fn queue_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_WAKE => {
            let cb = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Callback;
            if !cb.is_null() {
                IN_CALLBACK.with(|c| c.set(c.get() + 1));
                let _ = catch_unwind(AssertUnwindSafe(|| (*cb)()));
                IN_CALLBACK.with(|c| c.set(c.get() - 1));
            }
            0
        }
        WM_NCDESTROY => {
            let cb = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Callback;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            // still running further up this thread's stack (a plugin ran a message loop): leak it
            if !cb.is_null() && IN_CALLBACK.with(|c| c.get()) == 0 {
                drop(Box::from_raw(cb));
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
