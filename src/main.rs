//! Kodemo — a small native IDE written in Rust with egui.
//!
//! The application tries the hardware OpenGL path first. If the driver cannot
//! create a context, it relaunches itself with Mesa's software rasterizer so
//! old machines (like the Intel HD 2000 this was built on) still get a usable
//! IDE instead of a crash dialog.

mod ai;
mod ai_plan;
mod app;
mod assist;
mod explorer;
mod file_picker;
mod fs_util;
mod i18n;
mod icons;
mod installer;
mod native_picker;
mod php_server;
mod preview;
mod preview_server;
mod plugins;
mod render;
mod run;
mod settings;
mod setup_gui;
mod sound;
mod syntax;
mod system;
mod templates;
mod terminal;
mod theme;
mod util;
mod wallpaper;
mod webview;
mod welcome;

use app::KodemoApp;
use settings::Settings;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    // Return freed pages eagerly instead of keeping them in the process heap.
    std::env::set_var("MALLOC_TRIM_THRESHOLD_", "65536");
    std::env::set_var("MALLOC_MMAP_THRESHOLD_", "131072");
    // Keep glibc's per-thread arenas small; a desktop UI creates many short
    // lived worker threads and otherwise retains tens of megabytes of freed
    // heap in per-arena pools.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::mallopt(-8, 1); // M_ARENA_MAX = 1
        libc::mallopt(-1, 65536); // M_TRIM_THRESHOLD = 64 KiB
        libc::mallopt(-3, 131072); // M_MMAP_THRESHOLD = 128 KiB
    }
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return;
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("Kodemo {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // An environment choice always wins, so the OpenGL relaunch after a
    // failed Vulkan start can override a `--vulkan` argument on the command
    // line instead of looping back into Vulkan.
    if std::env::var_os(render::RENDERER_ENV).is_none() {
        if args.iter().any(|arg| arg == "--opengl" || arg == "--glow") {
            std::env::set_var(render::RENDERER_ENV, "opengl");
        }
        if args.iter().any(|arg| arg == "--vulkan") {
            std::env::set_var(render::RENDERER_ENV, "vulkan");
        }
    }
    if args.iter().any(|arg| arg == "--setup") {
        if args.iter().any(|arg| arg == "--tui") || !has_display() {
            setup_tui();
        } else {
            setup_gui::run();
        }
        return;
    }
    let mut settings = Settings::load();
    settings.normalize();
    if let Some(path) = args
        .iter()
        .skip(1)
        .map(PathBuf::from)
        .find(|path| path.is_dir())
    {
        settings.last_workspace = Some(path.to_string_lossy().to_string());
    }
    if args.iter().any(|arg| arg == "--apply-setup") {
        apply_setup(&args);
        return;
    }
    if let Some(index) = args.iter().position(|arg| arg == "--download-model") {
        let quant = args.get(index + 1).map(String::as_str).unwrap_or("q4_0");
        match ai::download_model_blocking(quant) {
            Ok(path) => {
                settings.ai_model_path = path.to_string_lossy().to_string();
                if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                    settings.ai_model = name.to_owned();
                }
                let _ = settings.save();
                println!("Kodemo: model installed at {}", path.display());
            }
            Err(err) => {
                eprintln!("Kodemo: {err}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(index) = args.iter().position(|arg| arg == "--download-instruct") {
        let quant = args.get(index + 1).map(String::as_str).unwrap_or("q4_0");
        match ai::download_instruct_model_blocking(quant) {
            Ok(path) => {
                settings.instruct_chat = true;
                settings.chat_model_path = path.to_string_lossy().to_string();
                let _ = settings.save();
                println!("Kodemo: chat model installed at {}", path.display());
            }
            Err(err) => {
                eprintln!("Kodemo: {err}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.iter().any(|arg| arg == "--setup-done") {
        sound::preload();
        setup_gui::run_done();
        return;
    }
    if !settings.setup_complete
        && has_display()
        && !args.iter().any(|arg| arg == "--no-setup")
    {
        if args.iter().any(|arg| arg == "--software") {
            std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
        }
        setup_gui::run();
        return;
    }
    let forced_software = args.iter().any(|arg| arg == "--software");
    let child = std::env::var_os("KODEMO_SOFTWARE_CHILD").is_some();
    let software = forced_software
        || child
        || settings.software_rendering
        || std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some();
    if software {
        std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
    }
    sound::preload();
    sound::set_enabled(settings.ui_sounds);

    // Pick a window that fits even when the window manager declines to
    // maximize the window (Xfce on small screens is known to do that).
    let (screen_width, screen_height) = screen_size().unwrap_or((1366, 768));
    let initial_width = (screen_width as f32 - 80.0).clamp(760.0, 1400.0);
    let initial_height = (screen_height as f32 - 140.0).clamp(480.0, 900.0);
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Kodemo")
        .with_app_id("kodemo")
        .with_inner_size([initial_width, initial_height])
        .with_min_inner_size([760.0, 480.0]);
    if settings.custom_titlebar {
        viewport = viewport.with_decorations(false);
    }
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }

    let mut options = eframe::NativeOptions {
        viewport,
        vsync: settings.vsync,
        // No MSAA, depth or stencil buffers: this UI is flat 2D, and asking
        // for those attachments made some Intel drivers pick a slower config
        // or fall back to llvmpipe.
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        // Always let the backend pick the best available config. In software
        // mode `LIBGL_ALWAYS_SOFTWARE=1` makes Mesa expose the llvmpipe
        // renderer; requesting `HardwareAcceleration::Off` here would instead
        // require a config flagged as non-accelerated, which Mesa often does
        // not expose.
        hardware_acceleration: eframe::HardwareAcceleration::Preferred,
        run_and_return: true,
        ..Default::default()
    };
    let used_vulkan = render::configure(&mut options, software, settings.vsync);

    let panic_message = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let panic_for_hook = panic_message.clone();
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        crate::sound::play(crate::sound::Sound::Crash);
        let message = format!("{info}");
        if let Ok(mut slot) = panic_for_hook.lock() {
            *slot = message.clone();
        }
        if let Some(home) = std::env::var_os("HOME") {
            let dir = std::path::PathBuf::from(home).join(".cache/kodemo");
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("crash.log"))
            {
                use std::io::Write;
                let _ = writeln!(file, "---\n{message}");
            }
        }
        default_hook(info);
    }));
    let app_settings = settings.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        eframe::run_native(
            "Kodemo",
            options,
            Box::new(move |cc| Ok(Box::new(KodemoApp::new(cc, app_settings, software)))),
        )
    }));

    match result {
        Ok(Ok(())) => {}
        Ok(Err(reason)) => {
            eprintln!(
                "Kodemo: {} rendering failed: {reason}",
                if used_vulkan { "Vulkan" } else { "OpenGL" }
            );
            if used_vulkan {
                eprintln!("Kodemo: retrying with OpenGL…");
                if render::relaunch_with_opengl() {
                    return;
                }
            }
            if !software && relaunch_software(&args) {
                eprintln!("Kodemo: relaunching with software OpenGL…");
                return;
            }
            eprintln!(
                "Kodemo: could not start. Try running with `--software` or installing a Mesa \
                 software renderer (libgl1-mesa-dri)."
            );
            run_error_window(&format!(
                "Kodemo could not open its window.\n\n{reason}\n\nTry `Kodemo --software`, or install libgl1-mesa-dri."
            ));
            std::process::exit(1);
        }
        Err(_) => {
            // A panic in application code is not a rendering failure. Restarting
            // in software mode would only hide it and could lose unsaved work.
            let message = panic_message
                .lock()
                .map(|value| value.clone())
                .unwrap_or_default();
            eprintln!("Kodemo: unexpected panic; exiting.\n{message}");
            run_error_window(&format!(
                "Kodemo stopped unexpectedly.\n\n{message}\n\nThe full log is in ~/.cache/kodemo."
            ));
            std::process::exit(101);
        }
    }
}

/// Truecolor ANSI, or plain text when stdout is redirected.
fn neon(code: &str, text: &str) -> String {
    if crate::i18n::ansi_enabled() {
        format!("{code}{text}{}", crate::i18n::RESET)
    } else {
        text.to_owned()
    }
}

fn print_help() {
    use crate::i18n::{NEON_BLUE, NEON_DIM, NEON_GREEN, NEON_PURPLE};
    let blue = |text: &str| neon(NEON_BLUE, text);
    let green = |text: &str| neon(NEON_GREEN, text);
    let purple = |text: &str| neon(NEON_PURPLE, text);
    let dim = |text: &str| neon(NEON_DIM, text);
    println!();
    println!(
        "   {}  {}  {}",
        purple("◆"),
        green("KODEMO"),
        dim(&format!("native IDE · v{}", env!("CARGO_PKG_VERSION")))
    );
    println!("   {}", purple("────────────────────────────────────"));
    println!();
    println!(
        "{}",
        dim("A native Rust IDE for modest machines: syntax highlighting, a terminal,")
    );
    println!(
        "{}",
        dim("a live web preview, optional local-AI ghost text and sidebar chat.")
    );
    println!();
    println!("  {}", blue("USAGE"));
    println!("    {} {}", green("kodemo"), dim("[FOLDER] [OPTIONS]"));
    println!();
    println!("  {}", blue("ARGUMENTS"));
    println!(
        "    {}  {}",
        green("FOLDER"),
        dim("Folder to open as the workspace")
    );
    println!();
    println!("  {}", blue("OPTIONS"));
    for (flag, text) in [
        ("-h, --help", "Show this help and exit"),
        ("-V, --version", "Print the version and exit"),
        ("--software", "Force Mesa software OpenGL rendering"),
        ("--vulkan", "Use the Vulkan renderer when a driver exists"),
        ("--opengl", "Use the OpenGL renderer (default fallback)"),
        ("--no-setup", "Skip the first-run setup wizard"),
        ("--setup", "Open the graphical setup wizard"),
        ("--setup --tui", "Run setup in the terminal instead"),
        ("--setup-done", "Show the “Your setup is done!” window"),
        ("--apply-setup ...", "Save installer choices without prompting"),
        ("--download-model [q4_0|q4_k_m]", "Install the Coder Base model"),
        ("--download-instruct [q4_0|q4_k_m]", "Install the Instruct chat model"),
    ] {
        println!("    {}{}", green(&format!("{flag:<34}")), dim(text));
    }
    println!();
    println!("  {}", blue("FILES"));
    println!(
        "    {}{}",
        green(&format!("{:<11}", "Settings")),
        dim(&Settings::path().display().to_string())
    );
    println!(
        "    {}{}",
        green(&format!("{:<11}", "Models")),
        dim("~/.local/share/kodemo/models")
    );
    println!("    {}{}", green(&format!("{:<11}", "Cache")), dim("~/.cache/kodemo"));
    println!();
    println!("  {}", blue("SHORTCUTS"));
    for (keys, text) in [
        ("Ctrl+S", "save"),
        ("Ctrl+P", "quick open"),
        ("Ctrl+Shift+P", "commands"),
        ("Ctrl+`", "terminal"),
        ("F5", "reload preview"),
        ("Tab", "accept ghost text"),
        ("Ctrl+Shift+G", "review the whole file"),
        ("Ctrl+= / Ctrl+-", "zoom the editor"),
    ] {
        println!("    {}{}", purple(&format!("{keys:<18}")), dim(text));
    }
    println!();
    println!(
        "  {}\n",
        dim("The system application is installed as Kodemo; the shell command is kodemo.")
    );
}

fn setup_tui() {
    use std::io::{self, Write};
    use crate::i18n::{NEON_BLUE, NEON_DIM, NEON_GREEN, NEON_PURPLE};
    let mut settings = Settings::load();
    println!();
    println!("   {}  {}", neon(NEON_PURPLE, "KODEMO"), neon(NEON_BLUE, "setup (text mode)"));
    println!();
    let ask = |label: &str, default: &str| -> String {
        print!(
            "{} {}\n{}",
            neon(NEON_GREEN, "›"),
            neon(NEON_BLUE, label),
            neon(NEON_DIM, &format!("  [{default}]: "))
        );
        let _ = io::stdout().flush();
        let mut value = String::new();
        let _ = io::stdin().read_line(&mut value);
        let value = value.trim().to_owned();
        if value.is_empty() { default.to_owned() } else { value }
    };
    let lang = ask(
        "Language / Idioma / Lengua (en/pt/es)",
        if settings.lang.is_pt() {
            "pt"
        } else if settings.lang.is_es() {
            "es"
        } else {
            "en"
        },
    );
    settings.lang = parse_lang(&lang);
    let theme = ask("Theme (Kodemo Dark / Kodemo Light / AMOLED Black)", &settings.theme);
    if crate::theme::theme_names().contains(&theme.as_str()) {
        settings.theme = theme;
    }
    let font = ask("Font family (Inter / System Mono / Space Grotesk)", &settings.font_family);
    if matches!(font.as_str(), "Inter" | "System Mono" | "Space Grotesk") {
        settings.font_family = font;
    }
    let render = ask("Rendering (hardware/software)", if settings.software_rendering { "software" } else { "hardware" });
    settings.software_rendering = render.starts_with("soft");
    let ai = ask("Install local AI ghost text? (yes/no)", if settings.ai_enabled { "yes" } else { "no" });
    settings.ai_enabled = !ai.starts_with('n');
    let quant = ask("Model quality (q4_0/q4_k_m)", &settings.ai_model_quant);
    settings.ai_model_quant = if quant == "q4_k_m" { "q4_k_m" } else { "q4_0" }.to_owned();
    let chat = ask("Also install the optional Instruct chat model? (yes/no)", "no");
    let _ = settings.save();
    if settings.ai_enabled {
        println!("{}", neon(NEON_BLUE, "Downloading the code model…"));
        match ai::download_model_blocking(&settings.ai_model_quant) {
            Ok(path) => {
                settings.ai_model_path = path.to_string_lossy().to_string();
                let _ = settings.save();
            }
            Err(err) => eprintln!("Kodemo: {err}"),
        }
    }
    if chat.starts_with('y') {
        println!("{}", neon(NEON_BLUE, "Downloading the Instruct chat model…"));
        match ai::download_instruct_model_blocking(&settings.ai_model_quant) {
            Ok(_) => {}
            Err(err) => eprintln!("Kodemo: {err}"),
        }
    }
    println!(
        "\n{} {}",
        neon(NEON_GREEN, "✔ Setup saved to"),
        neon(NEON_PURPLE, &Settings::path().display().to_string())
    );
}

fn parse_lang(value: &str) -> crate::settings::Lang {
    use crate::settings::Lang;
    let value = value.to_ascii_lowercase();
    if value.starts_with("pt") {
        Lang::Pt
    } else if value.starts_with("es") {
        Lang::Es
    } else {
        Lang::En
    }
}

fn relaunch_software(args: &[String]) -> bool {
    if std::env::var_os("KODEMO_SOFTWARE_CHILD").is_some() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    Command::new(exe)
        .args(args.iter().skip(1))
        .env("LIBGL_ALWAYS_SOFTWARE", "1")
        .env("KODEMO_SOFTWARE_CHILD", "1")
        .spawn()
        .is_ok()
}

/// Screen size in pixels, used to avoid opening a window taller than the
/// display on small laptops.
fn screen_size() -> Option<(i32, i32)> {
    let xlib = x11_dl::xlib::Xlib::open().ok()?;
    unsafe {
        let display = (xlib.XOpenDisplay)(std::ptr::null());
        if display.is_null() {
            return None;
        }
        let screen = (xlib.XDefaultScreen)(display);
        let width = (xlib.XDisplayWidth)(display, screen);
        let height = (xlib.XDisplayHeight)(display, screen);
        (xlib.XCloseDisplay)(display);
        (width > 0 && height > 0).then_some((width, height))
    }
}

/// `kodemo --apply-setup ...` is called by the .deb post-install script. It
/// writes the choices made in the installer into the invoking user's settings
/// without opening a window.
fn apply_setup(args: &[String]) {
    let value = |flag: &str| {
        args.iter()
            .position(|arg| arg == flag)
            .and_then(|index| args.get(index + 1))
            .cloned()
    };
    let mut settings = Settings::load();
    if let Some(theme) = value("--theme") {
        if crate::theme::theme_names().contains(&theme.as_str()) {
            settings.theme = theme.clone();
            settings.dark_mode = !theme.to_ascii_lowercase().contains("light");
        }
    }
    if let Some(render) = value("--render") {
        settings.software_rendering = render == "software";
    }
    if let Some(ai) = value("--ai") {
        settings.ai_enabled = ai != "off";
    }
    if let Some(instruct) = value("--instruct") {
        settings.instruct_chat = instruct != "off";
    }
    if let Some(webkit) = value("--webkit") {
        settings.preview_auto_start = webkit != "off";
    }
    if let Some(quant) = value("--quant") {
        settings.ai_model_quant = if quant == "q4_k_m" { "q4_k_m" } else { "q4_0" }.to_owned();
    }
    if let Some(font) = value("--font") {
        if matches!(font.as_str(), "Inter" | "System Mono" | "Space Grotesk") {
            settings.font_family = font;
        }
    }
    if let Some(lang) = value("--lang") {
        settings.lang = parse_lang(&lang);
    }
    if let Some(model) = settings.find_code_model() {
        settings.ai_model_path = model.to_string_lossy().to_string();
    }
    match settings.save() {
        Ok(()) => println!("Kodemo: setup saved to {}", Settings::path().display()),
        Err(err) => eprintln!("Kodemo: could not save settings: {err}"),
    }
}

struct ErrorApp {
    message: String,
    art: Option<eframe::egui::TextureHandle>,
}

impl eframe::App for ErrorApp {
    fn update(&mut self, ctx: &eframe::egui::Context, _frame: &mut eframe::Frame) {
        use eframe::egui::{self, Color32, RichText};
        let bg = Color32::from_rgb(12, 8, 12);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(bg).inner_margin(22))
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    if let Some(art) = &self.art {
                        ui.add(egui::Image::from_texture(art).fit_to_exact_size(egui::vec2(160.0, 160.0)));
                    }
                    ui.label(
                        RichText::new("Kodemo hit a problem")
                            .font(crate::theme::display_font(25.0))
                            .color(Color32::WHITE),
                    );
                    ui.add_space(6.0);
                });
                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    ui.label(
                        RichText::new(&self.message)
                            .font(egui::FontId::monospace(11.5))
                            .color(Color32::from_rgb(255, 105, 105)),
                    );
                });
                ui.add_space(10.0);
                if ui
                    .add(
                        egui::Button::new(RichText::new("Close").color(Color32::from_rgb(20, 8, 8)))
                            .fill(Color32::from_rgb(240, 120, 120))
                            .corner_radius(5.0),
                    )
                    .clicked()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
    }
}

/// Whether a window server is reachable. A Wayland-only session may have no
/// `DISPLAY` at all now that eframe talks to the compositor directly, so
/// checking X11 alone would send those users to the text installer.
fn has_display() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty())
        || std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty())
}

fn run_error_window(message: &str) {
    if !has_display() {
        return;
    }
    let message = message.to_owned();
    let mut options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Kodemo — error")
            .with_inner_size([560.0, 500.0])
            .with_resizable(true),
        ..Default::default()
    };
    // The error window is the last-resort surface: always use plain OpenGL.
    options.renderer = eframe::Renderer::Glow;
    let _ = eframe::run_native(
        "Kodemo error",
        options,
        Box::new(move |cc| {
            crate::theme::install_fonts(&cc.egui_ctx, 14.0, 13.0);
            // Native 942x1670 pixels: no thumbnail, so the mascot keeps every
            // pixel, colour and its sharpness; the mipmaps smooth the downscale.
            let art = image::load_from_memory(include_bytes!("../assets/kodemi-error.png"))
                .ok()
                .map(|image| {
                    let image = image.to_rgba8();
                    let size = [image.width() as usize, image.height() as usize];
                    eframe::egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw())
                })
                .map(|color| {
                    cc.egui_ctx.load_texture(
                        "kodemi-error",
                        color,
                        eframe::egui::TextureOptions {
                            magnification: eframe::egui::TextureFilter::Linear,
                            minification: eframe::egui::TextureFilter::Linear,
                            mipmap_mode: Some(eframe::egui::TextureFilter::Linear),
                            ..Default::default()
                        },
                    )
                });
            Ok(Box::new(ErrorApp {
                message: message.clone(),
                art,
            }))
        }),
    );
}

/// Rasterized from `assets/icon.svg`; X11 window icons are pixel buffers.
fn window_icon() -> Option<eframe::egui::IconData> {
    let image = image::load_from_memory(include_bytes!("../assets/kodemo-icon.png")).ok()?;
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some(eframe::egui::IconData {
        rgba: rgba.into_raw(),
        width,
        height,
    })
}
