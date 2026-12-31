//! One request to Claude on a background thread: what is asked, its state, cancelling.

use super::api::run_request;
use super::config::Config;
use crate::dsp::analyzer::AnalysisResult;
use crate::model::ChainSpec;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use crate::plugins;

#[derive(Clone, Debug, Default)]
pub struct AiRequest {
    pub prompt: String,
    /// The chain that is live now: settings plus its name, explanation and own plugins
    /// (refinements keep the name and the plugins, see REFINEMENTS in the system prompt).
    pub current: ChainSpec,
    pub tempo: f64,
    pub sample_rate: f32,
    pub analysis: Option<AnalysisResult>,
    pub history: Vec<(String, String)>,
    pub config: Config,
    /// plugins loaded in VoxChain's slots, e.g. "Slot 1 (pre): Auto-Tune Pro"
    pub slot_plugins: Vec<String>,
    /// names of the user's own plugins that are VST3 (can go into VoxChain's slots)
    pub vst3_names: Vec<String>,
    /// saved voice profile, only filled when `analysis` has no vocal statistics
    pub voice_profile: Option<AnalysisResult>,
}

impl AiRequest {
    /// The own-plugin list for prompts: ranked for this request (named plugins and the current
    /// chain's plugins first), VST3 plugins marked with " [VST3]".
    pub(super) fn own_plugins_marked(&self) -> Option<String> {
        if !self.config.use_my_plugins || self.config.my_plugins.is_empty() {
            return None;
        }
        let mut mentions = self.prompt.clone();
        for e in &self.current.external_plugins {
            mentions.push(' ');
            mentions.push_str(&e.plugin);
        }
        plugins::prompt_list_for(&self.config.my_plugins, &mentions, &self.vst3_names)
    }
}

#[derive(Clone, Debug)]
pub struct AiOutcome {
    pub spec: Option<ChainSpec>,
    /// free text from the model (used when it asks back or answers without a chain)
    pub text: String,
    /// (title, url) of web pages Claude looked at / cited
    pub sources: Vec<(String, String)>,
    pub cost_usd: f64,
    pub searches: u32,
    pub seconds: f32,
}

#[derive(Clone, Debug)]
pub enum AiStatus {
    Idle,
    Running { started: Instant, prompt: String },
    Done(Result<AiOutcome, String>),
}

/// Stops a running request from another thread: closes its connection, so the API stops
/// writing (and charging for) an answer nobody reads.
#[derive(Default)]
pub struct Cancel {
    flag: AtomicBool,
    agent: Mutex<Option<ureq::Agent>>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
        if let Some(a) = self.agent.lock().take() {
            a.shutdown();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }

    /// The agent the request runs on from now on.
    pub(super) fn attach(&self, agent: &ureq::Agent) {
        let mut slot = self.agent.lock();
        if self.is_cancelled() {
            agent.clone().shutdown();
        } else {
            *slot = Some(agent.clone());
        }
    }
}

/// Shared job slot polled by the GUI.
#[derive(Clone)]
pub struct AiJob {
    pub status: Arc<Mutex<AiStatus>>,
    cancel: Arc<Cancel>,
}

impl Default for AiJob {
    fn default() -> Self {
        Self {
            status: Arc::new(Mutex::new(AiStatus::Idle)),
            cancel: Arc::new(Cancel::default()),
        }
    }
}

impl AiJob {
    pub fn is_running(&self) -> bool {
        matches!(*self.status.lock(), AiStatus::Running { .. })
    }

    pub fn start(&self, req: AiRequest) {
        {
            let mut st = self.status.lock();
            if matches!(*st, AiStatus::Running { .. }) {
                return;
            }
            *st = AiStatus::Running {
                started: Instant::now(),
                prompt: req.prompt.clone(),
            };
        }
        let status = self.status.clone();
        let cancel = self.cancel.clone();
        std::thread::Builder::new()
            .name("voxchain-ai".into())
            .spawn(move || {
                let res = run_request(&req, &cancel);
                *status.lock() = AiStatus::Done(res);
            })
            .ok();
    }

    /// Stops the running request and drops its result; this job is ready for the next one.
    pub fn abort(&mut self) {
        self.cancel.cancel();
        *self = Self::default();
    }

    /// Takes a finished result (if any) and resets to idle.
    pub fn take_done(&self) -> Option<Result<AiOutcome, String>> {
        let mut st = self.status.lock();
        if let AiStatus::Done(_) = &*st {
            if let AiStatus::Done(r) = std::mem::replace(&mut *st, AiStatus::Idle) {
                return Some(r);
            }
        }
        None
    }
}
