//! Hosting the user's own VST3 plugins inside VoxChain ("slots").

pub mod com;
#[cfg(windows)]
pub mod editor_win;
pub mod module;
pub mod plugin;
pub mod scan;
pub mod slots;

pub use plugin::{HostMode, Transport};
pub use slots::{is_installed_plugin, HostSlots, SlotConfig, SlotJob, SlotNotice, SlotPos, SlotView, SlotsPersist, NUM_SLOTS};
