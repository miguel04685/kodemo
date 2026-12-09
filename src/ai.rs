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
// Ghost suggestions only need local context. Keeping the prompt small matters
// a lot on low-end CPUs: prefill is the dominant cost of a request. Once the
// user accepts a suggestion, the request widens to offer a full block.
const MAX_PREFIX_CHARS: usize = 160;
const MAX_SUFFIX_CHARS: usize = 64;
/// Three previous lines give the model enough structure to infer indentation
/// and naming. The anchor sits on a line boundary, so llama.cpp's prompt cache
/// makes this extra context almost free after the first request.
const CONTEXT_LINES: usize = 3;
/// Accepted suggestions make the next request grow by this many lines and
/// tokens, up to `MAX_BOOST` steps.
const MAX_BOOST: u8 = 3;

#[derive(Clone, Debug)]
pub struct Suggestion {
    pub text: String,
    /// Character index in the document where this suggestion starts.
    pub start: usize,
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
    request_start: usize,
    /// The text before the caret on its line when the request was sent.
    request_line: String,
    /// The text after the caret on its line. A model that echoes the suffix
    /// would insert code that is already there.
    request_suffix: String,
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
    chat_pending: Option<u64>,
    chat_result: Option<Result<String, String>>,
    review_result: Option<Result<String, String>>,
    review_pending: bool,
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
            request_start: 0,
            request_line: String::new(),
            request_suffix: String::new(),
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
            review_pending: false,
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
        if !self.enabled || self.chat_status.is_busy() {
            return false;
        }
        if !self.chat_ready() {
            self.ensure_chat_server(settings);
            return false;
        }
        self.chat_result = None;
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.chat_pending = Some(seq);
        let endpoint = self.chat_endpoint.clone();
        let model = self.chat_model.clone();
        let tx = self.tx.clone();
        let _ = thread::Builder::new()
            .name("kodemo-ai-chat".to_owned())
            .spawn(move || {
                let result = completion_request(&endpoint, &model, &prompt, max_tokens, true, true);
                let _ = tx.send(AiEvent::Chat { seq, result });
            });
        true
    }

    /// Ask for a code review; the response is surfaced as diagnostics instead
    /// of as a chat bubble.
    pub fn request_review(
        &mut self,
        prompt: String,
        max_tokens: usize,
        settings: &Settings,
    ) -> bool {
        if self.request_chat(prompt, max_tokens, settings) {
            self.review_pending = true;
            true
        } else {
            false
        }
    }

    pub fn take_chat(&mut self) -> Option<Result<String, String>> {
        self.chat_result.take()
    }

    pub fn take_review(&mut self) -> Option<Result<String, String>> {
        self.review_result.take()
    }

    pub fn invalidate(&mut self) {
        self.suggestion = None;
        self.pending_seq = None;
        self.request_started = None;
        if self.status == AiStatus::Thinking {
            self.status = AiStatus::Ready;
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

    fn context_lines(&self) -> usize {
        CONTEXT_LINES + self.boost as usize * 2
    }

    fn prefix_budget(&self) -> usize {
        (MAX_PREFIX_CHARS + self.boost as usize * 160).min(640)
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
                    if self.chat_pending == Some(seq) || self.chat_pending.is_none() {
                        self.chat_pending = None;
                        if self.review_pending {
                            self.review_result = Some(result);
                        } else {
                            self.chat_result = Some(result);
                        }
                        self.review_pending = false;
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
                                self.status = AiStatus::Unavailable(err);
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
        if !self.enabled || self.pending_seq.is_some() {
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
        let start = prefix_start(&chars, cursor_char, self.context_lines(), self.prefix_budget());
        let suffix_budget = MAX_SUFFIX_CHARS + self.boost as usize * 120;
        let end = (cursor_char + suffix_budget).min(chars.len());
        // Starting at a stable line boundary lets llama.cpp reuse its prompt
        // cache while the user types on the same line.
        let prefix: String = chars[start..cursor_char].iter().collect();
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
        let max_tokens = if self.boost == 0 {
            self.max_tokens.clamp(12, 20)
        } else {
            (self.max_tokens.max(64) + self.boost as usize * 32).min(240)
        };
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
                    completion_request(&endpoint, &model, &prompt, max_tokens, multi_line, false);
                let _ = tx.send(AiEvent::Completion { seq, result });
            });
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
                    completion_request(&endpoint, &model, &prompt, max_tokens, multi_line, false);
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
) -> Result<String, String> {
    let target = Endpoint::parse(endpoint)?;
    // A single-line hint stops at the newline. A boosted request lets the
    // model finish the block, so only the FIM markers terminate it.
    let stops: Vec<&str> = if multi_line {
        vec![FIM_PREFIX, FIM_SUFFIX, "<|fim_pad|>", "<|endoftext|>", "<|file_sep|>"]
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
    let temperature = if chat { 0.65 } else { 0.3 };
    let repeat_penalty = if chat { 1.08 } else { 1.12 };
    let (presence_penalty, frequency_penalty) = if chat { (0.0, 0.0) } else { (0.45, 0.25) };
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
    let (status, raw) = http_post(&target, body.as_bytes())?;
    if !(200..300).contains(&status) {
        let preview: String = raw.chars().take(240).collect();
        return Err(format!("AI server returned HTTP {status}: {preview}"));
    }
    let value: Value =
        serde_json::from_str(&raw).map_err(|e| format!("AI server returned invalid JSON: {e}"))?;
    completion_text(&value)
        .ok_or_else(|| "The AI response did not contain a completion.".to_owned())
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

/// A tiny, language-correct header that anchors Qwen to the file type.
/// Start the FIM prefix at a line boundary, normally two lines above the
/// cursor. The anchor stays put while typing on the current line, which makes
/// llama.cpp's prompt cache effective on slow machines.
fn prefix_start(chars: &[char], cursor: usize, context_lines: usize, budget: usize) -> usize {
    let cursor = cursor.min(chars.len());
    let mut start = 0;
    let mut seen = 0;
    let mut i = cursor;
    while i > 0 {
        i -= 1;
        if chars[i] == '\n' {
            seen += 1;
            start = i + 1;
            if seen > context_lines {
                break;
            }
        }
    }
    if cursor.saturating_sub(start) > budget {
        // A very long line would make the prompt expensive; keep just that
        // line. Its start remains stable while the cursor moves within it.
        let mut line_start = 0;
        let mut i = cursor;
        while i > 0 {
            i -= 1;
            if chars[i] == '\n' {
                line_start = i + 1;
                break;
            }
        }
        start = if line_start > 0 {
            line_start
        } else {
            cursor.saturating_sub(budget)
        };
    }
    start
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

fn http_post(target: &Endpoint, body: &[u8]) -> Result<(u16, String), String> {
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
                let _ = stream.set_read_timeout(Some(Duration::from_secs(90)));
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
    fn prefix_starts_at_a_stable_line_boundary() {
        let chars: Vec<char> = "a\nb\nc\nd".chars().collect();
        assert_eq!(prefix_start(&chars, 7, 2, 120), 2);
        // Typing on the same line must not move the anchor.
        assert_eq!(prefix_start(&chars, 6, 2, 120), 2);
        // A boosted request has a larger context budget but this short
        // document has no earlier line to include.
        assert_eq!(prefix_start(&chars, 7, 4, 120), 2);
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
    fn chunked_bodies_are_decoded() {
        assert_eq!(decode_chunked(b"4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n"), b"Wikipedia");
    }
}
