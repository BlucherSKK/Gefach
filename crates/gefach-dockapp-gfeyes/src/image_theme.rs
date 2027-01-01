// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! A picture eye theme is a directory with `theme.xml` and a square master PNG.
//!
//! The master stays on screen. Its eye sockets are empty, and the blink frames
//! are PNGs with those sockets transparent, so the master shows through them.
//! Each eye has its own pupil PNG and an SVG track. Three blink frames replace
//! one another on top of the pupils. A theme that still has a GIF, an arc per
//! eye, and a mask keeps the older playback.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use crate::theme::{search_roots, theme_name_ok};

const MAX_SIDE: u32 = 512;
/// A pupil PNG can be larger than the theme. It is drawn at `<eye size>`.
const MAX_IMAGE_SIDE: u32 = 2048;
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

/// Polyline sampled from an SVG path. `rest` is 0..1 along its length.
#[derive(Clone, Debug)]
pub struct PupilTrack {
    pub points: Vec<(f32, f32)>,
    pub len: Vec<f32>,
    pub rest: f32,
}

#[derive(Clone, Debug)]
pub enum EyeMotion {
    Arc(PupilArc),
    Track(PupilTrack),
}

#[derive(Clone, Debug)]
pub struct ThemeEye {
    pub cx: f32,
    pub cy: f32,
    pub pupil: RgbaImage,
    pub motion: EyeMotion,
    /// Drawn width in theme pixels. `0` uses the PNG width.
    pub draw_w: f32,
    /// Point of the PNG that sits on the curve, as a fraction of the image.
    pub anchor_x: f32,
    pub anchor_y: f32,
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
    /// Blink PNGs sit above the pupils. A GIF theme draws its frames underneath.
    pub frames_on_top: bool,
    /// Face drawn after the pupils. Clear pixels leave the iris visible.
    pub lid: Option<RgbaImage>,
    /// Idle top layer. A playing frame replaces it.
    pub top: Option<RgbaImage>,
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
    if spec.eyes.iter().all(|eye| eye.curve.is_some()) {
        return load_curved(dir, spec);
    }
    let background = decode_png_file(&dir.join(&spec.background))?;
    if background.width == 0 || background.height == 0 || background.width != background.height {
        return None;
    }
    let size = spec.size.unwrap_or(background.width).clamp(1, MAX_SIDE);
    if spec.eyes.is_empty() {
        return None;
    }
    let tracked = spec.eyes.iter().all(|eye| eye.track.is_some());
    if tracked {
        return load_tracked(dir, spec, background, size);
    }
    if spec.eyes.iter().any(|eye| eye.track.is_some()) {
        return None;
    }
    let (frames, frame_ms) = if spec.animation.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        decode_gif_file(&dir.join(spec.animation)).unwrap_or_default()
    };
    let mask = raster_svg_file(&dir.join(&spec.mask))?;
    let lid = load_lid(dir, &spec.lid)?;
    let mut eyes = Vec::with_capacity(spec.eyes.len());
    for eye in spec.eyes {
        let pupil = decode_png_file(&dir.join(&eye.pupil))?;
        let arc = eye.arc?;
        eyes.push(ThemeEye {
            cx: eye.cx,
            cy: eye.cy,
            pupil,
            motion: EyeMotion::Arc(arc),
            draw_w: 0.0,
            anchor_x: 0.5,
            anchor_y: 0.5,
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
        frames_on_top: false,
        lid,
        top: None,
    })
}

fn load_tracked(
    dir: &Path,
    spec: ThemeSpec,
    background: RgbaImage,
    size: u32,
) -> Option<ImageTheme> {
    if spec.frames.is_empty() {
        return None;
    }
    let lid = load_lid(dir, &spec.lid)?;
    let mut frames = Vec::with_capacity(spec.frames.len());
    let mut frame_ms = Vec::with_capacity(spec.frames.len());
    for (file, delay) in &spec.frames {
        frames.push(decode_png_file(&dir.join(file))?);
        frame_ms.push(*delay);
    }
    let mut eyes = Vec::with_capacity(spec.eyes.len());
    for eye in spec.eyes {
        let pupil = decode_png_file(&dir.join(&eye.pupil))?;
        let (file, rest) = eye.track?;
        let track = load_svg_track(&dir.join(file), rest)?;
        let (cx, cy) = track.point_at(track.rest);
        eyes.push(ThemeEye {
            cx,
            cy,
            pupil,
            motion: EyeMotion::Track(track),
            draw_w: 0.0,
            anchor_x: 0.5,
            anchor_y: 0.5,
        });
    }
    Some(ImageTheme {
        size,
        background,
        frames,
        frame_ms,
        eyes,
        mask: RgbaImage {
            width: 1,
            height: 1,
            pixels: vec![0, 0, 0, 0],
        },
        mask_at: Vec::new(),
        blink_at: (0.0, 0.0),
        frames_on_top: true,
        lid,
        top: None,
    })
}

fn load_curved(dir: &Path, spec: ThemeSpec) -> Option<ImageTheme> {
    let size = spec.size.unwrap_or(512).clamp(1, MAX_SIDE);
    let color = spec.background_color?;
    let background = solid_image(size, color);
    let top = decode_png_file(&dir.join(&spec.top))?;
    let mut frames = Vec::with_capacity(spec.frames.len());
    let mut frame_ms = Vec::with_capacity(spec.frames.len());
    for (file, delay) in &spec.frames {
        frames.push(decode_png_file(&dir.join(file))?);
        frame_ms.push(*delay);
    }
    let mut eyes = Vec::with_capacity(spec.eyes.len());
    for eye in spec.eyes {
        let pupil = decode_png_file(&dir.join(&eye.pupil))?;
        let (rest, points) = eye.curve?;
        let track = track_from_points(points, rest)?;
        let (cx, cy) = track.point_at(track.rest);
        let (anchor_x, anchor_y) = opaque_anchor(&pupil);
        eyes.push(ThemeEye {
            cx,
            cy,
            draw_w: eye.draw_size,
            anchor_x,
            anchor_y,
            pupil,
            motion: EyeMotion::Track(track),
        });
    }
    Some(ImageTheme {
        size,
        background,
        frames,
        frame_ms,
        eyes,
        mask: RgbaImage {
            width: 1,
            height: 1,
            pixels: vec![0, 0, 0, 0],
        },
        mask_at: Vec::new(),
        blink_at: (0.0, 0.0),
        frames_on_top: true,
        lid: None,
        top: Some(top),
    })
}

fn solid_image(size: u32, color: [u8; 4]) -> RgbaImage {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for _ in 0..size * size {
        pixels.extend_from_slice(&color);
    }
    RgbaImage {
        width: size,
        height: size,
        pixels,
    }
}

fn opaque_anchor(image: &RgbaImage) -> (f32, f32) {
    let mut count = 0u64;
    let mut sx = 0u64;
    let mut sy = 0u64;
    for y in 0..image.height {
        for x in 0..image.width {
            let index = ((y * image.width + x) * 4 + 3) as usize;
            if image.pixels.get(index).copied().unwrap_or(0) > 20 {
                sx += u64::from(x);
                sy += u64::from(y);
                count += 1;
            }
        }
    }
    if count == 0 || image.width == 0 || image.height == 0 {
        return (0.5, 0.5);
    }
    (sx as f32 / count as f32 / image.width as f32, sy as f32 / count as f32 / image.height as f32)
}

fn track_from_points(points: Vec<(f32, f32)>, rest: f32) -> Option<PupilTrack> {
    if points.len() < 2 {
        return None;
    }
    let mut len = Vec::with_capacity(points.len());
    let mut acc = 0.0;
    len.push(0.0);
    for pair in points.windows(2) {
        let dx = pair[1].0 - pair[0].0;
        let dy = pair[1].1 - pair[0].1;
        acc += (dx * dx + dy * dy).sqrt();
        len.push(acc);
    }
    if acc < 0.5 {
        return None;
    }
    Some(PupilTrack {
        points,
        len,
        rest: rest.clamp(0.0, 1.0),
    })
}

fn load_lid(dir: &Path, name: &str) -> Option<Option<RgbaImage>> {
    if name.is_empty() {
        return Some(None);
    }
    decode_png_file(&dir.join(name)).map(Some)
}

struct EyeSpec {
    cx: f32,
    cy: f32,
    pupil: String,
    draw_size: f32,
    arc: Option<PupilArc>,
    track: Option<(String, f32)>,
    curve: Option<(f32, Vec<(f32, f32)>)>,
}

struct ThemeSpec {
    size: Option<u32>,
    background: String,
    background_color: Option<[u8; 4]>,
    top: String,
    animation: String,
    mask: String,
    lid: String,
    frames: Vec<(String, u16)>,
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
        background_color: None,
        top: String::new(),
        animation: String::new(),
        mask: String::new(),
        lid: String::new(),
        frames: Vec::new(),
        eyes: Vec::new(),
        mask_at: Vec::new(),
        blink_at: (0.0, 0.0),
    };
    for node in root.children().filter(|n| n.is_element()) {
        match node.tag_name().name() {
            "background" => {
                if let Some(color) = node.attribute("color").and_then(parse_hex_color) {
                    spec.background_color = Some(color);
                }
                spec.background = file_attr(node);
            }
            "top" => spec.top = file_attr(node),
            "animation" => spec.animation = file_attr(node),
            "frames" => {
                let fallback = frame_delay(node).unwrap_or(DEFAULT_FRAME_MS);
                for child in node.children().filter(|n| n.is_element()) {
                    if child.tag_name().name() != "frame" {
                        continue;
                    }
                    let file = file_attr(child);
                    if file.is_empty() {
                        return None;
                    }
                    let delay = frame_delay(child).unwrap_or(fallback);
                    spec.frames.push((file, delay));
                }
            }
            "eye" => {
                let eye = parse_eye(node)?;
                spec.eyes.push(eye);
            }
            "lid" => spec.lid = file_attr(node),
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
    let tracked = spec.eyes.iter().all(|eye| eye.track.is_some());
    let curved = spec.eyes.iter().all(|eye| eye.curve.is_some());
    if spec.eyes.is_empty() {
        return None;
    }
    if curved {
        if spec.background_color.is_none() || spec.top.is_empty() {
            return None;
        }
    } else if spec.background.is_empty() {
        return None;
    } else if tracked {
        if spec.frames.is_empty() {
            return None;
        }
    } else if spec.mask.is_empty() || spec.eyes.iter().any(|eye| eye.arc.is_none()) {
        return None;
    }
    if (!spec.background.is_empty() && !file_name_ok(&spec.background))
        || (!spec.top.is_empty() && !file_name_ok(&spec.top))
        || (!spec.animation.is_empty() && !file_name_ok(&spec.animation))
        || (!spec.mask.is_empty() && !file_name_ok(&spec.mask))
        || (!spec.lid.is_empty() && !file_name_ok(&spec.lid))
    {
        return None;
    }
    if spec.frames.iter().any(|(file, _)| !file_name_ok(file)) {
        return None;
    }
    if spec.eyes.iter().any(|eye| !file_name_ok(&eye.pupil)) {
        return None;
    }
    if spec.eyes.iter().any(|eye| eye.track.as_ref().is_some_and(|(file, _)| !file_name_ok(file))) {
        return None;
    }
    Some(spec)
}

const DEFAULT_FRAME_MS: u16 = 80;

fn frame_delay(node: roxmltree::Node<'_, '_>) -> Option<u16> {
    let raw = node.attribute("delay")?;
    let ms: f32 = raw.trim().parse().ok()?;
    if !ms.is_finite() || ms < 0.0 {
        return None;
    }
    Some((ms.round() as u16).clamp(20, 5_000))
}

fn parse_eye(node: roxmltree::Node<'_, '_>) -> Option<EyeSpec> {
    let pupil = node.attribute("pupil").unwrap_or("").trim().to_string();
    if pupil.is_empty() {
        return None;
    }
    let draw_size = finite_attr(node, "size").unwrap_or(0.0).max(0.0);
    if let Some(curve_node) =
        node.children().find(|n| n.is_element() && n.tag_name().name() == "curve")
    {
        let rest = finite_attr(curve_node, "rest").unwrap_or(0.5).clamp(0.0, 1.0);
        let mut points = Vec::new();
        for child in curve_node.children().filter(|n| n.is_element()) {
            if child.tag_name().name() != "point" {
                continue;
            }
            points.push((finite_attr(child, "x")?, finite_attr(child, "y")?));
        }
        if points.len() < 2 {
            return None;
        }
        return Some(EyeSpec {
            cx: num_attr(node, "cx"),
            cy: num_attr(node, "cy"),
            pupil,
            draw_size,
            arc: None,
            track: None,
            curve: Some((rest, points)),
        });
    }
    if let Some(track_node) =
        node.children().find(|n| n.is_element() && n.tag_name().name() == "track")
    {
        let file = file_attr(track_node);
        if file.is_empty() {
            return None;
        }
        let rest = finite_attr(track_node, "rest").unwrap_or(0.5).clamp(0.0, 1.0);
        return Some(EyeSpec {
            cx: num_attr(node, "cx"),
            cy: num_attr(node, "cy"),
            pupil,
            draw_size,
            arc: None,
            track: Some((file, rest)),
            curve: None,
        });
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
        draw_size,
        arc: Some(PupilArc {
            rx,
            ry,
            start_deg: start,
            sweep_deg: sweep,
            rest_deg: clamp_arc(rest, start, sweep),
        }),
        track: None,
        curve: None,
    })
}

fn parse_hex_color(raw: &str) -> Option<[u8; 4]> {
    let hex = raw.trim().strip_prefix('#')?;
    let byte = |s: &str| u8::from_str_radix(s, 16).ok();
    match hex.len() {
        3 | 4 => {
            let r = byte(&hex[0..1])? * 17;
            let g = byte(&hex[1..2])? * 17;
            let b = byte(&hex[2..3])? * 17;
            let a = if hex.len() == 4 {
                byte(&hex[3..4])? * 17
            } else {
                255
            };
            Some([r, g, b, a])
        }
        6 | 8 => {
            let r = byte(&hex[0..2])?;
            let g = byte(&hex[2..4])?;
            let b = byte(&hex[4..6])?;
            let a = if hex.len() == 8 {
                byte(&hex[6..8])?
            } else {
                255
            };
            Some([r, g, b, a])
        }
        _ => None,
    }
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
    if w == 0 || h == 0 || w > MAX_IMAGE_SIDE || h > MAX_IMAGE_SIDE {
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
    if w == 0 || h == 0 || w > MAX_IMAGE_SIDE || h > MAX_IMAGE_SIDE {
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
    if w == 0 || h == 0 || w > MAX_IMAGE_SIDE || h > MAX_IMAGE_SIDE {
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

fn load_svg_track(path: &Path, rest: f32) -> Option<PupilTrack> {
    let data = fs::read(path).ok()?;
    load_svg_bytes(&data, rest)
}

fn load_svg_bytes(data: &[u8], rest: f32) -> Option<PupilTrack> {
    if data.is_empty() || data.len() > 256 * 1024 {
        return None;
    }
    let tree = resvg::usvg::Tree::from_data(data, &resvg::usvg::Options::default()).ok()?;
    let mut points = Vec::new();
    collect_track_points(tree.root(), &mut points);
    let points = dedupe_points(points);
    if points.len() < 2 {
        return None;
    }
    let mut len = Vec::with_capacity(points.len());
    len.push(0.0);
    for pair in points.windows(2) {
        let dx = pair[1].0 - pair[0].0;
        let dy = pair[1].1 - pair[0].1;
        len.push(len.last().copied().unwrap_or(0.0) + (dx * dx + dy * dy).sqrt());
    }
    let total = *len.last()?;
    if total < 0.5 {
        return None;
    }
    Some(PupilTrack {
        points,
        len,
        rest: rest.clamp(0.0, 1.0),
    })
}

fn collect_track_points(group: &resvg::usvg::Group, out: &mut Vec<(f32, f32)>) {
    for node in group.children() {
        match node {
            resvg::usvg::Node::Group(child) => collect_track_points(child, out),
            resvg::usvg::Node::Path(path) => {
                let Some(data) = path.data().clone().transform(path.abs_transform()) else {
                    continue;
                };
                flatten_path(&data, out);
            }
            _ => {}
        }
    }
}

fn flatten_path(path: &resvg::usvg::tiny_skia_path::Path, out: &mut Vec<(f32, f32)>) {
    use resvg::usvg::tiny_skia_path::PathSegment;
    let mut cursor = (0.0, 0.0);
    let mut start = (0.0, 0.0);
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                cursor = (p.x, p.y);
                start = cursor;
                push_point(out, cursor);
            }
            PathSegment::LineTo(p) => {
                cursor = (p.x, p.y);
                push_point(out, cursor);
            }
            PathSegment::QuadTo(c, p) => {
                sample_quad(cursor, (c.x, c.y), (p.x, p.y), out);
                cursor = (p.x, p.y);
            }
            PathSegment::CubicTo(c1, c2, p) => {
                sample_cubic(cursor, (c1.x, c1.y), (c2.x, c2.y), (p.x, p.y), out);
                cursor = (p.x, p.y);
            }
            PathSegment::Close => {
                push_point(out, start);
                cursor = start;
            }
        }
    }
}

fn push_point(out: &mut Vec<(f32, f32)>, point: (f32, f32)) {
    if let Some(prev) = out.last() {
        let dx = point.0 - prev.0;
        let dy = point.1 - prev.1;
        if dx * dx + dy * dy < 0.01 {
            return;
        }
    }
    out.push(point);
}

fn sample_quad(p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), out: &mut Vec<(f32, f32)>) {
    for step in 1..=8 {
        let t = step as f32 / 8.0;
        let u = 1.0 - t;
        push_point(
            out,
            (
                u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0,
                u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1,
            ),
        );
    }
}

fn sample_cubic(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    out: &mut Vec<(f32, f32)>,
) {
    for step in 1..=8 {
        let t = step as f32 / 8.0;
        let u = 1.0 - t;
        push_point(
            out,
            (
                u * u * u * p0.0
                    + 3.0 * u * u * t * p1.0
                    + 3.0 * u * t * t * p2.0
                    + t * t * t * p3.0,
                u * u * u * p0.1
                    + 3.0 * u * u * t * p1.1
                    + 3.0 * u * t * t * p2.1
                    + t * t * t * p3.1,
            ),
        );
    }
}

fn dedupe_points(points: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    let mut out = Vec::with_capacity(points.len());
    for point in points {
        push_point(&mut out, point);
    }
    out
}

impl PupilTrack {
    fn point_at(&self, t: f32) -> (f32, f32) {
        let total = *self.len.last().unwrap_or(&0.0);
        if self.points.len() < 2 || total <= 0.0 {
            return self.points.first().copied().unwrap_or((0.0, 0.0));
        }
        let target = t.clamp(0.0, 1.0) * total;
        let index = self.len.iter().position(|mark| *mark >= target).unwrap_or(self.len.len() - 1);
        if index == 0 {
            return self.points[0];
        }
        let prev = self.len[index - 1];
        let next = self.len[index];
        let span = (next - prev).max(1e-4);
        let u = ((target - prev) / span).clamp(0.0, 1.0);
        let a = self.points[index - 1];
        let b = self.points[index];
        (a.0 + (b.0 - a.0) * u, a.1 + (b.1 - a.1) * u)
    }

    /// Slide from the rest point toward the end the pointer is looking at.
    /// A look perpendicular to the track stays put. `mag` is 0 at rest and 1
    /// when the pointer is 80 px or more away, the same reach as the arcs.
    fn point(&self, dx: f32, dy: f32) -> (f32, f32) {
        let dist = (dx * dx + dy * dy).sqrt();
        let mag = (dist / 80.0).clamp(0.0, 1.0);
        if mag < 1e-3 {
            return self.point_at(self.rest);
        }
        let (sx, sy) = self.points[0];
        let (ex, ey) = *self.points.last().unwrap_or(&(sx, sy));
        let cx = ex - sx;
        let cy = ey - sy;
        let chord = (cx * cx + cy * cy).sqrt();
        if chord < 1e-3 {
            return self.point_at(self.rest);
        }
        let along = (dx / dist) * (cx / chord) + (dy / dist) * (cy / chord);
        let t = if along >= 0.0 {
            self.rest + (1.0 - self.rest) * along * mag
        } else {
            self.rest + self.rest * along * mag
        };
        self.point_at(t.clamp(0.0, 1.0))
    }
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

    #[cfg(test)]
    pub fn pupil_center(&self, eye: usize, dx: f32, dy: f32) -> (f32, f32) {
        self.eyes[eye % self.eyes.len()].pupil_center(dx, dy)
    }
}

impl ThemeEye {
    pub fn pupil_center(&self, dx: f32, dy: f32) -> (f32, f32) {
        let arc = match &self.motion {
            EyeMotion::Track(track) => return track.point(dx, dy),
            EyeMotion::Arc(arc) => arc,
        };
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
    if let Some(frame) = gif_frame.filter(|_| !theme.frames_on_top) {
        blit_cover(theme.frame(frame), dst, dst_w, dst_h);
    }
    let mask_at = if theme.frames_on_top {
        None
    } else if let Some(frame) = gif_frame {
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
        blit_anchored(
            &eye.pupil,
            px,
            py,
            theme.size,
            eye.draw_w,
            eye.anchor_x,
            eye.anchor_y,
            dst,
            dst_w,
            dst_h,
        );
    }
    if let Some(lid) = &theme.lid {
        blit_cover(lid, dst, dst_w, dst_h);
    }
    if theme.frames_on_top {
        if let Some(frame) = gif_frame {
            blit_cover(theme.frame(frame), dst, dst_w, dst_h);
        } else if let Some(top) = &theme.top {
            blit_cover(top, dst, dst_w, dst_h);
        }
    } else if let Some((mx, my)) = mask_at {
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

fn blit_anchored(
    src: &RgbaImage,
    theme_x: f32,
    theme_y: f32,
    theme_size: u32,
    draw_w: f32,
    anchor_x: f32,
    anchor_y: f32,
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    if theme_size == 0 || src.width == 0 || src.height == 0 {
        return;
    }
    let scale_x = dst_w as f32 / theme_size as f32;
    let scale_y = dst_h as f32 / theme_size as f32;
    let theme_w = if draw_w > 0.0 {
        draw_w
    } else {
        src.width as f32
    };
    let theme_h = theme_w * src.height as f32 / src.width as f32;
    let dw = (theme_w * scale_x).round().max(1.0) as i32;
    let dh = (theme_h * scale_y).round().max(1.0) as i32;
    let left =
        (theme_x * scale_x).round() as i32 - (anchor_x.clamp(0.0, 1.0) * dw as f32).floor() as i32;
    let top =
        (theme_y * scale_y).round() as i32 - (anchor_y.clamp(0.0, 1.0) * dh as f32).floor() as i32;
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
        let left = spec.eyes[0].arc.as_ref().expect("arc");
        let right = spec.eyes[1].arc.as_ref().expect("arc");
        assert!((left.rx - 6.0).abs() < f32::EPSILON);
        assert!((left.ry - 2.0).abs() < f32::EPSILON);
        assert!(left.rest_deg.abs() < 0.01);
        assert!((right.rest_deg - 180.0).abs() < 0.01);
        assert!((right.sweep_deg - 120.0).abs() < 0.01);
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
                    motion: EyeMotion::Arc(PupilArc {
                        rx: 6.0,
                        ry: 2.0,
                        start_deg: -60.0,
                        sweep_deg: 120.0,
                        rest_deg: 0.0,
                    }),
                    draw_w: 0.0,
                    anchor_x: 0.5,
                    anchor_y: 0.5,
                },
                ThemeEye {
                    cx: 111.5,
                    cy: 134.5,
                    pupil: RgbaImage {
                        width: 1,
                        height: 1,
                        pixels: vec![0, 0, 0, 255],
                    },
                    motion: EyeMotion::Arc(PupilArc {
                        rx: 6.0,
                        ry: 2.0,
                        start_deg: 120.0,
                        sweep_deg: 120.0,
                        rest_deg: 180.0,
                    }),
                    draw_w: 0.0,
                    anchor_x: 0.5,
                    anchor_y: 0.5,
                },
            ],
            mask: RgbaImage {
                width: 1,
                height: 1,
                pixels: vec![0, 0, 0, 0],
            },
            mask_at: vec![(1.0, 2.0)],
            blink_at: (3.0, 4.0),
            frames_on_top: false,
            lid: None,
            top: None,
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
        let EyeMotion::Arc(arc) = &theme.eyes[0].motion else {
            panic!("arc");
        };
        assert!((arc.rx - 7.0).abs() < f32::EPSILON);
        assert!((arc.sweep_deg - 360.0).abs() < 0.01);
        assert_eq!(theme.mask_at.len(), 25);
        assert!(theme.eyes[0].pupil.width > 0);
    }

    #[test]
    fn furry_girl_theme_loads() {
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/eyes/furry-girl");
        let theme = load_dir(&dir).expect("furry-girl");
        assert_eq!(theme.size, 512);
        assert!(theme.frames_on_top);
        assert!(theme.top.is_some());
        assert_eq!(theme.frames.len(), 3);
        assert_eq!(theme.frame_ms, vec![100, 233, 100]);
        assert_eq!(theme.eyes.len(), 2);
        assert!((theme.eyes[0].draw_w - 140.0).abs() < 0.1);
        let EyeMotion::Track(left) = &theme.eyes[0].motion else {
            panic!("curve");
        };
        let EyeMotion::Track(right) = &theme.eyes[1].motion else {
            panic!("curve");
        };
        assert!((left.rest - 0.5).abs() < 0.001);
        assert!((right.rest - 0.5).abs() < 0.001);
        let (x, y) = left.point(0.0, 0.0);
        assert!((x - 118.3).abs() < 1.0, "{x}");
        assert!((y - 309.2).abs() < 2.0, "{y}");
        let (moved, _) = left.point(-1000.0, 0.0);
        assert!(moved < x - 4.0, "{moved} {x}");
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
                motion: EyeMotion::Arc(PupilArc {
                    rx: 1.0,
                    ry: 1.0,
                    start_deg: -180.0,
                    sweep_deg: 360.0,
                    rest_deg: 0.0,
                }),
                draw_w: 0.0,
                anchor_x: 0.5,
                anchor_y: 0.5,
            }],
            mask: solid(1, 1, [0, 0, 0, mask_alpha]),
            mask_at: vec![(0.0, 0.0)],
            blink_at: (1.0, 0.0),
            frames_on_top: false,
            lid: None,
            top: None,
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

    #[test]
    fn xml_reads_svg_tracks_and_blink_frame_delays() {
        let spec = parse_theme_xml(
            r#"
            <eyes size="512">
              <background file="background.png"/>
              <frames delay="80">
                <frame file="blink-1.png" delay="100"/>
                <frame file="blink-2.png"/>
                <frame file="blink-3.png" delay="100"/>
              </frames>
              <eye pupil="pupil-left.png">
                <track file="track-left.svg" rest="0.25"/>
              </eye>
              <eye pupil="pupil-right.png">
                <track file="track-right.svg"/>
              </eye>
            </eyes>
            "#,
        )
        .expect("xml");
        assert!(spec.mask.is_empty());
        assert_eq!(spec.frames.len(), 3);
        assert_eq!(spec.frames[0].1, 100);
        assert_eq!(spec.frames[1].1, 80);
        assert_eq!(spec.frames[2].1, 100);
        assert_eq!(spec.eyes[0].track.as_ref().map(|t| t.0.as_str()), Some("track-left.svg"));
        assert!((spec.eyes[0].track.as_ref().unwrap().1 - 0.25).abs() < f32::EPSILON);
        assert!((spec.eyes[1].track.as_ref().unwrap().1 - 0.5).abs() < f32::EPSILON);
        assert!(spec.eyes[0].arc.is_none());
        assert!(spec.lid.is_empty());
    }

    #[test]
    fn lid_covers_the_pupil_and_a_clear_pixel_keeps_it() {
        let theme = ImageTheme {
            size: 2,
            background: solid(2, 2, [255, 0, 0, 255]),
            frames: Vec::new(),
            frame_ms: Vec::new(),
            eyes: vec![ThemeEye {
                cx: 0.0,
                cy: 0.0,
                pupil: solid(1, 1, [0, 0, 255, 255]),
                motion: EyeMotion::Track(PupilTrack {
                    points: vec![(0.0, 0.0), (1.0, 0.0)],
                    len: vec![0.0, 1.0],
                    rest: 0.0,
                }),
                draw_w: 0.0,
                anchor_x: 0.5,
                anchor_y: 0.5,
            }],
            mask: solid(1, 1, [0, 0, 0, 0]),
            mask_at: Vec::new(),
            blink_at: (0.0, 0.0),
            frames_on_top: true,
            lid: Some(RgbaImage {
                width: 2,
                height: 2,
                pixels: vec![
                    0, 0, 0, 255, //
                    0, 0, 0, 0, //
                    0, 0, 0, 0, //
                    0, 0, 0, 0,
                ],
            }),
            top: None,
        };
        let mut dst = vec![0u8; 2 * 2 * 4];
        paint(&theme, None, false, 0.0, 0.0, &mut dst, 2, 2);
        assert_eq!(&dst[0..4], &[0, 0, 0, 255]);
        assert_eq!(&dst[4..8], &[255, 0, 0, 255]);
    }

    #[test]
    fn pupil_rests_on_its_track_and_slides_toward_the_looked_at_end() {
        let track = PupilTrack {
            points: vec![(0.0, 10.0), (20.0, 10.0)],
            len: vec![0.0, 20.0],
            rest: 0.25,
        };
        let (x, y) = track.point(0.0, 0.0);
        assert!((x - 5.0).abs() < 0.01, "{x}");
        assert!((y - 10.0).abs() < 0.01);
        let (x, _) = track.point(1000.0, 0.0);
        assert!((x - 20.0).abs() < 0.01, "{x}");
        let (x, _) = track.point(-1000.0, 0.0);
        assert!(x.abs() < 0.01, "{x}");
        let (x, _) = track.point(0.0, 1000.0);
        assert!((x - 5.0).abs() < 0.01, "{x}");
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 40 40"><path fill="none" stroke="#fff" stroke-width="1" d="M 0,10 L 20,10"/></svg>"##;
        let loaded = load_svg_bytes(svg, 0.25).expect("svg");
        let (x, y) = loaded.point(0.0, 0.0);
        assert!((x - 5.0).abs() < 0.05, "{x},{y}");
    }

    #[test]
    fn blink_frame_replaces_the_top_layer_and_a_hole_keeps_the_pupil() {
        let theme = ImageTheme {
            size: 2,
            background: solid(2, 2, [255, 0, 0, 255]),
            frames: vec![RgbaImage {
                width: 2,
                height: 2,
                pixels: vec![
                    0, 255, 0, 0, //
                    0, 255, 0, 255, //
                    0, 255, 0, 255, //
                    0, 255, 0, 255,
                ],
            }],
            frame_ms: vec![100],
            eyes: vec![ThemeEye {
                cx: 0.0,
                cy: 0.0,
                pupil: solid(1, 1, [0, 0, 255, 255]),
                motion: EyeMotion::Track(PupilTrack {
                    points: vec![(0.0, 0.0), (1.0, 0.0)],
                    len: vec![0.0, 1.0],
                    rest: 0.0,
                }),
                draw_w: 0.0,
                anchor_x: 0.5,
                anchor_y: 0.5,
            }],
            mask: solid(1, 1, [0, 0, 0, 0]),
            mask_at: Vec::new(),
            blink_at: (0.0, 0.0),
            frames_on_top: true,
            lid: None,
            top: None,
        };
        let mut dst = vec![0u8; 2 * 2 * 4];
        paint(&theme, None, false, 0.0, 0.0, &mut dst, 2, 2);
        assert_eq!(&dst[0..4], &[0, 0, 255, 255]);
        assert_eq!(&dst[4..8], &[255, 0, 0, 255]);
        paint(&theme, Some(0), false, 0.0, 0.0, &mut dst, 2, 2);
        assert_eq!(&dst[0..4], &[0, 0, 255, 255]);
        assert_eq!(&dst[4..8], &[0, 255, 0, 255]);
    }

    #[test]
    fn xml_reads_a_color_background_and_curve_points() {
        let spec = parse_theme_xml(
            r##"
            <eyes size="512">
              <background color="#fff"/>
              <top file="mask-default.png"/>
              <frames>
                <frame file="blink-1.png" delay="100"/>
                <frame file="blink-2.png"/>
              </frames>
              <eye pupil="left.png" size="140">
                <curve rest="0.5">
                  <point x="110" y="310"/>
                  <point x="118" y="307"/>
                  <point x="126" y="310"/>
                </curve>
              </eye>
            </eyes>
            "##,
        )
        .expect("xml");
        assert_eq!(spec.background_color, Some([255, 255, 255, 255]));
        assert_eq!(spec.top, "mask-default.png");
        assert_eq!(spec.frames.len(), 2);
        assert_eq!(spec.frames[1].1, 80);
        let (rest, points) = spec.eyes[0].curve.clone().expect("curve");
        assert!((rest - 0.5).abs() < f32::EPSILON);
        assert_eq!(points.len(), 3);
        assert!((spec.eyes[0].draw_size - 140.0).abs() < f32::EPSILON);
    }
}
