use crate::theme::ThemePalette;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lang {
    #[serde(rename = "En", alias = "en", alias = "EN", alias = "English")]
    En,
    #[serde(rename = "Pt", alias = "pt", alias = "pt-BR", alias = "PtBr")]
    Pt,
    #[serde(rename = "Es", alias = "es", alias = "es-ES", alias = "Español")]
    Es,
}

impl Default for Lang {
    fn default() -> Self {
        let locale = std::env::var("LANG")
            .or_else(|_| std::env::var("LC_ALL"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        if locale.starts_with("pt") {
            Self::Pt
        } else if locale.starts_with("es") {
            Self::Es
        } else {
            Self::En
        }
    }
}

impl Lang {
    pub fn is_pt(self) -> bool {
        matches!(self, Self::Pt)
    }

    pub fn is_es(self) -> bool {
        matches!(self, Self::Es)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Pt => "Português (Brasil)",
            Self::Es => "Español",
        }
    }
}

fn default_theme() -> String {
    "Kodemo Dark".to_owned()
}

fn default_endpoint() -> String {
    "http://127.0.0.1:8090/completion".to_owned()
}

fn default_model() -> String {
    "qwen2.5-coder-0.5b-q4_0.gguf".to_owned()
}

/// What the Energy Saver button changed, so it can be restored when the mode
/// is switched off again.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnergyBackup {
    pub animations: bool,
    pub ghost: bool,
    pub theme: String,
}

/// Theme and animation choices saved while Accessibility mode was on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessibilityBackup {
    pub animations: bool,
    pub theme: String,
}

/// Extra text size applied while Accessibility mode is on.
pub const ACCESSIBILITY_TEXT_SCALE: f32 = 1.3;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    /// Set by the first-run wizard. Kept separate from `welcome_shown` so a
    /// user can reopen the wizard from Settings without replaying Welcome.
    pub setup_complete: bool,
    pub theme: String,
    pub dark_mode: bool,
    pub font_size: f32,
    /// Editor-only zoom. Kept separate from `font_size` so Ctrl+= does not
    /// resize the whole application chrome.
    pub editor_font_size: f32,
    /// UI chrome font. Kept separate from the editor font so each can be
    /// chosen independently.
    pub font_family: String,
    /// Font family used inside the code editor and terminal.
    pub editor_font_family: String,
    pub tab_size: usize,
    pub line_numbers: bool,
    pub animations: bool,
    pub auto_complete: bool,
    pub auto_close: bool,
    pub completion_min_chars: usize,
    pub vsync: bool,
    pub unlimited_fps: bool,
    pub last_workspace: Option<String>,
    /// The bundled Welcome project is shown exactly once, after install.
    pub welcome_shown: bool,
    pub recent_files: Vec<String>,
    pub recent_folders: Vec<String>,
    pub preview_port: u16,
    pub show_hidden: bool,
    pub lang: Lang,
    pub ghost: bool,
    pub fullscreen: bool,
    pub maximized: bool,
    pub sidebar_width: f32,
    /// The AI assistant holds wider content (model pickers, chat bubbles), so
    /// it remembers its own width instead of shrinking the explorer sidebar.
    pub ai_sidebar_width: f32,
    pub ai_enabled: bool,
    pub ai_endpoint: String,
    pub ai_model: String,
    pub ai_server_path: String,
    /// Coder Base model used exclusively for ghost completions.
    pub ai_model_path: String,
    /// Coder Instruct model used exclusively by the chat sidebar.
    pub chat_model_path: String,
    /// Preferred download when no model is installed: `q4_k_m` (better) or
    /// `q4_0` (smaller and faster on very old CPUs).
    pub ai_model_quant: String,
    /// Optional Qwen Instruct model for the chat sidebar.
    pub instruct_chat: bool,
    pub ai_auto_start: bool,
    pub ai_max_tokens: usize,
    /// Soft process-wide limits, similar to a game launcher's resource mode.
    /// The AI server uses the CPU budget for its worker threads and the RAM
    /// budget to size its context / avoid swapping.
    pub cpu_limit_percent: u8,
    pub ram_limit_mb: u32,
    pub completion_delay_ms: u64,
    pub hover_previews: bool,
    pub hover_audio: bool,
    /// Button, dialog and result sounds. Turned off, Kodemo starts no player.
    pub ui_sounds: bool,
    pub terminal_height: f32,
    pub word_wrap: bool,
    pub minimap: bool,
    pub auto_save: bool,
    pub preview_auto_start: bool,
    pub preview_live_reload: bool,
    /// Optional PHP development server with SQLite support and Adminer.
    pub php_server: bool,
    pub php_port: u16,
    pub software_rendering: bool,
    pub energy_saver: bool,
    /// Hides the side panels, status bar and tabs; they slide back when the
    /// pointer touches the screen edge that owns them.
    pub focus_mode: bool,
    pub energy_backup: Option<EnergyBackup>,
    pub custom_theme: Option<ThemePalette>,
    /// A TTF/OTF copied into Kodemo's config folder by the font importer.
    pub custom_font_path: Option<String>,
    /// High contrast colors, no animations and larger text.
    pub accessibility: bool,
    pub accessibility_backup: Option<AccessibilityBackup>,
    /// Draw Kodemo's own title bar and window controls instead of the native
    /// decorations. Disabling it immediately restores the system frame.
    pub custom_titlebar: bool,
    /// Corner radius used by panels, buttons, popups and dialogs.
    pub ui_roundness: u8,
    /// Strength of the drop shadows behind windows and popups, as a percentage.
    pub ui_shadow: u8,
    /// Opacity of the code editor background, as a percentage. Below 100 the
    /// wallpaper shows through.
    pub editor_opacity: u8,
    /// Blur of the wallpaper behind the code editor, in pixels (0 = sharp).
    pub editor_blur: u8,
    /// Opacity of the UI panels, as a percentage.
    pub ui_opacity: u8,
    /// Blur of the wallpaper behind the UI panels, in pixels (0 = sharp).
    pub ui_blur: u8,
    /// Editor wallpaper copied into Kodemo's config folder by the importer.
    pub editor_wallpaper: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 1,
            setup_complete: false,
            theme: default_theme(),
            dark_mode: true,
            font_size: 15.0,
            editor_font_size: 15.0,
            font_family: "Inter".to_owned(),
            editor_font_family: "System Mono".to_owned(),
            tab_size: 4,
            line_numbers: true,
            animations: true,
            auto_complete: true,
            auto_close: true,
            completion_min_chars: 2,
            vsync: true,
            unlimited_fps: false,
            last_workspace: None,
            welcome_shown: false,
            recent_files: Vec::new(),
            recent_folders: Vec::new(),
            preview_port: 8080,
            show_hidden: false,
            lang: Lang::default(),
            ghost: true,
            fullscreen: false,
            maximized: true,
            sidebar_width: 236.0,
            ai_sidebar_width: 330.0,
            ai_enabled: true,
            ai_endpoint: default_endpoint(),
            ai_model: default_model(),
            ai_server_path: String::new(),
            ai_model_path: String::new(),
            chat_model_path: String::new(),
            ai_model_quant: "q4_0".to_owned(),
            instruct_chat: false,
            ai_auto_start: true,
            ai_max_tokens: 48,
            cpu_limit_percent: 80,
            ram_limit_mb: 2048,
            completion_delay_ms: 320,
            hover_previews: true,
            hover_audio: true,
            ui_sounds: true,
            terminal_height: 176.0,
            word_wrap: true,
            minimap: true,
            auto_save: false,
            preview_auto_start: false,
            preview_live_reload: true,
            php_server: false,
            php_port: 8099,
            software_rendering: false,
            energy_saver: false,
            focus_mode: false,
            energy_backup: None,
            custom_theme: None,
            custom_font_path: None,
            accessibility: false,
            accessibility_backup: None,
            custom_titlebar: false,
            ui_roundness: 8,
            ui_shadow: 100,
            editor_opacity: 100,
            editor_blur: 0,
            ui_opacity: 100,
            ui_blur: 0,
            editor_wallpaper: None,
        }
    }
}

impl Settings {
    pub fn config_dir() -> PathBuf {
        if let Ok(dir) = std::env::var("KODEMO_CONFIG_DIR") {
            return PathBuf::from(dir);
        }
        let base = std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home_dir().join(".config"));
        base.join("kodemo")
    }

    pub fn path() -> PathBuf {
        Self::config_dir().join("settings.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        let mut settings = match fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<Self>(&raw) {
                Ok(settings) => settings,
                Err(err) => {
                    let _ = fs::copy(&path, path.with_extension("json.bak"));
                    eprintln!("Kodemo: invalid settings ({err}); restored defaults");
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        };
        settings.normalize();
        settings
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(dir).map_err(|e| format!("create config folder: {e}"))?;
        let raw = serde_json::to_string_pretty(self)
            .map_err(|e| format!("serialize settings: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, raw).map_err(|e| format!("write settings: {e}"))?;
        fs::rename(&tmp, &path).map_err(|e| format!("replace settings: {e}"))?;
        Ok(())
    }

    pub fn normalize(&mut self) {
        self.font_size = self.font_size.clamp(10.0, 30.0);
        self.editor_font_size = self.editor_font_size.clamp(10.0, 30.0);
        if !matches!(
            self.font_family.as_str(),
            "Inter" | "System Mono" | "Space Grotesk" | "Custom"
        ) {
            self.font_family = "Inter".to_owned();
        }
        if !matches!(
            self.editor_font_family.as_str(),
            "Inter" | "System Mono" | "Space Grotesk" | "Custom"
        ) {
            self.editor_font_family = "System Mono".to_owned();
        }
        self.tab_size = self.tab_size.clamp(1, 12);
        self.cpu_limit_percent = self.cpu_limit_percent.clamp(10, 100);
        self.ram_limit_mb = self.ram_limit_mb.clamp(512, 32768);
        self.completion_min_chars = self.completion_min_chars.clamp(1, 12);
        self.ai_max_tokens = self.ai_max_tokens.clamp(8, 256);
        if !matches!(self.ai_model_quant.as_str(), "q4_k_m" | "q4_0") {
            self.ai_model_quant = "q4_0".to_owned();
        }
        self.completion_delay_ms = self.completion_delay_ms.clamp(120, 5000);
        // 520 ms was the old default and felt sluggish on low-end CPUs.
        // Migrate it to the snappier default; explicit other values stay.
        if self.completion_delay_ms == 520 {
            self.completion_delay_ms = 320;
        }
        self.sidebar_width = self.sidebar_width.clamp(190.0, 520.0);
        self.ai_sidebar_width = self.ai_sidebar_width.clamp(240.0, 520.0);
        // Same limits as the panel's drag range, so a saved height always fits.
        self.terminal_height = self.terminal_height.clamp(150.0, 620.0);
        self.ui_roundness = self.ui_roundness.clamp(0, 16);
        self.ui_shadow = self.ui_shadow.min(200);
        self.editor_opacity = self.editor_opacity.clamp(30, 100);
        self.ui_opacity = self.ui_opacity.clamp(30, 100);
        self.editor_blur = self.editor_blur.min(crate::wallpaper::MAX_BLUR);
        self.ui_blur = self.ui_blur.min(crate::wallpaper::MAX_BLUR);
        if self
            .editor_wallpaper
            .as_deref()
            .is_some_and(|path| !Path::new(path).is_file())
        {
            self.editor_wallpaper = None;
        }
        self.preview_port = self.preview_port.clamp(1024, 65500);
        self.php_port = self.php_port.clamp(1024, 65500);
        if self.php_port == self.preview_port {
            self.php_port = self.preview_port.saturating_add(1).min(65500);
        }
        if self
            .custom_font_path
            .as_deref()
            .is_some_and(|path| !Path::new(path).is_file())
        {
            self.custom_font_path = None;
        }
        self.version = 1;
        if self.ai_model.trim().is_empty() {
            self.ai_model = default_model();
        }
        if !crate::theme::theme_names().contains(&self.theme.as_str()) {
            self.theme = "Custom".to_owned();
        }
    }

    /// UI text size in pixels, enlarged while Accessibility mode is on.
    pub fn ui_font_size(&self) -> f32 {
        if self.accessibility {
            (self.font_size * ACCESSIBILITY_TEXT_SCALE).min(30.0)
        } else {
            self.font_size
        }
    }

    /// Editor and terminal text size, enlarged while Accessibility mode is on.
    pub fn effective_editor_font_size(&self) -> f32 {
        if self.accessibility {
            (self.editor_font_size * ACCESSIBILITY_TEXT_SCALE).min(40.0)
        } else {
            self.editor_font_size
        }
    }

    /// Animations stay off while Accessibility mode is on.
    pub fn animations_enabled(&self) -> bool {
        self.animations && !self.accessibility
    }

    pub fn push_recent_file(&mut self, path: &Path) {
        let value = path.to_string_lossy().to_string();
        self.recent_files.retain(|p| p != &value);
        self.recent_files.insert(0, value);
        self.recent_files.truncate(16);
    }

    pub fn push_recent_folder(&mut self, path: &Path) {
        let value = path.to_string_lossy().to_string();
        self.recent_folders.retain(|p| p != &value);
        self.recent_folders.insert(0, value);
        self.recent_folders.truncate(12);
    }

    /// The code-only Coder Base model used for ghost completions. This ignores
    /// an explicitly selected Instruct model, so the editor never silently
    /// switches FIM generation to a chat model.
    pub fn find_code_model(&self) -> Option<PathBuf> {
        if !self.ai_model_path.is_empty() {
            let selected = Path::new(&self.ai_model_path);
            let is_instruct = selected
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().contains("instruct"));
            if selected.is_file() && !is_instruct {
                return Some(selected.to_path_buf());
            }
        }
        let dir = home_dir().join(".local/share/kodemo/models");
        let code_only = [
            "qwen2.5-coder-0.5b-q4_0.gguf",
            "qwen2.5-coder-0.5b-q4_k_m.gguf",
        ];
        let cache = home_dir().join(".cache/kodemo/models");
        code_only
            .iter()
            .map(|name| dir.join(name))
            .chain(code_only.iter().map(|name| cache.join(name)))
            .find(|path| path.is_file())
    }

    /// Known local Qwen model locations, model path first. Used to boot the
    /// server, so an explicitly selected Instruct model remains available for
    /// the chat sidebar while the code model stays the ghost default.
    pub fn find_model(&self) -> Option<PathBuf> {
        self.find_code_model()
    }

    /// The Instruct model used by the chat sidebar. A manually selected chat
    /// path wins, then a locally installed Instruct GGUF.
    pub fn find_chat_model(&self) -> Option<PathBuf> {
        if !self.chat_model_path.is_empty() {
            let selected = Path::new(&self.chat_model_path);
            let is_instruct = selected
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().contains("instruct"));
            if selected.is_file() && is_instruct {
                return Some(selected.to_path_buf());
            }
        }
        self.instruct_model()
    }

    /// Worker threads for llama-server derived from the CPU budget.
    pub fn ai_threads(&self) -> usize {
        let available = std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(2);
        ((available * self.cpu_limit_percent as usize) / 100).clamp(1, 8)
    }

    /// Context size that respects the RAM budget on small machines.
    pub fn ai_context_size(&self) -> usize {
        if self.ram_limit_mb < 1024 {
            1024
        } else if self.ram_limit_mb < 2048 {
            1536
        } else {
            2048
        }
    }

    /// Every local GGUF model, for the sidebar switcher.
    pub fn local_models(&self) -> Vec<PathBuf> {
        let mut models: Vec<PathBuf> = Vec::new();
        for dir in [
            home_dir().join(".local/share/kodemo/models"),
            home_dir().join(".cache/kodemo/models"),
        ] {
            models.extend(
                fs::read_dir(&dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|entry| entry.path()),
            );
        }
        // A model chosen with the file picker may live anywhere; keep it in
        // the selector instead of silently falling back to a different file.
        for path in [&self.ai_model_path, &self.chat_model_path] {
            if !path.is_empty() {
                models.push(PathBuf::from(path));
            }
        }
        models.retain(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("gguf"))
        });
        models.sort();
        models.dedup();
        models
    }

    pub fn instruct_model(&self) -> Option<PathBuf> {
        self.local_models().into_iter().find(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().contains("instruct"))
        })
    }

    /// Known llama-server locations.
    pub fn find_llama_server(&self) -> Option<PathBuf> {
        let mut candidates = vec![
            PathBuf::from(&self.ai_server_path),
            PathBuf::from(std::env::var("KODEMO_LLAMA_SERVER").unwrap_or_default()),
            home_dir().join(".local/share/kodemo/llama/llama-server"),
            home_dir().join(".local/bin/llama-server"),
            PathBuf::from("/usr/lib/kodemo/llama/llama-server"),
            PathBuf::from("/app/lib/kodemo/llama/llama-server"),
            PathBuf::from("/usr/local/bin/llama-server"),
            PathBuf::from("/usr/bin/llama-server"),
        ];
        // Portable tarballs keep llama.cpp beside both binaries.
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("llama/llama-server"));
            }
        }
        candidates
            .into_iter()
            .find(|p| !p.as_os_str().is_empty() && p.is_file())
            .or_else(|| {
                std::env::var("PATH").ok().and_then(|paths| {
                    std::env::split_paths(&paths)
                        .map(|p| p.join("llama-server"))
                        .find(|p| p.is_file())
                })
            })
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

pub fn format_relative(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        if let Ok(rest) = path.strip_prefix(&home) {
            return format!("~/{}", rest.display());
        }
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_ghost_delay_default_is_migrated() {
        let mut settings = Settings::default();
        settings.completion_delay_ms = 520;
        settings.normalize();
        assert_eq!(settings.completion_delay_ms, 320);
        settings.completion_delay_ms = 700;
        settings.normalize();
        assert_eq!(settings.completion_delay_ms, 700);
    }

    #[test]
    fn legacy_language_is_accepted() {
        let raw = r#"{"lang":"Pt","theme":"Gruvbox Dark","font_size":15.0}"#;
        let settings: Settings = serde_json::from_str(raw).unwrap();
        assert_eq!(settings.lang, Lang::Pt);
        assert!(!settings.ai_endpoint.is_empty());
        assert_eq!(settings.ai_model_quant, "q4_0");
    }

    #[test]
    fn unknown_model_quant_falls_back_to_q4_0() {
        let mut settings = Settings::default();
        settings.ai_model_quant = "q2".to_owned();
        settings.normalize();
        assert_eq!(settings.ai_model_quant, "q4_0");
        settings.ai_model_quant = "q4_0".to_owned();
        settings.normalize();
        assert_eq!(settings.ai_model_quant, "q4_0");
    }
}
