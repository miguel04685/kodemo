use crate::ai::{AiEngine, AiStatus, FileEdit};
use crate::ai_plan::{self, AiPlan};
use crate::installer::{self, InstallJob};
use crate::assist;
use crate::explorer::{Explorer, ExplorerAction};
use crate::file_picker::{FilePicker, PickerMode};
use crate::fs_util;
use crate::i18n::{t, theme_name};
use crate::icons::{self, Icon};
use crate::native_picker::{NativePickMode, NativePicker};
use crate::php_server::{PhpServer, PhpStage, PhpStatus};
use crate::preview::{self, HoverPreview};
use crate::preview_server::PreviewServer;
use crate::plugins::{self, InstalledPlugin};
use crate::run::{self, RunAction};
use crate::settings::{format_relative, home_dir, EnergyBackup, Lang, Settings};
use crate::syntax::{self, Language};
use crate::system::{HardwareInfo, ProcSampler};
use crate::templates;
use crate::terminal::Terminal;
use crate::theme::{self, ThemePalette};
use crate::util;
use crate::webview::{PreviewStatus, PreviewWebView};
use crate::welcome;
use eframe::egui::{
    self, Align, Align2, CentralPanel, Color32, ComboBox, CornerRadius, FontId, Frame, Id, Key,
    Layout, Margin, Modal, Modifiers, Pos2, RichText, ScrollArea, Sense, SidePanel, Stroke,
    StrokeKind, TextEdit, TopBottomPanel, Ui, Vec2,
};
use egui::text::{CCursor, CCursorRange};
use egui::widgets::text_edit::TextEditState;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

fn deletion_roots(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort();
    paths.dedup();
    let mut roots: Vec<PathBuf> = Vec::new();
    for path in paths {
        if !roots.iter().any(|parent| {
            path.starts_with(parent)
                && fs::symlink_metadata(parent).is_ok_and(|metadata| metadata.is_dir())
        }) {
            roots.push(path);
        }
    }
    roots
}

fn delete_confirmed_paths(paths: &[PathBuf]) -> (Vec<PathBuf>, Vec<String>) {
    let mut deleted = Vec::new();
    let mut errors = Vec::new();
    for path in paths {
        let result = fs::symlink_metadata(path).and_then(|metadata| {
            if metadata.is_dir() {
                fs::remove_dir_all(path)
            } else {
                fs::remove_file(path)
            }
        });
        match result {
            Ok(()) => deleted.push(path.clone()),
            Err(err) => errors.push(format!("{}: {err}", path.display())),
        }
    }
    (deleted, errors)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Activity {
    Explorer,
    Search,
    Git,
    Extensions,
    Ai,
}

impl Activity {
    fn title(self, lang: Lang) -> &'static str {
        match self {
            Self::Explorer => t(lang, "EXPLORER", "EXPLORADOR"),
            Self::Search => t(lang, "SEARCH", "PESQUISAR"),
            Self::Git => t(lang, "SOURCE CONTROL", "CONTROLE DE CÓDIGO"),
            Self::Extensions => t(lang, "EXTENSIONS", "EXTENSÕES"),
            Self::Ai => t(lang, "KODEMO AI", "KODEMO IA"),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Explorer => Icon::Files,
            Self::Search => Icon::Search,
            Self::Git => Icon::Branch,
            Self::Extensions => Icon::Extensions,
            Self::Ai => Icon::Sparkle,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AboutTab {
    Overview,
    Story,
    Qa,
    License,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelTab {
    Problems,
    Output,
    Terminal,
}

#[derive(Clone, Debug, PartialEq)]
enum Command {
    NewFile,
    NewFolder,
    RenameWorkspace,
    OpenFile,
    OpenFolder,
    GenerateProject,
    Save,
    SaveAs,
    SaveAll,
    CloseTab,
    CloseOthers,
    CloseAll,
    CloseProject,
    CompileProject,
    DebugWithAi,
    DesignTools,
    OpenSettings,
    OpenAbout,
    OpenHelp,
    QuickOpen,
    CommandPalette,
    FindInFiles,
    GoToLine,
    ToggleSidebar,
    TogglePanel,
    TogglePreview,
    ToggleTerminal,
    ToggleWordWrap,
    ToggleComment,
    ToggleMinimap,
    ToggleGhost,
    FileGhost,
    ToggleAi,
    ToggleEnergySaver,
    StartPreview,
    ReloadPreview,
    TogglePhpAdminer,
    ImportSqlToSqlite,
    RunProject,
    OpenInBrowser,
    RestartAi,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ToggleFullscreen,
    NewTerminal,
    ClearTerminal,
    CopyPath,
    RevealActive,
    OpenRecentFile(String),
    OpenRecentFolder(String),
    RunPlugin(PathBuf, Vec<String>, Option<PathBuf>),
    ForgetRecent(String, bool),
    ClearRecent,
    SetActivity(Activity),
    Theme(String),
    Exit,
}

#[derive(Clone, Debug)]
enum ExplorerIntent {
    Action(ExplorerAction),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImportKind {
    Theme,
    Font,
    Wallpaper,
}

struct Document {
    id: u64,
    path: Option<PathBuf>,
    /// Destination chosen in the native create dialog while this buffer is
    /// still intentionally unsaved.
    target: Option<PathBuf>,
    title: String,
    text: String,
    saved_text: String,
    language: Language,
    /// When set, the editor renders a rich media preview instead of text.
    media: Option<crate::preview::Kind>,
    cursor_char: usize,
    pending_cursor: Option<usize>,
    last_edit: Instant,
}

impl Document {
    fn modified(&self) -> bool {
        self.text != self.saved_text
    }
}

struct HighlightCache {
    doc_id: u64,
    text_hash: u64,
    wrap_width: f32,
    galley: std::sync::Arc<egui::Galley>,
}

/// Precomputed minimap bars for one document and size. The minimap used to
/// rescan up to 240 lines and allocate their strings on every frame; now the
/// bars are rebuilt only when the text, document, size or theme changes.
struct MinimapCache {
    doc_id: u64,
    text_hash: u64,
    width: u32,
    height: u32,
    bars: Vec<(egui::Rect, Color32)>,
}

struct CompletionState {
    open: bool,
    doc_id: u64,
    start: usize,
    prefix: String,
    text_hash: u64,
    items: Vec<assist::CompletionItem>,
    selected: usize,
    scroll_to_selected: bool,
    anchor: Option<Pos2>,
    bounds: egui::Rect,
    popup_rect: Option<egui::Rect>,
    suppress: Option<(u64, u64, usize)>,
}

impl Default for CompletionState {
    fn default() -> Self {
        Self {
            open: false,
            doc_id: 0,
            start: 0,
            prefix: String::new(),
            text_hash: 0,
            items: Vec::new(),
            selected: 0,
            scroll_to_selected: false,
            anchor: None,
            bounds: egui::Rect::NOTHING,
            popup_rect: None,
            suppress: None,
        }
    }
}

impl CompletionState {
    fn close(&mut self) {
        self.open = false;
        self.items.clear();
        self.prefix.clear();
        self.anchor = None;
        self.popup_rect = None;
    }

    fn dismiss(&mut self, cursor: usize) {
        self.suppress = Some((self.doc_id, self.text_hash, cursor));
        self.close();
    }

    fn is_suppressed(&mut self, doc_id: u64, text_hash: u64, cursor: usize) -> bool {
        if self.suppress == Some((doc_id, text_hash, cursor)) {
            return true;
        }
        self.suppress = None;
        false
    }

    fn matching_ghost<'a>(
        &self,
        suggestion: Option<&'a crate::ai::Suggestion>,
        doc_id: u64,
        cursor: usize,
    ) -> Option<&'a crate::ai::Suggestion> {
        suggestion.filter(|ghost| {
            self.open && self.doc_id == doc_id && ghost.start == cursor && !ghost.text.is_empty()
        })
    }

    fn pointer_interacting(&self, ctx: &egui::Context) -> bool {
        self.open && self.popup_rect.is_some_and(|rect| {
            ctx.input(|input| {
                (input.pointer.any_down() || input.pointer.any_released())
                    && input.pointer.interact_pos().is_some_and(|pos| rect.contains(pos))
            })
        })
    }

    fn keep_editor_focus(&self, ctx: &egui::Context, editor: Id, focused: bool) -> bool {
        if focused {
            return true;
        }
        if self.pointer_interacting(ctx) {
            ctx.memory_mut(|memory| memory.request_focus(editor));
            return true;
        }
        false
    }

    fn handle_keys(&mut self, ctx: &egui::Context, cursor: usize, has_ghost: bool) -> CompletionKey {
        if !self.open {
            return CompletionKey::None;
        }
        let count = self.items.len() + usize::from(has_ghost);
        self.selected = self.selected.min(count.saturating_sub(1));
        if has_ghost && ctx.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::Enter)) {
            return CompletionKey::AcceptGhost;
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            self.dismiss(cursor);
            return CompletionKey::Handled;
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::ArrowDown)) {
            if count > 0 {
                self.selected = (self.selected + 1).min(count - 1);
                self.scroll_to_selected = true;
            }
            ctx.request_repaint();
            return CompletionKey::Handled;
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::ArrowUp)) {
            self.selected = self.selected.saturating_sub(1);
            self.scroll_to_selected = true;
            ctx.request_repaint();
            return CompletionKey::Handled;
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Tab)) {
            return self.selection_action(self.selected, has_ghost);
        }
        if ctx.input(|input| input.key_pressed(Key::Enter)) {
            self.close();
        }
        CompletionKey::None
    }

    fn selection_action(&self, index: usize, has_ghost: bool) -> CompletionKey {
        if index < self.items.len() {
            CompletionKey::Accept(index)
        } else if has_ghost && index == self.items.len() {
            CompletionKey::AcceptGhost
        } else {
            CompletionKey::None
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum CompletionKey {
    None,
    Handled,
    Accept(usize),
    AcceptGhost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstallTarget {
    CodeModel,
    InstructModel,
    Llama,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DiagnosticSpan {
    start: usize,
    end: usize,
}

#[derive(Clone, Debug)]
struct SearchHit {
    path: PathBuf,
    line: usize,
    column: usize,
    text: String,
}

struct SearchState {
    query: String,
    case_sensitive: bool,
    whole_word: bool,
    hits: Vec<SearchHit>,
    searching: bool,
    rx: Option<Receiver<Vec<SearchHit>>>,
    last_started: String,
    focus: bool,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            query: String::new(),
            case_sensitive: false,
            whole_word: false,
            hits: Vec::new(),
            searching: false,
            rx: None,
            last_started: String::new(),
            focus: false,
        }
    }
}

#[derive(Default)]
struct GitState {
    branch: String,
    changes: Vec<(String, String)>,
    error: Option<String>,
    loaded_for: Option<PathBuf>,
}

struct QuickOpen {
    open: bool,
    files_mode: bool,
    query: String,
    selected: usize,
    files: Vec<PathBuf>,
    just_opened: bool,
}

impl Default for QuickOpen {
    fn default() -> Self {
        Self {
            open: false,
            files_mode: false,
            query: String::new(),
            selected: 0,
            files: Vec::new(),
            just_opened: false,
        }
    }
}

#[derive(Clone, Debug)]
enum PromptKind {
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
    GoToLine,
}

#[derive(Clone)]
struct PromptDialog {
    kind: PromptKind,
    title: String,
    value: String,
    error: Option<String>,
    just_opened: bool,
}

#[derive(Clone, Debug)]
enum ConfirmKind {
    CloseTab(usize),
    Delete(Vec<PathBuf>),
    CloseApp,
    CloseProject,
}

struct ConfirmDialog {
    kind: ConfirmKind,
    message: String,
}

enum StatusKind {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Clone, Debug)]
struct CodeProblem {
    path: Option<PathBuf>,
    line: Option<usize>,
    column: Option<usize>,
    message: String,
    warning: bool,
}

struct MissingTool {
    /// (executable, apt package) pairs needed before the task can start.
    tools: Vec<(String, String)>,
}

impl MissingTool {
    /// Unique apt packages, so aliases like `cc`/`gcc` install only once.
    fn packages(&self) -> String {
        let mut packages: Vec<&str> = Vec::new();
        for (_, package) in &self.tools {
            if !packages.contains(&package.as_str()) {
                packages.push(package);
            }
        }
        packages.join(" ")
    }
}

struct ColorPickState {
    doc_id: u64,
    start: usize,
    end: usize,
    color: Color32,
    hex_buffer: String,
    anchor: Pos2,
    hovered: bool,
}

struct StatusMessage {
    text: String,
    kind: StatusKind,
    at: Instant,
}

pub struct KodemoApp {
    settings: Settings,
    palette: ThemePalette,
    explorer: Explorer,
    docs: Vec<Document>,
    active: usize,
    next_doc_id: u64,
    activity: Activity,
    show_sidebar: bool,
    /// Focus Mode reveal state for the auto-hidden chrome. Each value is true
    /// while the pointer is near the edge that owns that piece of chrome.
    focus_left_reveal: bool,
    focus_right_reveal: bool,
    focus_tabs_reveal: bool,
    focus_status_reveal: bool,
    sidebar_resizing: bool,
    sidebar_visible_width: f32,
    /// Linear 0..1 travel of the sidebar slide, advanced one display frame at
    /// a time so the edge moves the same distance on every frame.
    sidebar_slide: f32,
    show_panel: bool,
    /// Same travel for the bottom panel, which slides vertically.
    bottom_slide: f32,
    /// Terminal height the stored panel layout was last made for, so a layout
    /// left over from another size does not win over the setting.
    bottom_height_applied: f32,
    /// Recent frame durations, used to find the display's frame period.
    frame_times: [f32; 15],
    frame_time_at: usize,
    show_preview: bool,
    panel_tab: PanelTab,
    settings_open: bool,
    settings_snapshot: Option<Settings>,
    about_open: bool,
    about_tab: AboutTab,
    help_open: bool,
    quick: QuickOpen,
    picker: FilePicker,
    native_picker: NativePicker,
    import_picker: NativePicker,
    import_kind: Option<ImportKind>,
    prompt: Option<PromptDialog>,
    confirm: Option<ConfirmDialog>,
    search: SearchState,
    git: GitState,
    terminal: Terminal,
    plugins: Vec<InstalledPlugin>,
    problems: Vec<CodeProblem>,
    output: Vec<String>,
    status: Option<StatusMessage>,
    pending_command: Option<Command>,
    pending_explorer: Option<ExplorerIntent>,
    pending_open: Option<(PathBuf, Option<usize>)>,
    pending_close_tab: Option<usize>,
    highlight_cache: Option<HighlightCache>,
    minimap_cache: Option<MinimapCache>,
    file_cache: Option<(PathBuf, Vec<PathBuf>)>,
    completion: CompletionState,
    color_pick: Option<ColorPickState>,
    design_open: bool,
    design_radius: f32,
    design_shadow_x: f32,
    design_shadow_y: f32,
    design_shadow_blur: f32,
    design_shadow_spread: f32,
    design_shadow_alpha: u8,
    design_font_size: f32,
    design_font_family: String,
    hover_preview: HoverPreview,
    media_texture: Option<(PathBuf, egui::TextureHandle, Vec2)>,
    media_error: Option<PathBuf>,
    media_audio: Option<(PathBuf, std::process::Child)>,
    editor_hover: Option<(PathBuf, egui::Rect)>,
    /// True while a mouse selection started in the code editor is still being
    /// dragged, even after the pointer leaves the text and selection follows
    /// it by scrolling.
    editor_selecting: bool,
    ai: AiEngine,
    ai_due: Option<Instant>,
    chat_messages: Vec<(bool, String)>,
    chat_input: String,
    chat_busy: bool,
    pending_chat_prompt: Option<String>,
    ai_plan: Option<AiPlan>,
    ai_plan_error: Option<String>,
    plan_generate_project: bool,
    install_job: Option<(InstallTarget, InstallJob)>,
    missing_tool: Option<MissingTool>,
    /// True while a dismissed dialog is fading out. The data stays around for
    /// the 130 ms animation and is dropped once the opacity reaches zero.
    prompt_fading: bool,
    confirm_fading: bool,
    missing_tool_fading: bool,
    color_pick_fading: bool,
    ai_review: Vec<String>,
    ai_underlines: Vec<DiagnosticSpan>,
    /// The line edits a whole-file review is showing, kept next to the red
    /// spans so the editor can paint the green corrections and the deletion
    /// markers without re-reading the engine.
    ai_review_edits: Vec<FileEdit>,
    ghost_shown_at: Option<Instant>,
    ghost_attempts: u8,
    /// Whether the current whole-file review already painted its red lines.
    review_marked: bool,
    ghost_controls_rect: Option<egui::Rect>,
    hardware: HardwareInfo,
    proc_stats: ProcSampler,
    banner: Option<egui::TextureHandle>,
    detective: Option<egui::TextureHandle>,
    update_available: Option<String>,
    update_rx: Option<Receiver<String>>,
    update_dismissed: bool,
    preview: PreviewWebView,
    php: PhpServer,
    php_webview: PreviewWebView,
    show_php_admin: bool,
    /// Workspace-relative page served by the built-in PHP server, with a
    /// leading slash. `None` shows Adminer instead.
    php_page: Option<String>,
    pending_php_rect: Option<egui::Rect>,
    preview_server: Option<PreviewServer>,
    preview_error: Option<String>,
    preview_width: f32,
    preview_resizing: bool,
    preview_drag_offset: f32,
    php_width: f32,
    php_resizing: bool,
    php_drag_offset: f32,
    preview_url: String,
    preview_url_input: String,
    preview_target_doc: Option<u64>,
    pending_preview_rect: Option<egui::Rect>,
    tab_indicator_x: f32,
    tab_indicator_width: f32,
    /// Wheel distance accumulated over the tab strip. One mouse notch switches
    /// a single tab, no matter how many frames egui spreads it across.
    tab_wheel_accum: f32,
    tab_wheel_time: f64,
    tab_wheel_last_switch: f64,
    software: bool,
    logo: Option<egui::TextureHandle>,
    applied_font_size: f32,
    applied_accessibility: bool,
    applied_font_family: String,
    applied_editor_font_family: String,
    applied_custom_font: Option<String>,
    /// Decoded editor wallpaper, kept with its GPU textures while the path in
    /// the settings does not change.
    wallpaper: Option<crate::wallpaper::Wallpaper>,
    wallpaper_applied: Option<String>,
    window_title: String,
    settings_dirty: bool,
    last_settings_save: Instant,
    allow_close: bool,
    closing_since: Option<Instant>,
    close_requested_handled: bool,
    view_initialized: bool,
    started: Instant,
    /// When the first frame was actually painted. `started` is set while the
    /// app is still loading fonts and the model, so measuring the opening fade
    /// from it made the window snap in: the 180 ms were already gone before
    /// anything was drawn.
    first_frame_at: Option<Instant>,
    last_trim: Instant,
}

pub(crate) fn poll_terminal_and_refresh(
    terminal: &mut Terminal,
    explorer: &mut Explorer,
    file_cache: &mut Option<(PathBuf, Vec<PathBuf>)>,
) -> bool {
    let was_running = terminal.running;
    let changed = terminal.poll();
    if was_running && !terminal.running {
        explorer.refresh();
        *file_cache = None;
    }
    changed
}

impl KodemoApp {
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings, software: bool) -> Self {
        let ctx = &cc.egui_ctx;
        theme::install_fonts_with_options(
            ctx,
            settings.ui_font_size(),
            settings.effective_editor_font_size(),
            &settings.font_family,
            &settings.editor_font_family,
            settings
                .custom_font_path
                .as_deref()
                .map(std::path::Path::new),
        );
        let palette = resolve_palette(&settings);
        theme::apply_style(ctx, &settings, &palette);
        let logo = load_logo(ctx);
        let wallpaper_applied = settings.editor_wallpaper.clone();
        let wallpaper = wallpaper_applied.as_deref().and_then(|path| {
            crate::wallpaper::Wallpaper::load(ctx, std::path::Path::new(path))
        });
        let welcome_workspace = welcome::ensure_workspace();
        let first_run = !settings.welcome_shown;
        // Reopen the last folder if it still exists; otherwise start with an
        // empty workspace and the start page. The Welcome project is reserved
        // for the first launch after installation.
        let workspace = if first_run {
            Some(welcome_workspace.clone())
        } else {
            settings
                .last_workspace
                .as_ref()
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
        };
        let mut explorer = Explorer::default();
        explorer.set_root(workspace.clone());
        explorer.set_show_hidden(settings.show_hidden);
        let preview_auto_start = settings.preview_auto_start;
        let ai = AiEngine::new(&settings);
        let terminal = Terminal::new(workspace.clone().unwrap_or_else(home_dir));
        let plugins = plugins::load_plugins(workspace.as_deref());
        let has_workspace = workspace.is_some();
        let mut app = Self {
            palette,
            explorer,
            docs: Vec::new(),
            active: 0,
            next_doc_id: 1,
            activity: Activity::Explorer,
            // An empty startup page is calmer and lighter: the explorer and
            // WebView only make sense once there is a folder to explore.
            show_sidebar: has_workspace,
            focus_left_reveal: false,
            focus_right_reveal: false,
            focus_tabs_reveal: false,
            focus_status_reveal: false,
            sidebar_resizing: false,
            // A sidebar that is already open at launch must not slide in on
            // top of the window fade: only a toggle animates.
            sidebar_slide: if has_workspace { 1.0 } else { 0.0 },
            bottom_slide: 0.0,
            bottom_height_applied: 0.0,
            frame_times: [1.0 / 60.0; 15],
            frame_time_at: 0,
            sidebar_visible_width: 236.0,
            show_panel: false,
            show_preview: first_run && has_workspace,
            panel_tab: PanelTab::Terminal,
            settings_open: false,
            settings_snapshot: None,
            about_open: false,
            about_tab: AboutTab::Overview,
            help_open: false,
            quick: QuickOpen::default(),
            picker: FilePicker::default(),
            native_picker: NativePicker::default(),
            import_picker: NativePicker::default(),
            import_kind: None,
            prompt: None,
            confirm: None,
            search: SearchState::default(),
            git: GitState::default(),
            terminal,
            plugins,
            problems: Vec::new(),
            output: Vec::new(),
            status: None,
            pending_command: None,
            pending_explorer: None,
            pending_open: None,
            pending_close_tab: None,
            highlight_cache: None,
            minimap_cache: None,
            file_cache: None,
            completion: CompletionState::default(),
            color_pick: None,
            design_open: false,
            design_radius: 10.0,
            design_shadow_x: 0.0,
            design_shadow_y: 12.0,
            design_shadow_blur: 28.0,
            design_shadow_spread: -8.0,
            design_shadow_alpha: 38,
            design_font_size: 16.0,
            design_font_family: "Inter".to_owned(),
            hover_preview: HoverPreview::default(),
            media_texture: None,
            media_error: None,
            media_audio: None,
            editor_hover: None,
            editor_selecting: false,
            ai,
            ai_due: None,
            chat_messages: vec![(
                true,
                "Hi! Ask me about code, request an explanation, or generate a project. I can work without an open file, and every file change needs your approval."
                    .to_owned(),
            )],
            chat_input: String::new(),
            chat_busy: false,
            pending_chat_prompt: None,
            ai_plan: None,
            ai_plan_error: None,
            plan_generate_project: false,
            install_job: None,
            missing_tool: None,
            prompt_fading: false,
            confirm_fading: false,
            missing_tool_fading: false,
            color_pick_fading: false,
            ai_review: Vec::new(),
            ai_underlines: Vec::new(),
            ai_review_edits: Vec::new(),
            ghost_shown_at: None,
            ghost_attempts: 0,
            review_marked: false,
            ghost_controls_rect: None,
            hardware: HardwareInfo::detect(),
            proc_stats: ProcSampler::default(),
            // The About banner is decoded the first time that dialog opens;
            // keeping 560×187 RGBA resident for a rarely-used dialog is not
            // worth it on an 80 MB budget.
            banner: None,
            detective: None,
            update_available: None,
            update_rx: Some(check_for_update()),
            update_dismissed: false,
            preview: PreviewWebView::default(),
            php: PhpServer::default(),
            php_webview: PreviewWebView::default(),
            show_php_admin: false,
            php_page: None,
            pending_php_rect: None,
            preview_server: None,
            preview_error: None,
            preview_width: 520.0,
            preview_resizing: false,
            preview_drag_offset: 8.0,
            // 0.0 means "not measured yet"; the first frame picks a width from
            // the window size.
            php_width: 0.0,
            php_resizing: false,
            php_drag_offset: 8.0,
            preview_url: String::new(),
            preview_url_input: String::new(),
            preview_target_doc: None,
            pending_preview_rect: None,
            tab_indicator_x: 0.0,
            tab_indicator_width: 0.0,
            tab_wheel_accum: 0.0,
            tab_wheel_time: 0.0,
            tab_wheel_last_switch: 0.0,
            software,
            logo,
            applied_font_size: settings.ui_font_size(),
            applied_accessibility: settings.accessibility,
            applied_font_family: settings.font_family.clone(),
            applied_editor_font_family: settings.editor_font_family.clone(),
            applied_custom_font: settings.custom_font_path.clone(),
            wallpaper,
            wallpaper_applied,
            window_title: String::new(),
            settings_dirty: false,
            last_settings_save: Instant::now(),
            allow_close: false,
            closing_since: None,
            close_requested_handled: false,
            view_initialized: false,
            started: Instant::now(),
            first_frame_at: None,
            last_trim: Instant::now(),
            settings,
        };
        app.log(format!(
            "Workspace: {}",
            workspace
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "none — use Open Folder to start".to_owned())
        ));
        app.log(format!(
            "Kodemo {} · {} · {} rendering",
            env!("CARGO_PKG_VERSION"),
            app.settings.lang.label(),
            if software { "software" } else { "hardware" }
        ));
        if first_run {
            app.log("Welcome workspace created. Everything here is editable.");
            for name in ["index.html", "icon.svg"] {
                let path = welcome_workspace.join(name);
                if path.is_file() {
                    app.open_path(path, None, false);
                }
            }
            if let Some(index) = app
                .docs
                .iter()
                .position(|doc| doc.title == "index.html")
            {
                app.active = index;
            }
            // Do not boot the WebView just because this is the first launch.
            // It starts only after the user opens the Live Preview.
            app.show_preview = false;
            app.sync_preview_target(true);
            app.settings.welcome_shown = true;
            // Do not remember the bundled Welcome folder: it is a one-time
            // tour. The next launch starts empty until the user opens a real
            // project (or reopens the last one they chose).
            let _ = app.settings.save();
        } else {
            app.sync_preview_target(true);
            if preview_auto_start {
                app.show_preview = true;
                app.ensure_preview();
            }
        }
        app.sync_preview_target(true);
        // Return transient image/decoder buffers to the OS before the first
        // frame; the app's steady-state footprint is much smaller than its
        // startup peak.
        #[cfg(target_os = "linux")]
        unsafe {
            libc::malloc_trim(0);
        }
        app
    }

    fn lang(&self) -> Lang {
        self.settings.lang
    }

    fn log(&mut self, text: impl Into<String>) {
        self.output.push(text.into());
        if self.output.len() > 800 {
            self.output.drain(0..200);
        }
    }

    fn set_status(&mut self, text: impl Into<String>, kind: StatusKind) {
        self.status = Some(StatusMessage {
            text: text.into(),
            kind,
            at: Instant::now(),
        });
    }

    fn status_text(&self) -> Option<(String, Color32)> {
        let status = self.status.as_ref()?;
        if status.at.elapsed() > Duration::from_secs(6) {
            return None;
        }
        let color = match status.kind {
            StatusKind::Info => self.palette.fg_muted,
            StatusKind::Success => self.palette.success,
            StatusKind::Warning => self.palette.warning,
            StatusKind::Error => self.palette.error,
        };
        Some((status.text.clone(), color))
    }

    fn active_doc(&self) -> Option<&Document> {
        self.docs.get(self.active)
    }

    fn active_path(&self) -> Option<PathBuf> {
        self.active_doc().and_then(|doc| doc.path.clone())
    }

    fn workspace(&self) -> Option<PathBuf> {
        self.explorer.root.clone()
    }

    fn workspace_file_list(&mut self) -> &[PathBuf] {
        let Some(root) = self.workspace() else {
            return &[];
        };
        let stale = self
            .file_cache
            .as_ref()
            .is_none_or(|(cached, _)| cached != &root);
        if stale {
            let files = fs_util::walk_files(&root, 2500);
            self.file_cache = Some((root, files));
        }
        self.file_cache
            .as_ref()
            .map(|(_, files)| files.as_slice())
            .unwrap_or(&[])
    }

    fn root_for_new_file(&self) -> PathBuf {
        self.active_path()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()))
            .or_else(|| self.workspace())
            .unwrap_or_else(home_dir)
    }

    fn overlay_open(&self, ctx: &egui::Context) -> bool {
        self.settings_open
            || self.about_open
            || self.help_open
            || self.quick.open
            || self.picker.open
            || self.native_picker.active()
            || self.prompt.is_some()
            || self.confirm.is_some()
            || ctx.memory(|m| m.any_popup_open())
    }

    /// Popup opacity, eased in both directions. Popups used to vanish on the
    /// frame they were dismissed; keeping the modal alive while the value
    /// falls to zero gives them the same fade-out the side panels have.
    fn popup_alpha(&self, ctx: &egui::Context, id: Id, open: bool) -> f32 {
        let time = if self.settings.animations_enabled() {
            0.13
        } else {
            0.0
        };
        let alpha = ctx.animate_bool_with_time_and_easing(id.with("popup-fade"), open, time, |t| {
            t * t * (3.0 - 2.0 * t)
        });
        if alpha > 0.001 && !open {
            ctx.request_repaint();
        }
        alpha
    }

    /// Frameless windows lose the window manager's resize grips, which is why
    /// the built-in title bar used to make Kodemo impossible to resize. This
    /// paints an invisible 6 px band around the viewport and starts a native
    /// resize drag when one of its edges or corners is pressed.
    fn window_resize_band(&mut self, ctx: &egui::Context) {
        if !self.settings.custom_titlebar || self.settings.fullscreen {
            return;
        }
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let Some(pointer) = ctx.pointer_latest_pos() else {
            return;
        };
        let rect = ctx.screen_rect();
        let band = 6.0;
        let west = pointer.x <= rect.left() + band;
        let east = pointer.x >= rect.right() - band;
        let north = pointer.y <= rect.top() + band;
        let south = pointer.y >= rect.bottom() - band;
        let direction = match (west, east, north, south) {
            (true, _, true, _) => Some(egui::viewport::ResizeDirection::NorthWest),
            (_, true, true, _) => Some(egui::viewport::ResizeDirection::NorthEast),
            (true, _, _, true) => Some(egui::viewport::ResizeDirection::SouthWest),
            (_, true, _, true) => Some(egui::viewport::ResizeDirection::SouthEast),
            (true, _, _, _) => Some(egui::viewport::ResizeDirection::West),
            (_, true, _, _) => Some(egui::viewport::ResizeDirection::East),
            (_, _, true, _) => Some(egui::viewport::ResizeDirection::North),
            (_, _, _, true) => Some(egui::viewport::ResizeDirection::South),
            _ => None,
        };
        let Some(direction) = direction else {
            return;
        };
        ctx.set_cursor_icon(match direction {
            egui::viewport::ResizeDirection::North | egui::viewport::ResizeDirection::South => {
                egui::CursorIcon::ResizeVertical
            }
            egui::viewport::ResizeDirection::East | egui::viewport::ResizeDirection::West => {
                egui::CursorIcon::ResizeHorizontal
            }
            egui::viewport::ResizeDirection::NorthWest
            | egui::viewport::ResizeDirection::SouthEast => egui::CursorIcon::ResizeNwSe,
            egui::viewport::ResizeDirection::NorthEast
            | egui::viewport::ResizeDirection::SouthWest => egui::CursorIcon::ResizeNeSw,
        });
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        let ui_font_size = self.settings.ui_font_size();
        let editor_font_size = self.settings.effective_editor_font_size();
        if (ui_font_size - self.applied_font_size).abs() > 0.01
            || self.settings.accessibility != self.applied_accessibility
            || self.settings.font_family != self.applied_font_family
            || self.settings.editor_font_family != self.applied_editor_font_family
            || self.settings.custom_font_path != self.applied_custom_font
        {
            theme::install_fonts_with_options(
                ctx,
                ui_font_size,
                editor_font_size,
                &self.settings.font_family,
                &self.settings.editor_font_family,
                self.settings
                    .custom_font_path
                    .as_deref()
                    .map(std::path::Path::new),
            );
            self.applied_font_size = ui_font_size;
            self.applied_accessibility = self.settings.accessibility;
            self.applied_font_family = self.settings.font_family.clone();
            self.applied_editor_font_family = self.settings.editor_font_family.clone();
            self.applied_custom_font = self.settings.custom_font_path.clone();
        }
        self.palette = resolve_palette(&self.settings);
        theme::apply_style(ctx, &self.settings, &self.palette);
        if self.php.is_running() {
            self.php_webview.reload();
        }
        self.highlight_cache = None;
        self.minimap_cache = None;
        self.settings_dirty = true;
    }

    /// Energy Saver trades the animated, AI-assisted experience for a quiet
    /// AMOLED editor: no animations, no ghost completions, true-black theme.
    fn toggle_energy_saver(&mut self, ctx: &egui::Context) {
        self.settings.energy_saver = !self.settings.energy_saver;
        if self.settings.energy_saver {
            self.settings.energy_backup = Some(EnergyBackup {
                animations: self.settings.animations,
                ghost: self.settings.ghost,
                theme: self.settings.theme.clone(),
            });
            self.settings.animations = false;
            self.settings.ghost = false;
            self.settings.theme = "AMOLED Black".to_owned();
            self.invalidate_ai();
            // Stop llama-server too: an idle model still holds hundreds of
            // megabytes on a modest machine.
            self.ai.suspend();
            self.php.stop();
            self.php_webview.stop();
            self.show_php_admin = false;
        } else if let Some(backup) = self.settings.energy_backup.take() {
            self.settings.animations = backup.animations;
            self.settings.ghost = backup.ghost;
            self.settings.theme = backup.theme;
        } else {
            self.settings.animations = true;
            self.settings.ghost = true;
        }
        if !self.settings.energy_saver {
            self.ai.restart(&self.settings);
        }
        // Accessibility mode always wins: high contrast and no animations.
        if self.settings.accessibility {
            self.settings.theme = "High Contrast".to_owned();
            self.settings.animations = false;
        }
        self.apply_theme(ctx);
        ctx.request_repaint();
    }

    fn clear_cache(&mut self) {
        let base = std::env::var("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home_dir().join(".cache"));
        let cache = base.join("kodemo");
        let removed = fs::remove_dir_all(&cache).is_ok();
        self.log(format!("Cache cleared: {}", cache.display()));
        self.set_status(
            if removed {
                t(
                    self.lang(),
                    "Cache cleared. Models and settings were kept.",
                    "Cache limpo. Modelos e configurações foram mantidos.",
                )
            } else {
                t(
                    self.lang(),
                    "Cache was already empty.",
                    "O cache já estava vazio.",
                )
            },
            StatusKind::Success,
        );
    }

    /// Remove configuration, downloaded models, cache and the welcome copy,
    /// then relaunch so the next window really behaves like a fresh install.
    fn reinstall(&mut self, ctx: &egui::Context) {
        let data = std::env::var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home_dir().join(".local/share"));
        let cache = std::env::var("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home_dir().join(".cache"));
        let exe = std::env::current_exe().ok();
        let _ = fs::remove_dir_all(Settings::config_dir());
        let _ = fs::remove_dir_all(data.join("kodemo/models"));
        let _ = fs::remove_dir_all(data.join("kodemo/welcome"));
        let _ = fs::remove_dir_all(cache.join("kodemo"));
        self.log("Reinstall: settings, models and cache removed.");
        if let Some(exe) = exe {
            let _ = std::process::Command::new(exe)
                .env_remove("KODEMO_CONFIG_DIR")
                .spawn();
        }
        self.allow_close = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn invalidate_editor(&mut self) {
        self.highlight_cache = None;
    }

    fn open_path(&mut self, path: PathBuf, line: Option<usize>, record_recent: bool) {
        let path = if path.is_absolute() {
            path
        } else {
            self.workspace()
                .unwrap_or_else(|| home_dir())
                .join(path)
        };
        if path.is_dir() {
            self.set_workspace(path, true);
            return;
        }
        if let Some(index) = self.docs.iter().position(|doc| doc.path.as_ref() == Some(&path)) {
            self.active = index;
            if let Some(line) = line {
                self.set_pending_line(index, line);
            }
            self.invalidate_ai();
            self.sync_preview_target(true);
            return;
        }
        let media = crate::preview::kind_for(&path);
        let read_result = if media.is_some() {
            Ok(String::new())
        } else {
            fs_util::read_text_file(&path)
        };
        match read_result {
            Ok(text) => {
                let title = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("untitled")
                    .to_owned();
                let id = self.next_doc_id;
                self.next_doc_id += 1;
                let mut doc = Document {
                    id,
                    title,
                    path: Some(path.clone()),
                    target: None,
                    text,
                    saved_text: String::new(),
                    language: Language::from_path(&path),
                    media,
                    cursor_char: 0,
                    pending_cursor: None,
                    last_edit: Instant::now(),
                };
                doc.saved_text = doc.text.clone();
                if let Some(line) = line {
                    let cursor = line_start_char(&doc.text, line.saturating_sub(1));
                    doc.cursor_char = cursor;
                    doc.pending_cursor = Some(cursor);
                }
                self.docs.push(doc);
                self.active = self.docs.len() - 1;
                self.explorer.select_one(path.clone());
                if record_recent {
                    self.settings.push_recent_file(&path);
                    self.settings_dirty = true;
                }
                self.invalidate_ai();
                self.invalidate_editor();
                self.sync_preview_target(true);
                self.log(format!("Opened {}", path.display()));
            }
            Err(err) => {
                self.set_status(err.clone(), StatusKind::Error);
                self.log(err);
            }
        }
    }

    fn toggle_comment(&mut self) {
        let Some(doc) = self.docs.get_mut(self.active) else {
            return;
        };
        let (open, close) = doc.language.comment_affixes();
        if open.is_empty() {
            return;
        }
        let chars: Vec<char> = doc.text.chars().collect();
        let cursor = doc.cursor_char.min(chars.len());
        let start = chars[..cursor]
            .iter()
            .rposition(|c| *c == '\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let end = chars[cursor..]
            .iter()
            .position(|c| *c == '\n')
            .map(|i| cursor + i)
            .unwrap_or(chars.len());
        let indent = chars[start..end]
            .iter()
            .take_while(|c| c.is_whitespace())
            .count();
        let indent_text: String = chars[start..start + indent].iter().collect();
        let content: String = chars[start + indent..end].iter().collect();
        let trailing = content.len() - content.trim_end_matches(char::is_whitespace).len();
        let core = &content[..content.len() - trailing];
        let trailing_text = &content[content.len() - trailing..];
        let open_trim = open.trim_end();
        let close_trim = close.trim_start();
        let commented = !core.is_empty()
            && core.starts_with(open_trim)
            && (close_trim.is_empty() || core.trim_end().ends_with(close_trim));
        let new_line = if commented {
            let mut body = core[open_trim.len()..].to_owned();
            if body.starts_with(' ') {
                body.remove(0);
            }
            if !close_trim.is_empty() {
                let trimmed = body.trim_end();
                if let Some(stripped) = trimmed.strip_suffix(close_trim) {
                    body = stripped.trim_end().to_owned();
                }
            }
            format!("{indent_text}{body}{trailing_text}")
        } else if core.is_empty() {
            format!("{indent_text}{open}{close}{trailing_text}")
        } else {
            format!("{indent_text}{open}{core}{close}{trailing_text}")
        };
        let byte_start = util::char_to_byte(&doc.text, start);
        let byte_end = util::char_to_byte(&doc.text, end);
        doc.text.replace_range(byte_start..byte_end, &new_line);
        let new_cursor = if commented {
            let space = usize::from(core[open_trim.len()..].starts_with(' '));
            cursor
                .saturating_sub(open_trim.chars().count() + space)
                .max(start + indent)
        } else {
            (cursor + open.chars().count()).min(start + new_line.chars().count())
        };
        doc.cursor_char = new_cursor;
        doc.pending_cursor = Some(new_cursor);
        doc.last_edit = Instant::now();
        self.completion.close();
        self.invalidate_editor();
        self.ai.suggestion = None;
        self.ai_due = None;
        self.schedule_ai();
    }

    fn set_pending_line(&mut self, index: usize, line: usize) {
        let Some(doc) = self.docs.get_mut(index) else {
            return;
        };
        let cursor = line_start_char(&doc.text, line.saturating_sub(1));
        doc.pending_cursor = Some(cursor);
        doc.cursor_char = cursor;
    }

    fn new_untitled(&mut self) {
        let id = self.next_doc_id;
        self.next_doc_id += 1;
        self.docs.push(Document {
            id,
            path: None,
            target: None,
            title: format!("Untitled-{id}"),
            text: String::new(),
            saved_text: String::new(),
            language: Language::Plain,
            media: None,
            cursor_char: 0,
            pending_cursor: None,
            last_edit: Instant::now(),
        });
        self.active = self.docs.len() - 1;
        self.invalidate_ai();
        self.invalidate_editor();
        self.set_status(t(self.lang(), "New file", "Novo arquivo"), StatusKind::Info);
    }

    fn close_all_docs(&mut self) {
        if let Some((_, mut child)) = self.media_audio.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.docs.clear();
        self.active = 0;
        self.pending_close_tab = None;
        self.completion.close();
        self.invalidate_ai();
        self.invalidate_editor();
        self.sync_preview_target(true);
        self.set_status(
            t(self.lang(), "All files closed", "Todos os arquivos fechados"),
            StatusKind::Success,
        );
    }

    fn request_close_project(&mut self) {
        if self.workspace().is_none() && self.docs.is_empty() {
            self.set_status(
                t(self.lang(), "No project is open", "Nenhum projeto aberto"),
                StatusKind::Info,
            );
            return;
        }
        if self.docs.iter().any(Document::modified) {
            self.set_confirm(ConfirmDialog {
                kind: ConfirmKind::CloseProject,
                message: t(
                    self.lang(),
                    "You have unsaved changes. Close the project and all files without saving?",
                    "Você tem alterações não salvas. Fechar o projeto e todos os arquivos sem salvar?",
                )
                .to_owned(),
            });
        } else {
            self.close_project();
        }
    }

    fn close_project(&mut self) {
        self.close_all_docs();
        self.explorer.set_root(None);
        self.plugins = plugins::load_plugins(None);
        self.settings.last_workspace = None;
        self.settings_dirty = true;
        self.terminal.set_cwd(home_dir());
        self.show_preview = false;
        self.preview.stop();
        self.preview_server = None;
        self.preview_url.clear();
        self.preview_url_input.clear();
        self.preview_error = None;
        self.preview_target_doc = None;
        self.git = GitState::default();
        self.set_status(
            t(self.lang(), "Project closed", "Projeto fechado"),
            StatusKind::Success,
        );
        self.log("Workspace closed.");
    }

    fn close_doc(&mut self, index: usize) {
        if index >= self.docs.len() {
            return;
        }
        self.docs.remove(index);
        if self.docs.is_empty() {
            self.active = 0;
        } else if self.active >= self.docs.len() {
            self.active = self.docs.len() - 1;
        } else if index < self.active {
            self.active = self.active.saturating_sub(1);
        }
        self.invalidate_ai();
        self.invalidate_editor();
        self.sync_preview_target(true);
        // Beginner-friendly cleanup: once the last tab is gone and the
        // explorer is hidden, there is no project left to navigate. Close it
        // too instead of leaving an empty workspace in the background.
        if self.docs.is_empty() && !self.show_sidebar && self.workspace().is_some() {
            self.close_project();
        }
    }

    fn request_close_tab(&mut self, index: usize) {
        let Some(doc) = self.docs.get(index) else {
            return;
        };
        if doc.modified() {
            let name = doc.title.clone();
            self.set_confirm(ConfirmDialog {
                kind: ConfirmKind::CloseTab(index),
                message: if self.lang().is_pt() {
                    format!("Deseja salvar as alterações em “{name}”?")
                } else {
                    format!("Save the changes to “{name}”?")
                },
            });
        } else {
            self.close_doc(index);
        }
    }

    fn save_doc(&mut self, index: usize) {
        let Some(doc) = self.docs.get(index) else {
            return;
        };
        if doc.media.is_some() {
            return;
        }
        let Some(path) = doc
            .path
            .clone()
            .or_else(|| doc.target.clone())
        else {
            let start = self.workspace().unwrap_or_else(home_dir);
            if let Some(doc) = self.docs.get(index) {
                self.picker.file_name = doc.title.clone();
            }
            self.picker.open(PickerMode::SaveFile, Some(start), self.workspace());
            return;
        };
        let text = doc.text.clone();
        match fs_util::write_text_file(&path, &text) {
            Ok(()) => {
                if let Some(doc) = self.docs.get_mut(index) {
                    doc.path = Some(path.clone());
                    doc.target = None;
                    doc.saved_text = text;
                    doc.last_edit = Instant::now();
                }
                self.explorer.refresh_dir(path.parent().unwrap_or(&path));
                if self.show_preview && self.settings.preview_live_reload {
                    let ext = path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    if matches!(ext.as_str(), "html" | "htm" | "css" | "js" | "mjs" | "svg") {
                        // Workspace previews are watched by the HTTP server;
                        // single-file file:// previews need this explicit
                        // restart to show the saved bytes immediately.
                        self.preview.reload();
                    }
                }
                self.set_status(
                    format!(
                        "{} {}",
                        t(self.lang(), "Saved", "Salvo"),
                        path.file_name().and_then(|n| n.to_str()).unwrap_or("")
                    ),
                    StatusKind::Success,
                );
                self.log(format!("Saved {}", path.display()));
            }
            Err(err) => {
                self.set_status(err.clone(), StatusKind::Error);
                self.log(err);
            }
        }
    }

    fn save_all(&mut self) {
        for index in 0..self.docs.len() {
            if self.docs[index].modified() && self.docs[index].path.is_some() {
                self.save_doc(index);
            }
        }
    }

    fn save_as_result(&mut self, path: PathBuf) {
        let Some(doc) = self.docs.get_mut(self.active) else {
            return;
        };
        if doc.text.trim().is_empty() {
            if let Some(sample) = templates::sample_for_path(&path) {
                doc.text = sample.to_owned();
            }
        }
        match fs_util::write_text_file(&path, &doc.text) {
            Ok(()) => {
                doc.path = Some(path.clone());
                doc.target = None;
                doc.title = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("untitled")
                    .to_owned();
                doc.saved_text = doc.text.clone();
                doc.language = Language::from_path(&path);
                let title = doc.title.clone();
                self.settings.push_recent_file(&path);
                self.settings_dirty = true;
                self.explorer.refresh();
                self.explorer.select_one(path.clone());
                self.invalidate_editor();
                self.sync_preview_target(true);
                self.log(format!("Saved as {}", path.display()));
                self.set_status(
                    format!("{} {}", t(self.lang(), "Saved", "Salvo"), title),
                    StatusKind::Success,
                );
            }
            Err(err) => {
                self.set_status(err.clone(), StatusKind::Error);
                self.log(err);
            }
        }
    }

    fn set_workspace(&mut self, path: PathBuf, persist: bool) {
        if !path.is_dir() {
            self.set_status(
                format!("{} is not a folder.", path.display()),
                StatusKind::Error,
            );
            return;
        }
        self.explorer.set_root(Some(path.clone()));
        self.plugins = plugins::load_plugins(Some(&path));
        self.explorer.set_show_hidden(self.settings.show_hidden);
        self.show_sidebar = true;
        self.terminal.set_cwd(path.clone());
        self.highlight_cache = None;
        self.file_cache = None;
        self.git = GitState::default();
        self.log(format!("Workspace opened: {}", path.display()));
        if persist {
            self.settings.last_workspace = Some(path.to_string_lossy().to_string());
            self.settings.push_recent_folder(&path);
            self.settings_dirty = true;
        }
        if let Some(server) = &self.preview_server {
            server.set_root(path.clone());
        }
        self.sync_preview_target(true);
        if self.show_preview {
            self.ensure_preview();
        }
    }

    fn ensure_preview(&mut self) {
        if self.preview_server.is_some() || self.preview_error.is_some() {
            return;
        }
        let root = self
            .workspace()
            .or_else(|| self.active_path().and_then(|p| p.parent().map(|p| p.to_path_buf())))
            .unwrap_or_else(|| welcome::ensure_workspace());
        match PreviewServer::start(self.settings.preview_port, root) {
            Ok(server) => {
                let url = server.url();
                self.log(format!("Preview server listening at {url}"));
                self.preview_server = Some(server);
                self.preview_error = None;
            }
            Err(err) => {
                self.log(err.clone());
                self.preview_error = Some(err);
            }
        }
    }

    fn preview_base_url(&self) -> String {
        self.preview_server
            .as_ref()
            .map(|s| s.url())
            .unwrap_or_else(|| format!("http://127.0.0.1:{}/", self.settings.preview_port))
    }

    fn auto_preview_url(&self) -> String {
        let base = self.preview_base_url();
        let Some(path) = self.active_path() else {
            return base;
        };
        let is_html = matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("html") | Some("htm")
        );
        if !is_html {
            return base;
        }
        if let Some(root) = self.workspace() {
            if let Ok(relative) = path.strip_prefix(&root) {
                return format!("{base}{}", encode_path(relative));
            }
        }
        // No folder workspace: WebKit can still open the document directly,
        // including its relative CSS, JS, images and fonts.
        file_url(&path)
    }

    fn sync_preview_target(&mut self, force: bool) {
        let doc_id = self.active_doc().map(|d| d.id);
        if !force && doc_id == self.preview_target_doc {
            return;
        }
        self.preview_target_doc = doc_id;
        let url = self.auto_preview_url();
        if url != self.preview_url {
            self.preview_url = url.clone();
            self.preview_url_input = url;
            self.preview.reload();
        } else if self.preview_url_input.is_empty() {
            self.preview_url_input = url;
        }
    }

    fn invalidate_ai(&mut self) {
        self.ai.invalidate();
        // Text changed under the caret, so a whole-file review is out of date.
        self.ai.cancel_review();
        self.review_marked = false;
        self.ai_review_edits.clear();
        self.ai_due = None;
        self.ghost_shown_at = None;
        self.ghost_controls_rect = None;
    }

    fn schedule_ai(&mut self) {
        if !self.settings.ai_enabled || !self.settings.ghost {
            return;
        }
        self.ai.invalidate();
        self.ghost_controls_rect = None;
        self.ai_due = Some(Instant::now() + Duration::from_millis(self.settings.completion_delay_ms));
    }

    fn tick_ai(&mut self, ctx: &egui::Context) {
        if self.ai.status.is_busy() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if self.install_job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let was_starting = self.ai.status == AiStatus::StartingServer;
        let had_suggestion = self.ai.suggestion.is_some();
        self.ai.tick();
        // Free the model after a few quiet minutes. Typing again restarts it
        // transparently, so this only costs a short load on the next edit.
        if self.ai.release_if_idle(Duration::from_secs(240)) {
            self.log("AI model released after an idle period.".to_owned());
        }
        // A whole-file review paints the lines it wants to change in red, so
        // the wrong line and the green correction can be compared at a glance.
        // The local pass shows up in the first frame and the model pass can
        // add rows later, so the marks are rebuilt whenever the edit list
        // changes instead of once per review.
        let review_edits = self
            .ai
            .file_review
            .as_ref()
            .map(|review| review.edits.clone());
        match review_edits {
            Some(edits) => {
                if !self.review_marked || edits != self.ai_review_edits {
                    self.review_marked = true;
                    self.ai_underlines = self
                        .active_doc()
                        .map(|doc| review_underlines(&doc.text, &edits))
                        .unwrap_or_default();
                    self.ai_review_edits = edits;
                }
            }
            None => {
                if self.review_marked {
                    self.review_marked = false;
                    self.ai_underlines.clear();
                }
                self.ai_review_edits.clear();
            }
        }
        if !had_suggestion && self.ai.suggestion.is_some() {
            self.ghost_shown_at = Some(Instant::now());
            self.ghost_attempts = 0;
            ctx.request_repaint();
        }
        if self.ai.status == AiStatus::Thinking {
            let waited = self.ai.elapsed().unwrap_or_default();
            if waited > Duration::from_secs(18) {
                if self.ghost_attempts < 2 {
                    self.ghost_attempts += 1;
                    self.ai.urgency();
                    self.ai.invalidate();
                    self.ai_due = Some(Instant::now() + Duration::from_millis(220));
                    self.set_status(
                        t(
                            self.lang(),
                            "Qwen is slow — retrying with a wider prompt.",
                            "O Qwen está lento — tentando novamente com mais contexto.",
                        ),
                        StatusKind::Warning,
                    );
                } else {
                    self.ai.invalidate();
                    self.ai_due = None;
                    self.ghost_attempts = 0;
                    self.set_status(
                        t(
                            self.lang(),
                            "Ghost suggestions paused until the next edit.",
                            "Sugestões fantasma pausadas até a próxima edição.",
                        ),
                        StatusKind::Warning,
                    );
                }
            } else if waited > Duration::from_secs(4) {
                self.ai.urgency();
            }
        }
        if let Some(result) = self.ai.take_chat() {
            self.chat_busy = false;
            match result {
                Ok(text) => {
                    let clean = sanitize_chat_text(&text);
                    let (display, plan) = ai_plan::parse(&clean);
                    if !display.is_empty() {
                        self.chat_messages.push((true, display));
                    }
                    if let Some(plan) = plan {
                        self.ai_plan = Some(plan);
                        self.ai_plan_error = None;
                    }
                }
                Err(err) => self.chat_messages.push((true, err)),
            }
        }
        if let Some(job) = &mut self.install_job {
            job.1.poll();
            if job.1.finished() {
                let (target, result) = (job.0, job.1.done.clone());
                self.install_job = None;
                match result {
                    Some(Ok(path)) => {
                        match target {
                            InstallTarget::CodeModel => {
                                self.settings.ai_model_path =
                                    path.to_string_lossy().to_string();
                                self.ai.configure(&self.settings);
                            }
                            InstallTarget::InstructModel => {
                                self.settings.instruct_chat = true;
                                self.settings.chat_model_path =
                                    path.to_string_lossy().to_string();
                                self.ai.restart(&self.settings);
                            }
                            InstallTarget::Llama => {
                                self.settings.ai_server_path =
                                    path.to_string_lossy().to_string();
                                self.ai.configure(&self.settings);
                            }
                        }
                        self.settings_dirty = true;
                        self.set_status(
                            t(
                                self.lang(),
                                "Installation finished. Local AI is starting.",
                                "Instalação concluída. A IA local está iniciando.",
                            ),
                            StatusKind::Success,
                        );
                    }
                    Some(Err(err)) => {
                        self.set_status(err, StatusKind::Error);
                    }
                    None => {}
                }
            }
        }
        if self.pending_chat_prompt.is_some() && !self.chat_busy && self.ai.chat_ready() {
            if let Some(prompt) = self.pending_chat_prompt.take() {
                self.chat_busy = self.ai.request_chat(prompt.clone(), 384, &self.settings);
                if !self.chat_busy {
                    // A review owns the server right now; keep the question
                    // and send it as soon as the review is done.
                    self.pending_chat_prompt = Some(prompt);
                }
            }
        }
        if self.pending_chat_prompt.is_some()
            && matches!(self.ai.chat_status, AiStatus::Unavailable(_))
        {
            self.pending_chat_prompt = None;
            self.chat_busy = false;
            self.chat_messages.push((
                true,
                t(
                    self.lang(),
                    "The local AI could not start. Open AI settings to install llama.cpp or choose another model.",
                    "A IA local não pôde iniciar. Abra as configurações de IA para instalar o llama.cpp ou escolher outro modelo.",
                )
                .to_owned(),
            ));
        }
        if was_starting && self.ai.status == AiStatus::Ready {
            ctx.request_repaint();
        }
        if let Some(result) = self.ai.take_review() {
            match result {
                Ok(text) => {
                    self.ai_review = text
                        .lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty())
                        .take(24)
                        .map(str::to_owned)
                        .collect();
                    if self.ai_review.is_empty() {
                        self.ai_review.push("No issues found by the local model.".to_owned());
                    }
                    self.ai_underlines = self
                        .active_doc()
                        .map(|doc| line_issues(&doc.text, &self.ai_review))
                        .unwrap_or_default();
                    // The Problems panel review is prose, not line edits, so
                    // the editor shows only its red underlines.
                    self.ai_review_edits.clear();
                }
                Err(err) => {
                    self.ai_review = vec![err];
                    self.ai_underlines.clear();
                }
            }
        }
        if let Some(result) = self.ai.take_download_result() {
            match result {
                Ok(path) => {
                    self.settings.ai_model_path = path.to_string_lossy().to_string();
                    self.settings_dirty = true;
                    self.ai.configure(&self.settings);
                    self.set_status(
                        t(
                            self.lang(),
                            "Local model installed. Qwen is starting.",
                            "Modelo local instalado. O Qwen está iniciando.",
                        ),
                        StatusKind::Info,
                    );
                }
                Err(err) => {
                    self.set_status(err, StatusKind::Error);
                }
            }
        }
        if was_starting && self.ai.status == AiStatus::Ready {
            // The server just finished loading; offer a suggestion even if the
            // user is already waiting on a line.
            self.schedule_ai();
        }
        if let Some(suggestion) = &self.ai.suggestion {
            let doc = self.active_doc();
            if doc.map(|d| d.cursor_char) != Some(suggestion.start) {
                // The cursor moved while Qwen was thinking. Ask again for the
                // new position instead of silently dropping the suggestion.
                self.ai.suggestion = None;
                self.ghost_shown_at = None;
                self.ghost_controls_rect = None;
                self.schedule_ai();
            }
        }
    }

    fn send_chat(&mut self) {
        let question = self.chat_input.trim().to_owned();
        if question.is_empty() || self.chat_busy {
            return;
        }
        self.chat_input.clear();
        self.chat_messages.push((false, question.clone()));
        let code = self
            .active_doc()
            .map(|doc| {
                let text: String = doc.text.chars().take(6000).collect();
                format!("\n\nFile: {}\n```{}\n{}\n```", doc.title, doc.language.display(), text)
            })
            .unwrap_or_default();
        let workspace = self
            .workspace()
            .map(|root| format!("Workspace: {}\n", root.display()))
            .unwrap_or_default();
        let project = if self.plan_generate_project {
            "Create a complete, runnable project. Choose a short kebab-case project_folder and list every file needed."
        } else {
            ""
        };
        let prompt = format!(
            "{}\n{workspace}{code}\n\n{project}\nUser: {question}\nAssistant:",
            ai_plan::prompt_rules()
        );
        self.chat_busy = self.ai.request_chat(prompt.clone(), 384, &self.settings);
        if !self.chat_busy {
            if self.settings.ai_enabled {
                self.pending_chat_prompt = Some(prompt);
                // The Instruct chat server starts lazily and independently
                // from the Base ghost model.
                self.ai.ensure_chat_server(&self.settings);
                self.set_status(
                    t(
                        self.lang(),
                        "Starting local AI — your message will be sent automatically.",
                        "Iniciando a IA local — sua mensagem será enviada automaticamente.",
                    ),
                    StatusKind::Info,
                );
            } else {
                self.chat_messages.push((
                    true,
                    t(
                        self.lang(),
                        "Local AI is disabled. Enable it in the AI panel to chat.",
                        "A IA local está desativada. Ative-a no painel de IA para conversar.",
                    )
                    .to_owned(),
                ));
            }
        }
    }

    fn apply_ai_plan(&mut self) {
        let Some(plan) = self.ai_plan.take() else {
            return;
        };
        self.ai_plan_error = None;
        let generated = self.plan_generate_project || plan.project_folder.is_some();
        let base = self
            .workspace()
            .unwrap_or_else(|| home_dir().join("Kodemo Projects"));
        let root = if generated {
            let name = plan
                .project_folder
                .as_deref()
                .and_then(util::sanitize_file_name)
                .unwrap_or_else(|| format!("kodemo-project-{}", self.next_doc_id));
            let root = base.join(&name);
            if let Err(err) = fs_util::create_folder(&root) {
                self.ai_plan_error = Some(err);
                return;
            }
            // Apply into the fresh sandbox first. The workspace is only moved
            // after every action succeeds, and a partial sandbox is removed on
            // failure instead of leaving the user in a half-built project.
            root
        } else {
            base
        };
        match plan.apply(&root) {
            Ok(report) => {
                if generated {
                    self.set_workspace(root.clone(), true);
                }
                self.explorer.refresh();
                self.invalidate_editor();
                self.file_cache = None;
                self.sync_preview_target(true);
                self.chat_messages.push((
                    true,
                    format!(
                        "{}
{report}",
                        t(
                            self.lang(),
                            "Changes applied to the workspace:",
                            "Alterações aplicadas ao workspace:"
                        )
                    ),
                ));
                if let Some(path) = fs_util::walk_files(&root, 200).into_iter().next() {
                    self.pending_open = Some((path, None));
                }
                self.set_status(
                    t(
                        self.lang(),
                        "AI changes applied",
                        "Alterações da IA aplicadas"
                    ),
                    StatusKind::Success,
                );
            }
            Err(err) => {
                if generated {
                    let _ = std::fs::remove_dir_all(&root);
                }
                self.ai_plan_error = Some(err);
            }
        }
        self.plan_generate_project = false;
    }

    fn review_code(&mut self) {
        let Some(doc) = self.active_doc() else {
            return;
        };
        let text: String = doc.text.chars().take(7000).collect();
        let language = doc.language.display();
        let prompt = format!(
            "Review this {language} code for bugs, syntax errors and risky patterns. Reply with one short bullet per issue, naming the line when possible. If it looks correct, say so.\n\n```\n{text}\n```\nReview:"
        );
        if self.ai.request_review(prompt, 260, &self.settings) {
            self.panel_tab = PanelTab::Problems;
            self.show_panel = true;
            self.set_status(
                t(
                    self.lang(),
                    "Qwen is reviewing the file…",
                    "O Qwen está revisando o arquivo…",
                ),
                StatusKind::Info,
            );
        } else {
            self.set_status(
                t(
                    self.lang(),
                    "The AI is not ready. Enable Local AI first.",
                    "A IA não está pronta. Ative a IA local primeiro.",
                ),
                StatusKind::Warning,
            );
        }
    }

    fn maybe_request_ai(&mut self) {
        let Some(due) = self.ai_due else {
            return;
        };
        if Instant::now() < due {
            return;
        }
        if !self.settings.ai_enabled || !self.settings.ghost {
            self.ai_due = None;
            return;
        }
        match self.ai.status {
            AiStatus::Ready => {}
            AiStatus::StartingServer | AiStatus::Thinking | AiStatus::DownloadingModel => {
                // Keep the pending request alive until llama-server is up.
                self.ai_due = Some(Instant::now() + Duration::from_millis(450));
                return;
            }
            AiStatus::Off | AiStatus::Unavailable(_) => {
                self.ai_due = None;
                return;
            }
        }
        self.ai_due = None;
        let Some(doc) = self.active_doc() else {
            return;
        };
        if doc.text.is_empty() {
            return;
        }
        let text = doc.text.clone();
        let language = doc.language;
        let cursor = doc.cursor_char.min(text.chars().count());
        self.ai.request(&text, cursor, language, &self.settings);
    }

    /// A fresh install with llama-server but no GGUF gets a one-click model
    /// download when AI is switched on, instead of a dead ghost popup.
    fn offer_model_download(&mut self) {
        if !self.settings.ai_enabled
            || self.settings.find_code_model().is_some()
            || self.settings.find_llama_server().is_none()
        {
            return;
        }
        if matches!(self.ai.status, AiStatus::Unavailable(_)) {
            self.ai.download_model(&self.settings);
            self.set_status(
                t(
                    self.lang(),
                    "Downloading Qwen 0.5B — this happens once.",
                    "Baixando Qwen 0.5B — isto acontece uma vez.",
                ),
                StatusKind::Info,
            );
        }
    }

    fn open_settings(&mut self) {
        self.settings_snapshot = Some(self.settings.clone());
        self.settings_open = true;
        self.quick.open = false;
        self.prompt = None;
    }

    fn open_quick(&mut self, files: bool) {
        self.quick.open = true;
        self.quick.files_mode = files;
        self.quick.query.clear();
        self.quick.selected = 0;
        self.quick.just_opened = true;
        if files {
            let mut files = self
                .workspace()
                .map(|root| fs_util::walk_files(&root, 6000))
                .unwrap_or_default();
            files.sort();
            self.quick.files = files;
        }
    }

    fn refresh_git(&mut self) {
        let Some(root) = self.workspace() else {
            self.git = GitState::default();
            return;
        };
        if self.git.loaded_for.as_ref() == Some(&root) {
            return;
        }
        self.git.loaded_for = Some(root.clone());
        self.git.error = None;
        self.git.changes.clear();
        let branch = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .output();
        match branch {
            Ok(output) if output.status.success() => {
                self.git.branch = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            }
            _ => {
                self.git.branch = String::new();
                self.git.error = Some(
                    t(
                        self.lang(),
                        "This folder is not a Git repository yet.",
                        "Esta pasta ainda não é um repositório Git.",
                    )
                    .to_owned(),
                );
                return;
            }
        }
        if let Ok(output) = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["status", "--porcelain"])
            .output()
        {
            for line in String::from_utf8_lossy(&output.stdout).lines().take(200) {
                if line.len() > 3 {
                    self.git
                        .changes
                        .push((line[..2].to_owned(), line[3..].to_owned()));
                }
            }
        }
    }

    fn start_search(&mut self) {
        let Some(root) = self.workspace() else {
            return;
        };
        let query = self.search.query.trim().to_owned();
        if query.is_empty() {
            self.search.hits.clear();
            self.search.rx = None;
            self.search.searching = false;
            return;
        }
        if query == self.search.last_started && self.search.rx.is_some() {
            return;
        }
        self.search.last_started = query.clone();
        self.search.searching = true;
        let case_sensitive = self.search.case_sensitive;
        let whole_word = self.search.whole_word;
        let (tx, rx) = channel();
        self.search.rx = Some(rx);
        std::thread::Builder::new()
            .name("kodemo-search".to_owned())
            .spawn(move || {
                let hits = search_workspace(&root, &query, case_sensitive, whole_word);
                let _ = tx.send(hits);
            })
            .ok();
    }

    fn tick_search(&mut self) {
        let mut received = None;
        if let Some(rx) = &self.search.rx {
            if let Ok(hits) = rx.try_recv() {
                received = Some(hits);
            }
        }
        if let Some(hits) = received {
            self.search.hits = hits;
            self.search.searching = false;
            self.search.rx = None;
        }
    }

    fn handle_explorer_intent(&mut self, intent: ExplorerIntent) {
        match intent {
            ExplorerIntent::Action(action) => self.handle_explorer_action(action),
        }
    }

    fn run_plugin(&mut self, script: &Path, args: &[String], folder: Option<PathBuf>) {
        let Some(workspace) = self.workspace() else {
            self.set_status(
                t(self.lang(), "Open a workspace before running a plugin.", "Abra uma pasta antes de executar um plugin."),
                StatusKind::Warning,
            );
            return;
        };
        let folder = folder.unwrap_or(workspace);
        if !folder.is_dir() {
            self.set_status(format!("Plugin folder not found: {}", folder.display()), StatusKind::Error);
            return;
        }
        if !script.is_file() {
            self.set_status(format!("Plugin script not found: {}", script.display()), StatusKind::Error);
            return;
        }
        self.show_panel = true;
        self.panel_tab = PanelTab::Terminal;
        self.terminal.run_script(script, args, &folder);
    }

    fn handle_explorer_action(&mut self, action: ExplorerAction) {
        match action {
            ExplorerAction::OpenFile(path) => self.open_path(path, None, true),
            ExplorerAction::NewFile(parent) => {
                self.set_prompt(PromptDialog {
                    kind: PromptKind::NewFile(parent),
                    title: t(self.lang(), "New File", "Novo arquivo").to_owned(),
                    value: String::new(),
                    error: None,
                    just_opened: true,
                });
            }
            ExplorerAction::NewFolder(parent) => {
                // Folder creation stays inside egui: a two-field native chooser
                // is slower than the compact inline prompt and looks foreign in
                // the editor. Files still use the platform save dialog.
                self.set_prompt(PromptDialog {
                    kind: PromptKind::NewFolder(parent),
                    title: t(self.lang(), "New Folder", "Nova pasta").to_owned(),
                    value: String::new(),
                    error: None,
                    just_opened: true,
                });
            }
            ExplorerAction::Rename(path) => {
                let value = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
                    .to_owned();
                self.set_prompt(PromptDialog {
                    kind: PromptKind::Rename(path),
                    title: t(self.lang(), "Rename", "Renomear").to_owned(),
                    value,
                    error: None,
                    just_opened: true,
                });
            }
            ExplorerAction::Delete(paths) => {
                let paths = deletion_roots(paths);
                if paths.is_empty() {
                    return;
                }
                let has_unsaved = self.docs.iter().any(|doc| {
                    doc.modified() && doc.path.as_ref().is_some_and(|doc_path| {
                        paths.iter().any(|path| doc_path.starts_with(path))
                    })
                });
                let warning = if has_unsaved {
                    t(self.lang(),
                        "\nUnsaved changes in affected files will also be lost.",
                        "\nAs alterações não salvas nos arquivos afetados também serão perdidas.")
                } else {
                    ""
                };
                self.set_confirm(ConfirmDialog {
                    kind: ConfirmKind::Delete(paths.clone()),
                    message: format!(
                        "{}{}\n\n{}",
                        t(
                            self.lang(),
                            "These items and all contents of selected folders will be permanently deleted:",
                            "Estes itens e todo o conteúdo das pastas selecionadas serão excluídos permanentemente:"
                        ),
                        warning,
                        paths
                            .iter()
                            .map(|path| path.display().to_string())
                            .collect::<Vec<_>>()
                            .join("\n")
                    ),
                });
            }
            ExplorerAction::CopyPath(path) => {
                self.pending_command = Some(Command::CopyPath);
                self.open_path_for_copy(&path);
            }
            ExplorerAction::Reveal(path) => fs_util::reveal_in_file_manager(&path),
            ExplorerAction::ToggleHidden => {
                self.settings.show_hidden = !self.settings.show_hidden;
                self.explorer.set_show_hidden(self.settings.show_hidden);
                self.settings_dirty = true;
            }
            ExplorerAction::Refresh => {
                self.explorer.refresh();
                self.set_status(t(self.lang(), "Explorer refreshed", "Explorador atualizado"), StatusKind::Info);
            }
            ExplorerAction::OpenFolder => self.open_native_picker(PickerMode::OpenFolder),
            ExplorerAction::RunPlugin { script, args, folder } => {
                self.run_plugin(&script, &args, Some(folder));
            }
        }
    }

    fn open_path_for_copy(&mut self, path: &Path) {
        // Copying happens through the command button; this keeps the path in the
        // status message and inside the context menu flow.
        self.set_status(
            format!("{} {}", t(self.lang(), "Path:", "Caminho:"), path.display()),
            StatusKind::Info,
        );
    }

    /// Save the open documents, then run the project the way its language
    /// expects: a compiler + binary in the terminal, or the live preview for
    /// static web pages.
    fn run_project(&mut self) {
        self.save_all();
        let active = self.active_path();
        let root = self
            .workspace()
            .or_else(|| active.as_ref().and_then(|p| p.parent().map(Path::to_path_buf)))
            .unwrap_or_else(home_dir);
        // A PHP file is a web page, not a compiled script: serve the workspace
        // and open that file in the embedded PHP preview, the way a local
        // XAMPP/Apache setup would.
        if let Some(path) = active.as_deref() {
            if Language::from_path(path) == Language::Php && path.starts_with(&root) {
                self.run_php_page(path.to_path_buf(), root);
                return;
            }
        }
        match run::plan(&root, active.as_deref()) {
            Some(RunAction::Preview) => {
                self.show_preview = true;
                self.preview_error = None;
                self.ensure_preview();
                self.sync_preview_target(true);
                self.preview.reload();
                self.set_status(
                    t(
                        self.lang(),
                        "Preview started — no compile step for this page",
                        "Prévia iniciada — esta página não precisa de compilação",
                    ),
                    StatusKind::Success,
                );
                self.log(format!("Run: live preview in {}", root.display()));
            }
            Some(RunAction::Command(command)) => {
                let missing = run::missing_for_command(&command);
                if !missing.is_empty() {
                    self.missing_tool = Some(MissingTool { tools: missing });
                    return;
                }
                self.show_panel = true;
                self.panel_tab = PanelTab::Terminal;
                self.terminal.set_cwd(root.clone());
                self.terminal.run_command(command.clone());
                self.set_status(
                    format!("{} {command}", t(self.lang(), "Running", "Executando")),
                    StatusKind::Info,
                );
                self.log(format!("Run: {command}"));
            }
            None => {
                self.set_status(
                    t(
                        self.lang(),
                        "No run task for this file. Open source code or a project folder.",
                        "Nenhuma tarefa de execução para este arquivo. Abra um código-fonte ou uma pasta de projeto.",
                    ),
                    StatusKind::Warning,
                );
            }
        }
    }

    /// Start (or reuse) the built-in PHP server for `root` and point the PHP
    /// preview at `path`, so running a .php file behaves like a web request
    /// instead of a CLI script.
    fn run_php_page(&mut self, path: PathBuf, root: PathBuf) {
        let page = path
            .strip_prefix(&root)
            .ok()
            .map(encode_path)
            .filter(|page| !page.is_empty())
            .unwrap_or_else(|| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| encode_path(Path::new(name)))
                    .unwrap_or_default()
            });
        self.settings.php_server = true;
        self.show_preview = false;
        self.preview.stop();
        self.show_php_admin = true;
        self.php_page = Some(format!("/{page}"));
        // Reuse a running server for the same folder; a different folder or a
        // failed previous start needs a fresh document root.
        if !self.php.is_running() || self.php.root.as_deref() != Some(root.as_path()) {
            self.php.start(root, self.settings.php_port);
        }
        self.set_status(
            format!(
                "{} /{page}",
                t(self.lang(), "Serving with PHP:", "Servindo com PHP:")
            ),
            StatusKind::Info,
        );
        self.log(format!("Run: PHP server → {}{page}", self.php.site_url()));
    }

    /// URL the PHP WebView should show: the requested page while running a PHP
    /// file, or Adminer when the panel was opened from the menu.
    fn php_preview_url(&self) -> String {
        if !self.php.is_running() {
            return String::new();
        }
        match &self.php_page {
            Some(page) => format!(
                "{}{}",
                self.php.site_url(),
                page.trim_start_matches('/')
            ),
            None => self.php.url(),
        }
    }

    /// Save and syntax-check/build the active language without running it.
    fn compile_project(&mut self) {
        self.save_all();
        let active = self.active_path();
        let root = self
            .workspace()
            .or_else(|| active.as_ref().and_then(|p| p.parent().map(Path::to_path_buf)))
            .unwrap_or_else(home_dir);
        match run::compile_plan(&root, active.as_deref()) {
            Some(command) => {
                let missing = run::missing_for_command(&command);
                if !missing.is_empty() {
                    self.missing_tool = Some(MissingTool { tools: missing });
                    return;
                }
                self.show_panel = true;
                self.panel_tab = PanelTab::Terminal;
                self.terminal.set_cwd(root.clone());
                self.terminal.run_command(command.clone());
                self.set_status(
                    format!("{} {command}", t(self.lang(), "Compiling", "Compilando")),
                    StatusKind::Info,
                );
                self.log(format!("Compile: {command}"));
            }
            None => self.set_status(
                t(
                    self.lang(),
                    "No compile task for this file.",
                    "Nenhuma tarefa de compilação para este arquivo.",
                ),
                StatusKind::Warning,
            ),
        }
    }

    /// Extract compiler diagnostics from the terminal stream. This understands
    /// the common `path:line:col: error|warning: message` shape used by rustc,
    /// gcc/clang, Python, TypeScript and many other tools.
    fn refresh_problems(&mut self) {
        let root = self.workspace().unwrap_or_else(home_dir);
        let mut problems = Vec::new();
        for line in self.terminal.lines.iter().rev().take(800) {
            let text = line.text.trim();
            let lower = text.to_ascii_lowercase();
            let warning = lower.contains("warning:");
            if !warning && !lower.contains("error") && !lower.contains("failed") {
                continue;
            }
            let mut path = None;
            let mut line_no = None;
            let mut column = None;
            for (index, part) in text.split(':').enumerate() {
                if index == 0 {
                    let candidate = PathBuf::from(part.trim());
                    if candidate.is_file()
                        || root.join(part.trim()).is_file()
                        || part.contains('/')
                        || part.contains(".rs")
                        || part.contains(".py")
                    {
                        path = Some(if candidate.is_absolute() {
                            candidate
                        } else {
                            root.join(candidate)
                        });
                    }
                    continue;
                }
                if path.is_some() && line_no.is_none() {
                    line_no = part.trim().parse::<usize>().ok();
                    continue;
                }
                if path.is_some() && line_no.is_some() && column.is_none() {
                    column = part.trim().parse::<usize>().ok();
                    break;
                }
            }
            let message = text.chars().take(240).collect::<String>();
            if problems
                .iter()
                .any(|existing: &CodeProblem| existing.message == message)
            {
                continue;
            }
            problems.push(CodeProblem {
                path,
                line: line_no,
                column,
                message,
                warning,
            });
            if problems.len() >= 60 {
                break;
            }
        }
        self.problems = problems;
    }

    fn execute_command(&mut self, command: Command, ctx: &egui::Context) {
        match command {
            Command::NewFile => {
                let parent = self.root_for_new_file();
                self.set_prompt(PromptDialog {
                    kind: PromptKind::NewFile(parent),
                    title: t(self.lang(), "New File", "Novo arquivo").to_owned(),
                    value: String::new(),
                    error: None,
                    just_opened: true,
                });
            }
            Command::NewFolder => {
                let parent = self.root_for_new_file();
                self.set_prompt(PromptDialog {
                    kind: PromptKind::NewFolder(parent),
                    title: t(self.lang(), "New Folder", "Nova pasta").to_owned(),
                    value: String::new(),
                    error: None,
                    just_opened: true,
                });
            }
            Command::OpenFile => self.open_native_picker(PickerMode::OpenFile),
            Command::OpenFolder => self.open_native_picker(PickerMode::OpenFolder),
            Command::GenerateProject => {
                self.activity = Activity::Ai;
                self.show_sidebar = true;
                self.plan_generate_project = true;
                self.chat_input = t(
                    self.lang(),
                    "Generate a complete working project with folders and files for: ",
                    "Gere um projeto completo e funcional, com pastas e arquivos, para: ",
                )
                .to_owned();
                self.set_status(
                    t(
                        self.lang(),
                        "Describe the project in the AI sidebar, then press Send.",
                        "Descreva o projeto na barra de IA e pressione Enviar.",
                    ),
                    StatusKind::Info,
                );
            }
            Command::Save => self.save_doc(self.active),
            Command::SaveAs => {
                let start = self
                    .active_path()
                    .and_then(|p| p.parent().map(|p| p.to_path_buf()))
                    .or_else(|| self.workspace())
                    .unwrap_or_else(home_dir);
                if let Some(doc) = self.active_doc() {
                    self.picker.file_name = doc.title.clone();
                }
                self.picker.open(PickerMode::SaveFile, Some(start), self.workspace());
            }
            Command::SaveAll => self.save_all(),
            Command::CloseTab => self.pending_close_tab = Some(self.active),
            Command::CloseAll => self.request_close_project(),
            Command::CloseProject => self.request_close_project(),
            Command::CloseOthers => {
                let active = self.active;
                if let Some(doc) = self.docs.get(active) {
                    let path = doc.path.clone();
                    let keep_id = doc.id;
                    let _ = path;
                    let indices: Vec<usize> = self
                        .docs
                        .iter()
                        .enumerate()
                        .filter(|(_, doc)| doc.id != keep_id && !doc.modified())
                        .map(|(i, _)| i)
                        .rev()
                        .collect();
                    for index in indices {
                        self.close_doc(index);
                    }
                    self.active = self.docs.iter().position(|d| d.id == keep_id).unwrap_or(0);
                }
            }
            Command::RenameWorkspace => {
                if let Some(root) = self.workspace() {
                    self.set_prompt(PromptDialog {
                        kind: PromptKind::Rename(root.clone()),
                        title: t(self.lang(), "Rename Workspace", "Renomear pasta de trabalho").to_owned(),
                        value: root
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("workspace")
                            .to_owned(),
                        error: None,
                        just_opened: true,
                    });
                } else {
                    self.set_status(
                        t(self.lang(), "Open a workspace first.", "Abra uma pasta primeiro."),
                        StatusKind::Warning,
                    );
                }
            }
            Command::DesignTools => self.design_open = true,
            Command::OpenSettings => self.open_settings(),
            Command::OpenAbout => self.about_open = true,
            Command::OpenHelp => self.help_open = true,
            Command::QuickOpen => self.open_quick(true),
            Command::CommandPalette => self.open_quick(false),
            Command::FindInFiles => {
                self.activity = Activity::Search;
                self.show_sidebar = true;
                self.search.focus = true;
            }
            Command::GoToLine => {
                self.set_prompt(PromptDialog {
                    kind: PromptKind::GoToLine,
                    title: t(self.lang(), "Go to Line", "Ir para a linha").to_owned(),
                    value: String::new(),
                    error: None,
                    just_opened: true,
                });
            }
            Command::ToggleSidebar => {
                crate::sound::slide();
                self.show_sidebar = !self.show_sidebar;
            }
            Command::TogglePanel => self.show_panel = !self.show_panel,
            Command::TogglePreview => {
                self.show_preview = !self.show_preview;
                if self.show_preview {
                    self.preview_error = None;
                    self.ensure_preview();
                    self.sync_preview_target(true);
                } else {
                    self.preview.stop();
                }
            }
            Command::ToggleTerminal => {
                if self.show_panel && self.panel_tab == PanelTab::Terminal {
                    self.show_panel = false;
                } else {
                    self.show_panel = true;
                    self.panel_tab = PanelTab::Terminal;
                }
            }
            Command::ToggleComment => self.toggle_comment(),
            Command::ToggleWordWrap => {
                self.settings.word_wrap = !self.settings.word_wrap;
                self.invalidate_editor();
                self.settings_dirty = true;
            }
            Command::ToggleMinimap => {
                self.settings.minimap = !self.settings.minimap;
                self.settings_dirty = true;
            }
            Command::ToggleGhost => {
                self.settings.ghost = !self.settings.ghost;
                self.invalidate_ai();
                self.settings_dirty = true;
            }
            Command::FileGhost => self.request_file_review(),
            Command::ToggleAi => {
                self.settings.ai_enabled = !self.settings.ai_enabled;
                self.ai.configure(&self.settings);
                if self.settings.ai_enabled {
                    self.offer_model_download();
                }
                self.settings_dirty = true;
                let label = if self.settings.ai_enabled {
                    t(self.lang(), "AI enabled", "IA ativada")
                } else {
                    t(self.lang(), "AI disabled", "IA desativada")
                };
                self.set_status(label, StatusKind::Info);
            }
            Command::ToggleEnergySaver => self.toggle_energy_saver(ctx),
            Command::StartPreview | Command::ReloadPreview => {
                self.show_preview = true;
                self.show_php_admin = false;
                self.preview_error = None;
                self.ensure_preview();
                self.sync_preview_target(true);
                self.preview.reload();
            }
            Command::TogglePhpAdminer => {
                if self.show_php_admin {
                    self.show_php_admin = false;
                    self.php_page = None;
                    self.php_webview.stop();
                } else {
                    let Some(root) = self.workspace() else {
                        self.set_status(
                            t(self.lang(), "Open a workspace before starting PHP.", "Abra uma pasta antes de iniciar o PHP."),
                            StatusKind::Warning,
                        );
                        return;
                    };
                    self.settings.php_server = true;
                    self.show_preview = false;
                    self.preview.stop();
                    self.show_php_admin = true;
                    self.php_page = None;
                    self.php.start(root, self.settings.php_port);
                    self.set_status(
                        t(self.lang(), "Starting PHP and Adminer…", "Iniciando PHP e Adminer…"),
                        StatusKind::Info,
                    );
                }
            }
            Command::ImportSqlToSqlite => {
                let Some(path) = self.active_path() else {
                    self.set_status("Open a .sql file first.".to_owned(), StatusKind::Warning);
                    return;
                };
                match crate::php_server::import_sql(&path) {
                    Ok(output) => {
                        self.explorer.refresh();
                        self.set_status(
                            format!("SQLite database created: {}", output.display()),
                            StatusKind::Success,
                        );
                    }
                    Err(err) => self.set_status(err, StatusKind::Error),
                }
            }
            Command::RunProject => self.run_project(),
            Command::RunPlugin(script, args, folder) => self.run_plugin(&script, &args, folder),
            Command::CompileProject => self.compile_project(),
            Command::DebugWithAi => self.review_code(),
            Command::OpenInBrowser => {
                let url = if self.preview_url_input.trim().is_empty() {
                    self.preview_url.clone()
                } else {
                    self.preview_url_input.clone()
                };
                fs_util::open_external(&url);
            }
            Command::RestartAi => {
                self.ai.restart(&self.settings);
            }
            Command::ZoomIn => {
                self.settings.editor_font_size =
                    (self.settings.editor_font_size + 1.0).min(30.0);
                self.highlight_cache = None;
                self.settings_dirty = true;
            }
            Command::ZoomOut => {
                self.settings.editor_font_size =
                    (self.settings.editor_font_size - 1.0).max(10.0);
                self.highlight_cache = None;
                self.settings_dirty = true;
            }
            Command::ZoomReset => {
                self.settings.editor_font_size = 15.0;
                self.highlight_cache = None;
                self.settings_dirty = true;
            }
            Command::ToggleFullscreen => {
                self.settings.fullscreen = !self.settings.fullscreen;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.settings.fullscreen));
                self.settings_dirty = true;
            }
            Command::NewTerminal => {
                self.show_panel = true;
                self.panel_tab = PanelTab::Terminal;
                self.terminal.clear();
                self.terminal.info(
                    t(
                        self.lang(),
                        "New terminal session. Commands run in the workspace.",
                        "Nova sessão de terminal. Os comandos rodam no workspace.",
                    )
                    .to_owned(),
                );
            }
            Command::ClearTerminal => self.terminal.clear(),
            Command::CopyPath => {
                if let Some(path) = self.active_path() {
                    ctx.copy_text(path.display().to_string());
                    self.set_status(
                        t(self.lang(), "Path copied", "Caminho copiado"),
                        StatusKind::Success,
                    );
                }
            }
            Command::RevealActive => {
                if let Some(path) = self.active_path() {
                    fs_util::reveal_in_file_manager(&path);
                }
            }
            Command::OpenRecentFile(value) => {
                let path = PathBuf::from(&value);
                if path.is_file() {
                    self.open_path(path, None, true);
                } else {
                    self.settings.recent_files.retain(|item| item != &value);
                    self.settings_dirty = true;
                    self.set_status(
                        t(
                            self.lang(),
                            "That recent file no longer exists.",
                            "Esse arquivo recente não existe mais.",
                        ),
                        StatusKind::Warning,
                    );
                }
            }
            Command::OpenRecentFolder(value) => {
                let path = PathBuf::from(&value);
                if path.is_dir() {
                    self.set_workspace(path, true);
                } else {
                    self.settings.recent_folders.retain(|item| item != &value);
                    self.settings_dirty = true;
                    self.set_status(
                        t(
                            self.lang(),
                            "That recent folder no longer exists.",
                            "Essa pasta recente não existe mais.",
                        ),
                        StatusKind::Warning,
                    );
                }
            }
            Command::ForgetRecent(value, is_folder) => {
                if is_folder {
                    self.settings.recent_folders.retain(|item| item != &value);
                } else {
                    self.settings.recent_files.retain(|item| item != &value);
                }
                self.settings_dirty = true;
            }
            Command::ClearRecent => {
                self.settings.recent_files.clear();
                self.settings.recent_folders.clear();
                self.settings_dirty = true;
            }
            Command::SetActivity(activity) => {
                self.activity = activity;
                self.show_sidebar = true;
                if activity == Activity::Git {
                    self.refresh_git();
                }
                if activity == Activity::Search {
                    self.search.focus = true;
                }
            }
            Command::Theme(name) => {
                self.settings.theme = name;
                if self.settings.theme == "Custom" && self.settings.custom_theme.is_none() {
                    self.settings.custom_theme = Some(self.palette.clone());
                }
                self.apply_theme(ctx);
                self.settings_dirty = true;
            }
            Command::Exit => self.request_exit(ctx),
        }
    }

    fn request_exit(&mut self, ctx: &egui::Context) {
        if self.docs.iter().any(Document::modified) {
            self.set_confirm(ConfirmDialog {
                kind: ConfirmKind::CloseApp,
                message: t(
                    self.lang(),
                    "You have unsaved changes. Quit without saving?",
                    "Você tem alterações não salvas. Sair sem salvar?",
                )
                .to_owned(),
            });
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else {
            self.closing_since = Some(Instant::now());
            ctx.request_repaint();
        }
    }

    fn process_pending(&mut self, ctx: &egui::Context) {
        for _ in 0..6 {
            let mut did = false;
            if let Some((path, line)) = self.pending_open.take() {
                self.open_path(path, line, true);
                did = true;
            }
            if let Some(intent) = self.pending_explorer.take() {
                self.handle_explorer_intent(intent);
                did = true;
            }
            if let Some(index) = self.pending_close_tab.take() {
                self.request_close_tab(index);
                did = true;
            }
            if let Some(command) = self.pending_command.take() {
                self.execute_command(command, ctx);
                // Commands toggle panels, dialogs and other layout. Schedule a
                // frame right away so the change is drawn on the next refresh
                // instead of waiting for the next idle wake-up (up to a second
                // later), by which time a short panel animation would already
                // be over and the panel would appear to pop open.
                ctx.request_repaint();
                did = true;
            }
            if !did {
                break;
            }
        }
    }

    fn process_picker_result(&mut self, path: PathBuf) {
        match self.picker.mode {
            PickerMode::OpenFile => self.open_file_result(path),
            PickerMode::OpenFolder => self.set_workspace(path, true),
            PickerMode::SaveFile => self.save_as_result(path),
        }
    }

    fn open_file_result(&mut self, path: PathBuf) {
        // A single file stays a single file. Promoting its parent to the
        // workspace hid the no-folder preview path and surprised users who
        // only wanted to inspect one document or media asset.
        self.open_path(path, None, true);
    }

    /// Use the native GTK file chooser when the desktop provides one. The
    /// built-in browser is still available as a dependency-free fallback.
    fn open_native_picker(&mut self, mode: PickerMode) {
        if self.native_picker.active() {
            return;
        }
        let start = match mode {
            PickerMode::OpenFile => self
                .active_path()
                .and_then(|p| p.parent().map(|p| p.to_path_buf()))
                .or_else(|| self.workspace()),
            PickerMode::OpenFolder => self.workspace(),
            PickerMode::SaveFile => self.workspace(),
        };
        let title = match mode {
            PickerMode::OpenFile => t(self.lang(), "Open File", "Abrir arquivo"),
            PickerMode::OpenFolder => t(self.lang(), "Open Folder", "Abrir pasta"),
            PickerMode::SaveFile => t(self.lang(), "New File", "Novo arquivo"),
        };
        if let Some(native_mode) = NativePickMode::from_picker(mode) {
            if self
                .native_picker
                .open(native_mode, start.clone(), title.to_owned())
            {
                return;
            }
        }
        self.picker.open(mode, start, self.workspace());
    }

    fn new_unsaved_file(&mut self, path: PathBuf) {
        if path.exists() {
            self.open_file_result(path);
            return;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("untitled")
            .to_owned();
        let id = self.next_doc_id;
        self.next_doc_id += 1;
        let sample = templates::sample_for_path(&path).unwrap_or_default();
        self.docs.push(Document {
            id,
            path: None,
            target: Some(path.clone()),
            title: name.clone(),
            text: sample,
            saved_text: String::new(),
            language: Language::from_path(&path),
            media: None,
            cursor_char: 0,
            pending_cursor: Some(0),
            last_edit: Instant::now(),
        });
        self.active = self.docs.len() - 1;
        self.explorer.select_one(path);
        self.invalidate_editor();
        self.invalidate_ai();
        self.set_status(
            format!(
                "{} {}",
                t(self.lang(), "New file (unsaved):", "Novo arquivo (não salvo):"),
                name
            ),
            StatusKind::Info,
        );
    }

    fn poll_native_picker(&mut self, ctx: &egui::Context) {
        if let Some((mode, picked)) = self.native_picker.poll() {
            if let Some(path) = picked {
                match mode {
                    NativePickMode::OpenFile => self.open_file_result(path),
                    NativePickMode::OpenFolder => self.set_workspace(path, true),
                    NativePickMode::SaveFile => self.new_unsaved_file(path),
                }
            }
            ctx.request_repaint();
        }
        if self.native_picker.active() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
        if let Some((_, picked)) = self.import_picker.poll() {
            if let (Some(kind), Some(path)) = (self.import_kind.take(), picked) {
                self.finish_import(ctx, kind, path);
            }
        }
        if self.import_picker.active() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    fn open_import(&mut self, kind: ImportKind) {
        let start = Settings::config_dir();
        let title = match kind {
            ImportKind::Theme => t(self.lang(), "Import color theme", "Importar tema de cores"),
            ImportKind::Font => t(self.lang(), "Import font", "Importar fonte"),
            ImportKind::Wallpaper => {
                t(self.lang(), "Choose wallpaper image", "Escolher imagem de papel de parede")
            }
        };
        if !self.import_picker.open(
            crate::native_picker::NativePickMode::OpenFile,
            Some(start),
            title.to_owned(),
        ) {
            self.set_status(
                t(
                    self.lang(),
                    "Native file chooser unavailable. Install Yad or GTK 3.",
                    "Seletor nativo indisponível. Instale Yad ou GTK 3.",
                ),
                StatusKind::Warning,
            );
            return;
        }
        self.import_kind = Some(kind);
    }

    fn finish_import(&mut self, ctx: &egui::Context, kind: ImportKind, path: PathBuf) {
        match kind {
            ImportKind::Theme => {
                let raw = match std::fs::read_to_string(&path) {
                    Ok(raw) => raw,
                    Err(err) => {
                        crate::sound::play(crate::sound::Sound::Error);
                        self.set_status(
                            format!("Theme: {err}"),
                            StatusKind::Error,
                        );
                        return;
                    }
                };
                match serde_json::from_str::<crate::theme::ThemePalette>(&raw) {
                    Ok(theme) => {
                        self.settings.custom_theme = Some(theme);
                        self.settings.theme = "Custom".to_owned();
                        self.settings_dirty = true;
                        self.palette = resolve_palette(&self.settings);
                        theme::apply_style(ctx, &self.settings, &self.palette);
                        self.set_status(
                            t(self.lang(), "Custom theme imported.", "Tema personalizado importado."),
                            StatusKind::Success,
                        );
                    }
                    Err(err) => {
                        crate::sound::play(crate::sound::Sound::Error);
                        self.set_status(
                            format!("Theme JSON: {err}"),
                            StatusKind::Error,
                        );
                    }
                }
            }
            ImportKind::Font => {
                let extension = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if !matches!(extension.as_str(), "ttf" | "otf") {
                    crate::sound::play(crate::sound::Sound::Error);
                    self.set_status(
                        t(self.lang(), "Choose a .ttf or .otf font.", "Escolha uma fonte .ttf ou .otf."),
                        StatusKind::Error,
                    );
                    return;
                }
                let dir = Settings::config_dir().join("fonts");
                let name = path
                    .file_name()
                    .unwrap_or_else(|| std::ffi::OsStr::new("custom.ttf"));
                let target = dir.join(name);
                if let Err(err) = std::fs::create_dir_all(&dir)
                    .and_then(|_| std::fs::copy(&path, &target))
                {
                    crate::sound::play(crate::sound::Sound::Error);
                    self.set_status(format!("Font: {err}"), StatusKind::Error);
                    return;
                }
                self.settings.custom_font_path = Some(target.to_string_lossy().to_string());
                self.settings_dirty = true;
                self.set_status(
                    t(self.lang(), "Custom font imported.", "Fonte personalizada importada."),
                    StatusKind::Success,
                );
            }
            ImportKind::Wallpaper => {
                let extension = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if !matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif") {
                    crate::sound::play(crate::sound::Sound::Error);
                    self.set_status(
                        t(
                            self.lang(),
                            "Choose a PNG, JPEG, WebP, BMP or GIF image.",
                            "Escolha uma imagem PNG, JPEG, WebP, BMP ou GIF.",
                        ),
                        StatusKind::Error,
                    );
                    return;
                }
                let dir = Settings::config_dir().join("wallpapers");
                let name = path
                    .file_name()
                    .unwrap_or_else(|| std::ffi::OsStr::new("wallpaper"));
                let target = dir.join(name);
                if let Err(err) = std::fs::create_dir_all(&dir)
                    .and_then(|_| std::fs::copy(&path, &target))
                {
                    crate::sound::play(crate::sound::Sound::Error);
                    self.set_status(format!("Wallpaper: {err}"), StatusKind::Error);
                    return;
                }
                let Some(loaded) = crate::wallpaper::Wallpaper::load(ctx, &target) else {
                    crate::sound::play(crate::sound::Sound::Error);
                    self.set_status(
                        t(
                            self.lang(),
                            "That image could not be read.",
                            "Não foi possível ler essa imagem.",
                        ),
                        StatusKind::Error,
                    );
                    return;
                };
                let target_text = target.to_string_lossy().to_string();
                self.settings.editor_wallpaper = Some(target_text.clone());
                self.wallpaper_applied = Some(target_text);
                self.wallpaper = Some(loaded);
                self.settings_dirty = true;
                if self.settings.theme == "Wallpaper" {
                    self.apply_theme(ctx);
                }
                ctx.request_repaint();
                self.set_status(
                    t(
                        self.lang(),
                        "Wallpaper imported. Lower the transparency to see it.",
                        "Papel de parede importado. Diminua a transparência para vê-lo.",
                    ),
                    StatusKind::Success,
                );
            }
        }
    }

    fn submit_prompt(&mut self, prompt: PromptDialog) {
        match prompt.kind.clone() {
            PromptKind::NewFile(parent) => {
                let Some(name) = util::sanitize_file_name(&prompt.value) else {
                    self.set_prompt(PromptDialog {
                        error: Some(
                            t(self.lang(), "Type a valid file name.", "Digite um nome de arquivo válido.")
                                .to_owned(),
                        ),
                        ..prompt
                    });
                    return;
                };
                let path = parent.join(&name);
                if path.exists() {
                    self.set_prompt(PromptDialog {
                        error: Some(t(self.lang(), "That file already exists.", "Esse arquivo já existe.").to_owned()),
                        ..prompt
                    });
                    return;
                }
                // Do not touch the disk yet: a new file is an unsaved buffer
                // until the user presses Ctrl+S (or Save). Its language and
                // title still come from the requested name so highlighting is
                // immediately correct.
                let id = self.next_doc_id;
                self.next_doc_id += 1;
                let sample = templates::sample_for_path(&path).unwrap_or_default();
                self.docs.push(Document {
                    id,
                    path: None,
                    target: Some(path.clone()),
                    title: name.clone(),
                    text: sample.clone(),
                    saved_text: String::new(),
                    language: Language::from_path(&path),
                    media: None,
                    cursor_char: 0,
                    pending_cursor: Some(0),
                    last_edit: Instant::now(),
                });
                self.active = self.docs.len() - 1;
                self.explorer.select_one(path);
                self.invalidate_editor();
                self.invalidate_ai();
                self.set_status(
                    format!(
                        "{} {}",
                        t(self.lang(), "New file (unsaved):", "Novo arquivo (não salvo):"),
                        name
                    ),
                    StatusKind::Info,
                );
            }
            PromptKind::NewFolder(parent) => {
                let Some(name) = util::sanitize_file_name(&prompt.value) else {
                    self.set_prompt(PromptDialog {
                        error: Some(t(self.lang(), "Type a valid folder name.", "Digite um nome de pasta válido.").to_owned()),
                        ..prompt
                    });
                    return;
                };
                let path = parent.join(&name);
                match fs_util::create_folder(&path) {
                    Ok(()) => {
                        self.explorer.refresh_dir(&parent);
                        // Creating a folder is an explorer action: show the tree
                        // that now contains it instead of leaving the AI sidebar
                        // (or another tab) in front of it.
                        self.activity = Activity::Explorer;
                        self.set_workspace(path, true);
                        self.set_status(
                            format!("{} {}", t(self.lang(), "Created", "Criado"), name),
                            StatusKind::Success,
                        );
                    }
                    Err(err) => {
                        self.set_prompt(PromptDialog {
                            error: Some(err),
                            ..prompt
                        });
                    }
                }
            }
            PromptKind::Rename(old) => {
                let Some(name) = util::sanitize_file_name(&prompt.value) else {
                    self.set_prompt(PromptDialog {
                        error: Some(t(self.lang(), "Type a valid name.", "Digite um nome válido.").to_owned()),
                        ..prompt
                    });
                    return;
                };
                let Some(parent) = old.parent() else {
                    return;
                };
                let new = parent.join(&name);
                if new.exists() && new != old {
                    self.set_prompt(PromptDialog {
                        error: Some(t(self.lang(), "That name is already in use.", "Esse nome já está em uso.").to_owned()),
                        ..prompt
                    });
                    return;
                }
                let renaming_workspace = self.workspace().as_deref() == Some(old.as_path());
                match fs::rename(&old, &new) {
                    Ok(()) => {
                        for doc in &mut self.docs {
                            if doc.path.as_ref() == Some(&old) {
                                doc.path = Some(new.clone());
                                doc.title = name.clone();
                                doc.language = Language::from_path(&new);
                            } else if let Some(doc_path) = &doc.path {
                                if let Ok(rest) = doc_path.strip_prefix(&old) {
                                    doc.path = Some(new.join(rest));
                                }
                            }
                        }
                        if renaming_workspace {
                            self.set_workspace(new.clone(), true);
                        } else {
                            self.explorer.refresh_dir(parent);
                            self.explorer.select_one(new);
                        }
                        self.invalidate_editor();
                        self.sync_preview_target(true);
                        self.set_status(
                            format!("{} {}", t(self.lang(), "Renamed to", "Renomeado para"), name),
                            StatusKind::Success,
                        );
                    }
                    Err(err) => {
                        self.set_prompt(PromptDialog {
                            error: Some(format!("{err}")),
                            ..prompt
                        });
                    }
                }
            }
            PromptKind::GoToLine => {
                if let Ok(line) = prompt.value.trim().parse::<usize>() {
                    self.set_pending_line(self.active, line);
                } else {
                    self.set_prompt(PromptDialog {
                        error: Some(t(self.lang(), "Type a line number.", "Digite um número de linha.").to_owned()),
                        ..prompt
                    });
                }
            }
        }
    }

    fn confirm_action(&mut self, kind: ConfirmKind, ctx: &egui::Context) {
        match kind {
            ConfirmKind::CloseTab(index) => self.close_doc(index),
            ConfirmKind::Delete(paths) => {
                let active_id = self.docs.get(self.active).map(|doc| doc.id);
                let (deleted, errors) = delete_confirmed_paths(&paths);
                for path in &deleted {
                    self.docs.retain(|doc| doc.path.as_ref().is_none_or(|p| !p.starts_with(path)));
                    self.explorer.remove_deleted(path);
                }
                for path in &paths {
                    if let Some(parent) = path.parent() {
                        self.explorer.refresh_dir(parent);
                    }
                }
                if !deleted.is_empty() {
                    self.active = active_id.and_then(|id| self.docs.iter().position(|doc| doc.id == id))
                        .unwrap_or_else(|| self.active.min(self.docs.len().saturating_sub(1)));
                    self.sync_preview_target(true);
                }
                self.file_cache = None;
                self.invalidate_editor();
                if errors.is_empty() {
                    self.set_status(t(self.lang(), "Deleted", "Excluído"), StatusKind::Success);
                } else {
                    let message = errors.join("\n");
                    self.log(message.clone());
                    self.set_status(message, StatusKind::Error);
                }
            }
            ConfirmKind::CloseProject => self.close_project(),
            ConfirmKind::CloseApp => {
                self.closing_since = Some(Instant::now());
                ctx.request_repaint();
            }
        }
    }
}

impl Drop for KodemoApp {
    fn drop(&mut self) {
        self.preview.stop();
        if let Some((_, mut child)) = self.media_audio.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = self.settings.save();
    }
}

/// Duration of a panel slide, in seconds. Both panels use it, so the sidebar
/// and the terminal feel like one material.
const SLIDE_SECONDS: f32 = 0.22;

/// Move a slide `progress` toward `target` by one frame.
fn advance_slide(progress: &mut f32, target: f32, step: f32) -> f32 {
    if *progress < target {
        *progress = (*progress + step).min(target);
    } else if *progress > target {
        *progress = (*progress - step).max(target);
    }
    *progress
}

/// Ease a linear slide progress. Opening and closing share the same feel: fast
/// at the start, slow at the end, so a panel never snaps into place.
fn slide_ease(progress: f32, open: bool) -> f32 {
    let eased = egui::emath::easing::cubic_out(progress.clamp(0.0, 1.0));
    if open {
        eased
    } else {
        1.0 - egui::emath::easing::cubic_out(1.0 - progress.clamp(0.0, 1.0))
    }
}

/// Theme colors with the background alpha from the transparency settings.
fn resolve_palette(settings: &Settings) -> ThemePalette {
    let palette = if settings.accessibility {
        theme::builtin("High Contrast").unwrap_or_else(|| theme::resolve(settings))
    } else {
        theme::resolve(settings)
    };
    palette.with_background_alpha(settings.ui_opacity, settings.editor_opacity)
}

/// Fit `aspect` (width / height) inside `bounds` like CSS `object-fit: cover`.
impl eframe::App for KodemoApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // The window itself is opaque; the alpha of `palette.bg` only lets the
        // wallpaper show through inside the app. Use the cached palette and
        // keep its colour channels at full opacity instead of resolving the
        // theme (which may read the wallpaper metadata) every frame.
        let bg = self.palette.bg;
        Color32::from_rgb(bg.r(), bg.g(), bg.b()).to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Panel slides advance one display frame at a time, so the step has to
        // know the display's frame period. Frames longer than 50 ms are idle
        // wake-ups, not the display rate, and must not stretch the step.
        let raw_dt = ctx.input(|i| i.stable_dt);
        if raw_dt > 0.0 && raw_dt < 0.05 {
            self.frame_times[self.frame_time_at] = raw_dt;
            self.frame_time_at = (self.frame_time_at + 1) % self.frame_times.len();
        }
        let first_frame_at = *self.first_frame_at.get_or_insert_with(Instant::now);
        if let Some(start) = self.closing_since {
            if start.elapsed() >= Duration::from_millis(180) {
                self.allow_close = true;
                let _ = self.settings.save();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint();
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            if !self.close_requested_handled {
                self.close_requested_handled = true;
                if self.docs.iter().any(Document::modified) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.set_confirm(ConfirmDialog {
                        kind: ConfirmKind::CloseApp,
                        message: t(
                            self.lang(),
                            "You have unsaved changes. Quit without saving?",
                            "Você tem alterações não salvas. Sair sem salvar?",
                        )
                        .to_owned(),
                    });
                } else {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.closing_since = Some(Instant::now());
                    ctx.request_repaint();
                }
            }
        } else if !ctx.input(|i| i.viewport().close_requested()) {
            self.close_requested_handled = false;
        }

        if !self.view_initialized {
            self.view_initialized = true;
            if self.settings.fullscreen {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            } else if self.settings.maximized {
                // Apply the maximize request after the window exists. Some
                // lightweight window managers ignore it in the initial map.
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            }
        }

        self.proc_stats.sample();
        self.tick_ai(ctx);
        self.tick_search();
        self.poll_native_picker(ctx);
        if poll_terminal_and_refresh(&mut self.terminal, &mut self.explorer, &mut self.file_cache) {
            self.refresh_problems();
            self.detect_missing_tool();
        }
        if let Some(rx) = &self.update_rx {
            if let Ok(version) = rx.try_recv() {
                self.update_available = Some(version);
                self.update_rx = None;
            }
        }
        self.handle_shortcuts(ctx);
        self.window_resize_band(ctx);

        self.update_focus_reveals(ctx);
        let focus_mode = self.settings.focus_mode;
        // Painted first: panel fills share the background layer, so the
        // wallpaper must go in before them to sit behind the translucent UI.
        self.paint_wallpaper(ctx);
        self.show_menubar(ctx);
        if !focus_mode || self.focus_status_reveal {
            self.show_statusbar(ctx);
        }
        if self.show_panel || self.settings.animations_enabled() {
            self.show_bottom_panel(ctx);
        }
        let activity_color = self.palette.activity;
        if !focus_mode || self.focus_left_reveal {
            SidePanel::left("kodemo-activity-bar")
                .exact_width(46.0)
                .resizable(false)
                .frame(Frame::NONE.fill(activity_color))
                .show(ctx, |ui| self.show_activity_bar(ui));
        }
        if self.show_sidebar || self.settings.animations_enabled() {
            self.show_sidebar(ctx);
        }

        // Keep the previous frame's rect until show_preview_panel replaces it,
        // so the viewport size label and the WebKit child agree during the
        // closing animation instead of briefly reading a stale None.
        if self.show_preview || self.settings.animations_enabled() {
            self.show_preview_panel(ctx);
        }
        self.php.poll();
        if self.show_php_admin || self.settings.animations_enabled() {
            self.show_php_panel(ctx);
        } else {
            self.pending_php_rect = None;
        }

        self.show_editor_area(ctx);
        self.process_pending(ctx);
        self.auto_save_docs();

        self.show_prompt(ctx);
        self.show_confirm(ctx);
        self.show_missing_tool(ctx);
        self.show_quick_open(ctx);
        let picked = self.picker.show(ctx, &self.palette, self.lang());
        if let Some(path) = picked {
            self.process_picker_result(path);
        }
        self.show_settings(ctx);
        self.show_color_picker(ctx);
        self.show_design_tools(ctx);
        self.show_help(ctx);
        self.show_update_popup(ctx);
        self.show_completion(ctx);
        let hovered = self
            .picker
            .hovered
            .clone()
            .or_else(|| self.editor_hover.clone())
            .or_else(|| self.explorer.hovered.clone());
        self.hover_preview.show(
            ctx,
            hovered,
            self.settings.hover_previews,
            self.settings.hover_audio,
            self.lang(),
            &self.palette,
            &mut self.wallpaper,
            self.settings.ui_blur,
            self.settings.ui_opacity,
        );
        self.show_file_review(ctx);
        // About is a full-screen modal and must paint after every other
        // floating surface (palette, popups, ghost controls).
        self.show_about(ctx);
        self.maybe_request_ai();
        self.process_pending(ctx);

        let overlay = self.overlay_open(ctx);
        let preview_url = self.preview_url.clone();
        let preview_open = self.focus_preview_open();
        let php_open = self.focus_php_open();
        // Native WebKit child windows sit above egui's close-fade layer, so
        // hide them for the 180 ms fade rather than leaving a bright rectangle
        // floating over a darkening window.
        let visible = preview_open && !overlay && self.closing_since.is_none();
        let pixels_per_point = ctx.pixels_per_point();
        if preview_open {
            self.preview.update(
                frame,
                self.pending_preview_rect,
                visible,
                &preview_url,
                pixels_per_point,
                self.software,
            );
            // The WebKit child has its own X11 window, so egui normally never
            // sees the wheel over it. X11 forwarding above handles the wheel
            // there; this is the fallback for backends where the child does
            // not expose an X11 window.
            if visible && !self.preview.handles_x11_scroll() {
                if let Some(rect) = self.pending_preview_rect {
                    if let Some(pos) = ctx.pointer_hover_pos() {
                        if rect.contains(pos) {
                            let delta = ctx.input(|i| i.smooth_scroll_delta.y);
                            if delta.abs() > 0.5 {
                                let local = pos - rect.min;
                                self.preview.scroll_at(delta, local.x, local.y);
                                ctx.request_repaint();
                            }
                        }
                    }
                }
            }
        } else {
            self.preview.update(frame, None, false, "", pixels_per_point, self.software);
        }
        if php_open {
            let php_url = self.php_preview_url();
            let visible = php_open
                && !overlay
                && self.closing_since.is_none()
                && !php_url.is_empty();
            self.php_webview.update(
                frame,
                self.pending_php_rect,
                visible,
                &php_url,
                pixels_per_point,
                self.software,
            );
        } else {
            self.php_webview.update(frame, None, false, "", pixels_per_point, self.software);
        }

        let title = match self.active_doc() {
            Some(doc) => format!(
                "{}{} — Kodemo",
                if doc.modified() { "● " } else { "" },
                doc.title
            ),
            None => "Kodemo".to_owned(),
        };
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }

        if self.settings_dirty && self.last_settings_save.elapsed() > Duration::from_millis(900) {
            let _ = self.settings.save();
            self.settings_dirty = false;
            self.last_settings_save = Instant::now();
        }
        if self.settings_dirty {
            let wait = Duration::from_millis(900)
                .saturating_sub(self.last_settings_save.elapsed());
            ctx.request_repaint_after(wait.max(Duration::from_millis(50)));
        }

        if self.ai.status.is_busy() || self.search.searching || self.terminal.running {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if let Some(due) = self.ai_due {
            let wait = due.saturating_duration_since(Instant::now());
            ctx.request_repaint_after(wait.max(Duration::from_millis(30)));
        }
        if self.last_trim.elapsed() > Duration::from_secs(4) {
            #[cfg(target_os = "linux")]
            unsafe {
                libc::malloc_trim(0);
            }
            self.last_trim = Instant::now();
        }
        if self.started.elapsed() < Duration::from_secs(2) {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        // Refresh the CPU/RAM readout about once a second. Energy Saver skips
        // the wake-up so an idle window stays completely idle.
        if !self.settings.energy_saver {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        if let Some(start) = self.closing_since {
            let t = (start.elapsed().as_secs_f32() / 0.18).clamp(0.0, 1.0);
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                Id::new("kodemo-close-fade"),
            ));
            painter.rect_filled(
                ctx.screen_rect(),
                0.0,
                Color32::from_black_alpha((t * 255.0) as u8),
            );
            ctx.request_repaint();
        } else {
            // Symmetric opening fade, measured from the first painted frame so
            // the window actually appears instead of snapping into place after
            // startup work ate the animation.
            let t = (first_frame_at.elapsed().as_secs_f32() / 0.22).clamp(0.0, 1.0);
            if t < 1.0 {
                let painter = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    Id::new("kodemo-open-fade"),
                ));
                painter.rect_filled(
                    ctx.screen_rect(),
                    0.0,
                    Color32::from_black_alpha(((1.0 - t) * 255.0) as u8),
                );
                ctx.request_repaint();
            }
        }
    }
}

impl KodemoApp {
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.quick.open
            || self.settings_open
            || self.picker.open
            || self.native_picker.active()
            || self.prompt.is_some()
            || self.confirm.is_some()
        {
            return;
        }
        let active_editor = self.active_doc().map(|doc| editor_id(doc.id));
        if self.completion.open && ctx.memory(|memory| memory.focused()) != active_editor {
            self.completion.close();
        }
        let cursor = self.active_doc().map_or(0, |doc| doc.cursor_char);
        let has_ghost = self.active_doc().is_some_and(|doc| {
            self.completion.matching_ghost(self.ai.suggestion.as_ref(), doc.id, cursor).is_some()
        });
        match self.completion.handle_keys(ctx, cursor, has_ghost) {
            CompletionKey::Handled => return,
            CompletionKey::Accept(index) => {
                self.accept_completion(index);
                return;
            }
            CompletionKey::AcceptGhost => {
                self.completion.close();
                self.accept_ghost();
                return;
            }
            CompletionKey::None => {}
        }
        if self.ai.suggestion.is_some() && !self.completion.open {
            let editor_id = self.docs.get(self.active).map(|doc| editor_id(doc.id));
            let focused = ctx.memory(|m| m.focused());
            if editor_id == focused
                && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab))
            {
                self.accept_ghost();
                return;
            }
        }
        let shortcut = |modifiers: Modifiers, key: Key| {
            egui::KeyboardShortcut::new(modifiers, key)
        };
        let mut command = None;
        if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL | Modifiers::SHIFT, Key::P))) {
            command = Some(Command::CommandPalette);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::P))) {
            command = Some(Command::QuickOpen);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL | Modifiers::SHIFT, Key::S))) {
            command = Some(Command::SaveAs);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::S))) {
            command = Some(Command::Save);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL | Modifiers::SHIFT, Key::O))) {
            command = Some(Command::OpenFolder);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::O))) {
            command = Some(Command::OpenFile);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::N))) {
            command = Some(Command::NewFile);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::W))) {
            command = Some(Command::CloseTab);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::B))) {
            command = Some(Command::ToggleSidebar);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::J))) {
            command = Some(Command::TogglePanel);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL | Modifiers::SHIFT, Key::D))) {
            command = Some(Command::DesignTools);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL | Modifiers::ALT, Key::P))) {
            command = Some(Command::TogglePreview);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL | Modifiers::SHIFT, Key::B))) {
            command = Some(Command::CompileProject);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL | Modifiers::SHIFT, Key::F))) {
            command = Some(Command::FindInFiles);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL | Modifiers::SHIFT, Key::G))) {
            command = Some(Command::FileGhost);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::G))) {
            command = Some(Command::GoToLine);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::Slash))) {
            command = Some(Command::ToggleComment);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::Comma))) {
            command = Some(Command::OpenSettings);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::Backtick))) {
            command = Some(Command::ToggleTerminal);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL | Modifiers::SHIFT, Key::Backtick))) {
            command = Some(Command::NewTerminal);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::Equals)))
            || ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::Plus)))
        {
            command = Some(Command::ZoomIn);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::Minus))) {
            command = Some(Command::ZoomOut);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::Num0))) {
            command = Some(Command::ZoomReset);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL, Key::F5))) {
            command = Some(Command::RunProject);
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)) {
            command = Some(Command::ReloadPreview);
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F11)) {
            command = Some(Command::ToggleFullscreen);
        } else if ctx.input_mut(|i| i.consume_shortcut(&shortcut(Modifiers::CTRL | Modifiers::SHIFT, Key::F))) {
            command = Some(Command::FindInFiles);
        }
        if let Some(command) = command {
            self.pending_command = Some(command);
        }
    }

    fn show_menubar(&mut self, ctx: &egui::Context) {
        let lang = self.lang();
        let palette = self.palette.clone();
        let logo = self.logo.clone();
        let window_width = ctx.screen_rect().width();
        let tiny = window_width < 1000.0;
        // Below this the menu labels plus the right-hand controls no longer
        // share the bar cleanly, so the menus collapse into one button.
        let plugin_menu_width: f32 = self.plugins.iter()
            .filter_map(|plugin| plugin.manifest.menu_title.as_ref())
            .map(|title| title.chars().count() as f32 * 8.0 + 20.0)
            .sum();
        let mini = window_width < 1000.0 + plugin_menu_width;
        let recent_files = self.settings.recent_files.clone();
        let recent_folders = self.settings.recent_folders.clone();
        let plugins = self.plugins.clone();
        let theme_current = self.settings.theme.clone();
        let mut command: Option<Command> = None;
        let mut open_quick_files = false;
        let mut toggle_sidebar = false;
        let mut toggle_panel = false;
        let mut toggle_preview = false;
        let sidebar_active = self.show_sidebar;
        let panel_active = self.show_panel;
        let preview_active = self.show_preview;
        let ai_status = self.ai.status.clone();
        let ai_color = match &ai_status {
            AiStatus::Ready => palette.success,
            AiStatus::Thinking
            | AiStatus::StartingServer
            | AiStatus::DownloadingModel => palette.warning,
            AiStatus::Unavailable(_) => palette.error,
            AiStatus::Off => palette.fg_faint,
        };

        // The whole menu bar collapses into one button on narrow windows;
        // keeping it inline made the last menus paint under the right-hand
        // controls at the minimum window width.
        let mut menu_area_ids: Vec<Id> = Vec::new();
        let top_menus = |ui: &mut Ui, command: &mut Option<Command>, menu_area_ids: &mut Vec<Id>| {
                    let menu = ui.menu_button(t(lang, "File", "Arquivo"), |ui| {
                        ui.set_min_width(240.0);
                        menu_item(ui, t(lang, "New File…", "Novo arquivo…"), "Ctrl+N", Command::NewFile, command);
                        menu_item(ui, t(lang, "Open File…", "Abrir arquivo…"), "Ctrl+O", Command::OpenFile, command);
                        menu_item(ui, t(lang, "Open Folder…", "Abrir pasta…"), "Ctrl+Shift+O", Command::OpenFolder, command);
                        menu_item(ui, t(lang, "Rename Workspace…", "Renomear pasta de trabalho…"), "", Command::RenameWorkspace, command);
                        ui.add_space(2.0);
                        ui.menu_button(t(lang, "Open Recent", "Abrir recente"), |ui| {
                            ui.set_min_width(300.0);
                            if recent_files.is_empty() && recent_folders.is_empty() {
                                ui.label(RichText::new(t(lang, "No recent items", "Nenhum item recente")).color(palette.fg_faint));
                            }
                            for file in recent_files.iter().take(10) {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    let label = util::trimmed_center(&format_relative(Path::new(file)), 58);
                                    if ui.add(egui::Button::new(label).frame(false).min_size(Vec2::new(232.0, 0.0))).clicked() {
                                        *command = Some(Command::OpenRecentFile(file.clone()));
                                        ui.close_menu();
                                    }
                                    if icon_button(ui, Icon::Close, 16.0, &palette, t(lang, "Remove from recent files", "Remover dos arquivos recentes")).clicked() {
                                        *command = Some(Command::ForgetRecent(file.clone(), false));
                                        ui.close_menu();
                                    }
                                });
                            }
                            if !recent_folders.is_empty() {
                                ui.separator();
                                for folder in recent_folders.iter().take(6) {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        let label = util::trimmed_center(&format_relative(Path::new(folder)), 58);
                                        if ui.add(egui::Button::new(label).frame(false).min_size(Vec2::new(232.0, 0.0))).clicked() {
                                            *command = Some(Command::OpenRecentFolder(folder.clone()));
                                            ui.close_menu();
                                        }
                                        if icon_button(ui, Icon::Close, 16.0, &palette, t(lang, "Remove from recent folders", "Remover das pastas recentes")).clicked() {
                                            *command = Some(Command::ForgetRecent(folder.clone(), true));
                                            ui.close_menu();
                                        }
                                    });
                                }
                            }
                            if !recent_files.is_empty() || !recent_folders.is_empty() {
                                ui.separator();
                                menu_item(ui, t(lang, "Clear Recent", "Limpar recentes"), "", Command::ClearRecent, command);
                            }
                        });
                        ui.separator();
                        menu_item(ui, t(lang, "Save", "Salvar"), "Ctrl+S", Command::Save, command);
                        menu_item(ui, t(lang, "Save As…", "Salvar como…"), "Ctrl+Shift+S", Command::SaveAs, command);
                        menu_item(ui, t(lang, "Save All", "Salvar tudo"), "", Command::SaveAll, command);
                        ui.separator();
                        menu_item(ui, t(lang, "Close Editor", "Fechar editor"), "Ctrl+W", Command::CloseTab, command);
                        menu_item(ui, t(lang, "Close Other Editors", "Fechar outros editores"), "", Command::CloseOthers, command);
                        menu_item(ui, t(lang, "Close All Files and Project", "Fechar todos os arquivos e projeto"), "", Command::CloseAll, command);
                        menu_item(ui, t(lang, "Close Project", "Fechar projeto"), "", Command::CloseProject, command);
                        ui.separator();
                        menu_item(ui, t(lang, "Settings…", "Configurações…"), "Ctrl+,", Command::OpenSettings, command);
                        menu_item(ui, t(lang, "Exit", "Sair"), "", Command::Exit, command);
                    });
                    if menu.inner.is_some() {
                        // Only a menu that is open in this frame has a rect:
                        // an old one would blur the editor after it closed.
                        menu_area_ids.push(menu.response.id.with("__menu"));
                    }

                    let menu = ui.menu_button(t(lang, "Edit", "Editar"), |ui| {
                        ui.set_min_width(240.0);
                        menu_item(ui, t(lang, "Command Palette…", "Paleta de comandos…"), "Ctrl+Shift+P", Command::CommandPalette, command);
                        menu_item(ui, t(lang, "Quick Open…", "Abrir rápido…"), "Ctrl+P", Command::QuickOpen, command);
                        ui.separator();
                        menu_item(ui, t(lang, "Find in Files…", "Localizar nos arquivos…"), "Ctrl+Shift+F", Command::FindInFiles, command);
                        menu_item(ui, t(lang, "Go to Line…", "Ir para linha…"), "Ctrl+G", Command::GoToLine, command);
                        ui.separator();
                        menu_item(ui, t(lang, "Toggle Line Comment", "Comentar linha"), "Ctrl+/", Command::ToggleComment, command);
                        menu_item(ui, t(lang, "CSS Design Tools…", "Ferramentas de design CSS…"), "Ctrl+Shift+D", Command::DesignTools, command);
                        menu_item(ui, t(lang, "Copy Path", "Copiar caminho"), "", Command::CopyPath, command);
                    });
                    if menu.inner.is_some() {
                        // Only a menu that is open in this frame has a rect:
                        // an old one would blur the editor after it closed.
                        menu_area_ids.push(menu.response.id.with("__menu"));
                    }

                    let menu = ui.menu_button(t(lang, "View", "Exibir"), |ui| {
                        ui.set_min_width(240.0);
                        menu_toggle(ui, t(lang, "Sidebar", "Barra lateral"), sidebar_active, "Ctrl+B", Command::ToggleSidebar, command);
                        menu_toggle(ui, t(lang, "Panel", "Painel"), panel_active, "Ctrl+J", Command::TogglePanel, command);
                        menu_toggle(ui, t(lang, "Live Preview", "Prévia ao vivo"), preview_active, "Ctrl+Alt+P", Command::TogglePreview, command);
                        ui.separator();
                        menu_item(ui, t(lang, "Word Wrap", "Quebra de linha"), "", Command::ToggleWordWrap, command);
                        menu_item(ui, t(lang, "Ghost Suggestions", "Sugestões fantasma"), "", Command::ToggleGhost, command);
                        menu_item(ui, t(lang, "Review the whole file", "Revisar o arquivo inteiro"), "Ctrl+Shift+G", Command::FileGhost, command);
                        ui.separator();
                        ui.menu_button(t(lang, "Theme", "Tema"), |ui| {
                            for name in theme::theme_names() {
                                let selected = theme_current == *name;
                                if ui
                                    .add(
                                        egui::Button::new(format!(
                                            "{} {}",
                                            if selected { "●" } else { "○" },
                                            theme_name(lang, name)
                                        ))
                                        .frame(false)
                                        .min_size(Vec2::new(190.0, 0.0)),
                                    )
                                    .clicked()
                                {
                                    *command = Some(Command::Theme((*name).to_owned()));
                                    ui.close_menu();
                                }
                            }
                        });
                        ui.separator();
                        menu_item(ui, t(lang, "Zoom In", "Aumentar zoom"), "Ctrl+=", Command::ZoomIn, command);
                        menu_item(ui, t(lang, "Zoom Out", "Diminuir zoom"), "Ctrl+-", Command::ZoomOut, command);
                        menu_item(ui, t(lang, "Reset Zoom", "Redefinir zoom"), "Ctrl+0", Command::ZoomReset, command);
                        menu_item(ui, t(lang, "Full Screen", "Tela cheia"), "F11", Command::ToggleFullscreen, command);
                    });
                    if menu.inner.is_some() {
                        // Only a menu that is open in this frame has a rect:
                        // an old one would blur the editor after it closed.
                        menu_area_ids.push(menu.response.id.with("__menu"));
                    }

                    for plugin in &plugins {
                        if let Some(title) = &plugin.manifest.menu_title {
                            ui.menu_button(title, |ui| {
                                ui.set_min_width(240.0);
                                for item in plugin.manifest.commands.iter().filter(|item| item.group.is_none()) {
                                    if ui.button(&item.title).clicked() {
                                        *command = Some(Command::RunPlugin(
                                            plugin.root.join(&item.script),
                                            item.args.clone(),
                                            None,
                                        ));
                                        ui.close_menu();
                                    }
                                }
                                for (index, item) in plugin.manifest.commands.iter().enumerate() {
                                    let Some(group) = &item.group else { continue };
                                    if plugin.manifest.commands[..index].iter().any(|previous| previous.group.as_ref() == Some(group)) {
                                        continue;
                                    }
                                    ui.menu_button(group, |ui| {
                                        egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                                            for item in plugin.manifest.commands.iter().filter(|item| item.group.as_ref() == Some(group)) {
                                                if ui.button(&item.title).clicked() {
                                                    *command = Some(Command::RunPlugin(
                                                        plugin.root.join(&item.script),
                                                        item.args.clone(),
                                                        None,
                                                    ));
                                                    ui.close_menu();
                                                }
                                            }
                                        });
                                    });
                                }
                            });
                        }
                    }

                    let menu = ui.menu_button(t(lang, "Run", "Executar"), |ui| {
                        ui.set_min_width(240.0);
                        menu_item(ui, t(lang, "Run Project", "Executar projeto"), "Ctrl+F5", Command::RunProject, command);
                        menu_item(ui, t(lang, "Compile Project", "Compilar projeto"), "Ctrl+Shift+B", Command::CompileProject, command);
                        menu_item(ui, t(lang, "Debug with AI", "Depurar com IA"), "", Command::DebugWithAi, command);
                        ui.separator();
                        menu_item(ui, t(lang, "Start Live Preview", "Iniciar prévia ao vivo"), "Ctrl+Alt+P", Command::StartPreview, command);
                        menu_item(ui, t(lang, "Reload Preview", "Recarregar prévia"), "F5", Command::ReloadPreview, command);
                        menu_item(ui, t(lang, "Open in Browser", "Abrir no navegador"), "", Command::OpenInBrowser, command);
                        ui.separator();
                        menu_item(ui, t(lang, "PHP server + Adminer", "Servidor PHP + Adminer"), "", Command::TogglePhpAdminer, command);
                        menu_item(ui, t(lang, "Import .sql as SQLite", "Importar .sql como SQLite"), "", Command::ImportSqlToSqlite, command);
                        ui.separator();
                        menu_item(ui, t(lang, "Toggle AI", "Alternar IA"), "", Command::ToggleAi, command);
                        menu_item(ui, t(lang, "Restart AI Server", "Reiniciar servidor de IA"), "", Command::RestartAi, command);
                    });
                    if menu.inner.is_some() {
                        // Only a menu that is open in this frame has a rect:
                        // an old one would blur the editor after it closed.
                        menu_area_ids.push(menu.response.id.with("__menu"));
                    }

                    let menu = ui.menu_button(t(lang, "Terminal", "Terminal"), |ui| {
                        ui.set_min_width(240.0);
                        menu_item(ui, t(lang, "Toggle Terminal", "Alternar terminal"), "Ctrl+`", Command::ToggleTerminal, command);
                        menu_item(ui, t(lang, "New Terminal", "Novo terminal"), "Ctrl+Shift+`", Command::NewTerminal, command);
                        menu_item(ui, t(lang, "Clear", "Limpar"), "", Command::ClearTerminal, command);
                    });
                    if menu.inner.is_some() {
                        // Only a menu that is open in this frame has a rect:
                        // an old one would blur the editor after it closed.
                        menu_area_ids.push(menu.response.id.with("__menu"));
                    }

                    let menu = ui.menu_button(t(lang, "Help", "Ajuda"), |ui| {
                        ui.set_min_width(240.0);
                        menu_item(ui, t(lang, "Welcome", "Boas-vindas"), "", Command::OpenAbout, command);
                        menu_item(ui, t(lang, "Keyboard Shortcuts", "Atalhos de teclado"), "", Command::OpenHelp, command);
                        menu_item(ui, t(lang, "About Kodemo", "Sobre o Kodemo"), "", Command::OpenAbout, command);
                    });
                    if menu.inner.is_some() {
                        // Only a menu that is open in this frame has a rect:
                        // an old one would blur the editor after it closed.
                        menu_area_ids.push(menu.response.id.with("__menu"));
                    }
        };

        TopBottomPanel::top("kodemo-menubar")
            .exact_height(35.0)
            .frame(Frame::NONE.fill(palette.titlebar))
            .show(ctx, |ui| {
                ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                ui.visuals_mut().widgets.inactive.bg_fill = Color32::TRANSPARENT;
                ui.visuals_mut().widgets.hovered.weak_bg_fill = palette.hover;
                ui.visuals_mut().widgets.hovered.bg_fill = palette.hover;
                ui.visuals_mut().widgets.active.weak_bg_fill = palette.panel_alt;
                ui.visuals_mut().widgets.active.bg_fill = palette.panel_alt;
                ui.horizontal_centered(|ui| {
                    // The gutter shrinks by the brand pill's own padding so the
                    // logo still starts 10 px from the window edge while the
                    // highlight around it keeps a visible left side.
                    ui.add_space(3.0);
                    // The brand block is measured instead of hard-coded: the
                    // old 77 px box was narrower than the logo plus "Kodemo"
                    // at this display size, so the label ran into the divider
                    // and the icon looked off-centre.
                    let label = "Kodemo";
                    let label_font = theme::display_font(13.0);
                    let label_width = if mini {
                        0.0
                    } else {
                        ui.painter()
                            .layout_no_wrap(label.to_owned(), label_font.clone(), palette.fg)
                            .size()
                            .x
                    };
                    // The highlight is a pill around the mark and the label,
                    // not a box that stops at their pixels: without a little
                    // padding on both sides the rounded corners cut into the
                    // logo and the last letter, which read as the sides of the
                    // hover being ignored. The padding also keeps the two ends
                    // of the pill symmetrical.
                    // Same 20 px box as the activity bar icons below, and
                    // 3 px gutter + 10 px pad puts the mark's centre at x = 23,
                    // the centre of the 46 px rail, so the brand icon sits in
                    // the same column as the sidebar icons.
                    let logo_size = 20.0;
                    let left_pad = 10.0;
                    let logo_gap = 6.0;
                    let right_pad = 7.0;
                    let brand_width = if mini {
                        left_pad + logo_size + right_pad + 2.0
                    } else {
                        left_pad + logo_size + logo_gap + label_width + right_pad
                    };
                    let (brand_rect, brand) = ui.allocate_exact_size(
                        Vec2::new(brand_width, 27.0),
                        Sense::click_and_drag(),
                    );
                    if brand.drag_started() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    if brand.double_clicked() {
                        let maximized = ui
                            .ctx()
                            .input(|i| i.viewport().maximized.unwrap_or(false));
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                    }
                    // A click on the mark or the label opens the window menu.
                    // A drag still moves the window, because a drag never
                    // counts as a click, so the two gestures do not fight.
                    let brand_menu_id = Id::new("kodemo-brand-menu");
                    if brand.clicked() {
                        ui.memory_mut(|memory| memory.toggle_popup(brand_menu_id));
                    }
                    let brand_menu = egui::popup::popup_below_widget(
                        ui,
                        brand_menu_id,
                        &brand,
                        egui::popup::PopupCloseBehavior::CloseOnClickOutside,
                        |ui| {
                            ui.set_min_width(190.0);
                            if ui.button(t(lang, "Settings", "Configurações")).clicked() {
                                crate::sound::click();
                                command = Some(Command::OpenSettings);
                                ui.memory_mut(|memory| memory.close_popup());
                            }
                            if ui.button(t(lang, "About Kodemo", "Sobre o Kodemo")).clicked() {
                                crate::sound::click();
                                command = Some(Command::OpenAbout);
                                ui.memory_mut(|memory| memory.close_popup());
                            }
                            ui.separator();
                            let maximized = ui
                                .ctx()
                                .input(|i| i.viewport().maximized.unwrap_or(false));
                            let maximize_label = if maximized {
                                t(lang, "Restore", "Restaurar")
                            } else {
                                t(lang, "Maximize", "Maximizar")
                            };
                            if ui.button(maximize_label).clicked() {
                                crate::sound::click();
                                ui.ctx().send_viewport_cmd(
                                    egui::ViewportCommand::Maximized(!maximized),
                                );
                                ui.memory_mut(|memory| memory.close_popup());
                            }
                            if ui.button(t(lang, "Minimize", "Minimizar")).clicked() {
                                crate::sound::click();
                                ui.ctx()
                                    .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                                ui.memory_mut(|memory| memory.close_popup());
                            }
                            ui.separator();
                            if ui
                                .button(t(lang, "Close Kodemo", "Fechar Kodemo"))
                                .clicked()
                            {
                                crate::sound::click();
                                command = Some(Command::Exit);
                                ui.memory_mut(|memory| memory.close_popup());
                            }
                        },
                    );
                    // Only while the menu is open this frame: its stored rect
                    // stays in memory after it closes, and blurring that rect
                    // would leave a hole over the editor.
                    if brand_menu.is_some() {
                        if let Some(rect) = ctx.memory(|m| m.area_rect(brand_menu_id)) {
                            crate::wallpaper::paint_popup_blur(
                                ctx,
                                &mut self.wallpaper,
                                self.settings.ui_blur,
                                self.settings.ui_opacity,
                                rect,
                                self.settings.ui_roundness as f32,
                            );
                        }
                    }
                    if brand.hovered() {
                        ui.painter()
                            .rect_filled(brand_rect, button_radius(ui), palette.hover);
                    }
                    let logo_rect = egui::Rect::from_center_size(
                        Pos2::new(brand_rect.left() + left_pad + logo_size * 0.5, brand_rect.center().y),
                        Vec2::splat(logo_size),
                    );
                    if let Some(texture) = &logo {
                        ui.painter().image(
                            texture.id(),
                            logo_rect,
                            egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        icons::draw_logo_mark(ui.painter(), logo_rect, palette.accent);
                    }
                    if !mini {
                        ui.painter().text(
                            Pos2::new(
                                brand_rect.left() + left_pad + logo_size + logo_gap,
                                brand_rect.center().y,
                            ),
                            Align2::LEFT_CENTER,
                            label,
                            label_font,
                            palette.fg,
                        );
                    }
                    // The divider is painted at a measured position so the
                    // gap after the label matches the 2 px gutter before the
                    // logo; the Separator widget's own spacing made the right
                    // margin several times wider than the left one.
                    let item_gap = ui.spacing().item_spacing.x;
                    ui.spacing_mut().item_spacing.x = 0.0;
                    // Two pixels past the pill's own padding keeps the divider
                    // the same distance from the label as before.
                    let divider_x = brand_rect.right() + 3.0;
                    ui.add_space((divider_x - ui.cursor().min.x).max(0.0));
                    ui.painter().vline(
                        divider_x.round() + 0.5,
                        ui.max_rect().y_range(),
                        ui.visuals().widgets.noninteractive.bg_stroke,
                    );
                    ui.add_space(6.0);
                    ui.spacing_mut().item_spacing.x = item_gap;

                    if mini {
                        let menu = ui.menu_button("☰", |ui| {
                            top_menus(ui, &mut command, &mut menu_area_ids);
                        });
                        if menu.inner.is_some() {
                        // Only a menu that is open in this frame has a rect:
                        // an old one would blur the editor after it closed.
                        menu_area_ids.push(menu.response.id.with("__menu"));
                    }
                    } else {
                        top_menus(ui, &mut command, &mut menu_area_ids);
                    }
                    // egui menus are drawn in the foreground layer, like the
                    // dialogs. The menu area keeps its rectangle in the
                    // memory, so the blurred wallpaper can go under it and the
                    // blur and transparency settings reach dropdowns too.
                    for area_id in &menu_area_ids {
                        if let Some(rect) = ctx.memory(|m| m.area_rect(*area_id)) {
                            crate::wallpaper::paint_popup_blur(
                                ctx,
                                &mut self.wallpaper,
                                self.settings.ui_blur,
                                self.settings.ui_opacity,
                                rect,
                                self.settings.ui_roundness as f32,
                            );
                        }
                    }
                    ui.add_space(8.0);
                    // Keep the CPU/RAM readout visible on laptop widths; the
                    // flexible search field gives up space first.
                    // The stats cluster sits at the left end of the right-hand
                    // group. Below this width the menus plus that group need
                    // more room than the bar has, which used to paint the
                    // readout on top of the last menu. Laptop widths still
                    // show it; only the minimum-width window hides it.
                    // The readout is part of the flexible title bar: with the
                    // menus collapsed there is room for it at every supported
                    // width, and the search field gives up its pixels first.
                    let show_stats = window_width >= 740.0;
                    // The search field is not tied to the menu breakpoints: it
                    // expands into every free pixel and simply disappears when
                    // even 64 px are no longer available.
                    if window_width >= 480.0 {
                        let run_width = title_run_width(ui, t(lang, "Run", "Executar"));
                        let show_energy = !tiny && window_width >= 1240.0;
                        // Include every right-side item in the reserve. If the
                        // search field can no longer fit, omit it instead of
                        // letting it slide under the CPU/RAM readout.
                        let right_reserve = if self.settings.custom_titlebar { 94.0 } else { 0.0 }
                            + 196.0
                            + run_width
                            + 12.0
                            + 46.0
                            + if show_energy { 44.0 } else { 0.0 }
                            + if show_stats { 129.0 } else { 0.0 }
                            + 32.0;
                        // The field takes every pixel the right-side cluster
                        // does not need; it only shrinks when the CPU/RAM
                        // readout would otherwise overlap it. The gutter keeps
                        // translated labels from touching the stats cluster.
                        let search_width = (ui.available_width() - right_reserve)
                            .clamp(0.0, ui.available_width());
                        if search_width >= 64.0 {
                            let (search_rect, search) = ui.allocate_exact_size(
                                Vec2::new(search_width, 22.0),
                                Sense::click(),
                            );
                            let search_fill = if search.hovered() {
                                palette.hover
                            } else {
                                palette.panel_alt
                            };
                            ui.painter().rect_filled(
                                search_rect,
                                (self.settings.ui_roundness as f32 * 0.7).max(2.0),
                                search_fill,
                            );
                            let glyph_rect = egui::Rect::from_center_size(
                                Pos2::new(search_rect.left() + 13.0, search_rect.center().y),
                                Vec2::splat(12.0),
                            );
                            icons::draw(
                                ui.painter(),
                                glyph_rect,
                                Icon::Search,
                                palette.fg_faint,
                                1.1,
                            );
                            let placeholder = if search_width < 175.0 {
                                t(lang, "Search  Ctrl+P", "Buscar  Ctrl+P")
                            } else {
                                t(lang, "Search files  Ctrl+P", "Buscar arquivos  Ctrl+P")
                            };
                            // Wide fields read better left-aligned after the
                            // glyph; narrow ones stay centred to save space.
                            let (anchor, align) = if search_width >= 300.0 {
                                (
                                    Pos2::new(search_rect.left() + 26.0, search_rect.center().y),
                                    Align2::LEFT_CENTER,
                                )
                            } else {
                                (search_rect.center(), Align2::CENTER_CENTER)
                            };
                            ui.painter().text(
                                anchor,
                                align,
                                placeholder,
                                FontId::proportional(11.0),
                                palette.fg_faint,
                            );
                            if search.clicked() {
                                open_quick_files = true;
                            }
                        }
                    }
                    // Right-to-left keeps the window controls anchored while
                    // the middle of the bar shrinks. Items disappear in order
                    // of importance as the window narrows.
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.settings.custom_titlebar {
                            let close = window_control_button(
                                ui,
                                WindowControl::Close,
                                &palette,
                                t(lang, "Close", "Fechar"),
                            );
                            if close.clicked() {
                                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                            let maximized = ui
                                .ctx()
                                .input(|i| i.viewport().maximized.unwrap_or(false));
                            let maximize = window_control_button(
                                ui,
                                if maximized {
                                    WindowControl::Restore
                                } else {
                                    WindowControl::Maximize
                                },
                                &palette,
                                if maximized {
                                    t(lang, "Restore", "Restaurar")
                                } else {
                                    t(lang, "Maximize", "Maximizar")
                                },
                            );
                            if maximize.clicked() {
                                ui.ctx()
                                    .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                            }
                            let minimize = window_control_button(
                                ui,
                                WindowControl::Minimize,
                                &palette,
                                t(lang, "Minimize", "Minimizar"),
                            );
                            if minimize.clicked() {
                                ui.ctx()
                                    .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            }
                            ui.add_space(4.0);
                        }
                        if title_icon_button(ui, Icon::Edit, false, &palette, t(lang, "CSS design tools", "Ferramentas de design CSS")).clicked() {
                            command = Some(Command::DesignTools);
                        }
                        if title_icon_button(ui, Icon::Settings, false, &palette, t(lang, "Settings", "Configurações")).clicked() {
                            command = Some(Command::OpenSettings);
                        }
                        if title_run_button(ui, &palette, t(lang, "Run", "Executar"), t(lang, "Run project  Ctrl+F5", "Executar projeto  Ctrl+F5")).clicked() {
                            command = Some(Command::RunProject);
                        }
                        if title_icon_button(ui, Icon::Preview, preview_active, &palette, t(lang, "Live Preview", "Prévia ao vivo")).clicked() {
                            toggle_preview = true;
                        }
                        if title_icon_button(ui, Icon::Panel, panel_active, &palette, t(lang, "Panel", "Painel")).clicked() {
                            toggle_panel = true;
                        }
                        if title_icon_button(ui, Icon::Sidebar, sidebar_active, &palette, t(lang, "Sidebar", "Barra lateral")).clicked() {
                            toggle_sidebar = true;
                        }
                        ui.add_space(10.0);
                        let ai_ready = matches!(ai_status, AiStatus::Ready);
                        let ai_text = if ai_ready {
                            t(lang, "AI", "IA")
                        } else if ai_status.is_busy() {
                            "…"
                        } else {
                            "AI"
                        };
                        let response = ui.label(
                            RichText::new(format!("● {ai_text}"))
                                .size(10.5)
                                .color(ai_color),
                        );
                        response.on_hover_text(ai_status.short());
                        if !tiny && window_width >= 1240.0 {
                            ui.add_space(6.0);
                            if energy_saver_button(
                                ui,
                                self.settings.energy_saver,
                                &palette,
                                t(
                                    lang,
                                    "Energy Saver — fewer animations, no AI ghost text, AMOLED black",
                                    "Economia de energia — menos animações, sem texto fantasma da IA, preto AMOLED",
                                ),
                            )
                            .clicked()
                            {
                                command = Some(Command::ToggleEnergySaver);
                            }
                        }
                        if show_stats {
                            ui.add_space(5.0);
                            let (stats_rect, stats) = ui
                                .allocate_exact_size(Vec2::new(108.0, 20.0), Sense::hover());
                            let cpu_icon = egui::Rect::from_center_size(
                                Pos2::new(stats_rect.left() + 7.0, stats_rect.center().y),
                                Vec2::splat(11.0),
                            );
                            icons::draw(ui.painter(), cpu_icon, Icon::Cpu, palette.fg_faint, 1.0);
                            ui.painter().text(
                                Pos2::new(stats_rect.left() + 15.0, stats_rect.center().y),
                                Align2::LEFT_CENTER,
                                format!("{:.0}%", self.proc_stats.cpu_percent),
                                FontId::proportional(10.0),
                                palette.fg_faint,
                            );
                            let memory_icon = egui::Rect::from_center_size(
                                Pos2::new(stats_rect.left() + 55.0, stats_rect.center().y),
                                Vec2::splat(11.0),
                            );
                            icons::draw(
                                ui.painter(),
                                memory_icon,
                                Icon::Memory,
                                palette.fg_faint,
                                1.0,
                            );
                            ui.painter().text(
                                Pos2::new(stats_rect.left() + 63.0, stats_rect.center().y),
                                Align2::LEFT_CENTER,
                                format!("{:.0} MB", self.proc_stats.memory_mb),
                                FontId::proportional(10.0),
                                palette.fg_faint,
                            );
                            stats.on_hover_text(t(
                                lang,
                                "CPU and memory used by all Kodemo processes and their subprocesses (summed from /proc)",
                                "CPU e memória usados por todos os processos do Kodemo e seus subprocessos (somados de /proc)",
                            ));
                        }
                    });
                });
                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() - 0.5,
                    Stroke::new(1.0_f32, palette.border),
                );
            });

        if open_quick_files {
            self.open_quick(true);
        }
        if toggle_sidebar {
            crate::sound::slide();
            self.show_sidebar = !self.show_sidebar;
        }
        if toggle_panel {
            self.show_panel = !self.show_panel;
        }
        if toggle_preview {
            self.pending_command = Some(Command::TogglePreview);
        }
        if let Some(command) = command {
            self.pending_command = Some(command);
        }
    }

    /// Focus Mode: decide which auto-hidden pieces show this frame. A piece
    /// appears when the pointer reaches the screen edge that owns it and
    /// stays while the pointer is inside its shown area, so it never flickers
    /// while the user moves across it.
    fn update_focus_reveals(&mut self, ctx: &egui::Context) {
        if !self.settings.focus_mode {
            self.focus_left_reveal = true;
            self.focus_right_reveal = true;
            self.focus_tabs_reveal = true;
            self.focus_status_reveal = true;
            return;
        }
        let pointer = ctx.input(|i| i.pointer.interact_pos());
        let screen = ctx.screen_rect();
        let Some(p) = pointer else {
            self.focus_left_reveal = false;
            self.focus_right_reveal = false;
            self.focus_status_reveal = false;
            return;
        };
        let left_zone = 46.0
            + self
                .sidebar_target_width()
                .min((screen.width() - 160.0).max(150.0));
        self.focus_left_reveal =
            p.x <= 6.0 || (self.focus_left_reveal && p.x <= left_zone);
        let right_width = self.preview_width.max(self.php_width).clamp(280.0, 980.0);
        self.focus_right_reveal = p.x >= screen.right() - 6.0
            || (self.focus_right_reveal && p.x >= screen.right() - right_width);
        self.focus_status_reveal = p.y >= screen.bottom() - 6.0
            || (self.focus_status_reveal && p.y >= screen.bottom() - 23.0);
    }

    fn focus_preview_open(&self) -> bool {
        self.show_preview && (!self.settings.focus_mode || self.focus_right_reveal)
    }

    fn focus_php_open(&self) -> bool {
        self.show_php_admin && (!self.settings.focus_mode || self.focus_right_reveal)
    }

    fn show_statusbar(&mut self, ctx: &egui::Context) {
        let lang = self.lang();
        let palette = self.palette.clone();
        let (line, col) = self
            .active_doc()
            .map(|doc| util::byte_line_col(&doc.text, util::char_to_byte(&doc.text, doc.cursor_char)))
            .unwrap_or((1, 1));
        let language = self
            .active_doc()
            .map(|doc| doc.language.display())
            .unwrap_or("—");
        let branch = if self.git.branch.is_empty() {
            "main".to_owned()
        } else {
            self.git.branch.clone()
        };
        let ai_status = self.ai.status.clone();
        let ai_color = match &ai_status {
            AiStatus::Ready => palette.success,
            AiStatus::Thinking
            | AiStatus::StartingServer
            | AiStatus::DownloadingModel => palette.warning,
            AiStatus::Unavailable(_) => palette.error,
            AiStatus::Off => palette.fg_faint,
        };
        let status_text = self.status_text();
        let ai_short = match &ai_status {
            AiStatus::Ready => t(lang, "AI ready", "IA pronta"),
            AiStatus::Thinking => t(lang, "Qwen thinking…", "Qwen pensando…"),
            AiStatus::StartingServer => t(lang, "Starting Qwen…", "Iniciando Qwen…"),
            AiStatus::DownloadingModel => {
                t(lang, "Downloading Qwen…", "Baixando Qwen…")
            }
            AiStatus::Off => t(lang, "AI off", "IA desligada"),
            AiStatus::Unavailable(_) => t(lang, "AI unavailable", "IA indisponível"),
        };
        let ai_elapsed = self
            .ai
            .elapsed()
            .map(|elapsed| format!(" {:.1}s", elapsed.as_secs_f32()))
            .unwrap_or_default();
        let ai_label = format!("● {ai_short}{ai_elapsed}");
        let mut command = None;

        TopBottomPanel::bottom("kodemo-statusbar")
            .exact_height(23.0)
            .frame(Frame::NONE.fill(palette.statusbar))
            .show(ctx, |ui| {
                let fg = if palette.dark { Color32::from_gray(230) } else { Color32::from_rgb(245, 245, 245) };
                // Hairline over the status bar separates it from the editor
                // without a heavy divider (Bootstrap-style chrome).
                let status_rect = ui.max_rect();
                ui.painter().hline(
                    status_rect.x_range(),
                    status_rect.top() + 0.5,
                    Stroke::new(1.0_f32, palette.border),
                );
                ui.horizontal_centered(|ui| {
                    ui.add_space(6.0);
                    inline_icon(ui, Icon::Branch, 15.0, fg);
                    let branch_response = ui.label(
                        RichText::new(branch).size(11.0).color(fg),
                    );
                    branch_response.on_hover_text(t(lang, "Current Git branch", "Branch Git atual"));
                    if inline_icon_button(ui, Icon::Refresh, 17.0, fg, t(lang, "Refresh source control", "Atualizar controle de código")).clicked() {
                        self.refresh_git();
                    }
                    ui.add_space(6.0);
                    if let Some((text, _)) = &status_text {
                        ui.label(RichText::new(text).size(11.0).color(fg));
                    } else {
                        let errors = self.problems.iter().filter(|p| !p.warning).count();
                        let warnings = self.problems.iter().filter(|p| p.warning).count();
                        inline_icon(ui, Icon::Error, 14.0, fg);
                        ui.label(RichText::new(errors.to_string()).size(11.0).color(fg));
                        ui.add_space(4.0);
                        inline_icon(ui, Icon::Warning, 14.0, fg);
                        ui.label(RichText::new(warnings.to_string()).size(11.0).color(fg));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Right-aligned labels do not wrap; drop the least
                        // important ones on narrow windows so the AI status is
                        // never clipped at the edge.
                        let wide = ctx.screen_rect().width() >= 900.0;
                        // The elapsed counter is the first thing to go on a
                        // narrow window; it kept the label clipped at the edge.
                        let ai_text = if wide {
                            ai_label.clone()
                        } else {
                            format!("● {ai_short}")
                        };
                        ui.add_space(6.0);
                        if ui.add(egui::Button::new(RichText::new(ai_text).size(10.5).color(ai_color)).frame(false)).on_hover_text(match &ai_status {
                            AiStatus::Unavailable(err) => err.as_str(),
                            _ => t(lang, "Local Qwen completions", "Conclusões locais do Qwen"),
                        }).clicked() {
                            command = Some(Command::SetActivity(Activity::Ai));
                        }
                        ui.add_space(8.0);
                        ui.label(RichText::new(format!("Ln {line}, Col {col}")).size(11.0).color(fg));
                        if wide {
                            ui.add_space(8.0);
                            ui.label(RichText::new(language).size(11.0).color(fg));
                            ui.add_space(8.0);
                            ui.label(RichText::new("UTF-8").size(11.0).color(fg));
                            ui.add_space(8.0);
                            ui.label(RichText::new(format!("Spaces: {}", self.settings.tab_size)).size(11.0).color(fg));
                        }
                        ui.add_space(8.0);
                        if inline_icon_button(ui, Icon::Settings, 18.0, fg, t(lang, "Settings", "Configurações")).clicked() {
                            command = Some(Command::OpenSettings);
                        }
                    });
                });
            });
        if let Some(command) = command {
            self.pending_command = Some(command);
        }
    }
}

impl KodemoApp {
    fn show_activity_bar(&mut self, ui: &mut Ui) {
        let palette = self.palette.clone();
        let lang = self.lang();
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.add_space(5.0);
        let activities = [
            Activity::Explorer,
            Activity::Search,
            Activity::Git,
            Activity::Extensions,
            Activity::Ai,
        ];
        let mut selected = None;
        for activity in activities {
            let active = self.activity == activity && self.show_sidebar;
            let response = activity_button(
                ui,
                activity.icon(),
                active,
                &palette,
                activity.title(lang),
            );
            if response.clicked() {
                selected = Some(activity);
            }
        }
        ui.add_space((ui.available_height() - 92.0).max(0.0));
        if activity_button(
            ui,
            Icon::Settings,
            false,
            &palette,
            t(lang, "Settings", "Configurações"),
        )
        .clicked()
        {
            crate::sound::click();
            self.pending_command = Some(Command::OpenSettings);
        }
        if activity_button(
            ui,
            Icon::Account,
            false,
            &palette,
            t(lang, "About Kodemo", "Sobre o Kodemo"),
        )
        .clicked()
        {
            crate::sound::click();
            self.about_open = true;
        }
        if let Some(activity) = selected {
            crate::sound::slide();
            if self.activity == activity && self.show_sidebar {
                self.show_sidebar = false;
            } else {
                self.activity = activity;
                self.show_sidebar = true;
                if activity == Activity::Git {
                    self.refresh_git();
                }
                if activity == Activity::Search {
                    self.search.focus = true;
                }
            }
        }
    }

    /// One frame of a panel slide, as a fraction of the whole travel.
    ///
    /// The step follows the smoothed frame time, not the raw one, so the edge
    /// moves the same distance on every frame: a late frame does not make the
    /// panel jump and an early one does not make it crawl. On a 60 Hz screen
    /// the travel takes about 13 frames, on 120 Hz about 26 frames of half the
    /// size, so the slide always matches the display.
    fn slide_step(&self) -> f32 {
        if !self.settings.animations_enabled() {
            return 1.0;
        }
        (self.frame_period() / SLIDE_SECONDS).clamp(0.0, 1.0)
    }

    /// The display's frame period: the median of the recent frame times.
    ///
    /// A mean would follow the outliers (a busy frame, a compositor catch-up)
    /// and make the slide speed up and slow down. The median ignores them and
    /// still follows a 60, 120 or 144 Hz screen.
    fn frame_period(&self) -> f32 {
        let mut times = self.frame_times;
        times.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        times[times.len() / 2]
    }

    /// Sidebar width for the current activity. The AI assistant is allowed to
    /// be wider so its pickers and chat bubbles do not wrap on every word.
    fn sidebar_target_width(&self) -> f32 {
        if self.activity == Activity::Ai {
            self.settings.ai_sidebar_width
        } else {
            self.settings.sidebar_width
        }
    }

    fn set_sidebar_target_width(&mut self, width: f32) {
        if self.activity == Activity::Ai {
            self.settings.ai_sidebar_width = width;
        } else {
            self.settings.sidebar_width = width;
        }
    }

    fn show_sidebar(&mut self, ctx: &egui::Context) {
        let palette = self.palette.clone();
        let step = self.slide_step();
        let open = self.show_sidebar
            && (!self.settings.focus_mode || self.focus_left_reveal);
        let target = if open { 1.0 } else { 0.0 };
        let progress = advance_slide(&mut self.sidebar_slide, target, step);
        let t = slide_ease(progress, open);
        if t <= 0.001 {
            return;
        }
        let animating = progress != target;
        if animating {
            // One repaint per display frame keeps the slide on the screen's
            // own refresh rate instead of egui's coarse 16 ms timer.
            ctx.request_repaint();
        }
        // An explicit edge handle is more reliable than relying on the
        // side-panel splitter, which can be overpainted by the content child.
        if !animating && open && !self.overlay_open(ctx) {
            let edge = 46.0 + self
                .sidebar_target_width()
                .min((ctx.screen_rect().width() - 160.0).max(150.0));
            let pointer = ctx.input(|i| i.pointer.interact_pos());
            let over_edge = pointer
                .map(|p| (p.x - edge).abs() <= 4.0 && p.y > 34.0)
                .unwrap_or(false);
            if self.sidebar_resizing {
                if ctx.input(|i| i.pointer.primary_down()) {
                    if let Some(p) = pointer {
                        let width = (p.x - 46.0)
                            .clamp(150.0, 520.0_f32.min((ctx.screen_rect().width() - 120.0).max(150.0)));
                        if (width - self.sidebar_target_width()).abs() > 0.5 {
                            self.set_sidebar_target_width(width);
                            self.settings_dirty = true;
                        }
                    }
                } else {
                    self.sidebar_resizing = false;
                }
            } else if over_edge && ctx.input(|i| i.pointer.primary_pressed()) {
                self.sidebar_resizing = true;
            }
            if over_edge || self.sidebar_resizing {
                ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
        }
        let max_width = (ctx.screen_rect().width() - 120.0).clamp(150.0, 520.0);
        let full_width = self.sidebar_target_width().clamp(150.0_f32.min(max_width), max_width);
        let width = (full_width * t).max(1.0);
        let id = if animating {
            Id::new("kodemo-sidebar-anim")
        } else {
            Id::new("kodemo-sidebar")
        };
        let panel = SidePanel::left(id)
            .exact_width(width)
            .resizable(false)
            .frame(Frame::NONE.fill(palette.panel))
            .show_separator_line(true);
        let _panel = panel.show(ctx, |ui| {
            let clip = ui.clip_rect().intersect(ui.max_rect());
            // While sliding, keep the old target width so the contents do not
            // reflow every frame. Once settled, follow the width egui actually
            // gives the panel so dragging the splitter reflows it immediately.
            let content_width = if animating {
                full_width
            } else {
                ui.available_width().max(1.0)
            };
            let content_rect = egui::Rect::from_min_size(
                ui.min_rect().min,
                Vec2::new(content_width, ui.available_height().max(1.0)),
            );
            let mut content = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(content_rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            content.set_clip_rect(clip);
            content.set_min_width(content_width);
            self.sidebar_visible_width = content_width;
            self.show_sidebar_content(&mut content);
        });
    }

    fn show_sidebar_content(&mut self, ui: &mut Ui) {
        let palette = self.palette.clone();
        let lang = self.lang();
        let title = self.activity.title(lang);
        let pad = sidebar_pad(ui);
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(pad);
            ui.label(
                RichText::new(title)
                    .size(10.5)
                    .strong()
                    .color(palette.fg_muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space((pad * 0.5).max(4.0));
                match self.activity {
                    Activity::Explorer => {
                        if small_icon_button(ui, Icon::Refresh, &palette, t(lang, "Refresh", "Atualizar")).clicked() {
                            self.pending_explorer = Some(ExplorerIntent::Action(ExplorerAction::Refresh));
                        }
                        if small_icon_button(ui, Icon::Collapse, &palette, t(lang, "Collapse folders", "Recolher pastas")).clicked() {
                            self.explorer.expanded.clear();
                            self.explorer.refresh();
                        }
                        if small_icon_button(ui, Icon::Folder, &palette, t(lang, "New folder", "Nova pasta")).clicked() {
                            self.pending_explorer = Some(ExplorerIntent::Action(ExplorerAction::NewFolder(self.explorer.selected_parent())));
                        }
                        if small_icon_button(ui, Icon::Plus, &palette, t(lang, "New file", "Novo arquivo")).clicked() {
                            self.pending_explorer = Some(ExplorerIntent::Action(ExplorerAction::NewFile(self.explorer.selected_parent())));
                        }
                    }
                    Activity::Search => {
                        if small_icon_button(ui, Icon::Refresh, &palette, t(lang, "Search again", "Pesquisar novamente")).clicked() {
                            self.search.last_started.clear();
                            self.search.rx = None;
                            self.start_search();
                        }
                    }
                    Activity::Git => {
                        if small_icon_button(ui, Icon::Refresh, &palette, t(lang, "Refresh", "Atualizar")).clicked() {
                            self.git.loaded_for = None;
                            self.refresh_git();
                        }
                    }
                    Activity::Ai => {
                        if small_icon_button(ui, Icon::Settings, &palette, t(lang, "AI settings", "Configurações de IA")).clicked() {
                            self.pending_command = Some(Command::OpenSettings);
                        }
                    }
                    Activity::Extensions => {}
                }
            });
        });
        ui.add_space(4.0);
        ui.painter().hline(
            ui.max_rect().x_range(),
            ui.cursor().top(),
            Stroke::new(1.0_f32, palette.border),
        );
        ui.add_space(2.0);
        match self.activity {
            Activity::Explorer => self.show_explorer_panel(ui),
            Activity::Search => self.show_search_panel(ui),
            Activity::Git => self.show_git_panel(ui),
            Activity::Extensions => self.show_extensions_panel(ui),
            Activity::Ai => self.show_ai_panel(ui),
        }
    }

    fn show_explorer_panel(&mut self, ui: &mut Ui) {
        let palette = self.palette.clone();
        let lang = self.lang();
        let show_hidden = self.settings.show_hidden;
        let active = self.active_path();
        let pad = sidebar_pad(ui);
        let keyboard_enabled = self.show_sidebar
            && !self.overlay_open(ui.ctx())
            && !self.design_open
            && self.missing_tool.is_none()
            && (self.update_dismissed || self.update_available.is_none())
            && ui.memory(|memory| memory.top_modal_layer().is_none());
        let mut action = None;
        let scroll_height = (ui.available_height() - 30.0).max(60.0);
        ScrollArea::vertical()
            .id_salt("kodemo-explorer")
            .auto_shrink([false, false])
            .max_height(scroll_height)
            .show(ui, |ui| {
                ui.add_space(2.0);
                action = self.explorer.show(
                    ui,
                    &palette,
                    lang,
                    show_hidden,
                    active.as_deref(),
                    pad,
                    &self.plugins,
                    keyboard_enabled,
                );
                ui.add_space(10.0);
            });
        if let Some(action) = action {
            self.pending_explorer = Some(ExplorerIntent::Action(action));
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                let hidden = ui.selectable_label(
                    show_hidden,
                    RichText::new(t(lang, "Hidden files", "Arquivos ocultos")).size(10.5),
                );
                if hidden.clicked() {
                    self.pending_explorer =
                        Some(ExplorerIntent::Action(ExplorerAction::ToggleHidden));
                }
            });
            ui.add_space(3.0);
            ui.painter().hline(
                ui.max_rect().x_range(),
                ui.cursor().top(),
                Stroke::new(1.0_f32, palette.border),
            );
            ui.add_space(1.0);
        });
    }

    fn show_search_panel(&mut self, ui: &mut Ui) {
        let palette = self.palette.clone();
        let lang = self.lang();
        let pad = sidebar_pad(ui).round() as i8;
        let mut open = None;
        // One symmetric gutter on both sides keeps the field, the filter
        // row and the result rows the same distance from each edge.
        Frame::NONE
            .inner_margin(Margin {
                left: pad,
                right: pad,
                top: 6,
                bottom: 0,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
        // Added directly in the vertical flow (not inside a horizontal row)
        // so it takes the full inner width and leaves the same gutter on
        // both sides as the results below.
        let response = ui.add(
            TextEdit::multiline(&mut self.search.query)
                .id_salt("kodemo-search-query")
                .hint_text(t(lang, "Search in files", "Pesquisar nos arquivos"))
                .font(FontId::proportional(12.5))
                .desired_width(ui.available_width())
                .desired_rows(1)
                .margin(Margin::symmetric(7, 5)),
        );
        if self.search.focus {
            response.request_focus();
            self.search.focus = false;
        }
        if response.changed() {
            // Keep it a single search term even though the widget wraps.
            if self.search.query.contains('\n') {
                self.search.query = self.search.query.replace('\n', " ");
            }
            self.search.last_started.clear();
            self.search.rx = None;
            self.search.searching = false;
            self.start_search();
        }
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.search.case_sensitive, RichText::new("Aa").size(10.5))
                .on_hover_text(t(lang, "Match case", "Diferenciar maiúsculas"))
                .clicked()
            {
                self.search.case_sensitive = !self.search.case_sensitive;
                self.search.last_started.clear();
                self.start_search();
            }
            if ui
                .selectable_label(self.search.whole_word, RichText::new("ab").size(10.5))
                .on_hover_text(t(lang, "Whole word", "Palavra inteira"))
                .clicked()
            {
                self.search.whole_word = !self.search.whole_word;
                self.search.last_started.clear();
                self.start_search();
            }
            ui.add_space(4.0);
            if self.search.searching {
                ui.spinner();
                ui.label(
                    RichText::new(t(lang, "Searching…", "Pesquisando…"))
                        .size(10.5)
                        .color(palette.fg_faint),
                );
            } else if !self.search.hits.is_empty() {
                ui.label(
                    RichText::new(format!(
                        "{} {}",
                        self.search.hits.len(),
                        t(lang, "results", "resultados")
                    ))
                    .size(10.5)
                    .color(palette.fg_faint),
                );
            }
        });
        ui.add_space(4.0);
        ui.separator();
        let root = self.workspace();
        let hits = self.search.hits.clone();
        let lang = self.lang();
        ScrollArea::vertical()
            .id_salt("kodemo-search-results")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.search.query.trim().is_empty() {
                    ui.add_space(18.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(t(
                                lang,
                                "Type to search every file in the workspace.",
                                "Digite para pesquisar em todos os arquivos do workspace.",
                            ))
                            .size(11.5)
                            .color(palette.fg_faint),
                        );
                    });
                    return;
                }
                if hits.is_empty() && !self.search.searching {
                    ui.add_space(14.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(t(lang, "No results", "Nenhum resultado"))
                                .size(11.5)
                                .color(palette.fg_faint),
                        );
                    });
                    return;
                }
                let mut last_path: Option<&Path> = None;
                for hit in &hits {
                    let is_new = last_path != Some(hit.path.as_path());
                    last_path = Some(hit.path.as_path());
                    if is_new {
                        let relative = root
                            .as_deref()
                            .and_then(|r| hit.path.strip_prefix(r).ok())
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_else(|| hit.path.display().to_string());
                        ui.add_space(5.0);
                        ui.horizontal(|ui| {
                            let name = hit
                                .path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("file");
                            ui.label(
                                RichText::new(name)
                                    .size(11.5)
                                    .strong()
                                    .color(palette.fg),
                            );
                            ui.label(
                                RichText::new(util::shorten_path(Path::new(&relative), 38))
                                    .size(9.8)
                                    .color(palette.fg_faint),
                            );
                        });
                    }
                    let label = format!("{}:{}  {}", hit.line, hit.column, hit.text);
                    let selected = false;
                    let response = result_row(
                        ui,
                        selected,
                        &label,
                        "",
                        &palette,
                        0.0,
                    );
                    if response.clicked() {
                        open = Some((hit.path.clone(), hit.line));
                    }
                }
                ui.add_space(10.0);
            });
            });
        if let Some((path, line)) = open {
            self.pending_open = Some((path, Some(line)));
        }
    }

    fn show_git_panel(&mut self, ui: &mut Ui) {
        if self.git.loaded_for.is_none() {
            self.refresh_git();
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let root = self.workspace();
        let pad = sidebar_pad(ui);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(pad);
            let branch = if self.git.branch.is_empty() {
                "—".to_owned()
            } else {
                self.git.branch.clone()
            };
            inline_icon(ui, Icon::Branch, 16.0, palette.fg_muted);
            ui.label(
                RichText::new(branch)
                    .size(12.0)
                    .strong()
                    .color(palette.fg),
            );
        });
        ui.add_space(4.0);
        if let Some(err) = &self.git.error {
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.add_space(pad);
                ui.label(RichText::new(err).size(11.0).color(palette.fg_faint));
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(t(lang, "Initialize repository", "Iniciar repositório"))
                                .color(palette.accent_fg)
                                .size(11.0),
                        )
                        .fill(palette.accent)
                        .corner_radius(button_radius(ui)),
                    )
                    .clicked()
                {
                    if let Some(root) = &root {
                        let _ = std::process::Command::new("git")
                            .arg("-C")
                            .arg(root)
                            .arg("init")
                            .output();
                        self.git.loaded_for = None;
                        self.refresh_git();
                    }
                }
            });
            return;
        }
        if self.git.changes.is_empty() {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                inline_icon(ui, Icon::Check, 24.0, palette.success);
                ui.label(
                    RichText::new(t(
                        lang,
                        "No changes in the working tree.",
                        "Nenhuma alteração no diretório de trabalho.",
                    ))
                    .size(11.0)
                    .color(palette.fg_faint),
                );
            });
            return;
        }
        ui.add_space(4.0);
        ui.separator();
        let changes = self.git.changes.clone();
        let mut open = None;
        ScrollArea::vertical()
            .id_salt("kodemo-git-changes")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (status, path) in &changes {
                    let code = status.trim();
                    let color = match code {
                        "D" => palette.error,
                        "A" | "??" => palette.success,
                        "M" | "R" => palette.warning,
                        _ => palette.fg_muted,
                    };
                    let (rect, response) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 23.0),
                        Sense::click(),
                    );
                    if response.hovered() {
                        ui.painter()
                            .rect_filled(rect, button_radius(ui), palette.hover);
                    }
                    ui.painter().text(
                        Pos2::new(rect.left() + pad, rect.center().y),
                        Align2::LEFT_CENTER,
                        code,
                        FontId::monospace(10.5),
                        color,
                    );
                    ui.painter().text(
                        Pos2::new(rect.left() + pad + 24.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        util::trimmed_center(path, 46),
                        FontId::proportional(11.5),
                        palette.fg_muted,
                    );
                    if response.clicked() {
                        if let Some(root) = &root {
                            open = Some(root.join(path));
                        }
                    }
                }
            });
        if let Some(path) = open {
            self.pending_open = Some((path, None));
        }
    }

    fn show_extensions_panel(&mut self, ui: &mut Ui) {
        let palette = self.palette.clone();
        let lang = self.lang();
        let pad = sidebar_pad(ui);
        let extensions = [
            (
                Icon::Code,
                t(lang, "Rust", "Rust"),
                t(lang, "Syntax highlighting, bracket matching and snippets.", "Realce de sintaxe, pareamento de colchetes e snippets."),
            ),
            (
                Icon::Globe,
                t(lang, "Web essentials", "Essenciais da web"),
                t(lang, "HTML, CSS, JavaScript and the live preview bridge.", "HTML, CSS, JavaScript e a ponte de prévia ao vivo."),
            ),
            (
                Icon::File,
                t(lang, "Python", "Python"),
                t(lang, "Indentation-aware highlighting and docstrings.", "Realce com consciência de indentação e docstrings."),
            ),
            (
                Icon::Sparkle,
                t(lang, "Kodemo AI", "Kodemo IA"),
                t(lang, "Offline Qwen completion through llama.cpp.", "Conclusão Qwen offline via llama.cpp."),
            ),
        ];
        ScrollArea::vertical()
            .id_salt("kodemo-extensions")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(9.0);
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    ui.label(
                        RichText::new(t(lang, "Built in", "Integradas"))
                            .size(10.0)
                            .color(palette.fg_faint),
                    );
                });
                ui.add_space(5.0);
                for (icon, name, description) in extensions {
                    ui.add_space(4.0);
                    Frame::NONE
                        .fill(palette.panel_alt)
                        .corner_radius(button_radius(ui))
                        .outer_margin(Margin::symmetric(pad as i8, 0))
                        .inner_margin(Margin::symmetric(10, 9))
                        .show(ui, |ui| {
                            ui.horizontal_top(|ui| {
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::splat(26.0),
                                    Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    rect,
                                    button_radius(ui),
                                    theme::alpha(palette.accent, 30),
                                );
                                icons::draw(
                                    ui.painter(),
                                    egui::Rect::from_center_size(
                                        rect.center(),
                                        Vec2::splat(15.0),
                                    ),
                                    icon,
                                    palette.accent,
                                    1.2,
                                );
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(name)
                                            .size(11.5)
                                            .strong()
                                            .color(palette.fg),
                                    );
                                    ui.label(
                                        RichText::new(description)
                                            .size(10.3)
                                            .color(palette.fg_faint),
                                    );
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new(t(lang, "Built-in · enabled", "Integrada · ativa"))
                                            .size(9.5)
                                            .color(palette.success),
                                    );
                                });
                            });
                        });
                }
                if !self.plugins.is_empty() {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.add_space(pad);
                        ui.label(
                            RichText::new(t(lang, "Plugins", "Plugins"))
                                .size(10.0)
                                .color(palette.fg_faint),
                        );
                    });
                    ui.add_space(5.0);
                    for plugin in self.plugins.clone() {
                        ui.add_space(4.0);
                        Frame::NONE
                            .fill(palette.panel_alt)
                            .corner_radius(6.0)
                            .outer_margin(Margin::symmetric(pad as i8, 0))
                            .inner_margin(Margin::symmetric(10, 9))
                            .show(ui, |ui| {
                                ui.horizontal_top(|ui| {
                                    let (rect, _) = ui.allocate_exact_size(
                                        Vec2::splat(26.0),
                                        Sense::hover(),
                                    );
                                    ui.painter().rect_filled(
                                        rect,
                                        5.0,
                                        theme::alpha(palette.accent, 30),
                                    );
                                    icons::draw(
                                        ui.painter(),
                                        egui::Rect::from_center_size(
                                            rect.center(),
                                            Vec2::splat(15.0),
                                        ),
                                        Icon::Extensions,
                                        palette.accent,
                                        1.2,
                                    );
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} {}",
                                                plugin.manifest.name,
                                                plugin.manifest.version,
                                            ))
                                            .size(11.5)
                                            .strong()
                                            .color(palette.fg),
                                        );
                                        if !plugin.manifest.description.is_empty() {
                                            ui.label(
                                                RichText::new(plugin.manifest.description.as_str())
                                                    .size(10.3)
                                                    .color(palette.fg_faint),
                                            );
                                        }
                                        ui.label(
                                            RichText::new(t(
                                                lang,
                                                "Plugin · enabled",
                                                "Plugin · ativo",
                                            ))
                                            .size(9.5)
                                            .color(palette.success),
                                        );
                                    });
                                });
                            });
                    }
                }
                ui.add_space(10.0);
            });
    }

    fn show_ai_panel(&mut self, ui: &mut Ui) {
        let palette = self.palette.clone();
        let lang = self.lang();
        let pad = sidebar_pad(ui);
        // On short windows the explainer card and footer would push the
        // composer (and its Send button) below the visible sidebar.
        let compact_panel = ui.available_height() < 620.0;
        let status = self.ai.status.clone();
        let detected_language = self
            .ai
            .detected_language()
            .or_else(|| self.active_doc().map(|doc| doc.language))
            .map(|language| language.display())
            .unwrap_or("—");
        let suggestion = self.ai.suggestion.clone();
        let (status_color, status_text) = match &status {
            AiStatus::Ready => (palette.success, t(lang, "Ready", "Pronta").to_owned()),
            AiStatus::Thinking => (palette.warning, t(lang, "Thinking…", "Pensando…").to_owned()),
            AiStatus::StartingServer => (
                palette.warning,
                t(lang, "Starting llama.cpp…", "Iniciando llama.cpp…").to_owned(),
            ),
            AiStatus::DownloadingModel => (
                palette.warning,
                t(lang, "Downloading Qwen 0.5B…", "Baixando Qwen 0.5B…").to_owned(),
            ),
            AiStatus::Off => (palette.fg_faint, t(lang, "Off", "Desligada").to_owned()),
            AiStatus::Unavailable(_) => (
                palette.error,
                t(lang, "Unavailable", "Indisponível").to_owned(),
            ),
        };
        let elapsed = self.ai.elapsed();
        let elapsed_text = elapsed
            .map(|value| format!(" · {:.1}s", value.as_secs_f32()))
            .unwrap_or_default();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(pad);
            ui.label(
                RichText::new(format!("● {status_text}{elapsed_text}"))
                    .size(11.5)
                    .color(status_color),
            );
            if status.is_busy() {
                ui.spinner();
            }
        });
        if status.is_busy() {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                let width = (ui.available_width() - pad).max(40.0);
                ui.add(
                    egui::ProgressBar::new(0.35)
                        .desired_width(width)
                        .animate(true)
                        .fill(palette.accent),
                );
            });
        }
        ui.add_space(6.0);
        Frame::NONE
            .fill(palette.panel_alt)
            .corner_radius(button_radius(ui))
            .outer_margin(Margin::symmetric(pad as i8, 0))
            .inner_margin(Margin::symmetric(10, 9))
            .show(ui, |ui| {
                if compact_panel {
                    // One line keeps the model/endpoint visible without
                    // occupying the space the composer needs.
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "{}: {}",
                                t(lang, "Model", "Modelo"),
                                util::trimmed_center(&self.settings.ai_model, 30)
                            ))
                            .size(10.0)
                            .color(palette.fg_faint),
                        )
                        .wrap(),
                    );
                    return;
                }
                ui.set_max_width((ui.available_width()).max(80.0));
                ui.add(
                    egui::Label::new(
                        RichText::new(t(
                            lang,
                            "Qwen 0.5B completes the line you are writing. Everything stays on this machine.",
                            "O Qwen 0.5B completa a linha que você está escrevendo. Tudo fica nesta máquina.",
                        ))
                        .size(10.8)
                        .color(palette.fg_muted),
                    )
                    .wrap(),
                );
                ui.add_space(5.0);
                ui.label(
                    RichText::new(format!(
                        "{}: {}",
                        t(lang, "Detected language", "Linguagem detectada"),
                        detected_language
                    ))
                    .size(10.0)
                    .color(palette.accent),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "{}: {}",
                            t(lang, "Model", "Modelo"),
                            self.settings.ai_model
                        ))
                        .size(10.0)
                        .color(palette.fg_faint),
                    )
                    .wrap(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "{}: {}",
                            t(lang, "Endpoint", "Endpoint"),
                            self.ai.endpoint()
                        ))
                        .size(10.0)
                        .color(palette.fg_faint),
                    )
                    .wrap(),
                );
                if let Some(latency) = self.ai.last_latency() {
                    ui.label(
                        RichText::new(format!(
                            "{}: {:.1}s",
                            t(lang, "Last completion", "Última conclusão"),
                            latency.as_secs_f32()
                        ))
                        .size(10.0)
                        .color(palette.fg_faint),
                    );
                }
                if let Some(suggestion) = &suggestion {
                    ui.add_space(5.0);
                    ui.label(
                        RichText::new(t(lang, "Latest suggestion", "Última sugestão"))
                            .size(9.6)
                            .color(palette.fg_faint),
                    );
                    for line in suggestion.text.lines().take(3) {
                        ui.label(
                            RichText::new(line)
                                .font(FontId::monospace(10.2))
                                .color(palette.fg_muted),
                        );
                    }
                }
                if let AiStatus::Unavailable(err) = &status {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(util::trimmed_center(err, 180))
                            .size(9.8)
                            .color(palette.error),
                    );
                    if self.settings.find_code_model().is_none()
                        && self.settings.find_llama_server().is_some()
                    {
                        ui.add_space(4.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(t(
                                        lang,
                                        "Download Qwen 0.5B now",
                                        "Baixar Qwen 0.5B agora",
                                    ))
                                    .size(10.5),
                                )
                                .fill(palette.accent)
                                .corner_radius(button_radius(ui)),
                            )
                            .clicked()
                        {
                            self.ai.download_model(&self.settings);
                        }
                    }
                }
            });
        if let Some((_, job)) = &self.install_job {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.add(
                    egui::ProgressBar::new(job.progress)
                        .desired_width((ui.available_width() - pad).max(80.0))
                        .fill(palette.accent)
                        .show_percentage(),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.add_space(pad);
                ui.label(RichText::new(&job.message).size(9.8).color(palette.fg_faint));
            });
        } else {
            let need_llama = self.settings.ai_enabled
                && self.settings.find_llama_server().is_none();
            let need_model = self.settings.ai_enabled
                && self.settings.find_llama_server().is_some()
                && self.settings.find_code_model().is_none();
            if need_llama || need_model {
                ui.add_space(5.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(pad);
                    let label = if need_llama {
                        t(lang, "Install llama.cpp", "Instalar llama.cpp")
                    } else {
                        t(lang, "Download Qwen 0.5B", "Baixar Qwen 0.5B")
                    };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(label).size(10.5))
                                .fill(palette.accent)
                                .corner_radius(button_radius(ui)),
                        )
                        .clicked()
                    {
                        self.install_job = Some(if need_llama {
                            (InstallTarget::Llama, installer::spawn_llama())
                        } else {
                            (
                                InstallTarget::CodeModel,
                                installer::spawn_model(&self.settings.ai_model_quant, false),
                            )
                        });
                    }
                });
            }
        }
        // Ghost and chat have separate model slots. The ghost list only shows
        // Coder Base GGUFs; the chat list only shows Instruct GGUFs.
        let models = self.settings.local_models();
        let is_instruct = |path: &PathBuf| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().contains("instruct"))
        };
        let code_models: Vec<PathBuf> = models.iter().filter(|p| !is_instruct(p)).cloned().collect();
        let chat_models: Vec<PathBuf> = models.iter().filter(|p| is_instruct(p)).cloned().collect();
        let current_code = code_models
            .iter()
            .find(|path| Some(path.as_path()) == self.settings.find_code_model().as_deref())
            .or_else(|| code_models.first())
            .and_then(|p| p.file_name().and_then(|n| n.to_str()))
            .map(str::to_owned)
            .unwrap_or_else(|| t(lang, "None installed", "Nenhum instalado").to_owned());
        let current_chat = chat_models
            .iter()
            .find(|path| Some(path.as_path()) == self.settings.find_chat_model().as_deref())
            .or_else(|| chat_models.first())
            .and_then(|p| p.file_name().and_then(|n| n.to_str()))
            .map(str::to_owned)
            .unwrap_or_else(|| t(lang, "None installed", "Nenhum instalado").to_owned());
        let mut chosen_code: Option<PathBuf> = None;
        let mut chosen_chat: Option<PathBuf> = None;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(pad);
            ui.label(RichText::new(t(lang, "Ghost", "Fantasma")).size(10.0).color(palette.fg_faint));
            ComboBox::from_id_salt("kodemo-ai-ghost-model-switch")
                .selected_text(util::trimmed_center(&current_code, 17))
                .width((ui.available_width() - pad - 52.0).max(100.0))
                .show_ui(ui, |ui| {
                    if code_models.is_empty() {
                        ui.label(RichText::new(t(lang, "Download a Base model below", "Baixe um modelo Base abaixo")).size(10.0).color(palette.warning));
                    }
                    for model in &code_models {
                        let name = model.file_name().and_then(|n| n.to_str()).unwrap_or("model");
                        if ui.selectable_label(current_code == name, name).clicked() {
                            chosen_code = Some(model.clone());
                        }
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.add_space(pad);
            ui.label(RichText::new(t(lang, "Chat", "Conversa")).size(10.0).color(palette.fg_faint));
            ComboBox::from_id_salt("kodemo-ai-chat-model-switch")
                .selected_text(util::trimmed_center(&current_chat, 17))
                .width((ui.available_width() - pad - 52.0).max(100.0))
                .show_ui(ui, |ui| {
                    if chat_models.is_empty() {
                        ui.label(RichText::new(t(lang, "Install an Instruct model", "Instale um modelo Instruct")).size(10.0).color(palette.warning));
                    }
                    for model in &chat_models {
                        let name = model.file_name().and_then(|n| n.to_str()).unwrap_or("model");
                        if ui.selectable_label(current_chat == name, name).clicked() {
                            chosen_chat = Some(model.clone());
                        }
                    }
                });
        });
        if chat_models.is_empty() && self.install_job.is_none() {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(pad);
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(t(lang, "Install chat model", "Instalar modelo de conversa"))
                                .size(10.0),
                        )
                        .fill(palette.panel_alt)
                        .corner_radius(button_radius(ui)),
                    )
                    .clicked()
                {
                    self.settings.instruct_chat = true;
                    self.install_job = Some((
                        InstallTarget::InstructModel,
                        installer::spawn_model(&self.settings.ai_model_quant, true),
                    ));
                }
            });
        }
        if let Some(model) = chosen_code {
            self.settings.ai_model_path = model.to_string_lossy().to_string();
            if let Some(name) = model.file_name().and_then(|n| n.to_str()) {
                self.settings.ai_model = name.to_owned();
            }
            self.settings_dirty = true;
            self.ai.restart(&self.settings);
        }
        if let Some(model) = chosen_chat {
            self.settings.chat_model_path = model.to_string_lossy().to_string();
            self.settings_dirty = true;
            self.ai.restart_chat(&self.settings);
        }

        if !compact_panel {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.label(
                    RichText::new(t(lang, "CHAT", "CONVERSA"))
                        .size(9.4)
                        .strong()
                        .color(palette.fg_faint),
                );
                if self.chat_busy {
                ui.spinner();
            } else {
                let (dot, color) = match self.ai.chat_status {
                    AiStatus::Ready => ("●", palette.success),
                    AiStatus::StartingServer | AiStatus::Thinking => ("●", palette.warning),
                    AiStatus::Unavailable(_) => ("●", palette.error),
                    _ => ("○", palette.fg_faint),
                };
                    ui.label(RichText::new(dot).size(9.0).color(color));
                }
            });
        }
        let chat_floor = if compact_panel { 70.0 } else { 90.0 };
        let chat_height = (ui.available_height() * 0.42).clamp(chat_floor, 520.0);
        // Measure outside the ScrollArea: inside it the available width can be
        // unbounded and bubbles then lay their text out past the sidebar edge.
        // Both side paddings are part of the budget, so a wide bubble cannot
        // push the scroll area into a horizontal overflow at narrow widths.
        let chat_width = (self.sidebar_visible_width - pad * 2.0).max(96.0);
        ScrollArea::vertical()
            .id_salt("kodemo-ai-chat")
            .stick_to_bottom(true)
            .max_height(chat_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(3.0);
                let width = chat_width;
                for (from_ai, message) in &self.chat_messages {
                    chat_bubble(ui, *from_ai, message, width, &palette, pad);
                    ui.add_space(4.0);
                }
            });
        let mut apply_plan = false;
        let mut reject_plan = false;
        if let Some(plan) = &self.ai_plan {
            ui.add_space(5.0);
            Frame::NONE
                .fill(palette.panel_alt)
                .stroke(Stroke::new(1.0_f32, theme::alpha(palette.accent, 120)))
                .corner_radius(button_radius(ui))
                .outer_margin(Margin::symmetric(pad as i8, 0))
                .inner_margin(Margin::symmetric(9, 8))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(t(lang, "PROPOSED CHANGES", "ALTERAÇÕES PROPOSTAS"))
                            .size(9.4)
                            .strong()
                            .color(palette.accent),
                    );
                    if let Some(folder) = &plan.project_folder {
                        ui.label(
                            RichText::new(format!("Sandbox: {folder}"))
                                .size(10.2)
                                .color(palette.fg_muted),
                        );
                    }
                    ScrollArea::vertical()
                        .id_salt("kodemo-ai-plan")
                        .max_height(110.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for row in plan.summary() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(row)
                                            .font(FontId::monospace(10.0))
                                            .color(palette.fg_muted),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(t(lang, "Apply changes", "Aplicar alterações"))
                                        .size(10.2)
                                        .color(palette.accent_fg),
                                )
                                .fill(palette.accent)
                                .corner_radius(button_radius(ui)),
                            )
                            .clicked()
                        {
                            apply_plan = true;
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(t(lang, "Discard", "Descartar"))
                                        .size(10.2),
                                )
                                .fill(palette.panel)
                                .corner_radius(button_radius(ui)),
                            )
                            .clicked()
                        {
                            reject_plan = true;
                        }
                    });
                });
        }
        if let Some(err) = &self.ai_plan_error {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(pad);
                ui.label(RichText::new(err).size(10.0).color(palette.error));
            });
        }
        if apply_plan {
            self.apply_ai_plan();
        }
        if reject_plan {
            self.ai_plan = None;
            self.plan_generate_project = false;
            self.ai_plan_error = None;
        }
        let mut send = false;
        ui.add_space(3.0);
        let send_label = t(lang, "Send", "Enviar");
        let button_width = (ui
            .painter()
            .layout_no_wrap(
                send_label.to_owned(),
                FontId::proportional(10.0),
                Color32::WHITE,
            )
            .size()
            .x
            + 22.0)
            .clamp(52.0, 92.0);
        let room = ui.available_width() - pad * 2.0;
        // Wrap the Send button under the field whenever the text area would be
        // squeezed by it, including wider translated labels.
        let stack_send = room < button_width + 190.0;
        let mut focus_chat = false;
        if stack_send {
            ui.vertical(|ui| {
                ui.add_space(1.0);
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    let response = ui.add(
                        TextEdit::multiline(&mut self.chat_input)
                            .id_salt("kodemo-ai-chat-input")
                            .desired_width((room).max(80.0))
                            .desired_rows(2)
                            .hint_text(t(lang, "Ask about the code…", "Pergunte sobre o código…"))
                            .margin(Margin::symmetric(6, 4)),
                    );
                    focus_chat = response.has_focus();
                });
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    if ui
                        .add_sized(
                            [room.max(80.0), 26.0],
                            egui::Button::new(
                                RichText::new(send_label)
                                    .size(10.0)
                                    .strong()
                                    .color(palette.accent_fg),
                            )
                            .fill(palette.accent)
                            .corner_radius(button_radius(ui)),
                        )
                        .clicked()
                    {
                        send = true;
                    }
                });
            });
        } else {
            ui.horizontal(|ui| {
                ui.add_space(pad);
                let width = (ui.available_width() - pad - button_width - 8.0).max(80.0);
                let response = ui.add(
                    TextEdit::multiline(&mut self.chat_input)
                        .id_salt("kodemo-ai-chat-input")
                        .desired_width(width)
                        .desired_rows(2)
                        .hint_text(t(lang, "Ask about the code…", "Pergunte sobre o código…"))
                        .margin(Margin::symmetric(6, 4)),
                );
                focus_chat = response.has_focus();
                if ui
                    .add_sized(
                        [button_width, 26.0],
                        egui::Button::new(
                            RichText::new(send_label)
                                .size(10.0)
                                .strong()
                                .color(palette.accent_fg),
                        )
                        .fill(palette.accent)
                        .corner_radius(button_radius(ui)),
                    )
                    .clicked()
                {
                    send = true;
                }
            });
        }
        if focus_chat && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
            send = true;
        }
        if send {
            self.send_chat();
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(pad);
            let mut enabled = self.settings.ai_enabled;
            if theme::checkbox(ui, &mut enabled, t(lang, "Enable AI", "Ativar IA"), &palette)
                .changed()
            {
                self.settings.ai_enabled = enabled;
                self.ai.configure(&self.settings);
                if enabled {
                    self.offer_model_download();
                }
                self.settings_dirty = true;
            }
            let mut ghost = self.settings.ghost;
            if theme::checkbox(ui, &mut ghost, t(lang, "Ghost text", "Texto fantasma"), &palette)
                .changed()
            {
                self.settings.ghost = ghost;
                self.invalidate_ai();
                self.settings_dirty = true;
            }
        });
        ui.add_space(6.0);
        if ui.available_height() > 34.0 {
        ui.horizontal(|ui| {
            ui.add_space(pad);
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(t(lang, "Restart server", "Reiniciar servidor")).size(10.5),
                    )
                    .fill(palette.panel_alt)
                    .corner_radius(button_radius(ui)),
                )
                .clicked()
            {
                self.pending_command = Some(Command::RestartAi);
            }
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(t(lang, "AI settings", "Configurações de IA")).size(10.5),
                    )
                    .fill(palette.panel_alt)
                    .corner_radius(button_radius(ui)),
                )
                .clicked()
            {
                self.pending_command = Some(Command::OpenSettings);
            }
        });
        }
        if !compact_panel {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.label(
                    RichText::new(t(lang, "Press Tab to accept a suggestion.", "Pressione Tab para aceitar uma sugestão."))
                        .size(10.2)
                        .color(palette.fg_faint),
                );
            });
        }
    }

    fn show_bottom_panel(&mut self, ctx: &egui::Context) {
        let palette = self.palette.clone();
        let lang = self.lang();
        // Exactly the sidebar's motion: same step, same cubic-out curve and no
        // opacity fade, so both panels feel like one material. The only
        // difference is the axis: this one travels upward from the bottom.
        let step = self.slide_step();
        let target = if self.show_panel { 1.0 } else { 0.0 };
        let progress = advance_slide(&mut self.bottom_slide, target, step);
        let slide_t = slide_ease(progress, self.show_panel);
        let animating = progress != target;
        if animating {
            // One repaint per display frame keeps the slide on the screen's
            // own refresh rate instead of egui's coarse 16 ms timer.
            ctx.request_repaint();
        }
        if slide_t <= 0.001 {
            return;
        }
        // Resize limits for the panel: the setting and the drag use the same
        // range, and the top leaves room for the editor in short windows.
        const MIN_HEIGHT: f32 = 150.0;
        const MAX_HEIGHT: f32 = 620.0;
        let available_height = ctx.available_rect().height();
        let max_height = MAX_HEIGHT.min((available_height - 130.0).max(MIN_HEIGHT));
        let full_height = self.settings.terminal_height.clamp(MIN_HEIGHT, max_height);
        let panel_height = (full_height * slide_t).max(1.0);
        let sliding = animating;
        let mut close = false;
        // One panel id for the slide and for rest: the animated height is
        // stored under this id, so the panel ends the slide at exactly the
        // terminal's height and a later frame never falls back to an old one.
        let panel_id = Id::new("kodemo-bottom-panel");
        let panel = TopBottomPanel::bottom(panel_id)
            .resizable(!animating)
            // The panel clamps its height to this range, and a stored height
            // from a previous frame wins over the default. While sliding the
            // range has to be the animated height itself, or the panel jumps
            // to the terminal's full height on the first frame and the slide
            // is never seen.
            .min_height(if animating { panel_height } else { MIN_HEIGHT })
            .max_height(if animating { panel_height } else { max_height })
            .default_height(panel_height)
            .frame(Frame::NONE.fill(palette.panel))
            .show(ctx, |ui| {
                // The panel grows upward from the bottom edge. While sliding,
                // the body keeps its full settled height and is pinned to the
                // bottom edge: the visible part is a clip of that fixed layout,
                // so the terminal never reflows or rewraps mid-slide.
                let visible_rect = ui.max_rect();
                let body_rect = if sliding {
                    egui::Rect::from_min_size(
                        Pos2::new(visible_rect.left(), visible_rect.bottom() - full_height),
                        Vec2::new(visible_rect.width(), full_height),
                    )
                } else {
                    visible_rect
                };
                let clip = visible_rect;
                // A plain child, not `scope_builder`: the scope reports the
                // pinned body's full height back to the panel, and that made
                // the panel (and the editor above it) take the settled size on
                // the first frame of the slide.
                let mut body = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(body_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                body.set_clip_rect(clip);
                let body_used = {
                    let ui = &mut body;
                    ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.add_space(7.0);
                    for (tab, label) in [
                        (PanelTab::Problems, t(lang, "PROBLEMS", "PROBLEMAS")),
                        (PanelTab::Output, t(lang, "OUTPUT", "SAÍDA")),
                        (PanelTab::Terminal, t(lang, "TERMINAL", "TERMINAL")),
                    ] {
                        let active = self.panel_tab == tab;
                        let text = RichText::new(label)
                            .size(10.2)
                            .strong()
                            .color(if active { palette.fg } else { palette.fg_faint });
                        let mut button = egui::Button::new(text)
                            .frame(false)
                            .corner_radius(button_radius(ui))
                            .min_size(Vec2::new(0.0, 24.0));
                        if active {
                            button = button.fill(palette.panel_alt);
                        }
                        if ui.add(button).clicked() {
                            self.panel_tab = tab;
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(5.0);
                        if small_icon_button(ui, Icon::Close, &palette, t(lang, "Close panel", "Fechar painel")).clicked() {
                            close = true;
                        }
                        if small_icon_button(
                            ui,
                            Icon::Refresh,
                            &palette,
                            t(lang, "Clear", "Limpar"),
                        )
                        .clicked()
                        {
                            match self.panel_tab {
                                PanelTab::Terminal => self.terminal.clear(),
                                PanelTab::Output => self.output.clear(),
                                PanelTab::Problems => self.problems.clear(),
                            }
                        }
                    });
                });
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0_f32, palette.border),
                );
                ui.add_space(3.0);
                match self.panel_tab {
                    PanelTab::Terminal => self.terminal.show(ui, &palette),
                    PanelTab::Output => {
                        ScrollArea::vertical()
                            .id_salt("kodemo-output")
                            .stick_to_bottom(true)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if self.output.is_empty() {
                                    ui.label(
                                        RichText::new(t(
                                            lang,
                                            "Kodemo output will appear here.",
                                            "A saída do Kodemo aparecerá aqui.",
                                        ))
                                        .size(11.0)
                                        .color(palette.fg_faint),
                                    );
                                }
                                for line in &self.output {
                                    ui.label(
                                        RichText::new(line)
                                            .font(FontId::monospace(11.0))
                                            .color(palette.fg_muted),
                                    );
                                }
                            });
                    }
                    PanelTab::Problems => {
                        let mut open = None;
                        let mut open_problem: Option<CodeProblem> = None;
                        ScrollArea::vertical()
                            .id_salt("kodemo-problems")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let mut any = false;
                                for problem in self.problems.clone() {
                                    any = true;
                                    let where_text = problem
                                        .path
                                        .as_ref()
                                        .and_then(|path| path.file_name())
                                        .and_then(|name| name.to_str())
                                        .map(|name| {
                                            let line = problem.line.unwrap_or(1);
                                            let col = problem.column.unwrap_or(1);
                                            format!("{name}:{line}:{col}  ")
                                        })
                                        .unwrap_or_default();
                                    let text = format!("{where_text}{}", problem.message);
                                    let color = if problem.warning {
                                        palette.warning
                                    } else {
                                        palette.error
                                    };
                                    let response = result_row(
                                        ui,
                                        false,
                                        &text,
                                        "",
                                        &palette,
                                        10.0,
                                    );
                                    ui.painter().circle_filled(
                                        Pos2::new(response.rect.left() + 3.0, response.rect.center().y),
                                        2.4,
                                        color,
                                    );
                                    if response.clicked() {
                                        open_problem = Some(problem);
                                    }
                                }
                                for line in self.ai_review.clone() {
                                    any = true;
                                    ui.label(
                                        RichText::new(format!("◆ {line}"))
                                            .size(10.6)
                                            .color(palette.error),
                                    );
                                }
                                for (index, doc) in self.docs.iter().enumerate() {
                                    if doc.modified() {
                                        any = true;
                                        let text = format!(
                                            "● {} — {}",
                                            doc.title,
                                            t(lang, "unsaved changes", "alterações não salvas")
                                        );
                                        let response = result_row(
                                            ui,
                                            false,
                                            &text,
                                            "",
                                            &palette,
                                            10.0,
                                        );
                                        if response.clicked() {
                                            open = Some(index);
                                        }
                                    }
                                }
                                if let AiStatus::Unavailable(err) = &self.ai.status {
                                    any = true;
                                    ui.label(
                                        RichText::new(format!("● {}", util::trimmed_center(err, 150)))
                                            .size(10.8)
                                            .color(palette.error),
                                    );
                                }
                                if !any {
                                    ui.label(
                                        RichText::new(t(
                                            lang,
                                            "No problems detected.",
                                            "Nenhum problema detectado.",
                                        ))
                                        .size(11.0)
                                        .color(palette.success),
                                    );
                                }
                            });
                        if let Some(index) = open {
                            self.active = index;
                            self.invalidate_ai();
                        }
                        if let Some(problem) = open_problem {
                            if let Some(path) = problem.path {
                                self.open_path(path, problem.line, true);
                            }
                        }
                    }
                }
                // Fill any leftover space in the panel. egui sizes a panel
                // from its content, and the terminal body computes its height
                // from the space available: without this the two rounded
                // differently and the panel crept smaller on every repaint
                // (which a mouse hover over the editor triggered).
                    let leftover = ui.available_height();
                    if leftover > 0.0 {
                        ui.add_space(leftover);
                    }
                    ui.min_rect()
                };
                // A plain child does not grow its parent, so the panel has to
                // take the body's rect explicitly: this makes the content
                // height equal the panel height, which is what egui stores as
                // the panel's height for the next frame.
                ui.expand_to_include_rect(body_used);
            });
        if close {
            self.show_panel = false;
        }
        // Persist the height once the drag ended. Writing the measured height
        // back every frame fed the layout into itself, which made the terminal
        // creep smaller on each repaint.
        let height = panel.response.rect.height();
        let dragging = ctx
            .read_response(panel_id.with("__resize"))
            .is_some_and(|response| response.dragged());
        let pointer_busy = ctx.input(|i| i.pointer.any_down() || i.pointer.any_released());
        if !animating && self.show_panel {
            if dragging || pointer_busy {
                let near_edge = ctx.input(|i| {
                    i.pointer.any_released()
                        && i.pointer
                            .interact_pos()
                            .is_some_and(|p| (p.y - panel.response.rect.top()).abs() <= 10.0)
                });
                if near_edge && (height - self.settings.terminal_height).abs() > 1.0 {
                    self.settings.terminal_height = height;
                    self.settings_dirty = true;
                    self.bottom_height_applied = height;
                }
            } else {
                // A layout saved by an older run, or by a window too small for
                // the setting, can differ from the configured height. Drop it
                // once so `default_height` applies again; a drag in progress is
                // never interrupted.
                let target = full_height.min(available_height).max(MIN_HEIGHT);
                if (height - target).abs() > 0.5 && (self.bottom_height_applied - target).abs() > 0.5 {
                    self.bottom_height_applied = target;
                    ctx.data_mut(|data| {
                        data.remove::<egui::containers::panel::PanelState>(panel_id);
                    });
                    ctx.request_repaint();
                }
            }
        }
    }

    fn show_preview_panel(&mut self, ctx: &egui::Context) {
        let open = self.focus_preview_open();
        if open {
            self.ensure_preview();
            self.sync_preview_target(false);
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let slide_time = if self.settings.animations_enabled() { 0.22 } else { 0.0 };
        let slide_t = if slide_time > 0.0 {
            ctx.animate_bool_with_time_and_easing(
                Id::new("kodemo-preview-slide"),
                open,
                slide_time,
                egui::emath::easing::cubic_out,
            )
        } else if open {
            1.0
        } else {
            0.0
        };
        let animating = slide_t < 0.999;
        let settled = if open {
            slide_t >= 0.999
        } else {
            slide_t <= 0.001
        };
        if !settled {
            // Keep frames coming from the very first frame of the slide; see
            // the terminal panel for why "animating" alone is not enough.
            ctx.request_repaint();
        }
        if slide_t <= 0.001 {
            if !open && self.preview.is_active() {
                self.preview.stop();
            }
            return;
        }
        // The preview is deliberately fixed-width: only the explicit edge
        // drag below may change it. Letting egui resize a panel that contains
        // a reparented X11 child caused the WebView to creep wider on pointer
        // motion, so this edge owns the interaction instead.
        if open && !animating && !self.overlay_open(ctx) {
            let screen = ctx.screen_rect();
            let edge = screen.right() - self.preview_width;
            let pointer = ctx.input(|i| i.pointer.interact_pos());
            // The native WebKit child starts exactly at the panel edge, so the
            // grab strip must sit just to its left in the egui window. While
            // dragging we keep the pointer in that strip; otherwise X11 sends
            // the motion events to the child and the drag stops after one px.
            let over_edge = pointer
                .map(|p| p.x >= edge - 14.0 && p.x < edge - 1.0 && p.y > 70.0)
                .unwrap_or(false);
            if over_edge {
                ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if over_edge && ctx.input(|i| i.pointer.primary_pressed()) {
                if let Some(p) = pointer {
                    self.preview_drag_offset = (edge - p.x).clamp(2.0, 14.0);
                }
                self.preview_resizing = true;
            }
            if self.preview_resizing {
                if ctx.input(|i| i.pointer.primary_down()) {
                    if let Some(p) = pointer {
                        self.preview_width = (screen.right()
                            - (p.x + self.preview_drag_offset))
                            .clamp(280.0, 980.0);
                    }
                } else {
                    self.preview_resizing = false;
                }
            }
        }
        let full_width = self.preview_width.clamp(280.0, 980.0);
        let viewport = self.pending_preview_rect.map(|rect| {
            let width = rect.width().round().max(1.0);
            let height = rect.height().round().max(1.0);
            format!(
                "{} × {} · {:.2}:1",
                width,
                height,
                width / height
            )
        });
        let mut go = false;
        let mut close = false;
        let mut retry = false;
        let width = if animating {
            (full_width * slide_t).max(1.0)
        } else {
            full_width
        };
        SidePanel::right(if animating {
            Id::new("kodemo-preview-anim")
        } else {
            Id::new("kodemo-preview-panel")
        })
            .exact_width(width)
            .resizable(false)
            .frame(Frame::NONE.fill(palette.panel))
            .show(ctx, |ui| {
                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    ui.add_space(9.0);
                    let status_color = match &self.preview.status {
                        PreviewStatus::Ready => palette.success,
                        PreviewStatus::Starting => palette.warning,
                        PreviewStatus::Failed(_) => palette.error,
                        PreviewStatus::Idle => palette.fg_faint,
                    };
                    ui.label(RichText::new("●").size(10.0).color(status_color));
                    ui.label(
                        RichText::new(t(lang, "LIVE PREVIEW", "PRÉVIA AO VIVO"))
                            .size(10.2)
                            .strong()
                            .color(palette.fg_muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(4.0);
                        if small_icon_button(ui, Icon::Close, &palette, t(lang, "Close preview", "Fechar prévia")).clicked() {
                            close = true;
                        }
                        if small_icon_button(
                            ui,
                            Icon::External,
                            &palette,
                            t(lang, "Open in browser", "Abrir no navegador"),
                        )
                        .clicked()
                        {
                            self.pending_command = Some(Command::OpenInBrowser);
                        }
                        if small_icon_button(
                            ui,
                            Icon::Refresh,
                            &palette,
                            t(lang, "Reload", "Recarregar"),
                        )
                        .clicked()
                        {
                            self.preview.reload();
                        }
                    });
                });
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    let edit_width = (ui.available_width() - 52.0).max(90.0);
                    let response = ui.add(
                        TextEdit::singleline(&mut self.preview_url_input)
                            .font(FontId::monospace(11.0))
                            .desired_width(edit_width)
                            .margin(Margin::symmetric(6, 4))
                            .hint_text("http://127.0.0.1:8080/"),
                    );
                    if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        go = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(t(lang, "Go", "Ir"))
                                    .size(10.5)
                                    .color(palette.accent_fg),
                            )
                            .fill(palette.accent)
                            .corner_radius(button_radius(ui)),
                        )
                        .clicked()
                    {
                        go = true;
                    }
                });
                if let Some(viewport) = &viewport {
                    ui.horizontal(|ui| {
                        ui.add_space(9.0);
                        ui.label(
                            RichText::new(format!(
                                "{} {viewport}",
                                t(lang, "Viewport", "Viewport")
                            ))
                            .font(FontId::monospace(9.4))
                            .color(palette.fg_faint),
                        );
                    });
                }
                ui.add_space(4.0);
                let rect = ui.available_rect_before_wrap();
                if rect.height() > 20.0 {
                    ui.painter().rect_filled(rect, 0.0, palette.editor);
                    let failed = match &self.preview.status {
                        PreviewStatus::Failed(err) => Some(err.clone()),
                        _ => None,
                    };
                    if let Some(err) = failed {
                        let mut child = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(rect.shrink(18.0))
                                .layout(Layout::top_down(Align::Center)),
                        );
                        child.add_space((rect.height() * 0.28).max(10.0));
                        icons::draw(
                            child.painter(),
                            egui::Rect::from_center_size(
                                child.cursor().min + Vec2::new(11.0, 10.0),
                                Vec2::splat(18.0),
                            ),
                            Icon::Warning,
                            palette.warning,
                            1.3,
                        );
                        child.add_space(22.0);
                        child.label(
                            RichText::new(t(
                                lang,
                                "The native preview could not start.",
                                "Não foi possível iniciar a prévia nativa.",
                            ))
                            .size(12.0)
                            .strong()
                            .color(palette.fg),
                        );
                        child.add_space(6.0);
                        child.label(
                            RichText::new(util::trimmed_center(&err, 260))
                                .size(10.5)
                                .color(palette.fg_faint),
                        );
                        child.add_space(12.0);
                        if child
                            .add(
                                egui::Button::new(
                                    RichText::new(t(lang, "Try again", "Tentar novamente"))
                                        .color(palette.accent_fg),
                                )
                                .fill(palette.accent)
                                .corner_radius(button_radius(ui)),
                            )
                            .clicked()
                        {
                            retry = true;
                        }
                        child.add_space(8.0);
                        if child
                            .add(
                                egui::Button::new(
                                    RichText::new(t(
                                        lang,
                                        "Open in the system browser",
                                        "Abrir no navegador do sistema",
                                    ))
                                    .size(11.0),
                                )
                                .fill(palette.panel_alt)
                                .corner_radius(button_radius(ui)),
                            )
                            .clicked()
                        {
                            self.pending_command = Some(Command::OpenInBrowser);
                        }
                    } else if self.preview.status == PreviewStatus::Idle
                        || self.preview.status == PreviewStatus::Starting
                    {
                        ui.allocate_ui_with_layout(
                            rect.size(),
                            Layout::top_down(Align::Center),
                            |ui| {
                                ui.add_space((rect.height() * 0.35).max(10.0));
                                ui.spinner();
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(t(
                                        lang,
                                        "Starting the embedded WebKit preview…",
                                        "Iniciando a prévia WebKit incorporada…",
                                    ))
                                    .size(11.0)
                                    .color(palette.fg_faint),
                                );
                            },
                        );
                    }
                    if !matches!(self.preview.status, PreviewStatus::Failed(_)) {
                        self.pending_preview_rect = Some(rect);
                    }
                }
                if self.preview_server.is_none() {
                    if let Some(err) = &self.preview_error {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(util::trimmed_center(err, 220))
                                .size(10.0)
                                .color(palette.error),
                        );
                    }
                }
            });
        if close {
            self.show_preview = false;
        }
        if go {
            let url = self.preview_url_input.trim().to_owned();
            if !url.is_empty() {
                self.preview_url = url.clone();
                self.preview_url_input = url;
                self.preview.reload();
                self.log(format!("Preview → {}", self.preview_url));
            }
        }
        if retry {
            self.preview_error = None;
            self.preview.reload();
            self.ensure_preview();
        }
    }
}

impl KodemoApp {
    /// Adminer lives in its own native WebView, separate from the site
    /// preview. Only one of the two embeds is open at a time.
    fn show_php_panel(&mut self, ctx: &egui::Context) {
        self.pending_php_rect = None;
        let open = self.focus_php_open();
        let palette = self.palette.clone();
        let lang = self.lang();
        let screen = ctx.screen_rect();
        let slide_time = if self.settings.animations_enabled() { 0.22 } else { 0.0 };
        let slide_t = if slide_time > 0.0 {
            // The PHP preview slides with the same smootherstep curve as the
            // terminal and the live preview, so every panel opens and closes
            // with one motion language.
            ctx.animate_bool_with_time_and_easing(
                Id::new("kodemo-php-slide"),
                open,
                slide_time,
                |t| t * t * t * (t * (t * 6.0 - 15.0) + 10.0),
            )
        } else if open {
            1.0
        } else {
            0.0
        };
        let animating = slide_t < 0.999;
        let settled = if open {
            slide_t >= 0.999
        } else {
            slide_t <= 0.001
        };
        if !settled {
            // Same as the other panels: the first slide frame must schedule the
            // next one, or the motion waits for unrelated input.
            ctx.request_repaint();
        }
        if slide_t <= 0.001 {
            return;
        }
        if self.php_width <= 0.0 {
            self.php_width = (screen.width() * 0.52).clamp(320.0, 760.0);
        }
        // The panel hosts a reparented X11 child, so egui's own panel resizer
        // is off (it made the child creep wider on pointer motion). This
        // explicit edge drag owns the interaction, like the live preview: the
        // grab strip sits just left of the WebView and the pointer is kept in
        // it while dragging.
        if !animating && !self.overlay_open(ctx) {
            let edge = screen.right() - self.php_width;
            let pointer = ctx.input(|i| i.pointer.interact_pos());
            let over_edge = pointer
                .map(|p| p.x >= edge - 14.0 && p.x < edge - 1.0 && p.y > 70.0)
                .unwrap_or(false);
            if over_edge {
                ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if over_edge && ctx.input(|i| i.pointer.primary_pressed()) {
                if let Some(p) = pointer {
                    self.php_drag_offset = (edge - p.x).clamp(2.0, 14.0);
                }
                self.php_resizing = true;
            }
            if self.php_resizing {
                if ctx.input(|i| i.pointer.primary_down()) {
                    if let Some(p) = pointer {
                        self.php_width = (screen.right() - (p.x + self.php_drag_offset))
                            .clamp(320.0, 980.0);
                    }
                } else {
                    self.php_resizing = false;
                }
            }
        }
        let full_width = self.php_width.clamp(320.0, 980.0);
        let width = if animating {
            (full_width * slide_t).max(1.0)
        } else {
            full_width
        };
        let status = self.php.status.clone();
        let mut close = false;
        let mut retry = false;
        // A distinct id during the slide keeps egui's stored panel state from
        // being written with the intermediate width.
        SidePanel::right(if animating {
            Id::new("kodemo-php-anim")
        } else {
            Id::new("kodemo-php-panel")
        })
            .exact_width(width)
            .resizable(false)
            .frame(Frame::NONE.fill(palette.panel))
            .show(ctx, |ui| {
                if animating {
                    // Fade in step with the width curve instead of showing a
                    // full-opacity panel squeezed into 40 px.
                    ui.set_opacity(slide_t);
                }
                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    ui.add_space(9.0);
                    let (dot, color, label) = match &status {
                        PhpStatus::Running if self.php_page.is_some() => {
                            ("●", palette.success, "PHP PREVIEW")
                        }
                        PhpStatus::Running => ("●", palette.success, "PHP + ADMINER"),
                        PhpStatus::Starting => ("●", palette.warning, "STARTING PHP…"),
                        PhpStatus::Failed(_) => ("●", palette.error, "PHP ERROR"),
                        PhpStatus::Off => ("○", palette.fg_faint, "PHP OFF"),
                    };
                    ui.label(RichText::new(dot).size(10.0).color(color));
                    ui.label(RichText::new(label).size(10.2).strong().color(palette.fg_muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if small_icon_button(ui, Icon::Close, &palette, t(lang, "Close Adminer", "Fechar Adminer")).clicked() {
                            close = true;
                        }
                        // Opening the URL before PHP answers is exactly how a
                        // browser ends up on a "connection refused" page.
                        if self.php.is_running()
                            && small_icon_button(ui, Icon::External, &palette, t(lang, "Open site", "Abrir site")).clicked()
                        {
                            fs_util::open_external(&self.php_preview_url());
                        }
                        if self.php_page.is_some()
                            && small_icon_button(ui, Icon::Globe, &palette, t(lang, "Open Adminer", "Abrir Adminer")).clicked()
                        {
                            self.php_page = None;
                        }
                        if status == PhpStatus::Failed("retry".to_owned())
                            || matches!(status, PhpStatus::Failed(_))
                        {
                            if small_icon_button(ui, Icon::Refresh, &palette, t(lang, "Retry", "Tentar novamente")).clicked() {
                                retry = true;
                            }
                        }
                    });
                });
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.add_space(9.0);
                    let url_text = match &status {
                        PhpStatus::Running => self.php_preview_url(),
                        PhpStatus::Starting => t(lang, "Starting…", "Iniciando…").to_owned(),
                        PhpStatus::Failed(_) => t(lang, "The server is not running", "O servidor não está rodando").to_owned(),
                        PhpStatus::Off => t(lang, "The PHP server is off", "O servidor PHP está desligado").to_owned(),
                    };
                    ui.label(
                        RichText::new(url_text)
                            .font(FontId::monospace(9.6))
                            .color(palette.fg_muted),
                    );
                });
                ui.add_space(4.0);
                let rect = ui.available_rect_before_wrap();
                if rect.height() > 20.0 {
                    ui.painter().rect_filled(rect, 0.0, palette.editor);
                    match &status {
                        PhpStatus::Starting => {
                            let mut child = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(rect.shrink(20.0))
                                    .layout(Layout::top_down(Align::Center)),
                            );
                            child.add_space((rect.height() * 0.3).max(12.0));
                            child.add(egui::Spinner::new().size(22.0));
                            child.add_space(6.0);
                            let stage = self.php.install_stage();
                            let fraction = self.php.install_fraction();
                            let message = match stage {
                                PhpStage::PhpDownload => t(lang, "Downloading the PHP runtime…", "Baixando o PHP…"),
                                PhpStage::PhpUnpack => t(lang, "Unpacking the PHP runtime…", "Descompactando o PHP…"),
                                PhpStage::AdminerDownload => t(lang, "Downloading Adminer…", "Baixando o Adminer…"),
                                _ => t(lang, "Starting the PHP server…", "Iniciando o servidor PHP…"),
                            };
                            child.label(RichText::new(message).size(11.0).color(palette.fg_muted));
                            if matches!(stage, PhpStage::PhpDownload | PhpStage::AdminerDownload) {
                                child.add_space(8.0);
                                child.add(
                                    egui::ProgressBar::new(fraction)
                                        .desired_width(250.0)
                                        .animate(true)
                                        .fill(palette.accent)
                                        .text(format!("{:.0}%", fraction * 100.0)),
                                );
                            }
                        }
                        PhpStatus::Failed(err) => {
                            let mut child = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(rect.shrink(20.0))
                                    .layout(Layout::top_down(Align::Center)),
                            );
                            child.add_space((rect.height() * 0.3).max(12.0));
                            icons::draw(child.painter(), egui::Rect::from_center_size(child.cursor().min + Vec2::new(11.0, 10.0), Vec2::splat(20.0)), Icon::Warning, palette.warning, 1.3);
                            child.add_space(24.0);
                            child.label(RichText::new(t(lang, "The PHP server could not start.", "Não foi possível iniciar o servidor PHP.")).size(12.0).strong().color(palette.fg));
                            child.label(RichText::new(util::trimmed_center(err, 260)).size(10.2).color(palette.fg_faint));
                        }
                        _ => {}
                    }
                    // Reserve the body for the native WebView; it is mapped on
                    // top of this rect once Adminer finishes booting.
                    self.pending_php_rect = Some(rect);
                }
                if matches!(status, PhpStatus::Starting) {
                    ctx.request_repaint_after(Duration::from_millis(120));
                }
            });
        if close {
            self.show_php_admin = false;
            self.php_page = None;
            self.php_webview.stop();
        }
        if retry {
            let root = self.php.root.clone().or_else(|| self.workspace());
            if let Some(root) = root {
                self.php.start(root, self.settings.php_port);
                // The retry usually reuses the same port, so the WebView would
                // otherwise keep the failed URL cached and stay on its error
                // page after the server answers again.
                self.php_webview.reload();
            }
        }
    }

    /// Draw the wallpaper behind everything: the UI blur over the whole window
    /// and the editor blur over the code area. Both are single textured quads
    /// in the background layer, so a frame costs at most one extra draw per
    /// region and the blur itself is only computed when the slider moves.
    fn paint_wallpaper(&mut self, ctx: &egui::Context) {
        if self.wallpaper_applied != self.settings.editor_wallpaper {
            self.wallpaper_applied = self.settings.editor_wallpaper.clone();
            self.wallpaper = self.wallpaper_applied.as_deref().and_then(|path| {
                crate::wallpaper::Wallpaper::load(ctx, std::path::Path::new(path))
            });
        }
        let Some(wallpaper) = self.wallpaper.as_mut() else {
            return;
        };
        let ui_tex = wallpaper.ui_texture(ctx, self.settings.ui_blur);
        let aspect = wallpaper.aspect();
        let rect = crate::wallpaper::cover_rect(ctx.screen_rect(), aspect);
        let uv = egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        ctx.layer_painter(egui::LayerId::background())
            .image(ui_tex, rect, uv, Color32::WHITE);
    }

    /// Sharp wallpaper behind the code editor.
    ///
    /// It is painted inside the central panel, not in the background layer:
    /// the editor rect is only known after the side and bottom panels have
    /// taken their space, and a rect from the previous frame left a bright
    /// band under a panel that was still sliding.
    fn paint_editor_wallpaper(&mut self, ui: &mut Ui, tint: Color32) {
        let Some(wallpaper) = self.wallpaper.as_mut() else {
            return;
        };
        let tex = wallpaper.editor_texture(ui.ctx(), self.settings.editor_blur);
        let aspect = wallpaper.aspect();
        let rect = crate::wallpaper::cover_rect(ui.ctx().screen_rect(), aspect);
        let uv = egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        let area = ui.max_rect();
        let painter = ui.painter().with_clip_rect(area);
        painter.image(tex, rect, uv, Color32::WHITE);
        // The panel fill was painted before this image, so the editor tint has
        // to go back on top of it to keep the opacity setting.
        painter.rect_filled(area, 0.0, tint);
    }

    fn show_editor_area(&mut self, ctx: &egui::Context) {
        let palette = self.palette.clone();
        CentralPanel::default()
            .frame(Frame::NONE.fill(palette.editor))
            .show(ctx, |ui| {
                self.paint_editor_wallpaper(ui, palette.editor);
                // Focus Mode hides the tab strip until the pointer touches the
                // top edge of the editor, then keeps it while the pointer is
                // still over the strip itself.
                let tabs_reveal = if self.settings.focus_mode {
                    let top = ui.available_rect_before_wrap().top();
                    let reveal = ui
                        .ctx()
                        .input(|i| i.pointer.interact_pos())
                        .is_some_and(|p| {
                            p.y <= top + 12.0 || (self.focus_tabs_reveal && p.y <= top + 38.0)
                        });
                    self.focus_tabs_reveal = reveal;
                    reveal
                } else {
                    true
                };
                if tabs_reveal {
                    self.show_tabs(ui);
                }
                self.show_breadcrumbs(ui);
                self.show_editor_body(ui);
            });
    }

    fn show_tabs(&mut self, ui: &mut Ui) {
        let palette = self.palette.clone();
        let lang = self.lang();
        let tabs: Vec<(usize, u64, String, bool, Color32)> = self
            .docs
            .iter()
            .enumerate()
            .map(|(index, doc)| {
                (
                    index,
                    doc.id,
                    doc.title.clone(),
                    doc.modified(),
                    language_color(doc.language, &palette),
                )
            })
            .collect();
        let mut activate = None;
        let mut close = None;
        let mut new_file = false;
        let mut toggle_preview = false;
        let mut close_all = false;
        let mut close_project = false;
        let mut wheel_tab: Option<isize> = None;
        let full_width = ui.available_width();
        Frame::NONE
            .fill(palette.titlebar)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let strip_width = (full_width - 124.0).max(160.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(strip_width, 34.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let mut active_rect: Option<egui::Rect> = None;
                            let scroll = ui
                                .scope(|ui| {
                                    // The strip's own scroll indicator follows the
                                    // theme accent instead of the neutral gray used
                                    // by editor scroll bars.
                                    let widgets = &mut ui.style_mut().visuals.widgets;
                                    widgets.inactive.bg_fill = theme::alpha(palette.accent, 180);
                                    widgets.hovered.bg_fill = palette.accent;
                                    widgets.active.bg_fill = palette.accent;
                                    ScrollArea::horizontal()
                                        .id_salt("kodemo-editor-tabs")
                                        .auto_shrink([false, true])
                                        .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 1.0;
                                        for (index, doc_id, title, modified, color) in &tabs {
                                            let active = *index == self.active;
                                            let radius = self.settings.ui_roundness;
                                            let fill = if active {
                                                palette.tab_active
                                            } else {
                                                palette.tab_inactive
                                            };
                                            let frame = Frame::NONE
                                                .fill(fill)
                                                .corner_radius(CornerRadius {
                                                    nw: radius,
                                                    ne: radius,
                                                    sw: 0,
                                                    se: 0,
                                                })
                                                .inner_margin(Margin {
                                                    left: 10,
                                                    right: 10,
                                                    // A hair more room below the label keeps the
                                                    // active marker clear of the editor.
                                                    top: 6,
                                                    bottom: 8,
                                                })
                                                .show(ui, |ui| {
                                                    ui.push_id(doc_id, |ui| {
                                                        ui.horizontal(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 6.0;
                                                            let (dot, _) = ui.allocate_exact_size(
                                                                Vec2::splat(7.0),
                                                                Sense::hover(),
                                                            );
                                                            ui.painter().circle_filled(
                                                                dot.center(),
                                                                2.6,
                                                                *color,
                                                            );
                                                            let text = if *modified {
                                                                format!("● {title}")
                                                            } else {
                                                                title.clone()
                                                            };
                                                            let label = ui.add(
                                                                egui::Button::new(
                                                                    RichText::new(text)
                                                                        .size(12.0)
                                                                        .color(if active {
                                                                            palette.tab_fg
                                                                        } else {
                                                                            palette.tab_fg_inactive
                                                                        }),
                                                                )
                                                                .frame(false)
                                                                .corner_radius(button_radius(ui)),
                                                            );
                                                            if label.clicked() {
                                                                activate = Some(*index);
                                                            }
                                                            if icon_button(
                                                                ui,
                                                                Icon::Close,
                                                                15.0,
                                                                &palette,
                                                                t(lang, "Close file", "Fechar arquivo"),
                                                            )
                                                            .clicked()
                                                            {
                                                                close = Some(*index);
                                                            }
                                                        });
                                                    });
                                                });
                                            // A translucent accent wash on hover
                                            // reads as a hover state without
                                            // touching the label underneath.
                                            if !active && frame.response.hovered() {
                                                ui.painter().rect_filled(
                                                    frame.response.rect,
                                                    CornerRadius {
                                                        nw: radius,
                                                        ne: radius,
                                                        sw: 0,
                                                        se: 0,
                                                    },
                                                    theme::alpha(palette.accent, 18),
                                                );
                                            }
                                            if active {
                                                active_rect = Some(frame.response.rect);
                                            }
                                        }
                                    });
                                    if let Some(rect) = active_rect {
                                        let time = if self.settings.animations_enabled() { 0.18 } else { 0.0 };
                                        let x = if time > 0.0 {
                                            ui.ctx().animate_value_with_time(
                                                Id::new("kodemo-tab-indicator-x"),
                                                rect.left(),
                                                time,
                                            )
                                        } else {
                                            rect.left()
                                        };
                                        let open = if time > 0.0 {
                                            ui.ctx().animate_value_with_time(
                                                Id::new("kodemo-tab-indicator-w"),
                                                rect.width(),
                                                time,
                                            )
                                        } else {
                                            rect.width()
                                        };
                                        ui.painter().hline(
                                            x..=(x + open),
                                            rect.bottom() - 1.0,
                                            Stroke::new(2.0_f32, palette.accent),
                                        );
                                        self.tab_indicator_x = x;
                                        self.tab_indicator_width = open;
                                    }
                                    ui.add_space(2.0);
                                        })
                                })
                                .inner;
                            // Scrolling over the tab strip switches documents
                            // instead of silently scrolling a strip that often
                            // fits entirely on screen.
                            let over = ui
                                .ctx()
                                .pointer_hover_pos()
                                .is_some_and(|pos| scroll.inner_rect.contains(pos));
                            if over {
                                // egui spreads one wheel notch over several
                                // frames. Reacting to each frame switched tabs
                                // almost instantly, which flashed the strip.
                                // Accumulate one notch, then pause so momentum
                                // scrolling cannot hop through every tab.
                                let (raw, now) = ui.ctx().input(|i| (i.raw_scroll_delta.y, i.time));
                                if raw.abs() > 0.01 {
                                    if (raw > 0.0) != (self.tab_wheel_accum > 0.0)
                                        || now - self.tab_wheel_time > 0.4
                                    {
                                        self.tab_wheel_accum = 0.0;
                                    }
                                    self.tab_wheel_accum += raw;
                                    self.tab_wheel_time = now;
                                }
                                let cooled = now - self.tab_wheel_last_switch > 0.16;
                                if self.tab_wheel_accum.abs() >= 50.0 && cooled {
                                    wheel_tab = Some(if self.tab_wheel_accum < 0.0 { 1 } else { -1 });
                                    self.tab_wheel_accum = 0.0;
                                    self.tab_wheel_last_switch = now;
                                }
                            }
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(4.0);
                        if small_icon_button(
                            ui,
                            Icon::Preview,
                            &palette,
                            t(lang, "Toggle live preview", "Alternar prévia ao vivo"),
                        )
                        .clicked()
                        {
                            toggle_preview = true;
                        }
                        if small_icon_button(
                            ui,
                            Icon::Plus,
                            &palette,
                            t(lang, "New file", "Novo arquivo"),
                        )
                        .clicked()
                        {
                            new_file = true;
                        }
                        if !tabs.is_empty()
                            && small_icon_button(
                                ui,
                                Icon::Close,
                                &palette,
                                t(lang, "Close all files and the project", "Fechar todos os arquivos e o projeto"),
                            )
                            .clicked()
                        {
                            close_all = true;
                        }
                        if small_icon_button(
                            ui,
                            Icon::Folder,
                            &palette,
                            t(lang, "Close project", "Fechar projeto"),
                        )
                        .clicked()
                        {
                            close_project = true;
                        }
                    });
                });
                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() - 0.5,
                    Stroke::new(1.0_f32, palette.border),
                );
            });
        if let Some(direction) = wheel_tab {
            if !self.docs.is_empty() {
                let len = self.docs.len() as isize;
                let next = (self.active as isize + direction).rem_euclid(len) as usize;
                self.active = next;
                self.invalidate_ai();
                self.sync_preview_target(true);
            }
        }
        if let Some(index) = activate {
            self.active = index;
            self.invalidate_ai();
            self.sync_preview_target(true);
        }
        if let Some(index) = close {
            self.pending_close_tab = Some(index);
        }
        if close_all {
            self.pending_command = Some(Command::CloseAll);
        }
        if close_project {
            self.pending_command = Some(Command::CloseProject);
        }
        if new_file {
            self.new_untitled();
        }
        if toggle_preview {
            self.pending_command = Some(Command::TogglePreview);
        }
    }

    fn show_breadcrumbs(&mut self, ui: &mut Ui) {
        let palette = self.palette.clone();
        let lang = self.lang();
        let mut parts: Vec<String> = Vec::new();
        if let Some(path) = self.active_path() {
            let relative = self
                .workspace()
                .and_then(|root| path.strip_prefix(&root).ok().map(|p| p.to_path_buf()))
                .unwrap_or(path);
            for component in relative.components() {
                parts.push(component.as_os_str().to_string_lossy().to_string());
            }
        }
        let hint = if self.completion.open && self.active_doc().is_some_and(|doc| {
            self.completion.matching_ghost(self.ai.suggestion.as_ref(), doc.id, doc.cursor_char).is_some()
        }) {
            Some(t(lang, "Tab: word · Ctrl+Enter: AI", "Tab: palavra · Ctrl+Enter: IA").to_owned())
        } else if self.completion.open {
            Some(
                t(
                    lang,
                    "↑↓ choose · Tab accepts",
                    "↑↓ escolher · Tab aceita",
                )
                .to_owned(),
            )
        } else if matches!(
            self.ai.status,
            AiStatus::Thinking | AiStatus::StartingServer | AiStatus::DownloadingModel
        ) {
            let language = self
                .active_doc()
                .map(|doc| doc.language.display())
                .unwrap_or("code");
            let elapsed = self
                .ai
                .elapsed()
                .map(|elapsed| format!(" · {:.1}s", elapsed.as_secs_f32()))
                .unwrap_or_default();
            let action = if self.ai.status == AiStatus::Thinking {
                if lang.is_pt() { "gerando" } else { "generating" }
            } else if lang.is_pt() {
                "iniciando"
            } else {
                "starting"
            };
            Some(format!("Qwen · {language} · {action}{elapsed}"))
        } else if self.ai.suggestion.is_some() {
            let language = self
                .active_doc()
                .map(|doc| doc.language.display())
                .unwrap_or("code");
            Some(if lang.is_pt() {
                format!("Qwen · {language} · Tab aceita a sugestão")
            } else {
                format!("Qwen · {language} · Tab accepts")
            })
        } else {
            None
        };
        Frame::NONE
            .fill(palette.editor)
            .inner_margin(Margin::symmetric(10, 3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if parts.is_empty() {
                        ui.label(
                            RichText::new(t(lang, "No file open", "Nenhum arquivo aberto"))
                                .size(10.5)
                                .color(palette.fg_faint),
                        );
                    }
                    for (index, part) in parts.iter().enumerate() {
                        if index > 0 {
                            ui.label(
                                RichText::new("›")
                                    .size(10.5)
                                    .color(palette.fg_faint),
                            );
                        }
                        ui.label(
                            RichText::new(part)
                                .size(10.5)
                                .color(if index + 1 == parts.len() {
                                    palette.fg_muted
                                } else {
                                    palette.fg_faint
                                }),
                        );
                    }
                    if let Some(hint) = hint {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(hint)
                                    .size(9.8)
                                    .color(palette.accent),
                            );
                        });
                    }
                });
                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() - 0.5,
                    Stroke::new(1.0_f32, palette.border),
                );
            });
    }

    fn show_media_editor(&mut self, ui: &mut Ui, index: usize, kind: crate::preview::Kind) {
        let palette = self.palette.clone();
        let lang = self.lang();
        let Some(path) = self.docs.get(index).and_then(|doc| doc.path.clone()) else {
            return;
        };
        let title = self.docs[index].title.clone();
        if self.media_audio.as_ref().map(|(p, _)| p) != Some(&path) {
            if let Some((_, mut child)) = self.media_audio.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        if let Some((_, child)) = self.media_audio.as_mut() {
            if matches!(child.try_wait(), Ok(Some(_))) {
                self.media_audio = None;
            }
        }
        if kind != crate::preview::Kind::Audio
            && self.media_texture.as_ref().map(|(p, _, _)| p) != Some(&path)
            && self.media_error.as_deref() != Some(path.as_path())
        {
            match crate::preview::load_still(&path, kind) {
                Some((pixels, width, height, _, _)) => {
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [width, height],
                        &pixels,
                    );
                    // Mipmapped upload: the full-resolution image is only
                    // sharp if minification is filtered too, otherwise large
                    // photos shimmer and look compressed while scrolling.
                    let texture = ui.ctx().load_texture(
                        format!("kodemo-media:{}", path.display()),
                        image,
                        egui::TextureOptions {
                            mipmap_mode: Some(egui::TextureFilter::Linear),
                            ..Default::default()
                        },
                    );
                    self.media_texture = Some((
                        path.clone(),
                        texture,
                        Vec2::new(width as f32, height as f32),
                    ));
                    self.media_error = None;
                }
                None => self.media_error = Some(path.clone()),
            }
        }
        let size = crate::preview::format_size(
            std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0),
        );
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("media")
            .to_ascii_uppercase();
        ui.painter().rect_filled(ui.available_rect_before_wrap(), 0.0, palette.editor);
        ScrollArea::both()
            .id_salt(("kodemo-media-view", index))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(18.0);
                    ui.label(RichText::new(&title).size(15.0).strong().color(palette.fg));
                    ui.label(
                        RichText::new(format!("{}  ·  {size}", extension))
                            .size(9.8)
                            .color(palette.fg_faint),
                    );
                    ui.add_space(12.0);
                    let max_width = (ui.available_width() - 36.0).clamp(160.0, 900.0);
                    if kind == crate::preview::Kind::Audio {
                        let playing = self.media_audio.is_some();
                        preview::popup_frame(&palette).corner_radius(ui.style().visuals.window_corner_radius).show(ui, |ui| {
                            ui.set_width(max_width.min(520.0));
                            ui.horizontal(|ui| {
                                let (play_rect, play) = ui.allocate_exact_size(
                                    Vec2::splat(42.0),
                                    Sense::click(),
                                );
                                ui.painter().rect_filled(
                                    play_rect,
                                    12.0,
                                    if play.hovered() { palette.accent } else { theme::alpha(palette.accent, 80) },
                                );
                                icons::draw(
                                    ui.painter(),
                                    egui::Rect::from_center_size(play_rect.center(), Vec2::splat(18.0)),
                                    if playing { Icon::Stop } else { Icon::Play },
                                    palette.accent_fg,
                                    1.5,
                                );
                                if play.clicked() {
                                    if playing {
                                        if let Some((_, mut child)) = self.media_audio.take() {
                                            let _ = child.kill();
                                            let _ = child.wait();
                                        }
                                    } else if let Some(child) = spawn_media_audio(&path) {
                                        self.media_audio = Some((path.clone(), child));
                                    } else {
                                        fs_util::open_external(&path.display().to_string());
                                    }
                                }
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&title).size(12.0).strong().color(palette.fg));
                                    ui.label(
                                        RichText::new(if playing {
                                            t(lang, "Playing in Kodemo", "Reproduzindo no Kodemo")
                                        } else {
                                            t(lang, "Audio preview", "Prévia de áudio")
                                        })
                                        .size(9.8)
                                        .color(if playing { palette.accent } else { palette.fg_faint }),
                                    );
                                });
                            });
                            ui.add_space(8.0);
                            preview::draw_waveform(ui, &path, &palette, playing, max_width.min(520.0) - 24.0);
                            if playing {
                                ui.ctx().request_repaint_after(Duration::from_millis(120));
                            }
                        });
                    } else if let Some((_, texture, texture_size)) = self.media_texture.as_ref() {
                        let scale = (max_width / texture_size.x)
                            .min((ui.available_height() * 0.62).max(160.0) / texture_size.y)
                            .min(1.4);
                        let display = *texture_size * scale;
                        let (image_rect, image_response) = ui.allocate_exact_size(display, Sense::click());
                        ui.painter().image(
                            texture.id(),
                            image_rect,
                            egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        if kind == crate::preview::Kind::Video {
                            ui.painter().circle_filled(
                                image_rect.center(),
                                28.0,
                                Color32::from_black_alpha(150),
                            );
                            icons::draw(
                                ui.painter(),
                                egui::Rect::from_center_size(
                                    image_rect.center() + Vec2::new(1.0, 0.0),
                                    Vec2::splat(22.0),
                                ),
                                Icon::Play,
                                palette.fg,
                                1.6,
                            );
                            if image_response.clicked() {
                                fs_util::open_external(&path.display().to_string());
                            }
                        }
                    } else {
                        ui.label(
                            RichText::new(t(
                                lang,
                                "This media file could not be previewed.",
                                "Não foi possível pré-visualizar este arquivo de mídia.",
                            ))
                            .size(11.0)
                            .color(palette.error),
                        );
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.add_space(((ui.available_width() - 210.0) * 0.5).max(0.0));
                        if ui.button(t(lang, "Open externally", "Abrir externamente")).clicked() {
                            fs_util::open_external(&path.display().to_string());
                        }
                        if ui.button(t(lang, "Copy path", "Copiar caminho")).clicked() {
                            ui.ctx().copy_text(path.display().to_string());
                        }
                    });
                    ui.add_space(18.0);
                });
            });
    }

    fn draw_minimap(
        &mut self,
        ui: &mut Ui,
        rect: egui::Rect,
        doc_id: u64,
        text: &str,
        text_hash: u64,
        palette: &ThemePalette,
    ) {
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, palette.panel);
        painter.vline(
            rect.left() + 0.5,
            rect.y_range(),
            Stroke::new(1.0_f32, palette.border),
        );
        let width = rect.width().round().max(1.0) as u32;
        let height = rect.height().round().max(1.0) as u32;
        let valid = self.minimap_cache.as_ref().is_some_and(|cache| {
            cache.doc_id == doc_id
                && cache.text_hash == text_hash
                && cache.width == width
                && cache.height == height
        });
        if !valid {
            let bars = minimap_bars(text, rect.width(), rect.height(), palette);
            self.minimap_cache = Some(MinimapCache {
                doc_id,
                text_hash,
                width,
                height,
                bars,
            });
        }
        if let Some(cache) = &self.minimap_cache {
            let origin = rect.min.to_vec2();
            for (bar, color) in &cache.bars {
                ui.painter()
                    .rect_filled(bar.translate(origin), 0.5, *color);
            }
        }
    }

    fn show_editor_body(&mut self, ui: &mut Ui) {
        self.editor_hover = None;
        if self.docs.is_empty() {
            ScrollArea::vertical()
                .id_salt("kodemo-welcome-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| self.show_welcome_editor(ui));
            return;
        }
        let index = self.active;
        if let Some(kind) = self.docs[index].media {
            self.show_media_editor(ui, index, kind);
            return;
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let doc_id = self.docs[index].id;
        let language = self.docs[index].language;
        let mut text = std::mem::take(&mut self.docs[index].text);
        let mut cursor_char = self.docs[index].cursor_char;
        let pending_cursor = self.docs[index].pending_cursor.take();
        let mut edited = false;
        let editor_font_size = self.settings.effective_editor_font_size();
        let font = theme::editor_font(editor_font_size);
        let wrap = self.settings.word_wrap;
        let show_numbers = self.settings.line_numbers;
        let show_minimap = self.settings.minimap && ui.available_width() > 840.0;
        let id = editor_id(doc_id);
        let mut caret_anchor: Option<Pos2> = None;
        let mut editor_focused = false;
        // Kept for one frame so a single typed character can be paired with its
        // closing bracket, quote or HTML tag. Only cloned when a text event
        // actually arrived: copying the whole document every frame was a
        // measurable chunk of CPU (and heap churn) on large files.
        let typing = ui.input(|i| {
            i.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Text(_) | egui::Event::Paste(_)
                )
            })
        });
        let previous_text = if self.settings.auto_close && typing {
            Some(text.clone())
        } else {
            None
        };
        let mut force_cursor: Option<usize> = None;
        let mut select_all = false;
        let mut send_to_terminal: Option<String> = None;
        let active_file_for_terminal = self.active_path();
        let hover_root = self.workspace();
        let hover_doc_path = self.docs[index].path.clone();
        let mut editor_hover: Option<(PathBuf, egui::Rect)> = None;
        let mut hover_color: Option<ColorPickState> = None;
        // Ghost accept/cancel is resolved after the editor text is committed,
        // otherwise the accepted line would be overwritten by this frame.
        let mut ghost_action: Option<bool> = None;
        if let Some(cursor) = pending_cursor {
            let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(cursor))));
            state.store(ui.ctx(), id);
        }
        let line_count = text.lines().count().max(1);
        let digits = line_count.to_string().len().max(2) as f32;
        let gutter_width = if show_numbers {
            16.0 + digits * editor_font_size * 0.62
        } else {
            0.0
        };
        let full = ui.available_rect_before_wrap();
        let minimap_width = if show_minimap { 64.0 } else { 0.0 };
        let editor_width = (full.width() - minimap_width - 1.0).max(200.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.allocate_ui_with_layout(
                Vec2::new(editor_width, full.height()),
                Layout::top_down(Align::Min),
                |ui| {
                    editor_scroll_area(doc_id)
                        .show(ui, |ui| {
                            ui.set_min_width(editor_width.max(100.0));
                            ui.add_space(8.0);
                            ui.horizontal_top(|ui| {
                                let gutter_left = ui.cursor().left();
                                if show_numbers {
                                    ui.add_space(gutter_width);
                                }
                                let mut cache = self.highlight_cache.take();
                                let mut layouter = |ui: &Ui, text: &str, wrap_width: f32| {
                                    let width = if wrap { wrap_width } else { f32::INFINITY };
                                    let hash = util::fnv1a(text.as_bytes());
                                    if let Some(cached) = &cache {
                                        if cached.doc_id == doc_id
                                            && cached.text_hash == hash
                                            && cached.wrap_width == width
                                        {
                                            return cached.galley.clone();
                                        }
                                    }
                                    let job = syntax::highlight(
                                        text,
                                        language,
                                        font.clone(),
                                        width,
                                        &palette,
                                    );
                                    let galley = ui.fonts(|f| f.layout_job(job));
                                    cache = Some(HighlightCache {
                                        doc_id,
                                        text_hash: hash,
                                        wrap_width: width,
                                        galley: galley.clone(),
                                    });
                                    galley
                                };
                                let desired = (ui.available_width() - 12.0).max(280.0);
                                let output = TextEdit::multiline(&mut text)
                                    .id(id)
                                    .font(font.clone())
                                    .desired_width(desired)
                                    .desired_rows(28)
                                    .frame(false)
                                    .margin(Margin::ZERO)
                                    .lock_focus(true)
                                    .hint_text(t(lang, "Start typing…", "Comece a digitar…"))
                                    .layouter(&mut layouter)
                                    .show(ui);
                                self.highlight_cache = cache;
                                edited = output.response.changed();
                                editor_focused = output.response.has_focus();
                                // Selecting with the mouse past the top or bottom
                                // edge keeps scrolling while the button stays
                                // held, so a drag can reach text outside the
                                // visible area (and extend the selection there).
                                // Speed ramps with how far past the edge the
                                // pointer is.
                                if output.response.drag_started() {
                                    self.editor_selecting = true;
                                }
                                if self.editor_selecting
                                    && !ui.ctx().input(|i| i.pointer.primary_down())
                                {
                                    self.editor_selecting = false;
                                }
                                if self.editor_selecting {
                                    if let Some(pointer) = ui.ctx().pointer_interact_pos() {
                                        let clip = output.text_clip_rect;
                                        let edge = 26.0;
                                        let speed = if pointer.y < clip.top() + edge {
                                            let over = ((clip.top() + edge - pointer.y) / edge)
                                                .clamp(0.0, 2.0);
                                            14.0 + over * 30.0
                                        } else if pointer.y > clip.bottom() - edge {
                                            let over = ((pointer.y - (clip.bottom() - edge)) / edge)
                                                .clamp(0.0, 2.0);
                                            -(14.0 + over * 30.0)
                                        } else {
                                            0.0
                                        };
                                        if speed != 0.0 {
                                            ui.scroll_with_delta(Vec2::new(0.0, speed));
                                            ui.ctx().request_repaint();
                                        }
                                    }
                                }
                                let menu_response = output.response.clone();
                                menu_response.context_menu(|ui| {
                                    ui.set_min_width(170.0);
                                    if ui
                                        .button(t(lang, "Select All", "Selecionar tudo"))
                                        .clicked()
                                    {
                                        select_all = true;
                                        ui.close_menu();
                                    }
                                    ui.add_enabled(
                                        false,
                                        egui::Button::new(
                                            RichText::new("Ctrl+A")
                                                .size(9.5)
                                                .color(palette.fg_faint),
                                        )
                                        .frame(false),
                                    );
                                    ui.separator();
                                    let selection = output.cursor_range.and_then(|range| {
                                        let range = range.as_ccursor_range();
                                        let start = range.primary.index.min(range.secondary.index);
                                        let end = range.primary.index.max(range.secondary.index);
                                        (end > start).then(|| {
                                            text.chars()
                                                .skip(start)
                                                .take(end - start)
                                                .collect::<String>()
                                        })
                                    });
                                    if ui
                                        .add_enabled(
                                            selection.is_some(),
                                            egui::Button::new(t(
                                                lang,
                                                "Run Selection in Terminal",
                                                "Executar seleção no terminal",
                                            )),
                                        )
                                        .clicked()
                                    {
                                        send_to_terminal = selection.clone();
                                        ui.close_menu();
                                    }
                                    if ui
                                        .button(t(
                                            lang,
                                            "Insert Path in Terminal",
                                            "Inserir caminho no terminal",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(path) = &active_file_for_terminal {
                                            send_to_terminal = Some(format!(
                                                "'{}'",
                                                path.display().to_string().replace('\'', "'\\''")
                                            ));
                                        }
                                        ui.close_menu();
                                    }
                                });
                                let jump = pending_cursor.is_some();
                                let mut current = cursor_char;
                                if let Some(range) = output.cursor_range {
                                    current = range.as_ccursor_range().primary.index;
                                }
                                if let Some(pointer) = ui.ctx().pointer_hover_pos() {
                                    if output.text_clip_rect.contains(pointer) {
                                        let cursor = output
                                            .galley
                                            .cursor_from_pos(pointer - output.galley_pos);
                                        if let Some(path) = editor_media_path(
                                            &text,
                                            cursor.ccursor.index,
                                            hover_root.as_deref(),
                                            hover_doc_path.as_deref(),
                                        ) {
                                            editor_hover = Some((
                                                path,
                                                egui::Rect::from_center_size(
                                                    pointer,
                                                    Vec2::splat(1.0),
                                                ),
                                            ));
                                        }
                                        if let Some((start, end, color)) =
                                            find_color_token(&text, cursor.ccursor.index)
                                        {
                                            hover_color = Some(ColorPickState {
                                                doc_id,
                                                start,
                                                end,
                                                color,
                                                hex_buffer: format!(
                                                    "#{:02X}{:02X}{:02X}",
                                                    color.r(),
                                                    color.g(),
                                                    color.b()
                                                ),
                                                anchor: pointer,
                                                hovered: true,
                                            });
                                        }
                                    }
                                }
                                if edited {
                                    if let Some(previous) = &previous_text {
                                        if let Some(adjusted) =
                                            auto_close_edit(&mut text, previous, current, language)
                                        {
                                            current = adjusted;
                                            force_cursor = Some(adjusted);
                                            ui.ctx().request_repaint();
                                        }
                                    }
                                }
                                if let Some(suggestion) = self.ai.suggestion.clone() {
                                    if suggestion.start == current {
                                        self.ghost_shown_at.get_or_insert_with(Instant::now);
                                        let cursor =
                                            output.galley.from_ccursor(CCursor::new(current));
                                        let caret = output.galley.pos_from_cursor(&cursor);
                                        let mut start_pos =
                                            caret.min + output.galley_pos.to_vec2();
                                        // If there is real code to the right of the
                                        // caret, start the hint after that text so the
                                        // block never covers an existing character.
                                        let cursor_byte = util::char_to_byte(&text, current);
                                        let suffix_chars = text[cursor_byte..]
                                            .split('\n')
                                            .next()
                                            .unwrap_or("")
                                            .chars()
                                            .count();
                                        if suffix_chars > 0 {
                                            let end_cursor = output
                                                .galley
                                                .from_ccursor(CCursor::new(current + suffix_chars));
                                            let end = output.galley.pos_from_cursor(&end_cursor);
                                            start_pos = Pos2::new(
                                                end.min.x + output.galley_pos.x + 8.0,
                                                end.min.y + output.galley_pos.y,
                                            );
                                        }
                                        let clip = output.text_clip_rect;
                                        let painter = ui.painter().with_clip_rect(clip);
                                        let ghost_color = theme::alpha(palette.fg_faint, 170);
                                        // Reveal the suggestion token by token so a
                                        // burst of text does not flash over the code.
                                        let shown = ghost_reveal(
                                            &suggestion.text,
                                            self.ghost_shown_at
                                                .map(|start| start.elapsed())
                                                .unwrap_or(Duration::from_secs(1)),
                                        );
                                        if shown.chars().count()
                                            < suggestion.text.chars().count()
                                        {
                                            ui.ctx().request_repaint_after(
                                                Duration::from_millis(22),
                                            );
                                        }
                                        // Keep the preview to one line so the block
                                        // occupies only the caret's row. Accepting Tab
                                        // still inserts the complete multi-line hint.
                                        let preview = shown
                                            .split('\n')
                                            .find(|line| !line.trim().is_empty())
                                            .unwrap_or("")
                                            .trim_start();
                                        let preview = if preview.is_empty() {
                                            String::new()
                                        } else if shown.contains('\n') {
                                            format!("{preview} …")
                                        } else {
                                            preview.to_owned()
                                        };
                                        let first = painter.layout_no_wrap(
                                            preview,
                                            font.clone(),
                                            ghost_color,
                                        );
                                        let text_rect = egui::Rect::from_min_size(
                                            start_pos,
                                            first.size(),
                                        );
                                        // An opaque inline chip that starts at the
                                        // caret and never paints over source text.
                                        let block = egui::Rect::from_min_max(
                                            text_rect.min,
                                            Pos2::new(
                                                text_rect.right() + 14.0,
                                                text_rect.bottom(),
                                            ),
                                        );
                                        let ghost_radius = button_radius(ui);
                                        // The ghost chip stays opaque even when the
                                        // editor background is translucent, so ghost
                                        // text never mixes with the wallpaper.
                                        painter.rect_filled(
                                            block,
                                            ghost_radius,
                                            palette.editor,
                                        );
                                        painter.rect_stroke(
                                            block,
                                            ghost_radius,
                                            Stroke::new(
                                                1.0_f32,
                                                theme::alpha(palette.accent, 120),
                                            ),
                                            egui::StrokeKind::Inside,
                                        );
                                        painter.galley(
                                            start_pos + Vec2::new(7.0, 0.0),
                                            first.clone(),
                                            ghost_color,
                                        );
                                        let ghost_rect = block.intersect(clip);
                                        let pointer = ui.ctx().pointer_hover_pos();
                                        let over_ghost = ghost_rect.is_positive()
                                            && pointer.is_some_and(|p| {
                                                ghost_rect.expand(2.0).contains(p)
                                            });
                                        let over_controls = pointer.is_some_and(|p| {
                                            self.ghost_controls_rect
                                                .is_some_and(|rect| rect.expand(2.0).contains(p))
                                        });
                                        // Clicking the ghost text itself accepts it,
                                        // exactly like pressing Tab.
                                        if over_ghost
                                            && ui.input(|i| i.pointer.primary_clicked())
                                        {
                                            ghost_action = Some(true);
                                        }
                                        if !self.completion.open && (over_ghost || over_controls) {
                                            ui.ctx()
                                                .set_cursor_icon(egui::CursorIcon::PointingHand);
                                            let clip = output.text_clip_rect;
                                            let x = (ghost_rect.right() + 8.0)
                                                .min(clip.right() - 148.0)
                                                .max(clip.left());
                                            let y = (ghost_rect.bottom() + 4.0)
                                                .min(clip.bottom() - 32.0)
                                                .max(clip.top());
                                            let area = egui::Area::new(Id::new((
                                                "kodemo-ghost-controls",
                                                doc_id,
                                            )))
                                            .order(egui::Order::Foreground)
                                            .fixed_pos(Pos2::new(x, y))
                                            .constrain(true)
                                            .show(ui.ctx(), |ui| {
                                                Frame::popup(ui.style())
                                                    .fill(palette.panel)
                                                    .stroke(Stroke::new(
                                                        1.0_f32,
                                                        palette.border_strong,
                                                    ))
                                                    .corner_radius(ui.style().visuals.window_corner_radius)
                                                    .inner_margin(Margin::symmetric(4, 3))
                                                    .show(ui, |ui| {
                                                        ui.horizontal(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 4.0;
                                                            if ui
                                                                .small_button(t(
                                                                    lang, "Accept", "Aceitar",
                                                                ))
                                                                .clicked()
                                                            {
                                                                ghost_action = Some(true);
                                                            }
                                                            if ui
                                                                .small_button(t(
                                                                    lang, "Cancel", "Cancelar",
                                                                ))
                                                                .clicked()
                                                            {
                                                                ghost_action = Some(false);
                                                            }
                                                        });
                                                    });
                                            });
                                            self.ghost_controls_rect = Some(area.response.rect);
                                        } else {
                                            self.ghost_controls_rect = None;
                                        }
                                    }
                                }
                                {
                                    let cursor = output.galley.from_ccursor(CCursor::new(current));
                                    let caret = output.galley.pos_from_cursor(&cursor);
                                    caret_anchor = Some(
                                        output.galley_pos
                                            + caret.left_bottom().to_vec2()
                                            + Vec2::new(0.0, 2.0),
                                    );
                                    // Search results and "Go to line" jumps must
                                    // actually scroll the target line into view.
                                    if jump {
                                        output.response.request_focus();
                                        let rect = egui::Rect::from_min_size(
                                            output.galley_pos + caret.min.to_vec2(),
                                            Vec2::new(1.0, caret.height().max(4.0)),
                                        );
                                        ui.scroll_to_rect(
                                            rect.expand2(Vec2::new(0.0, editor_font_size)),
                                            Some(Align::Center),
                                        );
                                    }
                                }
                                draw_diagnostic_underlines(
                                    ui,
                                    &output.galley,
                                    output.galley_pos,
                                    output.text_clip_rect,
                                    &self.ai_underlines,
                                    current,
                                    palette.error,
                                );
                                cursor_char = current;
                                if show_numbers {
                                    let top = output.galley_pos.y;
                                    let bottom = (top + output.galley.size().y)
                                        .max(top + ui.available_height());
                                    let gutter = egui::Rect::from_min_max(
                                        Pos2::new(gutter_left, top - 8.0),
                                        Pos2::new(gutter_left + gutter_width, bottom),
                                    );
                                    let painter = ui.painter();
                                    painter.rect_filled(gutter, 0.0, palette.editor);
                                    painter.vline(
                                        gutter.right() - 0.5,
                                        gutter.y_range(),
                                        Stroke::new(1.0_f32, palette.border),
                                    );
                                    // Clip to the gutter itself: the text clip
                                    // starts at the code, which would hide the
                                    // numbers on the left of it.
                                    let painter =
                                        painter.with_clip_rect(gutter.intersect(ui.clip_rect()));
                                    // A line the review would change gets a red
                                    // tint over its row and a green (fix) or red
                                    // (removal) marker beside its number, so the
                                    // wrong code and the correction are obvious
                                    // without opening the review card.
                                    let line_painter =
                                        ui.painter().with_clip_rect(output.text_clip_rect);
                                    let mut line = 1usize;
                                    let mut draw_number = true;
                                    for row in &output.galley.rows {
                                        let y = top + row.rect.top();
                                        if draw_number {
                                            if let Some(edit) = self
                                                .ai_review_edits
                                                .iter()
                                                .find(|edit| edit.line + 1 == line)
                                            {
                                                let (mark, color) = if edit.text.is_some() {
                                                    ("+", palette.success)
                                                } else {
                                                    ("-", palette.error)
                                                };
                                                line_painter.rect_filled(
                                                    egui::Rect::from_min_size(
                                                        Pos2::new(
                                                            gutter.right() + 1.0,
                                                            y,
                                                        ),
                                                        Vec2::new(
                                                            (output.text_clip_rect.right()
                                                                - gutter.right()
                                                                - 2.0)
                                                                .max(0.0),
                                                            row.rect.height(),
                                                        ),
                                                    ),
                                                    2.0,
                                                    theme::alpha(palette.error, 28),
                                                );
                                                painter.text(
                                                    Pos2::new(gutter.left() + 3.0, y),
                                                    Align2::LEFT_TOP,
                                                    mark,
                                                    font.clone(),
                                                    color,
                                                );
                                            }
                                            painter.text(
                                                Pos2::new(gutter.right() - 7.0, y),
                                                Align2::RIGHT_TOP,
                                                line.to_string(),
                                                font.clone(),
                                                palette.fg_faint,
                                            );
                                        }
                                        if row.ends_with_newline {
                                            line += 1;
                                            draw_number = true;
                                        } else {
                                            draw_number = false;
                                        }
                                    }
                                }
                            });
                            ui.add_space(24.0);
                        });
                },
            );
            if show_minimap {
                let (rect, _) = ui.allocate_exact_size(
                    Vec2::new(minimap_width, full.height()),
                    Sense::hover(),
                );
                let text_hash = self
                    .highlight_cache
                    .as_ref()
                    .filter(|cached| cached.doc_id == doc_id)
                    .map(|cached| cached.text_hash)
                    .unwrap_or_else(|| util::fnv1a(text.as_bytes()));
                self.draw_minimap(ui, rect, doc_id, &text, text_hash, &palette);
            }
        });
        self.editor_hover = editor_hover;
        self.docs[index].text = text;
        self.docs[index].cursor_char = cursor_char;
        if let Some(command) = send_to_terminal {
            self.show_panel = true;
            self.panel_tab = PanelTab::Terminal;
            self.terminal.insert_command(command);
        }
        if select_all {
            let end = self.docs[index].text.chars().count();
            let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(end),
            )));
            state.store(ui.ctx(), id);
            ui.ctx().memory_mut(|memory| memory.request_focus(id));
            self.docs[index].cursor_char = end;
            ui.ctx().request_repaint();
            self.invalidate_ai();
        }
        if force_cursor.is_some() {
            self.docs[index].pending_cursor = force_cursor;
        }
        self.refresh_completion(ui.ctx(), doc_id, cursor_char, caret_anchor, full, editor_focused);
        match ghost_action {
            Some(true) => self.accept_ghost(),
            Some(false) => {
                self.ai.suggestion = None;
                self.ai_due = None;
                self.ghost_controls_rect = None;
            }
            None => {}
        }
        if edited {
            if let Some((start, end, color)) =
                find_color_token(&self.docs[index].text, cursor_char)
            {
                if let Some(anchor) = caret_anchor {
                    self.completion.close();
                    self.color_pick = Some(ColorPickState {
                        doc_id,
                        start,
                        end,
                        color,
                        hex_buffer: format!(
                            "#{:02X}{:02X}{:02X}",
                            color.r(),
                            color.g(),
                            color.b()
                        ),
                        anchor,
                        hovered: false,
                    });
                }
            } else {
                self.color_pick = None;
            }
            self.docs[index].last_edit = Instant::now();
            self.ai.suggestion = None;
            self.ai_underlines.clear();
            self.ai_review_edits.clear();
            self.ai_due = None;
            self.ghost_attempts = 0;
            self.ghost_controls_rect = None;
            // Normal typing asks for a fresh short hint again.
            self.ai.reset_boost();
            self.schedule_ai();
            ui.ctx().request_repaint();
        }
        if self.color_pick.as_ref().is_none_or(|state| state.hovered) {
            self.color_pick = hover_color;
        }
    }

    fn show_welcome_editor(&mut self, ui: &mut Ui) {
        let palette = self.palette.clone();
        let lang = self.lang();
        let mut command = None;
        let mut open = None;
        let recent_files = self.settings.recent_files.clone();
        let recent_folders = self.settings.recent_folders.clone();
        let workspace = self.workspace();
        ui.add_space(24.0);
        // Identical, responsive padding on both sides keeps the start page
        // balanced from a narrow editor to a full-screen window.
        let full_width = ui.available_width();
        let pad = (full_width * 0.07).clamp(14.0, 64.0);
        let content_width = (full_width - pad * 2.0).max(220.0);
        ui.horizontal_top(|ui| {
            ui.add_space(pad);
            ui.vertical(|ui| {
                ui.set_width(content_width);
                ui.vertical_centered(|ui| {
            if let Some(texture) = self.logo.clone() {
                ui.add(
                    egui::Image::from_texture(&texture)
                        .fit_to_exact_size(Vec2::splat(92.0)),
                );
            }
            ui.add_space(10.0);
            ui.label(
                RichText::new("Kodemo")
                    .font(theme::display_font(30.0))
                    .color(palette.fg),
            );
            ui.label(
                RichText::new(t(
                    lang,
                    "A quiet desktop IDE, written in Rust.",
                    "Uma IDE de desktop tranquila, escrita em Rust.",
                ))
                .size(12.5)
                .color(palette.fg_muted),
            );
            ui.add_space(18.0);
            // Keep the large action cards readable when the sidebar widens
            // or the live preview narrows the editor.
            let mut actions = vec![
                (Icon::Plus, t(lang, "New file", "Novo arquivo"), Command::NewFile),
                (Icon::Folder, t(lang, "Create folder", "Criar pasta"), Command::NewFolder),
                (Icon::File, t(lang, "Open file", "Abrir arquivo"), Command::OpenFile),
                (Icon::FolderOpen, t(lang, "Open folder", "Abrir pasta"), Command::OpenFolder),
                (Icon::Command, t(lang, "Commands", "Comandos"), Command::CommandPalette),
            ];
            if self.settings.ai_enabled
                && (self.settings.find_model().is_some()
                    || self.settings.find_llama_server().is_some())
            {
                actions.push((
                    Icon::Sparkle,
                    t(lang, "Generate Project", "Gerar projeto"),
                    Command::GenerateProject,
                ));
            }
            let gap = 6.0;
            let available = ui.available_width();
            let columns = if available >= 610.0 {
                6
            } else if available >= 490.0 {
                4
            } else if available >= 242.0 {
                2
            } else {
                1
            };
            for row in actions.chunks(columns) {
                let row_width = row.len() as f32 * 118.0
                    + row.len().saturating_sub(1) as f32 * gap;
                ui.horizontal(|ui| {
                    ui.add_space(((available - row_width) * 0.5).max(0.0));
                    for (index, (icon, label, action)) in row.iter().enumerate() {
                        if index > 0 {
                            ui.add_space(gap);
                        }
                        if welcome_action(ui, *icon, label, &palette) {
                            command = Some(action.clone());
                        }
                    }
                });
                ui.add_space(gap);
            }
            ui.add_space(18.0);
            if let Some(workspace) = &workspace {
                ui.label(
                    RichText::new(t(lang, "Workspace", "Workspace"))
                        .size(10.0)
                        .color(palette.fg_faint),
                );
                ui.label(
                    RichText::new(util::shorten_path(workspace, 70))
                        .size(11.0)
                        .color(palette.fg_muted),
                );
            }
            ui.add_space(10.0);
            if !recent_files.is_empty() || !recent_folders.is_empty() {
                // Centre the whole recent group: measure the widest row and
                // the heading pair, then draw both inside one centred block so
                // the section lines up with the centred start-page hero
                // instead of hugging the window edge.
                let row_font = FontId::proportional(11.0);
                let mut block_width: f32 = 0.0;
                for file in recent_files.iter().take(6) {
                    let path = PathBuf::from(file);
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(file);
                    let row = format!("{}  {}", name, util::shorten_path(&path, 44));
                    block_width = block_width.max(
                        ui.painter()
                            .layout_no_wrap(row, row_font.clone(), palette.fg_muted)
                            .size()
                            .x
                            + 22.0,
                    );
                }
                for folder in recent_folders.iter().take(4) {
                    let path = PathBuf::from(folder);
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(folder);
                    let row = format!("{}  {}", name, util::shorten_path(&path, 44));
                    block_width = block_width.max(
                        ui.painter()
                            .layout_no_wrap(row, row_font.clone(), palette.fg_faint)
                            .size()
                            .x
                            + 22.0,
                    );
                }
                let block_width = block_width.min(ui.available_width()).max(80.0);
                let block_left = ((ui.available_width() - block_width) * 0.5).max(0.0);
                let recent_label = t(lang, "Recent", "Recentes");
                let close_label = t(lang, "Close All", "Fechar tudo");
                let header_width = ui
                    .painter()
                    .layout_no_wrap(
                        recent_label.to_owned(),
                        FontId::proportional(10.0),
                        palette.fg_faint,
                    )
                    .size()
                    .x
                    + 8.0
                    + ui
                        .painter()
                        .layout_no_wrap(
                            close_label.to_owned(),
                            FontId::proportional(10.0),
                            palette.fg_faint,
                        )
                        .size()
                        .x;
                let header_left = block_left + ((block_width - header_width) * 0.5).max(0.0);
                // One 16 px row puts "Recent" and "Close All" on the same
                // baseline; before this the button's own padding made the row
                // taller and pushed the first entry down.
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 16.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add_space(header_left);
                        ui.label(
                            RichText::new(recent_label)
                                .size(10.0)
                                .color(palette.fg_faint),
                        );
                        // Keep the action next to the heading instead of
                        // parking it at the far edge of a wide window. It is a
                        // label rather than a framed button so both texts use
                        // the same font metrics and share one baseline; the
                        // button's padding used to sit it a pixel or two low.
                        ui.add_space(8.0);
                        if ui
                            .add(
                                egui::Label::new(
                                    RichText::new(close_label)
                                        .size(10.0)
                                        .color(palette.fg_faint),
                                )
                                .sense(Sense::click()),
                            )
                            .on_hover_text(t(
                                lang,
                                "Forget every recent file and folder",
                                "Esquecer todos os arquivos e pastas recentes",
                            ))
                            .clicked()
                        {
                            command = Some(Command::ClearRecent);
                        }
                    },
                );
                ui.add_space(4.0);
                // Keep the list tight: a 1 px gap between 17 px rows reads as
                // one group instead of a stack of floating entries.
                ui.spacing_mut().item_spacing = Vec2::new(2.0, 1.0);
                for file in recent_files.iter().take(6) {
                    let path = PathBuf::from(file);
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(file)
                        .to_owned();
                    ui.allocate_ui_with_layout(
                        Vec2::new(ui.available_width(), 17.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            // Keep the remove control right next to the name:
                            // the default 8 px item gap plus an extra spacer made
                            // the row look like two unrelated widgets.
                            ui.spacing_mut().item_spacing.x = 2.0;
                            ui.add_space(block_left);
                            let row = format!(
                                "{}  {}",
                                name,
                                util::shorten_path(&path, 44)
                            );
                            // Size the clickable label to its text instead of
                            // the full row, so the remove button stays beside
                            // the name and long paths truncate instead.
                            let color = palette.fg_muted;
                            let text_width = ui
                                .painter()
                                .layout_no_wrap(
                                    row.clone(),
                                    FontId::proportional(11.0),
                                    color,
                                )
                                .size()
                                .x;
                            let width = text_width
                                .min((ui.available_width() - 22.0).max(40.0));
                            let clicked = ui
                                .allocate_ui_with_layout(
                                    Vec2::new(width, 17.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(row)
                                                    .size(11.0)
                                                    .color(color),
                                            )
                                            .truncate()
                                            .sense(Sense::click()),
                                        )
                                        .clicked()
                                    },
                                )
                                .inner;
                            if clicked {
                                open = Some(path.clone());
                            }
                            if small_icon_button(
                                ui,
                                Icon::Close,
                                &palette,
                                t(lang, "Remove from recent", "Remover dos recentes"),
                            )
                            .clicked()
                            {
                                command = Some(Command::ForgetRecent(file.clone(), false));
                            }
                        },
                    );
                }
                for folder in recent_folders.iter().take(4) {
                    let path = PathBuf::from(folder);
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(folder)
                        .to_owned();
                    ui.allocate_ui_with_layout(
                        Vec2::new(ui.available_width(), 17.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            ui.add_space(block_left);
                            let row = format!(
                                "{}  {}",
                                name,
                                util::shorten_path(&path, 44)
                            );
                            let color = palette.fg_faint;
                            let text_width = ui
                                .painter()
                                .layout_no_wrap(
                                    row.clone(),
                                    FontId::proportional(11.0),
                                    color,
                                )
                                .size()
                                .x;
                            let width = text_width
                                .min((ui.available_width() - 22.0).max(40.0));
                            let clicked = ui
                                .allocate_ui_with_layout(
                                    Vec2::new(width, 17.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(row)
                                                    .size(11.0)
                                                    .color(color),
                                            )
                                            .truncate()
                                            .sense(Sense::click()),
                                        )
                                        .clicked()
                                    },
                                )
                                .inner;
                            if clicked {
                                command = Some(Command::OpenRecentFolder(folder.clone()));
                            }
                            if small_icon_button(
                                ui,
                                Icon::Close,
                                &palette,
                                t(lang, "Remove from recent", "Remover dos recentes"),
                            )
                            .clicked()
                            {
                                command = Some(Command::ForgetRecent(folder.clone(), true));
                            }
                        },
                    );
                }
            }
            ui.add_space(12.0);
            ui.label(
                RichText::new(t(
                    lang,
                    "Ctrl+P quick open · Ctrl+Shift+P commands · Ctrl+Alt+P live preview",
                    "Ctrl+P abrir rápido · Ctrl+Shift+P comandos · Ctrl+Alt+P prévia ao vivo",
                ))
                .size(10.0)
                .color(palette.fg_faint),
            );
                });
            });
        });
        if let Some(command) = command {
            self.pending_command = Some(command);
        }
        if let Some(path) = open {
            self.pending_open = Some((path, None));
        }
    }

    fn refresh_completion(
        &mut self,
        ctx: &egui::Context,
        doc_id: u64,
        cursor: usize,
        anchor: Option<Pos2>,
        bounds: egui::Rect,
        focused: bool,
    ) {
        if !self.settings.auto_complete
            || self.overlay_open(ctx)
            || self.color_pick.is_some()
            || self.design_open
        {
            self.completion.close();
            return;
        }
        if !self.completion.keep_editor_focus(ctx, editor_id(doc_id), focused) {
            self.completion.close();
            return;
        }
        let (text, language) = {
            let Some(doc) = self.docs.get(self.active) else {
                self.completion.close();
                return;
            };
            if doc.id != doc_id {
                self.completion.close();
                return;
            }
            (doc.text.clone(), doc.language)
        };
        let text_hash = util::fnv1a(text.as_bytes());
        if self.completion.is_suppressed(doc_id, text_hash, cursor) {
            self.completion.close();
            return;
        }
        let (word, items) = if let Some(snippet) = assist::snippet_at_cursor(&text, cursor) {
            (
                snippet.clone(),
                assist::snippet_completions(&snippet.prefix, 12, self.lang()),
            )
        } else if let Some(path) = assist::path_at_cursor(&text, cursor) {
            let files = self.workspace_file_list().to_vec();
            let root = self.workspace();
            let needle = path.prefix.trim_start_matches("./").to_ascii_lowercase();
            let mut items = Vec::new();
            for file in files {
                let relative = root
                    .as_ref()
                    .and_then(|root| file.strip_prefix(root).ok())
                    .map(|path| path.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|| file.to_string_lossy().to_string());
                if relative.to_ascii_lowercase().starts_with(&needle)
                    && relative.to_ascii_lowercase() != needle
                {
                    let insert = if path.prefix.starts_with("./") {
                        format!("./{relative}")
                    } else {
                        relative.clone()
                    };
                    items.push(assist::CompletionItem {
                        text: insert,
                        label: None,
                        detail: "file",
                        keyword: false,
                    });
                    if items.len() >= 8 {
                        break;
                    }
                }
            }
            (path, items)
        } else {
            let Some(word) = assist::word_at_cursor(&text, cursor) else {
                self.completion.close();
                return;
            };
            let items = assist::completions(language, &word.prefix, &text, cursor, 8);
            (word, items)
        };
        if word.prefix.chars().count() < self.settings.completion_min_chars.max(1) {
            self.completion.close();
            return;
        }
        if self.completion.open
            && self.completion.doc_id == doc_id
            && self.completion.start == word.start
            && self.completion.prefix == word.prefix
            && self.completion.text_hash == text_hash
        {
            self.completion.anchor = anchor;
            self.completion.bounds = bounds;
            return;
        }
        if items.is_empty() {
            self.completion.close();
            return;
        }
        let same_prefix = self.completion.open
            && self.completion.doc_id == doc_id
            && self.completion.prefix == word.prefix;
        let selected = if same_prefix {
            self.completion.selected.min(items.len().saturating_sub(1))
        } else {
            0
        };
        self.completion = CompletionState {
            open: true,
            doc_id,
            start: word.start,
            prefix: word.prefix,
            text_hash,
            items,
            selected,
            scroll_to_selected: true,
            anchor,
            bounds,
            popup_rect: None,
            suppress: self.completion.suppress,
        };
        ctx.request_repaint();
    }

    fn accept_completion(&mut self, index: usize) {
        let Some(item) = self.completion.items.get(index).cloned() else {
            self.completion.close();
            return;
        };
        let (doc_id, start, prefix) = (
            self.completion.doc_id,
            self.completion.start,
            self.completion.prefix.clone(),
        );
        let mut accepted: Option<(u64, u64, usize)> = None;
        if let Some(doc) = self.docs.get_mut(self.active) {
            if doc.id == doc_id {
                let cursor = doc.cursor_char.min(doc.text.chars().count());
                let actual: String = doc
                    .text
                    .chars()
                    .skip(start)
                    .take(cursor.saturating_sub(start))
                    .collect();
                if actual == prefix {
                    let byte_start = util::char_to_byte(&doc.text, start);
                    let byte_end = util::char_to_byte(&doc.text, cursor);
                    doc.text.replace_range(byte_start..byte_end, &item.text);
                    let cursor = start + item.text.chars().count();
                    doc.cursor_char = cursor;
                    doc.pending_cursor = Some(cursor);
                    doc.last_edit = Instant::now();
                    accepted = Some((doc_id, util::fnv1a(doc.text.as_bytes()), cursor));
                }
            }
        }
        self.completion.close();
        if let Some(state) = accepted {
            self.completion.suppress = Some(state);
            self.invalidate_ai();
            self.invalidate_editor();
        }
    }

    fn show_completion(&mut self, ctx: &egui::Context) {
        if !self.completion.open
            || self.completion.items.is_empty()
            || self.overlay_open(ctx)
        {
            return;
        }
        let Some(anchor) = self.completion.anchor else {
            return;
        };
        let palette = self.palette.clone();
        let lang = self.lang();
        let mut items = self.completion.items.clone();
        let word_count = items.len();
        let ghost = self.active_doc().and_then(|doc| {
            self.completion.matching_ghost(self.ai.suggestion.as_ref(), doc.id, doc.cursor_char)
        });
        let has_ghost = ghost.is_some();
        if let Some(ghost) = ghost {
            let preview = ghost.text.lines().find(|line| !line.trim().is_empty())
                .unwrap_or(&ghost.text).trim();
            items.push(assist::CompletionItem {
                text: ghost.text.clone(),
                label: Some(format!("AI: {}", util::trimmed_center(preview, 30))),
                detail: "AI",
                keyword: false,
            });
        }
        let prefix = self.completion.prefix.clone();
        let selected = self.completion.selected;
        let mut clicked = None;
        let mut hovered = None;
        let screen = ctx.screen_rect();
        let width = (self.completion.bounds.width() - 12.0).clamp(238.0, 342.0);
        let row_height = 24.0;
        let list_height = (items.len() as f32 * (row_height + 1.0))
            .min((screen.height() - 50.0).max(row_height));
        let height = list_height + 26.0;
        let x = (anchor.x + 2.0)
            .clamp(screen.left() + 8.0, (screen.right() - width - 8.0).max(screen.left() + 8.0));
        let y = if anchor.y + 4.0 + height <= screen.bottom() - 8.0 {
            anchor.y + 4.0
        } else {
            (anchor.y - height - 8.0).max(screen.top() + 8.0)
        };
        let popup = egui::Area::new(Id::new("kodemo-completion-popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(x, y))
            .constrain(false)
            .show(ctx, |ui| {
                Frame::popup(ctx.style().as_ref())
                    .fill(palette.panel)
                    .stroke(Stroke::new(1.0_f32, palette.border_strong))
                    .corner_radius(ui.style().visuals.window_corner_radius)
                    .inner_margin(Margin::symmetric(6, 5))
                    .show(ui, |ui| {
                        ui.set_width(width - 12.0);
                        ui.spacing_mut().item_spacing.y = 1.0;
                        completion_scroll_area(list_height)
                            .show(ui, |ui| {
                                for (index, item) in items.iter().enumerate() {
                                    let (rect, response) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), row_height),
                                        Sense::click(),
                                    );
                                    if response.hovered()
                                        && ui.input(|input| input.pointer.delta() != Vec2::ZERO)
                                    {
                                        hovered = Some(index);
                                    }
                                    if response.clicked() {
                                        clicked = Some(index);
                                    }
                                    if index == selected && self.completion.scroll_to_selected {
                                        response.scroll_to_me(None);
                                    }
                                    let fill = if index == selected {
                                        theme::alpha(palette.accent, 26)
                                    } else if response.hovered() {
                                        palette.hover
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    let painter = ui.painter();
                                    if fill != Color32::TRANSPARENT {
                                        painter.rect_filled(rect, 5.0, fill);
                                    }
                                    let marker = egui::Rect::from_center_size(
                                        Pos2::new(rect.left() + 11.0, rect.center().y),
                                        Vec2::splat(6.0),
                                    );
                                    painter.circle_filled(
                                        marker.center(),
                                        2.6,
                                        if item.keyword { palette.accent } else { palette.fg_faint },
                                    );
                                    let font = FontId::monospace(11.8);
                                    let shown = item.label.as_deref().unwrap_or(&item.text);
                                    let matched_count = if index == word_count && has_ghost {
                                        0
                                    } else {
                                        prefix.chars().count().min(shown.chars().count())
                                    };
                                    let matched: String = shown.chars().take(matched_count).collect();
                                    let rest: String = shown.chars().skip(matched_count).collect();
                                    let matched_galley = painter.layout_no_wrap(
                                        matched,
                                        font.clone(),
                                        palette.accent,
                                    );
                                    let rest_galley =
                                        painter.layout_no_wrap(rest, font.clone(), palette.fg);
                                    let text_x = rect.left() + 22.0;
                                    let text_y =
                                        rect.center().y - matched_galley.size().y * 0.5;
                                    painter.galley(
                                        Pos2::new(text_x, text_y),
                                        matched_galley.clone(),
                                        palette.accent,
                                    );
                                    painter.galley(
                                        Pos2::new(text_x + matched_galley.size().x, text_y),
                                        rest_galley,
                                        palette.fg,
                                    );
                                    painter.text(
                                        Pos2::new(rect.right() - 4.0, rect.center().y),
                                        Align2::RIGHT_CENTER,
                                        item.detail,
                                        FontId::proportional(8.8),
                                        palette.fg_faint,
                                    );
                                }
                            });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(if has_ghost {
                                t(lang, "Tab accept · Ctrl+Enter AI · Esc dismiss",
                                    "Tab aceita · Ctrl+Enter IA · Esc fecha")
                            } else {
                                t(lang, "Tab  accept     Esc  dismiss",
                                    "Tab  aceitar     Esc  fechar")
                            })
                            .size(8.8)
                            .color(palette.fg_faint),
                        );
                    });
            });
            crate::wallpaper::paint_popup_blur(ctx, &mut self.wallpaper, self.settings.ui_blur, self.settings.ui_opacity, popup.response.rect, self.settings.ui_roundness as f32);
        self.completion.popup_rect = Some(popup.response.rect);
        self.completion.scroll_to_selected = false;
        if let Some(index) = clicked {
            match self.completion.selection_action(index, has_ghost) {
                CompletionKey::Accept(index) => self.accept_completion(index),
                CompletionKey::AcceptGhost => self.accept_ghost(),
                CompletionKey::None | CompletionKey::Handled => {}
            }
        } else if let Some(index) = hovered {
            if selected != index {
                self.completion.selected = index;
                ctx.request_repaint();
            }
        } else {
            self.completion.selected = selected;
        }
    }

    fn accept_ghost(&mut self) {
        let Some(suggestion) = self.ai.suggestion.take() else {
            return;
        };
        if suggestion.text.is_empty() {
            return;
        }
        let Some(doc) = self.docs.get_mut(self.active) else {
            return;
        };
        // Clicking the ghost text moves the caret in the same frame, so accept
        // at the position the suggestion was requested for rather than
        // requiring the caret to still be there.
        let start = suggestion.start.min(doc.text.chars().count());
        let byte = util::char_to_byte(&doc.text, start);
        doc.text.insert_str(byte, &suggestion.text);
        let cursor = start + suggestion.text.chars().count();
        doc.cursor_char = cursor;
        doc.pending_cursor = Some(cursor);
        doc.last_edit = Instant::now();
        self.completion.close();
        self.ai_due = None;
        self.ghost_controls_rect = None;
        self.invalidate_editor();
        // Accepting one suggestion invites a longer one: the engine boosts its
        // budget and Kodemo asks again right away.
        self.ai.boost();
        self.schedule_ai();
        self.set_status(
            t(self.lang(), "Suggestion accepted", "Sugestão aceita"),
            StatusKind::Success,
        );
    }

    /// Ask the local model to review the whole open file. Unlike the inline
    /// ghost, this can propose insertions and deletions on any line.
    fn request_file_review(&mut self) {
        if !self.settings.ghost || !self.settings.ai_enabled {
            self.set_status(
                t(
                    self.lang(),
                    "Enable Local AI and ghost suggestions first.",
                    "Ative a IA local e as sugestões fantasma primeiro.",
                ),
                StatusKind::Warning,
            );
            return;
        }
        let Some(doc) = self.docs.get(self.active) else {
            self.set_status(
                t(self.lang(), "No file open", "Nenhum arquivo aberto"),
                StatusKind::Warning,
            );
            return;
        };
        if doc.media.is_some() {
            return;
        }
        let (text, language) = (doc.text.clone(), doc.language);
        // Red lines from a previous review no longer describe this answer.
        self.review_marked = false;
        self.ai_underlines.clear();
        self.ai_review_edits.clear();
        let model_running = self.ai.request_file_review(&text, language, &self.settings);
        // The local checks are already in `file_review` at this point, so the
        // window opens on the next frame with or without the model.
        self.review_marked = false;
        if model_running {
            self.set_status(
                t(
                    self.lang(),
                    "Reviewing the file — local checks are ready, Qwen is adding more…",
                    "Revisando o arquivo — as verificações locais estão prontas, o Qwen está acrescentando mais…",
                ),
                StatusKind::Info,
            );
        } else {
            self.set_status(
                t(
                    self.lang(),
                    "Local review ready. Start the AI chat model for a deeper review.",
                    "Revisão local pronta. Inicie o modelo de chat da IA para uma revisão mais profunda.",
                ),
                StatusKind::Info,
            );
        }
    }

    /// Apply a whole-file review atomically: every edit is resolved against
    /// the original line list, so line numbers never shift while applying.
    fn apply_file_review(&mut self) {
        let Some(review) = self.ai.file_review.take() else {
            return;
        };
        let Some(doc) = self.docs.get_mut(self.active) else {
            return;
        };
        if review.edits.is_empty() {
            return;
        }
        let mut lines: Vec<Option<String>> = doc
            .text
            .lines()
            .map(|line| Some(line.to_owned()))
            .collect();
        for edit in &review.edits {
            if edit.line < lines.len() {
                lines[edit.line] = edit.text.clone();
            }
        }
        let mut rebuilt: Vec<String> = lines.into_iter().flatten().collect();
        if doc.text.ends_with('\n') {
            rebuilt.push(String::new());
        }
        doc.text = rebuilt.join("\n");
        doc.cursor_char = 0;
        doc.pending_cursor = Some(0);
        doc.last_edit = Instant::now();
        self.ai.suggestion = None;
        self.invalidate_editor();
        self.set_status(
            t(
                self.lang(),
                "AI changes applied",
                "Alterações da IA aplicadas",
            ),
            StatusKind::Success,
        );
    }

    /// Floating card with the proposed whole-file changes.
    fn show_file_review(&mut self, ctx: &egui::Context) {
        let Some(review) = self.ai.file_review.clone() else {
            return;
        };
        if self.overlay_open(ctx) {
            return;
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let lines: Vec<String> = self
            .docs
            .get(self.active)
            .map(|doc| doc.text.lines().map(str::to_owned).collect())
            .unwrap_or_default();
        let mut accept = false;
        let mut dismiss = false;
        let screen = ctx.screen_rect();
        let width = 360.0_f32.min(screen.width() - 40.0);
let area = egui::Area::new(Id::new("kodemo-file-review"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(
                (screen.right() - width - 18.0).max(8.0),
                screen.top() + 46.0,
            ))
            .constrain(true)
            .show(ctx, |ui| {
                Frame::popup(ctx.style().as_ref())
                    .fill(palette.panel)
                    .stroke(Stroke::new(1.0_f32, palette.border_strong))
                    .corner_radius(ui.style().visuals.window_corner_radius)
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(width - 24.0);
                        ui.horizontal(|ui| {
                            icons::draw(
                                ui.painter(),
                                egui::Rect::from_center_size(
                                    ui.cursor().min + Vec2::new(8.0, 8.0),
                                    Vec2::splat(14.0),
                                ),
                                Icon::Sparkle,
                                palette.accent,
                                1.2,
                            );
                            ui.add_space(20.0);
                            ui.label(
                                RichText::new(t(lang, "PROPOSED CHANGES", "ALTERAÇÕES PROPOSTAS"))
                                    .size(9.6)
                                    .strong()
                                    .color(palette.fg_faint),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if small_icon_button(ui, Icon::Close, &palette, t(lang, "Dismiss", "Descartar")).clicked() {
                                    dismiss = true;
                                }
                            });
                        });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(t(
                                lang,
                                "The review read the whole file. Wrong lines are tinted red: + is the green correction, - removes the line. Qwen's extra rows only appear after they pass the same checks. Nothing changes until you accept.",
                                "A revisão leu o arquivo inteiro. As linhas erradas ficam vermelhas: + é a correção em verde e - remove a linha. As linhas extras do Qwen só aparecem depois de passarem nas mesmas verificações. Nada muda até você aceitar.",
                            ))
                            .size(9.8)
                            .color(palette.fg_muted),
                        );
                        ui.add_space(6.0);
                        if review.edits.is_empty() {
                            ui.label(
                                RichText::new(t(
                                    lang,
                                    "No file-wide suggestions right now.",
                                    "Nenhuma sugestão para o arquivo agora.",
                                ))
                                .size(10.2)
                                .color(palette.fg_faint),
                            );
                        }
                        for edit in review.edits.iter().take(6) {
                            let preview = edit.text.as_deref().map(str::to_owned).unwrap_or_else(|| {
                                t(lang, "delete this line", "excluir esta linha").to_owned()
                            });
                            let deleting = edit.text.is_none();
                            Frame::NONE
                                .fill(if deleting {
                                    theme::alpha(palette.error, 20)
                                } else {
                                    palette.panel_alt
                                })
                                .corner_radius(button_radius(ui))
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} {}",
                                                t(lang, "Line", "Linha"),
                                                edit.line + 1
                                            ))
                                            .size(9.0)
                                            .strong()
                                            .color(palette.fg_faint),
                                        );
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new(util::trimmed_center(&preview, 44))
                                                .size(10.0)
                                                .monospace()
                                                // Green is the fix, red is what
                                                // the current code gets.
                                                .color(if deleting {
                                                    palette.error
                                                } else {
                                                    palette.success
                                                }),
                                        )
                                        .on_hover_text(preview.clone());
                                    });
                                    if let Some(original) = lines.get(edit.line) {
                                        ui.label(
                                            RichText::new(util::trimmed_center(original, 52))
                                                .size(8.8)
                                                .monospace()
                                                .color(palette.error)
                                                .strikethrough(),
                                        );
                                    }
                                });
                            ui.add_space(3.0);
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let accept_enabled = !review.edits.is_empty();
                            if ui
                                .add_enabled(
                                    accept_enabled,
                                    egui::Button::new(
                                        RichText::new(t(lang, "Accept all", "Aceitar tudo"))
                                            .size(10.4)
                                            .color(palette.accent_fg),
                                    )
                                    .fill(palette.accent)
                                    .corner_radius(button_radius(ui)),
                                )
                                .clicked()
                            {
                                accept = true;
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t(lang, "Dismiss", "Descartar"))
                                            .size(10.4),
                                    )
                                    .fill(palette.panel_alt)
                                    .corner_radius(button_radius(ui)),
                                )
                                .clicked()
                            {
                                dismiss = true;
                            }
                        });
                    });
            });
            crate::wallpaper::paint_popup_blur(ctx, &mut self.wallpaper, self.settings.ui_blur, self.settings.ui_opacity, area.response.rect, self.settings.ui_roundness as f32);
        if accept {
            self.apply_file_review();
        } else if dismiss || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.ai.file_review = None;
        }
    }

    fn auto_save_docs(&mut self) {
        if !self.settings.auto_save {
            return;
        }
        let due: Vec<usize> = self
            .docs
            .iter()
            .enumerate()
            .filter(|(_, doc)| {
                doc.path.is_some()
                    && doc.modified()
                    && doc.last_edit.elapsed() > Duration::from_millis(1200)
            })
            .map(|(index, _)| index)
            .collect();
        for index in due {
            self.save_doc(index);
        }
    }
}

impl KodemoApp {
    fn set_prompt(&mut self, prompt: PromptDialog) {
        self.prompt_fading = false;
        self.prompt = Some(prompt);
        // Every button that asks for input reaches this function, so the
        // prompt cue does not have to be repeated at each call site.
        crate::sound::prompt();
    }

    fn set_confirm(&mut self, dialog: ConfirmDialog) {
        self.confirm_fading = false;
        self.confirm = Some(dialog);
        // A confirmation is the other kind of window that expects an answer.
        crate::sound::prompt();
    }

    fn show_prompt(&mut self, ctx: &egui::Context) {
        if self.prompt.is_none() {
            return;
        }
        let alpha = self.popup_alpha(
            ctx,
            Id::new("kodemo-prompt-dialog"),
            !self.prompt_fading,
        );
        if alpha <= 0.001 {
            self.prompt = None;
            self.prompt_fading = false;
            return;
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let mut submit = false;
        let mut cancel = false;
        let modal = Modal::new(Id::new("kodemo-prompt-dialog"))
            .frame(modal_frame_faded(&palette, alpha, self.settings.ui_roundness))
            .backdrop_color(Color32::from_black_alpha((110.0 * alpha) as u8))
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                if self.prompt_fading {
                    ui.disable();
                }
                ui.set_width(430.0);
                let Some(prompt) = self.prompt.as_mut() else {
                    return;
                };
                ui.label(
                    RichText::new(&prompt.title)
                        .size(14.5)
                        .strong()
                        .color(palette.fg),
                );
                ui.add_space(8.0);
                let response = ui.add(
                    TextEdit::singleline(&mut prompt.value)
                        .font(FontId::monospace(13.0))
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(7, 5)),
                );
                if prompt.just_opened {
                    response.request_focus();
                    prompt.just_opened = false;
                }
                if matches!(prompt.kind, PromptKind::NewFile(_)) && !prompt.value.trim().is_empty() {
                    let path = PathBuf::from(prompt.value.trim());
                    let language = Language::from_path(&path);
                    if language != Language::Plain {
                        ui.add_space(3.0);
                        ui.horizontal(|ui| {
                            let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                            icons::draw(
                                ui.painter(),
                                icon_rect,
                                icons::for_path(&path),
                                crate::explorer::file_color(&path, &palette),
                                1.1,
                            );
                            ui.label(
                                RichText::new(language.display())
                                    .size(10.2)
                                    .color(palette.fg_muted),
                            );
                        });
                    }
                }
                if let Some(err) = &prompt.error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).size(10.8).color(palette.error));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t(lang, "Enter to confirm · Esc to cancel", "Enter para confirmar · Esc para cancelar"))
                            .size(9.8)
                            .color(palette.fg_faint),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(t(lang, "OK", "OK"))
                                        .color(palette.accent_fg),
                                )
                                .fill(palette.accent)
                                .corner_radius(button_radius(ui)),
                            )
                            .clicked()
                        {
                            crate::sound::click();
                            submit = true;
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(t(lang, "Cancel", "Cancelar"))
                                        .color(palette.fg),
                                )
                                .fill(palette.panel_alt)
                                .corner_radius(button_radius(ui)),
                            )
                            .clicked()
                        {
                            crate::sound::click();
                            cancel = true;
                        }
                    });
                });
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    submit = true;
                }
            });
            crate::wallpaper::paint_popup_blur(ctx, &mut self.wallpaper, self.settings.ui_blur, self.settings.ui_opacity, modal.response.rect, self.settings.ui_roundness as f32);
        if modal.backdrop_response.clicked() || ctx.input(|i| i.key_pressed(Key::Escape)) {
            cancel = true;
        }
        if cancel {
            self.prompt_fading = true;
        } else if submit && !self.prompt_fading {
            if let Some(prompt) = self.prompt.clone() {
                self.prompt_fading = true;
                self.submit_prompt(prompt);
            }
        }
    }

    fn detect_missing_tool(&mut self) {
        // Only react to the shell's canonical failure line, not to arbitrary
        // Compiler and interpreter output that happens to contain the word
        // 'missing'. This also catches dash's `sh: 1: lua: not found` form.
        let recent = self
            .terminal
            .lines
            .iter()
            .rev()
            .take(40)
            .map(|line| line.text.to_ascii_lowercase())
            .collect::<Vec<_>>();
        let mut tools: Vec<(String, String)> = Vec::new();
        for line in &recent {
            if let Some((tool, package)) = run::missing_tool_in_line(line) {
                if !tools.iter().any(|(name, _)| name == tool) {
                    tools.push((tool.to_owned(), package.to_owned()));
                }
            }
        }
        if tools.is_empty() {
            return;
        }
        crate::sound::play(crate::sound::Sound::Error);
        self.missing_tool_fading = false;
        self.missing_tool = Some(MissingTool { tools });
    }

    fn show_missing_tool(&mut self, ctx: &egui::Context) {
        let Some(missing) = self.missing_tool.as_ref() else {
            return;
        };
        let alpha = self.popup_alpha(
            ctx,
            Id::new("kodemo-missing-tool"),
            !self.missing_tool_fading,
        );
        if alpha <= 0.001 {
            self.missing_tool = None;
            self.missing_tool_fading = false;
            return;
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let mut install = false;
        let mut cancel = false;
let modal = Modal::new(Id::new("kodemo-missing-tool"))
            .frame(modal_frame_faded(&palette, alpha, self.settings.ui_roundness))
            .backdrop_color(Color32::from_black_alpha((120.0 * alpha) as u8))
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                if self.missing_tool_fading {
                    ui.disable();
                }
                ui.set_width(390.0);
                ui.label(
                    RichText::new(t(lang, "Missing dependency", "Dependência ausente"))
                        .size(14.0)
                        .strong()
                        .color(palette.fg),
                );
                ui.add_space(5.0);
                let names = missing
                    .tools
                    .iter()
                    .map(|(tool, _)| tool.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let packages = missing.packages();
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "{} {}\n{}",
                            t(lang, "This task needs", "Esta tarefa precisa de"),
                            names,
                            t(
                                lang,
                                "Kodemo can install the matching apt packages after you authenticate.",
                                "O Kodemo pode instalar os pacotes apt correspondentes após a autenticação."
                            )
                        ))
                        .size(11.0)
                        .color(palette.fg_muted),
                    )
                    .wrap(),
                );
                ui.add_space(3.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("sudo apt install {packages}"))
                            .font(FontId::monospace(10.5))
                            .color(palette.fg_faint),
                    )
                    .wrap(),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(t(lang, "Install package", "Instalar pacote"))
                                    .size(10.5)
                                    .color(palette.accent_fg),
                            )
                            .fill(palette.accent)
                            .corner_radius(button_radius(ui)),
                        )
                        .clicked()
                    {
                        install = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(t(lang, "Not now", "Agora não")).size(10.5),
                            ),
                        )
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
            crate::wallpaper::paint_popup_blur(ctx, &mut self.wallpaper, self.settings.ui_blur, self.settings.ui_opacity, modal.response.rect, self.settings.ui_roundness as f32);
        if install {
            let command = format!("pkexec apt-get install -y {}", missing.packages());
            self.show_panel = true;
            self.panel_tab = PanelTab::Terminal;
            self.terminal.run_command(command);
            self.missing_tool_fading = true;
        } else if cancel {
            self.missing_tool_fading = true;
        }
    }

    fn show_confirm(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &self.confirm else {
            return;
        };
        let alpha = self.popup_alpha(
            ctx,
            Id::new("kodemo-confirm-dialog"),
            !self.confirm_fading,
        );
        if alpha <= 0.001 {
            self.confirm = None;
            self.confirm_fading = false;
            return;
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let kind = dialog.kind.clone();
        let message = dialog.message.clone();
        let is_delete = matches!(kind, ConfirmKind::Delete(_));
        let mut action = 0u8;
        let modal = Modal::new(Id::new("kodemo-confirm-dialog"))
            .frame(modal_frame_faded(&palette, alpha, self.settings.ui_roundness))
            .backdrop_color(Color32::from_black_alpha((110.0 * alpha) as u8))
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                if self.confirm_fading {
                    ui.disable();
                }
                ui.set_width(420.0);
                ui.horizontal_top(|ui| {
                    icons::draw(
                        ui.painter(),
                        egui::Rect::from_center_size(
                            ui.cursor().min + Vec2::new(9.0, 10.0),
                            Vec2::splat(17.0),
                        ),
                        Icon::Warning,
                        if is_delete {
                            palette.error
                        } else {
                            palette.warning
                        },
                        1.3,
                    );
                    ui.add_space(24.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(if is_delete {
                                t(lang, "Delete permanently?", "Excluir permanentemente?")
                            } else {
                                t(lang, "Unsaved changes", "Alterações não salvas")
                            })
                            .size(14.0)
                            .strong()
                            .color(palette.fg),
                        );
                        ui.add_space(4.0);
                        ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                            ui.label(
                                RichText::new(&message)
                                    .size(11.5)
                                    .color(palette.fg_muted),
                            );
                        });
                    });
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        match &kind {
                            ConfirmKind::Delete(_) => {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Delete", "Excluir"))
                                                .color(Color32::WHITE),
                                        )
                                        .fill(palette.error)
                                        .corner_radius(button_radius(ui)),
                                    )
                                    .clicked()
                                {
                                    action = 1;
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Cancel", "Cancelar"))
                                                .color(palette.fg),
                                        )
                                        .fill(palette.panel_alt)
                                        .corner_radius(button_radius(ui)),
                                    )
                                    .clicked()
                                {
                                    action = 3;
                                }
                            }
                            ConfirmKind::CloseTab(_) => {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Save", "Salvar"))
                                                .color(palette.accent_fg),
                                        )
                                        .fill(palette.accent)
                                        .corner_radius(button_radius(ui)),
                                    )
                                    .clicked()
                                {
                                    action = 1;
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Don't save", "Não salvar"))
                                                .color(palette.fg),
                                        )
                                        .fill(palette.panel_alt)
                                        .corner_radius(button_radius(ui)),
                                    )
                                    .clicked()
                                {
                                    action = 2;
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Cancel", "Cancelar"))
                                                .color(palette.fg_muted),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    action = 3;
                                }
                            }
                            ConfirmKind::CloseApp => {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Save all and quit", "Salvar tudo e sair"))
                                                .color(palette.accent_fg),
                                        )
                                        .fill(palette.accent)
                                        .corner_radius(button_radius(ui)),
                                    )
                                    .clicked()
                                {
                                    action = 1;
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Quit without saving", "Sair sem salvar"))
                                                .color(palette.fg),
                                        )
                                        .fill(palette.panel_alt)
                                        .corner_radius(button_radius(ui)),
                                    )
                                    .clicked()
                                {
                                    action = 2;
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Cancel", "Cancelar"))
                                                .color(palette.fg_muted),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    action = 3;
                                }
                            }
                            ConfirmKind::CloseProject => {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Save all and close project", "Salvar tudo e fechar projeto"))
                                                .color(palette.accent_fg),
                                        )
                                        .fill(palette.accent)
                                        .corner_radius(button_radius(ui)),
                                    )
                                    .clicked()
                                {
                                    action = 1;
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Close project without saving", "Fechar projeto sem salvar"))
                                                .color(palette.fg),
                                        )
                                        .fill(palette.panel_alt)
                                        .corner_radius(button_radius(ui)),
                                    )
                                    .clicked()
                                {
                                    action = 2;
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Cancel", "Cancelar"))
                                                .color(palette.fg_muted),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    action = 3;
                                }
                            }
                        }
                    });
                });
            });
            crate::wallpaper::paint_popup_blur(ctx, &mut self.wallpaper, self.settings.ui_blur, self.settings.ui_opacity, modal.response.rect, self.settings.ui_roundness as f32);
        // Every button in this dialog sets `action`; the backdrop and Escape
        // do not count as a button press.
        if action != 0 {
            crate::sound::click();
        }
        if modal.backdrop_response.clicked() || ctx.input(|i| i.key_pressed(Key::Escape)) {
            action = 3;
        }
        if action == 0 {
            return;
        }
        // Keep the dialog data around so it can fade out; it is dropped when
        // the animation reaches zero in show_confirm.
        self.confirm_fading = true;
        if action == 3 {
            return;
        }
        match kind {
            ConfirmKind::Delete(path) => self.confirm_action(ConfirmKind::Delete(path), ctx),
            ConfirmKind::CloseTab(index) => {
                if action == 1 {
                    let has_path = self
                        .docs
                        .get(index)
                        .map(|doc| doc.path.is_some())
                        .unwrap_or(false);
                    self.save_doc(index);
                    if has_path {
                        self.close_doc(index);
                    }
                } else {
                    self.close_doc(index);
                }
            }
            ConfirmKind::CloseProject => {
                if action == 1 {
                    self.save_all();
                }
                self.close_project();
            }
            ConfirmKind::CloseApp => {
                if action == 1 {
                    self.save_all();
                }
                self.allow_close = true;
                let _ = self.settings.save();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn show_quick_open(&mut self, ctx: &egui::Context) {
        let alpha = self.popup_alpha(
            ctx,
            Id::new("kodemo-quick-open"),
            self.quick.open,
        );
        if alpha <= 0.001 {
            return;
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let files_mode = self.quick.files_mode;
        let workspace = self.workspace();
        let commands = command_palette(lang);
        let mut close = false;
        let mut chosen_file: Option<PathBuf> = None;
        let mut chosen_command: Option<Command> = None;
        let modal = Modal::new(Id::new("kodemo-quick-open"))
            .frame(modal_frame_faded(&palette, alpha, self.settings.ui_roundness))
            .backdrop_color(Color32::from_black_alpha((100.0 * alpha) as u8))
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                if !self.quick.open {
                    ui.disable();
                }
                ui.set_width(620.0);
                let response = ui.add(
                    TextEdit::singleline(&mut self.quick.query)
                        .font(FontId::monospace(13.0))
                        .desired_width(f32::INFINITY)
                        .hint_text(if files_mode {
                            t(lang, "Search files by name…", "Buscar arquivos pelo nome…")
                        } else {
                            t(lang, "Type a command…", "Digite um comando…")
                        })
                        .margin(Margin::symmetric(7, 6)),
                );
                if self.quick.just_opened {
                    response.request_focus();
                    self.quick.just_opened = false;
                }
                if response.changed() {
                    self.quick.selected = 0;
                }
                ui.add_space(5.0);
                ui.separator();
                let needle = self.quick.query.trim().to_lowercase();
                let mut items: Vec<(String, String, Option<Command>, Option<PathBuf>)> = Vec::new();
                if files_mode {
                    for path in self.quick.files.iter().take(5000) {
                        let relative = workspace
                            .as_deref()
                            .and_then(|root| path.strip_prefix(root).ok())
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_else(|| path.display().to_string());
                        if needle.is_empty()
                            || relative.to_lowercase().contains(&needle)
                        {
                            let name = path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("file")
                                .to_owned();
                            items.push((name, relative, None, Some(path.clone())));
                        }
                        if items.len() >= 60 {
                            break;
                        }
                    }
                } else {
                    for (label, command, shortcut) in &commands {
                        if needle.is_empty()
                            || label.to_lowercase().contains(&needle)
                        {
                            items.push((
                                label.clone(),
                                (*shortcut).to_owned(),
                                Some(command.clone()),
                                None,
                            ));
                        }
                        if items.len() >= 60 {
                            break;
                        }
                    }
                }
                if !items.is_empty() {
                    let max = items.len() - 1;
                    self.quick.selected = self.quick.selected.min(max);
                    let down = ui.input(|i| {
                        i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::PageDown)
                    });
                    let up = ui.input(|i| {
                        i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::PageUp)
                    });
                    if down {
                        self.quick.selected = (self.quick.selected + 1).min(max);
                    }
                    if up {
                        self.quick.selected = self.quick.selected.saturating_sub(1);
                    }
                }
                ScrollArea::vertical()
                    .id_salt("kodemo-quick-results")
                    .max_height(380.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if items.is_empty() {
                            ui.add_space(14.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(t(lang, "No matches", "Nenhum resultado"))
                                        .size(11.5)
                                        .color(palette.fg_faint),
                                );
                            });
                            return;
                        }
                        for (index, (title, hint, command, path)) in
                            items.iter().enumerate()
                        {
                            let response = result_row(
                                ui,
                                index == self.quick.selected,
                                title,
                                hint,
                                &palette,
                                0.0,
                            );
                            if response.clicked() {
                                self.quick.selected = index;
                                chosen_command = command.clone();
                                chosen_file = path.clone();
                                close = true;
                            }
                        }
                    });
                if self.quick.open
                    && ui.input(|i| i.key_pressed(Key::Enter))
                    && !items.is_empty()
                {
                    if let Some((_, _, command, path)) =
                        items.get(self.quick.selected)
                    {
                        chosen_command = command.clone();
                        chosen_file = path.clone();
                        close = true;
                    }
                }
            });
            crate::wallpaper::paint_popup_blur(ctx, &mut self.wallpaper, self.settings.ui_blur, self.settings.ui_opacity, modal.response.rect, self.settings.ui_roundness as f32);
        if modal.backdrop_response.clicked() || ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if close {
            self.quick.open = false;
        }
        if let Some(command) = chosen_command {
            self.pending_command = Some(command);
        }
        if let Some(path) = chosen_file {
            self.pending_open = Some((path, None));
        }
    }

    fn show_settings(&mut self, ctx: &egui::Context) {
        let alpha = self.popup_alpha(
            ctx,
            Id::new("kodemo-settings-dialog"),
            self.settings_open,
        );
        if alpha <= 0.001 {
            return;
        }
        if self.settings_snapshot.is_none() {
            self.settings_snapshot = Some(self.settings.clone());
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let mut close = false;
        let mut save = false;
        let mut cancel = false;
        let mut reset = false;
        let mut restyle = false;
        // Transparency and blur only rebuild the palette: the fonts and the
        // syntax highlight cache stay valid, so dragging a slider is cheap.
        let mut appearance_only = false;
        let mut clear_cache = false;
        let mut reinstall = false;
        let modal = Modal::new(Id::new("kodemo-settings-dialog"))
            .frame(modal_frame_faded(&palette, alpha, self.settings.ui_roundness))
            .backdrop_color(Color32::from_black_alpha((110.0 * alpha) as u8))
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                if !self.settings_open {
                    ui.disable();
                }
                ui.set_width(690.0);
                ui.horizontal(|ui| {
                    icons::draw(
                        ui.painter(),
                        egui::Rect::from_center_size(
                            ui.cursor().min + Vec2::new(10.0, 11.0),
                            Vec2::splat(18.0),
                        ),
                        Icon::Settings,
                        palette.accent,
                        1.25,
                    );
                    ui.add_space(26.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(t(lang, "Settings", "Configurações"))
                                .size(15.0)
                                .strong()
                                .color(palette.fg),
                        );
                        ui.label(
                            RichText::new(t(
                                lang,
                                "Tune the editor, appearance, AI and preview.",
                                "Ajuste o editor, a aparência, a IA e a prévia.",
                            ))
                            .size(10.8)
                            .color(palette.fg_faint),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if small_icon_button(ui, Icon::Close, &palette, t(lang, "Close", "Fechar")).clicked() {
                            cancel = true;
                        }
                    });
                });
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .id_salt("kodemo-settings-scroll")
                    .max_height(470.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        settings_section(ui, t(lang, "Appearance", "Aparência"), &palette);
                        settings_row(ui, t(lang, "Theme", "Tema"), &palette, |ui| {
                            ui.add_enabled_ui(!self.settings.accessibility, |ui| {
                                ComboBox::from_id_salt("kodemo-settings-theme")
                                    .selected_text(theme_name(lang, &self.settings.theme))
                                    .width(230.0)
                                    .show_ui(ui, |ui| {
                                        for name in theme::theme_names() {
                                            if ui
                                                .selectable_label(
                                                    self.settings.theme == *name,
                                                    theme_name(lang, name),
                                                )
                                                .clicked()
                                            {
                                                self.settings.theme = (*name).to_owned();
                                                if *name == "Custom"
                                                    && self.settings.custom_theme.is_none()
                                                {
                                                    self.settings.custom_theme =
                                                        Some(self.palette.clone());
                                                }
                                                restyle = true;
                                            }
                                        }
                                    });
                            });
                        });
                        settings_row(
                            ui,
                            t(lang, "Accessibility mode", "Modo acessibilidade"),
                            &palette,
                            |ui| {
                                let mut accessibility = self.settings.accessibility;
                                if theme::checkbox(ui, &mut accessibility, "", &palette)
                                    .on_hover_text(t(
                                        lang,
                                        "High contrast colors, no animations and larger text.",
                                        "Cores de alto contraste, sem animações e texto maior.",
                                    ))
                                    .changed()
                                {
                                    self.settings.accessibility = accessibility;
                                    if accessibility {
                                        self.settings.accessibility_backup =
                                            Some(crate::settings::AccessibilityBackup {
                                                animations: self.settings.animations,
                                                theme: self.settings.theme.clone(),
                                            });
                                        self.settings.theme = "High Contrast".to_owned();
                                        self.settings.animations = false;
                                    } else if let Some(backup) =
                                        self.settings.accessibility_backup.take()
                                    {
                                        self.settings.animations = backup.animations;
                                        self.settings.theme = backup.theme;
                                    } else {
                                        self.settings.animations = true;
                                    }
                                    restyle = true;
                                }
                            },
                        );
                        settings_row(ui, t(lang, "Language", "Idioma"), &palette, |ui| {
                            for value in [Lang::En, Lang::Pt, Lang::Es] {
                                if ui
                                    .selectable_label(
                                        self.settings.lang == value,
                                        value.label(),
                                    )
                                    .clicked()
                                {
                                    self.settings.lang = value;
                                    self.settings_dirty = true;
                                }
                            }
                        });
                        settings_row(ui, t(lang, "UI font", "Fonte da interface"), &palette, |ui| {
                            ComboBox::from_id_salt("kodemo-ui-font")
                                .selected_text(&self.settings.font_family)
                                .width(170.0)
                                .show_ui(ui, |ui| {
                                    for family in ["Inter", "System Mono", "Space Grotesk"] {
                                        if ui
                                            .selectable_label(self.settings.font_family == family, family)
                                            .clicked()
                                        {
                                            self.settings.font_family = family.to_owned();
                                            restyle = true;
                                        }
                                    }
                                    if self.settings.custom_font_path.is_some()
                                        && ui
                                            .selectable_label(
                                                self.settings.font_family == "Custom",
                                                t(lang, "Imported font", "Fonte importada"),
                                            )
                                            .clicked()
                                    {
                                        self.settings.font_family = "Custom".to_owned();
                                        restyle = true;
                                    }
                                });
                        });
                        settings_row(ui, t(lang, "Editor font", "Fonte do editor"), &palette, |ui| {
                            ComboBox::from_id_salt("kodemo-editor-font")
                                .selected_text(&self.settings.editor_font_family)
                                .width(170.0)
                                .show_ui(ui, |ui| {
                                    for family in ["System Mono", "Inter", "Space Grotesk"] {
                                        if ui
                                            .selectable_label(self.settings.editor_font_family == family, family)
                                            .clicked()
                                        {
                                            self.settings.editor_font_family = family.to_owned();
                                            restyle = true;
                                        }
                                    }
                                    if self.settings.custom_font_path.is_some()
                                        && ui
                                            .selectable_label(
                                                self.settings.editor_font_family == "Custom",
                                                t(lang, "Imported font", "Fonte importada"),
                                            )
                                            .clicked()
                                    {
                                        self.settings.editor_font_family = "Custom".to_owned();
                                        restyle = true;
                                    }
                                });
                        });
                        settings_row(ui, t(lang, "Import theme (.json)", "Importar tema (.json)"), &palette, |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t(lang, "Choose file…", "Escolher arquivo…"))
                                            .size(10.5),
                                    )
                                    .fill(palette.panel_alt)
                                    .corner_radius(button_radius(ui)),
                                )
                                .clicked()
                            {
                                self.open_import(ImportKind::Theme);
                            }
                        });
                        settings_row(ui, t(lang, "Import font (.ttf)", "Importar fonte (.ttf)"), &palette, |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t(lang, "Choose file…", "Escolher arquivo…"))
                                            .size(10.5),
                                    )
                                    .fill(palette.panel_alt)
                                    .corner_radius(button_radius(ui)),
                                )
                                .clicked()
                            {
                                self.open_import(ImportKind::Font);
                            }
                            if self.settings.custom_font_path.is_some()
                                && ui.small_button("×").on_hover_text(t(lang, "Reset font", "Redefinir fonte")).clicked()
                            {
                                self.settings.custom_font_path = None;
                            }
                        });
                        settings_row(
                            ui,
                            t(lang, "Editor wallpaper", "Papel de parede do editor"),
                            &palette,
                            |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Choose image…", "Escolher imagem…"))
                                                .size(10.5),
                                        )
                                        .fill(palette.panel_alt)
                                        .corner_radius(button_radius(ui)),
                                    )
                                    .clicked()
                                {
                                    self.open_import(ImportKind::Wallpaper);
                                }
                                if self.settings.editor_wallpaper.is_some()
                                    && ui
                                        .small_button("×")
                                        .on_hover_text(t(
                                            lang,
                                            "Remove wallpaper",
                                            "Remover papel de parede",
                                        ))
                                        .clicked()
                                {
                                    self.settings.editor_wallpaper = None;
                                    self.settings_dirty = true;
                                    if self.settings.theme == "Wallpaper" {
                                        restyle = true;
                                    }
                                    appearance_only = true;
                                }
                            },
                        );
                        settings_row(
                            ui,
                            t(lang, "Editor transparency", "Transparência do editor"),
                            &palette,
                            |ui| {
                                if ui
                                    .add(
                                        egui::Slider::new(&mut self.settings.editor_opacity, 30..=100)
                                            .suffix(" %"),
                                    )
                                    .changed()
                                {
                                    appearance_only = true;
                                }
                            },
                        );
                        settings_row(
                            ui,
                            t(lang, "Editor blur", "Desfoque do editor"),
                            &palette,
                            |ui| {
                                if ui
                                    .add(
                                        egui::Slider::new(
                                            &mut self.settings.editor_blur,
                                            0..=crate::wallpaper::MAX_BLUR,
                                        )
                                        .suffix(" px"),
                                    )
                                    .changed()
                                {
                                    appearance_only = true;
                                }
                            },
                        );
                        settings_row(
                            ui,
                            t(lang, "UI transparency", "Transparência da interface"),
                            &palette,
                            |ui| {
                                if ui
                                    .add(
                                        egui::Slider::new(&mut self.settings.ui_opacity, 30..=100)
                                            .suffix(" %"),
                                    )
                                    .changed()
                                {
                                    appearance_only = true;
                                }
                            },
                        );
                        settings_row(
                            ui,
                            t(lang, "UI blur", "Desfoque da interface"),
                            &palette,
                            |ui| {
                                if ui
                                    .add(
                                        egui::Slider::new(
                                            &mut self.settings.ui_blur,
                                            0..=crate::wallpaper::MAX_BLUR,
                                        )
                                        .suffix(" px"),
                                    )
                                    .changed()
                                {
                                    appearance_only = true;
                                }
                            },
                        );
                        settings_row(ui, t(lang, "Kodemo title bar", "Barra de título do Kodemo"), &palette, |ui| {
                            if theme::checkbox(ui, &mut self.settings.custom_titlebar, "", &palette).changed() {
                                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Decorations(
                                    !self.settings.custom_titlebar,
                                ));
                            }
                        });
                        settings_row(ui, t(lang, "Corner roundness", "Arredondamento das bordas"), &palette, |ui| {
                            if ui
                                .add(
                                    egui::Slider::new(&mut self.settings.ui_roundness, 0..=16)
                                        .suffix(" px"),
                                )
                                .changed()
                            {
                                restyle = true;
                            }
                        });
                        settings_row(ui, t(lang, "Shadow intensity", "Intensidade da sombra"), &palette, |ui| {
                            if ui
                                .add(
                                    egui::Slider::new(&mut self.settings.ui_shadow, 0..=200)
                                        .suffix(" %"),
                                )
                                .changed()
                            {
                                restyle = true;
                            }
                        });
                        settings_row(ui, t(lang, "UI font size", "Tamanho da fonte da interface"), &palette, |ui| {
                            if ui
                                .add(
                                    egui::Slider::new(&mut self.settings.font_size, 11.0..=24.0)
                                        .step_by(0.5)
                                        .suffix(" pt"),
                                )
                                .changed()
                            {
                                restyle = true;
                            }
                        });
                        settings_row(ui, t(lang, "Editor font size", "Tamanho da fonte do editor"), &palette, |ui| {
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut self.settings.editor_font_size,
                                        10.0..=30.0,
                                    )
                                    .step_by(0.5)
                                    .suffix(" pt"),
                                )
                                .changed()
                            {
                                self.highlight_cache = None;
                            }
                        });
                        settings_row(ui, t(lang, "Palette", "Paleta"), &palette, |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t(lang, "Capture current colors", "Capturar cores atuais"))
                                            .size(10.5),
                                    )
                                    .fill(palette.panel_alt)
                                    .corner_radius(button_radius(ui)),
                                )
                                .clicked()
                            {
                                self.settings.custom_theme = Some(self.palette.clone());
                                self.settings.theme = "Custom".to_owned();
                                restyle = true;
                            }
                        });
                        settings_row(ui, t(lang, "Line numbers", "Números de linha"), &palette, |ui| {
                            theme::checkbox(ui, &mut self.settings.line_numbers, "", &palette);
                        });
                        settings_row(ui, t(lang, "Word wrap", "Quebra de linha"), &palette, |ui| {
                            if theme::checkbox(ui, &mut self.settings.word_wrap, "", &palette).changed() {
                                self.highlight_cache = None;
                            }
                        });
                        settings_row(ui, t(lang, "Minimap", "Minimapa"), &palette, |ui| {
                            theme::checkbox(ui, &mut self.settings.minimap, "", &palette);
                        });
                        settings_row(ui, t(lang, "Word suggestions", "Sugestões de palavras"), &palette, |ui| {
                            if theme::checkbox(ui, &mut self.settings.auto_complete, "", &palette).changed() {
                                self.completion.close();
                            }
                        });
                        settings_row(ui, t(lang, "Hover previews", "Prévias ao passar o mouse"), &palette, |ui| {
                            theme::checkbox(ui, &mut self.settings.hover_previews, "", &palette);
                        });
                        settings_row(ui, t(lang, "Hover audio", "Áudio ao passar o mouse"), &palette, |ui| {
                            ui.add_enabled_ui(self.settings.hover_previews, |ui| {
                                theme::checkbox(ui, &mut self.settings.hover_audio, "", &palette);
                            });
                        });
                        settings_row(ui, t(lang, "Animations", "Animações"), &palette, |ui| {
                            ui.add_enabled_ui(!self.settings.accessibility, |ui| {
                                if theme::checkbox(ui, &mut self.settings.animations, "", &palette)
                                    .changed()
                                {
                                    restyle = true;
                                }
                            });
                        });
                        settings_row(ui, t(lang, "Focus mode", "Modo foco"), &palette, |ui| {
                            theme::checkbox(ui, &mut self.settings.focus_mode, "", &palette)
                                .on_hover_text(t(
                                    lang,
                                    "Hide the side panels, status bar and tabs; they show when the mouse touches the edge of the window.",
                                    "Oculta os painéis laterais, a barra de status e as abas; eles aparecem quando o mouse toca a borda da janela.",
                                ));
                        });
                        settings_row(ui, t(lang, "UI sounds", "Sons da interface"), &palette, |ui| {
                            if theme::checkbox(ui, &mut self.settings.ui_sounds, "", &palette).changed() {
                                crate::sound::set_enabled(self.settings.ui_sounds);
                                // Play the click only after enabling, so the
                                // switch proves itself right away.
                                if self.settings.ui_sounds {
                                    crate::sound::click();
                                }
                            }
                        });

                        settings_section(ui, t(lang, "Editor", "Editor"), &palette);
                        settings_row(ui, t(lang, "Tab size", "Tamanho do Tab"), &palette, |ui| {
                            ui.add(egui::Slider::new(&mut self.settings.tab_size, 2..=8));
                        });
                        settings_row(ui, t(lang, "Auto save", "Salvar automaticamente"), &palette, |ui| {
                            theme::checkbox(ui, &mut self.settings.auto_save, "", &palette);
                        });
                        settings_row(ui, t(lang, "Ghost suggestions", "Sugestões fantasma"), &palette, |ui| {
                            if theme::checkbox(ui, &mut self.settings.ghost, "", &palette).changed() {
                                self.invalidate_ai();
                            }
                        });
                        settings_row(ui, t(lang, "Completion delay", "Atraso da conclusão"), &palette, |ui| {
                            ui.add(
                                egui::Slider::new(
                                    &mut self.settings.completion_delay_ms,
                                    150..=1500,
                                )
                                .suffix(" ms"),
                            );
                        });

                        settings_section(ui, t(lang, "Resource limits", "Limites de recursos"), &palette);
                        settings_row(ui, t(lang, "CPU limit", "Limite de CPU"), &palette, |ui| {
                            ui.add(
                                egui::Slider::new(&mut self.settings.cpu_limit_percent, 20..=100)
                                    .suffix(" %")
                                    .fixed_decimals(0),
                            );
                        });
                        settings_row(ui, t(lang, "RAM limit", "Limite de RAM"), &palette, |ui| {
                            ui.add(
                                egui::Slider::new(&mut self.settings.ram_limit_mb, 512..=8192)
                                    .suffix(" MB")
                                    .logarithmic(true),
                            );
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(t(
                                    lang,
                                    "Kodemo sizes local-AI workers and context to these limits, keeping the desktop responsive during completions.",
                                    "O Kodemo dimensiona os workers e o contexto da IA local conforme estes limites, mantendo o desktop responsivo durante as conclusões.",
                                ))
                                .size(9.6)
                                .color(palette.fg_faint),
                            );
                        });

                        settings_section(ui, t(lang, "Local AI", "IA local"), &palette);
                        settings_row(ui, t(lang, "Enabled", "Ativada"), &palette, |ui| {
                            if theme::checkbox(ui, &mut self.settings.ai_enabled, "", &palette).changed() {
                                self.ai.configure(&self.settings);
                                if self.settings.ai_enabled {
                                    self.offer_model_download();
                                }
                            }
                        });
                        settings_row(ui, t(lang, "Endpoint", "Endpoint"), &palette, |ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.settings.ai_endpoint)
                                    .font(FontId::monospace(10.8))
                                    .desired_width(330.0)
                                    .margin(Margin::symmetric(6, 3)),
                            );
                        });
                        settings_row(ui, t(lang, "Ghost model", "Modelo fantasma"), &palette, |ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.settings.ai_model)
                                    .font(FontId::monospace(10.8))
                                    .desired_width(330.0)
                                    .margin(Margin::symmetric(6, 3)),
                            );
                        });
                        settings_row(ui, t(lang, "llama-server path", "Caminho do llama-server"), &palette, |ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.settings.ai_server_path)
                                    .font(FontId::monospace(10.8))
                                    .desired_width(330.0)
                                    .hint_text(t(lang, "Auto-discover", "Detectar automaticamente"))
                                    .margin(Margin::symmetric(6, 3)),
                            );
                        });
                        settings_row(ui, t(lang, "Ghost GGUF (Base)", "GGUF fantasma (Base)"), &palette, |ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.settings.ai_model_path)
                                    .font(FontId::monospace(10.8))
                                    .desired_width(330.0)
                                    .hint_text(t(lang, "Auto-discover", "Detectar automaticamente"))
                                    .margin(Margin::symmetric(6, 3)),
                            );
                        });
                        settings_row(ui, t(lang, "Chat GGUF (Instruct)", "GGUF conversa (Instruct)"), &palette, |ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.settings.chat_model_path)
                                    .font(FontId::monospace(10.8))
                                    .desired_width(330.0)
                                    .hint_text(t(lang, "Auto-discover", "Detectar automaticamente"))
                                    .margin(Margin::symmetric(6, 3)),
                            );
                        });
                        settings_row(ui, t(lang, "Download quality", "Qualidade do download"), &palette, |ui| {
                            egui::ComboBox::from_id_salt("kodemo-ai-quant")
                                .selected_text(match self.settings.ai_model_quant.as_str() {
                                    "q4_0" => "Q4_0 · smaller",
                                    _ => "Q4_K_M · better",
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.settings.ai_model_quant,
                                        "q4_k_m".to_owned(),
                                        "Q4_K_M · better",
                                    );
                                    ui.selectable_value(
                                        &mut self.settings.ai_model_quant,
                                        "q4_0".to_owned(),
                                        "Q4_0 · smaller",
                                    );
                                });
                            if self.settings.find_code_model().is_none()
                                && ui
                                    .button(t(lang, "Download", "Baixar"))
                                    .clicked()
                            {
                                self.ai.download_model(&self.settings);
                            }
                        });
                        settings_row(ui, t(lang, "Instruct chat model", "Modelo Instruct para conversa"), &palette, |ui| {
                            if self.settings.instruct_model().is_some() {
                                ui.label(
                                    RichText::new(t(lang, "Installed", "Instalado"))
                                        .size(10.0)
                                        .color(palette.success),
                                );
                            } else if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t(
                                            lang,
                                            "Install Instruct model",
                                            "Instalar modelo Instruct",
                                        ))
                                        .size(10.5),
                                    )
                                    .fill(palette.panel_alt)
                                    .corner_radius(button_radius(ui)),
                                )
                                .clicked()
                            {
                                self.settings.instruct_chat = true;
                                let quant = self.settings.ai_model_quant.clone();
                                self.install_job = Some((
                                    InstallTarget::InstructModel,
                                    crate::installer::spawn_model(&quant, true),
                                ));
                                self.set_status(
                                    t(
                                        lang,
                                        "Downloading the Instruct chat model with live progress…",
                                        "Baixando o modelo Instruct com progresso ao vivo…",
                                    ),
                                    StatusKind::Info,
                                );
                            }
                        });
                        settings_row(ui, t(lang, "Start server automatically", "Iniciar servidor automaticamente"), &palette, |ui| {
                            theme::checkbox(ui, &mut self.settings.ai_auto_start, "", &palette);
                        });
                        settings_row(ui, t(lang, "Max suggestion tokens", "Máximo de tokens da sugestão"), &palette, |ui| {
                            ui.add(egui::Slider::new(&mut self.settings.ai_max_tokens, 8..=128));
                        });

                        settings_section(ui, t(lang, "Live preview", "Prévia ao vivo"), &palette);
                        settings_row(ui, t(lang, "HTTP port", "Porta HTTP"), &palette, |ui| {
                            ui.add(
                                egui::DragValue::new(&mut self.settings.preview_port)
                                    .range(1024..=65535)
                                    .speed(1.0),
                            );
                        });
                        settings_row(ui, t(lang, "Open on launch", "Abrir ao iniciar"), &palette, |ui| {
                            theme::checkbox(ui, &mut self.settings.preview_auto_start, "", &palette);
                        });
                        settings_row(ui, t(lang, "Live reload", "Recarregamento ao vivo"), &palette, |ui| {
                            theme::checkbox(ui, &mut self.settings.preview_live_reload, "", &palette);
                        });

                        settings_section(ui, t(lang, "PHP and SQLite", "PHP e SQLite"), &palette);
                        settings_row(ui, t(lang, "PHP server + Adminer", "Servidor PHP + Adminer"), &palette, |ui| {
                            theme::checkbox(ui, &mut self.settings.php_server, "", &palette);
                        });
                        settings_row(ui, t(lang, "PHP port", "Porta do PHP"), &palette, |ui| {
                            ui.add(
                                egui::DragValue::new(&mut self.settings.php_port)
                                    .range(1024..=65535)
                                    .speed(1.0),
                            );
                        });

                        settings_section(ui, t(lang, "Files and rendering", "Arquivos e renderização"), &palette);
                        settings_row(ui, t(lang, "Show hidden files", "Mostrar arquivos ocultos"), &palette, |ui| {
                            if theme::checkbox(ui, &mut self.settings.show_hidden, "", &palette).changed() {
                                self.explorer.set_show_hidden(self.settings.show_hidden);
                            }
                        });
                        settings_row(ui, t(lang, "Force software rendering", "Forçar renderização por software"), &palette, |ui| {
                            theme::checkbox(ui, &mut self.settings.software_rendering, "", &palette);
                            ui.label(
                                RichText::new(t(lang, "Restart required", "Requer reinício"))
                                    .size(9.8)
                                    .color(palette.fg_faint),
                            );
                        });

                        settings_section(ui, t(lang, "Maintenance", "Manutenção"), &palette);
                        settings_row(ui, t(lang, "Clear cache", "Limpar cache"), &palette, |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t(lang, "Clear cache", "Limpar cache"))
                                            .size(10.5),
                                    )
                                    .fill(palette.panel_alt)
                                    .corner_radius(button_radius(ui)),
                                )
                                .clicked()
                            {
                                clear_cache = true;
                            }
                        });
                        settings_row(ui, t(lang, "Reinstall Kodemo", "Reinstalar o Kodemo"), &palette, |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t(
                                            lang,
                                            "Erase settings and models…",
                                            "Apagar configurações e modelos…",
                                        ))
                                        .size(10.5)
                                        .color(palette.error),
                                    )
                                    .fill(palette.panel_alt)
                                    .corner_radius(button_radius(ui)),
                                )
                                .clicked()
                            {
                                reinstall = true;
                            }
                        });

                        settings_section(ui, t(lang, "About this configuration", "Sobre esta configuração"), &palette);
                        ui.label(
                            RichText::new(format!(
                                "{}: {}",
                                t(lang, "Settings file", "Arquivo de configuração"),
                                Settings::path().display()
                            ))
                            .size(10.0)
                            .color(palette.fg_faint),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{}: {}",
                                t(lang, "Rendering", "Renderização"),
                                if self.software {
                                    t(lang, "software (OpenGL fallback)", "software (fallback OpenGL)")
                                } else {
                                    t(lang, "hardware accelerated", "acelerada por hardware")
                                }
                            ))
                            .size(10.0)
                            .color(palette.fg_faint),
                        );
                        ui.add_space(8.0);
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(t(lang, "Restore defaults", "Restaurar padrões"))
                                    .size(10.5)
                                    .color(palette.fg_muted),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        reset = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(t(lang, "Save", "Salvar"))
                                        .color(palette.accent_fg),
                                )
                                .fill(palette.accent)
                                .corner_radius(button_radius(ui)),
                            )
                            .clicked()
                        {
                            save = true;
                            close = true;
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(t(lang, "Cancel", "Cancelar"))
                                        .color(palette.fg),
                                )
                                .fill(palette.panel_alt)
                                .corner_radius(button_radius(ui)),
                            )
                            .clicked()
                        {
                            cancel = true;
                            close = true;
                        }
                    });
                });
            });
            crate::wallpaper::paint_popup_blur(ctx, &mut self.wallpaper, self.settings.ui_blur, self.settings.ui_opacity, modal.response.rect, self.settings.ui_roundness as f32);
        let _ = modal;
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            cancel = true;
            close = true;
        }
        if reset {
            let mut defaults = Settings::default();
            defaults.lang = self.settings.lang;
            defaults.last_workspace = self.settings.last_workspace.clone();
            defaults.recent_files = self.settings.recent_files.clone();
            defaults.recent_folders = self.settings.recent_folders.clone();
            defaults.theme = "Kodemo Dark".to_owned();
            self.settings = defaults;
            self.settings_dirty = true;
            restyle = true;
        }
        if restyle {
            self.apply_theme(ctx);
        } else if appearance_only {
            self.palette = resolve_palette(&self.settings);
            theme::apply_style(ctx, &self.settings, &self.palette);
            self.settings_dirty = true;
            ctx.request_repaint();
        }
        if cancel {
            if let Some(snapshot) = self.settings_snapshot.take() {
                self.settings = snapshot;
                self.explorer.set_show_hidden(self.settings.show_hidden);
                self.ai.configure(&self.settings);
                self.apply_theme(ctx);
            }
            self.settings_dirty = false;
            self.settings_open = false;
        } else if save {
            self.settings_snapshot = None;
            self.settings_open = false;
            self.settings.normalize();
            match self.settings.save() {
                Ok(()) => self.set_status(
                    t(lang, "Settings saved", "Configurações salvas"),
                    StatusKind::Success,
                ),
                Err(err) => self.set_status(err, StatusKind::Error),
            }
            self.explorer.set_show_hidden(self.settings.show_hidden);
            self.ai.configure(&self.settings);
            self.apply_theme(ctx);
            self.settings_dirty = false;
        } else if close {
            self.settings_open = false;
        }
        // One sync covers the checkbox, Save, Cancel and Reset.
        crate::sound::set_enabled(self.settings.ui_sounds);
        if clear_cache {
            self.clear_cache();
        }
        if reinstall {
            self.reinstall(ctx);
        }
    }

    fn show_color_picker(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.color_pick.take() else {
            return;
        };
        if self.docs.get(self.active).map(|doc| doc.id) != Some(state.doc_id) {
            self.color_pick = None;
            self.color_pick_fading = false;
            return;
        }
        let alpha = self.popup_alpha(
            ctx,
            Id::new("kodemo-color-picker"),
            !self.color_pick_fading,
        );
        if alpha <= 0.001 {
            self.color_pick = None;
            self.color_pick_fading = false;
            return;
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let screen = ctx.screen_rect();
        let panel_width = (screen.width() - 16.0).clamp(250.0, 340.0);
        let estimated_height = 438.0;
        let x = state.anchor.x.clamp(
            screen.left() + 8.0,
            (screen.right() - panel_width - 8.0).max(screen.left() + 8.0),
        );
        let y = if state.anchor.y + estimated_height + 10.0 <= screen.bottom() {
            state.anchor.y + 8.0
        } else {
            (state.anchor.y - estimated_height - 8.0).max(screen.top() + 8.0)
        };
        let mut close = false;
        let mut apply = false;
        let mut hex_edit = state.hex_buffer.clone();
        let area = egui::Area::new(Id::new("kodemo-color-picker"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x, y))
            .constrain(true)
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                if self.color_pick_fading {
                    ui.disable();
                }
                Frame::popup(ctx.style().as_ref())
                    .fill(palette.panel)
                    .stroke(Stroke::new(1.0_f32, palette.border_strong))
                    .corner_radius(ui.style().visuals.window_corner_radius)
                    .inner_margin(Margin::symmetric(11, 10))
                    .show(ui, |ui| {
                        ui.set_width(panel_width - 22.0);
                        ui.horizontal(|ui| {
                            let swatch = egui::Rect::from_min_size(
                                ui.cursor().min + Vec2::new(0.0, 1.0),
                                Vec2::new(22.0, 18.0),
                            );
                            ui.allocate_rect(swatch, Sense::hover());
                            ui.painter().rect_filled(swatch, button_radius(ui), state.color);
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(t(lang, "Color", "Cor"))
                                    .size(12.0)
                                    .strong()
                                    .color(palette.fg),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new("×").size(13.0))
                                            .frame(false)
                                            .min_size(Vec2::new(22.0, 22.0)),
                                    )
                                    .on_hover_text(t(lang, "Close", "Fechar"))
                                    .clicked()
                                {
                                    close = true;
                                }
                            });
                        });
                        ui.add_space(6.0);
                        // A live type sample makes the color choice legible
                        // before it is inserted into the document.
                        let (preview, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 42.0),
                            Sense::hover(),
                        );
                        ui.painter().rect_filled(preview, button_radius(ui), state.color);
                        let sample = if state.color.r() as u32
                            + state.color.g() as u32
                            + state.color.b() as u32
                            > 420
                        {
                            Color32::from_black_alpha(190)
                        } else {
                            Color32::WHITE
                        };
                        ui.painter().text(
                            preview.center(),
                            Align2::CENTER_CENTER,
                            "Aa  Kodemo",
                            FontId::proportional(13.0),
                            sample,
                        );
                        ui.add_space(5.0);
                        ui.horizontal(|ui| {
                            let edit = ui.add(
                                TextEdit::singleline(&mut hex_edit)
                                    .font(FontId::monospace(11.0))
                                    .desired_width(88.0)
                                    .margin(Margin::symmetric(6, 4)),
                            );
                            if edit.changed() {
                                state.hex_buffer = hex_edit.clone();
                                let clean = hex_edit.trim().trim_start_matches('#');
                                if clean.len() == 6 {
                                    if let (Ok(r), Ok(g), Ok(b)) = (
                                        u8::from_str_radix(&clean[0..2], 16),
                                        u8::from_str_radix(&clean[2..4], 16),
                                        u8::from_str_radix(&clean[4..6], 16),
                                    ) {
                                        state.color = Color32::from_rgb(r, g, b);
                                    }
                                }
                            }
                            ui.label(
                                RichText::new(t(lang, "HEX", "HEX"))
                                    .size(9.0)
                                    .color(palette.fg_faint),
                            );
                        });
                        // The compact wheel is native to egui. Scrolling over
                        // the popup rotates its hue; the value is only written
                        // to the document by Apply or Enter.
                        ui.add_space(2.0);
                        let previous = state.color;
                        color_wheel(ui, &mut state.color);
                        if state.color != previous {
                            state.hex_buffer = format!(
                                "#{:02X}{:02X}{:02X}",
                                state.color.r(),
                                state.color.g(),
                                state.color.b()
                            );
                        }
                        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                        if scroll.abs() > 0.5 && ui.rect_contains_pointer(ui.max_rect()) {
                            let mut hsva = egui::ecolor::Hsva::from(state.color);
                            hsva.h = (hsva.h + scroll * 0.002).rem_euclid(1.0);
                            state.color = Color32::from(hsva);
                            state.hex_buffer = format!(
                                "#{:02X}{:02X}{:02X}",
                                state.color.r(),
                                state.color.g(),
                                state.color.b()
                            );
                        }
                        ui.add_space(3.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                            for swatch_color in [
                                Color32::from_rgb(248, 250, 252),
                                Color32::from_rgb(148, 163, 184),
                                Color32::from_rgb(15, 23, 42),
                                Color32::from_rgb(220, 38, 38),
                                Color32::from_rgb(245, 158, 11),
                                Color32::from_rgb(52, 211, 153),
                                Color32::from_rgb(6, 182, 212),
                                Color32::from_rgb(59, 130, 246),
                                Color32::from_rgb(139, 92, 246),
                            ] {
                                let (rect, response) =
                                    ui.allocate_exact_size(Vec2::new(19.0, 19.0), Sense::click());
                                ui.painter().rect_filled(rect, button_radius(ui), swatch_color);
                                if state.color == swatch_color {
                                    ui.painter().rect_stroke(
                                        rect.expand(1.5),
                                        button_radius(ui),
                                        Stroke::new(1.0_f32, palette.accent),
                                        StrokeKind::Outside,
                                    );
                                }
                                if response.clicked() {
                                    state.color = swatch_color;
                                    state.hex_buffer = format!(
                                        "#{:02X}{:02X}{:02X}",
                                        state.color.r(),
                                        state.color.g(),
                                        state.color.b()
                                    );
                                }
                            }
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t(lang, "Apply", "Aplicar"))
                                            .size(10.5)
                                            .color(palette.accent_fg),
                                    )
                                    .fill(palette.accent)
                                    .corner_radius(button_radius(ui))
                                    .min_size(Vec2::new(
                                        label_width(ui, t(lang, "Apply", "Aplicar"), 10.5) + 26.0,
                                        26.0,
                                    )),
                                )
                                .clicked()
                            {
                                apply = true;
                            }
                            ui.label(
                                RichText::new(t(
                                    lang,
                                    "Enter · scroll = hue",
                                    "Enter · rolar = matiz",
                                ))
                                .size(8.8)
                                .color(palette.fg_faint),
                            );
                        });
                    });
            });
            crate::wallpaper::paint_popup_blur(ctx, &mut self.wallpaper, self.settings.ui_blur, self.settings.ui_opacity, area.response.rect, self.settings.ui_roundness as f32);
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if !self.color_pick_fading && ctx.input(|i| i.key_pressed(Key::Enter)) {
            apply = true;
        }
        if state.hovered && !self.color_pick_fading {
            let pointer = ctx.input(|i| i.pointer.hover_pos());
            if !area.response.hovered()
                && pointer.is_none_or(|point| point.distance(state.anchor) > 52.0)
            {
                close = true;
            }
        }
        if apply {
            if let Some(doc) = self.docs.get_mut(self.active) {
                if doc.id == state.doc_id {
                    let start = util::char_to_byte(&doc.text, state.start);
                    let end = util::char_to_byte(&doc.text, state.end);
                    let replacement = format!(
                        "#{:02X}{:02X}{:02X}",
                        state.color.r(),
                        state.color.g(),
                        state.color.b()
                    );
                    if start <= end && end <= doc.text.len() {
                        doc.text.replace_range(start..end, &replacement);
                        let cursor = state.start + replacement.chars().count();
                        doc.cursor_char = cursor;
                        doc.pending_cursor = Some(cursor);
                        doc.last_edit = Instant::now();
                        self.invalidate_editor();
                        self.ai.suggestion = None;
                        self.schedule_ai();
                    }
                }
            }
            self.color_pick = Some(state);
            self.color_pick_fading = true;
        } else if close {
            self.color_pick = Some(state);
            self.color_pick_fading = true;
        } else {
            self.color_pick = Some(state);
        }
    }

    fn show_design_tools(&mut self, ctx: &egui::Context) {
        let alpha = self.popup_alpha(
            ctx,
            Id::new("kodemo-design-tools"),
            self.design_open,
        );
        if alpha <= 0.001 {
            return;
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let mut close = false;
        let mut insert = false;
        let mut copy = false;
        let width = (ctx.screen_rect().width() * 0.9).clamp(300.0, 460.0);
        let modal = Modal::new(Id::new("kodemo-design-tools"))
            .frame(modal_frame_faded(&palette, alpha, self.settings.ui_roundness))
            .backdrop_color(Color32::from_black_alpha((110.0 * alpha) as u8))
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                if !self.design_open {
                    ui.disable();
                }
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t(lang, "CSS design tools", "Ferramentas de design CSS"))
                            .size(14.0)
                            .strong()
                            .color(palette.fg),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("×").clicked() {
                            close = true;
                        }
                    });
                });
                ui.add(
                    egui::Label::new(
                        RichText::new(t(
                            lang,
                            "Build a declaration block, preview it, then insert it at the caret.",
                            "Monte um bloco de declarações, veja a prévia e insira no cursor.",
                        ))
                        .size(10.5)
                        .color(palette.fg_muted),
                    )
                    .wrap(),
                );
                ui.add_space(8.0);
                let (preview, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 104.0),
                    Sense::hover(),
                );
                let painter = ui.painter().with_clip_rect(preview);
                painter.rect_filled(preview, button_radius(ui), palette.editor);
                let card_size = Vec2::new(
                    (preview.width() * 0.58).clamp(120.0, 220.0),
                    66.0,
                );
                let card = egui::Rect::from_center_size(
                    preview.center() + Vec2::new(self.design_shadow_x, self.design_shadow_y),
                    card_size,
                );
                // egui has no native blur primitive, so stack translucent
                // rounded layers to approximate the CSS blur radius.
                let steps = 14usize;
                let blur = self.design_shadow_blur.max(0.0);
                for step in (0..steps).rev() {
                    let fraction = step as f32 / steps as f32;
                    let grow = self.design_shadow_spread + blur * fraction * 0.5;
                    let layer_alpha = if blur <= 0.5 {
                        self.design_shadow_alpha
                    } else {
                        ((self.design_shadow_alpha as f32) * 0.16 * (1.0 - fraction * 0.5))
                            .round()
                            .clamp(0.0, 255.0) as u8
                    };
                    let shadow = Color32::from_black_alpha(layer_alpha);
                    painter.rect_filled(
                        card.expand(grow.max(-self.design_radius)),
                        self.design_radius + grow.max(0.0) * 0.35,
                        shadow,
                    );
                }
                painter.rect_filled(
                    card.translate(-Vec2::new(
                        self.design_shadow_x,
                        self.design_shadow_y,
                    )),
                    self.design_radius.min(card.height() * 0.5),
                    palette.accent,
                );
                let design_font = match self.design_font_family.as_str() {
                    "System Mono" => FontId::monospace(self.design_font_size.clamp(10.0, 34.0)),
                    "Space Grotesk" => {
                        theme::display_font(self.design_font_size.clamp(10.0, 34.0))
                    }
                    _ => FontId::proportional(self.design_font_size.clamp(10.0, 34.0)),
                };
                painter.text(
                    card.center()
                        - Vec2::new(self.design_shadow_x, self.design_shadow_y),
                    Align2::CENTER_CENTER,
                    format!("Aa  {:.0}px", self.design_font_size),
                    design_font,
                    palette.accent_fg,
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t(lang, "Border radius", "Raio da borda"))
                            .size(10.5)
                            .color(palette.fg_muted),
                    );
                    ui.add(
                        egui::Slider::new(&mut self.design_radius, 0.0..=64.0)
                            .suffix(" px")
                            .fixed_decimals(0),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t(lang, "Font size", "Tamanho da fonte"))
                            .size(10.5)
                            .color(palette.fg_muted),
                    );
                    ui.add(
                        egui::Slider::new(&mut self.design_font_size, 8.0..=96.0)
                            .suffix(" px")
                            .fixed_decimals(0),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t(lang, "Font family", "Família da fonte"))
                            .size(10.5)
                            .color(palette.fg_muted),
                    );
                    ComboBox::from_id_salt("kodemo-design-font")
                        .selected_text(&self.design_font_family)
                        .width((ui.available_width() - 90.0).max(120.0))
                        .show_ui(ui, |ui| {
                            for family in ["Inter", "System Mono", "Space Grotesk"] {
                                ui.selectable_value(
                                    &mut self.design_font_family,
                                    family.to_owned(),
                                    family,
                                );
                            }
                        });
                });
                ui.add_space(3.0);
                ui.label(
                    RichText::new(t(lang, "Box shadow", "Sombra da caixa"))
                        .size(10.5)
                        .strong()
                        .color(palette.fg_muted),
                );
                egui::Grid::new("kodemo-design-shadow-grid")
                    .num_columns(2)
                    .spacing(Vec2::new(12.0, 3.0))
                    .show(ui, |ui| {
                        for (label, value, range) in [
                            (t(lang, "X", "X"), &mut self.design_shadow_x, -40.0..=40.0),
                            (t(lang, "Y", "Y"), &mut self.design_shadow_y, -40.0..=40.0),
                            (t(lang, "Blur", "Desfoque"), &mut self.design_shadow_blur, 0.0..=80.0),
                            (t(lang, "Spread", "Expansão"), &mut self.design_shadow_spread, -30.0..=40.0),
                        ] {
                            ui.label(RichText::new(label).size(10.0).color(palette.fg_faint));
                            ui.add(
                                egui::Slider::new(value, range)
                                    .suffix(" px")
                                    .fixed_decimals(0),
                            );
                            ui.end_row();
                        }
                        ui.label(RichText::new(t(lang, "Opacity", "Opacidade")).size(10.0).color(palette.fg_faint));
                        ui.add(
                            egui::Slider::new(&mut self.design_shadow_alpha, 0..=90)
                                .suffix(" %"),
                        );
                        ui.end_row();
                    });
                let css = self.design_css();
                ui.add_space(5.0);
                Frame::NONE
                    .fill(palette.editor)
                    .corner_radius(button_radius(ui))
                    .inner_margin(Margin::symmetric(9, 7))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&css)
                                    .font(FontId::monospace(10.3))
                                    .color(palette.fg_muted),
                            )
                            .wrap(),
                        );
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(t(lang, "Insert CSS", "Inserir CSS"))
                                    .size(10.5)
                                    .color(palette.accent_fg),
                            )
                            .fill(palette.accent)
                            .corner_radius(button_radius(ui)),
                        )
                        .clicked()
                    {
                        insert = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(t(lang, "Copy", "Copiar")).size(10.5),
                            )
                            .fill(palette.panel_alt)
                            .corner_radius(button_radius(ui)),
                        )
                        .clicked()
                    {
                        copy = true;
                    }
                });
            });
            crate::wallpaper::paint_popup_blur(ctx, &mut self.wallpaper, self.settings.ui_blur, self.settings.ui_opacity, modal.response.rect, self.settings.ui_roundness as f32);
        if copy {
            ctx.copy_text(self.design_css());
        }
        if insert {
            let css = self.design_css();
            if let Some(doc) = self.docs.get_mut(self.active) {
                let cursor = doc.cursor_char.min(doc.text.chars().count());
                let byte = util::char_to_byte(&doc.text, cursor);
                let before = &doc.text[..byte];
                let line_start = before.rfind('\n').map_or(0, |index| index + 1);
                let indent: String = before[line_start..]
                    .chars()
                    .take_while(|ch| ch.is_whitespace())
                    .collect();
                let needs_newline = !before[line_start..].trim().is_empty();
                let mut insertion = String::new();
                if needs_newline {
                    insertion.push('\n');
                    insertion.push_str(&indent);
                }
                for (index, line) in css.lines().enumerate() {
                    if index > 0 {
                        insertion.push('\n');
                        insertion.push_str(&indent);
                    }
                    insertion.push_str(line);
                }
                let after = &doc.text[byte..];
                if !after.starts_with('\n') {
                    insertion.push('\n');
                    insertion.push_str(&indent);
                }
                doc.text.replace_range(byte..byte, &insertion);
                let next = cursor + insertion.chars().count();
                doc.cursor_char = next;
                doc.pending_cursor = Some(next);
                doc.last_edit = Instant::now();
                self.invalidate_editor();
                self.ai.suggestion = None;
                self.schedule_ai();
                self.set_status(
                    t(lang, "CSS declarations inserted.", "Declarações CSS inseridas."),
                    StatusKind::Success,
                );
            }
            self.design_open = false;
        } else if modal.should_close() || close || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.design_open = false;
        }
    }

    fn design_css(&self) -> String {
        let family = match self.design_font_family.as_str() {
            "System Mono" => "\"JetBrains Mono\", ui-monospace, monospace",
            "Space Grotesk" => "\"Space Grotesk\", ui-sans-serif, sans-serif",
            _ => "Inter, ui-sans-serif, system-ui, sans-serif",
        };
        format!(
            "border-radius: {:.0}px;\nbox-shadow: {:.0}px {:.0}px {:.0}px {:.0}px rgba(0, 0, 0, {:.2});\nfont-family: {};\nfont-size: {:.0}px;",
            self.design_radius,
            self.design_shadow_x,
            self.design_shadow_y,
            self.design_shadow_blur,
            self.design_shadow_spread,
            self.design_shadow_alpha as f32 / 100.0,
            family,
            self.design_font_size
        )
    }

    fn show_about(&mut self, ctx: &egui::Context) {
        let alpha = self.popup_alpha(ctx, Id::new("kodemo-about-dialog"), self.about_open);
        if alpha <= 0.001 {
            return;
        }
        if self.banner.is_none() {
            self.banner = load_banner(ctx);
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let logo = self.logo.clone();
        let banner = self.banner.clone();
        let mut close = false;
        let mut help = false;
        // About is a near-full-window sheet rather than a narrow column, so
        // the hero can run the whole width at its native 3:1 ratio.
        let screen = ctx.screen_rect();
        // A medium sheet: about 42% of the window width (inside the 1/3–1/2
        // band) so the 3:1 banner runs edge to edge without dominating the
        // window, and text lines stay readable.
        let card_width = (screen.width() * 0.42).clamp(480.0, 760.0);
        let about_id = Id::new("kodemo-about-dialog");
        // A bit shorter than the window so the sheet reads as a card rather
        // than a second window; every tab still scrolls through its content.
        let page_height = (screen.height() * 0.78).clamp(260.0, 600.0);
        // The action row is pinned outside the scroll body, so the tabs' text
        // can be as long or as short as it wants and the buttons never move.
        let footer_height = 102.0;
        let scroll_height = (page_height - footer_height).max(120.0);
        // The modal Area centres itself from the size it measured on the
        // previous frame, so a growing scroll body drifts downwards and gets
        // clipped at the window edge. Anchor at an explicit top-left instead,
        // computed from the size the sheet is about to have.
        let sheet_height = page_height + 14.0;
        let area = Modal::default_area(about_id)
            .anchor(
                Align2::LEFT_TOP,
                Vec2::new(
                    ((screen.width() - card_width) * 0.5).max(8.0),
                    ((screen.height() - sheet_height) * 0.5).max(8.0),
                ),
            )
            .default_size(Vec2::new(card_width, page_height));
        let modal = Modal::new(about_id)
            .area(area)
            .frame(
                Frame::NONE
                    .fill(theme::alpha(palette.panel, (alpha * 255.0) as u8))
                    .stroke(Stroke::new(
                        1.0_f32,
                        theme::alpha(palette.border_strong, (alpha * 255.0) as u8),
                    ))
                    .corner_radius(self.settings.ui_roundness)
                    // No side padding: the banner bleeds to the card edges.
                    // The body below gets its own 18 px gutter.
                    .inner_margin(Margin {
                        left: 0,
                        right: 0,
                        top: 0,
                        bottom: 14,
                    }),
            )
            .backdrop_color(Color32::from_black_alpha((150.0 * alpha) as u8))
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                if !self.about_open {
                    ui.disable();
                }
                ScrollArea::vertical()
                    .id_salt("kodemo-about-page")
                    // One page-level scroll keeps the hero at full width
                    // without clipping the body on short screens.
                    .max_height(scroll_height)
                    // A stable height keeps the centered sheet from drifting
                    // as the scroll body grows between tabs.
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(card_width);
                    // ── Hero ────────────────────────────────────────────────
                    if let Some(banner) = banner.clone() {
                        let size = banner.size_vec2();
                        let width = ui.available_width();
                        let height = if size.x > 0.0 {
                            width * size.y / size.x
                        } else {
                            width / 3.0
                        };
                        let radius = self.settings.ui_roundness;
                        // The artwork already carries the wordmark and mascot, so
                        // it is drawn as-is: no scrim or overlay to dull it, and
                        // no force-fit that would stretch the 3:1 ratio.
                        ui.add(
                            egui::Image::from_texture(&banner)
                                .fit_to_exact_size(Vec2::new(width, height))
                                .corner_radius(CornerRadius {
                                    nw: radius,
                                    ne: radius,
                                    sw: 0,
                                    se: 0,
                                }),
                        );
                    } else {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if let Some(logo) = &logo {
                                ui.add(egui::Image::new((logo.id(), Vec2::splat(40.0))));
                            }
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Kodemo")
                                        .font(theme::display_font(27.0))
                                        .color(palette.fg),
                                );
                                ui.label(
                                    RichText::new(t(lang, "A quiet desktop IDE, written in Rust.", "Uma IDE de desktop tranquila, escrita em Rust."))
                                        .size(10.8)
                                        .color(palette.fg_muted),
                                );
                            });
                        });
                    }
                    Frame::NONE
                        .inner_margin(Margin {
                            left: 18,
                            right: 18,
                            top: 8,
                            bottom: 0,
                        })
                        .show(ui, |ui| {
                            ui.set_width(card_width - 36.0);
                        // ── version + runtime chips ────────────────────────────
                        ui.horizontal(|ui| {
                            for label in [
                                format!("v{}", env!("CARGO_PKG_VERSION")),
                                if self.software {
                                    t(lang, "software rendering", "renderização por software").to_owned()
                                } else {
                                    t(lang, "hardware accelerated", "acelerada por hardware").to_owned()
                                },
                                "Rust".to_owned(),
                                "egui 0.31".to_owned(),
                            ] {
                                Frame::NONE
                                    .fill(palette.panel_alt)
                                    .corner_radius(self.settings.ui_roundness as u8)
                                    .inner_margin(Margin::symmetric(8, 3))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(label).size(9.4).color(palette.fg_muted),
                                        );
                                    });
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if small_icon_button(ui, Icon::Close, &palette, t(lang, "Close", "Fechar")).clicked() {
                                    close = true;
                                }
                            });
                        });
                        ui.add_space(8.0);
                        // ── Tabs ──────────────────────────────────────────────
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for (tab, label) in [
                                (AboutTab::Overview, t(lang, "Overview", "Visão geral")),
                                (AboutTab::Story, t(lang, "Story", "História")),
                                (AboutTab::Qa, t(lang, "Q&A", "Perguntas")),
                                (AboutTab::License, t(lang, "License", "Licença")),
                            ] {
                                let active = self.about_tab == tab;
                                let response = ui.add(
                                    egui::Button::new(
                                        RichText::new(label)
                                            .size(10.8)
                                            .strong()
                                            .color(if active { palette.fg } else { palette.fg_faint }),
                                    )
                                    .frame(false)
                                    .min_size(Vec2::new(0.0, 26.0)),
                                );
                                if response.clicked() {
                                    self.about_tab = tab;
                                }
                                if active {
                                    let line = egui::Rect::from_min_max(
                                        Pos2::new(response.rect.left() + 4.0, response.rect.bottom() - 1.0),
                                        Pos2::new(response.rect.right() - 4.0, response.rect.bottom()),
                                    );
                                    ui.painter().rect_filled(line, 1.0, palette.accent);
                                }
                                ui.add_space(10.0);
                            }
                        });
                        ui.add_space(4.0);
                        // The whole About page scrolls as one document, so the
                        // full-width hero never squeezes the text into a tiny
                        // inner viewport on short screens.
                        ui.vertical(|ui| {
                                ui.set_width(ui.available_width());
                                match self.about_tab {
                                    AboutTab::Overview => {
                                        ui.label(
                                            RichText::new(t(
                                                lang,
                                                "A native IDE for modest machines. Rust, egui, WebKitGTK and a local Qwen model — no Electron, no telemetry.",
                                                "Uma IDE nativa para máquinas modestas. Rust, egui, WebKitGTK e um modelo Qwen local — sem Electron, sem telemetria.",
                                            ))
                                            .size(11.0)
                                            .color(palette.fg_muted),
                                        );
                                        ui.add_space(6.0);
                                        for line in [
                                            t(lang, "Syntax highlighting, bracket matching and snippets.", "Realce de sintaxe, pareamento de colchetes e trechos."),
                                            t(lang, "Indentation-aware highlighting and docstrings.", "Realce que respeita a indentação e docstrings."),
                                            t(lang, "HTML, CSS, JavaScript and the live preview bridge.", "HTML, CSS, JavaScript e a ponte de prévia ao vivo."),
                                            t(lang, "Offline Qwen completion through llama.cpp.", "Sugestões do Qwen offline via llama.cpp."),
                                        ] {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("•").size(10.6).color(palette.accent));
                                                ui.label(RichText::new(line).size(10.4).color(palette.fg_muted));
                                            });
                                        }
                                        ui.add_space(8.0);
                                        let mut specs = vec![
                                            (
                                                t(lang, "Processor", "Processador").to_owned(),
                                                self.hardware.cpu.clone(),
                                            ),
                                            (
                                                t(lang, "Cores", "Núcleos").to_owned(),
                                                format!("{} {}", self.hardware.cores, t(lang, "threads", "threads")),
                                            ),
                                            (
                                                t(lang, "Memory", "Memória").to_owned(),
                                                self.hardware.memory.clone(),
                                            ),
                                            (
                                                t(lang, "System", "Sistema").to_owned(),
                                                self.hardware.os.clone(),
                                            ),
                                            ("Kernel".to_owned(), self.hardware.kernel.clone()),
                                            (
                                                t(lang, "Architecture", "Arquitetura").to_owned(),
                                                self.hardware.architecture.clone(),
                                            ),
                                            (
                                                t(lang, "Renderer", "Renderizador").to_owned(),
                                                if self.software {
                                                    "egui / glow · software (llvmpipe)".to_owned()
                                                } else {
                                                    "egui / glow · OpenGL".to_owned()
                                                },
                                            ),
                                            (
                                                t(lang, "Text engine", "Motor de texto").to_owned(),
                                                "epaint · TTF/OTF".to_owned(),
                                            ),
                                        ];
                                        if !self.hardware.device.is_empty() {
                                            specs.push((
                                                t(lang, "Device", "Dispositivo").to_owned(),
                                                self.hardware.device.clone(),
                                            ));
                                        }
                                        Frame::NONE
                                            .fill(palette.panel_alt)
                                            .corner_radius(self.settings.ui_roundness as u8)
                                            .inner_margin(Margin::symmetric(12, 9))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.label(
                                                    RichText::new(t(lang, "THIS DEVICE", "ESTE DISPOSITIVO"))
                                                        .size(9.2)
                                                        .strong()
                                                        .color(palette.fg_faint),
                                                );
                                                ui.add_space(3.0);
                                                egui::Grid::new("kodemo-about-hardware")
                                                    .num_columns(2)
                                                    .spacing([14.0, 3.0])
                                                    .show(ui, |ui| {
                                                        for (label, value) in &specs {
                                                            ui.label(
                                                                RichText::new(label)
                                                                    .size(10.0)
                                                                    .color(palette.fg_faint),
                                                            );
                                                            ui.label(
                                                                RichText::new(util::trimmed_center(value, 62))
                                                                    .size(10.2)
                                                                    .color(palette.fg_muted),
                                                            )
                                                            .on_hover_text(value);
                                                            ui.end_row();
                                                        }
                                                    });
                                            });
                                    }
                                    AboutTab::Story => {
                                        ui.label(
                                            RichText::new(t(
                                                lang,
                                                "A Brazilian teenager, a Positivo laptop with a Celeron B800 and 1.5 GB of RAM, and a stubborn wish: write code comfortably without the machine giving up.",
                                                "Um adolescente brasileiro, um notebook Positivo com Celeron B800 e 1,5 GB de RAM, e um desejo teimoso: programar confortavelmente sem a máquina desistir.",
                                            ))
                                            .size(11.0)
                                            .color(palette.fg)
                                            .strong(),
                                        );
                                        ui.add_space(6.0);
                                        for paragraph in [
                                            t(
                                                lang,
                                                "That laptop ran Linux because it was the only way to keep it usable. Editors built on Electron asked for more memory than the whole machine had, and the ones that fit were either a terminal or a text editor with no project view.",
                                                "Aquele notebook rodava Linux porque era o único jeito de mantê-lo utilizável. Editores feitos em Electron pediam mais memória do que a máquina inteira tinha, e os que cabiam eram um terminal ou um editor de texto sem visão de projeto.",
                                            ),
                                            t(
                                                lang,
                                                "Kodemo is that wish, built in Rust with egui. It opens fast, draws its UI on the GPU and keeps every model, cache and setting inside your home folder.",
                                                "O Kodemo é esse desejo, feito em Rust com egui. Abre rápido, desenha a interface na GPU e mantém cada modelo, cache e configuração dentro da sua pasta pessoal.",
                                            ),
                                            t(
                                                lang,
                                                "It is deliberately small: no telemetry, no cloud account, no bundled browser engine except the WebKitGTK that is already installed. Hard problems on slow hardware are still worth solving, and free software is how a teenager in Brazil can read, change and share the tools they depend on.",
                                                "Ele é deliberadamente pequeno: sem telemetria, sem conta na nuvem, sem motor de navegador extra além do WebKitGTK já instalado. Problemas difíceis em hardware lento ainda valem a pena, e o software livre é como um adolescente no Brasil pode ler, mudar e compartilhar as ferramentas das quais depende.",
                                            ),
                                        ] {
                                            ui.label(
                                                RichText::new(paragraph)
                                                    .size(10.4)
                                                    .color(palette.fg_muted),
                                            );
                                            ui.add_space(6.0);
                                        }
                                        ui.add_space(2.0);
                                        ui.label(
                                            RichText::new(t(
                                                lang,
                                                "Built with help from DeepSeek V4.1 Flash on Freebuff.",
                                                "Desenvolvido com ajuda do DeepSeek V4.1 Flash no Freebuff.",
                                            ))
                                            .size(9.8)
                                            .color(palette.fg_faint),
                                        );
                                    }
                                    AboutTab::Qa => {
                                        for (question, answer) in [
                                            (
                                                t(lang, "Is Kodemo for big teams?", "O Kodemo é para equipes grandes?"),
                                                t(
                                                    lang,
                                                    "No. It is a hobby-sized IDE for students, hobbyists and small projects. It has no telemetry, no cloud and no enterprise tooling.",
                                                    "Não. É uma IDE de tamanho de hobby, para estudantes, entusiastas e projetos pequenos. Não tem telemetria, nuvem nem ferramentas corporativas.",
                                                ),
                                            ),
                                            (
                                                t(lang, "What is the GNU GPL v3?", "O que é a GNU GPL v3?"),
                                                t(
                                                    lang,
                                                    "The GNU General Public License is a free-software license. It guarantees everyone the freedom to run, study, share and modify the program. If you distribute a modified Kodemo, you must keep it under the same license and publish the source.",
                                                    "A Licença Pública Geral GNU é uma licença de software livre. Garante a todos a liberdade de executar, estudar, compartilhar e modificar o programa. Se você distribuir um Kodemo modificado, deve mantê-lo sob a mesma licença e publicar o código-fonte.",
                                                ),
                                            ),
                                            (
                                                t(lang, "Which language should I pick?", "Qual idioma devo escolher?"),
                                                t(
                                                    lang,
                                                    "Use English, Português or Español; the editor, menus and dialogs follow the setting immediately.",
                                                    "Use English, Português ou Español; o editor, os menus e os diálogos seguem a configuração imediatamente.",
                                                ),
                                            ),
                                            (
                                                t(lang, "Does the AI leave my machine?", "A IA sai da minha máquina?"),
                                                t(
                                                    lang,
                                                    "No. Ghost text and chat talk to a local llama.cpp server on 127.0.0.1. Models are downloaded once, then everything works offline.",
                                                    "Não. As sugestões e o chat falam com um servidor llama.cpp local em 127.0.0.1. Os modelos são baixados uma vez; depois tudo funciona offline.",
                                                ),
                                            ),
                                        ] {
                                            ui.label(
                                                RichText::new(question)
                                                    .size(10.8)
                                                    .strong()
                                                    .color(palette.accent),
                                            );
                                            ui.label(
                                                RichText::new(answer)
                                                    .size(10.4)
                                                    .color(palette.fg_muted),
                                            );
                                            ui.add_space(7.0);
                                        }
                                    }
                                    AboutTab::License => {
                                        ui.label(
                                            RichText::new(t(
                                                lang,
                                                "Free software under the GNU GPL v3.0 only.",
                                                "Software livre sob a GNU GPL v3.0 apenas.",
                                            ))
                                            .size(11.0)
                                            .strong()
                                            .color(palette.success),
                                        );
                                        ui.add_space(5.0);
                                        for paragraph in [
                                            t(
                                                lang,
                                                "The GNU GPL v3 is a copyleft license: everyone may use, study, share and improve Kodemo. If you redistribute it, modified or not, you must provide the source under the same license.",
                                                "A GNU GPL v3 é uma licença copyleft: todos podem usar, estudar, compartilhar e melhorar o Kodemo. Se você redistribuí-lo, modificado ou não, deve fornecer o código-fonte sob a mesma licença.",
                                            ),
                                            t(
                                                lang,
                                                "There is no warranty. Kodemo is a tool made by people who wanted a lighter editor, not a product with a support contract.",
                                                "Não há garantia. O Kodemo é uma ferramenta feita por pessoas que queriam um editor mais leve, não um produto com contrato de suporte.",
                                            ),
                                        ] {
                                            ui.label(
                                                RichText::new(paragraph)
                                                    .size(10.4)
                                                    .color(palette.fg_muted),
                                            );
                                            ui.add_space(6.0);
                                        }
                                        ui.hyperlink_to(
                                            RichText::new(t(
                                                lang,
                                                "Read the full license on gnu.org",
                                                "Ler a licença completa em gnu.org",
                                            ))
                                            .size(10.2),
                                            "https://www.gnu.org/licenses/gpl-3.0.html",
                                        );
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new(format!(
                                                "{}: {}",
                                                t(lang, "Settings file", "Arquivo de configuração"),
                                                Settings::path().display()
                                            ))
                                            .size(9.4)
                                            .color(palette.fg_faint),
                                        );
                                    }
                                }
                            });
                    });
                    });
                // Fixed footer below the scroll body: shortest tab or tallest
                // tab, Keyboard shortcuts and Close stay at the same spot.
                Frame::NONE
                    .inner_margin(Margin {
                        left: 18,
                        right: 18,
                        top: 2,
                        bottom: 0,
                    })
                    .show(ui, |ui| {
                        ui.set_width(card_width - 36.0);
                        ui.separator();
                        ui.add_space(4.0);
                        // ── Creator note ──────────────────────────────────────
                        let made_in = t(lang, "Made in Brazil", "Feito no Brasil");
                        let with_love = t(lang, ", with", ", com");
                        let note_font = FontId::proportional(10.2);
                        let text_width = |ui: &Ui, text: &str| {
                            ui.painter()
                                .layout_no_wrap(text.to_owned(), note_font.clone(), palette.fg_muted)
                                .size()
                                .x
                        };
                        let flag_size = Vec2::new(15.0, 10.5);
                        let heart_size = Vec2::splat(11.0);
                        let note_width = text_width(ui, made_in)
                            + 3.0
                            + flag_size.x
                            + 2.0
                            + text_width(ui, with_love)
                            + 3.0
                            + heart_size.x;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(((ui.available_width() - note_width) * 0.5).max(0.0));
                            ui.label(RichText::new(made_in).font(note_font.clone()).color(palette.fg_muted));
                            ui.add_space(3.0);
                            let (flag_rect, _) = ui.allocate_exact_size(flag_size, Sense::hover());
                            paint_brazil_flag(ui.painter(), flag_rect);
                            ui.add_space(2.0);
                            ui.label(RichText::new(with_love).font(note_font.clone()).color(palette.fg_muted));
                            ui.add_space(3.0);
                            let (heart_rect, _) = ui.allocate_exact_size(heart_size, Sense::hover());
                            paint_heart(ui.painter(), heart_rect.shrink(1.0), palette.error);
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t(lang, "Keyboard shortcuts", "Atalhos de teclado"))
                                            .size(10.4),
                                    )
                                    .fill(palette.panel_alt)
                                    .corner_radius(button_radius(ui)),
                                )
                                .clicked()
                            {
                                help = true;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(t(lang, "Close", "Fechar"))
                                                .color(palette.accent_fg),
                                        )
                                        .fill(palette.accent)
                                        .corner_radius(button_radius(ui)),
                                    )
                                    .clicked()
                                {
                                    close = true;
                                }
                            });
                        });
                    });
            });
            crate::wallpaper::paint_popup_blur(ctx, &mut self.wallpaper, self.settings.ui_blur, self.settings.ui_opacity, modal.response.rect, self.settings.ui_roundness as f32);
        if modal.backdrop_response.clicked() || ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if help {
            self.about_open = false;
            self.help_open = true;
        }
        if close {
            self.about_open = false;
        }
    }

    fn show_help(&mut self, ctx: &egui::Context) {
        let alpha = self.popup_alpha(ctx, Id::new("kodemo-help-dialog"), self.help_open);
        if alpha <= 0.001 {
            return;
        }
        let palette = self.palette.clone();
        let lang = self.lang();
        let mut close = false;
        let entries = [
            (
                t(lang, "Command palette", "Paleta de comandos"),
                "Ctrl+Shift+P",
            ),
            (t(lang, "Quick open file", "Abrir arquivo rápido"), "Ctrl+P"),
            (t(lang, "Save", "Salvar"), "Ctrl+S"),
            (t(lang, "Save as", "Salvar como"), "Ctrl+Shift+S"),
            (t(lang, "Close editor", "Fechar editor"), "Ctrl+W"),
            (
                t(lang, "Toggle sidebar", "Alternar barra lateral"),
                "Ctrl+B",
            ),
            (t(lang, "Toggle panel", "Alternar painel"), "Ctrl+J"),
            (
                t(lang, "Toggle live preview", "Alternar prévia ao vivo"),
                "Ctrl+Alt+P",
            ),
            (t(lang, "Settings", "Configurações"), "Ctrl+,"),
            (t(lang, "Find in files", "Localizar nos arquivos"), "Ctrl+Shift+F"),
            (t(lang, "Go to line", "Ir para linha"), "Ctrl+G"),
            (t(lang, "Terminal", "Terminal"), "Ctrl+`"),
            (
                t(lang, "Zoom in / out", "Aumentar / diminuir zoom"),
                "Ctrl+= / Ctrl+-",
            ),
            (
                t(lang, "Full screen", "Tela cheia"),
                "F11",
            ),
            (
                t(lang, "Accept suggestion", "Aceitar sugestão"),
                "Tab",
            ),
        ];
        let modal = Modal::new(Id::new("kodemo-help-dialog"))
            .frame(modal_frame_faded(&palette, alpha, self.settings.ui_roundness))
            .backdrop_color(Color32::from_black_alpha((110.0 * alpha) as u8))
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                if !self.help_open {
                    ui.disable();
                }
                ui.set_width(560.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t(lang, "Keyboard shortcuts", "Atalhos de teclado"))
                            .size(15.0)
                            .strong()
                            .color(palette.fg),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if small_icon_button(ui, Icon::Close, &palette, t(lang, "Close", "Fechar")).clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(8.0);
                ScrollArea::vertical()
                    .id_salt("kodemo-help-scroll")
                    .max_height(430.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Grid::new("kodemo-help-grid")
                            .num_columns(2)
                            .spacing([20.0, 7.0])
                            .striped(true)
                            .show(ui, |ui| {
                                for (action, shortcut) in entries {
                                    ui.label(
                                        RichText::new(action)
                                            .size(11.5)
                                            .color(palette.fg_muted),
                                    );
                                    ui.label(
                                        RichText::new(shortcut)
                                            .font(FontId::monospace(10.8))
                                            .color(palette.fg),
                                    );
                                    ui.end_row();
                                }
                            });
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(t(
                                lang,
                                "Tip: the command palette lists every action, even those without a shortcut.",
                                "Dica: a paleta de comandos lista todas as ações, mesmo as sem atalho.",
                            ))
                            .size(10.5)
                            .color(palette.fg_faint),
                        );
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(t(lang, "Close", "Fechar"))
                                        .color(palette.accent_fg),
                                )
                                .fill(palette.accent)
                                .corner_radius(button_radius(ui)),
                            )
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
            });
            crate::wallpaper::paint_popup_blur(ctx, &mut self.wallpaper, self.settings.ui_blur, self.settings.ui_opacity, modal.response.rect, self.settings.ui_roundness as f32);
        if modal.backdrop_response.clicked() || ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if close {
            self.help_open = false;
        }
    }
}

impl KodemoApp {
    fn show_update_popup(&mut self, ctx: &egui::Context) {
        let alpha = self.popup_alpha(
            ctx,
            Id::new("kodemo-maintenance-popup"),
            !self.update_dismissed,
        );
        if alpha <= 0.001 {
            return;
        }
        let missing = if self.settings.ai_enabled {
            let mut items = Vec::new();
            if self.settings.find_llama_server().is_none() {
                items.push(t(
                    self.lang(),
                    "llama-server is not installed (needed for local AI).",
                    "llama-server não está instalado (necessário para a IA local).",
                ));
            }
            if self.settings.find_code_model().is_none() {
                items.push(t(
                    self.lang(),
                    "No Qwen Coder Base model was found in ~/.local/share/kodemo/models.",
                    "Nenhum modelo Qwen foi encontrado em ~/.local/share/kodemo/models.",
                ));
            }
            (!items.is_empty()).then(|| items.join("\n"))
        } else {
            None
        };
        let update = self.update_available.clone();
        if update.is_none() && missing.is_none() {
            return;
        }
        if self.detective.is_none() {
            // Full 1024x1536 source, no thumbnail: the mascot is drawn from
            // its native pixels, and the mipmaps keep the downscale clean.
            let image = image::load_from_memory(include_bytes!("../assets/kodemi-detective.png"))
                .ok()
                .map(|image| {
                    let image = image.to_rgba8();
                    let size = [image.width() as usize, image.height() as usize];
                    egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw())
                });
            if let Some(color) = image {
                self.detective = Some(ctx.load_texture(
                    "kodemi-detective",
                    color,
                    egui::TextureOptions {
                        magnification: egui::TextureFilter::Linear,
                        minification: egui::TextureFilter::Linear,
                        mipmap_mode: Some(egui::TextureFilter::Linear),
                        ..Default::default()
                    },
                ));
            }
        }
        let palette = self.palette.clone();
        let mut close = false;
        let mut action = false;
let modal = Modal::new(Id::new("kodemo-maintenance-popup"))
            .frame(modal_frame_faded(&palette, alpha, self.settings.ui_roundness))
            .backdrop_color(Color32::from_black_alpha((120.0 * alpha) as u8))
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                if self.update_dismissed {
                    ui.disable();
                }
                ui.set_width(440.0);
                ui.vertical_centered(|ui| {
                    if let Some(texture) = &self.detective {
                        ui.add(egui::Image::from_texture(texture).fit_to_exact_size(Vec2::splat(150.0)));
                    }
                    ui.add_space(6.0);
                    let title = if let Some(version) = &update {
                        format!(
                            "{} {version} {}",
                            t(self.lang(), "Kodemo", "Kodemo"),
                            t(self.lang(), "is available", "está disponível")
                        )
                    } else {
                        t(
                            self.lang(),
                            "Some local files are missing",
                            "Alguns arquivos locais estão faltando",
                        )
                        .to_owned()
                    };
                    ui.label(
                        RichText::new(title)
                            .size(16.0)
                            .strong()
                            .color(palette.fg),
                    );
                    ui.add_space(4.0);
                    if let Some(text) = &missing {
                        ui.label(
                            RichText::new(text)
                                .size(10.6)
                                .color(palette.fg_muted),
                        );
                    }
                    if update.is_some() {
                        ui.label(
                            RichText::new(t(
                                self.lang(),
                                "Kodemi found a new release on GitHub. Open the releases page to install it.",
                                "Kodemi encontrou uma nova versão no GitHub. Abra a página de releases para instalar.",
                            ))
                            .size(10.6)
                            .color(palette.fg_muted),
                        );
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(if update.is_some() {
                                        t(self.lang(), "Open releases", "Abrir releases")
                                    } else {
                                        t(self.lang(), "Open AI settings", "Abrir ajustes de IA")
                                    })
                                    .color(palette.accent_fg),
                                )
                                .fill(palette.accent)
                                .corner_radius(button_radius(ui)),
                            )
                            .clicked()
                        {
                            action = true;
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(t(self.lang(), "Later", "Depois"))
                                        .size(10.5),
                                )
                                .fill(palette.panel_alt)
                                .corner_radius(button_radius(ui)),
                            )
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
            });
            crate::wallpaper::paint_popup_blur(ctx, &mut self.wallpaper, self.settings.ui_blur, self.settings.ui_opacity, modal.response.rect, self.settings.ui_roundness as f32);
        if action {
            if update.is_some() {
                fs_util::open_external("https://github.com/miguel04685/kodemo/releases");
            } else {
                self.pending_command = Some(Command::OpenSettings);
            }
            close = true;
        }
        if close || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.update_dismissed = true;
        }
    }
}

fn check_for_update() -> Receiver<String> {
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("kodemo-update-check".to_owned())
        .spawn(move || {
            let output = std::process::Command::new("curl")
                .args([
                    "-fsSL",
                    "--max-time",
                    "8",
                    "https://api.github.com/repos/miguel04685/kodemo/releases/latest",
                ])
                .output();
            let Ok(output) = output else { return };
            if !output.status.success() {
                return;
            }
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
                return;
            };
            let Some(tag) = value.get("tag_name").and_then(|v| v.as_str()) else {
                return;
            };
            let remote = tag.trim_start_matches('v');
            if version_is_newer(remote, env!("CARGO_PKG_VERSION")) {
                let _ = tx.send(remote.to_owned());
            }
        })
        .ok();
    rx
}

/// Red lines for a whole-file review: every line the model wants to replace
/// or delete, as character spans in the current document.
fn review_underlines(text: &str, edits: &[FileEdit]) -> Vec<DiagnosticSpan> {
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(text.chars().enumerate().filter_map(|(index, ch)| {
            (ch == '\n').then_some(index + 1)
        }))
        .collect();
    let total = text.chars().count();
    let mut spans: Vec<DiagnosticSpan> = edits
        .iter()
        .filter_map(|edit| {
            let start = *line_starts.get(edit.line)?;
            let end = line_starts.get(edit.line + 1).copied().unwrap_or(total);
            (end > start).then_some(DiagnosticSpan {
                start,
                end: end - 1,
            })
        })
        .collect();
    spans.sort_by_key(|span| span.start);
    spans.dedup_by_key(|span| span.start);
    spans
}

fn line_issues(text: &str, review: &[String]) -> Vec<DiagnosticSpan> {
    let mut issues = Vec::new();
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(text.chars().enumerate().filter_map(|(index, ch)| {
            (ch == '\n').then_some(index + 1)
        }))
        .collect();
    for line in review {
        let lower = line.to_ascii_lowercase();
        let Some(index) = lower.find("line ") else {
            continue;
        };
        let number: String = lower[index + 5..]
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect();
        let Ok(number) = number.parse::<usize>() else {
            continue;
        };
        let Some(&start) = line_starts.get(number.saturating_sub(1)) else {
            continue;
        };
        let end = line_starts.get(number).copied().unwrap_or_else(|| text.chars().count());
        if end > start {
            issues.push(DiagnosticSpan { start, end: end - 1 });
        }
    }
    issues.sort_by_key(|issue| issue.start);
    issues.dedup_by_key(|issue| issue.start);
    issues
}

fn version_is_newer(remote: &str, local: &str) -> bool {
    let parse = |value: &str| -> Vec<u32> {
        value
            .split(['.', '-', '+'])
            .take(3)
            .map(|part| part.parse::<u32>().unwrap_or(0))
            .collect()
    };
    let remote = parse(remote);
    let local = parse(local);
    for index in 0..3 {
        let r = remote.get(index).copied().unwrap_or(0);
        let l = local.get(index).copied().unwrap_or(0);
        if r != l {
            return r > l;
        }
    }
    false
}

/// Sidebar padding grows gently with the panel width so narrow and wide
/// layouts both keep a consistent visual margin.
fn chat_bubble(
    ui: &mut Ui,
    from_ai: bool,
    message: &str,
    width: f32,
    palette: &ThemePalette,
    pad: f32,
) {
    // Keep an equal gutter on both sides. The old value measured only one
    // margin, which made right-aligned replies overflow the sidebar when it
    // was narrowed.
    let max = (width - pad).clamp(88.0, 620.0);
    let inner = (max - 18.0).max(60.0);
    let draw = |ui: &mut Ui| {
        let fill = if from_ai {
            palette.panel_alt
        } else {
            theme::alpha(palette.accent, 52)
        };
        // A horizontal parent has an effectively unbounded width, so the text
        // label must get an explicit wrapping viewport or it clips at the
        // sidebar edge instead of wrapping.
        ui.allocate_ui_with_layout(
            Vec2::new(max, 0.0),
            Layout::top_down(Align::Min),
            |ui| {
                Frame::NONE
                    .fill(fill)
                    .stroke(Stroke::new(
                        1.0_f32,
                        if from_ai {
                            palette.border
                        } else {
                            theme::alpha(palette.accent, 100)
                        },
                    ))
                    .corner_radius(button_radius(ui))
                    .inner_margin(Margin::symmetric(9, 7))
                    .show(ui, |ui| {
                        ui.set_width(inner);
                        ui.add(
                            egui::Label::new(
                                RichText::new(message)
                                    .size(10.6)
                                    .color(if from_ai { palette.fg_muted } else { palette.fg }),
                            )
                            .wrap(),
                        );
                    });
            },
        );
    };
    if from_ai {
        ui.horizontal(|ui| {
            ui.add_space(pad);
            draw(ui);
        });
    } else {
        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
            ui.add_space(pad);
            draw(ui);
        });
    }
}

fn sidebar_pad(ui: &Ui) -> f32 {
    (ui.available_width() * 0.05).clamp(10.0, 18.0)
}

/// Modal frame with its fill and border scaled by a fade value. `Ui::set_opacity`
/// only affects shapes painted after it, so the modal's own background has to be
/// faded here or the panel would stay opaque until it vanished in one frame.
fn modal_frame_faded(palette: &ThemePalette, alpha: f32, radius: u8) -> Frame {
    let a = (alpha.clamp(0.0, 1.0) * 255.0) as u8;
    Frame::NONE
        .fill(theme::alpha(palette.panel, a))
        .stroke(Stroke::new(1.0_f32, theme::alpha(palette.border_strong, a)))
        .corner_radius(radius)
        .inner_margin(Margin::symmetric(18, 15))
}

/// Wide HSV wheel: a hue ring around a saturation/value square. Both regions
/// use the full popup width instead of egui's small fixed-size picker.
fn color_wheel(ui: &mut Ui, color: &mut Color32) {
    let width = ui.available_width().max(180.0);
    let height = (width * 0.68).clamp(160.0, 230.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
    let center = rect.center();
    let outer = (rect.height() * 0.47).min(rect.width() * 0.46);
    let inner = outer * 0.70;
    let painter = ui.painter().with_clip_rect(rect);
    let hsva = egui::ecolor::Hsva::from(*color);
    let segments = 96usize;
    let mut mesh = egui::epaint::Mesh::default();
    for index in 0..=segments {
        let angle = index as f32 / segments as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let dir = Vec2::new(angle.cos(), angle.sin());
        let hue = (index as f32 / segments as f32).rem_euclid(1.0);
        let ring_color = hsv_color(hue, 0.92, 0.98, 255);
        mesh.colored_vertex(center + dir * inner, ring_color);
        mesh.colored_vertex(center + dir * outer, ring_color);
    }
    for index in 0..segments {
        let base = (index * 2) as u32;
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 1, base + 3, base + 2);
    }
    painter.add(egui::Shape::mesh(mesh));

    // Saturation/value square, inset just enough for the ring.
    let side = inner * 1.24;
    let square = egui::Rect::from_center_size(center, Vec2::splat(side));
    let steps = 18usize;
    let mut square_mesh = egui::epaint::Mesh::default();
    for row in 0..=steps {
        let v = 1.0 - row as f32 / steps as f32;
        for column in 0..=steps {
            let s = column as f32 / steps as f32;
            let point = Pos2::new(
                square.left() + s * square.width(),
                square.top() + (1.0 - v) * square.height(),
            );
            square_mesh.colored_vertex(point, hsv_color(hsva.h, s, v, 255));
        }
    }
    for row in 0..steps {
        for column in 0..steps {
            let base = (row * (steps + 1) + column) as u32;
            let next = base + (steps + 1) as u32;
            square_mesh.add_triangle(base, base + 1, next);
            square_mesh.add_triangle(base + 1, next + 1, next);
        }
    }
    painter.add(egui::Shape::mesh(square_mesh));
    painter.rect_stroke(square, 3.0, Stroke::new(1.0_f32, Color32::from_white_alpha(55)), StrokeKind::Inside);

    if response.clicked() || response.dragged() {
        if let Some(pointer) = response.interact_pointer_pos() {
            let delta = pointer - center;
            let distance = delta.length();
            if distance >= inner && distance <= outer + 3.0 {
                let hue = (delta.y.atan2(delta.x) + std::f32::consts::FRAC_PI_2)
                    .rem_euclid(std::f32::consts::TAU)
                    / std::f32::consts::TAU;
                *color = Color32::from(egui::ecolor::Hsva::new(hue, hsva.s, hsva.v, 1.0));
            } else if square.contains(pointer) {
                let s = ((pointer.x - square.left()) / square.width()).clamp(0.0, 1.0);
                let v = 1.0 - ((pointer.y - square.top()) / square.height()).clamp(0.0, 1.0);
                *color = Color32::from(egui::ecolor::Hsva::new(hsva.h, s, v, 1.0));
            }
        }
    }
    // Hue marker on the ring and saturation/value marker in the square.
    let angle = hsva.h * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
    let marker = center
        + Vec2::new(angle.cos(), angle.sin()) * ((inner + outer) * 0.5);
    painter.circle_stroke(marker, 5.0, Stroke::new(2.0_f32, Color32::WHITE));
    painter.circle_stroke(marker, 6.0, Stroke::new(1.0_f32, Color32::from_black_alpha(90)));
    let cursor = Pos2::new(
        square.left() + hsva.s * square.width(),
        square.top() + (1.0 - hsva.v) * square.height(),
    );
    painter.circle_stroke(cursor, 4.0, Stroke::new(2.0_f32, Color32::WHITE));
}

/// Start an inline audio preview for the media editor. mpv is preferred for
/// broad codec support; ffplay is the fallback when mpv is not installed.
fn spawn_media_audio(path: &std::path::Path) -> Option<std::process::Child> {
    let path = path.to_string_lossy().to_string();
    for (program, args) in [
        (
            "mpv",
            vec![
                "--no-video".to_owned(),
                "--really-quiet".to_owned(),
                "--force-window=no".to_owned(),
                path.clone(),
            ],
        ),
        (
            "ffplay",
            vec![
                "-nodisp".to_owned(),
                "-autoexit".to_owned(),
                "-loglevel".to_owned(),
                "quiet".to_owned(),
                path.clone(),
            ],
        ),
    ] {
        if let Ok(child) = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            return Some(child);
        }
    }
    None
}

fn hsv_color(h: f32, s: f32, v: f32, alpha: u8) -> Color32 {
    let h = h.rem_euclid(1.0) * 6.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    let (r, g, b) = match i % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    Color32::from_rgba_unmultiplied(
        (r * 255.0) as u8,
        (g * 255.0) as u8,
        (b * 255.0) as u8,
        alpha,
    )
}

fn settings_section(ui: &mut Ui, title: &str, palette: &ThemePalette) {
    ui.add_space(8.0);
    ui.label(
        RichText::new(title.to_uppercase())
            .size(9.8)
            .strong()
            .color(palette.accent),
    );
    ui.add_space(2.0);
    ui.separator();
    ui.add_space(2.0);
}

fn settings_row(
    ui: &mut Ui,
    label: &str,
    palette: &ThemePalette,
    add: impl FnOnce(&mut Ui),
) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [170.0, 22.0],
            egui::Label::new(
                RichText::new(label)
                    .size(11.3)
                    .color(palette.fg_muted),
            ),
        );
        add(ui);
    });
    ui.add_space(1.0);
}

fn command_palette(lang: Lang) -> Vec<(String, Command, &'static str)> {
    vec![
        (t(lang, "New File…", "Novo arquivo…").to_owned(), Command::NewFile, "Ctrl+N"),
        (t(lang, "Open File…", "Abrir arquivo…").to_owned(), Command::OpenFile, "Ctrl+O"),
        (t(lang, "Open Folder…", "Abrir pasta…").to_owned(), Command::OpenFolder, "Ctrl+Shift+O"),
        (t(lang, "Save", "Salvar").to_owned(), Command::Save, "Ctrl+S"),
        (t(lang, "Save As…", "Salvar como…").to_owned(), Command::SaveAs, "Ctrl+Shift+S"),
        (t(lang, "Save All", "Salvar tudo").to_owned(), Command::SaveAll, ""),
        (t(lang, "Close Editor", "Fechar editor").to_owned(), Command::CloseTab, "Ctrl+W"),
        (t(lang, "Close Other Editors", "Fechar outros editores").to_owned(), Command::CloseOthers, ""),
        (t(lang, "Quick Open File", "Abrir arquivo rápido").to_owned(), Command::QuickOpen, "Ctrl+P"),
        (t(lang, "Command Palette", "Paleta de comandos").to_owned(), Command::CommandPalette, "Ctrl+Shift+P"),
        (t(lang, "Find in Files", "Localizar nos arquivos").to_owned(), Command::FindInFiles, "Ctrl+Shift+F"),
        (t(lang, "Go to Line…", "Ir para linha…").to_owned(), Command::GoToLine, "Ctrl+G"),
        (t(lang, "Toggle Line Comment", "Comentar linha").to_owned(), Command::ToggleComment, "Ctrl+/"),
        (t(lang, "CSS Design Tools…", "Ferramentas de design CSS…").to_owned(), Command::DesignTools, "Ctrl+Shift+D"),
        (t(lang, "Toggle Sidebar", "Alternar barra lateral").to_owned(), Command::ToggleSidebar, "Ctrl+B"),
        (t(lang, "Toggle Bottom Panel", "Alternar painel inferior").to_owned(), Command::TogglePanel, "Ctrl+J"),
        (t(lang, "Toggle Live Preview", "Alternar prévia ao vivo").to_owned(), Command::TogglePreview, "Ctrl+Alt+P"),
        (t(lang, "Toggle Word Wrap", "Alternar quebra de linha").to_owned(), Command::ToggleWordWrap, ""),
        (t(lang, "Toggle Minimap", "Alternar minimapa").to_owned(), Command::ToggleMinimap, ""),
        (t(lang, "Toggle Ghost Suggestions", "Alternar sugestões fantasma").to_owned(), Command::ToggleGhost, ""),
        (t(lang, "Review the whole file", "Revisar o arquivo inteiro").to_owned(), Command::FileGhost, "Ctrl+Shift+G"),
        (t(lang, "Run Project", "Executar projeto").to_owned(), Command::RunProject, "Ctrl+F5"),
        (t(lang, "Compile Project", "Compilar projeto").to_owned(), Command::CompileProject, "Ctrl+Shift+B"),
        (t(lang, "Close All Files and Project", "Fechar todos os arquivos e projeto").to_owned(), Command::CloseAll, ""),
        (t(lang, "Close Project", "Fechar projeto").to_owned(), Command::CloseProject, ""),
        (t(lang, "Toggle AI", "Alternar IA").to_owned(), Command::ToggleAi, ""),
        (t(lang, "Restart AI Server", "Reiniciar servidor de IA").to_owned(), Command::RestartAi, ""),
        (t(lang, "Reload Preview", "Recarregar prévia").to_owned(), Command::ReloadPreview, "F5"),
        (t(lang, "Open Preview in Browser", "Abrir prévia no navegador").to_owned(), Command::OpenInBrowser, ""),
        (t(lang, "Toggle Terminal", "Alternar terminal").to_owned(), Command::ToggleTerminal, "Ctrl+`"),
        (t(lang, "New Terminal", "Novo terminal").to_owned(), Command::NewTerminal, "Ctrl+Shift+`"),
        (t(lang, "Clear Terminal", "Limpar terminal").to_owned(), Command::ClearTerminal, ""),
        (t(lang, "Copy Path", "Copiar caminho").to_owned(), Command::CopyPath, ""),
        (t(lang, "Reveal in File Manager", "Mostrar no gerenciador de arquivos").to_owned(), Command::RevealActive, ""),
        (t(lang, "Settings", "Configurações").to_owned(), Command::OpenSettings, "Ctrl+,"),
        (t(lang, "Keyboard Shortcuts", "Atalhos de teclado").to_owned(), Command::OpenHelp, ""),
        (t(lang, "About Kodemo", "Sobre o Kodemo").to_owned(), Command::OpenAbout, ""),
        (t(lang, "Zoom In", "Aumentar zoom").to_owned(), Command::ZoomIn, "Ctrl+="),
        (t(lang, "Zoom Out", "Diminuir zoom").to_owned(), Command::ZoomOut, "Ctrl+-"),
        (t(lang, "Reset Zoom", "Redefinir zoom").to_owned(), Command::ZoomReset, "Ctrl+0"),
        (t(lang, "Toggle Full Screen", "Alternar tela cheia").to_owned(), Command::ToggleFullscreen, "F11"),
        (t(lang, "Exit", "Sair").to_owned(), Command::Exit, ""),
    ]
}

fn welcome_action(ui: &mut Ui, icon: Icon, label: &str, palette: &ThemePalette) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(118.0, 68.0), Sense::click());
    let fill = if response.hovered() {
        palette.panel_alt
    } else {
        palette.panel
    };
    let radius = button_radius(ui);
    ui.painter().rect_filled(rect, radius, fill);
    ui.painter().rect_stroke(
        rect,
        radius,
        Stroke::new(1.0_f32, palette.border),
        StrokeKind::Inside,
    );
    icons::draw(
        ui.painter(),
        egui::Rect::from_center_size(
            Pos2::new(rect.center().x, rect.top() + 24.0),
            Vec2::splat(26.0),
        ),
        icon,
        palette.accent,
        1.2,
    );
    ui.painter().text(
        Pos2::new(rect.center().x, rect.bottom() - 14.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(10.6),
        palette.fg_muted,
    );
    response.clicked()
}

fn language_color(language: Language, palette: &ThemePalette) -> Color32 {
    match language {
        Language::Rust => palette.syntax_tag,
        Language::Python => palette.warning,
        Language::JavaScript | Language::TypeScript => palette.syntax_attribute,
        Language::Html => palette.syntax_keyword,
        Language::Css => palette.syntax_property,
        Language::Json => palette.warning,
        Language::Markdown => palette.accent,
        Language::Toml | Language::Yaml => palette.syntax_type,
        Language::Shell => palette.success,
        Language::Sql => palette.info,
        Language::C | Language::Cpp => palette.syntax_function,
        Language::Php => palette.syntax_type,
        Language::Java => palette.error,
        Language::Go => palette.info,
        Language::CSharp => palette.syntax_attribute,
        Language::Kotlin => palette.syntax_keyword,
        Language::Lua => palette.syntax_tag,
        Language::Swift => palette.syntax_function,
        Language::Ruby => palette.error,
        Language::Dart => palette.info,
        Language::Scala => palette.syntax_type,
        Language::R => palette.syntax_property,
        Language::Perl => palette.warning,
        Language::Elixir => palette.syntax_variable,
        Language::Haskell => palette.syntax_type,
        Language::Zig => palette.syntax_macro,
        Language::Nim => palette.syntax_constant,
        Language::Julia => palette.syntax_keyword,
        Language::PowerShell => palette.info,
        Language::Assembly => palette.fg_muted,
        Language::Solidity => palette.syntax_type,
        Language::ObjectiveC => palette.syntax_function,
        Language::Groovy => palette.syntax_attribute,
        Language::Plain => palette.fg_faint,
    }
}

fn draw_diagnostic_underlines(
    ui: &Ui,
    galley: &egui::Galley,
    galley_pos: Pos2,
    clip: egui::Rect,
    issues: &[DiagnosticSpan],
    cursor: usize,
    color: Color32,
) {
    if issues.is_empty() {
        return;
    }
    let painter = ui.painter().with_clip_rect(clip);
    let mut char_index = 0usize;
    let mut issue_index = 0usize;
    for row in &galley.rows {
        let row_start = char_index;
        let row_end = row_start + row.glyphs.len();
        while issue_index < issues.len() && issues[issue_index].end <= row_start {
            issue_index += 1;
        }
        let y = galley_pos.y + row.rect.bottom() - 2.0;
        let visible = y >= clip.top() - 2.0 && galley_pos.y + row.rect.top() <= clip.bottom() + 2.0;
        if visible && row_end > row_start {
            let mut index = issue_index;
            while index < issues.len() && issues[index].start < row_end {
                let issue = issues[index];
                if !(issue.start <= cursor && cursor <= issue.end) {
                    let start = issue.start.max(row_start) - row_start;
                    let end = issue.end.min(row_end) - row_start;
                    if end > start {
                        let x1 = galley_pos.x + row.x_offset(start);
                        let x2 = galley_pos.x + row.x_offset(end);
                        if x2 > x1 {
                            let mut points = Vec::with_capacity(((x2 - x1) / 2.5) as usize + 2);
                            let mut x = x1;
                            let mut high = false;
                            while x < x2 {
                                points.push(Pos2::new(x, y + if high { -0.8 } else { 0.8 }));
                                high = !high;
                                x += 2.5;
                            }
                            points.push(Pos2::new(x2, y));
                            painter.add(egui::Shape::line(points, Stroke::new(1.0_f32, color)));
                        }
                    }
                }
                index += 1;
            }
        }
        char_index = row_end + row.ends_with_newline as usize;
    }
}

fn minimap_bars(
    text: &str,
    width: f32,
    height: f32,
    palette: &ThemePalette,
) -> Vec<(egui::Rect, Color32)> {
    let lines: Vec<&str> = text.lines().take(240).collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let row = (height / lines.len() as f32).clamp(0.8, 2.6);
    let mut y = 4.0;
    let mut bars = Vec::with_capacity(lines.len());
    for line in &lines {
        let trimmed = line.trim_end();
        if !trimmed.trim().is_empty() {
            let indent = line.len() - line.trim_start().len();
            let x = 5.0 + (indent as f32 * 0.55).min(width * 0.32);
            let bar_width = ((trimmed.len() as f32 * 0.9).min(width - 9.0)).max(2.0);
            let color = if trimmed.trim_start().starts_with("//")
                || trimmed.trim_start().starts_with('#')
            {
                theme::alpha(palette.syntax_comment, 150)
            } else {
                theme::alpha(palette.fg_faint, 125)
            };
            bars.push((
                egui::Rect::from_min_size(Pos2::new(x, y), Vec2::new(bar_width, row.max(1.0))),
                color,
            ));
        }
        y += row + 0.7;
        if y > height - 2.0 {
            break;
        }
    }
    bars
}

fn activity_button(
    ui: &mut Ui,
    icon: Icon,
    active: bool,
    palette: &ThemePalette,
    tooltip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(46.0, 42.0), Sense::click());
    // The caller picks the cue: a slide for the sidebar activities, a click for
    // Settings and About.
    let pill = rect.shrink2(Vec2::new(4.0, 3.0));
    let radius = button_radius(ui);
    if active {
        ui.painter()
            .rect_filled(pill, radius, theme::alpha(palette.accent, 26));
        ui.painter().rect_filled(
            egui::Rect::from_center_size(
                Pos2::new(rect.left() + 3.0, rect.center().y),
                Vec2::new(3.0, 20.0),
            ),
            1.5,
            palette.accent,
        );
    } else if response.hovered() {
        ui.painter().rect_filled(pill, radius, palette.hover);
    }
    icons::draw(
        ui.painter(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
        icon,
        if active {
            palette.accent
        } else {
            palette.fg_muted
        },
        1.25,
    );
    response.on_hover_text(tooltip)
}

fn inline_icon(ui: &mut Ui, icon: Icon, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    icons::draw(
        ui.painter(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(size * 0.78)),
        icon,
        color,
        1.1,
    );
}

fn inline_icon_button(
    ui: &mut Ui,
    icon: Icon,
    size: f32,
    color: Color32,
    tooltip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if response.clicked() {
        crate::sound::click();
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, button_radius(ui), theme::alpha(color, 38));
    }
    icons::draw(
        ui.painter(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(size * 0.72)),
        icon,
        color,
        1.1,
    );
    response.on_hover_text(tooltip)
}

/// Corner radius used by every button, including the hand-painted start page
/// cards, activity-bar toggles and window controls. It comes from the widget
/// radius that `theme::apply_style` derives from the Corner roundness setting,
/// so changing that slider reaches buttons that do not use `egui::Button`.
fn button_radius(ui: &Ui) -> CornerRadius {
    ui.style().visuals.widgets.inactive.corner_radius
}

fn icon_button(
    ui: &mut Ui,
    icon: Icon,
    size: f32,
    palette: &ThemePalette,
    tooltip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if response.clicked() {
        crate::sound::click();
    }
    if response.hovered() {
        ui.painter().rect_filled(rect, button_radius(ui), palette.hover);
    }
    icons::draw(
        ui.painter(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(size * 0.68)),
        icon,
        palette.fg_muted,
        1.1,
    );
    response.on_hover_text(tooltip)
}

fn small_icon_button(
    ui: &mut Ui,
    icon: Icon,
    palette: &ThemePalette,
    tooltip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
    if response.clicked() {
        crate::sound::click();
    }
    if response.hovered() {
        ui.painter().rect_filled(rect, button_radius(ui), palette.hover);
    }
    icons::draw(
        ui.painter(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(13.0)),
        icon,
        palette.fg_muted,
        1.15,
    );
    response.on_hover_text(tooltip)
}

/// A tiny Brazilian flag for the About creator note: green field, yellow
/// lozenge and the blue globe, drawn with primitives so it needs no asset.
fn paint_brazil_flag(painter: &egui::Painter, rect: egui::Rect) {
    let rounding = 1.5;
    painter.rect_filled(rect, rounding, Color32::from_rgb(0x00, 0x9B, 0x3B));
    let center = rect.center();
    let half = Vec2::new(rect.width() * 0.42, rect.height() * 0.36);
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(center.x, center.y - half.y),
            Pos2::new(center.x + half.x, center.y),
            Pos2::new(center.x, center.y + half.y),
            Pos2::new(center.x - half.x, center.y),
        ],
        Color32::from_rgb(0xFF, 0xDF, 0x00),
        Stroke::NONE,
    ));
    painter.circle_filled(center, rect.height() * 0.19, Color32::from_rgb(0x00, 0x27, 0x76));
}

/// A small filled heart: two lobes plus a point, no font needed.
fn paint_heart(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let lobe = rect.width() * 0.27;
    let top = rect.top() + lobe;
    painter.circle_filled(Pos2::new(rect.left() + lobe, top), lobe, color);
    painter.circle_filled(Pos2::new(rect.right() - lobe, top), lobe, color);
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(rect.left() + rect.width() * 0.06, top + lobe * 0.25),
            Pos2::new(rect.right() - rect.width() * 0.06, top + lobe * 0.25),
            Pos2::new(rect.center().x, rect.bottom()),
        ],
        color,
        Stroke::NONE,
    ));
}

fn result_row(
    ui: &mut Ui,
    selected: bool,
    title: &str,
    hint: &str,
    palette: &ThemePalette,
    indent: f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 23.0),
        Sense::click(),
    );
    if selected {
        ui.painter()
            .rect_filled(rect, button_radius(ui), theme::alpha(palette.accent, 38));
    } else if response.hovered() {
        ui.painter().rect_filled(rect, button_radius(ui), palette.hover);
    }
    ui.painter().text(
        Pos2::new(rect.left() + 10.0 + indent, rect.center().y),
        Align2::LEFT_CENTER,
        util::trimmed_center(title, 72),
        FontId::monospace(10.8),
        palette.fg_muted,
    );
    if !hint.is_empty() {
        ui.painter().text(
            Pos2::new(rect.right() - 8.0, rect.center().y),
            Align2::RIGHT_CENTER,
            hint,
            FontId::monospace(9.8),
            palette.fg_faint,
        );
    }
    response
}

fn editor_id(doc_id: u64) -> Id {
    Id::new("kodemo-editor").with(doc_id)
}

fn editor_scroll_area(doc_id: u64) -> ScrollArea {
    ScrollArea::both()
        .id_salt(("kodemo-editor-scroll", doc_id))
        .auto_shrink([false, false])
        .drag_to_scroll(false)
}

fn completion_scroll_area(height: f32) -> ScrollArea {
    ScrollArea::vertical()
        .id_salt("kodemo-completion-list")
        .max_height(height)
        .auto_shrink([false, true])
}

fn menu_item(
    ui: &mut Ui,
    label: &str,
    shortcut: &str,
    command: Command,
    out: &mut Option<Command>,
) {
    let button = egui::Button::new(label)
        .shortcut_text(shortcut)
        .min_size(Vec2::new(220.0, 0.0))
        .frame(false);
    if ui.add(button).clicked() {
        if matches!(command, Command::ToggleSidebar) {
            crate::sound::slide();
        } else {
            crate::sound::click();
        }
        *out = Some(command);
        ui.close_menu();
    }
}

fn menu_toggle(
    ui: &mut Ui,
    label: &str,
    checked: bool,
    shortcut: &str,
    command: Command,
    out: &mut Option<Command>,
) {
    let text = format!("{} {}", if checked { "●" } else { "○" }, label);
    menu_item(ui, &text, shortcut, command, out);
}

/// Width in points of a label at the given font size. Buttons use it so their
/// box follows the number of letters instead of a fixed size, which keeps a
/// longer translation from clipping and a short one from looking padded.
fn label_width(ui: &Ui, label: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(size), Color32::WHITE)
        .size()
        .x
}

fn title_run_width(ui: &Ui, label: &str) -> f32 {
    // Play icon plus its gap on the left, the measured label, and the same
    // padding on the right. No fixed box, so "Run" and "Executar" each get
    // the width their letters need.
    (26.0 + label_width(ui, label, 11.5) + 12.0).max(50.0)
}

fn title_run_button(
    ui: &mut Ui,
    palette: &ThemePalette,
    label: &str,
    tooltip: &str,
) -> egui::Response {
    let width = title_run_width(ui, label);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::click());
    if response.clicked() {
        crate::sound::click();
    }
    let fill = if response.is_pointer_button_down_on() {
        theme::alpha(palette.accent, 255)
    } else if response.hovered() {
        palette.accent
    } else {
        theme::alpha(palette.accent, 220)
    };
    ui.painter().rect_filled(rect, button_radius(ui), fill);
    icons::draw(
        ui.painter(),
        egui::Rect::from_center_size(
            Pos2::new(rect.left() + 15.0, rect.center().y),
            Vec2::splat(13.0),
        ),
        Icon::Play,
        palette.accent_fg,
        1.2,
    );
    ui.painter().text(
        Pos2::new(rect.left() + 26.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(11.5),
        palette.accent_fg,
    );
    response.on_hover_text(tooltip)
}

#[derive(Clone, Copy)]
enum WindowControl {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Hand-drawn window controls keep the title bar sharp at every DPI and let
/// the close button use a modern red hover state instead of a text glyph.
fn window_control_button(
    ui: &mut Ui,
    kind: WindowControl,
    palette: &ThemePalette,
    tooltip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(34.0, 26.0), Sense::click());
    if response.clicked() {
        crate::sound::click();
    }
    let close = matches!(kind, WindowControl::Close);
    let fill = if close && response.hovered() {
        theme::alpha(Color32::from_rgb(220, 38, 38), 220)
    } else if response.is_pointer_button_down_on() {
        palette.panel_alt
    } else if response.hovered() {
        palette.hover
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        ui.painter()
            .rect_filled(rect.shrink2(Vec2::new(1.0, 2.0)), button_radius(ui), fill);
    }
    let color = if close && response.hovered() {
        Color32::WHITE
    } else {
        palette.fg_muted
    };
    let center = rect.center();
    let stroke = Stroke::new(1.35_f32, color);
    match kind {
        WindowControl::Close => {
            let arm = 4.5;
            ui.painter().line_segment(
                [center + Vec2::new(-arm, -arm), center + Vec2::new(arm, arm)],
                stroke,
            );
            ui.painter().line_segment(
                [center + Vec2::new(arm, -arm), center + Vec2::new(-arm, arm)],
                stroke,
            );
        }
        WindowControl::Minimize => {
            ui.painter().line_segment(
                [center + Vec2::new(-5.0, 3.0), center + Vec2::new(5.0, 3.0)],
                stroke,
            );
        }
        WindowControl::Maximize => {
            let box_rect = egui::Rect::from_center_size(center, Vec2::new(10.0, 9.0));
            ui.painter().rect_stroke(box_rect, 1.5, stroke, StrokeKind::Inside);
        }
        WindowControl::Restore => {
            let back = egui::Rect::from_min_size(
                center + Vec2::new(-3.5, -4.5),
                Vec2::new(9.0, 8.0),
            );
            let front = egui::Rect::from_min_size(
                center + Vec2::new(-5.5, -2.5),
                Vec2::new(9.0, 8.0),
            );
            ui.painter().rect_stroke(back, 1.5, stroke, StrokeKind::Inside);
            ui.painter().rect_filled(front, 1.5, palette.titlebar);
            ui.painter().rect_stroke(front, 1.5, stroke, StrokeKind::Inside);
        }
    }
    response.on_hover_text(tooltip)
}

fn title_icon_button(
    ui: &mut Ui,
    icon: Icon,
    active: bool,
    palette: &ThemePalette,
    tooltip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(28.0, 26.0), Sense::click());
    let radius = button_radius(ui);
    if active {
        ui.painter().rect_filled(rect, radius, theme::alpha(palette.accent, 34));
    } else if response.hovered() {
        ui.painter().rect_filled(rect, radius, palette.hover);
    }
    icons::draw(
        ui.painter(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(15.0)),
        icon,
        if active { palette.fg } else { palette.fg_muted },
        1.2,
    );
    response.on_hover_text(tooltip)
}

/// Battery-shaped toggle for Energy Saver. Drawn by hand so the glyph is
/// guaranteed to exist regardless of the icon font version.
fn energy_saver_button(ui: &mut Ui, active: bool, palette: &ThemePalette, tooltip: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(28.0, 26.0), Sense::click());
    let radius = button_radius(ui);
    if active {
        ui.painter()
            .rect_filled(rect, radius, theme::alpha(palette.accent, 46));
    } else if response.hovered() {
        ui.painter().rect_filled(rect, radius, palette.hover);
    }
    let color = if active { palette.accent } else { palette.fg_muted };
    let body = egui::Rect::from_center_size(rect.center() - Vec2::new(2.0, 0.0), Vec2::new(15.0, 9.0));
    let painter = ui.painter();
    painter.rect_stroke(
        body,
        2.0,
        Stroke::new(1.3_f32, color),
        StrokeKind::Inside,
    );
    let nub = egui::Rect::from_min_size(
        Pos2::new(body.right() + 1.0, body.center().y - 2.5),
        Vec2::new(2.2, 5.0),
    );
    painter.rect_filled(nub, 1.0, color);
    if active {
        let fill = body.shrink(2.3);
        painter.rect_filled(fill, 1.0, color);
    }
    response.on_hover_text(tooltip)
}

/// The Kodemo mark, uploaded from the 1024 px source with its own pixels: the
/// GPU mipmaps handle every display size, so the icon keeps its original
/// resolution and colours instead of a baked-in downscale.
fn load_logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let image = image::load_from_memory(include_bytes!("../assets/kodemo-icon.png")).ok()?;
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Some(ctx.load_texture(
        "kodemo-icon",
        color,
        egui::TextureOptions {
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..Default::default()
        },
    ))
}

fn load_banner(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let image = image::load_from_memory(include_bytes!("../assets/banner.png")).ok()?;
    // Keep the banner at its native 2400 px. The About hero is drawn up to
    // ~1120 pt wide (and twice that on HiDPI), so any downscale baked in here
    // would show as softness. 4096 is the texture-size floor on the modest
    // Intel parts this app targets, well above the source resolution.
    let max_side = 4096.0;
    let width = image.width() as f32;
    let height = image.height() as f32;
    let scale = (max_side / width).min(max_side / height).min(1.0);
    let image = if scale < 1.0 {
        image.resize(
            (width * scale).round() as u32,
            (height * scale).round() as u32,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        image
    };
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Some(ctx.load_texture(
        "kodemo-banner",
        color,
        egui::TextureOptions {
            // Trilinear downsampling keeps the line art clean at every card
            // width and DPI instead of shimmering when the window resizes.
            magnification: egui::TextureFilter::Linear,
            minification: egui::TextureFilter::Linear,
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..Default::default()
        },
    ))
}

/// Closing brackets, quotes and HTML tags typed by the user.
const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
    "source", "track", "wbr",
];

/// Pair a single character the user just typed with its closing character.
///
/// `previous` is the document from before this frame and `cursor` is the
/// caret after the insertion. Returns the caret position to apply when a
/// pairing (or skipping over an existing closer) happened.
fn auto_close_edit(
    text: &mut String,
    previous: &str,
    cursor: usize,
    language: Language,
) -> Option<usize> {
    if cursor == 0 || text.chars().count() != previous.chars().count() + 1 {
        return None;
    }
    let inserted_byte = util::char_to_byte(text, cursor - 1);
    let inserted = text[inserted_byte..].chars().next()?;
    let after_byte = util::char_to_byte(text, cursor);
    let previous_split = util::char_to_byte(previous, cursor - 1);
    // Only act on exactly one inserted character at the caret.
    if text[..inserted_byte] != previous[..previous_split]
        || text[after_byte..] != previous[previous_split..]
    {
        return None;
    }
    let next_char = text[after_byte..].chars().next();
    let prev_char = text[..inserted_byte].chars().next_back();
    match inserted {
        '(' | '[' | '{' => {
            let closer = match inserted {
                '(' => ')',
                '[' => ']',
                _ => '}',
            };
            // Don't double a closer that is already there, and don't wrap a
            // word the user is typing in the middle of.
            if next_char == Some(closer)
                || next_char.is_some_and(|c| c.is_alphanumeric())
            {
                return None;
            }
            text.insert(after_byte, closer);
            Some(cursor)
        }
        ')' | ']' | '}' => {
            // Typing the closer that is already there just steps over it.
            if next_char == Some(inserted) {
                text.replace_range(inserted_byte..after_byte, "");
                Some(cursor - 1)
            } else {
                None
            }
        }
        '"' | '\'' | '`' => {
            if next_char == Some(inserted) {
                text.replace_range(inserted_byte..after_byte, "");
                return Some(cursor - 1);
            }
            // Don't turn an apostrophe in prose into a pair, and don't wrap a
            // quote around the middle of a word.
            if next_char.is_some_and(|c| c.is_alphanumeric()) {
                return None;
            }
            if inserted == '\'' && prev_char.is_some_and(|c| c.is_alphanumeric()) {
                return None;
            }
            text.insert(after_byte, inserted);
            Some(cursor)
        }
        '>' if language == Language::Html => {
            if next_char == Some('<') {
                return None;
            }
            let before = &text[..inserted_byte];
            let line = before.rsplit('\n').next().unwrap_or_default();
            let open = line.rfind('<')?;
            let tag_text = &line[open + 1..];
            if tag_text.starts_with('/') || tag_text.starts_with('!') || tag_text.starts_with('?') {
                return None;
            }
            let name_end = tag_text
                .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .unwrap_or(tag_text.len());
            let name = &tag_text[..name_end];
            if name.is_empty()
                || !name.chars().next()?.is_ascii_alphabetic()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == ':' || c == '_')
            {
                return None;
            }
            if VOID_TAGS.iter().any(|tag| tag.eq_ignore_ascii_case(name)) {
                return None;
            }
            let close = format!("</{name}>");
            if text[after_byte..].starts_with(&close) {
                return None;
            }
            text.insert_str(after_byte, &close);
            Some(cursor)
        }
        _ => None,
    }
}

fn sanitize_chat_text(raw: &str) -> String {
    let mut text = raw.replace("\r\n", "\n");
    for marker in [
        "<|fim_prefix|>",
        "<|fim_suffix|>",
        "<|fim_middle|>",
        "<|endoftext|>",
        "<|file_sep|>",
    ] {
        if let Some(index) = text.find(marker) {
            text.truncate(index);
        }
    }
    if let Some(index) = text.rfind("Assistant:") {
        text = text[index + "Assistant:".len()..].to_owned();
    }
    text.trim().to_owned()
}

fn ghost_reveal(text: &str, elapsed: Duration) -> String {
    if text.is_empty() {
        return String::new();
    }
    // A short pause avoids showing half a token while the caret is still
    // settling, then words appear at a comfortable reading speed.
    if elapsed < Duration::from_millis(55) {
        return String::new();
    }
    let tokens: Vec<&str> = text.split_inclusive([' ', '\n', '\t']).collect();
    let wanted = (((elapsed.as_millis().saturating_sub(55)) as f32) * 0.045) as usize + 1;
    tokens.into_iter().take(wanted.max(1)).collect()
}

fn editor_media_path(
    text: &str,
    cursor: usize,
    workspace: Option<&Path>,
    document: Option<&Path>,
) -> Option<PathBuf> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let cursor = cursor.min(chars.len().saturating_sub(1));
    let is_path = |ch: char| {
        ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/' | '\\' | '~')
    };
    if !is_path(chars[cursor]) {
        return None;
    }
    let mut start = cursor;
    while start > 0 && is_path(chars[start - 1]) {
        start -= 1;
    }
    let mut end = cursor + 1;
    while end < chars.len() && is_path(chars[end]) {
        end += 1;
    }
    let token: String = chars[start..end].iter().collect();
    let token = token.trim_matches(['"', '\'', '`', '(', ')', '<', '>', '=']);
    if token.is_empty() || !token.contains('.') {
        return None;
    }
    let candidate = PathBuf::from(token);
    let candidates = if candidate.is_absolute() {
        vec![candidate]
    } else {
        let mut paths = Vec::new();
        if let Some(root) = workspace {
            paths.push(root.join(&candidate));
        }
        if let Some(parent) = document.and_then(Path::parent) {
            paths.push(parent.join(&candidate));
        }
        paths
    };
    candidates
        .into_iter()
        .find(|path| path.is_file() && crate::preview::kind_for(path).is_some())
}

fn named_color(name: &str) -> Option<Color32> {
    Some(match name.to_ascii_lowercase().as_str() {
        "black" => Color32::BLACK,
        "white" => Color32::WHITE,
        "red" => Color32::from_rgb(220, 60, 60),
        "green" => Color32::from_rgb(50, 180, 90),
        "blue" => Color32::from_rgb(55, 120, 230),
        "yellow" => Color32::from_rgb(230, 210, 70),
        "orange" => Color32::from_rgb(235, 140, 50),
        "purple" => Color32::from_rgb(150, 80, 210),
        "pink" => Color32::from_rgb(235, 120, 180),
        "gray" | "grey" => Color32::from_rgb(130, 130, 130),
        "cyan" | "aqua" => Color32::from_rgb(70, 200, 210),
        "magenta" => Color32::from_rgb(220, 70, 200),
        "teal" => Color32::from_rgb(40, 160, 150),
        "navy" => Color32::from_rgb(30, 50, 120),
        "lime" => Color32::from_rgb(140, 220, 50),
        "maroon" => Color32::from_rgb(130, 35, 45),
        "olive" => Color32::from_rgb(130, 130, 40),
        "silver" => Color32::from_rgb(190, 190, 190),
        _ => return None,
    })
}

/// Find the color token under the caret. Supports #RGB/#RRGGBB/#RRGGBBAA,
/// rgb(r, g, b), and common CSS color names.
fn find_color_token(text: &str, cursor: usize) -> Option<(usize, usize, Color32)> {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());

    // Hexadecimal: walk back to a nearby '#' and forward over hex digits.
    let mut hash = None;
    let mut index = cursor;
    while index > 0 && cursor - index < 10 {
        index -= 1;
        if chars[index] == '#' {
            hash = Some(index);
            break;
        }
        if !chars[index].is_ascii_hexdigit() && chars[index] != '#' {
            break;
        }
    }
    if let Some(start) = hash {
        let mut end = start + 1;
        while end < chars.len() && chars[end].is_ascii_hexdigit() && end - start <= 9 {
            end += 1;
        }
        let digits: String = chars[start + 1..end].iter().collect();
        if let Some(color) = hex_color(&digits) {
            return Some((start, end, color));
        }
    }

    // rgb(r, g, b), with or without spaces.
    let lower: String = chars.iter().collect::<String>().to_ascii_lowercase();
    let window_start = cursor.saturating_sub(40);
    if lower.is_ascii() && chars.len() == lower.len() {
        if let Some(offset) = lower[window_start..cursor.min(lower.len())].rfind("rgb(") {
        let start = window_start + offset;
        let close = lower[start..].find(')').map(|i| start + i + 1)?;
        if close >= cursor {
            let body: String = chars[start + 4..close - 1].iter().collect();
            let values: Vec<u8> = body
                .split(',')
                .map(|part| part.trim().parse::<f32>().unwrap_or(0.0).clamp(0.0, 255.0) as u8)
                .collect();
            if values.len() == 3 {
                return Some((
                    start,
                    close,
                    Color32::from_rgb(values[0], values[1], values[2]),
                ));
            }
        }
        }
    }

    // Color names: the word touching the caret.
    let mut start = cursor;
    while start > 0 && chars[start - 1].is_alphanumeric() {
        start -= 1;
    }
    let mut end = cursor;
    while end < chars.len() && chars[end].is_alphanumeric() {
        end += 1;
    }
    if end > start {
        let word: String = chars[start..end].iter().collect();
        if let Some(color) = named_color(&word) {
            return Some((start, end, color));
        }
    }
    None
}

fn hex_color(digits: &str) -> Option<Color32> {
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match digits.len() {
        3 | 4 => {
            let value = u32::from_str_radix(&digits[..3], 16).ok()?;
            Some(Color32::from_rgb(
                ((value >> 8) & 0xF) as u8 * 17,
                ((value >> 4) & 0xF) as u8 * 17,
                (value & 0xF) as u8 * 17,
            ))
        }
        6 | 8 => {
            let value = u32::from_str_radix(&digits[..6], 16).ok()?;
            Some(Color32::from_rgb(
                ((value >> 16) & 0xFF) as u8,
                ((value >> 8) & 0xFF) as u8,
                (value & 0xFF) as u8,
            ))
        }
        _ => None,
    }
}

fn line_start_char(text: &str, line_index: usize) -> usize {
    let mut line = 0;
    for (char_index, ch) in text.chars().enumerate() {
        if line == line_index {
            return char_index;
        }
        if ch == '\n' {
            line += 1;
        }
    }
    text.chars().count()
}

fn file_url(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::from("file://");
    for byte in raw.as_bytes() {
        let ch = *byte as char;
        if *byte == b'/' || ch.is_ascii_alphanumeric() || "-._~".contains(ch) {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn encode_path(path: &Path) -> String {
    let mut out = String::new();
    for component in path.components() {
        let text = component.as_os_str().to_string_lossy();
        if !out.is_empty() {
            out.push('/');
        }
        for byte in text.as_bytes() {
            let ch = *byte as char;
            if ch.is_ascii_alphanumeric() || "-._~".contains(ch) {
                out.push(ch);
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod auto_close_tests {
    use super::{auto_close_edit, file_url};
    use crate::syntax::Language;

    #[test]
    fn completion_menu_keeps_ai_available_without_interrupting_word_selection() {
        use super::{CompletionKey, CompletionState};
        use eframe::egui::{self, Event, Key, Modifiers};

        let ctx = egui::Context::default();
        let mut completion = CompletionState {
            open: true,
            doc_id: 7,
            text_hash: 42,
            items: vec![
                crate::assist::CompletionItem {
                    text: "first".to_owned(), label: None, detail: "word", keyword: false,
                },
                crate::assist::CompletionItem {
                    text: "second".to_owned(), label: None, detail: "word", keyword: false,
                },
            ],
            ..Default::default()
        };
        let suggestion = crate::ai::Suggestion { text: "generated".to_owned(), start: 3 };
        assert!(completion.matching_ghost(Some(&suggestion), 7, 3).is_some());
        assert!(completion.matching_ghost(Some(&suggestion), 8, 3).is_none());
        assert!(completion.matching_ghost(Some(&suggestion), 7, 4).is_none());
        let key = |key| Event::Key {
            key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE,
        };
        let mut result = CompletionKey::None;
        let _ = ctx.run(egui::RawInput { events: vec![key(Key::ArrowDown)], ..Default::default() }, |ctx| {
            result = completion.handle_keys(ctx, 3, true);
        });
        assert_eq!(result, CompletionKey::Handled);
        assert_eq!(completion.selected, 1);
        assert!(completion.open);
        let _ = ctx.run(egui::RawInput { events: vec![key(Key::Tab)], ..Default::default() }, |ctx| {
            result = completion.handle_keys(ctx, 3, true);
        });
        assert_eq!(result, CompletionKey::Accept(1));
        let _ = ctx.run(egui::RawInput { events: vec![key(Key::ArrowDown)], ..Default::default() }, |ctx| {
            result = completion.handle_keys(ctx, 3, true);
        });
        assert_eq!(completion.selected, 2);
        assert_eq!(completion.selection_action(2, true), CompletionKey::AcceptGhost);
        assert_eq!(completion.selection_action(2, false), CompletionKey::None);
        let _ = ctx.run(egui::RawInput { events: vec![key(Key::Tab)], ..Default::default() }, |ctx| {
            result = completion.handle_keys(ctx, 3, true);
        });
        assert_eq!(result, CompletionKey::AcceptGhost);
        let ctrl_enter = Event::Key {
            key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::CTRL,
        };
        let _ = ctx.run(egui::RawInput {
            events: vec![ctrl_enter.clone()], modifiers: Modifiers::CTRL, ..Default::default()
        }, |ctx| result = completion.handle_keys(ctx, 3, true));
        assert_eq!(result, CompletionKey::AcceptGhost);
        assert!(completion.open);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            result = completion.handle_keys(ctx, 3, false);
        });
        assert_eq!(result, CompletionKey::None);
        assert_eq!(completion.selected, 1);
        let _ = ctx.run(egui::RawInput { events: vec![key(Key::Escape)], ..Default::default() }, |ctx| {
            result = completion.handle_keys(ctx, 3, true);
        });
        assert_eq!(result, CompletionKey::Handled);
        assert!(!completion.open);
        assert!(completion.matching_ghost(Some(&suggestion), 7, 3).is_none());
        assert!(completion.is_suppressed(7, 42, 3));
        assert!(!completion.is_suppressed(7, 42, 4));
        completion.open = true;
        let mut enter_available = false;
        let _ = ctx.run(egui::RawInput {
            events: vec![ctrl_enter], modifiers: Modifiers::CTRL, ..Default::default()
        }, |ctx| {
            result = completion.handle_keys(ctx, 3, false);
            enter_available = ctx.input(|input| input.key_pressed(Key::Enter));
        });
        assert_eq!(result, CompletionKey::None);
        assert!(enter_available);
    }

    #[test]
    fn completion_popup_keeps_mouse_interaction_until_release() {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let completion = super::CompletionState {
            open: true,
            popup_rect: Some(egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(100.0, 100.0))),
            ..Default::default()
        };
        let pos = egui::pos2(30.0, 30.0);
        let event = |pos, pressed| Event::PointerButton {
            pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        };
        let mut interacting = false;
        let _ = ctx.run(egui::RawInput {
            events: vec![Event::PointerMoved(pos), event(pos, true)],
            ..Default::default()
        }, |ctx| interacting = completion.pointer_interacting(ctx));
        assert!(interacting);
        let _ = ctx.run(egui::RawInput { events: vec![event(pos, false)], ..Default::default() },
            |ctx| interacting = completion.pointer_interacting(ctx));
        assert!(interacting);
        let outside = egui::pos2(200.0, 200.0);
        let _ = ctx.run(egui::RawInput {
            events: vec![Event::PointerMoved(outside), event(outside, true)],
            ..Default::default()
        }, |ctx| interacting = completion.pointer_interacting(ctx));
        assert!(!interacting);
    }

    #[test]
    fn completion_item_can_be_clicked_without_losing_editor_focus() {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let editor = egui::Id::new("completion-test-editor");
        let mut completion = super::CompletionState { open: true, ..Default::default() };
        let mut text = "example".to_owned();
        let mut clicked = false;
        ctx.memory_mut(|memory| memory.request_focus(editor));
        let mut frame = |events: Vec<Event>| {
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))),
                events,
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let response = ui.add(egui::TextEdit::singleline(&mut text).id(editor));
                    if !completion.keep_editor_focus(ctx, editor, response.has_focus()) {
                        completion.close();
                    }
                });
                if completion.open {
                    let popup = egui::Area::new(egui::Id::new("completion-test-popup"))
                        .order(egui::Order::Foreground)
                        .fixed_pos(egui::pos2(20.0, 80.0))
                        .show(ctx, |ui| ui.button("completion"));
                    clicked |= popup.inner.clicked();
                    completion.popup_rect = Some(popup.response.rect);
                }
            });
        };
        frame(vec![]);
        frame(vec![]);
        let pos = egui::pos2(40.0, 90.0);
        let button = |pressed| Event::PointerButton {
            pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(pos), button(true)]);
        frame(vec![button(false)]);
        assert!(clicked);
        assert!(ctx.memory(|memory| memory.has_focus(editor)));
    }

    #[test]
    fn completion_list_scrolls_for_keyboard_and_wheel() {
        use eframe::egui::{self, Event, Key, Modifiers, MouseWheelUnit};
        let ctx = egui::Context::default();
        let mut completion = super::CompletionState {
            open: true,
            items: (0..12).map(|index| crate::assist::CompletionItem {
                text: format!("item{index}"), label: None, detail: "word", keyword: false,
            }).collect(),
            ..Default::default()
        };
        let mut frame = |events: Vec<Event>| {
            let mut result = None;
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 180.0))),
                events,
                ..Default::default()
            }, |ctx| {
                completion.handle_keys(ctx, 3, false);
                egui::CentralPanel::default().show(ctx, |ui| {
                    let scroll = super::completion_scroll_area(90.0).show(ui, |ui| {
                        for index in 0..completion.items.len() {
                            let response = ui.allocate_response(egui::vec2(200.0, 24.0), egui::Sense::click());
                            if index == completion.selected && completion.scroll_to_selected {
                                response.scroll_to_me(None);
                            }
                        }
                    });
                    completion.scroll_to_selected = false;
                    result = Some((scroll.inner_rect, scroll.state.offset.y));
                });
            });
            result.unwrap()
        };
        let (rect, _) = frame(vec![]);
        let key = Event::Key {
            key: Key::ArrowDown, physical_key: None, pressed: true, repeat: false,
            modifiers: Modifiers::NONE,
        };
        for _ in 0..9 {
            frame(vec![key.clone()]);
        }
        let (_, after_key) = frame(vec![]);
        assert!(after_key > 0.0, "keyboard selection should scroll into view");
        frame(vec![Event::PointerMoved(rect.center())]);
        let (_, after_wheel) = frame(vec![Event::MouseWheel {
            unit: MouseWheelUnit::Point, delta: egui::vec2(0.0, 80.0), modifiers: Modifiers::NONE,
        }]);
        assert!(after_wheel < after_key, "mouse wheel should scroll the list");
    }

    #[test]
    fn editor_mouse_drag_does_not_scroll_but_wheel_does() {
        use eframe::egui::{self, Event, Modifiers, MouseWheelUnit, PointerButton};

        let ctx = egui::Context::default();
        let frame = |events: Vec<Event>| {
            let mut result = None;
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 180.0),
                )),
                events,
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let scroll = super::editor_scroll_area(42).show(ui, |ui| {
                        ui.set_min_size(egui::vec2(500.0, 1500.0));
                    });
                    result = Some((scroll.inner_rect, scroll.state.offset));
                });
            });
            result.unwrap()
        };
        let (rect, _) = frame(vec![]);
        frame(vec![]);
        let start = egui::pos2(rect.left() + 40.0, rect.bottom() - 20.0);
        let end = start - egui::vec2(0.0, 80.0);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(start), button(start, true)]);
        let (_, offset) = frame(vec![Event::PointerMoved(end)]);
        frame(vec![button(end, false)]);
        assert_eq!(offset, egui::Vec2::ZERO);
        let (_, offset) = frame(vec![Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -80.0),
            modifiers: Modifiers::NONE,
        }]);
        assert!(offset.y > 0.0, "the mouse wheel should still scroll");
    }

    #[test]
    fn editor_mouse_drag_selects_text_without_hover_caret() {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let palette = crate::theme::builtin("Kodemo Dark").unwrap();
        crate::theme::install_fonts(&ctx, 13.0, 13.0);
        crate::theme::apply_style(&ctx, &crate::settings::Settings::default(), &palette);
        let mut text = format!("abcdefghijklmno\n/* header\n * details\n */\n{}", "line\n".repeat(80));
        let mut cache: Option<std::sync::Arc<egui::Galley>> = None;
        let mut frame = |events: Vec<Event>| {
            let mut result = None;
            let full = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 180.0))),
                events,
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    super::editor_scroll_area(1)
                        .show(ui, |ui| {
                        ui.add_space(8.0);
                        ui.horizontal_top(|ui| {
                            ui.add_space(35.0);
                            let font = crate::theme::editor_font(13.0);
                            let mut layouter = |ui: &egui::Ui, text: &str, _: f32| {
                                if let Some(galley) = &cache {
                                    return galley.clone();
                                }
                                let job = crate::syntax::highlight(
                                    text, Language::Rust, font.clone(), f32::INFINITY, &palette,
                                );
                                let galley = ui.fonts(|fonts| fonts.layout_job(job));
                                cache = Some(galley.clone());
                                galley
                            };
                            let output = egui::TextEdit::multiline(&mut text)
                                .id(super::editor_id(1))
                                .font(font.clone())
                                .desired_width(400.0)
                                .desired_rows(28)
                                .frame(false)
                                .margin(egui::Margin::ZERO)
                                .lock_focus(true)
                                .layouter(&mut layouter)
                                .show(ui);
                            let point = |index| {
                                let cursor = output.galley.from_ccursor(egui::text::CCursor::new(index));
                                output.galley.pos_from_cursor(&cursor).center() + output.galley_pos.to_vec2()
                            };
                            result = Some((point(2), point(10), output.cursor_range.map(|range| {
                                let range = range.as_ccursor_range();
                                (range.primary.index, range.secondary.index)
                            })));
                        });
                    });
                });
            });
            (result.unwrap(), full.shapes)
        };
        let ((start, end, _), _) = frame(vec![]);
        let (_, hover_shapes) = frame(vec![Event::PointerMoved(end)]);
        assert!(!hover_shapes.iter().any(|shape| matches!(
            &shape.shape, egui::Shape::LineSegment { stroke, .. } if stroke.color == palette.accent
        )), "moving over unfocused text should not paint a cursor");
        let button = |pos, pressed| Event::PointerButton {
            pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(start), button(start, true)]);
        frame(vec![Event::PointerMoved(end)]);
        let ((_, _, range), shapes) = frame(vec![button(end, false)]);
        let (primary, secondary) = range.unwrap();
        assert_eq!((primary.min(secondary), primary.max(secondary)), (2, 10));
        assert!(shapes.iter().any(|shape| match &shape.shape {
            egui::Shape::Text(text) => text.galley.rows.iter().any(|row| {
                row.visuals.mesh.vertices.iter().any(|vertex| vertex.color == palette.selection)
            }),
            _ => false,
        }), "selected text should be visibly highlighted");
        let ((_, _, after_hover), _) = frame(vec![Event::PointerMoved(start)]);
        assert_eq!(after_hover, Some((primary, secondary)));
    }

    #[test]
    fn deletion_roots_do_not_repeat_nested_items() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("kodemo-delete-plan-{}-{unique}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let dir = root.join("folder");
        std::fs::create_dir(&dir).unwrap();
        let child = dir.join("child.rs");
        let other = root.join("other.rs");
        assert_eq!(super::deletion_roots(vec![child, other.clone(), dir.clone(), dir.clone()]), vec![dir, other]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn confirmed_batch_reports_failures_and_removes_successful_items() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("kodemo-delete-{}-{unique}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("file.rs");
        let dir = root.join("folder");
        let missing = root.join("missing");
        std::fs::write(&file, "test").unwrap();
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("nested.rs"), "test").unwrap();
        let (deleted, errors) = super::delete_confirmed_paths(&[file.clone(), missing.clone(), dir.clone()]);
        assert_eq!(deleted, vec![file.clone(), dir.clone()]);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains(&missing.display().to_string()));
        assert!(!file.exists() && !dir.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn deleting_a_directory_symlink_preserves_its_target() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("kodemo-symlink-{}-{unique}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let target = root.join("target");
        let link = root.join("link");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep.rs"), "test").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let (deleted, errors) = super::delete_confirmed_paths(&[link.clone()]);
        assert_eq!(deleted, vec![link.clone()]);
        assert!(errors.is_empty());
        assert!(!link.exists());
        assert!(target.join("keep.rs").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn file_urls_keep_slashes_and_escape_spaces() {
        assert_eq!(
            file_url(std::path::Path::new("/tmp/my site/index.html")),
            "file:///tmp/my%20site/index.html"
        );
    }

    #[test]
    fn pairs_brackets_and_quotes() {
        let mut text = "(".to_owned();
        assert_eq!(auto_close_edit(&mut text, "", 1, Language::Rust), Some(1));
        assert_eq!(text, "()");
        let mut text = "\"".to_owned();
        assert_eq!(auto_close_edit(&mut text, "", 1, Language::Rust), Some(1));
        assert_eq!(text, "\"\"");
    }

    #[test]
    fn steps_over_an_existing_closer() {
        let mut text = "())".to_owned();
        assert_eq!(auto_close_edit(&mut text, "()", 2, Language::Rust), Some(1));
        assert_eq!(text, "()");
    }

    #[test]
    fn closes_html_tags() {
        let mut text = "<div>".to_owned();
        assert_eq!(auto_close_edit(&mut text, "<div", 5, Language::Html), Some(5));
        assert_eq!(text, "<div></div>");
        let mut text = "<br>".to_owned();
        assert_eq!(auto_close_edit(&mut text, "<br", 4, Language::Html), None);
    }

    #[test]
    fn ignores_paste_and_apostrophes_in_prose() {
        let mut text = "don't".to_owned();
        assert_eq!(auto_close_edit(&mut text, "dont", 4, Language::Plain), None);
        assert_eq!(text, "don't");
        let mut text = "ab".to_owned();
        assert_eq!(auto_close_edit(&mut text, "", 2, Language::Rust), None);
    }

    #[test]
    fn detects_hex_rgb_and_named_colors() {
        let text = "color: #ff8800;";
        let (start, end, color) = super::find_color_token(text, 13).unwrap();
        assert_eq!(&text[start..end], "#ff8800");
        assert_eq!((color.r(), color.g(), color.b()), (255, 136, 0));
        let text = "fill: rgb(10, 20, 30)";
        assert!(super::find_color_token(text, 16).is_some());
        let text = "background: teal";
        assert!(super::find_color_token(text, 15).is_some());
    }

    #[test]
    fn compares_versions() {
        assert!(super::version_is_newer("0.2.0", "0.1.0"));
        assert!(!super::version_is_newer("0.1.0", "0.1.0"));
        assert!(!super::version_is_newer("0.0.9", "0.1.0"));
    }
}

fn search_workspace(root: &Path, query: &str, case_sensitive: bool, whole_word: bool) -> Vec<SearchHit> {
    let needle = if case_sensitive {
        query.to_owned()
    } else {
        query.to_lowercase()
    };
    let mut hits = Vec::new();
    for file in fs_util::walk_files(root, 6000) {
        let Ok(text) = fs_util::read_text_file(&file) else {
            continue;
        };
        if text.len() > 2 * 1024 * 1024 {
            continue;
        }
        for (line_index, line) in text.lines().enumerate() {
            let haystack = if case_sensitive {
                line.to_owned()
            } else {
                line.to_lowercase()
            };
            let mut start = 0;
            while let Some(found) = haystack[start..].find(&needle) {
                let column = start + found;
                if whole_word {
                    let before_ok = column == 0
                        || !haystack[..column]
                            .chars()
                            .next_back()
                            .map(|c| c.is_alphanumeric() || c == '_')
                            .unwrap_or(false);
                    let after = column + needle.len();
                    let after_ok = after >= haystack.len()
                        || !haystack[after..]
                            .chars()
                            .next()
                            .map(|c| c.is_alphanumeric() || c == '_')
                            .unwrap_or(false);
                    if !before_ok || !after_ok {
                        start = column + needle.len().max(1);
                        if start >= haystack.len() {
                            break;
                        }
                        continue;
                    }
                }
                hits.push(SearchHit {
                    path: file.clone(),
                    line: line_index + 1,
                    column: line[..column.min(line.len())].chars().count() + 1,
                    text: line.trim().chars().take(180).collect(),
                });
                if hits.len() >= 240 {
                    return hits;
                }
                start = column + needle.len().max(1);
                if start >= haystack.len() {
                    break;
                }
            }
        }
    }
    hits
}
