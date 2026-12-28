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
//! Minimal direct EGL 1.5 + GLES2 + `libwayland-egl` FFI wrapper.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::ptr;
use std::sync::OnceLock;

use anyhow::{Result, bail};
use gbm::Format as GbmFormat;
use tracing::{info, warn};

use crate::wayland::dmabuf::{DmabufData, DmabufFormatEntry};

pub type EGLDisplay = *mut c_void;
pub type EGLConfig = *mut c_void;
pub type EGLContext = *mut c_void;
pub type EGLSurface = *mut c_void;
pub type EGLImageKHR = *mut c_void;
pub type EGLBoolean = c_uint;
pub type EGLint = c_int;
pub type EGLenum = c_uint;
pub type EGLAttrib = isize;

pub const EGL_FALSE: EGLBoolean = 0;
pub const EGL_TRUE: EGLBoolean = 1;
pub const EGL_NO_DISPLAY: EGLDisplay = ptr::null_mut();
pub const EGL_NO_CONTEXT: EGLContext = ptr::null_mut();
pub const EGL_NO_SURFACE: EGLSurface = ptr::null_mut();
pub const EGL_NO_IMAGE_KHR: EGLImageKHR = ptr::null_mut();

pub const EGL_NONE: EGLint = 0x3038;
pub const EGL_DEFAULT_DISPLAY: *mut c_void = ptr::null_mut();
pub const EGL_OPENGL_ES_API: EGLenum = 0x30A0;
pub const EGL_SURFACE_TYPE: EGLint = 0x3033;
pub const EGL_WINDOW_BIT: EGLint = 0x0004;
pub const EGL_PBUFFER_BIT: EGLint = 0x0001;
pub const EGL_RED_SIZE: EGLint = 0x3024;
pub const EGL_GREEN_SIZE: EGLint = 0x3023;
pub const EGL_BLUE_SIZE: EGLint = 0x3022;
pub const EGL_ALPHA_SIZE: EGLint = 0x3021;
pub const EGL_NATIVE_VISUAL_ID: EGLint = 0x302E;
pub const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
pub const EGL_OPENGL_ES2_BIT: EGLint = 0x0004;
pub const EGL_CONTEXT_CLIENT_VERSION: EGLint = 0x3098;
pub const EGL_WIDTH: EGLint = 0x3057;
pub const EGL_HEIGHT: EGLint = 0x3056;
pub const EGL_EXTENSIONS: EGLint = 0x3055;

pub const EGL_PLATFORM_GBM_KHR: EGLenum = 0x31D7;
pub const EGL_PLATFORM_WAYLAND_KHR: EGLenum = 0x31D8;
pub const EGL_PLATFORM_X11_KHR: EGLenum = 0x31D5;
pub const EGL_PLATFORM_SURFACELESS_MESA: EGLenum = 0x31DD;

pub const EGL_LINUX_DMA_BUF_EXT: EGLenum = 0x3270;
pub const EGL_LINUX_DRM_FOURCC_EXT: EGLint = 0x3271;
pub const EGL_DMA_BUF_PLANE0_FD_EXT: EGLint = 0x3272;
pub const EGL_DMA_BUF_PLANE0_OFFSET_EXT: EGLint = 0x3273;
pub const EGL_DMA_BUF_PLANE0_PITCH_EXT: EGLint = 0x3274;
pub const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: EGLint = 0x3443;
pub const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: EGLint = 0x3444;
pub const EGL_DMA_BUF_PLANE1_FD_EXT: EGLint = 0x3275;
pub const EGL_DMA_BUF_PLANE1_OFFSET_EXT: EGLint = 0x3276;
pub const EGL_DMA_BUF_PLANE1_PITCH_EXT: EGLint = 0x3277;
pub const EGL_DMA_BUF_PLANE1_MODIFIER_LO_EXT: EGLint = 0x3445;
pub const EGL_DMA_BUF_PLANE1_MODIFIER_HI_EXT: EGLint = 0x3446;
pub const EGL_DMA_BUF_PLANE2_FD_EXT: EGLint = 0x3278;
pub const EGL_DMA_BUF_PLANE2_OFFSET_EXT: EGLint = 0x3279;
pub const EGL_DMA_BUF_PLANE2_PITCH_EXT: EGLint = 0x327A;
pub const EGL_DMA_BUF_PLANE2_MODIFIER_LO_EXT: EGLint = 0x3447;
pub const EGL_DMA_BUF_PLANE2_MODIFIER_HI_EXT: EGLint = 0x3448;
pub const EGL_DMA_BUF_PLANE3_FD_EXT: EGLint = 0x3440;
pub const EGL_DMA_BUF_PLANE3_OFFSET_EXT: EGLint = 0x3441;
pub const EGL_DMA_BUF_PLANE3_PITCH_EXT: EGLint = 0x3442;
pub const EGL_DMA_BUF_PLANE3_MODIFIER_LO_EXT: EGLint = 0x3449;
pub const EGL_DMA_BUF_PLANE3_MODIFIER_HI_EXT: EGLint = 0x344A;

pub const GL_TEXTURE_2D: c_uint = 0x0DE1;

#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetDisplay(display_id: *mut c_void) -> EGLDisplay;
    fn eglInitialize(dpy: EGLDisplay, major: *mut EGLint, minor: *mut EGLint) -> EGLBoolean;
    fn eglTerminate(dpy: EGLDisplay) -> EGLBoolean;
    fn eglBindAPI(api: EGLenum) -> EGLBoolean;
    fn eglChooseConfig(
        dpy: EGLDisplay,
        attrib_list: *const EGLint,
        configs: *mut EGLConfig,
        config_size: EGLint,
        num_config: *mut EGLint,
    ) -> EGLBoolean;
    fn eglGetConfigAttrib(
        dpy: EGLDisplay,
        config: EGLConfig,
        attribute: EGLint,
        value: *mut EGLint,
    ) -> EGLBoolean;
    fn eglCreateContext(
        dpy: EGLDisplay,
        config: EGLConfig,
        share_context: EGLContext,
        attrib_list: *const EGLint,
    ) -> EGLContext;
    fn eglDestroyContext(dpy: EGLDisplay, ctx: EGLContext) -> EGLBoolean;
    fn eglCreateWindowSurface(
        dpy: EGLDisplay,
        config: EGLConfig,
        win: usize,
        attrib_list: *const EGLint,
    ) -> EGLSurface;
    fn eglDestroySurface(dpy: EGLDisplay, surface: EGLSurface) -> EGLBoolean;
    fn eglMakeCurrent(
        dpy: EGLDisplay,
        draw: EGLSurface,
        read: EGLSurface,
        ctx: EGLContext,
    ) -> EGLBoolean;
    fn eglSwapBuffers(dpy: EGLDisplay, surface: EGLSurface) -> EGLBoolean;
    fn eglSwapInterval(dpy: EGLDisplay, interval: EGLint) -> EGLBoolean;
    fn eglGetProcAddress(procname: *const c_char) -> *mut c_void;
    fn eglQueryString(dpy: EGLDisplay, name: EGLint) -> *const c_char;
    fn eglGetError() -> EGLint;
}

#[link(name = "GLESv2")]
unsafe extern "C" {}

struct WaylandEglLib {
    create: unsafe extern "C" fn(*mut c_void, c_int, c_int) -> *mut c_void,
    resize: unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int, c_int),
    destroy: unsafe extern "C" fn(*mut c_void),
}

fn wayland_egl_lib() -> Option<&'static WaylandEglLib> {
    static LIB: OnceLock<Option<WaylandEglLib>> = OnceLock::new();
    LIB.get_or_init(|| unsafe {
        let handle = libc::dlopen(c"libwayland-egl.so.1".as_ptr(), libc::RTLD_LAZY);
        if handle.is_null() {
            warn!("Failed to dlopen libwayland-egl.so.1");
            return None;
        }
        let create = libc::dlsym(handle, c"wl_egl_window_create".as_ptr());
        let resize = libc::dlsym(handle, c"wl_egl_window_resize".as_ptr());
        let destroy = libc::dlsym(handle, c"wl_egl_window_destroy".as_ptr());
        if create.is_null() || resize.is_null() || destroy.is_null() {
            warn!("Missing expected symbol(s) in libwayland-egl.so.1");
            return None;
        }
        Some(WaylandEglLib {
            create: std::mem::transmute::<
                *mut c_void,
                unsafe extern "C" fn(*mut c_void, c_int, c_int) -> *mut c_void,
            >(create),
            resize: std::mem::transmute::<
                *mut c_void,
                unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int, c_int),
            >(resize),
            destroy: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void)>(destroy),
        })
    })
    .as_ref()
}

pub unsafe fn wl_egl_window_create(
    surface: *mut c_void,
    width: c_int,
    height: c_int,
) -> *mut c_void {
    match wayland_egl_lib() {
        Some(lib) => unsafe { (lib.create)(surface, width, height) },
        None => ptr::null_mut(),
    }
}

pub unsafe fn wl_egl_window_resize(
    egl_window: *mut c_void,
    width: c_int,
    height: c_int,
    dx: c_int,
    dy: c_int,
) {
    if let Some(lib) = wayland_egl_lib() {
        unsafe { (lib.resize)(egl_window, width, height, dx, dy) };
    }
}

pub unsafe fn wl_egl_window_destroy(egl_window: *mut c_void) {
    if let Some(lib) = wayland_egl_lib() {
        unsafe { (lib.destroy)(egl_window) };
    }
}

type EglGetPlatformDisplayFn =
    unsafe extern "C" fn(EGLenum, *mut c_void, *const EGLAttrib) -> EGLDisplay;
type EglCreatePlatformWindowSurfaceFn =
    unsafe extern "C" fn(EGLDisplay, EGLConfig, *mut c_void, *const EGLAttrib) -> EGLSurface;
type EglCreatePlatformWindowSurfaceExtFn =
    unsafe extern "C" fn(EGLDisplay, EGLConfig, *mut c_void, *const EGLint) -> EGLSurface;
type EglCreateImageKhrFn = unsafe extern "C" fn(
    EGLDisplay,
    EGLContext,
    EGLenum,
    *mut c_void,
    *const EGLint,
) -> EGLImageKHR;
type EglDestroyImageKhrFn = unsafe extern "C" fn(EGLDisplay, EGLImageKHR) -> EGLBoolean;
type EglQueryDmaBufFormatsExtFn =
    unsafe extern "C" fn(EGLDisplay, EGLint, *mut EGLint, *mut EGLint) -> EGLBoolean;
type EglQueryDmaBufModifiersExtFn = unsafe extern "C" fn(
    EGLDisplay,
    EGLint,
    EGLint,
    *mut u64,
    *mut EGLBoolean,
    *mut EGLint,
) -> EGLBoolean;
type GlEglImageTargetTexture2DOesFn = unsafe extern "C" fn(c_uint, EGLImageKHR);

fn glesv2_handle() -> usize {
    static HANDLE: OnceLock<usize> = OnceLock::new();
    *HANDLE.get_or_init(|| unsafe {
        libc::dlopen(c"libGLESv2.so.2".as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL) as usize
    })
}

/// Load an EGL/GLES2 symbol via `eglGetProcAddress`, `dlsym(RTLD_DEFAULT)`,
/// and finally a lazy `dlopen("libGLESv2.so.2")` fallback.
pub fn load_gl_proc(name: &str) -> *const c_void {
    let Ok(cstr) = CString::new(name) else {
        return ptr::null();
    };
    let p = unsafe { eglGetProcAddress(cstr.as_ptr()) };
    if !p.is_null() {
        return p.cast_const();
    }
    let dl = unsafe { libc::dlsym(libc::RTLD_DEFAULT, cstr.as_ptr()) };
    if !dl.is_null() {
        return dl.cast_const();
    }
    let gles = glesv2_handle() as *mut c_void;
    if !gles.is_null() {
        let gp = unsafe { libc::dlsym(gles, cstr.as_ptr()) };
        if !gp.is_null() {
            return gp.cast_const();
        }
    }
    ptr::null()
}

/// Create a `glow::Context` bound to the current EGL GLES2 context.
pub fn create_glow_context() -> glow::Context {
    unsafe { glow::Context::from_loader_function(load_gl_proc) }
}

pub struct EglDevice {
    pub display: EGLDisplay,
    pub config: EGLConfig,
    pub context: EGLContext,
    pub gbm_format: GbmFormat,
    platform: EGLenum,
    pub extensions: String,
    create_image: Option<EglCreateImageKhrFn>,
    destroy_image: Option<EglDestroyImageKhrFn>,
    query_dmabuf_formats: Option<EglQueryDmaBufFormatsExtFn>,
    query_dmabuf_modifiers: Option<EglQueryDmaBufModifiersExtFn>,
    gl_egl_image_target_tex2d: Option<GlEglImageTargetTexture2DOesFn>,
}

impl EglDevice {
    pub fn from_gbm(gbm_ptr: *mut c_void) -> Result<Self> {
        let dpy = get_platform_display(EGL_PLATFORM_GBM_KHR, gbm_ptr)?;
        Self::init_display(dpy, EGL_PLATFORM_GBM_KHR, true)
    }

    pub fn from_wayland(wl_display_ptr: *mut c_void) -> Result<Self> {
        let dpy = get_platform_display(EGL_PLATFORM_WAYLAND_KHR, wl_display_ptr)?;
        Self::init_display(dpy, EGL_PLATFORM_WAYLAND_KHR, false)
    }

    pub fn from_x11(x11_display_ptr: *mut c_void) -> Result<Self> {
        let dpy = get_platform_display(EGL_PLATFORM_X11_KHR, x11_display_ptr)?;
        Self::init_display(dpy, EGL_PLATFORM_X11_KHR, false)
    }

    pub fn surfaceless() -> Result<Self> {
        let dpy =
            get_platform_display(EGL_PLATFORM_SURFACELESS_MESA, ptr::null_mut()).or_else(|_| {
                let d = unsafe { eglGetDisplay(EGL_DEFAULT_DISPLAY) };
                if d == EGL_NO_DISPLAY {
                    bail!("eglGetDisplay(EGL_DEFAULT_DISPLAY) failed");
                }
                Ok(d)
            })?;
        Self::init_display(dpy, EGL_PLATFORM_SURFACELESS_MESA, false)
    }

    fn choose_configs(display: EGLDisplay, attribs: &[EGLint]) -> Vec<EGLConfig> {
        let mut total: EGLint = 0;
        if unsafe { eglChooseConfig(display, attribs.as_ptr(), ptr::null_mut(), 0, &mut total) }
            != EGL_TRUE
            || total <= 0
        {
            return Vec::new();
        }
        let mut configs: Vec<EGLConfig> = vec![ptr::null_mut(); total as usize];
        let mut num_cfg: EGLint = 0;
        if unsafe {
            eglChooseConfig(display, attribs.as_ptr(), configs.as_mut_ptr(), total, &mut num_cfg)
        } != EGL_TRUE
            || num_cfg <= 0
        {
            return Vec::new();
        }
        configs.truncate(num_cfg as usize);
        configs
    }

    fn init_display(
        display: EGLDisplay,
        platform: EGLenum,
        match_gbm_visual: bool,
    ) -> Result<Self> {
        let mut major = 0;
        let mut minor = 0;
        if unsafe { eglInitialize(display, &mut major, &mut minor) } != EGL_TRUE {
            bail!("eglInitialize failed (err=0x{:x})", unsafe { eglGetError() });
        }
        if unsafe { eglBindAPI(EGL_OPENGL_ES_API) } != EGL_TRUE {
            bail!("eglBindAPI(EGL_OPENGL_ES_API) failed");
        }

        let alpha = if match_gbm_visual {
            0
        } else {
            8
        };
        let primary_attribs = [
            EGL_SURFACE_TYPE,
            EGL_WINDOW_BIT,
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES2_BIT,
            EGL_RED_SIZE,
            8,
            EGL_GREEN_SIZE,
            8,
            EGL_BLUE_SIZE,
            8,
            EGL_ALPHA_SIZE,
            alpha,
            EGL_NONE,
        ];
        let fallback_attribs = [
            EGL_SURFACE_TYPE,
            EGL_WINDOW_BIT,
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES2_BIT,
            EGL_RED_SIZE,
            8,
            EGL_GREEN_SIZE,
            8,
            EGL_BLUE_SIZE,
            8,
            EGL_NONE,
        ];

        let mut config: EGLConfig = ptr::null_mut();
        let mut gbm_format = GbmFormat::Xrgb8888;

        if match_gbm_visual {
            let xrgb = drm_fourcc::DrmFourcc::Xrgb8888 as u32;
            let argb = drm_fourcc::DrmFourcc::Argb8888 as u32;
            let mut matched_vis: Option<u32> = None;
            let mut fallback_argb: Option<(EGLConfig, u32)> = None;
            let mut first_cfg: Option<(EGLConfig, u32)> = None;

            for attribs in [&primary_attribs[..], &fallback_attribs[..]] {
                let configs = Self::choose_configs(display, attribs);
                for cfg in configs {
                    let mut vis: EGLint = 0;
                    let ok =
                        unsafe { eglGetConfigAttrib(display, cfg, EGL_NATIVE_VISUAL_ID, &mut vis) }
                            == EGL_TRUE;
                    let vis_u32 = if ok {
                        vis as u32
                    } else {
                        0
                    };
                    if first_cfg.is_none() {
                        first_cfg = Some((cfg, vis_u32));
                    }
                    if vis_u32 == xrgb {
                        config = cfg;
                        gbm_format = GbmFormat::Xrgb8888;
                        matched_vis = Some(vis_u32);
                        break;
                    } else if vis_u32 == argb && fallback_argb.is_none() {
                        fallback_argb = Some((cfg, vis_u32));
                    }
                }
                if matched_vis.is_some() {
                    break;
                }
            }

            if let Some(vis) = matched_vis {
                info!(
                    "Selected EGL config with visual ID {} (0x{:08x}) for GBM {:?}",
                    crate::types::Fourcc(vis),
                    vis,
                    gbm_format
                );
            } else if let Some((cfg, vis)) = fallback_argb {
                config = cfg;
                gbm_format = GbmFormat::Argb8888;
                info!(
                    "Selected EGL config with visual ID {} (0x{:08x}) for GBM {:?}",
                    crate::types::Fourcc(vis),
                    vis,
                    gbm_format
                );
            } else if let Some((cfg, vis)) = first_cfg {
                config = cfg;
                gbm_format = GbmFormat::Xrgb8888;
                warn!(
                    "No XRGB8888/ARGB8888 EGL config found; falling back to visual {} (0x{:08x})",
                    crate::types::Fourcc(vis),
                    vis
                );
            } else {
                bail!("eglChooseConfig failed (err=0x{:x})", unsafe { eglGetError() });
            }
        } else {
            let mut configs = Self::choose_configs(display, &primary_attribs);
            if configs.is_empty() {
                configs = Self::choose_configs(display, &fallback_attribs);
            }
            if configs.is_empty() && platform == EGL_PLATFORM_SURFACELESS_MESA {
                let pbuffer_attribs = [
                    EGL_SURFACE_TYPE,
                    EGL_PBUFFER_BIT,
                    EGL_RENDERABLE_TYPE,
                    EGL_OPENGL_ES2_BIT,
                    EGL_RED_SIZE,
                    8,
                    EGL_GREEN_SIZE,
                    8,
                    EGL_BLUE_SIZE,
                    8,
                    EGL_ALPHA_SIZE,
                    alpha,
                    EGL_NONE,
                ];
                configs = Self::choose_configs(display, &pbuffer_attribs);
            }
            if configs.is_empty() {
                bail!("eglChooseConfig failed (err=0x{:x})", unsafe { eglGetError() });
            }
            config = configs[0];
        }

        let ctx_attribs = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
        let context =
            unsafe { eglCreateContext(display, config, EGL_NO_CONTEXT, ctx_attribs.as_ptr()) };
        if context == EGL_NO_CONTEXT {
            bail!("eglCreateContext failed (err=0x{:x})", unsafe { eglGetError() });
        }

        let ext_ptr = unsafe { eglQueryString(display, EGL_EXTENSIONS) };
        let extensions = if ext_ptr.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(ext_ptr) }.to_string_lossy().into_owned()
        };

        let create_image = unsafe {
            let p = load_gl_proc("eglCreateImageKHR");
            (!p.is_null()).then(|| std::mem::transmute::<*const c_void, EglCreateImageKhrFn>(p))
        };
        let destroy_image = unsafe {
            let p = load_gl_proc("eglDestroyImageKHR");
            (!p.is_null()).then(|| std::mem::transmute::<*const c_void, EglDestroyImageKhrFn>(p))
        };
        let query_dmabuf_formats = unsafe {
            let p = load_gl_proc("eglQueryDmaBufFormatsEXT");
            (!p.is_null())
                .then(|| std::mem::transmute::<*const c_void, EglQueryDmaBufFormatsExtFn>(p))
        };
        let query_dmabuf_modifiers = unsafe {
            let p = load_gl_proc("eglQueryDmaBufModifiersEXT");
            (!p.is_null())
                .then(|| std::mem::transmute::<*const c_void, EglQueryDmaBufModifiersExtFn>(p))
        };
        let gl_egl_image_target_tex2d = unsafe {
            let p = load_gl_proc("glEGLImageTargetTexture2DOES");
            (!p.is_null())
                .then(|| std::mem::transmute::<*const c_void, GlEglImageTargetTexture2DOesFn>(p))
        };

        Ok(Self {
            display,
            config,
            context,
            gbm_format,
            platform,
            extensions,
            create_image,
            destroy_image,
            query_dmabuf_formats,
            query_dmabuf_modifiers,
            gl_egl_image_target_tex2d,
        })
    }

    pub fn create_window_surface(&self, native_window: usize) -> Result<EGLSurface> {
        if self.platform != EGL_PLATFORM_X11_KHR {
            let p = load_gl_proc("eglCreatePlatformWindowSurface");
            if !p.is_null() {
                let f: EglCreatePlatformWindowSurfaceFn = unsafe { std::mem::transmute(p) };
                let surf = unsafe {
                    f(self.display, self.config, native_window as *mut c_void, ptr::null())
                };
                if surf != EGL_NO_SURFACE {
                    return Ok(surf);
                }
            }
            let p_ext = load_gl_proc("eglCreatePlatformWindowSurfaceEXT");
            if !p_ext.is_null() {
                let f: EglCreatePlatformWindowSurfaceExtFn = unsafe { std::mem::transmute(p_ext) };
                let surf = unsafe {
                    f(self.display, self.config, native_window as *mut c_void, ptr::null())
                };
                if surf != EGL_NO_SURFACE {
                    return Ok(surf);
                }
            }
        }
        let surf = unsafe {
            eglCreateWindowSurface(self.display, self.config, native_window, ptr::null())
        };
        if surf == EGL_NO_SURFACE {
            bail!("eglCreateWindowSurface failed (err=0x{:x})", unsafe { eglGetError() });
        }
        Ok(surf)
    }

    pub fn destroy_surface(&self, surf: EGLSurface) {
        if surf != EGL_NO_SURFACE {
            unsafe {
                eglDestroySurface(self.display, surf);
            }
        }
    }

    pub fn make_current(&self, surface: EGLSurface) -> Result<()> {
        if unsafe { eglMakeCurrent(self.display, surface, surface, self.context) } != EGL_TRUE {
            bail!("eglMakeCurrent failed (err=0x{:x})", unsafe { eglGetError() });
        }
        Ok(())
    }

    pub fn swap_buffers(&self, surface: EGLSurface) -> Result<()> {
        if unsafe { eglSwapBuffers(self.display, surface) } != EGL_TRUE {
            bail!("eglSwapBuffers failed (err=0x{:x})", unsafe { eglGetError() });
        }
        Ok(())
    }

    pub fn set_swap_interval(&self, interval: i32) {
        unsafe {
            eglSwapInterval(self.display, interval);
        }
    }

    pub fn can_import_dmabuf(&self) -> bool {
        self.extensions.contains("EGL_EXT_image_dma_buf_import")
            && self.create_image.is_some()
            && self.destroy_image.is_some()
            && self.gl_egl_image_target_tex2d.is_some()
    }

    pub fn query_dmabuf_formats(&self) -> Vec<DmabufFormatEntry> {
        let Some(query_fmts) = self.query_dmabuf_formats else {
            return vec![
                DmabufFormatEntry {
                    format: drm_fourcc::DrmFourcc::Xrgb8888 as u32,
                    modifier: 0,
                },
                DmabufFormatEntry {
                    format: drm_fourcc::DrmFourcc::Argb8888 as u32,
                    modifier: 0,
                },
            ];
        };

        let mut num_formats: EGLint = 0;
        if unsafe { query_fmts(self.display, 0, ptr::null_mut(), &mut num_formats) } != EGL_TRUE
            || num_formats <= 0
        {
            return Vec::new();
        }
        let mut formats = vec![0i32; num_formats as usize];
        if unsafe { query_fmts(self.display, num_formats, formats.as_mut_ptr(), &mut num_formats) }
            != EGL_TRUE
        {
            return Vec::new();
        }

        let mut out = Vec::new();
        for fmt in formats {
            let mut added = false;
            if let Some(query_mods) = self.query_dmabuf_modifiers {
                let mut num_mods: EGLint = 0;
                if unsafe {
                    query_mods(
                        self.display,
                        fmt,
                        0,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        &mut num_mods,
                    )
                } == EGL_TRUE
                    && num_mods > 0
                {
                    let mut mods = vec![0u64; num_mods as usize];
                    let mut external = vec![0u32; num_mods as usize];
                    if unsafe {
                        query_mods(
                            self.display,
                            fmt,
                            num_mods,
                            mods.as_mut_ptr(),
                            external.as_mut_ptr(),
                            &mut num_mods,
                        )
                    } == EGL_TRUE
                    {
                        for (m, ext) in mods.into_iter().zip(external.into_iter()) {
                            if ext == 0 {
                                out.push(DmabufFormatEntry {
                                    format: fmt as u32,
                                    modifier: m,
                                });
                                added = true;
                            }
                        }
                    }
                }
            }
            if !added {
                out.push(DmabufFormatEntry {
                    format: fmt as u32,
                    modifier: 0,
                });
            }
        }
        out
    }

    /// Import a `DmabufData` into the currently bound `GL_TEXTURE_2D` via `EGLImageKHR`.
    pub fn bind_dmabuf_to_current_texture(&self, dmabuf: &DmabufData) -> Option<EGLImageKHR> {
        let create_image = self.create_image?;
        let target_tex = self.gl_egl_image_target_tex2d?;
        if !self.extensions.contains("EGL_EXT_image_dma_buf_import") {
            return None;
        }
        let has_mods = self.extensions.contains("EGL_EXT_image_dma_buf_import_modifiers");
        let mut attribs: Vec<EGLint> = vec![
            EGL_WIDTH,
            dmabuf.width,
            EGL_HEIGHT,
            dmabuf.height,
            EGL_LINUX_DRM_FOURCC_EXT,
            dmabuf.format as EGLint,
        ];
        const PLANE_ATTRS: [(EGLint, EGLint, EGLint, EGLint, EGLint); 4] = [
            (
                EGL_DMA_BUF_PLANE0_FD_EXT,
                EGL_DMA_BUF_PLANE0_OFFSET_EXT,
                EGL_DMA_BUF_PLANE0_PITCH_EXT,
                EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT,
                EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT,
            ),
            (
                EGL_DMA_BUF_PLANE1_FD_EXT,
                EGL_DMA_BUF_PLANE1_OFFSET_EXT,
                EGL_DMA_BUF_PLANE1_PITCH_EXT,
                EGL_DMA_BUF_PLANE1_MODIFIER_LO_EXT,
                EGL_DMA_BUF_PLANE1_MODIFIER_HI_EXT,
            ),
            (
                EGL_DMA_BUF_PLANE2_FD_EXT,
                EGL_DMA_BUF_PLANE2_OFFSET_EXT,
                EGL_DMA_BUF_PLANE2_PITCH_EXT,
                EGL_DMA_BUF_PLANE2_MODIFIER_LO_EXT,
                EGL_DMA_BUF_PLANE2_MODIFIER_HI_EXT,
            ),
            (
                EGL_DMA_BUF_PLANE3_FD_EXT,
                EGL_DMA_BUF_PLANE3_OFFSET_EXT,
                EGL_DMA_BUF_PLANE3_PITCH_EXT,
                EGL_DMA_BUF_PLANE3_MODIFIER_LO_EXT,
                EGL_DMA_BUF_PLANE3_MODIFIER_HI_EXT,
            ),
        ];
        for p in &dmabuf.planes {
            let idx = p.plane_idx as usize;
            if idx >= 4 {
                continue;
            }
            let (fd_a, off_a, pitch_a, mlo_a, mhi_a) = PLANE_ATTRS[idx];
            attribs.extend_from_slice(&[
                fd_a,
                p.raw_fd(),
                off_a,
                p.offset as EGLint,
                pitch_a,
                p.stride as EGLint,
            ]);
            if has_mods && p.modifier != 0x00ff_ffff_ffff_ffff {
                attribs.extend_from_slice(&[
                    mlo_a,
                    (p.modifier & 0xffff_ffff) as EGLint,
                    mhi_a,
                    (p.modifier >> 32) as EGLint,
                ]);
            }
        }
        attribs.push(EGL_NONE);

        let image = unsafe {
            create_image(
                self.display,
                EGL_NO_CONTEXT,
                EGL_LINUX_DMA_BUF_EXT,
                ptr::null_mut(),
                attribs.as_ptr(),
            )
        };
        if image == EGL_NO_IMAGE_KHR {
            return None;
        }
        unsafe {
            target_tex(GL_TEXTURE_2D, image);
        }
        Some(image)
    }

    pub fn destroy_image(&self, image: EGLImageKHR) {
        if image != EGL_NO_IMAGE_KHR {
            if let Some(destroy) = self.destroy_image {
                unsafe {
                    destroy(self.display, image);
                }
            }
        }
    }
}

impl Drop for EglDevice {
    fn drop(&mut self) {
        unsafe {
            eglMakeCurrent(self.display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
            if self.context != EGL_NO_CONTEXT {
                eglDestroyContext(self.display, self.context);
            }
            if self.display != EGL_NO_DISPLAY {
                eglTerminate(self.display);
            }
        }
    }
}

fn get_platform_display(platform: EGLenum, native_display: *mut c_void) -> Result<EGLDisplay> {
    let p = load_gl_proc("eglGetPlatformDisplay");
    if !p.is_null() {
        let f: EglGetPlatformDisplayFn = unsafe { std::mem::transmute(p) };
        let dpy = unsafe { f(platform, native_display, ptr::null()) };
        if dpy != EGL_NO_DISPLAY {
            return Ok(dpy);
        }
    }
    let p_ext = load_gl_proc("eglGetPlatformDisplayEXT");
    if !p_ext.is_null() {
        let f: unsafe extern "C" fn(EGLenum, *mut c_void, *const EGLint) -> EGLDisplay =
            unsafe { std::mem::transmute(p_ext) };
        let dpy = unsafe { f(platform, native_display, ptr::null()) };
        if dpy != EGL_NO_DISPLAY {
            return Ok(dpy);
        }
    }
    let dpy = unsafe { eglGetDisplay(native_display) };
    if dpy == EGL_NO_DISPLAY {
        bail!("Failed to acquire EGLDisplay for platform 0x{platform:x}");
    }
    Ok(dpy)
}

pub fn _keep_context_import() {}
