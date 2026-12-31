//! The editor as the host sees it: the egui window, reporting its real size.

use super::{VoxGui, HEIGHT, WIDTH};
use crate::ai::AiJob;
use crate::params::VoxParams;
use crate::Shared;
use nice_plug::context::gui::GuiContext;
use nice_plug_egui::{create_egui_editor, EguiEditor, EguiEditorState, EguiNiceSettings, RepaintNotifier};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;

pub fn create(
    params: Arc<VoxParams>,
    shared: Arc<Shared>,
    state: Arc<EguiEditorState>,
    repaint: RepaintNotifier,
    job: AiJob,
) -> Option<VoxEditor> {
    let geom = Arc::new(WindowGeom::default());
    let app = VoxGui::new(params, shared, job, geom.clone());
    // the audio thread asks for a repaint whenever a meter moves; 30 frames a second are plenty
    let settings = EguiNiceSettings::new().with_tile("VoxChain AI").with_repaint_poll_interval(Duration::from_millis(33));
    let inner = create_egui_editor(state.clone(), repaint, settings, app)?;
    Some(VoxEditor { inner, state, geom })
}

/// The window's real size, kept by the GUI for the size the editor reports to the host.
#[derive(Default)]
pub struct WindowGeom {
    /// physical size of the open window
    physical: Mutex<Option<(u32, u32)>>,
    /// system (DPI) scale factor without the UI zoom, from the last time the window was open
    system_scale: Mutex<Option<f64>>,
}

impl WindowGeom {
    pub(super) fn store(&self, physical: (u32, u32), system_scale: Option<f64>) {
        if physical.0 > 0 && physical.1 > 0 {
            *self.physical.lock() = Some(physical);
        }
        if let Some(s) = system_scale.filter(|s| s.is_finite() && *s > 0.0) {
            *self.system_scale.lock() = Some(s);
        }
    }
}

/// The egui editor, but reporting the window's real size to the host.
///
/// egui-baseview passes system scale × zoom as the scale factor after a resize and
/// nice-plug-egui keeps the unzoomed size, so a size computed from those (with the zoom applied
/// on top) was too big by the zoom: every getSize/onSize round trip of the host and every reopen
/// grew the window by the zoom (1456 → 1893 → 2460 px at 130 %).
pub struct VoxEditor {
    inner: EguiEditor<VoxGui>,
    state: Arc<EguiEditorState>,
    geom: Arc<WindowGeom>,
}

impl nice_plug::editor::Editor for VoxEditor {
    type Handle = <EguiEditor<VoxGui> as nice_plug::editor::Editor>::Handle;

    fn spawn(
        &self,
        parent: Option<nice_plug::editor::ParentWindowHandle>,
        wait_for_parent: bool,
        fallback_scale_factor: Option<f64>,
        gui_context: GuiContext,
        host: Option<nice_plug::editor::HostMethods>,
    ) -> Result<nice_plug::editor::SpawnedEditor<Self::Handle>, Box<dyn std::error::Error>> {
        self.inner.spawn(parent, wait_for_parent, fallback_scale_factor, gui_context, host)
    }

    fn size(&self) -> nice_plug::editor::dpi::NativeSize<u32> {
        use nice_plug::editor::dpi::{LogicalSize, NativeSize, PhysicalSize, Size};
        let scale = self.geom.system_scale.lock().unwrap_or(1.0);
        // open: exactly the window as it is
        if self.state.is_open() {
            if let Some((w, h)) = *self.geom.physical.lock() {
                return NativeSize::from_size(Size::Physical(PhysicalSize::new(w, h)), scale);
            }
        }
        // closed: what egui-baseview will create (logical size × zoom × system scale)
        let z = self.state.user_scale_factor() as f64;
        let l = self.state.logical_size();
        if l.width <= 0.0 || l.height <= 0.0 {
            // no stored size (nice-plug-egui keeps it unchecked, 0x0 is possible): the last real
            // window, or the default size; never 0x0
            if let Some((w, h)) = *self.geom.physical.lock() {
                return NativeSize::from_size(Size::Physical(PhysicalSize::new(w, h)), scale);
            }
            let z = if z.is_finite() && z > 0.0 { z } else { 1.0 };
            return NativeSize::from_size(Size::Logical(LogicalSize::new(WIDTH * z, HEIGHT * z)), scale);
        }
        NativeSize::from_size(Size::Logical(LogicalSize::new(l.width as f64 * z, l.height as f64 * z)), scale)
    }

    fn resize_hint(&self) -> nice_plug::editor::ResizeHint {
        self.inner.resize_hint()
    }

    fn track_info_updated(&self, info: nice_plug::plugin::TrackInfo) {
        self.inner.track_info_updated(info)
    }

    unsafe fn assume_standalone_in_process(&self) {
        unsafe { self.inner.assume_standalone_in_process() }
    }
}
