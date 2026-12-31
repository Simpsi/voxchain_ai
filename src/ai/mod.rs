//! Claude integration: turns a sentence like "bau mir eine Lucy-Bedroque-Chain" into a complete
//! [`ChainSpec`](crate::model::ChainSpec), through the API (background thread, never the audio
//! thread) or by copy and paste with the Claude app.

mod api;
mod config;
mod job;
mod paste;
mod prompt;
#[cfg(test)]
mod tests;

pub use crate::plugins::names_match;
pub(crate) use config::strip_bom;
pub use config::{AiMode, Config, MicProfile, VoiceProfile, MODELS, UI_ZOOMS};
pub use job::{AiJob, AiRequest, AiStatus};
pub(crate) use paste::chain_from_value;
pub use paste::{ignored_note, parse_pasted, parse_pasted_chain};
pub use prompt::{build_app_prompt, BEAT_FIT_PROMPT};
