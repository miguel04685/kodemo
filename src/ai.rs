//! Local AI ghost completions.
//!
//! Kodemo talks to a local llama.cpp server through its `/completion` endpoint
//! using Qwen's fill-in-the-middle tokens. Ollama (`/api/generate`) and plain
//! OpenAI-compatible completion endpoints are accepted too, so existing user
//! settings keep working. No network service is required beyond localhost.

use crate::settings::{home_dir, Settings};
use crate::syntax::Language;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use std::{fs, thread};

const FIM_PREFIX: &str = "<|fim_prefix|>";
const FIM_SUFFIX: &str = "<|fim_suffix|>";
const FIM_MIDDLE: &str = "<|fim_middle|>";
const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:8090/completion";
// Ghost suggestions read the file from its first line, as far back as the
// compact budget allows. A short file is sent in full, which costs almost
// nothing after the first request: llama.cpp caches the prompt, and the part
// before the caret is byte-identical between keystrokes. Naming, imports and
// existing helpers are then visible to the model, so it stops inventing
// functions that are already in the file. Prefill dominates the wait on a
// modest CPU, so a long file gets a line-aligned window instead of everything;
// the whole-file read lives in the explicit review path.
const MAX_SUFFIX_CHARS: usize = 96;
/// Accepted suggestions make the next request grow by this many lines and
/// tokens, up to `MAX_BOOST` steps.
const MAX_BOOST: u8 = 3;

#[derive(Clone, Debug)]
pub struct Suggestion {
    pub text: String,
    /// Character index in the document where this suggestion starts.
    pub start: usize,
}

/// One proposed change to a line other than the caret's line.
#[derive(Clone, Debug, PartialEq)]
pub struct FileEdit {
    /// Zero-based line index in the document.
    pub line: usize,
    /// Replacement text for the whole line. `None` deletes the line.
    pub text: Option<String>,
}

/// A whole-file ghost review: the model reads every line and proposes
/// insertions and deletions, not just a continuation of the caret line.
#[derive(Clone, Debug, Default)]
pub struct FileReview {
    pub edits: Vec<FileEdit>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AiStatus {
    Off,
    DownloadingModel,
    StartingServer,
    Ready,
    Thinking,
    Unavailable(String),
}

impl AiStatus {
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::DownloadingModel | Self::StartingServer | Self::Thinking
        )
    }

    pub fn short(&self) -> &'static str {
        match self {
            Self::Off => "AI off",
            Self::DownloadingModel => "Downloading Qwen…",
            Self::StartingServer => "Starting Qwen…",
            Self::Ready => "AI ready",
            Self::Thinking => "Qwen thinking…",
            Self::Unavailable(_) => "AI unavailable",
        }
    }
}

enum AiEvent {
    ServerReady,
    ServerFailed(String),
    ModelDownloaded(Result<PathBuf, String>),
    Completion { seq: u64, result: Result<String, String> },
    Chat { seq: u64, result: Result<String, String> },
    ChatReady,
    ChatFailed(String),
}

pub struct AiEngine {
    pub status: AiStatus,
    pub suggestion: Option<Suggestion>,
    pub file_review: Option<FileReview>,
    pub last_error: Option<String>,
    pub server_log: PathBuf,
    enabled: bool,
    endpoint: String,
    model: String,
    max_tokens: usize,
    auto_start: bool,
    server: Option<Child>,
    chat_server: Option<Child>,
    chat_model: String,
    chat_endpoint: String,
    pub chat_status: AiStatus,
    pub chat_error: Option<String>,
    tx: Sender<AiEvent>,
    rx: Receiver<AiEvent>,
    next_seq: u64,
    pending_seq: Option<u64>,
    review_seq: Option<u64>,
    /// The exact lines a review was asked about, so a reported replacement
    /// can be checked against the line it claims to fix.
    review_source: Vec<String>,
    request_start: usize,
    /// The text before the caret on its line when the request was sent.
    request_line: String,
    /// The text after the caret on its line. A model that echoes the suffix
    /// would insert code that is already there.
    request_suffix: String,
    /// Bracket depth at the caret when the request was sent. A suggestion
    /// that closes more blocks than the file opened is unusable, so it is
    /// dropped before it ever reaches the editor.
    request_open: [i32; 3],
    /// Exact request payload kept for a single retry when the model answers
    /// with nothing usable (empty text or only repeated lines).
    request_prompt: Option<String>,
    request_max_tokens: usize,
    request_multi_line: bool,
    retry_used: bool,
    /// Trimmed lines already present in the document for the pending request,
    /// so ghost text adds something new instead of repeating existing code.
    request_seen_lines: std::collections::HashSet<String>,
    /// Last completion and its start. Re-requesting at the same caret can
    /// return the same line again; a dismissed ghost must not pop back.
    last_completion: Option<(usize, String)>,
    request_started: Option<Instant>,
    starting_since: Option<Instant>,
    last_latency: Option<Duration>,
    request_language: Option<Language>,
    download_result: Option<Result<PathBuf, String>>,
    last_activity: Instant,
    /// How many suggestions in a row the user accepted. Each step asks the
    /// model for a longer block, so accepting one line invites the next few.
    boost: u8,
    /// The one chat request in flight, with the consumer its answer belongs
    /// to. The Instruct server answers one request at a time, so chat and
    /// review share this slot instead of racing for the same field.
    chat_pending: Option<(u64, ChatKind)>,
    chat_result: Option<Result<String, String>>,
    review_result: Option<Result<String, String>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ChatKind {
    Chat,
    /// The Problems panel review: the answer is prose and is shown as is.
    Review,
    /// The whole-file review: the answer is a list of line edits.
    FileReview,
}

impl Drop for AiEngine {
    fn drop(&mut self) {
        self.stop_server();
        self.stop_chat_server();
    }
}

impl AiEngine {
    pub fn new(settings: &Settings) -> Self {
        let (tx, rx) = channel();
        let mut engine = Self {
            status: AiStatus::Off,
            suggestion: None,
            file_review: None,
            last_error: None,
            server_log: cache_path(),
            enabled: settings.ai_enabled,
            endpoint: settings.ai_endpoint.clone(),
            model: settings.ai_model.clone(),
            max_tokens: settings.ai_max_tokens,
            auto_start: settings.ai_auto_start,
            server: None,
            chat_server: None,
            chat_model: String::new(),
            chat_endpoint: "http://127.0.0.1:8091/completion".to_owned(),
            chat_status: AiStatus::Off,
            chat_error: None,
            tx,
            rx,
            next_seq: 1,
            pending_seq: None,
            review_seq: None,
            review_source: Vec::new(),
            request_start: 0,
            request_line: String::new(),
            request_suffix: String::new(),
            request_open: [0; 3],
            request_prompt: None,
            request_max_tokens: 0,
            request_multi_line: false,
            retry_used: false,
            last_completion: None,
            request_started: None,
            starting_since: None,
            last_latency: None,
            request_language: None,
            download_result: None,
            last_activity: Instant::now(),
            request_seen_lines: std::collections::HashSet::new(),
            boost: 0,
            chat_pending: None,
            chat_result: None,
            review_result: None,
        };
        engine.configure(settings);
        engine
    }

    pub fn configure(&mut self, settings: &Settings) {
        let chat_model = settings
            .find_chat_model()
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_default();
        let changed = self.endpoint != settings.ai_endpoint
            || self.model != settings.ai_model
            || self.chat_model != chat_model
            || self.auto_start != settings.ai_auto_start;
        self.enabled = settings.ai_enabled;
        self.endpoint = settings.ai_endpoint.trim().to_owned();
        self.model = settings.ai_model.trim().to_owned();
        if self.chat_model != chat_model {
            self.stop_chat_server();
            self.chat_status = if chat_model.is_empty() {
                AiStatus::Unavailable(
                    "Install the Coder Instruct model to use sidebar chat.".to_owned(),
                )
            } else {
                AiStatus::Off
            };
        }
        self.chat_model = chat_model;
        self.max_tokens = settings.ai_max_tokens.clamp(8, 256);
        self.auto_start = settings.ai_auto_start;
        self.suggestion = None;
        self.pending_seq = None;
        self.request_started = None;
        self.starting_since = None;
        self.last_error = None;
        if changed {
            self.stop_server();
            self.stop_chat_server();
        }
        if !self.enabled {
            self.stop_server();
            self.stop_chat_server();
            self.status = AiStatus::Off;
            self.chat_status = AiStatus::Off;
            return;
        }
        if self.endpoint.is_empty() {
            self.status = AiStatus::Unavailable("No AI endpoint is configured.".to_owned());
            return;
        }
        let Ok(target) = Endpoint::parse(&self.endpoint) else {
            self.status = AiStatus::Unavailable("The AI endpoint URL is invalid.".to_owned());
            return;
        };
        if !target.is_local() {
            // Assume a remote or LAN server is managed elsewhere.
            self.status = AiStatus::Ready;
            return;
        }
        if target.reachable() {
            // A llama.cpp server accepts TCP connections before the model has
            // finished loading. Keep the status busy until /health is green.
            if target.port == 8090 && !health_ok(&target.host, target.port) {
                self.status = AiStatus::StartingServer;
                self.starting_since.get_or_insert_with(Instant::now);
                self.spawn_server_waiter(target.port);
                return;
            }
            self.status = AiStatus::Ready;
            self.starting_since = None;
            return;
        }
        // The saved endpoint may be an Ollama URL that is no longer running.
        // When Kodemo's bundled llama.cpp server and Qwen model exist, fall
        // back to them instead of leaving ghost completions dead.
        let mut target = target;
        if target.port != 8090
            && settings.find_llama_server().is_some()
            && settings.find_model().is_some()
        {
            if let Ok(fallback) = Endpoint::parse(DEFAULT_ENDPOINT) {
                if fallback.reachable() {
                    self.endpoint = DEFAULT_ENDPOINT.to_owned();
                    self.status = AiStatus::Ready;
                    self.starting_since = None;
                    return;
                }
                target = fallback;
                self.endpoint = DEFAULT_ENDPOINT.to_owned();
            }
        }
        if !self.auto_start {
            self.status = AiStatus::Unavailable(format!(
                "Nothing is listening on 127.0.0.1:{}. Start llama-server or enable auto-start.",
                target.port
            ));
            return;
        }
        if let Some(server) = self.server.as_mut() {
            if matches!(server.try_wait(), Ok(None)) {
                self.status = AiStatus::StartingServer;
                self.starting_since.get_or_insert_with(Instant::now);
                self.spawn_server_waiter(target.port);
                return;
            }
            self.server = None;
        }
        let Some(server_path) = settings.find_llama_server() else {
            self.status = AiStatus::Unavailable(
                "llama-server was not found. Set its path in Settings, or install it under ~/.local/bin."
                    .to_owned(),
            );
            return;
        };
        let Some(model_path) = settings.find_model() else {
            self.status = AiStatus::Unavailable(
                "No Qwen GGUF model was found. Put it in ~/.local/share/kodemo/models/ or choose it in Settings."
                    .to_owned(),
            );
            return;
        };
        let threads = settings.ai_threads();
        let ctx = settings.ai_context_size();
        match self.spawn_server(&server_path, &model_path, &target, false, threads, ctx) {
            Ok(()) => {
                self.endpoint = target.url();
                self.status = AiStatus::StartingServer;
                self.starting_since = Some(Instant::now());
                self.spawn_server_waiter(target.port);
            }
            Err(err) => {
                self.status = AiStatus::Unavailable(err.clone());
                self.last_error = Some(err);
            }
        }
    }

    pub fn restart(&mut self, settings: &Settings) {
        self.stop_server();
        self.stop_chat_server();
        self.status = AiStatus::Off;
        self.chat_status = AiStatus::Off;
        self.configure(settings);
    }

    /// Restart only the chat server when the sidebar model changes, leaving
    /// the Base ghost server warm.
    pub fn restart_chat(&mut self, settings: &Settings) {
        self.stop_chat_server();
        self.chat_model = settings
            .find_chat_model()
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_default();
        self.chat_status = if self.chat_model.is_empty() {
            AiStatus::Unavailable(
                "Install the Coder Instruct model to use sidebar chat.".to_owned(),
            )
        } else {
            AiStatus::Off
        };
        self.chat_error = None;
    }

    /// The endpoint actually in use, which can differ from the saved one when
    /// Kodemo falls back to its bundled llama.cpp server.
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn detected_language(&self) -> Option<Language> {
        self.request_language
    }

    /// Time spent in the current busy phase, used by the progress UI.
    pub fn elapsed(&self) -> Option<Duration> {
        match self.status {
            AiStatus::Thinking => self.request_started.map(|start| start.elapsed()),
            AiStatus::StartingServer | AiStatus::DownloadingModel => {
                self.starting_since.map(|start| start.elapsed())
            }
            _ => None,
        }
    }

    /// How long the last finished request took, including prompt prefill.
    pub fn last_latency(&self) -> Option<Duration> {
        self.last_latency
    }

    /// Stop the local server entirely (Energy Saver). `configure` or
    /// `restart` brings it back.
    pub fn suspend(&mut self) {
        self.stop_server();
        self.stop_chat_server();
        self.chat_status = AiStatus::Off;
        self.suggestion = None;
        self.pending_seq = None;
        self.request_started = None;
        self.starting_since = None;
        self.boost = 0;
        self.status = AiStatus::Off;
    }

    /// Result of a background model download, consumed by the app so it can
    /// point the settings at the new file and restart the server.
    pub fn take_download_result(&mut self) -> Option<Result<PathBuf, String>> {
        self.download_result.take()
    }

    /// Download Qwen 2.5 Coder 0.5B from Hugging Face into Kodemo's model
    /// folder. Used when the user enables ghost text on a fresh install.
    pub fn download_model(&mut self, settings: &Settings) {
        if self.status == AiStatus::DownloadingModel {
            return;
        }
        let quant = if settings.ai_model_quant == "q4_0" {
            "q4_0"
        } else {
            "q4_k_m"
        };
        self.status = AiStatus::DownloadingModel;
        self.starting_since = Some(Instant::now());
        self.last_error = None;
        let tx = self.tx.clone();
        let _ = thread::Builder::new()
            .name("kodemo-ai-download".to_owned())
            .spawn(move || {
                let result = download_model_blocking(quant);
                let _ = tx.send(AiEvent::ModelDownloaded(result));
            });
    }

    /// Stop the Base model after a long idle period. Ghost text starts it
    /// again on the next keystroke, so an idle IDE does not keep hundreds of
    /// megabytes of weights resident.
    pub fn release_if_idle(&mut self, idle: Duration) -> bool {
        if self.server.is_none() || self.status != AiStatus::Ready {
            return false;
        }
        if self.pending_seq.is_some() || self.suggestion.is_some() {
            self.last_activity = Instant::now();
            return false;
        }
        if self.last_activity.elapsed() < idle {
            return false;
        }
        self.stop_server();
        self.status = AiStatus::Off;
        true
    }

    pub fn chat_ready(&self) -> bool {
        self.chat_status == AiStatus::Ready
    }

    /// Start the separate Instruct server on demand. Chat must not share the
    /// Base model used for FIM ghost text: llama-server hosts one model only.
    pub fn ensure_chat_server(&mut self, settings: &Settings) -> bool {
        if self.chat_ready() {
            return true;
        }
        if let Some(server) = self.chat_server.as_mut() {
            if matches!(server.try_wait(), Ok(None)) {
                self.chat_status = AiStatus::StartingServer;
                return false;
            }
            self.chat_server = None;
        }
        if !self.enabled || !self.auto_start {
            self.chat_status = AiStatus::Unavailable(
                "Local AI is off. Enable it and start the chat server.".to_owned(),
            );
            return false;
        }
        let Some(model_path) = settings.find_chat_model() else {
            self.chat_status = AiStatus::Unavailable(
                "Install the Coder Instruct model to use sidebar chat.".to_owned(),
            );
            return false;
        };
        let Some(server_path) = settings.find_llama_server() else {
            self.chat_status = AiStatus::Unavailable(
                "llama-server was not found. Install it in AI settings.".to_owned(),
            );
            return false;
        };
        let Ok(target) = Endpoint::parse("http://127.0.0.1:8091/completion") else {
            return false;
        };
        let threads = settings.ai_threads();
        let ctx = settings.ai_context_size();
        self.chat_model = model_path.to_string_lossy().to_string();
        self.chat_endpoint = target.url();
        match self.spawn_server(&server_path, &model_path, &target, true, threads, ctx) {
            Ok(()) => {
                self.chat_status = AiStatus::StartingServer;
                self.chat_error = None;
                self.spawn_chat_waiter(target.port);
                true
            }
            Err(err) => {
                self.chat_status = AiStatus::Unavailable(err.clone());
                self.chat_error = Some(err);
                false
            }
        }
    }

    /// One-shot chat/review request on the Instruct server. The Base model is
    /// never used here, even when it is also installed.
    pub fn request_chat(
        &mut self,
        prompt: String,
        max_tokens: usize,
        settings: &Settings,
    ) -> bool {
        self.dispatch_chat(prompt, max_tokens, settings, ChatKind::Chat)
    }

    /// Ask for a code review; the response is surfaced as diagnostics instead
    /// of as a chat bubble.
    pub fn request_review(
        &mut self,
        prompt: String,
        max_tokens: usize,
        settings: &Settings,
    ) -> bool {
        self.dispatch_chat(prompt, max_tokens, settings, ChatKind::Review)
    }

    fn dispatch_chat(
        &mut self,
        prompt: String,
        max_tokens: usize,
        settings: &Settings,
        kind: ChatKind,
    ) -> bool {
        if !self.enabled || self.chat_status.is_busy() {
            return false;
        }
        // One answer at a time: starting a second request here would drop the
        // first one, which leaves the chat UI waiting forever.
        if self.chat_pending.is_some() {
            return false;
        }
        if !self.chat_ready() {
            self.ensure_chat_server(settings);
            return false;
        }
        match kind {
            ChatKind::Chat => self.chat_result = None,
            ChatKind::Review => self.review_result = None,
            // The file review starts from the local pass instead of clearing
            // its own output, so there is nothing to reset here.
            ChatKind::FileReview => {}
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.chat_pending = Some((seq, kind));
        let endpoint = self.chat_endpoint.clone();
        let model = self.chat_model.clone();
        let tx = self.tx.clone();
        let _ = thread::Builder::new()
            .name("kodemo-ai-chat".to_owned())
            .spawn(move || {
                let result = completion_request(&endpoint, &model, &prompt, max_tokens, true, true, false);
                let _ = tx.send(AiEvent::Chat { seq, result });
            });
        true
    }

    pub fn take_chat(&mut self) -> Option<Result<String, String>> {
        self.chat_result.take()
    }

    pub fn take_review(&mut self) -> Option<Result<String, String>> {
        self.review_result.take()
    }

    pub fn invalidate(&mut self) {
        self.suggestion = None;
        // A visible review survives ghost scheduling; it is dropped by an
        // actual edit (see `cancel_review`) or by accepting/dismissing it.
        // A request already inside llama-server cannot be cancelled, and
        // llama.cpp serves one completion at a time. Dropping `pending_seq`
        // here made every keystroke queue another job behind the first one, so
        // the newest hint always waited for stale work. Keeping it means at
        // most one request is ever in flight: the answer arrives, the app sees
        // the caret moved, and asks once for the new position.
        // Stay in `Thinking` while a request is really in flight, so the app
        // keeps repainting and picks the answer up as soon as it lands.
        if self.pending_seq.is_none() && self.status == AiStatus::Thinking {
            self.status = AiStatus::Ready;
        }
    }

    /// The document changed, so a pending or visible whole-file review no
    /// longer describes it. The model's answer, if one still arrives, is
    /// ignored because its sequence was dropped; the chat slot is released
    /// when that answer lands.
    pub fn cancel_review(&mut self) {
        self.file_review = None;
        self.review_seq = None;
        // Nothing will be received for that sequence any more, so the busy
        // status it set would otherwise spin forever.
        if self.pending_seq.is_none() && self.status == AiStatus::Thinking {
            self.status = AiStatus::Ready;
        }
    }

    /// Fold the model's review answer into the local one. Anything that does
    /// not survive `parse_file_edits` is dropped, and a line the local pass
    /// already covers keeps the local correction.
    fn merge_file_review(&mut self, seq: u64, result: Result<String, String>) {
        if self.review_seq != Some(seq) {
            return;
        }
        self.review_seq = None;
        match result {
            Ok(raw) => {
                let proposed = parse_file_edits(&raw, &self.review_source);
                if proposed.is_empty() {
                    return;
                }
                let review = self.file_review.get_or_insert_with(FileReview::default);
                for edit in proposed {
                    if review.edits.iter().any(|existing| existing.line == edit.line) {
                        continue;
                    }
                    review.edits.push(edit);
                    if review.edits.len() >= 6 {
                        break;
                    }
                }
                review.edits.sort_by_key(|edit| edit.line);
                self.last_error = None;
            }
            Err(err) => {
                // The local pass is still valid: a model timeout must not
                // replace usable corrections with an error.
                self.last_error = Some(err);
            }
        }
    }

    /// The user accepted a suggestion: ask for a longer block next time.
    pub fn boost(&mut self) {
        self.boost = (self.boost + 1).min(MAX_BOOST);
    }

    /// Plain typing means the user wants a fresh, short hint again.
    pub fn reset_boost(&mut self) {
        self.boost = 0;
    }

    /// A slow response gets one wider attempt. More context and a larger
    /// token budget use the otherwise idle local CPU instead of returning a
    /// useless short guess.
    pub fn urgency(&mut self) {
        self.boost = self.boost.max(1);
    }

    /// Inline context budget. Prefill dominates the wait on modest CPUs: a
    /// 0.5B model measured about 13 tokens/s on two old cores, so every
    /// extra token of prompt costs ~75 ms on the first request for a file.
    /// A compact window keeps the first hint quick, and the byte-identical
    /// start lets llama.cpp serve later keystrokes from its prompt cache.
    /// The whole-file read lives in the review path, where the user has
    /// explicitly asked for it.
    fn prefix_budget(&self, settings: &Settings) -> usize {
        let window = if self.boost == 0 { 240 } else { 480 };
        // Never ask for more than the context can hold alongside the answer.
        let room = (settings.ai_context_size().saturating_sub(256)) * 3;
        window.min(room.max(160))
    }

    /// Tokens the suggestion may use: one line normally, a block after an
    /// accepted hint. Never let it eat the space reserved for the prompt.
    fn token_budget(&self, settings: &Settings) -> usize {
        let room = settings.ai_context_size().saturating_sub(320);
        let wanted = if self.boost == 0 {
            self.max_tokens.clamp(12, 20)
        } else {
            (self.max_tokens.max(64) + self.boost as usize * 32).min(240)
        };
        wanted.min(room.max(32))
    }

    pub fn tick(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(AiEvent::ServerReady) => {
                    self.starting_since = None;
                    if !matches!(self.status, AiStatus::Thinking) {
                        self.status = AiStatus::Ready;
                    }
                    self.last_error = None;
                    self.last_activity = Instant::now();
                }
                Ok(AiEvent::ServerFailed(err)) => {
                    self.starting_since = None;
                    self.status = AiStatus::Unavailable(err.clone());
                    self.last_error = Some(err);
                    self.last_activity = Instant::now();
                }
                Ok(AiEvent::ModelDownloaded(result)) => {
                    if result.is_err() {
                        self.status = AiStatus::Unavailable(match &result {
                            Err(err) => err.clone(),
                            Ok(_) => unreachable!(),
                        });
                    }
                    self.download_result = Some(result);
                    self.last_activity = Instant::now();
                }
                Ok(AiEvent::ChatReady) => {
                    self.chat_status = AiStatus::Ready;
                    self.chat_error = None;
                    self.last_activity = Instant::now();
                }
                Ok(AiEvent::ChatFailed(err)) => {
                    self.chat_status = AiStatus::Unavailable(err.clone());
                    self.chat_error = Some(err);
                    self.stop_chat_server();
                }
                Ok(AiEvent::Chat { seq, result }) => {
                    // Only the request that is still wanted is delivered; an
                    // answer for a cancelled or replaced one is dropped.
                    if let Some((pending, kind)) = self.chat_pending {
                        if pending == seq {
                            self.chat_pending = None;
                            match kind {
                                ChatKind::Chat => self.chat_result = Some(result),
                                ChatKind::Review => self.review_result = Some(result),
                                ChatKind::FileReview => self.merge_file_review(seq, result),
                            }
                        }
                    }
                    self.last_activity = Instant::now();
                }
                Ok(AiEvent::Completion { seq, result }) => {
                    if self.pending_seq == Some(seq) {
                        self.pending_seq = None;
                        self.last_latency = self.request_started.take().map(|t| t.elapsed());
                        self.last_activity = Instant::now();
                        match result {
                            Ok(raw) => {
                                self.status = AiStatus::Ready;
                                self.last_error = None;
                                let max_lines = 1 + self.boost as usize * 4;
                                let candidate = sanitize(&raw, max_lines)
                                    .and_then(|text| {
                                        without_existing_lines(&text, &self.request_seen_lines)
                                    })
                                    // Never offer text that is already to the
                                    // right of the caret, or a repeat of the
                                    // line being typed.
                                    .filter(|text| {
                                        !echoes_suffix(text, &self.request_suffix)
                                            && !echoes_line(text, &self.request_line)
                                    })
                                    // A senior review of the answer itself: no
                                    // English sentences where code belongs,
                                    // and no blocks closed that were never
                                    // opened at the caret.
                                    .filter(|text| !looks_like_prose(text))
                                    .filter(|text| {
                                        !closes_too_many(text, &self.request_open)
                                    })
                                    // A lone letter is the model trailing off,
                                    // not a completion: it appears on mid-line
                                    // carets where the template offers no room.
                                    .filter(|text| {
                                        text.chars()
                                            .filter(|ch| ch.is_alphanumeric())
                                            .count()
                                            >= 2
                                    });
                                match candidate {
                                    Some(text) => {
                                        // Pressing Esc and asking again at the
                                        // same caret often produces the same
                                        // ghost. Do not resurrect it.
                                        let same_as_last = self
                                            .last_completion
                                            .as_ref()
                                            .is_some_and(|(start, previous)| {
                                                *start == self.request_start
                                                    && previous == &text
                                            });
                                        if !same_as_last {
                                            self.last_completion =
                                                Some((self.request_start, text.clone()));
                                            self.suggestion = Some(Suggestion {
                                                text,
                                                start: self.request_start,
                                            });
                                        }
                                    }
                                    None => {
                                        // Empty or all-duplicate answers are
                                        // common with a 0.5B model. Ask once
                                        // more before leaving the caret empty;
                                        // sampling differs between runs even
                                        // with identical anchors.
                                        if !self.retry_used {
                                            self.retry_used = true;
                                            self.resend_completion();
                                        }
                                    }
                                }
                            }
                            Err(err) => {
                                self.last_error = Some(err.clone());
                                // A slow or single failed request must not
                                // switch ghost suggestions off for the rest of
                                // the session; only an unreachable server does.
                                self.status = if transient_ai_error(&err) {
                                    AiStatus::Ready
                                } else {
                                    AiStatus::Unavailable(err)
                                };
                            }
                        }
                    }
                }
                Err(_) => break,
            }
        }
    }

    /// Ask for a completion after the given character offset.
    ///
    /// The active language is detected by the IDE and passed to Qwen so the
    /// suggestion matches the file being edited; it is also used to shape the
    /// FIM prompt with a language-specific comment header.
    pub fn request(
        &mut self,
        text: &str,
        cursor_char: usize,
        language: Language,
        settings: &Settings,
    ) {
        // One model serves both jobs. A review is a foreground action the user
        // asked for, so inline hints wait instead of queueing behind it and
        // stealing its context.
        if !self.enabled || self.pending_seq.is_some() || self.review_seq.is_some() {
            return;
        }
        // The idle watchdog stops llama-server to free its model. The first
        // keystroke after that starts it again and returns; the suggestion for
        // this position arrives through the usual ServerReady reschedule.
        let needs_server = self.server.is_none()
            && self.auto_start
            && self.status == AiStatus::Off
            && self.endpoint.contains("127.0.0.1");
        if needs_server {
            self.configure(settings);
            if self.server.is_some() {
                return;
            }
        }
        // Remember every real statement in the document. A small base model
        // likes to re-emit a neighbouring line; those duplicates are filtered
        // out when the answer arrives.
        // Whitespace is collapsed before comparing: the model re-emits the
        // same statement with different indentation often enough that exact
        // string matching let duplicates through.
        self.request_seen_lines = text
            .lines()
            .map(normalize_line)
            .filter(|line| line.len() > 4 && line.chars().any(|ch| ch.is_alphanumeric()))
            .collect();
        let before_cursor: String = text.chars().take(cursor_char).collect();
        let line_prefix: String = before_cursor
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .to_owned();
        let before_line = before_cursor
            .rsplit_once('\n')
            .map(|(before, _)| before)
            .unwrap_or("");
        let at_line_start = line_prefix.trim().is_empty();
        // A fresh line is a great place for a full-line suggestion, but only
        // when there is already some code above the cursor to learn from.
        let fresh_line = at_line_start && !before_line.trim().is_empty();
        if line_prefix.trim().chars().count() < settings.completion_min_chars
            && !fresh_line
        {
            return;
        }
        let chars: Vec<char> = text.chars().collect();
        let cursor_char = cursor_char.min(chars.len());
        self.request_line = line_prefix.trim_end().to_owned();
        self.request_open = bracket_depth(&chars[..cursor_char]);
        let suffix_budget = MAX_SUFFIX_CHARS + self.boost as usize * 120;
        let end = (cursor_char + suffix_budget).min(chars.len());
        // The model reads the file from line one, so llama.cpp can reuse its
        // prompt cache across keystrokes instead of re-reading a new window.
        let prefix = file_prefix(&chars, cursor_char, self.prefix_budget(settings));
        let suffix: String = chars[cursor_char..end].iter().collect();
        self.request_suffix = text
            .chars()
            .skip(cursor_char)
            .take_while(|ch| *ch != '\n')
            .collect();
        let preamble = language_preamble(language).unwrap_or_default();
        let prompt = format!("{FIM_PREFIX}{preamble}{prefix}{FIM_SUFFIX}{suffix}{FIM_MIDDLE}");
        let endpoint = self.endpoint.clone();
        let model = self.model.clone();
        // One line of ghost text never needs dozens of tokens, and stopping
        // early keeps the editor responsive on slow machines. After an
        // accepted suggestion the budget grows so a whole block can arrive.
        let max_tokens = self.token_budget(settings);
        let multi_line = self.boost > 0;
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.pending_seq = Some(seq);
        self.request_start = cursor_char;
        self.request_started = Some(Instant::now());
        self.request_prompt = Some(prompt.clone());
        self.request_max_tokens = max_tokens;
        self.request_multi_line = multi_line;
        self.retry_used = false;
        self.starting_since = None;
        self.request_language = Some(language);
        self.status = AiStatus::Thinking;
        let tx = self.tx.clone();
        let _ = thread::Builder::new()
            .name("kodemo-ai-request".to_owned())
            .spawn(move || {
                let result =
                    completion_request(&endpoint, &model, &prompt, max_tokens, multi_line, false, false);
                let _ = tx.send(AiEvent::Completion { seq, result });
            });
    }

    /// Whole-file review. The local checks run immediately and always produce
    /// the red lines and green corrections, so the feature never depends on a
    /// model answer. When the Instruct server is already running it is asked
    /// as well; its answer is validated and merged into the same list, and a
    /// stale or nonsensical answer is dropped without hiding the local pass.
    ///
    /// Returns true only when the model was asked, because that is the part
    /// with a wait attached.
    pub fn request_file_review(
        &mut self,
        text: &str,
        language: Language,
        settings: &Settings,
    ) -> bool {
        if !self.enabled || self.review_seq.is_some() {
            return false;
        }
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        if lines.is_empty() {
            return false;
        }
        self.review_source = lines.clone();
        // The instant pass: defects that can be proven by reading the line
        // itself (see `local_file_review`).
        self.file_review = Some(FileReview {
            edits: local_file_review(&lines, language),
        });
        self.last_error = None;
        // The model pass goes to the Instruct server with a real chat
        // template. The Base FIM model cannot follow a review instruction at
        // all: it answers with an echo of the file or a row of DELETE lines.
        // The server is only used when it is already loaded, so a review never
        // pays for loading a second model.
        if !self.chat_ready() || self.chat_pending.is_some() {
            return false;
        }
        // Read the whole file, not an arbitrary head of it. Only the model's
        // context limits cut the excerpt, and then as little as possible is
        // left out; every line keeps its real number so every reported line
        // still points at the right place.
        let budget = (settings.ai_context_size().saturating_sub(700) * 3).max(1200);
        let mut body = String::new();
        let mut shown = 0usize;
        for (index, line) in lines.iter().enumerate() {
            let numbered = format!("{:>4}: {line}\n", index + 1);
            if body.len() + numbered.len() > budget {
                break;
            }
            body.push_str(&numbered);
            shown += 1;
        }
        let total = lines.len();
        let user = if shown < total {
            format!("The file has {total} lines; the first {shown} are numbered below.\n{body}")
        } else {
            format!("The file has {total} lines and all of them are numbered below.\n{body}")
        };
        let system = format!(
            "You are a senior {} engineer reviewing one complete file before a release. \
             Report only defects you can prove from the numbered code: a crash, a division or \
             index without a guard, an unhandled error, a wrong API use, an off-by-one, dead or \
             duplicated code. For each defect answer with the corrected line exactly as it belongs \
             in the file, same indentation, ready to paste. Answer with one entry per line, either \
             `12: <corrected line>` or `12: DELETE` for code that can never run. At most 4 entries, \
             worst defect first. Never rewrite a line that is already correct. No markdown, no \
             explanations, no summary. If the file has no defect, answer exactly: NO BUGS",
            language.display()
        );
        let endpoint = chat_completions_url(&self.chat_endpoint);
        let model = self.chat_model.clone();
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.review_seq = Some(seq);
        self.chat_pending = Some((seq, ChatKind::FileReview));
        let tx = self.tx.clone();
        let _ = thread::Builder::new()
            .name("kodemo-ai-review".to_owned())
            .spawn(move || {
                // A review answer is a handful of lines; 160 tokens is plenty
                // for four corrected lines and keeps the wait short.
                let result = chat_request(&endpoint, &model, &system, &user, 160, 0.2);
                let _ = tx.send(AiEvent::Chat { seq, result });
            });
        true
    }

    /// Ask the same FIM prompt again after an empty/duplicate answer.
    fn resend_completion(&mut self) {
        let Some(prompt) = self.request_prompt.clone() else {
            return;
        };
        let endpoint = self.endpoint.clone();
        let model = self.model.clone();
        let max_tokens = self.request_max_tokens;
        let multi_line = self.request_multi_line;
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.pending_seq = Some(seq);
        self.request_started = Some(Instant::now());
        self.status = AiStatus::Thinking;
        let tx = self.tx.clone();
        let _ = thread::Builder::new()
            .name("kodemo-ai-retry".to_owned())
            .spawn(move || {
                let result =
                    completion_request(&endpoint, &model, &prompt, max_tokens, multi_line, false, false);
                let _ = tx.send(AiEvent::Completion { seq, result });
            });
    }

    fn spawn_server(
        &mut self,
        server: &PathBuf,
        model: &PathBuf,
        target: &Endpoint,
        chat: bool,
        threads: usize,
        context_size: usize,
    ) -> Result<(), String> {
        let log_path = if chat {
            self.server_log.with_file_name("ai-chat-server.log")
        } else {
            self.server_log.clone()
        };
        if let Some(parent) = log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let log = fs::File::create(&log_path)
            .map_err(|e| format!("AI log: {e}"))?;
        let log_err = log.try_clone().map_err(|e| format!("AI log: {e}"))?;
        let mut command = Command::new(server);
        if let Some(dir) = server.parent() {
            command.env("LD_LIBRARY_PATH", dir);
        }
        let threads = threads.clamp(1, 8);
        // When there is room, pin the model in RAM. Otherwise the kernel can
        // evict its mmap between prompts and every completion has to read the
        // GGUF back from disk, which is far slower than the generation itself
        // on a modest machine.
        //
        // Locking is only worth asking for when the kernel will grant it:
        // RLIMIT_MEMLOCK is 8 MiB for a normal user, while a model is hundreds
        // of megabytes. A server that cannot lock then either warns on every
        // start or aborts, so the limit has to cover the weights first.
        let model_bytes = fs::metadata(model).map(|meta| meta.len()).unwrap_or(0);
        let available_bytes = available_memory_kb().unwrap_or(0) * 1024;
        let pin_model = model_bytes > 0
            && available_bytes > model_bytes.saturating_add(512 * 1024 * 1024)
            && memlock_budget_bytes() >= model_bytes.saturating_add(48 * 1024 * 1024);
        command
            .arg("-m")
            .arg(model)
            .arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(target.port.to_string())
            .arg("-c")
            .arg(context_size.clamp(512, 8192).to_string())
            .arg("-t")
            .arg(threads.to_string())
            .arg("-tb")
            .arg(threads.to_string())
            .arg("-b")
            .arg("128")
            .arg("-np")
            .arg("1")
            // 8-bit KV cache halves the attention memory of the context on
            // low-RAM machines; the quality cost for completions is negligible.
            .arg("-ctk")
            .arg("q8_0")
            .arg("-ctv")
            .arg("q8_0")
            .arg("-ngl")
            .arg("0")
            .arg("--prio")
            .arg("2");
        if pin_model {
            // llama.cpp replaced `--mlock` with `--load-mode mmap+mlock` in
            // 2025. Passing the old spelling to a current build makes
            // llama-server exit immediately with "invalid argument: --mlock",
            // which Kodemo only saw as the server never becoming ready.
            match mlock_support(server) {
                MlockSupport::LoadMode => {
                    command.arg("--load-mode").arg("mmap+mlock");
                }
                MlockSupport::Legacy => {
                    command.arg("--mlock");
                }
                MlockSupport::Unsupported => {}
            }
        }
        // Prefer the AI threads when the desktop is busy. Negative nice levels
        // need CAP_SYS_NICE, so a normal user silently keeps the default.
        #[cfg(unix)]
        unsafe {
            use std::os::unix::process::CommandExt;
            command.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, -5);
                // The soft limit is often still the 8 MiB default while the
                // hard limit allows more. Raise it in the child, which is the
                // process that will mlock the model.
                let mut limit: libc::rlimit = std::mem::zeroed();
                if libc::getrlimit(libc::RLIMIT_MEMLOCK, &mut limit) == 0
                    && limit.rlim_cur < limit.rlim_max
                {
                    limit.rlim_cur = limit.rlim_max;
                    libc::setrlimit(libc::RLIMIT_MEMLOCK, &limit);
                }
                Ok(())
            });
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log_err));
        let child = command
            .spawn()
            .map_err(|e| format!("Could not start llama-server: {e}"))?;
        if chat {
            self.chat_server = Some(child);
        } else {
            self.server = Some(child);
        }
        Ok(())
    }

    fn spawn_server_waiter(&self, port: u16) {
        let tx = self.tx.clone();
        let _ = thread::Builder::new()
            .name("kodemo-ai-server-wait".to_owned())
            .spawn(move || {
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(45) {
                    let ready = if port == 8090 {
                        health_ok("127.0.0.1", port)
                    } else {
                        endpoint_reachable("127.0.0.1", port)
                    };
                    if ready {
                        let _ = tx.send(AiEvent::ServerReady);
                        return;
                    }
                    thread::sleep(Duration::from_millis(450));
                }
                let _ = tx.send(AiEvent::ServerFailed(format!(
                    "llama-server didn't answer on 127.0.0.1:{port} within 45 seconds. See ~/.cache/kodemo/ai-server.log."
                )));
            });
    }

    fn stop_server(&mut self) {
        if let Some(mut child) = self.server.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn stop_chat_server(&mut self) {
        if let Some(mut child) = self.chat_server.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn spawn_chat_waiter(&self, port: u16) {
        let tx = self.tx.clone();
        let _ = thread::Builder::new()
            .name("kodemo-ai-chat-wait".to_owned())
            .spawn(move || {
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(45) {
                    if health_ok("127.0.0.1", port) {
                        let _ = tx.send(AiEvent::ChatReady);
                        return;
                    }
                    thread::sleep(Duration::from_millis(450));
                }
                let _ = tx.send(AiEvent::ChatFailed(
                    "The Instruct chat server did not start within 45 seconds.".to_owned(),
                ));
            });
    }
}

#[derive(Debug)]
struct Endpoint {
    host: String,
    port: u16,
    path: String,
}

impl Endpoint {
    fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim();
        let (host_port, path) = if let Some(rest) = raw.strip_prefix("http://") {
            split_host_path(rest)
        } else if raw.starts_with("https://") {
            return Err("HTTPS endpoints are not supported by the built-in client. Use http://localhost.".to_owned());
        } else {
            split_host_path(raw)
        };
        let (host, port) = match host_port.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() => (
                host.to_owned(),
                port.parse::<u16>().map_err(|_| "Invalid port in AI endpoint.".to_owned())?,
            ),
            _ => (host_port.to_owned(), 80),
        };
        if host.is_empty() {
            return Err("Missing host in AI endpoint.".to_owned());
        }
        let path = if path.is_empty() || path == "/" {
            "/completion".to_owned()
        } else if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        };
        Ok(Self { host, port, path })
    }

    fn is_local(&self) -> bool {
        self.host == "127.0.0.1" || self.host == "localhost" || self.host == "::1"
    }

    fn reachable(&self) -> bool {
        endpoint_reachable(&self.host, self.port)
    }

    fn address(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    fn url(&self) -> String {
        format!("http://{}{}", self.address(), self.path)
    }
}

fn split_host_path(input: &str) -> (&str, &str) {
    match input.find('/') {
        Some(index) => (&input[..index], &input[index..]),
        None => (input, ""),
    }
}

fn health_ok(host: &str, port: u16) -> bool {
    let host = if host == "localhost" { "127.0.0.1" } else { host };
    let Ok(mut addrs) = (host, port).to_socket_addrs() else {
        return false;
    };
    let Some(addr) = addrs.next() else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let request = format!(
        "GET /health HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut response = Vec::with_capacity(512);
    let mut buffer = [0u8; 256];
    while response.len() < 1024 {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => response.extend_from_slice(&buffer[..n]),
            Err(_) => return false,
        }
    }
    let head = String::from_utf8_lossy(&response);
    head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200")
}

fn endpoint_reachable(host: &str, port: u16) -> bool {
    let host = if host == "localhost" { "127.0.0.1" } else { host };
    let Ok(addrs) = (host, port).to_socket_addrs() else {
        return false;
    };
    for addr in addrs {
        if TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok() {
            return true;
        }
    }
    false
}

fn completion_request(
    endpoint: &str,
    model: &str,
    prompt: &str,
    max_tokens: usize,
    multi_line: bool,
    chat: bool,
    precise: bool,
) -> Result<String, String> {
    let target = Endpoint::parse(endpoint)?;
    // A single-line hint stops at the newline. A boosted request lets the
    // model finish the block, so only the FIM markers terminate it. A review
    // also stops at the first blank line: the entry list is over by then, and
    // a small model otherwise keeps talking.
    let stops: Vec<&str> = if multi_line {
        let mut stops = vec![
            FIM_PREFIX,
            FIM_SUFFIX,
            "<|fim_pad|>",
            "<|endoftext|>",
            "<|file_sep|>",
        ];
        if precise {
            stops.insert(0, "\n\n");
        }
        stops
    } else {
        vec![
            "\n",
            FIM_PREFIX,
            FIM_SUFFIX,
            "<|fim_pad|>",
            "<|endoftext|>",
            "<|file_sep|>",
        ]
    };
    // FIM models become deterministic at very low temperatures and repeat the
    // last line over and over. A little higher temperature keeps the suggestion
    // on-topic while giving the next logical line room to vary.
    // A very low temperature made the base model copy the closest line in the
    // file. Slightly hotter sampling plus presence/frequency penalties keeps
    // suggestions novel while FIM anchors them to the caret.
    let temperature = if chat {
        0.65
    } else if precise {
        // A review is judged on whether its corrections are right, so it is
        // sampled almost greedily instead of creatively.
        0.2
    } else {
        0.3
    };
    let repeat_penalty = if chat { 1.08 } else { 1.12 };
    let (presence_penalty, frequency_penalty) = if chat || precise {
        (0.0, 0.0)
    } else {
        (0.45, 0.25)
    };
    let body = if target.path.contains("api/generate") {
        json!({
            "model": model,
            "prompt": prompt,
            "raw": true,
            "stream": false,
            "options": {
                "num_predict": max_tokens,
                "temperature": temperature,
                "top_p": 0.93,
                "top_k": 32,
                "min_p": 0.03,
                "repeat_penalty": repeat_penalty,
                "presence_penalty": presence_penalty,
                "frequency_penalty": frequency_penalty,
                "stop": stops
            }
        })
    } else if target.path.contains("/v1/completions") || target.path.contains("openai") {
        json!({
            "model": model,
            "prompt": prompt,
            "max_tokens": max_tokens,
            "temperature": temperature,
            "top_p": 0.93,
            "presence_penalty": presence_penalty,
            "frequency_penalty": frequency_penalty,
            "stream": false,
            "stop": stops
        })
    } else {
        json!({
            "prompt": prompt,
            "n_predict": max_tokens,
            "temperature": temperature,
            "top_p": 0.93,
            "top_k": 32,
            "min_p": 0.03,
            "repeat_penalty": repeat_penalty,
            "presence_penalty": presence_penalty,
            "frequency_penalty": frequency_penalty,
            "cache_prompt": true,
            "stream": false,
            "stop": stops
        })
    };
    let body = serde_json::to_string(&body).map_err(|e| format!("AI request JSON: {e}"))?;
    // A whole-file review prefills the entire document on a modest CPU and
    // can legitimately take minutes; a ghost hint must fail fast instead.
    let timeout = if precise {
        Duration::from_secs(300)
    } else {
        Duration::from_secs(90)
    };
    let (status, raw) = http_post_timeout(&target, body.as_bytes(), timeout)?;
    if !(200..300).contains(&status) {
        let preview: String = raw.chars().take(240).collect();
        return Err(format!("AI server returned HTTP {status}: {preview}"));
    }
    let value: Value =
        serde_json::from_str(&raw).map_err(|e| format!("AI server returned invalid JSON: {e}"))?;
    completion_text(&value)
        .ok_or_else(|| "The AI response did not contain a completion.".to_owned())
}

/// `/v1/chat/completions` for the server the engine already talks to. The chat
/// template lives in the GGUF metadata, so this is the only way an Instruct
/// model gets the system/user turns it was trained on.
fn chat_completions_url(completion: &str) -> String {
    let base = completion.trim_end_matches('/');
    let base = base
        .strip_suffix("/v1/completions")
        .or_else(|| base.strip_suffix("/completion"))
        .unwrap_or(base);
    format!("{base}/v1/chat/completions")
}

/// One chat-templated request. Used by the whole-file review, where the
/// instruction has to be understood rather than continued.
fn chat_request(
    endpoint: &str,
    model: &str,
    system: &str,
    user: &str,
    max_tokens: usize,
    temperature: f32,
) -> Result<String, String> {
    let target = Endpoint::parse(endpoint)?;
    let body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "max_tokens": max_tokens,
        "temperature": temperature,
        "top_p": 0.9,
        "stream": false,
        "stop": ["<|im_end|>", "<|endoftext|>"],
    });
    let body = serde_json::to_string(&body).map_err(|e| format!("AI request JSON: {e}"))?;
    // A whole-file review prefills the document and can take a while on a
    // modest CPU; the request still gives up rather than hanging forever.
    let (status, raw) = http_post_timeout(&target, body.as_bytes(), Duration::from_secs(300))?;
    if !(200..300).contains(&status) {
        let preview: String = raw.chars().take(240).collect();
        return Err(format!("AI server returned HTTP {status}: {preview}"));
    }
    let value: Value =
        serde_json::from_str(&raw).map_err(|e| format!("AI server returned invalid JSON: {e}"))?;
    value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| "The AI review returned no text.".to_owned())
}

fn completion_text(value: &Value) -> Option<String> {
    if let Some(text) = value.get("content").and_then(Value::as_str) {
        return Some(text.to_owned());
    }
    if let Some(text) = value.get("response").and_then(Value::as_str) {
        return Some(text.to_owned());
    }
    if let Some(text) = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("text"))
        .and_then(Value::as_str)
    {
        return Some(text.to_owned());
    }
    None
}

/// The FIM prefix: the file from its first line up to the caret when it fits
/// the budget, otherwise its most recent code, always snapped to a line
/// boundary so half a line is never sent.
///
/// Starting at the file top costs nothing after the first request: the text
/// before the caret is byte-identical between keystrokes, so llama.cpp serves
/// it from its prompt cache. Once the file outgrows the budget the window
/// slides by whole lines, which still keeps the cache warm while typing on
/// the same line.
fn file_prefix(chars: &[char], cursor: usize, budget: usize) -> String {
    let cursor = cursor.min(chars.len());
    if cursor <= budget {
        return chars[..cursor].iter().collect();
    }
    let mut start = cursor.saturating_sub(budget);
    while start < cursor && chars[start] != '\n' {
        start += 1;
    }
    if start < cursor {
        start += 1;
    }
    chars[start..cursor].iter().collect()
}

/// Bracket depth at the caret, per `()`, `[]` and `{}`. A suggestion that
/// closes more blocks than the code ever opened would not compile, so it is
/// rejected before the editor draws it.
fn bracket_depth(chars: &[char]) -> [i32; 3] {
    let mut depth = [0i32; 3];
    for ch in chars {
        match ch {
            '(' => depth[0] += 1,
            ')' => depth[0] -= 1,
            '[' => depth[1] += 1,
            ']' => depth[1] -= 1,
            '{' => depth[2] += 1,
            '}' => depth[2] -= 1,
            _ => {}
        }
    }
    depth
}

fn closes_too_many(text: &str, open: &[i32; 3]) -> bool {
    let mut depth = *open;
    for ch in text.chars() {
        match ch {
            '(' => depth[0] += 1,
            ')' => depth[0] -= 1,
            '[' => depth[1] += 1,
            ']' => depth[1] -= 1,
            '{' => depth[2] += 1,
            '}' => depth[2] -= 1,
            _ => continue,
        }
        if depth.iter().any(|value| *value < 0) {
            return true;
        }
    }
    false
}

/// Reject an English sentence offered where a line of code belongs. Comments
/// and doc strings are legitimate suggestions, so they are exempt.
fn looks_like_prose(text: &str) -> bool {
    let Some(line) = text.lines().map(str::trim).find(|line| !line.is_empty()) else {
        return true;
    };
    let comment = ["//", "#", "/*", "*", "<!--", "--", "\"\"\"", "'''"]
        .iter()
        .any(|prefix| line.starts_with(prefix));
    if comment {
        return false;
    }
    let code_punctuation = line
        .chars()
        .filter(|ch| {
            matches!(
                ch,
                '=' | '(' | ')' | '{' | '}' | '[' | ']' | ';' | ':' | '<' | '>' | '&' | '|'
                    | '"' | '\'' | '_' | '\\' | '+' | '*' | '/' | '%' | '!'
            )
        })
        .count();
    let words = line.split_whitespace().count();
    // "Function to compute the total price." is prose; "let total = a + b;",
    // "price * quantity" and "return total + tax" are not. A statement that
    // opens with a code keyword is code even when it is all bare words.
    words >= 4 && code_punctuation == 0 && !starts_with_code_keyword(line)
}

fn starts_with_code_keyword(line: &str) -> bool {
    const KEYWORDS: [&str; 33] = [
        "return", "let", "const", "var", "if", "else", "elif", "for", "while", "match",
        "case", "fn", "def", "function", "class", "struct", "impl", "enum", "import", "from",
        "use", "pub", "async", "await", "yield", "try", "catch", "throw", "raise", "switch",
        "print", "echo", "new",
    ];
    let first = line
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_matches(|ch: char| !ch.is_alphanumeric());
    KEYWORDS
        .iter()
        .any(|keyword| first.eq_ignore_ascii_case(keyword))
}

fn language_preamble(language: Language) -> Option<String> {
    let (open, close) = language.comment_affixes();
    if open.is_empty() {
        return None;
    }
    Some(format!(
        "{open}Kodemo file: {}{close}\n",
        language.display()
    ))
}

/// Collapse runs of whitespace so the same statement compares equal with any
/// indentation or spacing the model chooses.
fn normalize_line(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// True when the suggestion just repeats the text already sitting to the right
/// of the caret (FIM sometimes echoes the suffix instead of continuing it).
fn echoes_suffix(text: &str, suffix: &str) -> bool {
    let suffix = normalize_line(suffix);
    if suffix.chars().count() < 3 {
        return false;
    }
    let Some(first) = text.lines().map(normalize_line).find(|line| !line.is_empty()) else {
        return false;
    };
    first == suffix || (suffix.len() > 4 && first.starts_with(&suffix))
}

/// True when any suggested line repeats the line the user is typing on.
fn echoes_line(text: &str, line: &str) -> bool {
    let line = normalize_line(line);
    !line.is_empty()
        && text
            .lines()
            .map(normalize_line)
            .any(|suggested| suggested == line)
}

/// Read a whole-file review answer into concrete edits. `lines` is the exact
/// text the model was shown, so a replacement that matches its own line, or
/// that names a line the model could not see, is dropped.
///
/// Small local models answer loosely, so the parser accepts `12: code`,
/// `Line 12: code`, `12 - code` and fenced/markdown noise around them, and
/// treats `DELETE`, `remove` or a lone `-` as a deletion. Invalid line numbers
/// and no-op replacements are dropped instead of failing the whole review.
/// Languages where `(`, `[` and `{` must close in the same order and where a
/// closing bracket can never open a construct. Shell, Ruby, Perl and the
/// indentation-only languages are deliberately absent: there a `)` can legally
/// appear without a matching opener on the same nesting path.
fn balances_brackets(language: Language) -> bool {
    matches!(
        language,
        Language::Rust
            | Language::Python
            | Language::JavaScript
            | Language::TypeScript
            | Language::Css
            | Language::Json
            | Language::C
            | Language::Cpp
            | Language::Php
            | Language::Java
            | Language::Go
            | Language::CSharp
            | Language::Kotlin
            | Language::Lua
            | Language::Swift
            | Language::Dart
            | Language::Scala
            | Language::Zig
            | Language::Solidity
            | Language::ObjectiveC
            | Language::Groovy
    )
}

/// What a bracket scan has to remember between lines: an open string, an open
/// block comment, or an open Python triple-quoted string.
#[derive(Default)]
struct BracketState {
    quote: Option<char>,
    triple: Option<char>,
    block_comment: bool,
}

fn starts_with(chars: &[char], at: usize, pattern: &[char]) -> bool {
    chars.len() >= at + pattern.len() && chars[at..at + pattern.len()] == *pattern
}

/// Bracket depth change of one line and the position of the first closer that
/// has nothing left to close, counting from `depth`. Strings and comments are
/// skipped, so braces inside them never look like code.
fn scan_brackets(
    line: &str,
    state: &mut BracketState,
    language: Language,
    depth: i32,
) -> (i32, Option<usize>) {
    let chars: Vec<char> = line.chars().collect();
    let line_comment: &[char] = match language {
        Language::Lua => &['-', '-'],
        // CSS has no line comment, and `//` can appear in a URL.
        Language::Css => &[],
        _ => &['/', '/'],
    };
    let mut net = 0i32;
    let mut running = depth;
    let mut extra = None;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if let Some(quote) = state.quote {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == quote {
                state.quote = None;
            }
            index += 1;
            continue;
        }
        if let Some(quote) = state.triple {
            let triple = [quote, quote, quote];
            if starts_with(&chars, index, &triple) {
                state.triple = None;
                index += 3;
                continue;
            }
            index += 1;
            continue;
        }
        if state.block_comment {
            if ch == '*' && chars.get(index + 1) == Some(&'/') {
                state.block_comment = false;
                index += 2;
                continue;
            }
            index += 1;
            continue;
        }
        // Python's `#` comments never appear in the other accepted languages
        // except inside strings, which are already handled above.
        if language == Language::Python && ch == '#' {
            break;
        }
        if !line_comment.is_empty() && starts_with(&chars, index, line_comment) {
            break;
        }
        if ch == '/' && chars.get(index + 1) == Some(&'*') {
            state.block_comment = true;
            index += 2;
            continue;
        }
        if ch == '"' || ch == '\'' {
            let triple = [ch, ch, ch];
            if matches!(language, Language::Python | Language::JavaScript | Language::TypeScript)
                && starts_with(&chars, index, &triple)
            {
                state.triple = Some(ch);
                index += 3;
                continue;
            }
            state.quote = Some(ch);
            index += 1;
            continue;
        }
        match ch {
            '(' | '[' | '{' => {
                net += 1;
                running += 1;
            }
            ')' | ']' | '}' => {
                net -= 1;
                running -= 1;
                if running < 0 && extra.is_none() {
                    extra = Some(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    // A string left open at the end of the line is a syntax error of its own,
    // and pretending it continued would make the next line look unbalanced.
    state.quote = None;
    (net, extra)
}

/// Defects a review can prove by reading the lines themselves. Deliberately
/// narrow: one wrong correction costs more trust than a missed defect, so the
/// only rule is an extra closing bracket, whose fix is unique.
fn local_file_review(lines: &[String], language: Language) -> Vec<FileEdit> {
    let mut edits: Vec<FileEdit> = Vec::new();
    if !balances_brackets(language) {
        return edits;
    }
    let mut state = BracketState::default();
    let mut depth = 0i32;
    for (index, line) in lines.iter().enumerate() {
        let (net, extra) = scan_brackets(line, &mut state, language, depth);
        let Some(position) = extra else {
            depth = (depth + net).max(0);
            continue;
        };
        let kept: String = line
            .chars()
            .enumerate()
            .filter(|(at, _)| *at != position)
            .map(|(_, character)| character)
            .collect();
        let kept = kept.trim_end().to_owned();
        edits.push(FileEdit {
            line: index,
            // The line held nothing but that bracket: delete it whole.
            text: if kept.trim().is_empty() { None } else { Some(kept) },
        });
        // Keep scanning after the fix as if it had been applied.
        depth = (depth + net + 1).max(0);
        if edits.len() >= 3 {
            break;
        }
    }
    edits
}

/// True when a line can be removed without changing what the program does: it
/// repeats the line above, or it sits after a jump statement in the same
/// block. Used to vet every `DELETE` a model proposes.
fn provably_dead(lines: &[String], index: usize) -> bool {
    let Some(line) = lines.get(index) else {
        return false;
    };
    let trimmed = line.trim();
    if trimmed.is_empty() || structural_line(trimmed) {
        return false;
    }
    let Some(previous_index) = (0..index).rev().find(|at| !lines[*at].trim().is_empty()) else {
        return false;
    };
    let previous = lines[previous_index].trim();
    if previous == trimmed {
        return true;
    }
    let indent = |text: &str| text.chars().take_while(|ch| ch.is_whitespace()).count();
    let head = previous.split_whitespace().next().unwrap_or("");
    let jump = matches!(
        head.trim_end_matches(';'),
        "return" | "break" | "continue" | "raise" | "throw" | "goto"
    ) || head.starts_with("panic")
        || head.starts_with("unreachable")
        || head.starts_with("todo");
    indent(line) >= indent(lines[previous_index].as_str()) && jump
}

/// A line whose deletion could not be the local fix a review proposes: a
/// definition, an import, or the line that opens a block.
fn structural_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.ends_with('{') || trimmed.ends_with(':') {
        return true;
    }
    const HEADS: [&str; 22] = [
        "def", "class", "fn", "impl", "struct", "enum", "trait", "mod", "use", "import",
        "from", "package", "namespace", "interface", "function", "export", "async", "#include",
        "#define", "#[", "@", "public",
    ];
    let head = trimmed.split_whitespace().next().unwrap_or("");
    let head = head.trim_end_matches(['(', ':', '{', '=']);
    HEADS.contains(&head)
}

fn parse_file_edits(raw: &str, lines: &[String]) -> Vec<FileEdit> {
    let line_count = lines.len();
    let mut edits: Vec<FileEdit> = Vec::new();
    for raw_line in raw.lines() {
        let line = raw_line.trim().trim_start_matches(['-', '*', '`']);
        let line = line.trim();
        let without_prefix = line
            .strip_prefix("Line ")
            .or_else(|| line.strip_prefix("line "))
            .unwrap_or(line);
        let Some((number, rest)) = without_prefix.split_once(':') else {
            continue;
        };
        let Ok(number) = number.trim().parse::<usize>() else {
            continue;
        };
        if number == 0 || number > line_count {
            continue;
        }
        let index = number - 1;
        if edits.iter().any(|edit| edit.line == index) {
            continue;
        }
        let value = rest.trim().trim_start_matches('`').trim();
        let lowered = value.to_ascii_lowercase();
        let deletion = matches!(
            lowered.as_str(),
            "delete" | "delete this line" | "remove" | "remove this line" | "-" | ""
        );
        // A deletion has to be provable: a repeated line, or code that sits
        // after a `return`/`break`/`raise` in the same block. Anything else
        // could be live code, and a small model proposes `DELETE` for whole
        // files when left unchecked.
        if deletion && !provably_dead(lines, index) {
            continue;
        }
        // Replacing code with a comment is not a correction.
        if !deletion {
            let comment = value.starts_with("//")
                || value.starts_with('#')
                || value.starts_with("/*")
                || value.starts_with("--");
            let original_comment = lines.get(index).is_some_and(|line| {
                let trimmed = line.trim_start();
                trimmed.starts_with("//")
                    || trimmed.starts_with('#')
                    || trimmed.starts_with("/*")
                    || trimmed.starts_with("--")
            });
            if comment && !original_comment {
                continue;
            }
        }
        let text = if deletion {
            None
        } else {
            let value = value.trim_end_matches('`').trim_end();
            // A placeholder or an explanation is not a corrected line.
            let placeholder = value.contains("...")
                || lowered.contains("replacement")
                || lowered.starts_with("note")
                || lowered.starts_with("use ")
                || lowered.starts_with("add ");
            // Writing back the line the model was shown changes nothing; the
            // review exists to fix defects, not to reformat working code.
            let unchanged = lines
                .get(index)
                .is_some_and(|original| normalize_line(original) == normalize_line(value));
            if placeholder || unchanged || value.chars().all(|ch| ch.is_whitespace()) {
                continue;
            }
            Some(value.to_owned())
        };
        edits.push(FileEdit { line: index, text });
        if edits.len() >= 6 {
            break;
        }
    }
    edits
}

fn sanitize(raw: &str, max_lines: usize) -> Option<String> {
    let mut text = raw.replace("\r\n", "\n").replace('\r', "");
    for marker in [FIM_PREFIX, FIM_SUFFIX, FIM_MIDDLE, "<|fim_pad|>", "<|endoftext|>", "<|file_sep|>"] {
        if let Some(index) = text.find(marker) {
            text.truncate(index);
        }
    }
    // Ghost text has to stay readable over the document, so drop the language
    // header and Markdown fences small models like to add, and never show
    // more than the requested number of lines.
    let mut kept: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.contains("Kodemo file:") || trimmed.starts_with("```") {
            continue;
        }
        // Leading blank lines are just the model clearing its throat; once
        // real content started, blank lines keep the code's shape.
        if kept.is_empty() && trimmed.is_empty() {
            continue;
        }
        // Small models sometimes loop on the same line. A repeated adjacent
        // line is never useful in a completion.
        let line = line.trim_end_matches([' ', '\t']);
        if kept.last().is_some_and(|previous| previous.trim() == trimmed && !trimmed.is_empty()) {
            continue;
        }
        // A loop can also repeat a line that is not adjacent. Keep braces and
        // short punctuation-only lines, but never echo a whole code statement.
        if trimmed.len() > 4
            && trimmed.chars().any(|ch| ch.is_alphanumeric())
            && !seen.insert(normalize_line(trimmed))
        {
            continue;
        }
        if trimmed.starts_with("Here is") || trimmed.starts_with("Sure,") {
            continue;
        }
        kept.push(line.to_owned());
        if kept.len() >= max_lines.max(1) {
            break;
        }
    }
    while kept.last().is_some_and(|line| line.trim().is_empty()) {
        kept.pop();
    }
    let first = kept.first_mut()?;
    *first = first.trim_start_matches('`').trim_start().to_owned();
    let out = kept.join("\n");
    if out.trim().is_empty() || out.chars().all(|c| !c.is_alphanumeric()) {
        None
    } else {
        Some(out)
    }
}

/// Drop suggested lines that already exist verbatim in the document. Short
/// structural lines (`}`, `});`, `end`) are kept, since repeating those is
/// normal code rather than a copy of a whole statement.
fn without_existing_lines(
    text: &str,
    existing: &std::collections::HashSet<String>,
) -> Option<String> {
    let normalized: std::collections::HashSet<String> =
        existing.iter().map(|line| normalize_line(line)).collect();
    let mut kept: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let structural = trimmed.len() <= 4 || !trimmed.chars().any(|ch| ch.is_alphanumeric());
        if structural || !normalized.contains(&normalize_line(trimmed)) {
            kept.push(line);
        }
    }
    while kept.last().is_some_and(|line| line.trim().is_empty()) {
        kept.pop();
    }
    let out = kept.join("\n");
    if out.trim().is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Errors that mean "that request failed" rather than "the AI is gone". A
/// timeout or a 5xx from a loaded server is answered by simply asking again on
/// the next keystroke.
fn transient_ai_error(err: &str) -> bool {
    err.contains("returned HTTP")
        || err.contains("Could not read from the AI server")
        || err.contains("Could not write to the AI server")
        || err.contains("did not contain a completion")
}

fn http_post_timeout(
    target: &Endpoint,
    body: &[u8],
    timeout: Duration,
) -> Result<(u16, String), String> {
    let addrs: Vec<_> = (target.host.as_str(), target.port)
        .to_socket_addrs()
        .map_err(|e| format!("Could not resolve {}: {e}", target.host))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("Could not resolve {}.", target.host));
    }
    let mut last_error = String::new();
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(2)) {
            Ok(mut stream) => {
                let _ = stream.set_read_timeout(Some(timeout));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                let request = format!(
                    "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nAccept: application/json\r\n\r\n",
                    target.path,
                    target.address(),
                    body.len()
                );
                stream
                    .write_all(request.as_bytes())
                    .and_then(|_| stream.write_all(body))
                    .map_err(|e| format!("Could not write to the AI server: {e}"))?;
                let mut response = Vec::with_capacity(4096);
                stream
                    .read_to_end(&mut response)
                    .map_err(|e| format!("Could not read from the AI server: {e}"))?;
                return parse_http_response(&response);
            }
            Err(err) => last_error = err.to_string(),
        }
    }
    Err(format!(
        "The AI server is not reachable on {}: {last_error}",
        target.address()
    ))
}

fn parse_http_response(response: &[u8]) -> Result<(u16, String), String> {
    let split = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "Malformed HTTP response from the AI server.".to_owned())?;
    let head = String::from_utf8_lossy(&response[..split]);
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| "Malformed HTTP status from the AI server.".to_owned())?;
    let body = &response[split + 4..];
    let chunked = head.to_ascii_lowercase().contains("transfer-encoding: chunked");
    let bytes = if chunked {
        decode_chunked(body)
    } else {
        body.to_vec()
    };
    Ok((status, String::from_utf8_lossy(&bytes).into_owned()))
}

fn decode_chunked(mut body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(line_end) = body.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_text = String::from_utf8_lossy(&body[..line_end]);
        let size_text = size_text.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_text, 16) else {
            break;
        };
        body = &body[line_end + 2..];
        if size == 0 {
            break;
        }
        if body.len() < size {
            out.extend_from_slice(body);
            break;
        }
        out.extend_from_slice(&body[..size]);
        body = &body[size..];
        if body.starts_with(b"\r\n") {
            body = &body[2..];
        }
    }
    out
}

/// Download one of the two supported Qwen quants into Kodemo's model folder.
/// Shared by the in-app downloader and `kodemo --download-model`.
pub fn download_model_blocking(quant: &str) -> Result<PathBuf, String> {
    let quant = if quant == "q4_0" { "q4_0" } else { "q4_k_m" };
    // Code-only Coder base model: better FIM completions than Instruct and
    // exactly what ghost text is meant to use.
    let name = format!("qwen2.5-coder-0.5b-{quant}.gguf");
    let dir = home_dir().join(".local/share/kodemo/models");
    let target = dir.join(&name);
    if fs::metadata(&target).map(|m| m.len()).unwrap_or(0) > 100_000_000 {
        return Ok(target);
    }
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create the model folder: {e}"))?;
    // Qwen's 0.5B base model has no official GGUF repository; bartowski
    // publishes the conversion used by the FIM ghost-completion default.
    let file = if quant == "q4_0" {
        "Qwen2.5-Coder-0.5B-Q4_0.gguf"
    } else {
        "Qwen2.5-Coder-0.5B-Q4_K_M.gguf"
    };
    let mut urls = vec![
        format!("https://huggingface.co/bartowski/Qwen2.5-Coder-0.5B-GGUF/resolve/main/{file}"),
        format!("https://hf-mirror.com/bartowski/Qwen2.5-Coder-0.5B-GGUF/resolve/main/{file}"),
    ];
    if quant != "q4_0" {
        urls.push(
            "https://huggingface.co/AIronMind/Qwen2.5-Coder-0.5B-Q4_K_M-GGUF/resolve/main/qwen2.5-coder-0.5b-q4_k_m.gguf"
                .to_owned(),
        );
    }
    let partial = target.with_extension("gguf.part");
    let mut last_error = String::new();
    let mut downloaded = false;
    for url in urls {
        let status = Command::new("curl")
            .args([
                "-fL",
                "--retry",
                "2",
                "--connect-timeout",
                "20",
                "-o",
            ])
            .arg(&partial)
            .arg(&url)
            .status()
            .map_err(|e| format!("curl is required to download the model: {e}"))?;
        if status.success() {
            downloaded = true;
            break;
        }
        last_error = format!("Model download failed ({status}) from {url}.");
        let _ = fs::remove_file(&partial);
    }
    if !downloaded {
        return Err(last_error);
    }
    if !crate::installer::gguf_is_valid(&partial) {
        let _ = fs::remove_file(&partial);
        return Err("The downloaded model file is incomplete.".to_owned());
    }
    fs::rename(&partial, &target).map_err(|e| format!("Could not move the model into place: {e}"))?;
    Ok(target)
}

/// Optional chat model, offered by the installer and Settings.
pub fn download_instruct_model_blocking(quant: &str) -> Result<PathBuf, String> {
    let quant = if quant == "q4_0" { "q4_0" } else { "q4_k_m" };
    let name = format!("qwen2.5-coder-0.5b-instruct-{quant}.gguf");
    let dir = home_dir().join(".local/share/kodemo/models");
    let target = dir.join(&name);
    if fs::metadata(&target).map(|m| m.len()).unwrap_or(0) > 100_000_000 {
        return Ok(target);
    }
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create the model folder: {e}"))?;
    let urls = [
        format!("https://huggingface.co/Qwen/Qwen2.5-Coder-0.5B-Instruct-GGUF/resolve/main/{name}"),
        format!("https://hf-mirror.com/Qwen/Qwen2.5-Coder-0.5B-Instruct-GGUF/resolve/main/{name}"),
        format!(
            "https://modelscope.cn/models/Qwen/Qwen2.5-Coder-0.5B-Instruct-GGUF/resolve/master/{name}"
        ),
    ];
    let partial = target.with_extension("gguf.part");
    let mut last_error = String::new();
    let mut downloaded = false;
    for url in urls {
        let status = Command::new("curl")
            .args(["-fL", "--retry", "2", "--connect-timeout", "20", "-o"])
            .arg(&partial)
            .arg(&url)
            .status()
            .map_err(|e| format!("curl is required to download the model: {e}"))?;
        if status.success() {
            downloaded = true;
            break;
        }
        last_error = format!("Model download failed ({status}) from {url}.");
        let _ = fs::remove_file(&partial);
    }
    if !downloaded {
        return Err(last_error);
    }
    if !crate::installer::gguf_is_valid(&partial) {
        let _ = fs::remove_file(&partial);
        return Err("The downloaded model file is incomplete.".to_owned());
    }
    fs::rename(&partial, &target).map_err(|e| format!("Could not move the model into place: {e}"))?;
    Ok(target)
}

/// How the installed llama-server spells "keep the model in RAM".
enum MlockSupport {
    /// llama.cpp 2025+: `--load-mode mmap+mlock`.
    LoadMode,
    /// Older builds: `--mlock`.
    Legacy,
    /// No locking option, or the binary could not be asked.
    Unsupported,
}

/// Ask the server itself which option it accepts. Reading `--help` is the only
/// reliable way: the flag is not tied to any version the client knows about,
/// and unknown options are fatal instead of ignored.
fn mlock_support(server: &Path) -> MlockSupport {
    let mut probe = Command::new(server);
    if let Some(dir) = server.parent() {
        probe.env("LD_LIBRARY_PATH", dir);
    }
    let output = probe
        .arg("--help")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    let Ok(output) = output else {
        return MlockSupport::Unsupported;
    };
    // Newer builds print help on stdout, older ones on stderr.
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    mlock_support_from_help(&text)
}

fn mlock_support_from_help(help: &str) -> MlockSupport {
    if help.contains("--load-mode") {
        MlockSupport::LoadMode
    } else if help.contains("--mlock") {
        MlockSupport::Legacy
    } else {
        MlockSupport::Unsupported
    }
}

/// Bytes this process may lock into RAM (`RLIMIT_MEMLOCK`). `u64::MAX` when
/// unlimited, 0 when the limit cannot be read.
#[cfg(unix)]
fn memlock_budget_bytes() -> u64 {
    unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_MEMLOCK, &mut limit) != 0 {
            return 0;
        }
        if limit.rlim_max == libc::RLIM_INFINITY {
            u64::MAX
        } else {
            limit.rlim_max as u64
        }
    }
}

#[cfg(not(unix))]
fn memlock_budget_bytes() -> u64 {
    u64::MAX
}

fn available_memory_kb() -> Option<u64> {
    let raw = fs::read_to_string("/proc/meminfo").ok()?;
    raw.lines().find_map(|line| {
        let rest = line.strip_prefix("MemAvailable:")?;
        rest.split_whitespace().next()?.parse::<u64>().ok()
    })
}

fn cache_path() -> PathBuf {
    let base = std::env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home_dir().join(".cache"));
    base.join("kodemo/ai-server.log")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mlock_option_matches_server_support() {
        let modern = "  -lm,   --load-mode MODE   model loading mode (default: auto)\n\
                      - mmap+mlock: mmap + force system to keep model in RAM";
        assert!(matches!(
            mlock_support_from_help(modern),
            MlockSupport::LoadMode
        ));
        let legacy = "  --mlock                   force system to keep model in RAM";
        assert!(matches!(
            mlock_support_from_help(legacy),
            MlockSupport::Legacy
        ));
        assert!(matches!(
            mlock_support_from_help("--no-mmap   do not memory-map the model"),
            MlockSupport::Unsupported
        ));
    }

    #[test]
    fn fim_sanitizer_drops_markers() {
        let text = sanitize("println!(\"hi\");<|fim_pad|>garbage", 1).unwrap();
        assert_eq!(text, "println!(\"hi\");");
    }

    #[test]
    fn boosted_sanitizer_keeps_blocks() {
        let text = sanitize("let a = 1;\nlet b = 2;\n\nlet c = a + b;", 8).unwrap();
        assert_eq!(text, "let a = 1;\nlet b = 2;\n\nlet c = a + b;");
        let single = sanitize("let a = 1;\nlet b = 2;", 1).unwrap();
        assert_eq!(single, "let a = 1;");
    }

    #[test]
    fn language_preamble_uses_correct_comment_syntax() {
        assert_eq!(
            language_preamble(Language::Python).unwrap(),
            "# Kodemo file: Python\n"
        );
        assert_eq!(
            language_preamble(Language::Html).unwrap(),
            "<!-- Kodemo file: HTML -->\n"
        );
        assert!(language_preamble(Language::Json).is_none());
    }

    #[test]
    fn sanitizer_skips_language_header() {
        let text = sanitize("// Kodemo file: Rust\nlet x = 1;", 1).unwrap();
        assert_eq!(text, "let x = 1;");
    }

    #[test]
    fn ghost_prefix_reads_the_whole_file_from_the_top() {
        let chars: Vec<char> = "use a;\n\nfn main() {\n    let x = 1;\n}".chars().collect();
        // A short file is sent in full, so the prompt cache stays warm while
        // the user types on the current line.
        assert_eq!(
            file_prefix(&chars, 36, 4_000),
            "use a;\n\nfn main() {\n    let x = 1;\n}"
        );
        // Typing inside the line must not change where the prefix starts.
        assert!(file_prefix(&chars, 33, 4_000).starts_with("use a;\n\nfn main() {"));
    }

    #[test]
    fn ghost_prefix_falls_back_to_a_line_aligned_window() {
        let chars: Vec<char> = "aaaaaaaa\nbbbbbbbb\ncccccccc\ndddddddd".chars().collect();
        let prefix = file_prefix(&chars, chars.len(), 20);
        // Never starts in the middle of a line.
        assert_eq!(prefix, "cccccccc\ndddddddd");
    }

    #[test]
    fn suggestions_that_close_more_blocks_than_open_are_dropped() {
        let text = "fn main() {\n    if ok {\n";
        let open = bracket_depth(&text[..text.len() - 1].chars().collect::<Vec<_>>().as_slice());
        assert!(!closes_too_many("        run();", &open));
        assert!(closes_too_many("        }\n    }\n}", &open));
    }

    #[test]
    fn prose_is_not_offered_as_code() {
        assert!(looks_like_prose("This function should return a number."));
        assert!(looks_like_prose("Here is the corrected version"));
        assert!(!looks_like_prose("let total = items.len();"));
        assert!(!looks_like_prose("// Keep the guard: the list can be empty."));
        assert!(!looks_like_prose("return result"));
        // Bare-word expressions are common in Python and must survive.
        assert!(!looks_like_prose("return total + tax"));
        assert!(!looks_like_prose("print the result to stdout"));
        assert!(!looks_like_prose("x * y"));
        assert!(looks_like_prose("you probably want to handle this case"));
    }

    #[test]
    fn endpoint_defaults_to_completion() {
        let endpoint = Endpoint::parse("http://127.0.0.1:8090").unwrap();
        assert_eq!(endpoint.path, "/completion");
        assert_eq!(endpoint.port, 8090);
    }

    #[test]
    fn ghost_text_skips_lines_already_in_the_file() {
        let existing: std::collections::HashSet<String> =
            ["let x = 1;", "println!(\"hi\");", "}"]
                .into_iter()
                .map(str::to_owned)
                .collect();
        let fresh = without_existing_lines("let y = 2;\nlet x = 1;\n}", &existing)
            .expect("keeps the new statement");
        assert_eq!(fresh, "let y = 2;\n}");
        assert!(without_existing_lines("let x = 1;\nprintln!(\"hi\");", &existing).is_none());
    }

    #[test]
    fn ghost_text_ignores_different_indentation() {
        let existing: std::collections::HashSet<String> =
            ["if ready {", "run();"].into_iter().map(str::to_owned).collect();
        // Same statements, four spaces of indentation: nothing new to offer.
        assert!(without_existing_lines("    if ready {\n        run();", &existing).is_none());
        assert_eq!(
            without_existing_lines("    if ready {\n    stop();", &existing).unwrap(),
            "    stop();"
        );
    }

    #[test]
    fn ghost_text_never_echoes_the_caret_line_or_suffix() {
        assert!(echoes_line("return result;", "  return result;"));
        assert!(!echoes_line("return other;", "return result;"));
        assert!(echoes_suffix("if count > 0 {", "if count > 0 {"));
        assert!(!echoes_suffix("if count > 0 {", ""));
        // A two-character suffix is too short to judge and is allowed.
        assert!(!echoes_suffix("x", "x;"));
    }

    #[test]
    fn file_review_parses_insertions_and_deletions() {
        let raw = "Here are my suggestions:\n\
                   12: let total = items.len();\n\
                   - 40: DELETE\n\
                   Line 7: `return None;`\n\
                   99: out of range\n\
                   12: duplicate line\n\
                   5: -";
        let mut lines: Vec<String> = (1..=60).map(|n| format!("let item{n} = {n};")).collect();
        // Line 39 jumps away, so line 40 can never run. Line 4 does the same
        // for line 5. A deletion anywhere else is refused.
        lines[38] = "    return value;".to_owned();
        lines[39] = "    let unused = 1;".to_owned();
        lines[3] = "return early;".to_owned();
        lines[4] = "let dead = 0;".to_owned();
        let edits = parse_file_edits(raw, &lines);
        assert_eq!(edits.len(), 4);
        assert_eq!(edits[0].line, 11);
        assert_eq!(edits[0].text.as_deref(), Some("let total = items.len();"));
        assert_eq!(edits[1].line, 39);
        assert_eq!(edits[1].text, None);
        assert_eq!(edits[2].line, 6);
        assert_eq!(edits[2].text.as_deref(), Some("return None;"));
        assert_eq!(edits[3].text, None);
    }

    #[test]
    fn file_review_ignores_plain_code() {
        // A completion that is just code must not be mistaken for line edits,
        // otherwise accepting the review would rewrite random lines.
        let lines: Vec<String> = (1..=10).map(|n| format!("old line {n}")).collect();
        assert!(parse_file_edits("let x = 1;\nif ready {\nrun();\n}", &lines).is_empty());
    }

    #[test]
    fn file_review_skips_unchanged_and_placeholder_lines() {
        let lines: Vec<String> = vec![
            "let x = 1;".to_owned(),
            "if let Some(value) = map.get(key) {".to_owned(),
            "    println!(\"done\");".to_owned(),
        ];
        let raw = "1: let x = 1;\n\
                   2: if let Some(value) = map.get(key) {\n\
                   3: replacement for line 3\n\
                   3: ...";
        // Restating a correct line, a placeholder and an ellipsis are all
        // rejected; the two identical suggestions for line 3 collapse.
        assert!(parse_file_edits(raw, &lines).is_empty());
    }

    #[test]
    fn local_review_flags_an_extra_closing_bracket() {
        let lines: Vec<String> = ["fn main() {", "    let x = 1;", "}", "}"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let edits = local_file_review(&lines, Language::Rust);
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].line, 3);
        // The line held only the stray brace, so the correction is to remove it.
        assert_eq!(edits[0].text, None);
    }

    #[test]
    fn local_review_leaves_code_inside_strings_alone() {
        let lines: Vec<String> = [
            "fn main() {",
            "    println!(\"}} {\");",
            "    let text = ')';",
            "}",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        assert!(local_file_review(&lines, Language::Rust).is_empty());
    }

    #[test]
    fn local_review_keeps_the_rest_of_a_stray_closer_line() {
        let lines: Vec<String> = ["let x = (1 + 2));", "let y = 3;"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let edits = local_file_review(&lines, Language::Rust);
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].line, 0);
        assert_eq!(edits[0].text.as_deref(), Some("let x = (1 + 2);"));
    }

    #[test]
    fn local_review_skips_languages_where_a_closer_opens_a_block() {
        let lines: Vec<String> = ["case $x in", "a) echo hi;;", "esac"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert!(local_file_review(&lines, Language::Shell).is_empty());
    }

    #[test]
    fn a_review_never_deletes_a_definition_or_an_import() {
        let lines: Vec<String> = vec![
            "import os".to_owned(),
            "def run():".to_owned(),
            "    return 1".to_owned(),
        ];
        // No line here is provably dead, so none of the deletions survive.
        assert!(parse_file_edits("1: DELETE\n2: DELETE\n3: DELETE", &lines).is_empty());
    }

    #[test]
    fn chat_endpoint_is_derived_from_the_completion_url() {
        assert_eq!(
            chat_completions_url("http://127.0.0.1:8091/completion"),
            "http://127.0.0.1:8091/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("http://127.0.0.1:8091/v1/completions/"),
            "http://127.0.0.1:8091/v1/chat/completions"
        );
    }

    #[test]
    fn chunked_bodies_are_decoded() {
        assert_eq!(decode_chunked(b"4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n"), b"Wikipedia");
    }
}
