//! Modern, responsive first-run wizard.
//!
//! The installer is only a settings editor plus a queue of user-local
//! downloads. It never needs root, and every step can be revisited.

use crate::installer::{self, InstallJob};
use crate::settings::{Lang, Settings};
use crate::theme;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, Vec2,
};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Task {
    Llama,
    CodeModel,
    InstructModel,
}

struct SetupApp {
    settings: Settings,
    step: usize,
    finished: Arc<AtomicBool>,
    queue: VecDeque<Task>,
    current: Option<(Task, InstallJob)>,
    error: Option<String>,
    started: bool,
    step_changed_at: std::time::Instant,
    /// Every task this run will handle, in order, so the install step can
    /// draw a checklist with finished, current and pending rows.
    planned: Vec<Task>,
    completed: usize,
    /// Font family currently installed on the egui context. A click on a
    /// font chip rebuilds the fonts, so the whole wizard previews the choice.
    applied_font_family: String,
    font_changed_at: std::time::Instant,
    /// Kodemo icon asset for the header, loaded once from the 1024 px source
    /// with mipmaps so it stays sharp at every DPI.
    icon: Option<egui::TextureHandle>,
    /// Cached resolved palette. Resolving a wallpaper-derived theme reads the
    /// image metadata, so it runs only when the theme or wallpaper changes.
    palette: theme::ThemePalette,
    palette_key: (String, Option<String>, bool),
    /// Theme swatch palettes, resolved once instead of cloning every built-in
    /// theme on every frame of the Appearance step.
    theme_swatches: Vec<(&'static str, theme::ThemePalette)>,
    /// Pre-rendered ambient glow behind the wizard, keyed by accent colour,
    /// info colour and window size: one textured quad instead of 30 large
    /// translucent circles every frame.
    backdrop: Option<egui::TextureHandle>,
    backdrop_key: (Color32, Color32, u32, u32),
}

fn palette_key(settings: &Settings) -> (String, Option<String>, bool) {
    (
        settings.theme.clone(),
        settings.editor_wallpaper.clone(),
        settings.accessibility,
    )
}

fn setup_viewport() -> egui::ViewportBuilder {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Kodemo — setup")
        .with_inner_size([900.0, 680.0])
        .with_min_inner_size([680.0, 560.0])
        .with_resizable(true);
    if let Some(icon) = crate::window_icon() {
        viewport = viewport.with_icon(icon);
    }
    viewport
}

fn setup_creator(settings: Settings, finished: Arc<AtomicBool>) -> eframe::AppCreator<'static> {
    Box::new(move |cc| {
        theme::install_fonts_with_family(
            &cc.egui_ctx,
            settings.ui_font_size(),
            settings.ui_font_size() * 0.92,
            &settings.font_family,
        );
        let icon = texture(
            &cc.egui_ctx,
            include_bytes!("../assets/kodemo-icon.png"),
            "kodemo-setup-icon",
        );
        let palette = theme::resolve(&settings);
        let palette_key = palette_key(&settings);
        let theme_swatches = theme::theme_names()
            .iter()
            .filter_map(|name| theme::builtin(name).map(|palette| (*name, palette)))
            .collect();
        let applied_font_family = settings.font_family.clone();
        Ok(Box::new(SetupApp {
            settings,
            step: 0,
            finished,
            queue: VecDeque::new(),
            current: None,
            error: None,
            started: false,
            step_changed_at: std::time::Instant::now(),
            planned: Vec::new(),
            completed: 0,
            applied_font_family,
            font_changed_at: std::time::Instant::now(),
            icon,
            palette,
            palette_key,
            theme_swatches,
            backdrop: None,
            backdrop_key: (Color32::TRANSPARENT, Color32::TRANSPARENT, 0, 0),
        }))
    })
}

pub fn run() {
    let settings = Settings::load();
    let finished = Arc::new(AtomicBool::new(false));
    let mut options = eframe::NativeOptions {
        viewport: setup_viewport(),
        ..Default::default()
    };
    let vulkan = crate::render::configure(&mut options, crate::render::software_env(), true);
    let result = eframe::run_native(
        "Kodemo setup",
        options,
        setup_creator(settings.clone(), finished.clone()),
    );
    if result.is_err() && vulkan {
        // The driver advertised Vulkan but refused the surface: retry the
        // same window on OpenGL instead of silently leaving setup unopened.
        let mut options = eframe::NativeOptions {
            viewport: setup_viewport(),
            ..Default::default()
        };
        options.renderer = eframe::Renderer::Glow;
        let _ = eframe::run_native(
            "Kodemo setup",
            options,
            setup_creator(settings, finished.clone()),
        );
    }
    if finished.load(Ordering::Relaxed) {
        run_done();
    }
}

impl eframe::App for SetupApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Rebuild the fonts as soon as the family changes so the whole
        // installer previews the new glyphs, not only the preview card.
        if self.settings.font_family != self.applied_font_family {
            theme::install_fonts_with_family(
                ctx,
                self.settings.ui_font_size(),
                self.settings.ui_font_size() * 0.92,
                &self.settings.font_family,
            );
            self.applied_font_family = self.settings.font_family.clone();
            self.font_changed_at = std::time::Instant::now();
            ctx.request_repaint();
        }
        let key = palette_key(&self.settings);
        if key != self.palette_key {
            self.palette = theme::resolve(&self.settings);
            self.palette_key = key;
        }
        let palette = self.palette.clone();
        if self.current.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(palette.bg))
            .show(ctx, |ui| {
                self.paint_backdrop(ui, &palette);
                let width = ui.available_width().min(780.0);
                let height = ui.available_height();
                ui.horizontal(|ui| {
                    ui.add_space(((ui.available_width() - width) * 0.5).max(18.0));
                    ui.allocate_ui_with_layout(
                        Vec2::new(width, height),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(width);
                            self.header(ui, &palette);
                            // The footer must stay on screen while the cards
                            // scroll independently. Without an explicit height
                            // a ScrollArea inside a horizontal layout collapses
                            // to zero and hides the entire step.
                            let body_height = (ui.available_height() - 66.0).max(120.0);
                            ScrollArea::vertical()
                                // Each step keeps its own scroll offset, so a new
                                // step always opens at the top of its card.
                                .id_salt(("setup-scroll", self.step))
                                .max_height(body_height)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    // Fade each step in instead of swapping
                                    // cards abruptly. A font switch uses a
                                    // lighter veil, so the new type face fades
                                    // in smoothly across the whole card.
                                    let font_switch = self.font_changed_at > self.step_changed_at;
                                    let fade_start = self.step_changed_at.max(self.font_changed_at);
                                    let elapsed = fade_start.elapsed().as_secs_f32();
                                    if elapsed < 0.2 {
                                        let progress = (elapsed / 0.2).clamp(0.0, 1.0);
                                        let floor = if font_switch { 0.35 } else { 0.0 };
                                        ui.set_opacity(floor + (1.0 - floor) * progress);
                                        ctx.request_repaint_after(std::time::Duration::from_millis(16));
                                    }
                                    ui.add_space(6.0);
                                    match self.step {
                                        0 => self.appearance(ui, &palette),
                                        1 => self.ai_step(ui, &palette),
                                        _ => self.install_step(ui, &palette),
                                    }
                                });
                            self.footer(ui, &palette);
                        },
                    );
                });
            });
    }
}

impl SetupApp {
    fn lang(&self) -> Lang {
        self.settings.lang
    }

    fn pt(&self) -> bool {
        self.lang().is_pt()
    }

    fn header(&mut self, ui: &mut egui::Ui, palette: &theme::ThemePalette) {
        ui.add_space(20.0);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(42.0), egui::Sense::hover());
            if let Some(icon) = &self.icon {
                // Show the real Kodemo icon asset. A soft accent halo keeps the
                // tile readable on both dark and light themes.
                ui.painter().rect_filled(
                    rect.expand(4.0),
                    16.0,
                    theme::alpha(palette.accent, 24),
                );
                ui.painter().image(
                    icon.id(),
                    rect,
                    egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                ui.painter().rect_filled(rect, 12.0, theme::alpha(palette.accent, 28));
                ui.painter().rect_stroke(
                    rect,
                    12.0,
                    Stroke::new(1.0_f32, theme::alpha(palette.accent, 90)),
                    StrokeKind::Inside,
                );
                crate::icons::draw_logo_mark(ui.painter(), rect.shrink(9.0), palette.accent);
            }
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("Kodemo")
                        .font(theme::display_font(24.0))
                        .color(palette.fg),
                );
                ui.label(
                    RichText::new(if self.pt() {
                        format!("Configuração inicial · passo {} de 3", self.step + 1)
                    } else {
                        format!("First-run setup · step {} of 3", self.step + 1)
                    })
                    .size(11.2)
                    .color(palette.fg_muted),
                );
            });
        });
        ui.add_space(14.0);
        // Labeled stepper: each choice stays visible, and a finished step can
        // be clicked to go back without hunting for the Back button.
        let steps = [
            if self.pt() { "Aparência" } else { "Appearance" },
            if self.pt() { "IA local" } else { "Local AI" },
            if self.pt() { "Instalar" } else { "Install" },
        ];
        let mut jump: Option<usize> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (index, label) in steps.iter().enumerate() {
                let done = index < self.step;
                let active = index == self.step;
                let text = format!("{}  {}", index + 1, label);
                let width = label_width(ui, &text, 10.8) + 28.0;
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
                let fill = if active {
                    palette.accent
                } else if done {
                    theme::alpha(palette.accent, 26)
                } else {
                    palette.panel_alt
                };
                let color = if active {
                    palette.accent_fg
                } else if done {
                    palette.accent
                } else {
                    palette.fg_faint
                };
                let hovered = response.hovered() && done;
                ui.painter().rect(
                    rect,
                    CornerRadius::same(14),
                    if hovered {
                        theme::alpha(palette.accent, 44)
                    } else {
                        fill
                    },
                    Stroke::new(
                        1.0_f32,
                        if active { palette.accent } else { palette.border },
                    ),
                    StrokeKind::Inside,
                );
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    text,
                    FontId::proportional(10.8),
                    color,
                );
                if done && response.clicked() && self.current.is_none() {
                    jump = Some(index);
                }
                if index + 1 < steps.len() {
                    let (line, _) =
                        ui.allocate_exact_size(Vec2::new(22.0, 28.0), Sense::hover());
                    ui.painter().hline(
                        line.left()..=line.right(),
                        line.center().y,
                        Stroke::new(
                            2.0_f32,
                            if index < self.step {
                                palette.accent
                            } else {
                                palette.border
                            },
                        ),
                    );
                }
            }
        });
        if let Some(index) = jump {
            if index < self.step {
                self.step = index;
                self.step_changed_at = std::time::Instant::now();
                self.started = false;
                self.queue.clear();
                self.current = None;
                self.planned.clear();
                self.completed = 0;
            }
        }
        ui.add_space(10.0);
        // Thin progress line that glides to the new step instead of jumping.
        let fraction = ui.ctx().animate_value_with_time(
            egui::Id::new("setup-step-progress"),
            (self.step + 1) as f32 / 3.0,
            if self.settings.animations { 0.35 } else { 0.0 },
        );
        let (track, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 4.0), Sense::hover());
        ui.painter().rect_filled(track, 2.0, palette.border);
        let filled = track.width() * fraction.clamp(0.0, 1.0);
        if filled > 1.0 {
            gradient_bar(
                ui,
                egui::Rect::from_min_max(
                    track.left_top(),
                    Pos2::new(track.left() + filled, track.bottom()),
                ),
                palette,
            );
        }
        ui.add_space(14.0);
    }

    fn appearance(&mut self, ui: &mut egui::Ui, palette: &theme::ThemePalette) {
        let pt = self.pt();
        card(
            ui,
            palette,
            if pt { "Aparência" } else { "Appearance" },
            if pt {
                "Veja o resultado antes de escolher. Tudo pode ser alterado depois."
            } else {
                "Preview each choice before committing. Everything can be changed later."
            },
            |ui| {
                ui.label(
                    RichText::new(if pt { "IDIOMA" } else { "LANGUAGE" })
                        .size(9.2)
                        .strong()
                        .color(palette.fg_faint),
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for lang in [Lang::En, Lang::Pt, Lang::Es] {
                        if choice_chip(
                            ui,
                            self.settings.lang == lang,
                            lang.label(),
                            palette,
                        )
                        .clicked()
                        {
                            self.settings.lang = lang;
                        }
                    }
                });
                ui.add_space(10.0);
                ui.label(
                    RichText::new(if pt { "TEMA" } else { "THEME" })
                        .size(9.2)
                        .strong()
                        .color(palette.fg_faint),
                );
                ui.add_space(4.0);
                let columns = 3usize;
                let gap = 8.0;
                let tile_w = ((ui.available_width() - gap * (columns as f32 - 1.0))
                    / columns as f32)
                    .max(120.0);
                let mut chosen: Option<String> = None;
                let names = theme::theme_names();
                egui::Grid::new("setup-theme-grid")
                    .num_columns(columns)
                    .spacing([gap, gap])
                    .show(ui, |ui| {
                        for (index, name) in names.iter().enumerate() {
                            let selected = self.settings.theme == *name;
                            let display = crate::i18n::theme_name(self.settings.lang, name);
                            let swatch = if *name == "Wallpaper" {
                                palette
                            } else {
                                self.theme_swatches
                                    .iter()
                                    .find(|(cached, _)| cached == name)
                                    .map(|(_, palette)| palette)
                                    .unwrap_or(palette)
                            };
                            if theme_tile(
                                ui,
                                &display,
                                swatch,
                                selected,
                                Vec2::new(tile_w, 42.0),
                            )
                            .clicked()
                            {
                                chosen = Some((*name).to_owned());
                            }
                            if (index + 1) % columns == 0 {
                                ui.end_row();
                            }
                        }
                    });
                if let Some(name) = chosen {
                    self.settings.theme = name;
                }
                ui.add_space(10.0);
                ui.label(
                    RichText::new(if pt { "FONTE" } else { "FONT" })
                        .size(9.2)
                        .strong()
                        .color(palette.fg_faint),
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for family in ["Inter", "System Mono", "Space Grotesk"] {
                        if choice_chip(
                            ui,
                            self.settings.font_family == family,
                            family,
                            palette,
                        )
                        .clicked()
                        {
                            self.settings.font_family = family.to_owned();
                        }
                    }
                });
                ui.add_space(12.0);
                self.preview(ui, palette);
                ui.add_space(10.0);
                ui.label(
                    RichText::new(if pt { "RENDERIZAÇÃO" } else { "RENDERING" })
                        .size(9.2)
                        .strong()
                        .color(palette.fg_faint),
                );
                ui.add_space(4.0);
                let tile_w = ((ui.available_width() - 8.0) / 2.0).max(140.0);
                ui.horizontal(|ui| {
                    if option_tile(
                        ui,
                        !self.settings.software_rendering,
                        if pt { "Hardware (recomendado)" } else { "Hardware (recommended)" },
                        if pt { "Placa de vídeo · Vulkan/OpenGL" } else { "GPU via Vulkan/OpenGL · fastest" },
                        palette,
                        Vec2::new(tile_w, 50.0),
                    )
                    .clicked()
                    {
                        self.settings.software_rendering = false;
                    }
                    if option_tile(
                        ui,
                        self.settings.software_rendering,
                        "Software",
                        if pt { "Mesa llvmpipe · mais lento" } else { "Mesa llvmpipe · slower" },
                        palette,
                        Vec2::new(tile_w, 50.0),
                    )
                    .clicked()
                    {
                        self.settings.software_rendering = true;
                    }
                });
            },
        );
    }

    fn preview(&self, ui: &mut egui::Ui, palette: &theme::ThemePalette) {
        let pt = self.pt();
        Frame::NONE
            .stroke(Stroke::new(1.0_f32, palette.border_strong))
            .corner_radius(10.0)
            .inner_margin(Margin::same(0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // Fake window chrome: traffic lights, the open file name and
                // the font family that the user picked.
                Frame::NONE
                    .fill(palette.titlebar)
                    .corner_radius(CornerRadius {
                        nw: 9,
                        ne: 9,
                        sw: 0,
                        se: 0,
                    })
                    .inner_margin(Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for color in [palette.error, palette.warning, palette.success] {
                                let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                ui.painter().circle_filled(dot.center(), 3.5, color);
                            }
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("hello.rs")
                                    .font(FontId::monospace(10.5))
                                    .color(palette.tab_fg),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(&self.settings.font_family)
                                        .size(9.6)
                                        .color(palette.fg_faint),
                                );
                            });
                        });
                    });
                Frame::NONE
                    .fill(palette.editor)
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("fn main() {")
                                .font(FontId::monospace(12.5))
                                .color(palette.syntax_keyword),
                        );
                        ui.label(
                            RichText::new("    println!(\"Hello, Kodemo!\");")
                                .font(FontId::monospace(12.5))
                                .color(palette.syntax_function),
                        );
                        ui.label(
                            RichText::new("}")
                                .font(FontId::monospace(12.5))
                                .color(palette.fg),
                        );
                        ui.add_space(5.0);
                        ui.label(
                            RichText::new(if pt {
                                "O rápido raposo marrom pula sobre o Kodemi."
                            } else {
                                "The quick brown fox jumps over Kodemi."
                            })
                            .font(FontId::proportional(12.0))
                            .color(palette.fg_muted),
                        );
                        ui.add_space(7.0);
                        ui.horizontal(|ui| {
                            Frame::NONE
                                .fill(palette.accent)
                                .corner_radius(6.0)
                                .inner_margin(Margin::symmetric(10, 4))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(if pt { "Executar" } else { "Run" })
                                            .size(10.5)
                                            .color(palette.accent_fg),
                                    );
                                });
                            Frame::NONE
                                .fill(palette.panel_alt)
                                .corner_radius(6.0)
                                .inner_margin(Margin::symmetric(10, 4))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(if pt { "Ajustes" } else { "Settings" })
                                            .size(10.5)
                                            .color(palette.fg_muted),
                                    );
                                });
                        });
                    });
                // Mini status bar: the selected theme name sits on the status color.
                Frame::NONE
                    .fill(palette.statusbar)
                    .corner_radius(CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: 9,
                        se: 9,
                    })
                    .inner_margin(Margin::symmetric(12, 5))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if pt { "Linha 2, Coluna 5" } else { "Ln 2, Col 5" })
                                    .size(9.6)
                                    .color(Color32::from_rgb(245, 247, 250)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(crate::i18n::theme_name(
                                        self.settings.lang,
                                        &self.settings.theme,
                                    ))
                                    .size(9.6)
                                    .color(Color32::from_rgb(245, 247, 250)),
                                );
                            });
                        });
                    });
            });
    }

    fn ai_step(&mut self, ui: &mut egui::Ui, palette: &theme::ThemePalette) {
        let pt = self.pt();
        card(
            ui,
            palette,
            if pt { "IA local opcional" } else { "Optional local AI" },
            if pt {
                "O Qwen roda neste computador. Nenhum código sai da máquina."
            } else {
                "Qwen runs on this machine. No code ever leaves your computer."
            },
            |ui| {
                let tile_w = ((ui.available_width() - 8.0) / 2.0).max(150.0);
                ui.horizontal(|ui| {
                    if option_tile(
                        ui,
                        self.settings.ai_enabled,
                        if pt { "Ativar IA local" } else { "Enable local AI" },
                        if pt {
                            "Sugestões fantasma e chat com Qwen 0.5B"
                        } else {
                            "Qwen 0.5B ghost text and chat"
                        },
                        palette,
                        Vec2::new(tile_w, 50.0),
                    )
                    .clicked()
                    {
                        self.settings.ai_enabled = true;
                    }
                    if option_tile(
                        ui,
                        !self.settings.ai_enabled,
                        if pt { "Pular por agora" } else { "Skip for now" },
                        if pt { "O editor funciona sem IA" } else { "The editor works without AI" },
                        palette,
                        Vec2::new(tile_w, 50.0),
                    )
                    .clicked()
                    {
                        self.settings.ai_enabled = false;
                    }
                });
                ui.add_space(10.0);
                ui.add_enabled_ui(self.settings.ai_enabled, |ui| {
                    ui.label(
                        RichText::new(if pt { "QUALIDADE DO MODELO" } else { "MODEL QUALITY" })
                            .size(9.2)
                            .strong()
                            .color(palette.fg_faint),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if option_tile(
                            ui,
                            self.settings.ai_model_quant == "q4_0",
                            "Q4_0",
                            if pt {
                                "≈ 390 MB · mais rápido em CPUs antigas"
                            } else {
                                "≈ 390 MB · fastest on old CPUs"
                            },
                            palette,
                            Vec2::new(tile_w, 46.0),
                        )
                        .clicked()
                        {
                            self.settings.ai_model_quant = "q4_0".to_owned();
                        }
                        if option_tile(
                            ui,
                            self.settings.ai_model_quant == "q4_k_m",
                            "Q4_K_M",
                            if pt {
                                "≈ 480 MB · respostas melhores"
                            } else {
                                "≈ 480 MB · better answers"
                            },
                            palette,
                            Vec2::new(tile_w, 46.0),
                        )
                        .clicked()
                        {
                            self.settings.ai_model_quant = "q4_k_m".to_owned();
                        }
                    });
                    ui.add_space(8.0);
                    if option_tile(
                        ui,
                        self.settings.instruct_chat,
                        if pt {
                            "Instalar também o modelo Instruct"
                        } else {
                            "Also install the Instruct model"
                        },
                        if pt {
                            "Chat no painel de IA · ≈ 450 MB extra"
                        } else {
                            "AI sidebar chat · ≈ 450 MB extra"
                        },
                        palette,
                        Vec2::new(ui.available_width(), 46.0),
                    )
                    .clicked()
                    {
                        self.settings.instruct_chat = !self.settings.instruct_chat;
                    }
                    ui.add_space(8.0);
                    // Live estimate: updating the cards updates this line.
                    let mb = estimated_download_mb(&self.settings);
                    Frame::NONE
                        .fill(theme::alpha(palette.accent, 20))
                        .corner_radius(8.0)
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(if pt {
                                    format!("Download estimado: ≈ {} MB", mb)
                                } else {
                                    format!("Estimated download: ≈ {} MB", mb)
                                })
                                .size(10.5)
                                .strong()
                                .color(palette.fg),
                            );
                        });
                    ui.add_space(8.0);
                    Frame::NONE
                        .fill(theme::alpha(palette.warning, 18))
                        .corner_radius(7.0)
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(if pt {
                                    "A IA local usa mais CPU e memória. O modelo fica na sua máquina e os downloads podem chegar a 500 MB por modelo."
                                } else {
                                    "Local AI uses more CPU and memory. The model stays on your machine, and downloads can be up to 500 MB per model."
                                })
                                .size(10.3)
                                .color(palette.warning),
                            );
                        });
                });
                if !self.settings.ai_enabled {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(if pt {
                            "Você pode ativar a IA local depois em Configurações → IA local."
                        } else {
                            "You can enable local AI later in Settings → Local AI."
                        })
                        .size(10.2)
                        .color(palette.fg_faint),
                    );
                }
            },
        );
        card(
            ui,
            palette,
            if pt { "Privacidade" } else { "Privacy" },
            "",
            |ui| {
                ui.label(
                    RichText::new(if pt {
                        "Sugestões e conversas são processadas por llama.cpp em localhost. Kodemo não envia seu código para um servidor."
                    } else {
                        "Suggestions and chat run through llama.cpp on localhost. Kodemo never sends your code to a server."
                    })
                    .size(10.8)
                    .color(palette.fg_muted),
                );
            },
        );
    }

    fn install_step(&mut self, ui: &mut egui::Ui, palette: &theme::ThemePalette) {
        let pt = self.pt();
        if !self.started {
            self.start_queue();
            self.started = true;
        }
        self.poll_job();
        let total = self.planned.len();
        let current_progress = self
            .current
            .as_ref()
            .map(|(_, job)| job.progress)
            .unwrap_or(0.0);
        let overall = if total == 0 {
            1.0
        } else {
            ((self.completed as f32
                + if self.current.is_some() { current_progress } else { 0.0 })
                / total as f32)
                .clamp(0.0, 1.0)
        };
        card(
            ui,
            palette,
            if pt { "Instalando" } else { "Installing" },
            if total == 0 && self.error.is_none() {
                if pt { "Tudo pronto." } else { "Everything is ready." }
            } else if pt {
                "Os downloads acontecem em segundo plano; você pode acompanhar o progresso aqui."
            } else {
                "Downloads run in the background; progress is shown here."
            },
            |ui| {
                if total == 0 && self.error.is_none() {
                    ui.label(
                        RichText::new(if pt {
                            "Nenhum download é necessário: os modelos e o runtime já estão instalados."
                        } else {
                            "No download is needed: the models and runtime are already installed."
                        })
                        .size(10.6)
                        .color(palette.fg_muted),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            if pt { "Pasta de modelos" } else { "Models folder" },
                            crate::settings::home_dir()
                                .join(".local/share/kodemo/models")
                                .display()
                        ))
                        .size(10.0)
                        .color(palette.fg_faint),
                    );
                } else {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if pt { "Progresso geral" } else { "Overall progress" })
                                .size(10.5)
                                .color(palette.fg_muted),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{} / {}", self.completed, total))
                                    .size(10.3)
                                    .strong()
                                    .color(palette.fg),
                            );
                        });
                    });
                    ui.add_space(5.0);
                    gradient_progress(ui, overall, palette);
                    ui.add_space(10.0);
                    // One row per planned task with a live status marker.
                    for (index, task) in self.planned.clone().iter().enumerate() {
                        let done = index < self.completed;
                        let running = index == self.completed && self.current.is_some();
                        let pending = !done && !running;
                        ui.horizontal(|ui| {
                            let (dot, _) =
                                ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                            let center = dot.center();
                            if done {
                                ui.painter().circle_filled(center, 7.0, palette.accent);
                                let stroke = Stroke::new(1.6_f32, palette.accent_fg);
                                ui.painter().line_segment(
                                    [
                                        center + Vec2::new(-3.2, 0.2),
                                        center + Vec2::new(-0.8, 2.6),
                                    ],
                                    stroke,
                                );
                                ui.painter().line_segment(
                                    [
                                        center + Vec2::new(-0.8, 2.6),
                                        center + Vec2::new(3.4, -2.4),
                                    ],
                                    stroke,
                                );
                            } else if running {
                                ui.painter().circle_stroke(
                                    center,
                                    6.5,
                                    Stroke::new(1.4_f32, palette.border_strong),
                                );
                                let phase = (ui.input(|i| i.time) * 2.4) as f32;
                                let angle = phase % std::f32::consts::TAU;
                                let end = center + Vec2::angled(angle) * 6.5;
                                ui.painter().line_segment(
                                    [center + Vec2::angled(angle - 1.0) * 6.5, end],
                                    Stroke::new(1.8_f32, palette.accent),
                                );
                                ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
                            } else {
                                ui.painter().circle_stroke(
                                    center,
                                    6.0,
                                    Stroke::new(1.2_f32, palette.border_strong),
                                );
                            }
                            let color = if done {
                                palette.fg_muted
                            } else if running {
                                palette.fg
                            } else {
                                palette.fg_faint
                            };
                            ui.label(
                                RichText::new(task_label(*task, pt))
                                    .size(10.8)
                                    .strong()
                                    .color(color),
                            );
                            if running {
                                if let Some((_, job)) = &self.current {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("{:.0}%", job.progress * 100.0))
                                                .size(10.0)
                                                .color(palette.accent),
                                        );
                                    });
                                }
                            }
                            let _ = pending;
                        });
                        ui.add_space(3.0);
                    }
                    if let Some((_, job)) = &self.current {
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(&job.message)
                                .size(10.0)
                                .color(palette.fg_muted),
                        );
                    }
                }
                if let Some(err) = &self.error {
                    ui.add_space(5.0);
                    ui.label(RichText::new(err).size(10.2).color(palette.error));
                }
            },
        );
        card(
            ui,
            palette,
            if pt { "Resumo" } else { "Summary" },
            "",
            |ui| {
                let rows = [
                    (
                        if pt { "Tema" } else { "Theme" },
                        self.settings.theme.clone(),
                    ),
                    (
                        if pt { "Fonte" } else { "Font" },
                        self.settings.font_family.clone(),
                    ),
                    (
                        "AI",
                        if self.settings.ai_enabled {
                            format!("Qwen 0.5B · {}", self.settings.ai_model_quant)
                        } else {
                            if pt { "desativada" } else { "off" }.to_owned()
                        },
                    ),
                    (
                        if pt { "Renderização" } else { "Rendering" },
                        if self.settings.software_rendering {
                            "Software".to_owned()
                        } else {
                            if pt { "Hardware" } else { "Hardware" }.to_owned()
                        },
                    ),
                    (
                        if pt { "Preview WebKit" } else { "WebKit preview" },
                        if pt { "instalado com o sistema" } else { "system package" }.to_owned(),
                    ),
                ];
                for (key, value) in rows {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(key)
                                .size(10.2)
                                .color(palette.fg_faint),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(value).size(10.5).color(palette.fg_muted));
                        });
                    });
                }
            },
        );
    }

    /// Draw the cached ambient glow. The texture is rebuilt only when the
    /// theme accent or the window size changes.
    fn paint_backdrop(&mut self, ui: &egui::Ui, palette: &theme::ThemePalette) {
        let rect = ui.max_rect();
        let key = (
            palette.accent,
            palette.info,
            rect.width().round().max(1.0) as u32,
            rect.height().round().max(1.0) as u32,
        );
        if self.backdrop_key != key || self.backdrop.is_none() {
            let image = backdrop_image(
                key.2 as f32,
                key.3 as f32,
                palette.accent,
                palette.info,
            );
            self.backdrop = Some(ui.ctx().load_texture(
                "kodemo-setup-backdrop",
                image,
                egui::TextureOptions::LINEAR,
            ));
            self.backdrop_key = key;
        }
        if let Some(texture) = &self.backdrop {
            let uv = egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
        }
    }

    fn start_queue(&mut self) {
        self.queue.clear();
        self.planned.clear();
        self.completed = 0;
        self.error = None;
        if !self.settings.ai_enabled {
            return;
        }
        if self.settings.find_llama_server().is_none() {
            self.queue.push_back(Task::Llama);
        }
        if self.settings.find_code_model().is_none() {
            self.queue.push_back(Task::CodeModel);
        }
        if self.settings.instruct_chat && self.settings.instruct_model().is_none() {
            self.queue.push_back(Task::InstructModel);
        }
        self.planned = self.queue.iter().copied().collect();
        self.start_next();
    }

    fn start_next(&mut self) {
        if self.current.is_some() {
            return;
        }
        let Some(task) = self.queue.pop_front() else {
            let _ = self.settings.save();
            return;
        };
        let job = match task {
            Task::Llama => installer::spawn_llama(),
            Task::CodeModel => {
                installer::spawn_model(&self.settings.ai_model_quant, false)
            }
            Task::InstructModel => {
                installer::spawn_model(&self.settings.ai_model_quant, true)
            }
        };
        self.current = Some((task, job));
    }

    fn poll_job(&mut self) {
        let Some((task, job)) = &mut self.current else {
            return;
        };
        job.poll();
        let Some(done) = job.done.clone() else {
            return;
        };
        let task = *task;
        self.current = None;
        match done {
            Ok(path) => {
                self.completed += 1;
                match task {
                Task::Llama => {
                    self.settings.ai_server_path = path.to_string_lossy().to_string();
                }
                Task::CodeModel => {
                    self.settings.ai_model_path = path.to_string_lossy().to_string();
                }
                Task::InstructModel => {
                    self.settings.instruct_chat = true;
                    self.settings.chat_model_path = path.to_string_lossy().to_string();
                }
                }
            }
            Err(err) => {
                self.error = Some(err);
                self.queue.clear();
            }
        }
        let _ = self.settings.save();
        self.start_next();
    }

    fn next_enabled(&self) -> bool {
        self.step < 2 && self.current.is_none()
    }

    fn footer(&mut self, ui: &mut egui::Ui, palette: &theme::ThemePalette) {
        ui.add_space(8.0);
        let (rule, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
        ui.painter().hline(
            rule.x_range(),
            rule.center().y,
            Stroke::new(1.0_f32, palette.border),
        );
        ui.add_space(8.0);
        let installed = self.current.is_none() && self.queue.is_empty();
        ui.horizontal(|ui| {
            if self.step > 0 && self.current.is_none() {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(if self.pt() { "Voltar" } else { "Back" })
                                .size(11.0),
                        )
                        .fill(palette.panel_alt)
                        .stroke(Stroke::new(1.0_f32, palette.border_strong))
                        .corner_radius(8.0)
                        .min_size(Vec2::new(label_width(ui, if self.pt() { "Voltar" } else { "Back" }, 11.0) + 34.0, 34.0)),
                    )
                    .clicked()
                {
                    self.step -= 1;
                    self.step_changed_at = std::time::Instant::now();
                    if self.step < 2 {
                        self.started = false;
                        self.queue.clear();
                        self.current = None;
                        self.planned.clear();
                        self.completed = 0;
                    }
                }
                ui.add_space(10.0);
            }
            let step_name = match self.step {
                0 => if self.pt() { "Aparência" } else { "Appearance" },
                1 => if self.pt() { "IA local" } else { "Local AI" },
                _ => if self.pt() { "Instalar" } else { "Install" },
            };
            ui.label(
                RichText::new(format!("{step_name} · {}/3", self.step + 1))
                    .size(10.2)
                    .color(palette.fg_faint),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can_finish = self.step == 2 && installed;
                if can_finish {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(if self.pt() { "Concluir" } else { "Finish" })
                                    .size(11.5)
                                    .color(palette.accent_fg),
                            )
                            .fill(palette.accent)
                            .corner_radius(6.0)
                            .min_size(Vec2::new(
                                label_width(ui, if self.pt() { "Concluir" } else { "Finish" }, 11.5) + 34.0,
                                34.0,
                            )),
                        )
                        .clicked()
                    {
                        self.settings.setup_complete = true;
                        let _ = self.settings.save();
                        self.finished.store(true, Ordering::Relaxed);
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                } else if self.next_enabled() && can_continue(self.step, &self.settings) {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(if self.pt() { "Continuar" } else { "Continue" })
                                    .size(11.5)
                                    .color(palette.accent_fg),
                            )
                            .fill(palette.accent)
                            .stroke(Stroke::new(1.0_f32, theme::alpha(Color32::WHITE, 55)))
                            .corner_radius(8.0)
                            .min_size(Vec2::new(
                                label_width(ui, if self.pt() { "Continuar" } else { "Continue" }, 11.5) + 38.0,
                                36.0,
                            )),
                        )
                        .clicked()
                    {
                        self.step += 1;
                        self.step_changed_at = std::time::Instant::now();
                        if self.step == 2 {
                            self.started = false;
                        }
                    }
                } else if self.step == 2 && !installed {
                    ui.add(egui::Spinner::new());
                }
            });
        });
        ui.add_space(12.0);
    }
}

/// Rasterize the soft ambient glow once into a small texture. It reproduces
/// the same 30 translucent circles the wizard used to paint every frame, but
/// as one textured quad the GPU can draw in a single pass.
fn backdrop_image(rect_w: f32, rect_h: f32, accent: Color32, info: Color32) -> egui::ColorImage {
    let width = ((rect_w / 4.0).ceil() as usize).clamp(24, 320);
    let height = ((rect_h / 4.0).ceil() as usize).clamp(24, 320);
    let mut pixels = vec![0.0f32; width * height * 4];
    let sx = rect_w / width as f32;
    let sy = rect_h / height as f32;
    let mut circles: Vec<(f32, f32, f32, Color32, u8)> = Vec::with_capacity(30);
    for index in 0..16 {
        let t = index as f32 / 15.0;
        circles.push((
            rect_w - 30.0,
            4.0,
            420.0 - t * 340.0,
            accent,
            (3.0 + t * 13.0) as u8,
        ));
    }
    for index in 0..14 {
        let t = index as f32 / 13.0;
        circles.push((
            20.0,
            rect_h - 10.0,
            360.0 - t * 290.0,
            info,
            (2.0 + t * 9.0) as u8,
        ));
    }
    for y in 0..height {
        let py = (y as f32 + 0.5) * sy;
        for x in 0..width {
            let px = (x as f32 + 0.5) * sx;
            let index = y * width + x;
            for &(cx, cy, radius, color, alpha) in &circles {
                let dx = px - cx;
                let dy = py - cy;
                if dx * dx + dy * dy <= radius * radius {
                    blend_pixel(&mut pixels, index, color, alpha);
                }
            }
        }
    }
    let bytes: Vec<u8> = pixels
        .iter()
        .map(|value| value.round().clamp(0.0, 255.0) as u8)
        .collect();
    egui::ColorImage::from_rgba_unmultiplied([width, height], &bytes)
}

fn blend_pixel(pixels: &mut [f32], index: usize, color: Color32, alpha: u8) {
    let sa = alpha as f32 / 255.0;
    let base = index * 4;
    let da = pixels[base + 3];
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0 {
        return;
    }
    let keep = da * (1.0 - sa);
    pixels[base] = (color.r() as f32 * sa + pixels[base] * keep) / out_a;
    pixels[base + 1] = (color.g() as f32 * sa + pixels[base + 1] * keep) / out_a;
    pixels[base + 2] = (color.b() as f32 * sa + pixels[base + 2] * keep) / out_a;
    pixels[base + 3] = out_a;
}

/// A thin multi-colour bar used for the step progress line.
fn gradient_bar(ui: &mut egui::Ui, rect: egui::Rect, palette: &theme::ThemePalette) {
    if rect.width() < 1.0 {
        return;
    }
    let segments = 48usize;
    for index in 0..segments {
        let t = index as f32 / segments as f32;
        let left = rect.left() + rect.width() * t;
        let right = rect.left() + rect.width() * (index + 1) as f32 / segments as f32;
        let color = if t < 0.5 {
            mix_color(palette.accent, palette.info, t * 2.0)
        } else {
            mix_color(palette.info, palette.success, (t - 0.5) * 2.0)
        };
        ui.painter().rect_filled(
            egui::Rect::from_min_max(
                egui::Pos2::new(left, rect.top()),
                egui::Pos2::new(right + 0.4, rect.bottom()),
            ),
            0.0,
            color,
        );
    }
}

/// Rounded selectable pill used for language and font choices.
fn choice_chip(
    ui: &mut egui::Ui,
    selected: bool,
    label: &str,
    palette: &theme::ThemePalette,
) -> egui::Response {
    let width = label_width(ui, label, 10.8) + 30.0;
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(10.8)
                .strong()
                .color(if selected {
                    palette.accent_fg
                } else {
                    palette.fg_muted
                }),
        )
        .fill(if selected {
            palette.accent
        } else {
            palette.panel_alt
        })
        .stroke(Stroke::new(
            1.0_f32,
            if selected {
                palette.accent
            } else {
                palette.border
            },
        ))
        .corner_radius(14.0)
        .min_size(Vec2::new(width, 28.0)),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Larger radio-style card with a title and one line of detail.
fn option_tile(
    ui: &mut egui::Ui,
    selected: bool,
    title: &str,
    hint: &str,
    palette: &theme::ThemePalette,
    size: Vec2,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let fill = if selected {
        mix_color(palette.panel_alt, palette.accent, 0.18)
    } else if response.hovered() {
        mix_color(palette.panel_alt, palette.accent, 0.08)
    } else {
        palette.panel_alt
    };
    let stroke = if selected {
        Stroke::new(1.5_f32, palette.accent)
    } else if response.hovered() {
        Stroke::new(1.0_f32, palette.border_strong)
    } else {
        Stroke::new(1.0_f32, palette.border)
    };
    ui.painter()
        .rect(rect, CornerRadius::same(9), fill, stroke, StrokeKind::Inside);
    let center = Pos2::new(rect.left() + 16.0, rect.center().y);
    ui.painter().circle_stroke(
        center,
        6.0,
        Stroke::new(
            1.4_f32,
            if selected {
                palette.accent
            } else {
                palette.fg_faint
            },
        ),
    );
    if selected {
        ui.painter().circle_filled(center, 3.0, palette.accent);
    }
    let text_x = rect.left() + 30.0;
    let title_y = if hint.is_empty() {
        rect.center().y
    } else {
        rect.center().y - 7.5
    };
    ui.painter().text(
        Pos2::new(text_x, title_y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(10.8),
        if selected {
            palette.fg
        } else {
            palette.fg_muted
        },
    );
    if !hint.is_empty() {
        ui.painter().text(
            Pos2::new(text_x, title_y + 14.0),
            Align2::LEFT_CENTER,
            hint,
            FontId::proportional(9.3),
            palette.fg_faint,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Clickable theme swatch: paints the candidate theme's own surfaces and
/// accent dots, so each option looks like a small preview of itself.
fn theme_tile(
    ui: &mut egui::Ui,
    label: &str,
    swatch: &theme::ThemePalette,
    selected: bool,
    size: Vec2,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let stroke = if selected {
        Stroke::new(1.6_f32, swatch.accent)
    } else if response.hovered() {
        Stroke::new(1.0_f32, swatch.border_strong)
    } else {
        Stroke::new(1.0_f32, swatch.border)
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(9),
        swatch.editor,
        stroke,
        StrokeKind::Inside,
    );
    let inner = rect.shrink2(Vec2::new(9.0, 6.0));
    let label = if label.chars().count() > 21 {
        format!("{}…", label.chars().take(20).collect::<String>())
    } else {
        label.to_owned()
    };
    ui.painter().text(
        Pos2::new(inner.left(), inner.top() + 1.0),
        Align2::LEFT_TOP,
        label,
        FontId::proportional(9.5),
        swatch.fg,
    );
    let mut x = inner.left() + 4.0;
    let y = inner.bottom() - 4.0;
    for color in [
        swatch.panel,
        swatch.accent,
        swatch.syntax_keyword,
        swatch.syntax_string,
        swatch.syntax_function,
    ] {
        ui.painter().circle_filled(Pos2::new(x, y), 3.1, color);
        x += 9.0;
    }
    if selected {
        ui.painter()
            .circle_filled(Pos2::new(inner.right() - 3.0, inner.top() + 4.0), 3.0, swatch.accent);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Rough download size for the current AI choices, in megabytes.
fn estimated_download_mb(settings: &Settings) -> u32 {
    if !settings.ai_enabled {
        return 0;
    }
    let code = if settings.ai_model_quant == "q4_k_m" {
        480
    } else {
        390
    };
    let mut total = 25 + code;
    if settings.instruct_chat {
        total += 450;
    }
    total
}

/// Width in points of a label at the given font size. Buttons size themselves
/// from this, so a longer translation gets a wider button instead of a clipped
/// one and a short label does not sit in a fixed box.
fn label_width(ui: &egui::Ui, label: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(size), Color32::WHITE)
        .size()
        .x
}

fn gradient_progress(ui: &mut egui::Ui, fraction: f32, palette: &theme::ThemePalette) {
    let width = ui.available_width().max(120.0);
    let (track, _) = ui.allocate_exact_size(Vec2::new(width, 14.0), egui::Sense::hover());
    ui.painter().rect_filled(track, 7.0, palette.panel_alt);
    let fraction = fraction.clamp(0.0, 1.0);
    let filled = track.width() * fraction;
    if filled > 0.5 {
        let segments = 64usize;
        for index in 0..segments {
            let t = index as f32 / segments as f32;
            let start = track.left() + filled * t;
            let end = track.left() + filled * (index + 1) as f32 / segments as f32;
            let color = if t < 0.5 {
                mix_color(palette.accent, palette.info, t * 2.0)
            } else {
                mix_color(palette.info, palette.success, (t - 0.5) * 2.0)
            };
            ui.painter().rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(start, track.top()),
                    egui::pos2(end + 0.5, track.bottom()),
                ),
                0.0,
                color,
            );
        }
    }
    ui.painter().text(
        track.center(),
        egui::Align2::CENTER_CENTER,
        format!("{:.0}%", fraction * 100.0),
        FontId::proportional(9.0),
        palette.fg,
    );
}

fn mix_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

fn card(
    ui: &mut egui::Ui,
    palette: &theme::ThemePalette,
    title: &str,
    hint: &str,
    body: impl FnOnce(&mut egui::Ui),
) {
    Frame::NONE
        .fill(palette.panel)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(12.0)
        .inner_margin(Margin::symmetric(18, 15))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).size(14.0).strong().color(palette.fg));
            if !hint.is_empty() {
                ui.label(RichText::new(hint).size(10.8).color(palette.fg_muted));
            }
            ui.add_space(10.0);
            body(ui);
        });
    ui.add_space(10.0);
}

fn can_continue(step: usize, settings: &Settings) -> bool {
    if step == 0 {
        !settings.theme.trim().is_empty() && !settings.font_family.trim().is_empty()
    } else {
        true
    }
}

fn task_label(task: Task, pt: bool) -> String {
    match task {
        Task::Llama => {
            if pt {
                "Instalando llama.cpp".to_owned()
            } else {
                "Installing llama.cpp".to_owned()
            }
        }
        Task::CodeModel => {
            if pt {
                "Baixando o modelo de código Qwen".to_owned()
            } else {
                "Downloading the Qwen code model".to_owned()
            }
        }
        Task::InstructModel => {
            if pt {
                "Baixando o modelo de conversa Instruct".to_owned()
            } else {
                "Downloading the Instruct chat model".to_owned()
            }
        }
    }
}

fn texture(
    ctx: &egui::Context,
    bytes: &[u8],
    name: &str,
) -> Option<egui::TextureHandle> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    Some(ctx.load_texture(
        name,
        color,
        egui::TextureOptions {
            magnification: egui::TextureFilter::Linear,
            minification: egui::TextureFilter::Linear,
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..Default::default()
        },
    ))
}

struct DoneApp {
    jump: Option<egui::TextureHandle>,
    opened: bool,
    error: Option<String>,
    started: std::time::Instant,
}

impl eframe::App for DoneApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let palette = Color32::from_rgb(11, 17, 32);
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(palette))
            .show(ctx, |ui| {
                ui.painter().rect_filled(ui.max_rect(), 0.0, palette);
                let time = self.started.elapsed().as_secs_f32();
                let screen = ui.max_rect();
                for index in 0..48 {
                    let seed = (index as f32 * 12.9898 + 78.233).sin() * 43758.5453;
                    let seed = seed - seed.floor();
                    let seed2 = (index as f32 * 39.346 + 11.135).sin() * 24634.6345;
                    let seed2 = seed2 - seed2.floor();
                    let x = screen.left() + seed * screen.width();
                    let y = screen.top() + seed2 * screen.height() * 0.82 + 28.0;
                    let twinkle = (time * 1.8 + index as f32 * 0.7).sin() * 0.5 + 0.5;
                    let radius = 1.0 + twinkle * 2.2;
                    let color = Color32::from_rgba_unmultiplied(
                        if index % 3 == 0 { 103 } else { 255 },
                        if index % 3 == 0 { 232 } else { 255 },
                        255,
                        (35.0 + twinkle * 170.0) as u8,
                    );
                    ui.painter().circle_filled(egui::pos2(x, y), radius, color);
                    if index % 9 == 0 {
                        let arm = radius * 2.4;
                        ui.painter().line_segment(
                            [egui::pos2(x - arm, y), egui::pos2(x + arm, y)],
                            Stroke::new(1.0_f32, color),
                        );
                        ui.painter().line_segment(
                            [egui::pos2(x, y - arm), egui::pos2(x, y + arm)],
                            Stroke::new(1.0_f32, color),
                        );
                    }
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(32));
                let width = (ctx.screen_rect().width() - 48.0).min(520.0).max(220.0);
                egui::Area::new(egui::Id::new("kodemo-done-content"))
                    .order(egui::Order::Foreground)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .show(ctx, |ui| {
                        ui.set_width(width);
                        ui.vertical_centered(|ui| {
                            if let Some(jump) = &self.jump {
                                ui.add(
                                    egui::Image::from_texture(jump)
                                        .fit_to_exact_size(Vec2::splat(220.0)),
                                );
                            }
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Your setup is done!")
                                    .font(theme::display_font(28.0))
                                    .color(Color32::WHITE),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Kodemi is ready to jump into your first project.",
                                )
                                .size(12.5)
                                .color(Color32::from_rgb(170, 184, 204)),
                            );
                            ui.add_space(18.0);
                            let button = egui::Button::new(
                                RichText::new("Open Kodemo")
                                    .size(13.0)
                                    .color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(12, 74, 110))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(14, 116, 144)))
                            .corner_radius(7.0)
                            .min_size(Vec2::new(170.0, 38.0));
                            if ui.add(button).clicked() && !self.opened {
                                match launch_kodemo() {
                                    Ok(()) => {
                                        self.opened = true;
                                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                    Err(err) => {
                                        self.error = Some(format!(
                                            "Could not open Kodemo: {err}. Start it from the menu instead."
                                        ));
                                    }
                                }
                            }
                            if let Some(error) = &self.error {
                                ui.add_space(8.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(error).size(11.0).color(Color32::from_rgb(
                                            248, 113, 113,
                                        )),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                    });
            });
    }
}

/// Start the real app detached from the setup process, so closing the setup
/// window (or its terminal) cannot take the editor down with it.
fn launch_kodemo() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut command = std::process::Command::new(exe);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    command.spawn().map(|_| ())
}

fn done_viewport() -> egui::ViewportBuilder {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Kodemo — setup complete")
        .with_inner_size([720.0, 520.0])
        .with_min_inner_size([420.0, 380.0])
        .with_resizable(true);
    if let Some(icon) = crate::window_icon() {
        viewport = viewport.with_icon(icon);
    }
    viewport
}

fn done_creator() -> eframe::AppCreator<'static> {
    Box::new(|cc| {
        theme::install_fonts(&cc.egui_ctx, 14.0, 13.0);
        Ok(Box::new(DoneApp {
            jump: texture(
                &cc.egui_ctx,
                include_bytes!("../assets/kodemi-jump.png"),
                "kodemi-jump",
            ),
            opened: false,
            error: None,
            started: std::time::Instant::now(),
        }))
    })
}

pub fn run_done() {
    crate::sound::play(crate::sound::Sound::Success);
    let mut options = eframe::NativeOptions {
        viewport: done_viewport(),
        ..Default::default()
    };
    let vulkan = crate::render::configure(&mut options, crate::render::software_env(), true);
    let result = eframe::run_native("Kodemo setup", options, done_creator());
    if result.is_err() && vulkan {
        let mut options = eframe::NativeOptions {
            viewport: done_viewport(),
            ..Default::default()
        };
        options.renderer = eframe::Renderer::Glow;
        let _ = eframe::run_native("Kodemo setup", options, done_creator());
    }
}
