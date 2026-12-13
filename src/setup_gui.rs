//! Modern, responsive first-run wizard.
//!
//! The installer is only a settings editor plus a queue of user-local
//! downloads. It never needs root, and every step can be revisited.

use crate::installer::{self, InstallJob};
use crate::settings::{Lang, Settings};
use crate::theme;
use eframe::egui::{
    self, Align, Color32, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke, Vec2,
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
}

pub fn run() {
    let settings = Settings::load();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Kodemo — setup")
            .with_inner_size([900.0, 680.0])
            .with_min_inner_size([680.0, 560.0])
            .with_resizable(true),
        ..Default::default()
    };
    let finished = Arc::new(AtomicBool::new(false));
    let finished_for_window = finished.clone();
    let _ = eframe::run_native(
        "Kodemo setup",
        options,
        Box::new(move |cc| {
            theme::install_fonts_with_family(
                &cc.egui_ctx,
                settings.font_size,
                settings.font_size * 0.92,
                &settings.font_family,
            );
            Ok(Box::new(SetupApp {
                settings,
                step: 0,
                finished: finished_for_window,
                queue: VecDeque::new(),
                current: None,
                error: None,
                started: false,
                step_changed_at: std::time::Instant::now(),
            }))
        }),
    );
    if finished.load(Ordering::Relaxed) {
        run_done();
    }
}

impl eframe::App for SetupApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let palette = theme::resolve(&self.settings);
        if self.current.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(palette.bg))
            .show(ctx, |ui| {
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
                                .id_salt("setup-scroll")
                                .max_height(body_height)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    // Fade each step in instead of swapping
                                    // cards abruptly.
                                    let elapsed = self.step_changed_at.elapsed().as_secs_f32();
                                    if elapsed < 0.2 {
                                        ui.set_opacity((elapsed / 0.2).clamp(0.0, 1.0));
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
        ui.add_space(22.0);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, 10.0, theme::alpha(palette.accent, 30));
            crate::icons::draw_logo_mark(ui.painter(), rect.shrink(8.0), palette.accent);
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("Kodemo")
                        .font(theme::display_font(24.0))
                        .color(palette.fg),
                );
                ui.label(
                    RichText::new(if self.pt() {
                        "Configuração inicial"
                    } else {
                        "First-run setup"
                    })
                    .size(11.5)
                    .color(palette.fg_muted),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{}/3", self.step + 1))
                        .size(11.0)
                        .color(palette.fg_faint),
                );
                ui.add_space(5.0);
                for index in (0..3).rev() {
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                    let active = index <= self.step;
                    ui.painter().circle_filled(
                        dot.center(),
                        if index == self.step { 4.0 } else { 3.0 },
                        if active {
                            palette.accent
                        } else {
                            palette.border_strong
                        },
                    );
                }
            });
        });
        ui.add_space(16.0);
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
                ui.horizontal_wrapped(|ui| {
                    for lang in [Lang::En, Lang::Pt, Lang::Es] {
                        ui.selectable_value(
                            &mut self.settings.lang,
                            lang,
                            lang.label(),
                        );
                    }
                    ui.add_space(16.0);
                    for family in ["Inter", "System Mono", "Space Grotesk"] {
                        ui.selectable_value(
                            &mut self.settings.font_family,
                            family.to_owned(),
                            family,
                        );
                    }
                });
                ui.add_space(10.0);
                egui::ComboBox::from_id_salt("setup-theme")
                    .selected_text(&self.settings.theme)
                    .width(260.0)
                    .show_ui(ui, |ui| {
                        for name in theme::theme_names() {
                            ui.selectable_value(
                                &mut self.settings.theme,
                                (*name).to_owned(),
                                *name,
                            );
                        }
                    });
                ui.add_space(12.0);
                self.preview(ui);
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(if pt { "Renderização:" } else { "Rendering:" })
                            .size(10.5)
                            .color(palette.fg_muted),
                    );
                    ui.selectable_value(
                        &mut self.settings.software_rendering,
                        false,
                        if pt { "Hardware (recomendado)" } else { "Hardware (recommended)" },
                    );
                    ui.selectable_value(
                        &mut self.settings.software_rendering,
                        true,
                        "Software",
                    );
                });
            },
        );
    }

    fn preview(&self, ui: &mut egui::Ui) {
        let palette = theme::resolve(&self.settings);
        Frame::NONE
            .fill(palette.editor)
            .stroke(Stroke::new(1.0_f32, palette.border_strong))
            .corner_radius(9.0)
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, palette.accent);
                    ui.label(
                        RichText::new("hello.rs")
                            .font(FontId::monospace(11.0))
                            .color(palette.fg_muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(&self.settings.font_family)
                                .size(9.8)
                                .color(palette.fg_faint),
                        );
                    });
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new("The quick brown fox jumps over Kodemi.")
                        .font(FontId::proportional(12.5))
                        .color(palette.fg_muted),
                );
                ui.add_space(4.0);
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
                ui.add_space(7.0);
                ui.horizontal(|ui| {
                    Frame::NONE
                        .fill(palette.accent)
                        .corner_radius(5.0)
                        .inner_margin(Margin::symmetric(9, 4))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(if self.pt() { "Executar" } else { "Run" })
                                    .size(10.5)
                                    .color(palette.accent_fg),
                            );
                        });
                    Frame::NONE
                        .fill(palette.panel_alt)
                        .corner_radius(5.0)
                        .inner_margin(Margin::symmetric(9, 4))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Settings")
                                    .size(10.5)
                                    .color(palette.fg_muted),
                            );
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
                theme::checkbox(
                    ui,
                    &mut self.settings.ai_enabled,
                    if pt {
                        "Instalar Qwen 2.5 Coder 0.5B e ativar sugestões"
                    } else {
                        "Install Qwen 2.5 Coder 0.5B and enable suggestions"
                    },
                    palette,
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(if pt { "Qualidade:" } else { "Quality:" })
                            .size(10.5)
                            .color(palette.fg_muted),
                    );
                    ui.selectable_value(
                        &mut self.settings.ai_model_quant,
                        "q4_0".to_owned(),
                        "Q4_0 · smaller",
                    );
                    ui.selectable_value(
                        &mut self.settings.ai_model_quant,
                        "q4_k_m".to_owned(),
                        "Q4_K_M · better",
                    );
                });
                theme::checkbox(
                    ui,
                    &mut self.settings.instruct_chat,
                    if pt {
                        "Também instalar o modelo Instruct para o chat"
                    } else {
                        "Also install the Instruct chat model"
                    },
                    palette,
                );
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
        let total = self.queue.len() + usize::from(self.current.is_some());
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
                if let Some((task, job)) = &self.current {
                    ui.label(
                        RichText::new(task_label(*task, pt))
                            .size(11.0)
                            .strong()
                            .color(palette.fg),
                    );
                    ui.add_space(6.0);
                    gradient_progress(ui, job.progress, palette);
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new(&job.message)
                            .size(10.2)
                            .color(palette.fg_muted),
                    );
                } else if total > 0 {
                    ui.add(egui::Spinner::new());
                } else {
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

    fn start_queue(&mut self) {
        self.queue.clear();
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
            Ok(path) => match task {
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
            },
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
                        .min_size(Vec2::new(96.0, 34.0)),
                    )
                    .clicked()
                {
                    self.step -= 1;
                    self.step_changed_at = std::time::Instant::now();
                    if self.step < 2 {
                        self.started = false;
                        self.queue.clear();
                        self.current = None;
                    }
                }
            }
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
                            .min_size(Vec2::new(130.0, 34.0)),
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
                            .min_size(Vec2::new(134.0, 36.0)),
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
    Some(ctx.load_texture(name, color, egui::TextureOptions::LINEAR))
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

pub fn run_done() {
    crate::sound::play(crate::sound::Sound::Success);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Kodemo — setup complete")
            .with_inner_size([720.0, 520.0])
            .with_min_inner_size([420.0, 380.0])
            .with_resizable(true),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Kodemo setup",
        options,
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
        }),
    );
}
