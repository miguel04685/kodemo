use crate::fs_util::{self, Entry};
use crate::icons::{self, Icon};
use crate::plugins::InstalledPlugin;
use crate::settings::Lang;
use crate::theme::{alpha, ThemePalette};
use eframe::egui::{self, Color32, FontId, Frame, Rect, Sense, Ui, Vec2};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub enum ExplorerAction {
    OpenFile(PathBuf),
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
    Delete(Vec<PathBuf>),
    CopyPath(PathBuf),
    Reveal(PathBuf),
    ToggleHidden,
    Refresh,
    OpenFolder,
    RunPlugin { script: PathBuf, args: Vec<String>, folder: PathBuf },
}

pub struct Explorer {
    pub root: Option<PathBuf>,
    pub expanded: HashSet<PathBuf>,
    pub selected: Option<PathBuf>,
    selected_paths: HashSet<PathBuf>,
    selection_anchor: Option<PathBuf>,
    scroll_to: Option<PathBuf>,
    pub show_hidden: bool,
    pub hovered: Option<(PathBuf, Rect)>,
    children: HashMap<PathBuf, Vec<Entry>>,
    errors: HashMap<PathBuf, String>,
    meta_cache: HashMap<PathBuf, (Instant, Vec<String>)>,
}

impl Default for Explorer {
    fn default() -> Self {
        Self {
            root: None,
            expanded: HashSet::new(),
            selected: None,
            selected_paths: HashSet::new(),
            selection_anchor: None,
            scroll_to: None,
            show_hidden: false,
            hovered: None,
            children: HashMap::new(),
            errors: HashMap::new(),
            meta_cache: HashMap::new(),
        }
    }
}

impl Explorer {
    pub fn set_root(&mut self, root: Option<PathBuf>) {
        self.root = root;
        self.expanded.clear();
        self.selected = None;
        self.selected_paths.clear();
        self.selection_anchor = None;
        self.scroll_to = None;
        self.children.clear();
        self.errors.clear();
        let hidden = self.show_hidden;
        if let Some(root) = self.root.clone() {
            self.ensure_loaded(&root, hidden);
        }
    }

    pub fn set_show_hidden(&mut self, show_hidden: bool) {
        if self.show_hidden != show_hidden {
            self.show_hidden = show_hidden;
            self.refresh();
        }
    }

    pub fn refresh(&mut self) {
        self.children.clear();
        self.errors.clear();
        let hidden = self.show_hidden;
        if let Some(root) = self.root.clone() {
            self.ensure_loaded(&root, hidden);
            let expanded: Vec<PathBuf> = self.expanded.iter().cloned().collect();
            for path in expanded {
                self.ensure_loaded(&path, hidden);
            }
        }
    }

    pub fn refresh_dir(&mut self, dir: &Path) {
        self.children.remove(dir);
        self.errors.remove(dir);
        let hidden = self.show_hidden;
        if dir.exists() {
            self.ensure_loaded(dir, hidden);
        }
    }

    fn ensure_loaded(&mut self, path: &Path, show_hidden: bool) {
        if self.children.contains_key(path) {
            return;
        }
        match fs_util::list_dir(path, show_hidden) {
            Ok(entries) => {
                self.children.insert(path.to_path_buf(), entries);
                self.errors.remove(path);
            }
            Err(err) => {
                self.errors.insert(path.to_path_buf(), err);
            }
        }
    }

    pub fn selected_parent(&self) -> PathBuf {
        if let Some(selected) = &self.selected {
            if selected.is_dir() {
                return selected.clone();
            }
            if let Some(parent) = selected.parent() {
                return parent.to_path_buf();
            }
        }
        self.root.clone().unwrap_or_else(|| crate::settings::home_dir())
    }

    pub fn select_one(&mut self, path: PathBuf) {
        self.selected_paths.clear();
        self.selected_paths.insert(path.clone());
        self.selection_anchor = Some(path.clone());
        self.selected = Some(path);
    }

    pub fn remove_deleted(&mut self, path: &Path) {
        self.selected_paths.retain(|p| !p.starts_with(path));
        self.expanded.retain(|p| !p.starts_with(path));
        self.children.retain(|p, _| !p.starts_with(path));
        if self.selected.as_ref().is_some_and(|p| p.starts_with(path)) {
            self.selected = self.selected_visible().into_iter().next();
        }
        if self.selection_anchor.as_ref().is_some_and(|p| p.starts_with(path)) {
            self.selection_anchor = self.selected.clone();
        }
    }

    fn visible_paths(&self) -> Vec<PathBuf> {
        fn append(explorer: &Explorer, dir: &Path, paths: &mut Vec<PathBuf>) {
            if let Some(entries) = explorer.children.get(dir) {
                for entry in entries {
                    if entry.hidden && !explorer.show_hidden {
                        continue;
                    }
                    paths.push(entry.path.clone());
                    if entry.is_dir && explorer.expanded.contains(&entry.path) {
                        append(explorer, &entry.path, paths);
                    }
                }
            }
        }
        let mut paths = Vec::new();
        if let Some(root) = &self.root {
            append(self, root, &mut paths);
        }
        paths
    }

    fn select_range(&mut self, target: &Path, visible: &[PathBuf]) {
        let Some(end) = visible.iter().position(|p| p == target) else {
            return;
        };
        let start = self.selection_anchor.as_ref()
            .and_then(|anchor| visible.iter().position(|p| p == anchor))
            .unwrap_or(end);
        self.selected_paths = visible[start.min(end)..=start.max(end)].iter().cloned().collect();
        self.selected = Some(target.to_path_buf());
        if self.selection_anchor.as_ref().is_none_or(|anchor| !visible.contains(anchor)) {
            self.selection_anchor = Some(target.to_path_buf());
        }
    }

    fn selected_visible(&self) -> Vec<PathBuf> {
        self.visible_paths().into_iter()
            .filter(|path| self.selected_paths.contains(path))
            .collect()
    }

    fn focus_id() -> egui::Id {
        egui::Id::new("kodemo-explorer-keyboard")
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        palette: &ThemePalette,
        lang: Lang,
        show_hidden: bool,
        active_path: Option<&Path>,
        gutter: f32,
        plugins: &[InstalledPlugin],
        keyboard_enabled: bool,
    ) -> Option<ExplorerAction> {
        if self.show_hidden != show_hidden {
            self.set_show_hidden(show_hidden);
        }
        self.hovered = None;
        let Some(root) = self.root.clone() else {
            ui.add_space(16.0);
            let mut open = false;
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(if lang.is_pt() {
                        "Nenhuma pasta aberta"
                    } else {
                        "No folder opened"
                    })
                    .color(palette.fg_muted)
                    .size(12.5),
                );
                ui.add_space(8.0);
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new(if lang.is_pt() {
                                "Abrir pasta"
                            } else {
                                "Open Folder"
                            })
                            .color(palette.accent_fg),
                        )
                        .fill(palette.accent)
                        .corner_radius(ui.style().visuals.widgets.inactive.corner_radius),
                    )
                    .clicked()
                {
                    open = true;
                }
            });
            return open.then_some(ExplorerAction::OpenFolder);
        };

        let root_name = root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace");
        let mut action = None;
        ui.interact(
            Rect::from_min_size(ui.cursor().min, Vec2::ZERO),
            Self::focus_id(),
            Sense::focusable_noninteractive(),
        );
        if ui.memory(|memory| memory.has_focus(Self::focus_id())) {
            ui.memory_mut(|memory| memory.set_focus_lock_filter(
                Self::focus_id(),
                egui::EventFilter { vertical_arrows: true, ..Default::default() },
            ));
        }
        ui.horizontal(|ui| {
            ui.add_space(gutter);
            let response = ui.add(
                egui::Label::new(egui::RichText::new(root_name).strong().color(palette.fg))
                    .sense(Sense::click()),
            );
            if plugins.iter().any(|plugin| plugin.manifest.commands.iter().any(|command| command.folder_context)) {
                response.context_menu(|ui| {
                    plugin_folder_menu(ui, plugins, &root, &mut action);
                });
            }
        });
        ui.add_space(2.0);
        let hidden = self.show_hidden;
        self.ensure_loaded(&root, hidden);
        let entries = self.children.get(&root).cloned().unwrap_or_default();
        if let Some(err) = self.errors.get(&root) {
            ui.horizontal(|ui| {
                ui.add_space(gutter);
                ui.label(egui::RichText::new(err).color(palette.error).size(11.5));
            });
        } else if entries.is_empty() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(gutter);
                ui.label(
                    egui::RichText::new(if lang.is_pt() {
                        "A pasta está vazia."
                    } else {
                        "The folder is empty."
                    })
                    .color(palette.fg_faint)
                    .size(12.0)
                    .italics(),
                );
            });
        }
        let indent = 12.0;
        for entry in &entries {
            self.render_entry(
                ui,
                entry,
                root_name,
                0,
                indent,
                gutter,
                palette,
                lang,
                show_hidden,
                active_path,
                plugins,
                &mut action,
            );
            if action.is_some() {
                break;
            }
        }
        if action.is_none() && keyboard_enabled && ui.ctx().input(|i| i.focused) {
            let visible = self.visible_paths();
            if let Some(index) = self.selected.as_ref().and_then(|selected| {
                ui.ctx().memory(|memory| memory.has_focus(Self::focus_id()))
                    .then(|| visible.iter().position(|path| path == selected))
                    .flatten()
            }) {
                let modifiers = ui.input(|input| input.modifiers);
                if !modifiers.ctrl && !modifiers.alt && !modifiers.mac_cmd {
                    let down = ui.input_mut(|input| input.consume_key(modifiers, egui::Key::ArrowDown));
                    let up = ui.input_mut(|input| input.consume_key(modifiers, egui::Key::ArrowUp));
                    if down || up {
                        let next = if down {
                            (index + 1).min(visible.len() - 1)
                        } else {
                            index.saturating_sub(1)
                        };
                        let target = visible[next].clone();
                        if modifiers.shift {
                            self.select_range(&target, &visible);
                        } else {
                            self.select_one(target.clone());
                        }
                        self.scroll_to = Some(target.clone());
                        ui.ctx().request_repaint();
                    } else if !modifiers.shift
                        && ui.input_mut(|input| input.consume_key(modifiers, egui::Key::Delete))
                    {
                        let paths = self.selected_visible();
                        if !paths.is_empty() {
                            action = Some(ExplorerAction::Delete(paths));
                        }
                    }
                }
            }
        }
        action
    }

    #[allow(clippy::too_many_arguments)]
    fn render_entry(
        &mut self,
        ui: &mut Ui,
        entry: &Entry,
        root_name: &str,
        depth: usize,
        indent: f32,
        gutter: f32,
        palette: &ThemePalette,
        lang: Lang,
        show_hidden: bool,
        active_path: Option<&Path>,
        plugins: &[InstalledPlugin],
        action: &mut Option<ExplorerAction>,
    ) {
        if entry.hidden && !show_hidden {
            return;
        }
        let width = ui.available_width().max(80.0);
        let height = 21.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let response = ui.interact(
            rect,
            egui::Id::new(("kodemo-explorer-entry", &entry.path)),
            Sense::CLICK,
        );
        if response.is_pointer_button_down_on()
            && !ui.memory(|memory| memory.has_focus(Self::focus_id()))
        {
            ui.memory_mut(|memory| memory.request_focus(Self::focus_id()));
        }
        if self.scroll_to.as_deref() == Some(entry.path.as_path()) {
            response.scroll_to_me(None);
            self.scroll_to = None;
        }
        let is_active = active_path == Some(entry.path.as_path());
        let is_selected = self.selected_paths.contains(&entry.path);
        let hovered = response.hovered();
        if is_selected {
            ui.painter().rect_filled(
                rect,
                ui.style().visuals.widgets.inactive.corner_radius,
                alpha(palette.accent, if is_active { 52 } else { 32 }),
            );
        } else if hovered {
            ui.painter().rect_filled(
                rect,
                ui.style().visuals.widgets.inactive.corner_radius,
                palette.hover,
            );
        }
        if is_active {
            ui.painter().rect_filled(
                Rect::from_min_size(rect.min, Vec2::new(2.0, rect.height())),
                0.0,
                palette.accent,
            );
        }

        let base_x = rect.left() + gutter.max(4.0) + depth as f32 * indent;
        let icon_rect = Rect::from_center_size(
            egui::pos2(base_x + 8.0, rect.center().y),
            Vec2::splat(14.0),
        );
        if entry.is_dir {
            let open = self.expanded.contains(&entry.path);
            icons::draw(
                ui.painter(),
                icon_rect,
                if open { Icon::FolderOpen } else { Icon::Folder },
                palette.fg_muted,
                1.2,
            );
            let chevron = Rect::from_center_size(
                egui::pos2(base_x - 2.0, rect.center().y),
                Vec2::splat(10.0),
            );
            icons::draw(
                ui.painter(),
                chevron,
                if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                palette.fg_muted,
                1.1,
            );
        } else {
            let color = file_color(&entry.path, palette);
            icons::draw(
                ui.painter(),
                icon_rect,
                icons::for_path(&entry.path),
                color,
                1.1,
            );
        }

        let text_x = base_x + 19.0;
        let text_color = if is_active {
            palette.fg
        } else if entry.is_dir {
            palette.fg
        } else {
            palette.fg
        };
        let max_w = (rect.right() - text_x - 6.0).max(10.0);
        let clip = Rect::from_min_max(
            egui::pos2(text_x, rect.top()),
            egui::pos2(text_x + max_w, rect.bottom()),
        );
        let painter = ui.painter_at(clip);
        let font = FontId::proportional(12.8);
        painter.text(
            egui::pos2(text_x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            &entry.name,
            font,
            text_color,
        );

        if hovered && !entry.is_dir && crate::preview::kind_for(&entry.path).is_some() {
            self.hovered = Some((entry.path.clone(), rect));
        } else if hovered {
            let path = entry.path.clone();
            let is_dir = entry.is_dir;
            let lines = self.meta_lines(&path, is_dir, lang);
            response.clone().on_hover_ui(|ui| {
                ui.set_max_width(280.0);
                ui.label(
                    egui::RichText::new(
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("file"),
                    )
                    .size(11.5)
                    .strong()
                    .color(palette.fg),
                );
                for line in &lines {
                    ui.label(
                        egui::RichText::new(line)
                            .size(9.9)
                            .color(palette.fg_faint),
                    );
                }
                if !is_dir {
                    if let Some(preview) = file_text_preview(&path) {
                        ui.add_space(3.0);
                        Frame::NONE
                            .fill(palette.editor)
                            .corner_radius(ui.style().visuals.widgets.inactive.corner_radius)
                            .inner_margin(egui::Margin::symmetric(7, 5))
                            .show(ui, |ui| {
                                for (index, line) in preview.lines().enumerate() {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{:>2}  {}",
                                            index + 1,
                                            line
                                        ))
                                        .font(egui::FontId::monospace(9.0))
                                        .color(palette.fg_muted),
                                    );
                                }
                            });
                    }
                }
            });
        }

        if response.clicked() {
            if !ui.memory(|memory| memory.has_focus(Self::focus_id())) {
                ui.memory_mut(|memory| memory.request_focus(Self::focus_id()));
            }
            let modifiers = ui.input(|input| input.modifiers);
            if modifiers.shift {
                let visible = self.visible_paths();
                self.select_range(&entry.path, &visible);
            } else if modifiers.command || modifiers.ctrl {
                if !self.selected_paths.remove(&entry.path) {
                    self.selected_paths.insert(entry.path.clone());
                }
                self.selected = Some(entry.path.clone());
                self.selection_anchor = Some(entry.path.clone());
            } else if entry.is_dir {
                self.select_one(entry.path.clone());
                if self.expanded.contains(&entry.path) {
                    self.expanded.remove(&entry.path);
                } else {
                    self.expanded.insert(entry.path.clone());
                    let hidden = self.show_hidden;
                    self.ensure_loaded(&entry.path, hidden);
                }
            } else {
                self.select_one(entry.path.clone());
                *action = Some(ExplorerAction::OpenFile(entry.path.clone()));
            }
        }

        let path = entry.path.clone();
        if response.secondary_clicked() {
            if !ui.memory(|memory| memory.has_focus(Self::focus_id())) {
                ui.memory_mut(|memory| memory.request_focus(Self::focus_id()));
            }
            if !self.selected_paths.contains(&path) {
                self.select_one(path.clone());
            } else {
                self.selected = Some(path.clone());
            }
        }
        response.context_menu(|ui| {
            ui.set_min_width(190.0);
            if entry.is_dir && plugins.iter().any(|plugin| plugin.manifest.commands.iter().any(|command| command.folder_context)) {
                plugin_folder_menu(ui, plugins, &path, action);
                ui.separator();
            }
            if ui
                .button(if lang.is_pt() { "Novo arquivo…" } else { "New File…" })
                .clicked()
            {
                *action = Some(ExplorerAction::NewFile(if path.is_dir() {
                    path.clone()
                } else {
                    path.parent().unwrap_or(&path).to_path_buf()
                }));
                ui.close_menu();
            }
            if ui
                .button(if lang.is_pt() {
                    "Nova pasta…"
                } else {
                    "New Folder…"
                })
                .clicked()
            {
                *action = Some(ExplorerAction::NewFolder(if path.is_dir() {
                    path.clone()
                } else {
                    path.parent().unwrap_or(&path).to_path_buf()
                }));
                ui.close_menu();
            }
            ui.separator();
            if ui
                .button(if lang.is_pt() { "Renomear…" } else { "Rename…" })
                .clicked()
            {
                *action = Some(ExplorerAction::Rename(path.clone()));
                ui.close_menu();
            }
            if ui
                .button(if lang.is_pt() { "Excluir" } else { "Delete" })
                .clicked()
            {
                *action = Some(ExplorerAction::Delete(self.selected_visible()));
                ui.close_menu();
            }
            if ui
                .button(if lang.is_pt() {
                    "Copiar caminho"
                } else {
                    "Copy Path"
                })
                .clicked()
            {
                *action = Some(ExplorerAction::CopyPath(path.clone()));
                ui.close_menu();
            }
            if ui
                .button(if lang.is_pt() {
                    "Mostrar no gerenciador"
                } else {
                    "Reveal in File Manager"
                })
                .clicked()
            {
                *action = Some(ExplorerAction::Reveal(path.clone()));
                ui.close_menu();
            }
            ui.separator();
            if ui
                .button(if show_hidden {
                    if lang.is_pt() {
                        "Ocultar arquivos ocultos"
                    } else {
                        "Hide Hidden Files"
                    }
                } else if lang.is_pt() {
                    "Mostrar arquivos ocultos"
                } else {
                    "Show Hidden Files"
                })
                .clicked()
            {
                *action = Some(ExplorerAction::ToggleHidden);
                ui.close_menu();
            }
        });

        if entry.is_dir && self.expanded.contains(&entry.path) {
            let entries = self.children.get(&entry.path).cloned().unwrap_or_default();
            for child in entries {
                self.render_entry(
                    ui,
                    &child,
                    root_name,
                    depth + 1,
                    indent,
                    gutter,
                    palette,
                    lang,
                    show_hidden,
                    active_path,
                    plugins,
                    action,
                );
                if action.is_some() {
                    break;
                }
            }
        }

        let _ = root_name;
    }
}

fn plugin_folder_menu(
    ui: &mut Ui,
    plugins: &[InstalledPlugin],
    folder: &Path,
    action: &mut Option<ExplorerAction>,
) {
    for plugin in plugins {
        for command in plugin.manifest.commands.iter().filter(|command| command.folder_context) {
            if ui.button(&command.title).clicked() {
                *action = Some(ExplorerAction::RunPlugin {
                    script: plugin.root.join(&command.script),
                    args: command.args.clone(),
                    folder: folder.to_path_buf(),
                });
                ui.close_menu();
            }
        }
    }
}

impl Explorer {
    fn meta_lines(&mut self, path: &Path, is_dir: bool, lang: Lang) -> Vec<String> {
        if let Some((at, lines)) = self.meta_cache.get(path) {
            if at.elapsed() < Duration::from_secs(2) {
                return lines.clone();
            }
        }
        let mut lines = Vec::new();
        if is_dir {
            let files = crate::fs_util::walk_files(path, 20_000);
            let bytes: u64 = files
                .iter()
                .filter_map(|file| std::fs::metadata(file).ok())
                .map(|meta| meta.len())
                .sum();
            lines.push(if lang.is_pt() {
                format!("{} arquivos", files.len())
            } else {
                format!("{} files", files.len())
            });
            lines.push(if lang.is_pt() {
                format!("{} no total", crate::util::human_size(bytes))
            } else {
                format!("{} total", crate::util::human_size(bytes))
            });
        } else {
            let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
            let language = crate::syntax::Language::from_path(path);
            let mut meta = crate::util::human_size(size);
            if language != crate::syntax::Language::Plain {
                meta.push_str("  ·  ");
                meta.push_str(language.display());
            }
            lines.push(meta);
            lines.push(path.display().to_string());
        }
        self.meta_cache
            .insert(path.to_path_buf(), (Instant::now(), lines.clone()));
        if self.meta_cache.len() > 256 {
            self.meta_cache.clear();
        }
        lines
    }
}

fn file_text_preview(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > 512 * 1024 {
        return None;
    }
    let raw = std::fs::read_to_string(path).ok()?;
    if raw.contains('\0') {
        return None;
    }
    let lines: Vec<&str> = raw.lines().take(7).collect();
    if lines.iter().all(|line| line.trim().is_empty()) {
        return None;
    }
    Some(lines.join("\n"))
}

pub fn file_color(path: &Path, palette: &ThemePalette) -> Color32 {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Color32::from_rgb(222, 165, 132),
        "py" => Color32::from_rgb(255, 212, 59),
        "js" | "mjs" | "cjs" => Color32::from_rgb(240, 219, 79),
        "ts" | "tsx" => Color32::from_rgb(81, 162, 255),
        "jsx" => Color32::from_rgb(97, 218, 251),
        "html" | "htm" => Color32::from_rgb(227, 111, 62),
        "css" | "scss" | "sass" | "less" => Color32::from_rgb(86, 156, 214),
        "json" | "jsonc" | "json5" => Color32::from_rgb(200, 200, 80),
        "xml" | "xsl" | "xslt" | "xsd" | "plist" => Color32::from_rgb(150, 190, 240),
        "cs" => Color32::from_rgb(170, 130, 220),
        "lock" => Color32::from_rgb(150, 155, 165),
        "md" | "markdown" => Color32::from_rgb(81, 154, 234),
        "php" => Color32::from_rgb(137, 147, 190),
        "c" | "h" | "cpp" | "cc" | "hpp" => Color32::from_rgb(100, 160, 220),
        "go" => Color32::from_rgb(90, 200, 220),
        "java" => Color32::from_rgb(220, 120, 100),
        "toml" | "yaml" | "yml" => palette.syntax_tag,
        "svg" => Color32::from_rgb(255, 184, 108),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "avif" | "tif"
        | "tiff" => Color32::from_rgb(180, 140, 220),
        "wav" | "mp3" | "flac" | "ogg" | "m4a" | "aac" | "opus" => {
            Color32::from_rgb(239, 149, 190)
        }
        "mp4" | "mov" | "webm" | "mkv" | "avi" => Color32::from_rgb(228, 128, 146),
        "pdf" => Color32::from_rgb(232, 112, 112),
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" => {
            Color32::from_rgb(214, 178, 116)
        }
        "doc" | "docx" | "odt" | "rtf" => Color32::from_rgb(116, 166, 230),
        "xls" | "xlsx" | "csv" | "ods" => Color32::from_rgb(116, 200, 146),
        "ppt" | "pptx" | "odp" => Color32::from_rgb(232, 146, 116),
        "sh" | "bash" | "zsh" | "fish" | "bat" | "cmd" | "ps1" => {
            Color32::from_rgb(137, 220, 137)
        }
        _ => palette.fg_muted,
    }
}

#[cfg(test)]
mod tests {
    use super::{Explorer, ExplorerAction};
    use crate::app::poll_terminal_and_refresh;
    use crate::settings::Lang;
    use crate::terminal::Terminal;
    use crate::theme;
    use eframe::egui::{self, Event, Key, Modifiers, PointerButton};
    use std::fs;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    #[test]
    fn keyboard_range_and_delete_require_explorer_focus() {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("kodemo-selection-{}-{unique}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for name in ["a.rs", "b.rs", "c.rs"] {
            fs::write(root.join(name), "").unwrap();
        }
        let mut explorer = Explorer::default();
        explorer.set_root(Some(root.clone()));
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx, 13.0, 13.0);
        let palette = theme::builtin("Kodemo Dark").unwrap();
        let mut input_text = String::new();
        let other_id = egui::Id::new("other-input");
        let mut frame = |explorer: &mut Explorer, events: Vec<Event>, modifiers: Modifiers, enabled: bool| {
            let mut action = None;
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 400.0))),
                events,
                modifiers,
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    action = explorer.show(ui, &palette, Lang::En, false, None, 4.0, &[], enabled);
                    ui.add(egui::TextEdit::singleline(&mut input_text).id(other_id));
                });
            });
            action
        };
        frame(&mut explorer, vec![], Modifiers::NONE, true);
        let first = root.join("a.rs");
        let pos = ctx.read_response(egui::Id::new(("kodemo-explorer-entry", &first))).unwrap().rect.center();
        let pointer = |pressed| Event::PointerButton {
            pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        };
        frame(&mut explorer, vec![Event::PointerMoved(pos), pointer(true)], Modifiers::NONE, true);
        assert!(matches!(frame(&mut explorer, vec![pointer(false)], Modifiers::NONE, true),
            Some(ExplorerAction::OpenFile(path)) if path == first));
        let key = |key, modifiers| Event::Key {
            key, physical_key: None, pressed: true, repeat: false, modifiers,
        };
        frame(&mut explorer, vec![key(Key::ArrowDown, Modifiers::SHIFT)], Modifiers::SHIFT, true);
        frame(&mut explorer, vec![key(Key::ArrowDown, Modifiers::SHIFT)], Modifiers::SHIFT, true);
        assert_eq!(explorer.selected_visible(), vec![root.join("a.rs"), root.join("b.rs"), root.join("c.rs")]);
        frame(&mut explorer, vec![key(Key::ArrowUp, Modifiers::SHIFT)], Modifiers::SHIFT, true);
        assert_eq!(explorer.selected_visible(), vec![root.join("a.rs"), root.join("b.rs")]);
        assert!(matches!(frame(&mut explorer, vec![key(Key::Delete, Modifiers::NONE)], Modifiers::NONE, true),
            Some(ExplorerAction::Delete(paths)) if paths == vec![root.join("a.rs"), root.join("b.rs")]));
        assert!(root.join("a.rs").exists());
        ctx.memory_mut(|memory| memory.request_focus(other_id));
        assert!(frame(&mut explorer, vec![key(Key::Delete, Modifiers::NONE)], Modifiers::NONE, true).is_none());
        ctx.memory_mut(|memory| memory.request_focus(Explorer::focus_id()));
        assert!(frame(&mut explorer, vec![key(Key::Delete, Modifiers::NONE)], Modifiers::NONE, false).is_none());
        let third = root.join("c.rs");
        let third_pos = ctx.read_response(egui::Id::new(("kodemo-explorer-entry", &third))).unwrap().rect.center();
        let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
        let ctrl_button = |pressed| Event::PointerButton {
            pos: third_pos, button: PointerButton::Primary, pressed, modifiers: ctrl,
        };
        frame(&mut explorer, vec![Event::PointerMoved(third_pos), ctrl_button(true)], ctrl, true);
        assert!(frame(&mut explorer, vec![ctrl_button(false)], ctrl, true).is_none());
        assert_eq!(explorer.selected_visible(), vec![root.join("a.rs"), root.join("b.rs"), third.clone()]);
        frame(&mut explorer, vec![ctrl_button(true)], ctrl, true);
        frame(&mut explorer, vec![ctrl_button(false)], ctrl, true);
        assert_eq!(explorer.selected_visible(), vec![root.join("a.rs"), root.join("b.rs")]);
        let shift_button = |pressed| Event::PointerButton {
            pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::SHIFT,
        };
        frame(&mut explorer, vec![Event::PointerMoved(pos), shift_button(true)], Modifiers::SHIFT, true);
        frame(&mut explorer, vec![shift_button(false)], Modifiers::SHIFT, true);
        assert_eq!(explorer.selected_visible(), vec![root.join("a.rs"), root.join("b.rs"), third]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn range_selection_follows_expanded_visible_rows() {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("kodemo-tree-{}-{unique}", std::process::id()));
        let dir = root.join("folder");
        let child = dir.join("child.rs");
        let last = root.join("last.rs");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&child, "").unwrap();
        fs::write(dir.join(".hidden"), "").unwrap();
        fs::write(&last, "").unwrap();
        let mut explorer = Explorer::default();
        explorer.set_root(Some(root.clone()));
        assert_eq!(explorer.visible_paths(), vec![dir.clone(), last.clone()]);
        explorer.expanded.insert(dir.clone());
        explorer.ensure_loaded(&dir, false);
        let visible = explorer.visible_paths();
        assert_eq!(visible, vec![dir.clone(), child.clone(), last.clone()]);
        explorer.select_one(dir.clone());
        explorer.select_range(&last, &visible);
        assert_eq!(explorer.selected_paths.len(), 3);
        explorer.select_range(&child, &visible);
        assert_eq!(explorer.selected_paths, [dir, child].into_iter().collect());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn terminal_completion_refreshes_workspace_even_on_failure() {
        for exit_code in [0, 1] {
            let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let root = std::env::temp_dir().join(format!(
                "kodemo-terminal-refresh-{}-{unique}",
                std::process::id()
            ));
            fs::create_dir(&root).unwrap();
            let mut explorer = Explorer::default();
            explorer.set_root(Some(root.clone()));
            let mut terminal = Terminal::new(root.clone());
            let mut file_cache = Some((root.clone(), Vec::new()));

            terminal.run_command(format!("printf generated > Cargo.toml; exit {exit_code}"));
            assert!(terminal.running);
            let deadline = Instant::now() + Duration::from_secs(10);
            while terminal.running && Instant::now() < deadline {
                poll_terminal_and_refresh(&mut terminal, &mut explorer, &mut file_cache);
                std::thread::sleep(Duration::from_millis(10));
            }

            assert!(!terminal.running, "terminal command did not finish");
            assert!(file_cache.is_none());
            assert!(explorer.children[&root].iter().any(|entry| entry.name == "Cargo.toml"));
            fs::remove_dir_all(&root).unwrap();
        }
    }
}
