// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! A picture eye theme is a directory with `theme.xml`, a square background
//! PNG, a square GIF, one pupil PNG per eye, and an SVG mask. Each eye travels
//! on its own elliptical arc.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use crate::theme::{search_roots, theme_name_ok};

const MAX_SIDE: u32 = 512;
const MAX_FRAMES: usize = 64;

#[derive(Clone, Debug)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Elliptical arc the pupil travels. Angles are degrees from `atan2(dy, dx)`
/// with image +y downward. The sweep runs forward from `start_deg` and may
/// cross ±180. A sweep of 360 is a full ellipse. At rest the pupil sits on
/// `rest_deg`, which the loader places at the eye's `(cx, cy)`.
#[derive(Clone, Debug)]
pub struct PupilArc {
    pub rx: f32,
    pub ry: f32,
    pub start_deg: f32,
    pub sweep_deg: f32,
    pub rest_deg: f32,
}

#[derive(Clone, Debug)]
pub struct ThemeEye {
    pub cx: f32,
    pub cy: f32,
    pub pupil: RgbaImage,
    pub arc: PupilArc,
}

#[derive(Clone, Debug)]
pub struct ImageTheme {
    pub size: u32,
    pub background: RgbaImage,
    pub frames: Vec<RgbaImage>,
    pub frame_ms: Vec<u16>,
    pub eyes: Vec<ThemeEye>,
    pub mask: RgbaImage,
    pub mask_at: Vec<(f32, f32)>,
    pub blink_at: (f32, f32),
}

pub fn load(name: &str) -> Option<ImageTheme> {
    let name = name.trim();
    if name.is_empty()
        || name.eq_ignore_ascii_case("default")
        || name.eq_ignore_ascii_case("builtin")
        || !theme_name_ok(name)
    {
        return None;
    }
    for root in search_roots() {
        let dir = root.join(name);
        let xml = dir.join("theme.xml");
        if xml.is_file() {
            if let Some(theme) = load_dir(&dir) {
                return Some(theme);
            }
        }
    }
    None
}

fn load_dir(dir: &Path) -> Option<ImageTheme> {
    let xml = fs::read_to_string(dir.join("theme.xml")).ok()?;
    let spec = parse_theme_xml(&xml)?;
    let background = decode_png_file(&dir.join(spec.background))?;
    if background.width == 0 || background.height == 0 || background.width != background.height {
        return None;
    }
    let size = spec.size.unwrap_or(background.width).clamp(1, MAX_SIDE);
    let (frames, frame_ms) = if spec.animation.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        decode_gif_file(&dir.join(spec.animation)).unwrap_or_default()
    };
    let mask = raster_svg_file(&dir.join(spec.mask))?;
    if spec.eyes.is_empty() {
        return None;
    }
    let mut eyes = Vec::with_capacity(spec.eyes.len());
    for eye in spec.eyes {
        let pupil = decode_png_file(&dir.join(&eye.pupil))?;
        eyes.push(ThemeEye {
            cx: eye.cx,
            cy: eye.cy,
            pupil,
            arc: eye.arc,
        });
    }
    Some(ImageTheme {
        size,
        background,
        frames,
        frame_ms,
        eyes,
        mask,
        mask_at: spec.mask_at,
        blink_at: spec.blink_at,
    })
}

struct EyeSpec {
    cx: f32,
    cy: f32,
    pupil: String,
    arc: PupilArc,
}

struct ThemeSpec {
    size: Option<u32>,
    background: String,
    animation: String,
    mask: String,
    eyes: Vec<EyeSpec>,
    mask_at: Vec<(f32, f32)>,
    blink_at: (f32, f32),
}

fn parse_theme_xml(xml: &str) -> Option<ThemeSpec> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "eyes" {
        return None;
    }
    let mut spec = ThemeSpec {
        size: root.attribute("size").and_then(|s| s.parse().ok()),
        background: String::new(),
        animation: String::new(),
        mask: String::new(),
        eyes: Vec::new(),
        mask_at: Vec::new(),
        blink_at: (0.0, 0.0),
    };
    for node in root.children().filter(|n| n.is_element()) {
        match node.tag_name().name() {
            "background" => spec.background = file_attr(node),
            "animation" => spec.animation = file_attr(node),
            "eye" => {
                let eye = parse_eye(node)?;
                spec.eyes.push(eye);
            }
            "mask" => {
                spec.mask = file_attr(node);
                spec.blink_at = (0.0, 0.0);
                for child in node.children().filter(|n| n.is_element()) {
                    match child.tag_name().name() {
                        "blink" => spec.blink_at = (num_attr(child, "x"), num_attr(child, "y")),
                        "frame" => spec.mask_at.push((num_attr(child, "x"), num_attr(child, "y"))),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if spec.background.is_empty() || spec.mask.is_empty() || spec.eyes.is_empty() {
        return None;
    }
    if !file_name_ok(&spec.background)
        || (!spec.animation.is_empty() && !file_name_ok(&spec.animation))
        || !file_name_ok(&spec.mask)
    {
        return None;
    }
    if spec.eyes.iter().any(|eye| !file_name_ok(&eye.pupil)) {
        return None;
    }
    Some(spec)
}

fn parse_eye(node: roxmltree::Node<'_, '_>) -> Option<EyeSpec> {
    let pupil = node.attribute("pupil").unwrap_or("").trim().to_string();
    if pupil.is_empty() {
        return None;
    }
    let arc_node = node.children().find(|n| n.is_element() && n.tag_name().name() == "arc")?;
    let rx = pos_attr(arc_node, "rx")?;
    let ry = pos_attr(arc_node, "ry")?;
    let start = finite_attr(arc_node, "start")?;
    let end = finite_attr(arc_node, "end")?;
    let sweep = forward_sweep(start, end);
    let rest = match finite_attr(arc_node, "rest") {
        Some(rest) => rest,
        None => wrap_deg(start + sweep * 0.5),
    };
    Some(EyeSpec {
        cx: num_attr(node, "cx"),
        cy: num_attr(node, "cy"),
        pupil,
        arc: PupilArc {
            rx,
            ry,
            start_deg: start,
            sweep_deg: sweep,
            rest_deg: clamp_arc(rest, start, sweep),
        },
    })
}

fn file_attr(node: roxmltree::Node<'_, '_>) -> String {
    node.attribute("file").unwrap_or("").trim().to_string()
}

fn num_attr(node: roxmltree::Node<'_, '_>, name: &str) -> f32 {
    finite_attr(node, name).unwrap_or(0.0)
}

fn finite_attr(node: roxmltree::Node<'_, '_>, name: &str) -> Option<f32> {
    let value = node.attribute(name)?.parse::<f32>().ok()?;
    if value.is_finite() {
        Some(value)
    } else {
        None
    }
}

fn pos_attr(node: roxmltree::Node<'_, '_>, name: &str) -> Option<f32> {
    let value = finite_attr(node, name)?;
    if value > 0.0 {
        Some(value)
    } else {
        None
    }
}

fn wrap_deg(angle: f32) -> f32 {
    let mut wrapped = angle % 360.0;
    if wrapped <= -180.0 {
        wrapped += 360.0;
    } else if wrapped > 180.0 {
        wrapped -= 360.0;
    }
    wrapped
}

/// Degrees from `start` forward to `end`, in `(0, 360]`. Equal endpoints are a full turn.
fn forward_sweep(start: f32, end: f32) -> f32 {
    let mut sweep = (end - start) % 360.0;
    if sweep < 0.0 {
        sweep += 360.0;
    }
    if sweep == 0.0 {
        360.0
    } else {
        sweep
    }
}

fn forward_delta(start: f32, angle: f32) -> f32 {
    let mut delta = (angle - start) % 360.0;
    if delta < 0.0 {
        delta += 360.0;
    }
    delta
}

fn clamp_arc(aim: f32, start: f32, sweep: f32) -> f32 {
    if sweep >= 359.9 {
        return wrap_deg(aim);
    }
    let delta = forward_delta(start, aim);
    if delta <= sweep {
        return wrap_deg(start + delta);
    }
    let past_end = delta - sweep;
    let before_start = 360.0 - delta;
    if past_end <= before_start {
        wrap_deg(start + sweep)
    } else {
        wrap_deg(start)
    }
}

fn file_name_ok(name: &str) -> bool {
    !name.is_empty() && !name.contains('/') && !name.contains('\\') && name != "." && name != ".."
}

fn decode_png_file(path: &Path) -> Option<RgbaImage> {
    let data = fs::read(path).ok()?;
    if data.len() > 8 * 1024 * 1024 {
        return None;
    }
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let (w, h) = {
        let info = reader.info();
        (info.width, info.height)
    };
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];
    Some(RgbaImage {
        width: info.width,
        height: info.height,
        pixels: to_rgba(bytes, info.width, info.height, info.color_type)?,
    })
}

fn to_rgba(bytes: &[u8], w: u32, h: u32, kind: png::ColorType) -> Option<Vec<u8>> {
    let bpp = match kind {
        png::ColorType::Rgba => 4usize,
        png::ColorType::Rgb => 3usize,
        png::ColorType::GrayscaleAlpha => 2usize,
        png::ColorType::Grayscale => 1usize,
        _ => return None,
    };
    let row = (w as usize).checked_mul(bpp)?;
    if bytes.len() < row.checked_mul(h as usize)? {
        return None;
    }
    let mut out = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for y in 0..h as usize {
        let start = y * row;
        for x in 0..w as usize {
            let i = start + x * bpp;
            let (r, g, b, a) = match bpp {
                4 => (bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]),
                3 => (bytes[i], bytes[i + 1], bytes[i + 2], 255),
                2 => (bytes[i], bytes[i], bytes[i], bytes[i + 1]),
                _ => (bytes[i], bytes[i], bytes[i], 255),
            };
            out.extend_from_slice(&[r, g, b, a]);
        }
    }
    Some(out)
}

fn decode_gif_file(path: &Path) -> Option<(Vec<RgbaImage>, Vec<u16>)> {
    let data = fs::read(path).ok()?;
    if data.len() > 16 * 1024 * 1024 {
        return None;
    }
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = options.read_info(Cursor::new(data)).ok()?;
    let w = u32::from(decoder.width());
    let h = u32::from(decoder.height());
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    let mut canvas = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut frames = Vec::new();
    let mut delays = Vec::new();
    while let Some(frame) = decoder.read_next_frame().ok()? {
        if frames.len() >= MAX_FRAMES {
            break;
        }
        blit_gif_frame(&mut canvas, w, frame);
        frames.push(RgbaImage {
            width: w,
            height: h,
            pixels: canvas.clone(),
        });
        delays.push(u16::from(frame.delay).saturating_mul(10).max(20));
    }
    if frames.is_empty() {
        None
    } else {
        Some((frames, delays))
    }
}

fn blit_gif_frame(canvas: &mut [u8], canvas_w: u32, frame: &gif::Frame<'_>) {
    let fw = u32::from(frame.width);
    let fh = u32::from(frame.height);
    let ox = u32::from(frame.left);
    let oy = u32::from(frame.top);
    for y in 0..fh {
        for x in 0..fw {
            let si = ((y as usize) * (fw as usize) + x as usize) * 4;
            if si + 4 > frame.buffer.len() {
                continue;
            }
            let a = frame.buffer[si + 3];
            if a == 0 {
                continue;
            }
            let dx = ox + x;
            let dy = oy + y;
            if dx >= canvas_w {
                continue;
            }
            let di = (dy as usize * canvas_w as usize + dx as usize) * 4;
            if di + 4 > canvas.len() {
                continue;
            }
            canvas[di..di + 4].copy_from_slice(&frame.buffer[si..si + 4]);
        }
    }
}

fn raster_svg_file(path: &Path) -> Option<RgbaImage> {
    let data = fs::read(path).ok()?;
    if data.is_empty() || data.len() > 1024 * 1024 {
        return None;
    }
    let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).ok()?;
    let size = tree.size();
    let w = size.width().ceil() as u32;
    let h = size.height().ceil() as u32;
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    Some(RgbaImage {
        width: w,
        height: h,
        pixels: pixmap.take(),
    })
}

impl ImageTheme {
    pub fn frame(&self, index: usize) -> &RgbaImage {
        if self.frames.is_empty() {
            &self.background
        } else {
            &self.frames[index % self.frames.len()]
        }
    }

    pub fn mask_origin(&self, frame: usize, blinking: bool) -> (f32, f32) {
        if blinking {
            return self.blink_at;
        }
        if self.mask_at.is_empty() {
            self.blink_at
        } else {
            self.mask_at[frame % self.mask_at.len()]
        }
    }

    pub fn pupil_center(&self, eye: usize, dx: f32, dy: f32) -> (f32, f32) {
        self.eyes[eye % self.eyes.len()].pupil_center(dx, dy)
    }
}

impl ThemeEye {
    pub fn pupil_center(&self, dx: f32, dy: f32) -> (f32, f32) {
        let arc = &self.arc;
        let dist = (dx * dx + dy * dy).sqrt();
        let mag = (dist / 80.0).clamp(0.0, 1.0);
        let aim = if dist > 1e-3 {
            dy.atan2(dx).to_degrees()
        } else {
            arc.rest_deg
        };
        let aim = clamp_arc(aim, arc.start_deg, arc.sweep_deg);
        let rest_t = forward_delta(arc.start_deg, arc.rest_deg).min(arc.sweep_deg);
        let aim_t = forward_delta(arc.start_deg, aim).min(arc.sweep_deg);
        let angle = arc.start_deg + rest_t + (aim_t - rest_t) * mag;
        let rest_rad = arc.rest_deg.to_radians();
        let origin_x = self.cx - arc.rx * rest_rad.cos();
        let origin_y = self.cy - arc.ry * rest_rad.sin();
        let rad = angle.to_radians();
        (origin_x + arc.rx * rad.cos(), origin_y + arc.ry * rad.sin())
    }
}

pub fn paint(
    theme: &ImageTheme,
    gif_frame: Option<usize>,
    blinking: bool,
    dx: f32,
    dy: f32,
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    if dst_w == 0 || dst_h == 0 {
        return;
    }
    let need = (dst_w as usize).saturating_mul(dst_h as usize).saturating_mul(4);
    if dst.len() < need {
        return;
    }
    blit_cover(&theme.background, dst, dst_w, dst_h);
    if let Some(frame) = gif_frame {
        blit_cover(theme.frame(frame), dst, dst_w, dst_h);
    }
    let mask_at = if let Some(frame) = gif_frame {
        Some(theme.mask_origin(frame, false))
    } else if blinking {
        Some(theme.mask_origin(0, true))
    } else {
        None
    };
    let under = if mask_at.is_some() {
        dst[..need].to_vec()
    } else {
        Vec::new()
    };
    for eye in &theme.eyes {
        let (px, py) = eye.pupil_center(dx, dy);
        blit_centered(&eye.pupil, px, py, theme.size, dst, dst_w, dst_h);
    }
    if let Some((mx, my)) = mask_at {
        cover_with_mask(&theme.mask, mx, my, theme.size, &under, dst, dst_w, dst_h);
    }
}

fn blit_cover(src: &RgbaImage, dst: &mut [u8], dst_w: u32, dst_h: u32) {
    for y in 0..dst_h {
        let sy = (y as u64 * u64::from(src.height) / u64::from(dst_h)) as u32;
        for x in 0..dst_w {
            let sx = (x as u64 * u64::from(src.width) / u64::from(dst_w)) as u32;
            let si = ((sy as usize) * (src.width as usize) + sx as usize) * 4;
            if si + 4 > src.pixels.len() {
                continue;
            }
            put(dst, dst_w, x, y, &src.pixels[si..si + 4]);
        }
    }
}

fn blit_centered(
    src: &RgbaImage,
    theme_x: f32,
    theme_y: f32,
    theme_size: u32,
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    if theme_size == 0 || src.width == 0 || src.height == 0 {
        return;
    }
    let scale_x = dst_w as f32 / theme_size as f32;
    let scale_y = dst_h as f32 / theme_size as f32;
    let dw = ((src.width as f32) * scale_x).round().max(1.0) as i32;
    let dh = ((src.height as f32) * scale_y).round().max(1.0) as i32;
    let left = (theme_x * scale_x).round() as i32 - dw / 2;
    let top = (theme_y * scale_y).round() as i32 - dh / 2;
    for y in 0..dh {
        let sy = (y as u64 * u64::from(src.height) / dh.max(1) as u64) as u32;
        for x in 0..dw {
            let dx = left + x;
            let dy = top + y;
            if dx < 0 || dy < 0 || dx as u32 >= dst_w || dy as u32 >= dst_h {
                continue;
            }
            let sx = (x as u64 * u64::from(src.width) / dw.max(1) as u64) as u32;
            let si = ((sy.min(src.height - 1) as usize) * (src.width as usize)
                + sx.min(src.width - 1) as usize)
                * 4;
            if si + 4 > src.pixels.len() {
                continue;
            }
            put(dst, dst_w, dx as u32, dy as u32, &src.pixels[si..si + 4]);
        }
    }
}

fn cover_with_mask(
    mask: &RgbaImage,
    theme_x: f32,
    theme_y: f32,
    theme_size: u32,
    under: &[u8],
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    if theme_size == 0 || mask.width == 0 || mask.height == 0 {
        return;
    }
    let scale_x = dst_w as f32 / theme_size as f32;
    let scale_y = dst_h as f32 / theme_size as f32;
    let left = (theme_x * scale_x).round() as i32;
    let top = (theme_y * scale_y).round() as i32;
    let dw = ((mask.width as f32) * scale_x).round().max(1.0) as i32;
    let dh = ((mask.height as f32) * scale_y).round().max(1.0) as i32;
    for y in 0..dh {
        for x in 0..dw {
            let dx = left + x;
            let dy = top + y;
            if dx < 0 || dy < 0 || dx as u32 >= dst_w || dy as u32 >= dst_h {
                continue;
            }
            let sx = (x as u64 * u64::from(mask.width) / dw.max(1) as u64) as u32;
            let sy = (y as u64 * u64::from(mask.height) / dh.max(1) as u64) as u32;
            let si = ((sy.min(mask.height - 1) as usize) * (mask.width as usize)
                + sx.min(mask.width - 1) as usize)
                * 4;
            if si + 3 >= mask.pixels.len() {
                continue;
            }
            if mask.pixels[si + 3] < 16 {
                continue;
            }
            let di = (dy as usize * dst_w as usize + dx as usize) * 4;
            if di + 4 > under.len() || di + 4 > dst.len() {
                continue;
            }
            dst[di..di + 4].copy_from_slice(&under[di..di + 4]);
        }
    }
}

fn premul(c: u8, a: u8) -> u8 {
    ((u16::from(c) * u16::from(a) + 127) / 255) as u8
}

fn put(dst: &mut [u8], dst_w: u32, x: u32, y: u32, px: &[u8]) {
    let a = px[3];
    if a == 0 {
        return;
    }
    let di = (y as usize * dst_w as usize + x as usize) * 4;
    if di + 4 > dst.len() {
        return;
    }
    if a == 255 {
        dst[di] = px[0];
        dst[di + 1] = px[1];
        dst[di + 2] = px[2];
        dst[di + 3] = 255;
        return;
    }
    let pr = premul(px[0], a);
    let pg = premul(px[1], a);
    let pb = premul(px[2], a);
    let af = a as f32 / 255.0;
    let inv = 1.0 - af;
    dst[di] = (pr as f32 + dst[di] as f32 * inv).round() as u8;
    dst[di + 1] = (pg as f32 + dst[di + 1] as f32 * inv).round() as u8;
    dst[di + 2] = (pb as f32 + dst[di + 2] as f32 * inv).round() as u8;
    let da = dst[di + 3] as f32 / 255.0;
    dst[di + 3] = ((af + da * inv) * 255.0).round() as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_reads_two_pupils_on_their_own_arcs() {
        let spec = parse_theme_xml(
            r#"
            <eyes size="220">
              <background file="background.png"/>
              <animation file="animation.gif"/>
              <eye cx="55.5" cy="128.5" pupil="pupil-left.png">
                <arc rx="6" ry="2" start="-60" end="60"/>
              </eye>
              <eye cx="111.5" cy="134.5" pupil="pupil-right.png">
                <arc rx="6" ry="2" start="120" end="240" rest="180"/>
              </eye>
              <mask file="mask.svg">
                <blink x="120" y="58"/>
                <frame n="0" x="120" y="40"/>
                <frame n="1" x="120" y="52"/>
              </mask>
            </eyes>
            "#,
        )
        .expect("xml");
        assert_eq!(spec.eyes.len(), 2);
        assert_eq!(spec.eyes[0].pupil, "pupil-left.png");
        assert_eq!(spec.eyes[1].pupil, "pupil-right.png");
        assert!((spec.eyes[0].arc.rx - 6.0).abs() < f32::EPSILON);
        assert!((spec.eyes[0].arc.ry - 2.0).abs() < f32::EPSILON);
        assert!((spec.eyes[0].arc.rest_deg).abs() < 0.01);
        assert!((spec.eyes[1].arc.rest_deg - 180.0).abs() < 0.01);
        assert!((spec.eyes[1].arc.sweep_deg - 120.0).abs() < 0.01);
        assert_eq!(spec.mask_at.len(), 2);
        assert!((spec.blink_at.1 - 58.0).abs() < f32::EPSILON);
    }

    #[test]
    fn pupil_rests_on_its_arc_and_the_other_eye_uses_another() {
        let theme = ImageTheme {
            size: 220,
            background: RgbaImage {
                width: 1,
                height: 1,
                pixels: vec![0, 0, 0, 255],
            },
            frames: Vec::new(),
            frame_ms: Vec::new(),
            eyes: vec![
                ThemeEye {
                    cx: 55.5,
                    cy: 128.5,
                    pupil: RgbaImage {
                        width: 1,
                        height: 1,
                        pixels: vec![0, 0, 0, 255],
                    },
                    arc: PupilArc {
                        rx: 6.0,
                        ry: 2.0,
                        start_deg: -60.0,
                        sweep_deg: 120.0,
                        rest_deg: 0.0,
                    },
                },
                ThemeEye {
                    cx: 111.5,
                    cy: 134.5,
                    pupil: RgbaImage {
                        width: 1,
                        height: 1,
                        pixels: vec![0, 0, 0, 255],
                    },
                    arc: PupilArc {
                        rx: 6.0,
                        ry: 2.0,
                        start_deg: 120.0,
                        sweep_deg: 120.0,
                        rest_deg: 180.0,
                    },
                },
            ],
            mask: RgbaImage {
                width: 1,
                height: 1,
                pixels: vec![0, 0, 0, 0],
            },
            mask_at: vec![(1.0, 2.0)],
            blink_at: (3.0, 4.0),
        };
        let (x, y) = theme.pupil_center(0, 0.0, 0.0);
        assert!((x - 55.5).abs() < 0.01);
        assert!((y - 128.5).abs() < 0.01);
        let (rx, ry) = theme.pupil_center(1, 0.0, 0.0);
        assert!((rx - 111.5).abs() < 0.01);
        assert!((ry - 134.5).abs() < 0.01);
        let (x, y) = theme.pupil_center(0, -1000.0, 0.0);
        assert!(x < 55.5);
        assert!((x - 55.5).abs() <= 6.0 + 0.05);
        assert!((y - 128.5).abs() <= 2.0 + 0.05);
        let (rx, ry) = theme.pupil_center(1, -1000.0, 0.0);
        assert!((rx - 111.5).abs() < 0.05);
        assert!((ry - 134.5).abs() < 0.05);
        let (rx, _) = theme.pupil_center(1, 1000.0, 0.0);
        assert!(rx > 111.5);
        assert_eq!(theme.mask_origin(3, false), (1.0, 2.0));
        assert_eq!(theme.mask_origin(0, true), (3.0, 4.0));
    }

    #[test]
    fn anime_uhh_theme_loads() {
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/eyes/anime-uhh");
        let theme = load_dir(&dir).expect("anime-uhh");
        assert_eq!(theme.size, 220);
        assert_eq!(theme.background.width, 220);
        assert_eq!(theme.frames.len(), 25);
        assert_eq!(theme.eyes.len(), 1);
        assert!((theme.eyes[0].cx - 147.0).abs() < 0.01);
        assert!((theme.eyes[0].cy - 68.0).abs() < 0.01);
        assert!((theme.eyes[0].arc.rx - 7.0).abs() < f32::EPSILON);
        assert!((theme.eyes[0].arc.sweep_deg - 360.0).abs() < 0.01);
        assert_eq!(theme.mask_at.len(), 25);
        assert!(theme.eyes[0].pupil.width > 0);
    }

    #[test]
    fn furry_girl_theme_loads() {
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/eyes/furry-girl");
        let theme = load_dir(&dir).expect("furry-girl");
        assert_eq!(theme.size, 220);
        assert_eq!(theme.background.width, 220);
        assert_eq!(theme.frames.len(), 52);
        assert_eq!(theme.eyes.len(), 2);
        assert_eq!(theme.mask_at.len(), 52);
        assert!(theme.eyes[0].pupil.width > 0);
        assert!(theme.eyes[1].pupil.width > 0);
        assert!(theme.eyes[0].arc.sweep_deg > 0.0);
        assert!(theme.eyes[1].arc.sweep_deg > 0.0);
        assert_ne!(theme.eyes[0].arc.rest_deg, theme.eyes[1].arc.rest_deg);
    }

    fn solid(w: u32, h: u32, px: [u8; 4]) -> RgbaImage {
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            pixels.extend_from_slice(&px);
        }
        RgbaImage {
            width: w,
            height: h,
            pixels,
        }
    }

    fn sample_theme(mask_alpha: u8) -> ImageTheme {
        ImageTheme {
            size: 2,
            background: solid(2, 2, [255, 0, 0, 255]),
            frames: vec![solid(2, 2, [0, 255, 0, 255])],
            frame_ms: vec![100],
            eyes: vec![ThemeEye {
                cx: 0.0,
                cy: 0.0,
                pupil: solid(1, 1, [0, 0, 255, 255]),
                arc: PupilArc {
                    rx: 1.0,
                    ry: 1.0,
                    start_deg: -180.0,
                    sweep_deg: 360.0,
                    rest_deg: 0.0,
                },
            }],
            mask: solid(1, 1, [0, 0, 0, mask_alpha]),
            mask_at: vec![(0.0, 0.0)],
            blink_at: (1.0, 0.0),
        }
    }

    #[test]
    fn idle_keeps_the_background_and_pupil_until_the_gif_plays() {
        let theme = sample_theme(255);
        let mut dst = vec![0u8; 2 * 2 * 4];
        paint(&theme, None, false, 0.0, 0.0, &mut dst, 2, 2);
        assert_eq!(&dst[0..4], &[0, 0, 255, 255]);
        assert_eq!(&dst[4..8], &[255, 0, 0, 255]);
        assert_eq!(&dst[8..12], &[255, 0, 0, 255]);

        paint(&theme, Some(0), false, 0.0, 0.0, &mut dst, 2, 2);
        assert_eq!(&dst[0..4], &[0, 255, 0, 255]);
        assert_eq!(&dst[4..8], &[0, 255, 0, 255]);

        let open = sample_theme(0);
        paint(&open, Some(0), false, 0.0, 0.0, &mut dst, 2, 2);
        assert_eq!(&dst[0..4], &[0, 0, 255, 255]);
        assert_eq!(&dst[4..8], &[0, 255, 0, 255]);
    }
}
