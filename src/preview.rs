//! Floating previews for image, SVG, video and audio files.
//!
//! Frames are decoded on a short-lived worker thread and cached as a GPU
//! texture, so hovering a large asset never blocks the UI. SVG and video
//! frames are rasterized with ffmpeg (already used by the live preview) and
//! audio starts through mpv/ffplay with a very small startup buffer.

use crate::i18n::t;
use crate::icons::{self, Icon};
use crate::settings::Lang;
use crate::theme::{self, ThemePalette};
use eframe::egui::{
    self, Color32, Id, Margin, Order, Pos2, Rect, RichText, Stroke, Vec2,
};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const IMAGE_DELAY: Duration = Duration::from_millis(170);
const AUDIO_DELAY: Duration = Duration::from_millis(25);
const IMAGE_BOX: Vec2 = Vec2::new(320.0, 240.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Image,
    Svg,
    Video,
    Audio,
}

pub fn kind_for(path: &Path) -> Option<Kind> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff" => {
            Some(Kind::Image)
        }
        "svg" | "svgz" => Some(Kind::Svg),
        "mp4" | "m4v" | "mkv" | "webm" | "avi" | "mov" | "ogv" | "mpg" | "mpeg" | "wmv"
        | "flv" | "3gp" => Some(Kind::Video),
        "mp3" | "wav" | "ogg" | "oga" | "flac" | "m4a" | "aac" | "opus" => Some(Kind::Audio),
        _ => None,
    }
}

struct CachedImage {
    path: PathBuf,
    modified: Option<SystemTime>,
    texture: egui::TextureHandle,
    size: Vec2,
    original: Vec2,
    kind: Kind,
}

struct PendingImage {
    path: PathBuf,
    rx: Receiver<Result<DecodedImage, String>>,
}

struct DecodedImage {
    pixels: Vec<u8>,
    width: usize,
    height: usize,
    original_width: usize,
    original_height: usize,
    modified: Option<SystemTime>,
}

struct AudioPreview {
    path: PathBuf,
    child: Child,
}

struct VideoPlayback {
    path: PathBuf,
    width: u32,
    height: u32,
    original_width: usize,
    original_height: usize,
    rx: Receiver<Vec<u8>>,
    stop: Arc<AtomicBool>,
}

pub struct HoverPreview {
    target: Option<PathBuf>,
    since: Option<Instant>,
    image: Option<CachedImage>,
    pending: Option<PendingImage>,
    image_error: Option<PathBuf>,
    audio: Option<AudioPreview>,
    audio_failed: Option<PathBuf>,
    audio_done: Option<PathBuf>,
    video: Option<VideoPlayback>,
}

impl Default for HoverPreview {
    fn default() -> Self {
        Self {
            target: None,
            since: None,
            image: None,
            pending: None,
            image_error: None,
            audio: None,
            audio_failed: None,
            audio_done: None,
            video: None,
        }
    }
}

impl Drop for HoverPreview {
    fn drop(&mut self) {
        self.stop_audio();
        self.stop_video();
    }
}

impl HoverPreview {
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        target: Option<(PathBuf, Rect)>,
        enabled: bool,
        audio_enabled: bool,
        lang: Lang,
        palette: &ThemePalette,
        wallpaper: &mut Option<crate::wallpaper::Wallpaper>,
        blur: u8,
        opacity: u8,
    ) {
        let target = if enabled {
            target.filter(|(path, _)| kind_for(path).is_some())
        } else {
            None
        };
        let target_path = target.as_ref().map(|(path, _)| path.clone());
        if target_path != self.target {
            self.stop_audio();
            self.stop_video();
            self.since = None;
            self.image_error = None;
            self.target = target_path;
        }
        let Some((path, row)) = target else {
            self.stop_audio();
            self.stop_video();
            return;
        };
        let Some(kind) = kind_for(&path) else {
            return;
        };
        let since = *self.since.get_or_insert_with(Instant::now);
        let waited = since.elapsed();
        let needed = match kind {
            Kind::Audio => AUDIO_DELAY,
            _ => IMAGE_DELAY,
        };
        if waited < needed {
            ctx.request_repaint_after(needed - waited + Duration::from_millis(12));
            return;
        }

        match kind {
            Kind::Audio => {
                let playing =
                    self.audio.as_ref().map(|a| a.path.as_path()) == Some(path.as_path());
                if audio_enabled
                    && !playing
                    && self.audio_failed.as_deref() != Some(path.as_path())
                    && self.audio_done.as_deref() != Some(path.as_path())
                {
                    self.ensure_audio(&path);
                }
                self.show_audio(ctx, &path, row, lang, palette, audio_enabled, wallpaper, blur, opacity);
            }
            _ => {
                self.poll_image(ctx);
                self.ensure_image(ctx, &path, kind);
                if kind == Kind::Video {
                    self.ensure_video(ctx, &path);
                    self.poll_video(ctx);
                    if audio_enabled
                        && self.audio_failed.as_deref() != Some(path.as_path())
                        && self.audio_done.as_deref() != Some(path.as_path())
                    {
                        self.ensure_audio(&path);
                    }
                }
                if let Some(pending) = &self.pending {
                    if pending.path == path {
                        ctx.request_repaint_after(Duration::from_millis(60));
                    }
                }
                self.show_image(ctx, &path, row, lang, palette, kind, wallpaper, blur, opacity);
            }
        }
        self.reap_audio();
    }

    fn video_sample_active(&self, path: &Path) -> bool {
        self.audio.as_ref().map(|audio| audio.path.as_path()) == Some(path)
    }

    fn poll_image(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending else {
            return;
        };
        let Ok(result) = pending.rx.try_recv() else {
            return;
        };
        let path = pending.path.clone();
        self.pending = None;
        match result {
            Ok(image) => {
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [image.width, image.height],
                    &image.pixels,
                );
                let texture = ctx.load_texture(
                    format!("kodemo-hover:{}", path.display()),
                    color,
                    egui::TextureOptions::LINEAR,
                );
                let kind = kind_for(&path).unwrap_or(Kind::Image);
                self.image = Some(CachedImage {
                    path,
                    modified: image.modified,
                    size: Vec2::new(image.width as f32, image.height as f32),
                    original: Vec2::new(
                        image.original_width as f32,
                        image.original_height as f32,
                    ),
                    texture,
                    kind,
                });
                self.image_error = None;
            }
            Err(_) => self.image_error = Some(path),
        }
    }

    fn ensure_image(&mut self, ctx: &egui::Context, path: &Path, kind: Kind) {
        let modified = fs::metadata(path).ok().and_then(|m| m.modified().ok());
        if let Some(cache) = &self.image {
            if cache.path == path && cache.modified == modified && cache.kind == kind {
                return;
            }
        }
        if self.image_error.as_deref() == Some(path) {
            return;
        }
        if let Some(pending) = &self.pending {
            if pending.path == path {
                return;
            }
        }
        let (tx, rx) = channel();
        let load_path = path.to_path_buf();
        let thread_path = load_path.clone();
        std::thread::Builder::new()
            .name("kodemo-image-preview".to_owned())
            .spawn(move || {
                let result = decode_preview(&thread_path, kind);
                let _ = tx.send(result);
            })
            .ok();
        self.pending = Some(PendingImage { path: load_path, rx });
        ctx.request_repaint_after(Duration::from_millis(30));
    }

    fn show_image(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        row: Rect,
        lang: Lang,
        palette: &ThemePalette,
        kind: Kind,
        wallpaper: &mut Option<crate::wallpaper::Wallpaper>,
        blur: u8,
        opacity: u8,
    ) {
        let cached = self
            .image
            .as_ref()
            .filter(|image| image.path == path)
            .map(|image| {
                (
                    image.texture.id(),
                    image.size,
                    image.original,
                    image.kind,
                )
            });
        let loading = self.pending.as_ref().map(|p| p.path == path).unwrap_or(false);
        let failed = self.image_error.as_deref() == Some(path);
        let (width, height) = match cached {
            Some((_, size, _, _)) => {
                let scale = (size.x / IMAGE_BOX.x).max(size.y / IMAGE_BOX.y).max(1.0);
                let fitted = size / scale;
                ((fitted.x + 18.0).max(110.0), fitted.y + 68.0)
            }
            None => (240.0, loading.then_some(96.0).unwrap_or(80.0)),
        };
        let pos = float_pos(ctx, row, width, height);
            let area = egui::Area::new(Id::new("kodemo-hover-image"))
            .order(Order::Tooltip)
            .interactable(false)
            .fixed_pos(pos)
            .constrain(true)
            .show(ctx, |ui| {
                popup_frame(palette).corner_radius(ui.style().visuals.window_corner_radius).show(ui, |ui| {
                    ui.set_width(width - 18.0);
                    let name = file_name(path);
                    if let Some((texture, size, original, cached_kind)) = cached {
                        let scale = (size.x / IMAGE_BOX.x).max(size.y / IMAGE_BOX.y).max(1.0);
                        let fitted = size / scale;
                        let image = egui::Image::new((texture, fitted))
                            .corner_radius(ui.style().visuals.widgets.inactive.corner_radius)
                            .max_size(fitted);
                        if cached_kind == Kind::Video && !self.video_active(path) {
                            ui.add(image);
                            let rect = ui.min_rect();
                            let center = rect.center();
                            ui.painter().circle_filled(
                                Pos2::new(center.x, center.y - 4.0),
                                20.0,
                                Color32::from_black_alpha(150),
                            );
                            icons::draw(
                                ui.painter(),
                                Rect::from_center_size(
                                    Pos2::new(center.x + 1.0, center.y - 4.0),
                                    Vec2::splat(19.0),
                                ),
                                Icon::Play,
                                palette.fg,
                                1.6,
                            );
                        } else {
                            ui.add(image);
                        }
                        ui.add_space(7.0);
                        // Name and metadata get separate rows so a long file
                        // name can never paint over the resolution or size.
                        ui.add(
                            egui::Label::new(
                                RichText::new(name)
                                    .size(11.5)
                                    .strong()
                                    .color(palette.fg),
                            )
                            .wrap(),
                        );
                        ui.horizontal_wrapped(|ui| {
                            let label = match cached_kind {
                                Kind::Svg => "SVG".to_owned(),
                                Kind::Video => video_label(path),
                                _ => format_size(
                                    fs::metadata(path).map(|m| m.len()).unwrap_or(0),
                                ),
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{}  ·  {} × {}",
                                    label, original.x as u32, original.y as u32
                                ))
                                .size(9.6)
                                .color(palette.fg_faint),
                            );
                            if cached_kind == Kind::Video {
                                let state = if self.video_active(path) {
                                    "playing video…"
                                } else if self.video_sample_active(path) {
                                    "playing sound…"
                                } else {
                                    "hover to play video"
                                };
                                ui.label(
                                    RichText::new(state)
                                        .size(9.4)
                                        .color(palette.accent),
                                );
                            }
                        });
                    } else if failed {
                        ui.horizontal(|ui| {
                            icons::draw(
                                ui.painter(),
                                Rect::from_min_size(ui.cursor().min, Vec2::splat(14.0)),
                                Icon::Warning,
                                palette.warning,
                                1.2,
                            );
                            ui.add_space(18.0);
                            ui.label(
                                RichText::new(name)
                                    .size(11.5)
                                    .strong()
                                    .color(palette.fg),
                            );
                        });
                        ui.label(
                            RichText::new(t(
                                lang,
                                "This file could not be previewed.",
                                "Não foi possível pré-visualizar este arquivo.",
                            ))
                            .size(9.8)
                            .color(palette.fg_muted),
                        );
                    } else {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(14.0));
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(name)
                                    .size(11.5)
                                    .strong()
                                    .color(palette.fg),
                            );
                        });
                        ui.label(
                            RichText::new(match kind {
                                Kind::Svg => t(lang, "Rendering SVG…", "Renderizando SVG…"),
                                Kind::Video => t(lang, "Extracting frame…", "Extraindo quadro…"),
                                _ => t(lang, "Loading preview…", "Carregando prévia…"),
                            })
                            .size(9.8)
                            .color(palette.fg_muted),
                        );
                    }
                });
            });
            crate::wallpaper::paint_popup_blur(
                ctx,
                wallpaper,
                blur,
                opacity,
                area.response.rect,
                ctx.style().visuals.window_corner_radius.nw as f32,
            );
    }

    fn ensure_video(&mut self, ctx: &egui::Context, path: &Path) {
        if self.video.as_ref().map(|v| v.path.as_path()) == Some(path) {
            return;
        }
        self.stop_video();
        let (original_width, original_height) = probe_dimensions(path, Kind::Video);
        if original_width == 0 || original_height == 0 {
            return;
        }
        let (width, height) = video_size(original_width, original_height);
        let frame_size = (width as usize) * (height as usize) * 4;
        let mut command = Command::new("ffmpeg");
        command
            .args(["-v", "error", "-re", "-stream_loop", "-1", "-ss", "0.15", "-i"])
            .arg(path)
            .args([
                "-an",
                "-vf",
                &format!(
                    "scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,fps=15"
                ),
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let Ok(mut child) = command.spawn() else {
            return;
        };
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            return;
        };
        let (tx, rx) = channel::<Vec<u8>>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_for_thread = stop.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("kodemo-hover-video".to_owned())
            .spawn(move || {
                let mut frame = vec![0u8; frame_size];
                loop {
                    if stop_for_thread.load(Ordering::Relaxed) {
                        break;
                    }
                    if stdout.read_exact(&mut frame).is_err() {
                        break;
                    }
                    if tx.send(frame.clone()).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
                let _ = child.kill();
                let _ = child.wait();
            })
            .ok();
        self.video = Some(VideoPlayback {
            path: path.to_path_buf(),
            width,
            height,
            original_width,
            original_height,
            rx,
            stop,
        });
    }

    fn poll_video(&mut self, ctx: &egui::Context) {
        let Some(video) = &self.video else {
            return;
        };
        let path = video.path.clone();
        let width = video.width;
        let height = video.height;
        let original_width = video.original_width;
        let original_height = video.original_height;
        let mut latest = None;
        while let Ok(frame) = video.rx.try_recv() {
            latest = Some(frame);
        }
        let Some(pixels) = latest else {
            return;
        };
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [width as usize, height as usize],
            &pixels,
        );
        if let Some(cached) = self.image.as_mut().filter(|image| image.path == path) {
            cached.texture.set(image, egui::TextureOptions::LINEAR);
            cached.size = Vec2::new(width as f32, height as f32);
            cached.kind = Kind::Video;
        } else {
            let texture = ctx.load_texture(
                format!("kodemo-hover-video:{}", path.display()),
                image,
                egui::TextureOptions::LINEAR,
            );
            self.image = Some(CachedImage {
                path: path.clone(),
                modified: fs::metadata(&path).ok().and_then(|m| m.modified().ok()),
                size: Vec2::new(width as f32, height as f32),
                original: Vec2::new(original_width as f32, original_height as f32),
                texture,
                kind: Kind::Video,
            });
        }
    }

    fn stop_video(&mut self) {
        if let Some(video) = self.video.take() {
            video.stop.store(true, Ordering::Relaxed);
        }
    }

    fn video_active(&self, path: &Path) -> bool {
        self.video.as_ref().map(|v| v.path.as_path()) == Some(path)
    }

    fn ensure_audio(&mut self, path: &Path) {
        if self.audio.as_ref().map(|a| a.path.as_path()) == Some(path) {
            return;
        }
        self.stop_audio();
        let child = Command::new("mpv")
            .args([
                "--no-video",
                "--really-quiet",
                "--no-terminal",
                "--volume=80",
                "--cache=no",
                "--audio-buffer=0.15",
            ])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
            .or_else(|| {
                Command::new("ffplay")
                    .args([
                        "-nodisp",
                        "-autoexit",
                        "-loglevel",
                        "quiet",
                        "-fflags",
                        "nobuffer",
                        "-flags",
                        "low_delay",
                        "-probesize",
                        "32",
                        "-analyzeduration",
                        "0",
                        "-volume",
                        "80",
                    ])
                    .arg(path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .ok()
            })
            .or_else(|| {
                Command::new("paplay")
                    .arg(path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .ok()
            });
        if let Some(child) = child {
            self.audio = Some(AudioPreview {
                path: path.to_path_buf(),
                child,
            });
        } else {
            self.audio_failed = Some(path.to_path_buf());
        }
    }

    fn reap_audio(&mut self) {
        let Some(audio) = &mut self.audio else {
            return;
        };
        if !matches!(audio.child.try_wait(), Ok(None)) {
            let path = audio.path.clone();
            self.audio = None;
            self.audio_done = Some(path);
        }
    }

    fn stop_audio(&mut self) {
        if let Some(mut audio) = self.audio.take() {
            let _ = audio.child.kill();
            let _ = audio.child.wait();
        }
        self.audio_done = None;
    }

    fn show_audio(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        row: Rect,
        lang: Lang,
        palette: &ThemePalette,
        audio_enabled: bool,
        wallpaper: &mut Option<crate::wallpaper::Wallpaper>,
        blur: u8,
        opacity: u8,
    ) {
        let playing = self.audio.as_ref().map(|a| a.path.as_path()) == Some(path);
        let name = file_name(path);
        let size = fs::metadata(path)
            .map(|m| format_size(m.len()))
            .unwrap_or_default();
        let width = 272.0;
        let height = 104.0;
        let pos = float_pos(ctx, row, width, height);
            let area = egui::Area::new(Id::new("kodemo-hover-audio"))
            .order(Order::Tooltip)
            .interactable(false)
            .fixed_pos(pos)
            .constrain(true)
            .show(ctx, |ui| {
                popup_frame(palette).corner_radius(ui.style().visuals.window_corner_radius).show(ui, |ui| {
                    ui.set_width(width - 18.0);
                    ui.horizontal(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::splat(38.0), egui::Sense::hover());
                        ui.painter().rect_filled(
                            rect,
                            8.0,
                            theme::alpha(palette.accent, if playing { 46 } else { 26 }),
                        );
                        icons::draw(
                            ui.painter(),
                            Rect::from_center_size(rect.center(), Vec2::splat(17.0)),
                            if playing { Icon::Stop } else { Icon::Play },
                            palette.accent,
                            1.5,
                        );
                        ui.add_space(2.0);
                        ui.vertical(|ui| {
                            ui.set_max_width((width - 78.0).max(80.0));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(name)
                                        .size(12.0)
                                        .strong()
                                        .color(palette.fg),
                                )
                                .wrap(),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "{} · {}",
                                    t(lang, "Audio", "Áudio"),
                                    size
                                ))
                                .size(9.8)
                                .color(palette.fg_faint),
                            );
                        });
                    });
                    ui.add_space(6.0);
                    draw_waveform(ui, path, palette, playing, width - 18.0);
                    ui.add_space(4.0);
                    let status = if !audio_enabled {
                        t(
                            lang,
                            "Hover audio is disabled in Settings.",
                            "O áudio ao passar o mouse está desativado nas Configurações.",
                        )
                    } else if playing {
                        t(lang, "Playing preview…", "Reproduzindo prévia…")
                    } else {
                        t(lang, "Hover to hear a preview", "Passe o mouse para ouvir uma prévia")
                    };
                    ui.label(
                        RichText::new(status)
                            .size(9.4)
                            .color(if playing { palette.accent } else { palette.fg_muted }),
                    );
                });
            });
            crate::wallpaper::paint_popup_blur(
                ctx,
                wallpaper,
                blur,
                opacity,
                area.response.rect,
                ctx.style().visuals.window_corner_radius.nw as f32,
            );
    }
}

/// Decode a still frame for the in-editor media viewer. Audio has no frame.
///
/// Unlike the hover thumbnail this keeps the asset at its original size (up
/// to a GPU-safe 4096 px), so zooming the editor viewer does not reveal a
/// 320 px thumbnail stretched into a blurry, over-compressed image.
pub fn load_still(path: &Path, kind: Kind) -> Option<(Vec<u8>, usize, usize, usize, usize)> {
    const MAX_SIDE: u32 = 4096;
    let bytes = match kind {
        Kind::Image => fs::read(path).ok()?,
        Kind::Svg => ffmpeg_svg_sized(path, 1600).ok()?,
        Kind::Video => ffmpeg_video_frame(path).ok()?,
        Kind::Audio => return None,
    };
    let mut image = image::load_from_memory(&bytes).ok()?;
    let (original_width, original_height) = (image.width() as usize, image.height() as usize);
    if image.width().max(image.height()) > MAX_SIDE {
        let scale = MAX_SIDE as f32 / image.width().max(image.height()) as f32;
        image = image.resize(
            ((image.width() as f32 * scale) as u32).max(1),
            ((image.height() as f32 * scale) as u32).max(1),
            image::imageops::FilterType::Lanczos3,
        );
    }
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some((
        rgba.into_raw(),
        width as usize,
        height as usize,
        original_width,
        original_height,
    ))
}

fn decode_preview(path: &Path, kind: Kind) -> Result<DecodedImage, String> {
    let modified = fs::metadata(path).ok().and_then(|m| m.modified().ok());
    let (bytes, original_width, original_height) = match kind {
        Kind::Image => {
            let bytes = fs::read(path).map_err(|e| e.to_string())?;
            let image = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
            let (w, h) = (image.width(), image.height());
            let thumb = image.thumbnail(IMAGE_BOX.x as u32, IMAGE_BOX.y as u32);
            let rgba = thumb.to_rgba8();
            let (tw, th) = rgba.dimensions();
            return Ok(DecodedImage {
                pixels: rgba.into_raw(),
                width: tw as usize,
                height: th as usize,
                original_width: w as usize,
                original_height: h as usize,
                modified,
            });
        }
        Kind::Svg | Kind::Video => {
            let (w, h) = probe_dimensions(path, kind);
            let bytes = match kind {
                Kind::Svg => ffmpeg_svg_sized(path, 640)?,
                _ => ffmpeg_video_frame(path)?,
            };
            (bytes, w, h)
        }
        Kind::Audio => return Err("audio".to_owned()),
    };
    let image = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let thumb = image.thumbnail(IMAGE_BOX.x as u32, IMAGE_BOX.y as u32);
    let rgba = thumb.to_rgba8();
    let (tw, th) = rgba.dimensions();
    Ok(DecodedImage {
        pixels: rgba.into_raw(),
        width: tw as usize,
        height: th as usize,
        original_width,
        original_height,
        modified,
    })
}

fn ffmpeg_svg_sized(path: &Path, max: u32) -> Result<Vec<u8>, String> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &format!("scale={max}:{max}:force_original_aspect_ratio=decrease"),
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "-",
        ])
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if !output.status.success() || output.stdout.is_empty() {
        return Err(format!(
            "ffmpeg could not render the SVG: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

fn ffmpeg_video_frame(path: &Path) -> Result<Vec<u8>, String> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", "0.35", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=640:640:force_original_aspect_ratio=decrease",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "-",
        ])
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if output.status.success() && !output.stdout.is_empty() {
        return Ok(output.stdout);
    }
    // Very short clips can miss the 0.35s seek; try the first frame.
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=640:640:force_original_aspect_ratio=decrease",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "-",
        ])
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if !output.status.success() || output.stdout.is_empty() {
        return Err("ffmpeg could not read this video".to_owned());
    }
    Ok(output.stdout)
}

fn probe_dimensions(path: &Path, kind: Kind) -> (usize, usize) {
    if kind == Kind::Svg {
        let raw = fs::read_to_string(path).unwrap_or_default();
        if let Some(size) = svg_dimensions(&raw) {
            return size;
        }
    }
    if let Ok(output) = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        let mut parts = text.trim().split(',');
        if let (Some(w), Some(h)) = (parts.next(), parts.next()) {
            if let (Ok(w), Ok(h)) = (w.trim().parse::<usize>(), h.trim().parse::<usize>()) {
                if w > 0 && h > 0 {
                    return (w, h);
                }
            }
        }
    }
    (0, 0)
}

fn video_size(width: usize, height: usize) -> (u32, u32) {
    let scale = (640.0 / width as f32)
        .min(480.0 / height as f32)
        .min(1.0);
    let width = ((width as f32 * scale).round() as u32).max(2) & !1;
    let height = ((height as f32 * scale).round() as u32).max(2) & !1;
    (width, height)
}

fn svg_dimensions(raw: &str) -> Option<(usize, usize)> {
    let tag = raw.split('<').find(|part| part.starts_with("svg"))?;
    let attr = |name: &str| -> Option<f32> {
        let start = tag.find(name)?;
        let rest = &tag[start + name.len()..];
        let rest = rest.trim_start_matches(|c: char| c == '=' || c == '"' || c == '\'');
        let value: String = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        value.parse().ok()
    };
    let width = attr("width").unwrap_or(0.0);
    let height = attr("height").unwrap_or(0.0);
    if width > 0.0 && height > 0.0 {
        return Some((width.round() as usize, height.round() as usize));
    }
    let view_box = tag.split("viewBox=").nth(1)?;
    let view_box = view_box.trim_start_matches(['"', '\'']);
    let mut parts = view_box.split([' ', ',']);
    let _min_x = parts.next()?;
    let _min_y = parts.next()?;
    let w = parts.next()?.parse::<f32>().ok()?;
    let h = parts.next()?.parse::<f32>().ok()?;
    (w > 0.0 && h > 0.0).then_some((w.round() as usize, h.round() as usize))
}

fn video_label(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_uppercase())
        .unwrap_or_else(|| "VIDEO".to_owned())
}

fn float_pos(ctx: &egui::Context, row: Rect, width: f32, height: f32) -> Pos2 {
    let screen = ctx.screen_rect();
    let gap = 10.0;
    let mut x = row.right() + gap;
    if x + width > screen.right() - 8.0 {
        x = row.left() - width - gap;
    }
    x = x.clamp(screen.left() + 8.0, (screen.right() - width - 8.0).max(screen.left() + 8.0));
    let y = row.top()
        .clamp(screen.top() + 8.0, (screen.bottom() - height - 8.0).max(screen.top() + 8.0));
    Pos2::new(x, y)
}

pub fn popup_frame(palette: &ThemePalette) -> egui::Frame {
    egui::Frame::NONE
        .fill(palette.panel)
        .stroke(Stroke::new(1.0_f32, palette.border_strong))
        .corner_radius(8)
        .inner_margin(Margin::same(9))
        .shadow(egui::epaint::Shadow {
            offset: [0, 7],
            blur: 20,
            spread: 0,
            color: Color32::from_black_alpha(88),
        })
}

pub fn draw_waveform(ui: &mut egui::Ui, path: &Path, palette: &ThemePalette, playing: bool, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 20.0), egui::Sense::hover());
    let bars = 34usize;
    let gap = 2.0;
    let bar_width = ((rect.width() - gap * (bars - 1) as f32) / bars as f32).max(1.0);
    let mut seed = crate::util::fnv1a(path.to_string_lossy().as_bytes());
    let color = if playing {
        palette.accent
    } else {
        theme::alpha(palette.accent, 110)
    };
    for index in 0..bars {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let wave = ((seed % 1000) as f32 / 1000.0).sqrt();
        let h = 5.0 + wave * (rect.height() - 4.0);
        let x = rect.left() + index as f32 * (bar_width + gap);
        let bar = Rect::from_center_size(
            Pos2::new(x + bar_width * 0.5, rect.center().y),
            Vec2::new(bar_width, h),
        );
        ui.painter().rect_filled(bar, bar_width * 0.5, color);
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file")
        .to_owned()
}

pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    let value = bytes as f64;
    if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.1} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}
