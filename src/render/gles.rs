// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.
//! Custom GLES2 compositor renderer (`glow 0.16`) supporting `PixelBuffer`,
//! `wl_shm`, `wp_single_pixel_buffer_v1`, and `zwp_linux_dmabuf_v1`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Weak;

use anyhow::{Result, anyhow};
use glow::HasContext;
use wayland_server::Resource;
use wayland_server::backend::ObjectId;
use wayland_server::protocol::wl_buffer::WlBuffer;
use wayland_server::protocol::wl_output::Transform as WlTransform;
use wayland_server::protocol::wl_shm::Format as ShmFormat;
use wayland_server::protocol::wl_surface::WlSurface;

use crate::pzdc_guard::request_pzdc_guard;
use crate::render::RenderItem;
use crate::render::burn::{
    APERTURE_PANELS_FRAG_SRC, APPARITION_FRAG_SRC, BROKEN_GLASS_FRAG_SRC, BurnAnimation,
    BurnDirection, BurnMyWindowTheme, BurnSource, BurnWindowSnapshot, FIRE_FRAG_SRC,
    GLIDE_FRAG_SRC, INCINERATE_FRAG_SRC, MATRIX_FRAG_SRC, RGBWARP_FRAG_SRC,
};
use crate::render::egl::{EGLImageKHR, EglDevice, create_glow_context};
use crate::types::{Color32F, Fourcc, Logical, PixelBuffer, Rectangle, Transform};
use crate::wayland::compositor::SurfaceData;
use crate::wayland::dmabuf::DmabufData;
use crate::wayland::shm::{BufferData, with_shm_buffer_contents};

const QUAD_VERT_SRC: &str = r#"
attribute vec2 a_pos;
attribute vec2 a_uv;
uniform mat3 u_proj;
varying vec2 v_uv;
void main() {
    vec3 p = u_proj * vec3(a_pos, 1.0);
    gl_Position = vec4(p.xy, 0.0, 1.0);
    v_uv = a_uv;
}
"#;

const SOLID_VERT_SRC: &str = r#"
attribute vec2 a_pos;
attribute vec4 a_color;
uniform mat3 u_proj;
varying vec4 v_color;
void main() {
    vec3 p = u_proj * vec3(a_pos, 1.0);
    gl_Position = vec4(p.xy, 0.0, 1.0);
    v_color = a_color;
}
"#;

const TEX_FRAG_SRC: &str = r#"
precision mediump float;
uniform sampler2D u_tex;
uniform float u_swizzle_rb;
uniform float u_force_opaque;
uniform float u_alpha;
varying vec2 v_uv;
void main() {
    vec4 c = texture2D(u_tex, v_uv);
    if (u_swizzle_rb > 0.5) {
        c = c.bgra;
    }
    if (u_force_opaque > 0.5) {
        c.a = 1.0;
    }
    gl_FragColor = c * u_alpha;
}
"#;

const SOLID_FRAG_SRC: &str = r#"
precision mediump float;
varying vec4 v_color;
void main() {
    gl_FragColor = v_color;
}
"#;

const INITIAL_VBO_BYTES: i32 = 64 * 6 * 6 * 4;
const SURFACE_IDLE_EVICT_FRAMES: u64 = 120;

/// Drop a cached surface texture. A live `wl_shm` surface whose buffer was
/// already released has no pixels left except this texture.
fn evict_cached_surface(alive: bool, frames_since_draw: u64, pixels_only_in_texture: bool) -> bool {
    if !alive {
        return true;
    }
    frames_since_draw > SURFACE_IDLE_EVICT_FRAMES && !pixels_only_in_texture
}
const SURFACE_CACHE_SOFT_CAP: usize = 512;

fn texture_bytes(width: i32, height: i32) -> usize {
    (width.max(1) as usize).saturating_mul(height.max(1) as usize).saturating_mul(4)
}
/// `GL_BGRA`. GLES2 does not require it; a failed read falls back to `GL_RGBA`.
const GL_BGRA: u32 = 0x80E1;

struct CachedTexture {
    tex: glow::Texture,
    width: i32,
    height: i32,
    bytes: usize,
    swizzle_rb: bool,
    force_opaque: bool,
    egl_image: Option<EGLImageKHR>,
}

struct CachedPixelTex {
    owner: Weak<()>,
    entry: CachedTexture,
}

struct CachedSurfaceTex {
    commit_serial: u64,
    surface: WlSurface,
    last_used_gen: u64,
    entry: CachedTexture,
}

struct CachedBurnTex {
    owner: Weak<()>,
    tex: glow::Texture,
    width: i32,
    height: i32,
    baked_static: bool,
}

struct BurnProgram {
    program: glow::Program,
    u_proj: glow::UniformLocation,
    u_tex: glow::UniformLocation,
    u_progress: glow::UniformLocation,
    u_opening: Option<glow::UniformLocation>,
    u_seed: Option<glow::UniformLocation>,
    u_win_size: Option<glow::UniformLocation>,
    u_origin: Option<glow::UniformLocation>,
    u_pixelated: Option<glow::UniformLocation>,
}

struct BurnPrograms {
    fire: BurnProgram,
    rgbwarp: BurnProgram,
    incinerate: BurnProgram,
    matrix: BurnProgram,
    glide: BurnProgram,
    broken_glass: BurnProgram,
    apparition: BurnProgram,
    aperture_panels: BurnProgram,
}

impl BurnPrograms {
    unsafe fn compile(gl: &glow::Context) -> Result<Self> {
        unsafe {
            Ok(Self {
                fire: compile_burn_program(gl, "fire", FIRE_FRAG_SRC)?,
                rgbwarp: compile_burn_program(gl, "rgbwarp", RGBWARP_FRAG_SRC)?,
                incinerate: compile_burn_program(gl, "incinerate", INCINERATE_FRAG_SRC)?,
                matrix: compile_burn_program(gl, "matrix", MATRIX_FRAG_SRC)?,
                glide: compile_burn_program(gl, "glide", GLIDE_FRAG_SRC)?,
                broken_glass: compile_burn_program(gl, "broken-glass", BROKEN_GLASS_FRAG_SRC)?,
                apparition: compile_burn_program(gl, "apparition", APPARITION_FRAG_SRC)?,
                aperture_panels: compile_burn_program(
                    gl,
                    "aperture-panels",
                    APERTURE_PANELS_FRAG_SRC,
                )?,
            })
        }
    }

    fn for_theme(&self, theme: BurnMyWindowTheme) -> &BurnProgram {
        match theme {
            BurnMyWindowTheme::Fire | BurnMyWindowTheme::DoomFire => &self.fire,
            BurnMyWindowTheme::RgbWarp => &self.rgbwarp,
            BurnMyWindowTheme::Incinerate => &self.incinerate,
            BurnMyWindowTheme::Matrix => &self.matrix,
            BurnMyWindowTheme::Glide => &self.glide,
            BurnMyWindowTheme::BrokenGlass => &self.broken_glass,
            BurnMyWindowTheme::Apparition => &self.apparition,
            BurnMyWindowTheme::AperturePanels => &self.aperture_panels,
        }
    }
}

unsafe fn compile_burn_program(
    gl: &glow::Context,
    name: &str,
    frag_src: &str,
) -> Result<BurnProgram> {
    let program =
        unsafe { compile_program(gl, QUAD_VERT_SRC, frag_src, &[(0, "a_pos"), (1, "a_uv")])? };
    let u_proj = unsafe { gl.get_uniform_location(program, "u_proj") }
        .ok_or_else(|| anyhow!("missing {name} u_proj"))?;
    let u_tex = unsafe { gl.get_uniform_location(program, "u_tex") }
        .ok_or_else(|| anyhow!("missing {name} u_tex"))?;
    let u_progress = unsafe { gl.get_uniform_location(program, "u_progress") }
        .ok_or_else(|| anyhow!("missing {name} u_progress"))?;
    let u_opening = unsafe { gl.get_uniform_location(program, "u_opening") };
    let u_seed = unsafe { gl.get_uniform_location(program, "u_seed") };
    let u_win_size = unsafe { gl.get_uniform_location(program, "u_win_size") };
    let u_origin = unsafe { gl.get_uniform_location(program, "u_origin") };
    let u_pixelated = unsafe { gl.get_uniform_location(program, "u_pixelated") };
    Ok(BurnProgram {
        program,
        u_proj,
        u_tex,
        u_progress,
        u_opening,
        u_seed,
        u_win_size,
        u_origin,
        u_pixelated,
    })
}

pub struct GlesRenderer {
    gl: glow::Context,
    tex_program: glow::Program,
    solid_program: glow::Program,
    burn_programs: BurnPrograms,
    vbo: glow::Buffer,
    vbo_capacity: usize,
    solid_batch: Vec<f32>,
    frame_gen: u64,
    max_tex_size: i32,
    pixel_cache: HashMap<u64, CachedPixelTex>,
    surface_cache: HashMap<ObjectId, CachedSurfaceTex>,
    burn_fbo: Option<glow::Framebuffer>,
    burn_cache: HashMap<u64, CachedBurnTex>,
    tex_a_pos: Option<u32>,
    tex_a_uv: Option<u32>,
    solid_a_pos: Option<u32>,
    solid_a_color: Option<u32>,
    u_tex_proj: glow::UniformLocation,
    u_tex_sampler: glow::UniformLocation,
    u_tex_swizzle: glow::UniformLocation,
    u_tex_opaque: glow::UniformLocation,
    u_tex_alpha: glow::UniformLocation,
    u_solid_proj: glow::UniformLocation,
    /// Reused `glReadPixels` storage. Capture used to allocate two full-frame
    /// buffers on every screencopy. Both are dropped after a few frames with
    /// no capture session.
    readback_src: Vec<u8>,
    readback_dst: Vec<u8>,
    capture_idle: u32,
    captured_this_frame: bool,
    /// Single-GPU sessions drop the CPU copy once the texture is resident.
    release_cpu_copies: bool,
}

impl GlesRenderer {
    pub fn new() -> Result<Self> {
        let gl = create_glow_context();
        unsafe {
            let tex_program =
                compile_program(&gl, QUAD_VERT_SRC, TEX_FRAG_SRC, &[(0, "a_pos"), (1, "a_uv")])?;
            let solid_program = compile_program(
                &gl,
                SOLID_VERT_SRC,
                SOLID_FRAG_SRC,
                &[(0, "a_pos"), (1, "a_color")],
            )?;
            let burn_programs = BurnPrograms::compile(&gl)?;
            let max_tex_size = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE).clamp(1024, 8192);
            let vbo = gl.create_buffer().map_err(|e| anyhow!("create_buffer: {e}"))?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_size(glow::ARRAY_BUFFER, INITIAL_VBO_BYTES, glow::DYNAMIC_DRAW);

            let tex_a_pos = Some(0);
            let tex_a_uv = Some(1);
            let solid_a_pos = Some(0);
            let solid_a_color = Some(1);

            let u_tex_proj = gl
                .get_uniform_location(tex_program, "u_proj")
                .ok_or_else(|| anyhow!("missing u_proj"))?;
            let u_tex_sampler = gl
                .get_uniform_location(tex_program, "u_tex")
                .ok_or_else(|| anyhow!("missing u_tex"))?;
            let u_tex_swizzle = gl
                .get_uniform_location(tex_program, "u_swizzle_rb")
                .ok_or_else(|| anyhow!("missing u_swizzle_rb"))?;
            let u_tex_opaque = gl
                .get_uniform_location(tex_program, "u_force_opaque")
                .ok_or_else(|| anyhow!("missing u_force_opaque"))?;
            let u_tex_alpha = gl
                .get_uniform_location(tex_program, "u_alpha")
                .ok_or_else(|| anyhow!("missing u_alpha"))?;

            let u_solid_proj = gl
                .get_uniform_location(solid_program, "u_proj")
                .ok_or_else(|| anyhow!("missing solid u_proj"))?;

            Ok(Self {
                gl,
                tex_program,
                solid_program,
                burn_programs,
                vbo,
                vbo_capacity: INITIAL_VBO_BYTES as usize,
                solid_batch: Vec::with_capacity(64 * 6 * 6),
                frame_gen: 0,
                max_tex_size,
                pixel_cache: HashMap::new(),
                surface_cache: HashMap::new(),
                burn_fbo: None,
                burn_cache: HashMap::new(),
                tex_a_pos,
                tex_a_uv,
                solid_a_pos,
                solid_a_color,
                u_tex_proj,
                u_tex_sampler,
                u_tex_swizzle,
                u_tex_opaque,
                u_tex_alpha,
                u_solid_proj,
                readback_src: Vec::new(),
                readback_dst: Vec::new(),
                capture_idle: 0,
                captured_this_frame: false,
                release_cpu_copies: false,
            })
        }
    }

    /// Drop CPU pixel copies after they have been uploaded. Unsafe on a second
    /// GPU, which would upload the emptied buffer.
    pub fn enable_cpu_release(&mut self) {
        self.release_cpu_copies = true;
    }

    /// Release every cached GL texture and EGLImage on shutdown while the EGL context is current.
    pub fn cleanup(&mut self, egl: &EglDevice) {
        let old_pixels = std::mem::take(&mut self.pixel_cache);
        for (_, v) in old_pixels {
            self.delete_cached_texture(egl, v.entry);
        }
        let old_surfaces = std::mem::take(&mut self.surface_cache);
        for (_, v) in old_surfaces {
            self.delete_cached_texture(egl, v.entry);
        }
        let old_burns = std::mem::take(&mut self.burn_cache);
        for (_, v) in old_burns {
            unsafe {
                self.gl.delete_texture(v.tex);
            }
        }
        if let Some(fbo) = self.burn_fbo.take() {
            unsafe {
                self.gl.delete_framebuffer(fbo);
            }
        }
    }

    /// Pre-bake closing burn-my-window snapshots into offscreen textures before `prune_caches`
    /// can evict textures of just-closed surfaces on another output.
    pub fn bake_pending_burns(&mut self, egl: &EglDevice, animations: &[BurnAnimation]) {
        let mut any = false;
        let mut prev_fbo = None;
        let mut prev_vp = [0i32; 4];
        for anim in animations {
            let BurnSource::ClosedSnapshot(ref snap) = anim.source else {
                continue;
            };
            if self.burn_cache.get(&anim.id).is_some_and(|c| c.baked_static) {
                continue;
            }
            if !any {
                prev_fbo = current_framebuffer(&self.gl);
                unsafe {
                    self.gl.get_parameter_i32_slice(glow::VIEWPORT, &mut prev_vp);
                }
                any = true;
            }
            self.bake_snapshot_to_fbo(egl, anim.id, anim.owner_token(), snap);
        }
        if any {
            unsafe {
                self.gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fbo);
                self.gl.viewport(prev_vp[0], prev_vp[1], prev_vp[2], prev_vp[3]);
                self.gl.enable(glow::BLEND);
                self.gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            }
        }
    }

    /// Render a back-to-front list of `RenderItem`s into the currently bound framebuffer.
    pub fn render_items(
        &mut self,
        egl: &EglDevice,
        fb_width: i32,
        fb_height: i32,
        transform: Transform,
        clear: Color32F,
        items: &[RenderItem],
    ) {
        self.frame_gen = self.frame_gen.wrapping_add(1);
        if self.captured_this_frame {
            self.captured_this_frame = false;
            self.capture_idle = 0;
        } else {
            self.capture_idle = self.capture_idle.saturating_add(1);
            // PZDCguard: keep the readback buffers allocated and reuse them
            // instead of returning them to the OS after capture goes idle.
        }
        let prev_fbo = current_framebuffer(&self.gl);
        let (lw, lh) = transform.transform_size(fb_width.max(1), fb_height.max(1));
        let proj = build_output_projection(lw as f32, lh as f32, transform);

        unsafe {
            self.gl.viewport(0, 0, fb_width.max(1), fb_height.max(1));
            self.gl.disable(glow::DEPTH_TEST);
            self.gl.disable(glow::CULL_FACE);
            self.gl.enable(glow::BLEND);
            self.gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            self.gl.clear_color(clear.r, clear.g, clear.b, clear.a);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
        }

        self.solid_batch.clear();
        let mut active_program: Option<glow::Program> = None;

        for item in items {
            match item {
                RenderItem::BurnWindow {
                    burn_id,
                    owner,
                    theme,
                    direction,
                    progress,
                    seed,
                    origin,
                    window_rect,
                    effect_rect,
                    live_items,
                    snapshot,
                } => {
                    self.flush_solid_batch(&proj, &mut active_program);
                    let tex_opt = if let Some(snap) = snapshot {
                        if !self.burn_cache.get(burn_id).is_some_and(|c| c.baked_static) {
                            self.bake_snapshot_to_fbo(egl, *burn_id, owner.clone(), snap);
                        }
                        self.burn_cache.get(burn_id).map(|c| c.tex)
                    } else {
                        self.bake_live_items_to_fbo(
                            egl,
                            *burn_id,
                            owner.clone(),
                            window_rect.size,
                            live_items,
                        )
                    };
                    unsafe {
                        self.gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fbo);
                        self.gl.viewport(0, 0, fb_width.max(1), fb_height.max(1));
                        self.gl.disable(glow::DEPTH_TEST);
                        self.gl.disable(glow::CULL_FACE);
                        self.gl.enable(glow::BLEND);
                        self.gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
                    }
                    active_program = None;
                    if let Some(tex) = tex_opt {
                        let ww = window_rect.size.w.max(1) as f32;
                        let wh = window_rect.size.h.max(1) as f32;
                        let u0 = (effect_rect.loc.x - window_rect.loc.x) as f32 / ww;
                        let v0 = (effect_rect.loc.y - window_rect.loc.y) as f32 / wh;
                        let u1 = (effect_rect.loc.x + effect_rect.size.w - window_rect.loc.x)
                            as f32
                            / ww;
                        let v1 = (effect_rect.loc.y + effect_rect.size.h - window_rect.loc.y)
                            as f32
                            / wh;
                        let uv = [(u0, v0), (u1, v0), (u1, v1), (u0, v1)];
                        let opening = if matches!(direction, BurnDirection::Open) {
                            1.0
                        } else {
                            0.0
                        };
                        self.draw_burn_quad(
                            *theme,
                            &proj,
                            &mut active_program,
                            tex,
                            effect_rect.loc.x as f32,
                            effect_rect.loc.y as f32,
                            effect_rect.size.w as f32,
                            effect_rect.size.h as f32,
                            *progress,
                            opening,
                            *seed,
                            (ww, wh),
                            *origin,
                            uv,
                        );
                    }
                }
                other => self.render_basic_item(egl, &proj, &mut active_program, other),
            }
        }
        self.flush_solid_batch(&proj, &mut active_program);
        self.prune_caches(egl);
    }

    fn render_basic_item(
        &mut self,
        egl: &EglDevice,
        proj: &[f32; 9],
        active_program: &mut Option<glow::Program>,
        item: &RenderItem,
    ) {
        match item {
            RenderItem::Solid {
                rect,
                color,
            } => {
                push_solid_quad(
                    &mut self.solid_batch,
                    rect.loc.x as f32,
                    rect.loc.y as f32,
                    rect.size.w as f32,
                    rect.size.h as f32,
                    *color,
                );
            }
            RenderItem::Pixel {
                buffer,
                pos,
                size,
            } => {
                self.flush_solid_batch(proj, active_program);
                self.draw_pixel_buffer(
                    proj,
                    active_program,
                    buffer,
                    pos.x as f32,
                    pos.y as f32,
                    size.w as f32,
                    size.h as f32,
                );
            }
            RenderItem::Surface {
                surface,
                pos,
                size,
                clip,
            } => {
                self.flush_solid_batch(proj, active_program);
                let Some(sd) = SurfaceData::of(surface) else {
                    return;
                };
                let (maybe_buf, serial, alpha, viewport, buffer_tf, buffer_px, buffer_scale) = {
                    let st = sd.inner.lock().unwrap();
                    (
                        st.buffer.clone(),
                        st.commit_serial,
                        st.alpha,
                        st.viewport_src,
                        st.buffer_transform,
                        st.buffer_px,
                        st.buffer_scale,
                    )
                };
                let uv = surface_sample_uvs(viewport, buffer_px, buffer_scale, buffer_tf);
                let (dx, dy, dw, dh, uv) = if let Some(clip_rect) = clip {
                    let Some(cropped) = clip_quad_uv(
                        pos.x as f32,
                        pos.y as f32,
                        size.w as f32,
                        size.h as f32,
                        uv,
                        *clip_rect,
                    ) else {
                        return;
                    };
                    cropped
                } else {
                    (pos.x as f32, pos.y as f32, size.w as f32, size.h as f32, uv)
                };
                if let Some(buf) = maybe_buf {
                    self.draw_wl_buffer(
                        egl,
                        surface,
                        serial,
                        buffer_px,
                        &buf,
                        proj,
                        active_program,
                        dx,
                        dy,
                        dw,
                        dh,
                        alpha,
                        uv,
                    );
                } else if self
                    .surface_cache
                    .get(&surface.id())
                    .is_some_and(|c| c.commit_serial == serial)
                {
                    self.draw_cached_surface(
                        proj,
                        active_program,
                        surface,
                        dx,
                        dy,
                        dw,
                        dh,
                        alpha,
                        uv,
                    );
                }
            }
            RenderItem::BurnWindow {
                ..
            } => {}
        }
    }

    fn ensure_burn_fbo(&mut self) -> Option<glow::Framebuffer> {
        if let Some(fbo) = self.burn_fbo {
            return Some(fbo);
        }
        let fbo = unsafe { self.gl.create_framebuffer().ok() }?;
        self.burn_fbo = Some(fbo);
        Some(fbo)
    }

    fn ensure_burn_texture(
        &mut self,
        burn_id: u64,
        owner: Weak<()>,
        req_w: i32,
        req_h: i32,
    ) -> Option<glow::Texture> {
        let tw = req_w.max(1).min(self.max_tex_size);
        let th = req_h.max(1).min(self.max_tex_size);
        if let Some(existing) = self.burn_cache.get_mut(&burn_id) {
            if existing.width == tw && existing.height == th {
                existing.owner = owner;
                return Some(existing.tex);
            }
            unsafe {
                self.gl.delete_texture(existing.tex);
            }
            self.burn_cache.remove(&burn_id);
        }
        let tex = unsafe { self.gl.create_texture().ok() }?;
        unsafe {
            self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            self.gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                tw,
                th,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
        }
        self.burn_cache.insert(
            burn_id,
            CachedBurnTex {
                owner,
                tex,
                width: tw,
                height: th,
                baked_static: false,
            },
        );
        Some(tex)
    }

    fn bake_live_items_to_fbo(
        &mut self,
        egl: &EglDevice,
        burn_id: u64,
        owner: Weak<()>,
        win_size: crate::types::Size<i32, Logical>,
        live_items: &[RenderItem],
    ) -> Option<glow::Texture> {
        let fbo = self.ensure_burn_fbo()?;
        let tex = self.ensure_burn_texture(burn_id, owner, win_size.w, win_size.h)?;
        let (tw, th) = self.burn_cache.get(&burn_id).map(|c| (c.width, c.height))?;
        let ww = win_size.w.max(1) as f32;
        let wh = win_size.h.max(1) as f32;
        let fbo_proj = [2.0 / ww, 0.0, 0.0, 0.0, 2.0 / wh, 0.0, -1.0, -1.0, 1.0];
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            self.gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            if self.gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                return None;
            }
            self.gl.viewport(0, 0, tw, th);
            self.gl.disable(glow::DEPTH_TEST);
            self.gl.disable(glow::CULL_FACE);
            self.gl.enable(glow::BLEND);
            self.gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            self.gl.clear_color(0.0, 0.0, 0.0, 0.0);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
        }
        self.solid_batch.clear();
        let mut active_program: Option<glow::Program> = None;
        for item in live_items {
            self.render_basic_item(egl, &fbo_proj, &mut active_program, item);
        }
        self.flush_solid_batch(&fbo_proj, &mut active_program);
        Some(tex)
    }

    fn bake_snapshot_to_fbo(
        &mut self,
        _egl: &EglDevice,
        burn_id: u64,
        owner: Weak<()>,
        snapshot: &BurnWindowSnapshot,
    ) -> Option<glow::Texture> {
        let fbo = self.ensure_burn_fbo()?;
        let win_size = snapshot.outer_rect.size;
        let tex = self.ensure_burn_texture(burn_id, owner, win_size.w, win_size.h)?;
        let (tw, th) = self.burn_cache.get(&burn_id).map(|c| (c.width, c.height))?;
        let ww = win_size.w.max(1) as f32;
        let wh = win_size.h.max(1) as f32;
        let fbo_proj = [2.0 / ww, 0.0, 0.0, 0.0, 2.0 / wh, 0.0, -1.0, -1.0, 1.0];
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            self.gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            if self.gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                return None;
            }
            self.gl.viewport(0, 0, tw, th);
            self.gl.disable(glow::DEPTH_TEST);
            self.gl.disable(glow::CULL_FACE);
            self.gl.enable(glow::BLEND);
            self.gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            self.gl.clear_color(0.0, 0.0, 0.0, 0.0);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
        }

        self.solid_batch.clear();
        let mut active_program: Option<glow::Program> = None;

        if let Some((ref buf, pos, sz)) = snapshot.ssd_titlebar {
            self.draw_pixel_buffer(
                &fbo_proj,
                &mut active_program,
                buf,
                pos.x as f32,
                pos.y as f32,
                sz.w as f32,
                sz.h as f32,
            );
        }
        for (buf, pos, sz) in &snapshot.ssd_border_pixels {
            self.draw_pixel_buffer(
                &fbo_proj,
                &mut active_program,
                buf,
                pos.x as f32,
                pos.y as f32,
                sz.w as f32,
                sz.h as f32,
            );
        }
        for &(rect, color) in &snapshot.ssd_borders {
            push_solid_quad(
                &mut self.solid_batch,
                rect.loc.x as f32,
                rect.loc.y as f32,
                rect.size.w as f32,
                rect.size.h as f32,
                color,
            );
        }
        self.flush_solid_batch(&fbo_proj, &mut active_program);

        for part in &snapshot.surfaces {
            let (dx, dy, dw, dh, uv) = if let Some(clip_rect) = part.clip {
                let Some(cropped) = clip_quad_uv(
                    part.pos.x as f32,
                    part.pos.y as f32,
                    part.size.w as f32,
                    part.size.h as f32,
                    part.uv,
                    clip_rect,
                ) else {
                    continue;
                };
                cropped
            } else {
                (
                    part.pos.x as f32,
                    part.pos.y as f32,
                    part.size.w as f32,
                    part.size.h as f32,
                    part.uv,
                )
            };
            if let Some(color) = part.single_pixel {
                self.draw_solid_immediate(&fbo_proj, &mut active_program, dx, dy, dw, dh, color);
                continue;
            }
            let cached_info = self.surface_cache.get_mut(&part.surface_id).and_then(|c| {
                if c.commit_serial == part.commit_serial || part.shm_fallback.is_none() {
                    c.last_used_gen = self.frame_gen;
                    let e = &c.entry;
                    Some((
                        e.tex,
                        if e.swizzle_rb {
                            1.0
                        } else {
                            0.0
                        },
                        if e.force_opaque {
                            1.0
                        } else {
                            0.0
                        },
                    ))
                } else {
                    None
                }
            });
            if let Some((surf_tex, swizzle, opaque)) = cached_info {
                self.draw_texture(
                    &fbo_proj,
                    &mut active_program,
                    surf_tex,
                    dx,
                    dy,
                    dw,
                    dh,
                    swizzle,
                    opaque,
                    part.alpha,
                    uv,
                );
            } else if let Some(ref buf) = part.shm_fallback {
                let swizzle_rb = matches!(buf.format, Fourcc::ARGB8888 | Fourcc::XRGB8888);
                let force_opaque = matches!(buf.format, Fourcc::XRGB8888 | Fourcc::XBGR8888);
                let pixels = buf.bytes.lock();
                let uploaded = self.upload_rgba_texture(
                    &pixels,
                    buf.width,
                    buf.height,
                    swizzle_rb,
                    force_opaque,
                );
                drop(pixels);
                if let Ok(tmp) = uploaded {
                    let swizzle = if tmp.swizzle_rb {
                        1.0
                    } else {
                        0.0
                    };
                    let opaque = if tmp.force_opaque {
                        1.0
                    } else {
                        0.0
                    };
                    self.draw_texture(
                        &fbo_proj,
                        &mut active_program,
                        tmp.tex,
                        dx,
                        dy,
                        dw,
                        dh,
                        swizzle,
                        opaque,
                        part.alpha,
                        uv,
                    );
                    unsafe {
                        self.gl.delete_texture(tmp.tex);
                    }
                }
            }
        }
        self.flush_solid_batch(&fbo_proj, &mut active_program);

        if let Some(entry) = self.burn_cache.get_mut(&burn_id) {
            entry.baked_static = true;
        }
        Some(tex)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_burn_quad(
        &self,
        theme: BurnMyWindowTheme,
        proj: &[f32; 9],
        active_program: &mut Option<glow::Program>,
        tex: glow::Texture,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        progress: f32,
        opening: f32,
        seed: f32,
        win_size: (f32, f32),
        origin: (f32, f32),
        uv: [(f32, f32); 4],
    ) {
        let bp = self.burn_programs.for_theme(theme);
        let pixelated = if matches!(theme, BurnMyWindowTheme::DoomFire) {
            1.0
        } else {
            0.0
        };
        let verts = quad_vertices(x, y, w, h, uv);
        unsafe {
            if *active_program != Some(bp.program) {
                self.gl.use_program(Some(bp.program));
                self.gl.active_texture(glow::TEXTURE0);
                self.gl.uniform_1_i32(Some(&bp.u_tex), 0);
                self.gl.uniform_matrix_3_f32_slice(Some(&bp.u_proj), false, proj);
                *active_program = Some(bp.program);
            }
            self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            self.gl.uniform_1_f32(Some(&bp.u_progress), progress);
            if let Some(ref loc) = bp.u_opening {
                self.gl.uniform_1_f32(Some(loc), opening);
            }
            if let Some(ref loc) = bp.u_seed {
                self.gl.uniform_1_f32(Some(loc), seed);
            }
            if let Some(ref loc) = bp.u_win_size {
                self.gl.uniform_2_f32(Some(loc), win_size.0, win_size.1);
            }
            if let Some(ref loc) = bp.u_origin {
                self.gl.uniform_2_f32(Some(loc), origin.0, origin.1);
            }
            if let Some(ref loc) = bp.u_pixelated {
                self.gl.uniform_1_f32(Some(loc), pixelated);
            }
            self.upload_and_draw_tex_quad(&verts);
        }
    }

    fn flush_solid_batch(&mut self, proj: &[f32; 9], active_program: &mut Option<glow::Program>) {
        if self.solid_batch.is_empty() {
            return;
        }
        let vertex_count = (self.solid_batch.len() / 6) as i32;
        unsafe {
            if *active_program != Some(self.solid_program) {
                self.gl.use_program(Some(self.solid_program));
                self.gl.uniform_matrix_3_f32_slice(Some(&self.u_solid_proj), false, proj);
                *active_program = Some(self.solid_program);
            }
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            let byte_len = std::mem::size_of_val(self.solid_batch.as_slice());
            let bytes =
                std::slice::from_raw_parts(self.solid_batch.as_ptr().cast::<u8>(), byte_len);
            if byte_len > self.vbo_capacity {
                let new_cap = byte_len.next_power_of_two();
                self.gl.buffer_data_size(glow::ARRAY_BUFFER, new_cap as i32, glow::DYNAMIC_DRAW);
                self.vbo_capacity = new_cap;
            }
            self.gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
            if let Some(loc) = self.solid_a_pos {
                self.gl.enable_vertex_attrib_array(loc);
                self.gl.vertex_attrib_pointer_f32(loc, 2, glow::FLOAT, false, 24, 0);
            }
            if let Some(loc) = self.solid_a_color {
                self.gl.enable_vertex_attrib_array(loc);
                self.gl.vertex_attrib_pointer_f32(loc, 4, glow::FLOAT, false, 24, 8);
            }
            self.gl.draw_arrays(glow::TRIANGLES, 0, vertex_count);
        }
        self.solid_batch.clear();
    }

    fn prune_caches(&mut self, egl: &EglDevice) {
        let dead_pixels: Vec<u64> = self
            .pixel_cache
            .iter()
            .filter(|(_, v)| v.owner.strong_count() == 0)
            .map(|(k, _)| *k)
            .collect();
        for k in dead_pixels {
            if let Some(entry) = self.pixel_cache.remove(&k) {
                self.delete_cached_texture(egl, entry.entry);
            }
        }

        let dead_burns: Vec<u64> = self
            .burn_cache
            .iter()
            .filter(|(_, v)| v.owner.strong_count() == 0)
            .map(|(k, _)| *k)
            .collect();
        for k in dead_burns {
            if let Some(entry) = self.burn_cache.remove(&k) {
                unsafe {
                    self.gl.delete_texture(entry.tex);
                }
            }
        }

        let frame_gen = self.frame_gen;
        let mut dead_surfaces = Vec::new();
        for (id, c) in &self.surface_cache {
            let idle_for = frame_gen.saturating_sub(c.last_used_gen);
            let only_texture = SurfaceData::pixels_live_only_in_texture(&c.surface);
            if evict_cached_surface(c.surface.is_alive(), idle_for, only_texture) {
                dead_surfaces.push(id.clone());
            }
        }
        for id in dead_surfaces {
            if let Some(old) = self.surface_cache.remove(&id) {
                self.delete_cached_texture(egl, old.entry);
            }
        }

        if self.surface_cache.len() > SURFACE_CACHE_SOFT_CAP {
            let mut by_age: Vec<(u64, ObjectId)> = self
                .surface_cache
                .iter()
                .filter(|(_, c)| {
                    c.last_used_gen < frame_gen
                        && evict_cached_surface(
                            c.surface.is_alive(),
                            frame_gen.saturating_sub(c.last_used_gen),
                            SurfaceData::pixels_live_only_in_texture(&c.surface),
                        )
                })
                .map(|(id, c)| (c.last_used_gen, id.clone()))
                .collect();
            by_age.sort_unstable_by_key(|(g, _)| *g);
            let to_drop = self.surface_cache.len().saturating_sub(SURFACE_CACHE_SOFT_CAP);
            for (_, id) in by_age.into_iter().take(to_drop) {
                if let Some(old) = self.surface_cache.remove(&id) {
                    self.delete_cached_texture(egl, old.entry);
                }
            }
        }

        // Retained texture caches stay bounded: evict the oldest idle
        // surface textures once estimated VRAM exceeds the internal budget.
        let mut total: usize = self
            .pixel_cache
            .values()
            .map(|c| c.entry.bytes)
            .sum::<usize>()
            .saturating_add(self.surface_cache.values().map(|c| c.entry.bytes).sum::<usize>())
            .saturating_add(
                self.burn_cache.values().map(|c| texture_bytes(c.width, c.height)).sum::<usize>(),
            );
        if total > crate::render::pool::VRAM_CACHE_BYTES {
            let mut by_age: Vec<(u64, ObjectId)> = self
                .surface_cache
                .iter()
                .filter(|(_, c)| {
                    c.last_used_gen < frame_gen
                        && evict_cached_surface(
                            c.surface.is_alive(),
                            frame_gen.saturating_sub(c.last_used_gen),
                            SurfaceData::pixels_live_only_in_texture(&c.surface),
                        )
                })
                .map(|(id, c)| (c.last_used_gen, id.clone()))
                .collect();
            by_age.sort_unstable_by_key(|(g, _)| *g);
            for (_, id) in by_age {
                if total <= crate::render::pool::VRAM_CACHE_BYTES {
                    break;
                }
                if let Some(old) = self.surface_cache.remove(&id) {
                    total = total.saturating_sub(old.entry.bytes);
                    self.delete_cached_texture(egl, old.entry);
                }
            }
        }
    }

    /// Capture the current framebuffer into XRGB8888 (BGRX LE, top-to-bottom) bytes,
    /// un-transforming rotated/flipped outputs into logical upright orientation for `zwlr_screencopy`.
    /// The returned slice aliases `readback_dst` and is invalid after the next call.
    pub fn read_pixels_xrgb(
        &mut self,
        fb_width: i32,
        fb_height: i32,
        transform: Transform,
    ) -> (&[u8], u32, u32) {
        self.captured_this_frame = true;
        self.capture_idle = 0;
        let fw_i = fb_width.max(1);
        let fh_i = fb_height.max(1);
        let fw = fw_i as usize;
        let fh = fh_i as usize;
        let src_bytes = fw * fh * 4;
        let (lw_i, lh_i) = transform.transform_size(fw_i, fh_i);
        let lw = lw_i.max(1) as usize;
        let lh = lh_i.max(1) as usize;
        let dst_bytes = lw * lh * 4;
        if matches!(transform, Transform::Normal) {
            if !grow_bytes(&mut self.readback_dst, src_bytes) {
                return (&[], 0, 0);
            }
            let bgra = unsafe {
                let gl = &self.gl;
                let dst = &mut self.readback_dst[..src_bytes];
                while gl.get_error() != glow::NO_ERROR {}
                gl.read_pixels(
                    0,
                    0,
                    fw_i,
                    fh_i,
                    GL_BGRA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(dst)),
                );
                let ok = gl.get_error() == glow::NO_ERROR;
                if !ok {
                    while gl.get_error() != glow::NO_ERROR {}
                    gl.read_pixels(
                        0,
                        0,
                        fw_i,
                        fh_i,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelPackData::Slice(Some(dst)),
                    );
                }
                ok
            };
            flip_rows_inplace(&mut self.readback_dst[..src_bytes], fw, fh, bgra);
            return (&self.readback_dst[..src_bytes], lw as u32, lh as u32);
        }
        if !grow_bytes(&mut self.readback_src, src_bytes) {
            return (&[], 0, 0);
        }
        let bgra = unsafe {
            let gl = &self.gl;
            let src = &mut self.readback_src[..src_bytes];
            while gl.get_error() != glow::NO_ERROR {}
            gl.read_pixels(
                0,
                0,
                fw_i,
                fh_i,
                GL_BGRA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(src)),
            );
            let ok = gl.get_error() == glow::NO_ERROR;
            if !ok {
                while gl.get_error() != glow::NO_ERROR {}
                gl.read_pixels(
                    0,
                    0,
                    fw_i,
                    fh_i,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(src)),
                );
            }
            ok
        };
        if !grow_bytes(&mut self.readback_dst, dst_bytes) {
            return (&[], 0, 0);
        }
        swizzle_readback(
            &self.readback_src[..src_bytes],
            &mut self.readback_dst[..dst_bytes],
            fw,
            fh,
            lw,
            lh,
            transform,
            bgra,
        );
        (&self.readback_dst[..dst_bytes], lw as u32, lh as u32)
    }

    /// Number of offscreen burn-my-window textures currently retained.
    pub fn cached_burn_count(&self) -> usize {
        self.burn_cache.len()
    }

    /// Return whether `surface_id` already has a cached texture for `commit_serial`.
    pub fn has_cached_surface(&self, surface_id: &ObjectId, commit_serial: u64) -> bool {
        self.surface_cache.get(surface_id).is_some_and(|c| c.commit_serial == commit_serial)
    }

    /// Try importing `dmabuf` directly on `egl` and caching it under `(surface_id, commit_serial)`.
    pub fn try_import_dmabuf_surface(
        &mut self,
        egl: &EglDevice,
        surface: &WlSurface,
        commit_serial: u64,
        dmabuf: &DmabufData,
    ) -> bool {
        let Some(entry) = self.import_dmabuf_texture(egl, dmabuf) else {
            return false;
        };
        if let Some(old) = self.surface_cache.insert(
            surface.id(),
            CachedSurfaceTex {
                commit_serial,
                surface: surface.clone(),
                last_used_gen: self.frame_gen,
                entry,
            },
        ) {
            self.delete_cached_texture(egl, old.entry);
        }
        true
    }

    /// Upload an RGBA8 pixel buffer (top-to-bottom) and cache it under `(surface_id, commit_serial)`.
    #[allow(clippy::too_many_arguments)]
    pub fn cache_rgba_surface(
        &mut self,
        egl: &EglDevice,
        surface: &WlSurface,
        commit_serial: u64,
        rgba: &[u8],
        width: i32,
        height: i32,
        force_opaque: bool,
    ) {
        if let Ok(entry) = self.upload_rgba_texture(rgba, width, height, false, force_opaque) {
            if let Some(old) = self.surface_cache.insert(
                surface.id(),
                CachedSurfaceTex {
                    commit_serial,
                    surface: surface.clone(),
                    last_used_gen: self.frame_gen,
                    entry,
                },
            ) {
                self.delete_cached_texture(egl, old.entry);
            }
        }
    }

    /// Import `dmabuf` on the currently current EGL context, render it into a temporary FBO
    /// upright for `glReadPixels`, and return `(rgba, width, height, force_opaque)`.
    pub fn read_dmabuf_rgba(
        &self,
        egl: &EglDevice,
        dmabuf: &DmabufData,
    ) -> Option<(Vec<u8>, i32, i32, bool)> {
        let w = dmabuf.width;
        let h = dmabuf.height;
        if w <= 0 || h <= 0 {
            return None;
        }
        let src = self.import_dmabuf_texture(egl, dmabuf)?;
        let force_opaque = src.force_opaque;

        let dst_tex = match unsafe { self.gl.create_texture() } {
            Ok(t) => t,
            Err(_) => {
                self.delete_cached_texture(egl, src);
                return None;
            }
        };
        unsafe {
            self.gl.bind_texture(glow::TEXTURE_2D, Some(dst_tex));
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            self.gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                w,
                h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
        }

        let fbo = match unsafe { self.gl.create_framebuffer() } {
            Ok(f) => f,
            Err(_) => {
                unsafe {
                    self.gl.delete_texture(dst_tex);
                }
                self.delete_cached_texture(egl, src);
                return None;
            }
        };

        let result = unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            self.gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(dst_tex),
                0,
            );
            if self.gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                None
            } else {
                self.gl.viewport(0, 0, w, h);
                self.gl.disable(glow::DEPTH_TEST);
                self.gl.disable(glow::CULL_FACE);
                self.gl.disable(glow::BLEND);
                // Map (0, 0) UV (0, 0) -> NDC (-1, -1) (row 0 in glReadPixels) and (w, h) -> (+1, +1)
                // so read_pixels yields top-to-bottom RGBA with no CPU flip.
                let fbo_proj =
                    [2.0 / w as f32, 0.0, 0.0, 0.0, 2.0 / h as f32, 0.0, -1.0, -1.0, 1.0];
                let opaque = if force_opaque {
                    1.0
                } else {
                    0.0
                };
                let mut active_program = None;
                self.draw_texture(
                    &fbo_proj,
                    &mut active_program,
                    src.tex,
                    0.0,
                    0.0,
                    w as f32,
                    h as f32,
                    0.0,
                    opaque,
                    1.0,
                    FULL_UV,
                );
                let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
                self.gl.read_pixels(
                    0,
                    0,
                    w,
                    h,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut rgba)),
                );
                Some((rgba, w, h, force_opaque))
            }
        };

        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            self.gl.delete_framebuffer(fbo);
            self.gl.delete_texture(dst_tex);
        }
        self.delete_cached_texture(egl, src);
        result
    }

    fn import_dmabuf_texture(&self, egl: &EglDevice, dmabuf: &DmabufData) -> Option<CachedTexture> {
        let tex = match unsafe { self.gl.create_texture() } {
            Ok(tex) => tex,
            Err(_) => {
                request_pzdc_guard();
                return None;
            }
        };
        unsafe {
            self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            if let Some(egl_img) = egl.bind_dmabuf_to_current_texture(dmabuf) {
                let force_opaque =
                    dmabuf.format == Fourcc::XRGB8888.0 || dmabuf.format == Fourcc::XBGR8888.0;
                let width = dmabuf.width.max(1);
                let height = dmabuf.height.max(1);
                Some(CachedTexture {
                    tex,
                    width,
                    height,
                    bytes: texture_bytes(width, height),
                    swizzle_rb: false,
                    force_opaque,
                    egl_image: Some(egl_img),
                })
            } else {
                self.gl.delete_texture(tex);
                None
            }
        }
    }

    fn delete_cached_texture(&self, egl: &EglDevice, entry: CachedTexture) {
        if let Some(img) = entry.egl_image {
            egl.destroy_image(img);
        }
        unsafe {
            self.gl.delete_texture(entry.tex);
        }
    }

    fn draw_solid_immediate(
        &mut self,
        proj: &[f32; 9],
        active_program: &mut Option<glow::Program>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: Color32F,
    ) {
        self.solid_batch.clear();
        push_solid_quad(&mut self.solid_batch, x, y, w, h, color);
        self.flush_solid_batch(proj, active_program);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pixel_buffer(
        &mut self,
        proj: &[f32; 9],
        active_program: &mut Option<glow::Program>,
        buffer: &PixelBuffer,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    ) {
        let cached = self.pixel_cache.contains_key(&buffer.id);
        if !cached && buffer.bytes.is_empty() {
            return;
        }
        if !cached {
            let swizzle_rb = matches!(buffer.format, Fourcc::ARGB8888 | Fourcc::XRGB8888);
            let force_opaque = matches!(buffer.format, Fourcc::XRGB8888 | Fourcc::XBGR8888);
            let pixels = buffer.bytes.lock();
            let uploaded = self.upload_rgba_texture(
                &pixels,
                buffer.width,
                buffer.height,
                swizzle_rb,
                force_opaque,
            );
            drop(pixels);
            if let Ok(tex) = uploaded {
                self.pixel_cache.insert(
                    buffer.id,
                    CachedPixelTex {
                        owner: buffer.texture_owner(),
                        entry: tex,
                    },
                );
            }
        }
        if self.release_cpu_copies && self.pixel_cache.contains_key(&buffer.id) {
            buffer.bytes.discard();
        }
        if let Some(cached) = self.pixel_cache.get(&buffer.id) {
            let entry = &cached.entry;
            let tex = entry.tex;
            let swizzle = if entry.swizzle_rb {
                1.0
            } else {
                0.0
            };
            let opaque = if entry.force_opaque {
                1.0
            } else {
                0.0
            };
            self.draw_texture(proj, active_program, tex, x, y, w, h, swizzle, opaque, 1.0, FULL_UV);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_wl_buffer(
        &mut self,
        egl: &EglDevice,
        surface: &WlSurface,
        commit_serial: u64,
        buffer_px: (i32, i32),
        buf: &WlBuffer,
        proj: &[f32; 9],
        active_program: &mut Option<glow::Program>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        alpha: f32,
        uv: [(f32, f32); 4],
    ) {
        if let Some(BufferData::SinglePixel {
            r,
            g,
            b,
            a,
        }) = buf.data::<BufferData>()
        {
            let inv = 1.0 / (u32::MAX as f32);
            let af = *a as f32 * inv * alpha.clamp(0.0, 1.0);
            self.draw_solid_immediate(
                proj,
                active_program,
                x,
                y,
                w,
                h,
                Color32F::new(*r as f32 * inv * af, *g as f32 * inv * af, *b as f32 * inv * af, af),
            );
            return;
        }

        let surface_id = surface.id();
        let needs_upload = self
            .surface_cache
            .get(&surface_id)
            .map(|c| c.commit_serial != commit_serial)
            .unwrap_or(true);

        if needs_upload {
            match buf.data::<BufferData>() {
                Some(BufferData::Shm(_)) => {
                    let frame_gen = self.frame_gen;
                    let mut updated_in_place = false;
                    let mut copied = false;
                    let uploaded = with_shm_buffer_contents(buf, |bytes, spec| {
                        let (swizzle_rb, force_opaque) = match spec.format {
                            ShmFormat::Argb8888 => (true, false),
                            ShmFormat::Xrgb8888 => (true, true),
                            ShmFormat::Abgr8888 => (false, false),
                            ShmFormat::Xbgr8888 => (false, true),
                            _ => (true, false),
                        };
                        let packed = pack_rows(bytes, spec.width, spec.height, spec.stride);
                        if let Some(existing) = self.surface_cache.get_mut(&surface_id) {
                            let e = &existing.entry;
                            if e.egl_image.is_none()
                                && e.width == spec.width.max(1)
                                && e.height == spec.height.max(1)
                                && e.swizzle_rb == swizzle_rb
                                && e.force_opaque == force_opaque
                            {
                                unsafe {
                                    self.gl.bind_texture(glow::TEXTURE_2D, Some(e.tex));
                                    self.gl.tex_sub_image_2d(
                                        glow::TEXTURE_2D,
                                        0,
                                        0,
                                        0,
                                        e.width,
                                        e.height,
                                        glow::RGBA,
                                        glow::UNSIGNED_BYTE,
                                        glow::PixelUnpackData::Slice(Some(packed.as_ref())),
                                    );
                                }
                                existing.commit_serial = commit_serial;
                                existing.last_used_gen = frame_gen;
                                updated_in_place = true;
                                copied = true;
                                return None;
                            }
                        }
                        self.upload_rgba_texture(
                            packed.as_ref(),
                            spec.width,
                            spec.height,
                            swizzle_rb,
                            force_opaque,
                        )
                        .ok()
                    })
                    .flatten();
                    if !updated_in_place {
                        if let Some(entry) = uploaded {
                            if let Some(old) = self.surface_cache.insert(
                                surface_id.clone(),
                                CachedSurfaceTex {
                                    commit_serial,
                                    surface: surface.clone(),
                                    last_used_gen: self.frame_gen,
                                    entry,
                                },
                            ) {
                                self.delete_cached_texture(egl, old.entry);
                            }
                            copied = true;
                        }
                    }
                    if copied {
                        SurfaceData::release_copied_shm(surface);
                    }
                }
                Some(BufferData::Dmabuf(dmabuf)) => {
                    if let Some(entry) = self.import_dmabuf_texture(egl, dmabuf) {
                        if let Some(old) = self.surface_cache.insert(
                            surface_id.clone(),
                            CachedSurfaceTex {
                                commit_serial,
                                surface: surface.clone(),
                                last_used_gen: self.frame_gen,
                                entry,
                            },
                        ) {
                            self.delete_cached_texture(egl, old.entry);
                        }
                    }
                }
                _ => {}
            }
        }

        if let Some(cached) = self.surface_cache.get_mut(&surface_id) {
            let dims_match = cached.entry.width == buffer_px.0.max(1)
                && cached.entry.height == buffer_px.1.max(1);
            if cached.commit_serial != commit_serial && !dims_match {
                return;
            }
            cached.last_used_gen = self.frame_gen;
            let e = &cached.entry;
            let tex = e.tex;
            let swizzle = if e.swizzle_rb {
                1.0
            } else {
                0.0
            };
            let opaque = if e.force_opaque {
                1.0
            } else {
                0.0
            };
            self.draw_texture(proj, active_program, tex, x, y, w, h, swizzle, opaque, alpha, uv);
        }
    }

    /// Paint a surface whose shm buffer was released after the upload.
    #[allow(clippy::too_many_arguments)]
    fn draw_cached_surface(
        &mut self,
        proj: &[f32; 9],
        active_program: &mut Option<glow::Program>,
        surface: &WlSurface,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        alpha: f32,
        uv: [(f32, f32); 4],
    ) {
        let Some(cached) = self.surface_cache.get_mut(&surface.id()) else {
            return;
        };
        cached.last_used_gen = self.frame_gen;
        let e = &cached.entry;
        let tex = e.tex;
        let swizzle = if e.swizzle_rb {
            1.0
        } else {
            0.0
        };
        let opaque = if e.force_opaque {
            1.0
        } else {
            0.0
        };
        self.draw_texture(proj, active_program, tex, x, y, w, h, swizzle, opaque, alpha, uv);
    }

    fn upload_rgba_texture(
        &self,
        bytes: &[u8],
        width: i32,
        height: i32,
        swizzle_rb: bool,
        force_opaque: bool,
    ) -> Result<CachedTexture> {
        unsafe {
            while self.gl.get_error() != glow::NO_ERROR {}
            let tex = match self.gl.create_texture() {
                Ok(tex) => tex,
                Err(e) => {
                    request_pzdc_guard();
                    return Err(anyhow!("create_texture: {e}"));
                }
            };
            self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            let tw = width.max(1);
            let th = height.max(1);
            self.gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                tw,
                th,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(bytes)),
            );
            let gl_err = self.gl.get_error();
            if gl_err != glow::NO_ERROR {
                self.gl.delete_texture(tex);
                request_pzdc_guard();
                return Err(anyhow!("tex_image_2d: 0x{gl_err:x}"));
            }
            Ok(CachedTexture {
                tex,
                width: tw,
                height: th,
                bytes: texture_bytes(tw, th),
                swizzle_rb,
                force_opaque,
                egl_image: None,
            })
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_texture(
        &self,
        proj: &[f32; 9],
        active_program: &mut Option<glow::Program>,
        tex: glow::Texture,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        swizzle_rb: f32,
        force_opaque: f32,
        alpha: f32,
        uv: [(f32, f32); 4],
    ) {
        let verts = quad_vertices(x, y, w, h, uv);
        unsafe {
            if *active_program != Some(self.tex_program) {
                self.gl.use_program(Some(self.tex_program));
                self.gl.active_texture(glow::TEXTURE0);
                self.gl.uniform_1_i32(Some(&self.u_tex_sampler), 0);
                self.gl.uniform_matrix_3_f32_slice(Some(&self.u_tex_proj), false, proj);
                *active_program = Some(self.tex_program);
            }
            self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            self.gl.uniform_1_f32(Some(&self.u_tex_swizzle), swizzle_rb);
            self.gl.uniform_1_f32(Some(&self.u_tex_opaque), force_opaque);
            self.gl.uniform_1_f32(Some(&self.u_tex_alpha), alpha);
            self.upload_and_draw_tex_quad(&verts);
        }
    }

    unsafe fn upload_and_draw_tex_quad(&self, verts: &[f32; 24]) {
        unsafe {
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            let bytes = std::slice::from_raw_parts(
                verts.as_ptr().cast::<u8>(),
                std::mem::size_of_val(verts),
            );
            self.gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
            if let Some(loc) = self.tex_a_pos {
                self.gl.enable_vertex_attrib_array(loc);
                self.gl.vertex_attrib_pointer_f32(loc, 2, glow::FLOAT, false, 16, 0);
            }
            if let Some(loc) = self.tex_a_uv {
                self.gl.enable_vertex_attrib_array(loc);
                self.gl.vertex_attrib_pointer_f32(loc, 2, glow::FLOAT, false, 16, 8);
            }
            self.gl.draw_arrays(glow::TRIANGLES, 0, 6);
        }
    }
}

fn current_framebuffer(gl: &glow::Context) -> Option<glow::Framebuffer> {
    let raw = unsafe { gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) };
    std::num::NonZeroU32::new(raw as u32).map(glow::NativeFramebuffer)
}

fn grow_bytes(buf: &mut Vec<u8>, n: usize) -> bool {
    if buf.len() < n {
        let extra = n - buf.len();
        if buf.try_reserve_exact(extra).is_err() {
            request_pzdc_guard();
            return false;
        }
        buf.resize(n, 0);
    }
    true
}

/// Turn a bottom-up GL read into top-down XRGB inside the same buffer.
fn flip_rows_inplace(buf: &mut [u8], width: usize, height: usize, bgra: bool) {
    let stride = width.saturating_mul(4);
    if stride == 0 || buf.len() < stride.saturating_mul(height) {
        return;
    }
    let mut row = vec![0u8; stride];
    for y in 0..height / 2 {
        let top = y * stride;
        let bottom = (height - 1 - y) * stride;
        row.copy_from_slice(&buf[top..top + stride]);
        buf.copy_within(bottom..bottom + stride, top);
        buf[bottom..bottom + stride].copy_from_slice(&row);
        fix_readback_row(&mut buf[top..top + stride], bgra);
        fix_readback_row(&mut buf[bottom..bottom + stride], bgra);
    }
    if height % 2 == 1 {
        let mid = (height / 2) * stride;
        fix_readback_row(&mut buf[mid..mid + stride], bgra);
    }
}

fn fix_readback_row(row: &mut [u8], bgra: bool) {
    for px in row.chunks_exact_mut(4) {
        if !bgra {
            px.swap(0, 2);
        }
        px[3] = 255;
    }
}

fn fb_pixel(transform: Transform, lx: usize, ly: usize, fw: usize, fh: usize) -> (usize, usize) {
    match transform {
        Transform::Normal => (lx, fh - 1 - ly),
        Transform::_90 => (ly, lx),
        Transform::_180 => (fw - 1 - lx, ly),
        Transform::_270 => (fw - 1 - ly, fh - 1 - lx),
        Transform::Flipped => (fw - 1 - lx, fh - 1 - ly),
        Transform::Flipped90 => (ly, fh - 1 - lx),
        Transform::Flipped180 => (lx, ly),
        Transform::Flipped270 => (fw - 1 - ly, lx),
    }
}

fn swizzle_readback(
    src: &[u8],
    dst: &mut [u8],
    fw: usize,
    fh: usize,
    lw: usize,
    lh: usize,
    transform: Transform,
    bgra: bool,
) {
    if matches!(transform, Transform::Normal) {
        for ly in 0..lh {
            let src_off = (fh - 1 - ly) * fw * 4;
            let dst_off = ly * lw * 4;
            let src_row = &src[src_off..src_off + lw * 4];
            let dst_row = &mut dst[dst_off..dst_off + lw * 4];
            if bgra {
                dst_row.copy_from_slice(src_row);
                for px in dst_row.chunks_exact_mut(4) {
                    px[3] = 255;
                }
            } else {
                for (s, d) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            }
        }
        return;
    }
    for ly in 0..lh {
        for lx in 0..lw {
            let (fx, fy) = fb_pixel(transform, lx, ly, fw, fh);
            let src_i = (fy * fw + fx) * 4;
            let dst_i = (ly * lw + lx) * 4;
            if bgra {
                dst[dst_i] = src[src_i];
                dst[dst_i + 1] = src[src_i + 1];
                dst[dst_i + 2] = src[src_i + 2];
            } else {
                dst[dst_i] = src[src_i + 2];
                dst[dst_i + 1] = src[src_i + 1];
                dst[dst_i + 2] = src[src_i];
            }
            dst[dst_i + 3] = 255;
        }
    }
}

fn push_solid_quad(batch: &mut Vec<f32>, x: f32, y: f32, w: f32, h: f32, color: Color32F) {
    let x2 = x + w;
    let y2 = y + h;
    let (r, g, b, a) = (color.r, color.g, color.b, color.a);
    batch.extend_from_slice(&[
        x, y, r, g, b, a, x2, y, r, g, b, a, x2, y2, r, g, b, a, x, y, r, g, b, a, x2, y2, r, g, b,
        a, x, y2, r, g, b, a,
    ]);
}

fn pack_rows<'a>(src: &'a [u8], width: i32, height: i32, stride: i32) -> Cow<'a, [u8]> {
    let row_bytes = (width.max(0) as usize) * 4;
    let h = height.max(0) as usize;
    let s = stride.max(0) as usize;
    if s == row_bytes && src.len() >= row_bytes * h {
        return Cow::Borrowed(&src[..row_bytes * h]);
    }
    let mut out = vec![0u8; row_bytes * h];
    for y in 0..h {
        let src_start = y * s;
        let dst_start = y * row_bytes;
        let n = src.len().saturating_sub(src_start).min(row_bytes);
        if n > 0 {
            out[dst_start..dst_start + n].copy_from_slice(&src[src_start..src_start + n]);
        }
    }
    Cow::Owned(out)
}

const FULL_UV: [(f32, f32); 4] = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];

/// Intersect a textured quad `(x, y, w, h)` with `clip` and bilinearly interpolate
/// its `[tl, tr, br, bl]` UVs so cropping never stretches or shifts the visible pixels.
pub fn clip_quad_uv(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    uv: [(f32, f32); 4],
    clip: Rectangle<i32, Logical>,
) -> Option<(f32, f32, f32, f32, [(f32, f32); 4])> {
    if w <= 0.0 || h <= 0.0 || clip.size.w <= 0 || clip.size.h <= 0 {
        return None;
    }
    let cx0 = x.max(clip.loc.x as f32);
    let cy0 = y.max(clip.loc.y as f32);
    let cx1 = (x + w).min((clip.loc.x.saturating_add(clip.size.w)) as f32);
    let cy1 = (y + h).min((clip.loc.y.saturating_add(clip.size.h)) as f32);
    if cx1 <= cx0 || cy1 <= cy0 {
        return None;
    }
    if cx0 == x && cy0 == y && cx1 == x + w && cy1 == y + h {
        return Some((x, y, w, h, uv));
    }
    let tx0 = (cx0 - x) / w;
    let tx1 = (cx1 - x) / w;
    let ty0 = (cy0 - y) / h;
    let ty1 = (cy1 - y) / h;
    let [tl, tr, br, bl] = uv;
    let bilerp = |tx: f32, ty: f32| -> (f32, f32) {
        let w_tl = (1.0 - tx) * (1.0 - ty);
        let w_tr = tx * (1.0 - ty);
        let w_br = tx * ty;
        let w_bl = (1.0 - tx) * ty;
        (
            w_tl * tl.0 + w_tr * tr.0 + w_br * br.0 + w_bl * bl.0,
            w_tl * tl.1 + w_tr * tr.1 + w_br * br.1 + w_bl * bl.1,
        )
    };
    Some((
        cx0,
        cy0,
        cx1 - cx0,
        cy1 - cy0,
        [bilerp(tx0, ty0), bilerp(tx1, ty0), bilerp(tx1, ty1), bilerp(tx0, ty1)],
    ))
}

fn quad_vertices(x: f32, y: f32, w: f32, h: f32, uv: [(f32, f32); 4]) -> [f32; 24] {
    let x2 = x + w;
    let y2 = y + h;
    let (tl, tr, br, bl) = (uv[0], uv[1], uv[2], uv[3]);
    [
        x, y, tl.0, tl.1, x2, y, tr.0, tr.1, x2, y2, br.0, br.1, x, y, tl.0, tl.1, x2, y2, br.0,
        br.1, x, y2, bl.0, bl.1,
    ]
}

/// `wp_viewport` source (in post-transform, post-scale surface-local coordinates)
/// mapped into buffer UV coordinates. Corners are top-left, top-right, bottom-right,
/// bottom-left. `(0, 0)` is the top-left of the uploaded buffer, matching an
/// untransformed surface.
pub fn surface_sample_uvs(
    viewport: Option<(f64, f64, f64, f64)>,
    buffer_px: (i32, i32),
    buffer_scale: i32,
    transform: WlTransform,
) -> [(f32, f32); 4] {
    let unit = match transform {
        WlTransform::Normal => [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)],
        WlTransform::_90 => [(1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.0, 0.0)],
        WlTransform::_180 => [(1.0, 1.0), (0.0, 1.0), (0.0, 0.0), (1.0, 0.0)],
        WlTransform::_270 => [(0.0, 1.0), (0.0, 0.0), (1.0, 0.0), (1.0, 1.0)],
        WlTransform::Flipped => [(1.0, 0.0), (0.0, 0.0), (0.0, 1.0), (1.0, 1.0)],
        WlTransform::Flipped90 => [(1.0, 1.0), (1.0, 0.0), (0.0, 0.0), (0.0, 1.0)],
        WlTransform::Flipped180 => [(0.0, 1.0), (1.0, 1.0), (1.0, 0.0), (0.0, 0.0)],
        WlTransform::Flipped270 => [(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)],
        _ => [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)],
    };
    let (bw, bh) = buffer_px;
    let Some((x, y, w, h)) = viewport else {
        return unit;
    };
    if bw <= 0 || bh <= 0 || w <= 0.0 || h <= 0.0 {
        return unit;
    }
    let (ow, oh) = match transform {
        WlTransform::_90 | WlTransform::_270 | WlTransform::Flipped90 | WlTransform::Flipped270 => {
            (bh, bw)
        }
        _ => (bw, bh),
    };
    let sc = f64::from(buffer_scale.max(1));
    let full_w = f64::from(ow) / sc;
    let full_h = f64::from(oh) / sc;
    let tx0 = (x / full_w) as f32;
    let ty0 = (y / full_h) as f32;
    let tx1 = ((x + w) / full_w) as f32;
    let ty1 = ((y + h) / full_h) as f32;
    let [tl, tr, br, bl] = unit;
    let bilerp = |tx: f32, ty: f32| -> (f32, f32) {
        let w_tl = (1.0 - tx) * (1.0 - ty);
        let w_tr = tx * (1.0 - ty);
        let w_br = tx * ty;
        let w_bl = (1.0 - tx) * ty;
        (
            w_tl * tl.0 + w_tr * tr.0 + w_br * br.0 + w_bl * bl.0,
            w_tl * tl.1 + w_tr * tr.1 + w_br * br.1 + w_bl * bl.1,
        )
    };
    [bilerp(tx0, ty0), bilerp(tx1, ty0), bilerp(tx1, ty1), bilerp(tx0, ty1)]
}

fn build_output_projection(w: f32, h: f32, transform: Transform) -> [f32; 9] {
    // Column-major ortho matrix mapping [0,w]x[0,h] (top-left origin) -> NDC [-1,1]x[1,-1].
    let sx = 2.0 / w.max(1.0);
    let sy = -2.0 / h.max(1.0);
    let ortho = [sx, 0.0, 0.0, 0.0, sy, 0.0, -1.0, 1.0, 1.0];
    let rot = transform.to_gl_matrix3();
    mul_mat3(&rot, &ortho)
}

fn mul_mat3(a: &[f32; 9], b: &[f32; 9]) -> [f32; 9] {
    let mut out = [0.0f32; 9];
    for col in 0..3 {
        for row in 0..3 {
            out[col * 3 + row] =
                a[row] * b[col * 3] + a[3 + row] * b[col * 3 + 1] + a[6 + row] * b[col * 3 + 2];
        }
    }
    out
}

unsafe fn compile_program(
    gl: &glow::Context,
    vert_src: &str,
    frag_src: &str,
    attribs: &[(u32, &str)],
) -> Result<glow::Program> {
    unsafe {
        let program = gl.create_program().map_err(|e| anyhow!("create_program: {e}"))?;
        let vs = compile_shader(gl, glow::VERTEX_SHADER, vert_src)?;
        let fs = compile_shader(gl, glow::FRAGMENT_SHADER, frag_src)?;
        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        for &(slot, name) in attribs {
            gl.bind_attrib_location(program, slot, name);
        }
        gl.link_program(program);
        gl.delete_shader(vs);
        gl.delete_shader(fs);
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(anyhow!("GLES2 program link failed: {log}"));
        }
        Ok(program)
    }
}

unsafe fn compile_shader(gl: &glow::Context, kind: u32, src: &str) -> Result<glow::Shader> {
    unsafe {
        let shader = gl.create_shader(kind).map_err(|e| anyhow!("create_shader: {e}"))?;
        gl.shader_source(shader, src);
        gl.compile_shader(shader);
        if !gl.get_shader_compile_status(shader) {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            return Err(anyhow!("GLES2 shader compile failed: {log}"));
        }
        Ok(shader)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SURFACE_IDLE_EVICT_FRAMES, WlTransform, evict_cached_surface, surface_sample_uvs,
        swizzle_readback,
    };
    use crate::types::Transform;

    #[test]
    fn released_shm_texture_survives_the_idle_limit() {
        assert!(!evict_cached_surface(true, SURFACE_IDLE_EVICT_FRAMES + 1, true));
        assert!(evict_cached_surface(true, SURFACE_IDLE_EVICT_FRAMES + 1, false));
        assert!(evict_cached_surface(false, 0, true));
        assert!(!evict_cached_surface(true, SURFACE_IDLE_EVICT_FRAMES, false));
    }

    #[test]
    fn normal_uv_covers_the_buffer() {
        let uv = surface_sample_uvs(None, (100, 50), 1, WlTransform::Normal);
        assert_eq!(uv[0], (0.0, 0.0));
        assert_eq!(uv[1], (1.0, 0.0));
        assert_eq!(uv[2], (1.0, 1.0));
        assert_eq!(uv[3], (0.0, 1.0));
    }

    #[test]
    fn rotate90_samples_the_buffer_top_right_as_top_left() {
        let uv = surface_sample_uvs(None, (80, 40), 1, WlTransform::_90);
        assert_eq!(uv[0], (1.0, 0.0));
        assert_eq!(uv[2], (0.0, 1.0));
    }

    #[test]
    fn viewport_source_shrinks_normal_uv() {
        let uv =
            surface_sample_uvs(Some((10.0, 0.0, 10.0, 20.0)), (40, 20), 1, WlTransform::Normal);
        assert!((uv[0].0 - 0.25).abs() < 1e-5);
        assert!((uv[1].0 - 0.5).abs() < 1e-5);
        assert!((uv[2].1 - 1.0).abs() < 1e-5);
    }

    #[test]
    fn viewport_source_respects_buffer_scale_and_post_transform_coords() {
        // 80x40 buffer at buffer_scale=2 has logical size 40x20.
        let uv =
            surface_sample_uvs(Some((10.0, 5.0, 20.0, 10.0)), (80, 40), 2, WlTransform::Normal);
        assert!((uv[0].0 - 0.25).abs() < 1e-5);
        assert!((uv[0].1 - 0.25).abs() < 1e-5);
        assert!((uv[2].0 - 0.75).abs() < 1e-5);
        assert!((uv[2].1 - 0.75).abs() < 1e-5);

        // 80x40 buffer rotated _90 has oriented logical size 40x80.
        // Source (0, 0, 20, 40) is the top-left quadrant in surface-local coords:
        // unit _90 is tl=(1,0), tr=(1,1), br=(0,1), bl=(0,0).
        // tx in [0, 0.5], ty in [0, 0.5]:
        //   tl=(1.0, 0.0), tr=(1.0, 0.5), br=(0.5, 0.5), bl=(0.5, 0.0).
        let uv90 = surface_sample_uvs(Some((0.0, 0.0, 20.0, 40.0)), (80, 40), 1, WlTransform::_90);
        assert!((uv90[0].0 - 1.0).abs() < 1e-5 && (uv90[0].1 - 0.0).abs() < 1e-5);
        assert!((uv90[1].0 - 1.0).abs() < 1e-5 && (uv90[1].1 - 0.5).abs() < 1e-5);
        assert!((uv90[2].0 - 0.5).abs() < 1e-5 && (uv90[2].1 - 0.5).abs() < 1e-5);
        assert!((uv90[3].0 - 0.5).abs() < 1e-5 && (uv90[3].1 - 0.0).abs() < 1e-5);
    }

    #[test]
    fn normal_bgra_readback_flips_to_top_left() {
        let src = [0, 0, 255, 1, 255, 0, 0, 1];
        let mut dst = [0u8; 8];
        swizzle_readback(&src, &mut dst, 1, 2, 1, 2, Transform::Normal, true);
        assert_eq!(&dst[0..4], &[255, 0, 0, 255]);
        assert_eq!(&dst[4..8], &[0, 0, 255, 255]);
        let mut inplace = [0, 0, 255, 1, 255, 0, 0, 1];
        super::flip_rows_inplace(&mut inplace, 1, 2, true);
        assert_eq!(&inplace[0..4], &[255, 0, 0, 255]);
        assert_eq!(&inplace[4..8], &[0, 0, 255, 255]);
    }

    #[test]
    fn clip_quad_uv_crops_shadow_and_overhang_without_stretching() {
        use crate::types::{Logical, Point, Rectangle, Size};
        let uv = surface_sample_uvs(None, (120, 120), 1, WlTransform::Normal);
        let clip = Rectangle::<i32, Logical>::new(Point::new(0, 20), Size::new(80, 60));
        // Quad starts at (-20, 10) with size 120x120 (CSD shadow past left/top + overhang right/bottom).
        let (dx, dy, dw, dh, out) =
            super::clip_quad_uv(-20.0, 10.0, 120.0, 120.0, uv, clip).unwrap();
        assert_eq!((dx, dy, dw, dh), (0.0, 20.0, 80.0, 60.0));
        assert!((out[0].0 - 20.0 / 120.0).abs() < 1e-5);
        assert!((out[0].1 - 10.0 / 120.0).abs() < 1e-5);
        assert!((out[2].0 - 100.0 / 120.0).abs() < 1e-5);
        assert!((out[2].1 - 70.0 / 120.0).abs() < 1e-5);

        // Fully inside returns identical quad and UVs.
        let inner_clip = Rectangle::<i32, Logical>::new(Point::new(0, 0), Size::new(200, 200));
        let same = super::clip_quad_uv(10.0, 15.0, 50.0, 40.0, uv, inner_clip).unwrap();
        assert_eq!(same, (10.0, 15.0, 50.0, 40.0, uv));

        // Disjoint clip drops the quad.
        let disjoint = Rectangle::<i32, Logical>::new(Point::new(200, 200), Size::new(50, 50));
        assert!(super::clip_quad_uv(0.0, 0.0, 100.0, 100.0, uv, disjoint).is_none());

        // Rotated 90 deg UV interpolates along the rotated axes.
        let uv90 = surface_sample_uvs(None, (100, 100), 1, WlTransform::_90);
        let right_half = Rectangle::<i32, Logical>::new(Point::new(50, 0), Size::new(50, 100));
        let (rx, ry, rw, rh, out90) =
            super::clip_quad_uv(0.0, 0.0, 100.0, 100.0, uv90, right_half).unwrap();
        assert_eq!((rx, ry, rw, rh), (50.0, 0.0, 50.0, 100.0));
        // For _90: tl=(1,0), tr=(1,1), br=(0,1), bl=(0,0) -> at tx=0.5, ty=0: (1, 0.5).
        assert!((out90[0].0 - 1.0).abs() < 1e-5);
        assert!((out90[0].1 - 0.5).abs() < 1e-5);
        assert!((out90[1].0 - 1.0).abs() < 1e-5);
        assert!((out90[1].1 - 1.0).abs() < 1e-5);
        assert!((out90[2].0 - 0.0).abs() < 1e-5);
        assert!((out90[2].1 - 1.0).abs() < 1e-5);
        assert!((out90[3].0 - 0.0).abs() < 1e-5);
        assert!((out90[3].1 - 0.5).abs() < 1e-5);
    }
}
