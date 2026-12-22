//! Editor wallpaper: a user image drawn behind the editor and the UI.
//!
//! The picture is decoded once and kept at a capped size so a 4K photo cannot
//! blow the memory budget. Blur is not done per frame: the image is blurred on
//! a small copy (a few dozen kilobytes) and uploaded again only when the blur
//! slider changes, so the render loop stays one textured quad per region.

use std::path::Path;

/// Longest edge kept for the sharp texture. 1280 px covers a 1366×768 laptop
/// screen and costs about 3.5 MB of video memory.
const MAX_EDGE: u32 = 1280;
/// Width of the working copy used for the blur. Every blur radius is applied
/// here and the result is stretched back by the GPU's linear filter.
const SMALL_WIDTH: usize = 256;
/// Largest blur radius, in screen pixels, the settings allow.
pub const MAX_BLUR: u8 = 24;

pub struct Wallpaper {
    width: usize,
    height: usize,
    /// Small RGBA copy for the blur.
    small: Vec<u8>,
    small_w: usize,
    small_h: usize,
    sharp_tex: Option<egui::TextureHandle>,
    ui_tex: Option<egui::TextureHandle>,
    ui_blur: Option<u8>,
    editor_tex: Option<egui::TextureHandle>,
    editor_blur: Option<u8>,
}

impl Wallpaper {
    /// Decode `path` and prepare the sharp texture. Returns `None` when the
    /// file is missing or not an image Kodemo can read.
    pub fn load(ctx: &egui::Context, path: &Path) -> Option<Self> {
        let img = image::open(path).ok()?;
        let (w, h) = (img.width(), img.height());
        if w == 0 || h == 0 {
            return None;
        }
        let scale = (MAX_EDGE as f32 / w.max(h) as f32).min(1.0);
        let tw = ((w as f32 * scale).round() as u32).max(1);
        let th = ((h as f32 * scale).round() as u32).max(1);
        let resized = img.resize_exact(tw, th, image::imageops::FilterType::Triangle);
        let rgba = resized.to_rgba8();
        let sharp = rgba.into_raw();
        let width = tw as usize;
        let height = th as usize;

        let small_w = SMALL_WIDTH.min(width).max(1);
        let small_h = ((height as f32 * small_w as f32 / width as f32).round() as usize).max(1);
        let small = image::imageops::resize(
            &image::RgbaImage::from_raw(width as u32, height as u32, sharp.clone())?,
            small_w as u32,
            small_h as u32,
            image::imageops::FilterType::Triangle,
        )
        .into_raw();

        let sharp_tex = Some(ctx.load_texture(
            "kodemo-wallpaper-sharp",
            egui::ColorImage::from_rgba_unmultiplied([width, height], &sharp),
            egui::TextureOptions::LINEAR,
        ));

        Some(Self {
            width,
            height,
            small,
            small_w,
            small_h,
            sharp_tex,
            ui_tex: None,
            ui_blur: None,
            editor_tex: None,
            editor_blur: None,
        })
    }

    /// Width divided by height, used to cover the window without stretching.
    pub fn aspect(&self) -> f32 {
        self.width as f32 / self.height.max(1) as f32
    }

    /// Texture for the area behind the UI panels, blurred by `blur` pixels.
    /// At `0` the sharp image is used. The blur runs on the small working copy
    /// and is uploaded again only when the value changes.
    pub fn ui_texture(&mut self, ctx: &egui::Context, blur: u8) -> egui::TextureId {
        let blur = blur.min(MAX_BLUR);
        if blur == 0 {
            return self.sharp_tex.as_ref().unwrap().id();
        }
        if self.ui_blur != Some(blur) || self.ui_tex.is_none() {
            let pixels = blur_rgba(&self.small, self.small_w, self.small_h, blur);
            self.ui_tex = Some(ctx.load_texture(
                "kodemo-wallpaper-ui",
                egui::ColorImage::from_rgba_unmultiplied(
                    [self.small_w, self.small_h],
                    &pixels,
                ),
                egui::TextureOptions::LINEAR,
            ));
            self.ui_blur = Some(blur);
        }
        self.ui_tex.as_ref().unwrap().id()
    }

    /// Texture for the area behind the code editor, blurred by `blur` pixels.
    pub fn editor_texture(&mut self, ctx: &egui::Context, blur: u8) -> egui::TextureId {
        let blur = blur.min(MAX_BLUR);
        if blur == 0 {
            return self.sharp_tex.as_ref().unwrap().id();
        }
        if self.editor_blur != Some(blur) || self.editor_tex.is_none() {
            let pixels = blur_rgba(&self.small, self.small_w, self.small_h, blur);
            self.editor_tex = Some(ctx.load_texture(
                "kodemo-wallpaper-editor",
                egui::ColorImage::from_rgba_unmultiplied(
                    [self.small_w, self.small_h],
                    &pixels,
                ),
                egui::TextureOptions::LINEAR,
            ));
            self.editor_blur = Some(blur);
        }
        self.editor_tex.as_ref().unwrap().id()
    }

}

/// Separable box blur, two passes, on the small working copy. A radius in
/// screen pixels is converted with the ratio between the working copy and the
/// capped image, so the slider keeps the same meaning at every window size.
fn blur_rgba(pixels: &[u8], w: usize, h: usize, radius: u8) -> Vec<u8> {
    let scale = SMALL_WIDTH as f32 / MAX_EDGE as f32;
    let r = ((radius as f32 * scale).round() as usize).clamp(1, 32);
    let mut src = pixels.to_vec();
    let mut dst = vec![0u8; pixels.len()];
    for _ in 0..2 {
        // Horizontal pass.
        box_pass(&src, &mut dst, w, h, r, true);
        // Vertical pass back into `src`.
        box_pass(&dst, &mut src, w, h, r, false);
    }
    src
}

fn box_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, horizontal: bool) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    for line in 0..lines {
        let at = |i: usize| -> [u16; 4] {
            let (x, y) = if horizontal { (i, line) } else { (line, i) };
            let base = (y * w + x) * 4;
            [
                src[base] as u16,
                src[base + 1] as u16,
                src[base + 2] as u16,
                src[base + 3] as u16,
            ]
        };
        let mut sum = [0u32; 4];
        // Prime the sliding window.
        for i in 0..=r.min(len.saturating_sub(1)) {
            let p = at(i);
            for c in 0..4 {
                sum[c] += p[c] as u32;
            }
        }
        let mut count = (r.min(len.saturating_sub(1)) + 1) as u32;
        for i in 0..len {
            let (x, y) = if horizontal { (i, line) } else { (line, i) };
            let base = (y * w + x) * 4;
            for c in 0..4 {
                dst[base + c] = (sum[c] / count.max(1)) as u8;
            }
            let out = i.saturating_sub(r);
            let next = i + r + 1;
            if i >= r {
                let p = at(out);
                for c in 0..4 {
                    sum[c] -= p[c] as u32;
                }
                count -= 1;
            }
            if next < len {
                let p = at(next);
                for c in 0..4 {
                    sum[c] += p[c] as u32;
                }
                count += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_blur_keeps_the_image_size_and_alpha() {
        let (w, h) = (8, 4);
        let mut pixels = vec![0u8; w * h * 4];
        for p in pixels.chunks_mut(4) {
            p[0] = 200;
            p[3] = 255;
        }
        let out = blur_rgba(&pixels, w, h, 8);
        assert_eq!(out.len(), pixels.len());
        for p in out.chunks(4) {
            assert!(p[0] > 150 && p[0] <= 200);
            assert_eq!(p[3], 255);
        }
    }
}

/// Cover-fit rectangle: `bounds` filled by an image with the given aspect.
pub fn cover_rect(bounds: egui::Rect, aspect: f32) -> egui::Rect {
    let size = bounds.size();
    let screen_aspect = size.x / size.y.max(1.0);
    let fitted = if screen_aspect > aspect {
        egui::Vec2::new(size.x, size.x / aspect.max(0.01))
    } else {
        egui::Vec2::new(size.y * aspect, size.y)
    };
    egui::Rect::from_center_size(bounds.center(), fitted)
}

/// Blurred wallpaper behind a popup window.
///
/// Popups are drawn in the foreground layer, above the sharp editor picture.
/// The blur is painted in the middle layer, under the popup and its dimming
/// backdrop, inside the popup's rounded rectangle, so the blur and
/// transparency settings apply to dialogs like they do to the panels. It costs
/// one textured mesh, and only while a popup is open.
pub fn paint_popup_blur(
    ctx: &egui::Context,
    wallpaper: &mut Option<Wallpaper>,
    blur: u8,
    opacity: u8,
    rect: egui::Rect,
    radius: f32,
) {
    if opacity >= 100 && blur == 0 {
        return;
    }
    let Some(wallpaper) = wallpaper.as_mut() else {
        return;
    };
    let screen = ctx.screen_rect();
    let area = rect.intersect(screen);
    if area.width() < 1.0 || area.height() < 1.0 {
        return;
    }
    let tex = wallpaper.ui_texture(ctx, blur);
    let aspect = wallpaper.aspect();
    let cover = cover_rect(screen, aspect);
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Middle,
        egui::Id::new("kodemo-popup-blur"),
    ));
    let uv = |p: egui::Pos2| -> egui::Pos2 {
        egui::Pos2::new(
            (p.x - cover.left()) / cover.width().max(1.0),
            (p.y - cover.top()) / cover.height().max(1.0),
        )
    };
    let r = radius
        .min(area.width() * 0.5)
        .min(area.height() * 0.5)
        .max(0.0);
    if r < 0.5 {
        let uvr = egui::Rect::from_min_max(uv(area.min), uv(area.max));
        painter.image(tex, area, uvr, egui::Color32::WHITE);
        return;
    }
    let mut mesh = egui::epaint::Mesh::with_texture(tex);
    let center = area.center();
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv: uv(center),
        color: egui::Color32::WHITE,
    });
    let segs = 6usize;
    let arcs = [
        (area.left() + r, area.top() + r, std::f32::consts::PI),
        (area.right() - r, area.top() + r, 1.5 * std::f32::consts::PI),
        (area.right() - r, area.bottom() - r, 0.0),
        (area.left() + r, area.bottom() - r, 0.5 * std::f32::consts::PI),
    ];
    for (cx, cy, a0) in arcs {
        for k in 0..=segs {
            let a = a0 + std::f32::consts::FRAC_PI_2 * k as f32 / segs as f32;
            let p = egui::Pos2::new(cx + r * a.cos(), cy + r * a.sin());
            mesh.vertices.push(egui::epaint::Vertex {
                pos: p,
                uv: uv(p),
                color: egui::Color32::WHITE,
            });
        }
    }
    let count = (mesh.vertices.len() - 1) as u32;
    for i in 0..count {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % count);
    }
    painter.add(egui::Shape::mesh(mesh));
}
