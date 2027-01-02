// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! Surfaceless EGL/GLES2 checks. They need Mesa (llvmpipe is enough) and no DRM.

use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, MutexGuard};

use glow::HasContext;
use wayland_client::protocol::wl_output::Transform as ClientTransform;
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols_wlr::layer_shell::v1::server::zwlr_layer_shell_v1::Layer;
use wayland_protocols_wlr::layer_shell::v1::server::zwlr_layer_surface_v1::{
    Anchor, KeyboardInteractivity,
};
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Display, Resource};

use gefach::output::{OutputModeInfo, OutputState};
use gefach::render::egl::{EGL_NO_SURFACE, EglDevice};
use gefach::render::gles::GlesRenderer;
use gefach::render::{RenderItem, collect_output_render_items};
use gefach::state::{GefachClientState, GefachState};
use gefach::types::{Color32F, Fourcc, PixelBuffer, Point, Size, Subpixel, Transform};
use gefach::wayland::compositor::SurfaceData;
use gefach::wayland::layer_shell::{LayerSurfaceHandle, LayerSurfaceInner};

fn gl_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

struct Gl {
    egl: EglDevice,
    renderer: GlesRenderer,
    gl: glow::Context,
    fbo: glow::Framebuffer,
    tex: glow::Texture,
    width: i32,
    height: i32,
}

impl Gl {
    fn new(width: i32, height: i32) -> Self {
        let egl = EglDevice::surfaceless().expect("surfaceless EGL (install Mesa / llvmpipe)");
        egl.make_current(EGL_NO_SURFACE).expect("eglMakeCurrent");
        let renderer = GlesRenderer::new().expect("GlesRenderer");
        let gl = unsafe { glow::Context::from_loader_function(gefach::render::egl::load_gl_proc) };
        let (fbo, tex) = unsafe {
            let tex = gl.create_texture().expect("tex");
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                width,
                height,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            let fbo = gl.create_framebuffer().expect("fbo");
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            assert_eq!(gl.check_framebuffer_status(glow::FRAMEBUFFER), glow::FRAMEBUFFER_COMPLETE);
            (fbo, tex)
        };
        Self {
            egl,
            renderer,
            gl,
            fbo,
            tex,
            width,
            height,
        }
    }

    fn bind(&self) {
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
        }
    }

    fn render(&mut self, transform: Transform, clear: Color32F, items: &[RenderItem]) {
        self.bind();
        self.renderer.render_items(&self.egl, self.width, self.height, transform, clear, items);
    }

    fn pixels(&mut self, transform: Transform) -> (Vec<u8>, u32, u32) {
        self.bind();
        let (px, w, h) = self.renderer.read_pixels_xrgb(self.width, self.height, transform);
        (px.to_vec(), w, h)
    }
}

impl Drop for Gl {
    fn drop(&mut self) {
        unsafe {
            self.gl.delete_framebuffer(self.fbo);
            self.gl.delete_texture(self.tex);
        }
        self.renderer.cleanup(&self.egl);
    }
}

fn xrgb(r: u8, g: u8, b: u8) -> [u8; 4] {
    [b, g, r, 255]
}

fn shm_fd(bytes: &[u8]) -> OwnedFd {
    let fd = rustix::fs::memfd_create(c"gefach-gles", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    rustix::fs::ftruncate(&fd, bytes.len() as u64).unwrap();
    let mut file = std::fs::File::from(fd.try_clone().unwrap());
    std::io::Write::write_all(&mut file, bytes).unwrap();
    fd
}

#[derive(Default)]
struct App {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    viewporter: Option<wp_viewporter::WpViewporter>,
}

macro_rules! sink {
    ($($iface:ty),* $(,)?) => {$(
        impl Dispatch<$iface, ()> for App {
            fn event(
                _: &mut Self,
                _: &$iface,
                _: <$iface as wayland_client::Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )*};
}

sink!(
    wl_compositor::WlCompositor,
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_buffer::WlBuffer,
    wl_surface::WlSurface,
    wp_viewporter::WpViewporter,
    wp_viewport::WpViewport,
);

impl Dispatch<wl_registry::WlRegistry, ()> for App {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_compositor" if state.compositor.is_none() => {
                state.compositor = Some(registry.bind(name, version.min(6), qh, ()));
            }
            "wl_shm" if state.shm.is_none() => {
                state.shm = Some(registry.bind(name, version.min(1), qh, ()));
            }
            "wp_viewporter" if state.viewporter.is_none() => {
                state.viewporter = Some(registry.bind(name, version.min(1), qh, ()));
            }
            _ => {}
        }
    }
}

struct Link {
    conn: Connection,
    eq: wayland_client::EventQueue<App>,
    app: App,
    server_id: wayland_server::backend::ClientId,
}

fn pump(display: &mut Display<GefachState>, state: &mut GefachState, link: &mut Link) {
    for _ in 0..6 {
        let _ = link.conn.flush();
        display.dispatch_clients(state).unwrap();
        state.after_dispatch();
        let _ = display.flush_clients();
        link.eq.dispatch_pending(&mut link.app).unwrap();
        if let Some(guard) = link.eq.prepare_read() {
            let _ = guard.read();
        }
        link.eq.dispatch_pending(&mut link.app).unwrap();
    }
}

fn connect(display: &mut Display<GefachState>, state: &mut GefachState) -> Link {
    let (server, client) = UnixStream::pair().unwrap();
    let server_client =
        display.handle().insert_client(server, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(client).unwrap();
    let eq = conn.new_event_queue();
    let _registry = conn.display().get_registry(&eq.handle(), ());
    let mut link = Link {
        conn,
        eq,
        app: App::default(),
        server_id: server_client.id(),
    };
    pump(display, state, &mut link);
    link
}

fn server_surface(
    display: &Display<GefachState>,
    link: &Link,
    proxy: &wl_surface::WlSurface,
) -> WlSurface {
    let object = display
        .handle()
        .backend_handle()
        .object_for_protocol_id(
            link.server_id.clone(),
            WlSurface::interface(),
            proxy.id().protocol_id(),
        )
        .unwrap();
    WlSurface::from_id(&display.handle(), object).unwrap()
}

fn fresh(name: &str) -> (Display<GefachState>, GefachState, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let display: Display<GefachState> = Display::new().unwrap();
    let state = GefachState::new(
        display.handle(),
        name.into(),
        None,
        Some(tmp.path().to_path_buf()),
        false,
    );
    (display, state, tmp)
}

fn add_output(
    display: &Display<GefachState>,
    state: &mut GefachState,
    name: &str,
    w: i32,
    h: i32,
    x: i32,
) {
    let mode = OutputModeInfo {
        width: w,
        height: h,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &display.handle(),
        name.into(),
        name.into(),
        (w, h),
        Subpixel::Unknown,
        vec![mode],
        mode,
        Point::new(x, 0),
        Transform::Normal,
        1.0,
        state.outputs.is_empty(),
    ));
}

fn commit_shm(
    link: &mut Link,
    surface: &wl_surface::WlSurface,
    pixels: &[u8],
    w: i32,
    h: i32,
    format: wl_shm::Format,
) {
    let qh = link.eq.handle();
    let fd = shm_fd(pixels);
    let pool = link.app.shm.as_ref().unwrap().create_pool(fd.as_fd(), pixels.len() as i32, &qh, ());
    let buffer = pool.create_buffer(0, w, h, w * 4, format, &qh, ());
    pool.destroy();
    surface.attach(Some(&buffer), 0, 0);
    surface.commit();
}

fn sample(buf: &[u8], w: u32, x: i32, y: i32) -> [u8; 4] {
    let i = (y as usize * w as usize + x as usize) * 4;
    buf[i..i + 4].try_into().unwrap()
}

fn near(px: [u8; 4], rgb: [u8; 3]) -> bool {
    px[0].abs_diff(rgb[2]) < 40 && px[1].abs_diff(rgb[1]) < 40 && px[2].abs_diff(rgb[0]) < 40
}

#[test]
fn shm_surface_remains_visible_after_150_idle_frames_on_other_workspace() {
    let _gl_guard = gl_lock();
    let (mut display, mut state, _tmp) = fresh("gles-idle");
    let mut link = connect(&mut display, &mut state);
    let qh = link.eq.handle();
    let surface = link.app.compositor.as_ref().unwrap().create_surface(&qh, ());
    let mut red = Vec::new();
    for _ in 0..(64 * 64) {
        red.extend_from_slice(&xrgb(255, 0, 0));
    }
    commit_shm(&mut link, &surface, &red, 64, 64, wl_shm::Format::Xrgb8888);
    pump(&mut display, &mut state, &mut link);
    let server = server_surface(&display, &link, &surface);
    assert!(SurfaceData::of(&server).unwrap().inner.lock().unwrap().buffer.is_some());

    let mut gl = Gl::new(64, 64);
    let item = RenderItem::Surface {
        surface: server.clone(),
        pos: Point::new(0, 0),
        size: Size::new(64, 64),
        clip: None,
    };
    let clear = Color32F::new(0.0, 0.0, 1.0, 1.0);
    gl.render(Transform::Normal, clear, &[item.clone()]);
    let (frame, w, h) = gl.pixels(Transform::Normal);
    assert_eq!((w, h), (64, 64));
    assert!(near(sample(&frame, w, 32, 32), [255, 0, 0]), "first frame is red");
    assert!(SurfaceData::of(&server).unwrap().inner.lock().unwrap().buffer.is_none());

    for _ in 2..=155 {
        gl.render(Transform::Normal, clear, &[]);
    }
    gl.render(Transform::Normal, clear, &[item]);
    let (frame, w, _) = gl.pixels(Transform::Normal);
    assert!(
        near(sample(&frame, w, 32, 32), [255, 0, 0]),
        "static shm stays red after the 120-frame idle eviction, got {:?}",
        sample(&frame, w, 32, 32)
    );
}

#[test]
fn all_eight_buffer_transforms_and_viewport_source_crop_pixel_exact() {
    let _gl_guard = gl_lock();
    let (mut display, mut state, _tmp) = fresh("gles-tf");
    let mut link = connect(&mut display, &mut state);
    let qh = link.eq.handle();
    let surface = link.app.compositor.as_ref().unwrap().create_surface(&qh, ());
    let viewport = link.app.viewporter.as_ref().unwrap().get_viewport(&surface, &qh, ());

    let mut wide = Vec::new();
    for _ in 0..(8 * 4) {
        wide.extend_from_slice(&xrgb(255, 0, 0));
    }
    commit_shm(&mut link, &surface, &wide, 8, 4, wl_shm::Format::Xrgb8888);
    pump(&mut display, &mut state, &mut link);
    let server = server_surface(&display, &link, &surface);

    let transforms = [
        ClientTransform::Normal,
        ClientTransform::_90,
        ClientTransform::_180,
        ClientTransform::_270,
        ClientTransform::Flipped,
        ClientTransform::Flipped90,
        ClientTransform::Flipped180,
        ClientTransform::Flipped270,
    ];
    for tf in transforms {
        surface.set_buffer_transform(tf);
        surface.commit();
        pump(&mut display, &mut state, &mut link);
        let st = SurfaceData::of(&server).unwrap();
        let size = st.inner.lock().unwrap().buffer_size;
        let swaps = matches!(
            tf,
            ClientTransform::_90
                | ClientTransform::_270
                | ClientTransform::Flipped90
                | ClientTransform::Flipped270
        );
        if swaps {
            assert_eq!((size.w, size.h), (4, 8), "{tf:?} swaps 8x4");
        } else {
            assert_eq!((size.w, size.h), (8, 4), "{tf:?} keeps 8x4");
        }
    }

    // Corners of the 4x4 are the four colours. Verify all 8 buffer_transforms
    // across the full 4x4 buffer mapped onto a 64x64 destination.
    let mut pix = vec![[0u8, 0u8, 0u8]; 16];
    pix[0] = [255, 0, 0];
    pix[1] = [255, 0, 0];
    pix[4] = [255, 0, 0];
    pix[5] = [255, 0, 0];
    pix[2] = [0, 255, 0];
    pix[3] = [0, 255, 0];
    pix[6] = [0, 255, 0];
    pix[7] = [0, 255, 0];
    pix[8] = [0, 0, 255];
    pix[9] = [0, 0, 255];
    pix[12] = [0, 0, 255];
    pix[13] = [0, 0, 255];
    pix[10] = [255, 255, 255];
    pix[11] = [255, 255, 255];
    pix[14] = [255, 255, 255];
    pix[15] = [255, 255, 255];
    let bytes: Vec<u8> = pix.iter().flat_map(|c| xrgb(c[0], c[1], c[2])).collect();
    commit_shm(&mut link, &surface, &bytes, 4, 4, wl_shm::Format::Xrgb8888);
    viewport.set_destination(64, 64);

    let expect = [
        (ClientTransform::Normal, ([255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255])),
        (ClientTransform::_90, ([0, 255, 0], [255, 255, 255], [255, 0, 0], [0, 0, 255])),
        (ClientTransform::_180, ([255, 255, 255], [0, 0, 255], [0, 255, 0], [255, 0, 0])),
        (ClientTransform::_270, ([0, 0, 255], [255, 0, 0], [255, 255, 255], [0, 255, 0])),
        (ClientTransform::Flipped, ([0, 255, 0], [255, 0, 0], [255, 255, 255], [0, 0, 255])),
        (ClientTransform::Flipped90, ([255, 255, 255], [0, 255, 0], [0, 0, 255], [255, 0, 0])),
        (ClientTransform::Flipped180, ([0, 0, 255], [255, 255, 255], [255, 0, 0], [0, 255, 0])),
        (ClientTransform::Flipped270, ([255, 0, 0], [0, 0, 255], [0, 255, 0], [255, 255, 255])),
    ];
    let mut gl = Gl::new(64, 64);
    let clear = Color32F::new(0.0, 0.0, 0.0, 1.0);
    for (tf, (tl, tr, bl, br)) in expect {
        surface.set_buffer_transform(tf);
        surface.commit();
        pump(&mut display, &mut state, &mut link);
        let logical = SurfaceData::of(&server).unwrap().inner.lock().unwrap().logical_size();
        assert_eq!((logical.w, logical.h), (64, 64), "{tf:?} uses the viewport destination");
        gl.render(
            Transform::Normal,
            clear,
            &[RenderItem::Surface {
                surface: server.clone(),
                pos: Point::new(0, 0),
                size: Size::new(64, 64),
                clip: None,
            }],
        );
        let (frame, w, _) = gl.pixels(Transform::Normal);
        let got = (
            sample(&frame, w, 16, 16),
            sample(&frame, w, 48, 16),
            sample(&frame, w, 16, 48),
            sample(&frame, w, 48, 48),
        );
        assert!(near(got.0, tl), "{tf:?} top-left {:?} != {tl:?}", got.0);
        assert!(near(got.1, tr), "{tf:?} top-right {:?} != {tr:?}", got.1);
        assert!(near(got.2, bl), "{tf:?} bottom-left {:?} != {bl:?}", got.2);
        assert!(near(got.3, br), "{tf:?} bottom-right {:?} != {br:?}", got.3);
    }

    // set_source is in post-transform, post-scale surface-local coordinates.
    // On _90, top-left quadrant (0, 0, 2, 2) of the rotated 4x4 buffer is green ([0, 255, 0]).
    surface.set_buffer_transform(ClientTransform::_90);
    viewport.set_source(0.0, 0.0, 2.0, 2.0);
    viewport.set_destination(64, 64);
    surface.commit();
    pump(&mut display, &mut state, &mut link);
    gl.render(
        Transform::Normal,
        clear,
        &[RenderItem::Surface {
            surface: server.clone(),
            pos: Point::new(0, 0),
            size: Size::new(64, 64),
            clip: None,
        }],
    );
    let (frame, w, _) = gl.pixels(Transform::Normal);
    assert!(near(sample(&frame, w, 32, 32), [0, 255, 0]), "_90 source crop should sample green");

    // At buffer_scale=2 on Normal, 4x4 buffer is 2x2 logical, so (1, 1, 1, 1) samples the
    // bottom-right white quadrant (not a zoomed-in corner of the top-left red quadrant).
    surface.set_buffer_transform(ClientTransform::Normal);
    surface.set_buffer_scale(2);
    viewport.set_source(1.0, 1.0, 1.0, 1.0);
    viewport.set_destination(64, 64);
    surface.commit();
    pump(&mut display, &mut state, &mut link);
    gl.render(
        Transform::Normal,
        clear,
        &[RenderItem::Surface {
            surface: server.clone(),
            pos: Point::new(0, 0),
            size: Size::new(64, 64),
            clip: None,
        }],
    );
    let (frame, w, _) = gl.pixels(Transform::Normal);
    assert!(
        near(sample(&frame, w, 32, 32), [255, 255, 255]),
        "scale=2 source crop should sample bottom-right white, got {:?}",
        sample(&frame, w, 32, 32)
    );
}

#[test]
fn viewport_source_without_destination_uses_source_size_without_stretching() {
    let _gl_guard = gl_lock();
    let (mut display, mut state, _tmp) = fresh("gles-vp-src-only");
    let mut link = connect(&mut display, &mut state);
    let qh = link.eq.handle();
    let surface = link.app.compositor.as_ref().unwrap().create_surface(&qh, ());
    let viewport = link.app.viewporter.as_ref().unwrap().get_viewport(&surface, &qh, ());

    let (bw, bh) = (128i32, 128i32);
    let mut pixels = Vec::with_capacity((bw * bh * 4) as usize);
    for y in 0..bh {
        for x in 0..bw {
            if x < 64 && y < 64 {
                pixels.extend_from_slice(&xrgb(255, 0, 0));
            } else {
                pixels.extend_from_slice(&xrgb(0, 255, 0));
            }
        }
    }
    commit_shm(&mut link, &surface, &pixels, bw, bh, wl_shm::Format::Xrgb8888);
    viewport.set_source(0.0, 0.0, 64.0, 64.0);
    viewport.set_destination(-1, -1);
    surface.commit();
    pump(&mut display, &mut state, &mut link);

    let server = server_surface(&display, &link, &surface);
    let logical = SurfaceData::logical_size(&server);
    assert_eq!(logical, Size::new(64, 64));

    let mut gl = Gl::new(128, 128);
    let clear = Color32F::new(0.0, 0.0, 1.0, 1.0);
    for clip in [None, Some(gefach::types::Rectangle::new(Point::new(0, 0), Size::new(64, 64)))] {
        gl.render(
            Transform::Normal,
            clear,
            &[RenderItem::Surface {
                surface: server.clone(),
                pos: Point::new(0, 0),
                size: logical,
                clip,
            }],
        );
        let (frame, w, _) = gl.pixels(Transform::Normal);
        assert!(near(sample(&frame, w, 32, 32), [255, 0, 0]), "clip={clip:?} top-left red");
        assert!(near(sample(&frame, w, 96, 32), [0, 0, 255]), "clip={clip:?} right stays blue");
        assert!(near(sample(&frame, w, 32, 96), [0, 0, 255]), "clip={clip:?} bottom stays blue");
        assert!(near(sample(&frame, w, 96, 96), [0, 0, 255]), "clip={clip:?} corner stays blue");
    }

    // Attaching a null buffer must report logical_size 0x0 even with viewport_dst set.
    viewport.set_destination(64, 64);
    surface.attach(None, 0, 0);
    surface.commit();
    pump(&mut display, &mut state, &mut link);
    assert_eq!(SurfaceData::logical_size(&server), Size::new(0, 0));
}

#[test]
fn read_pixels_xrgb_zero_reallocation_and_output_transform_unrotation() {
    let _gl_guard = gl_lock();
    let mut gl = Gl::new(320, 200);
    let clear = Color32F::new(0.0, 0.0, 1.0, 1.0);
    gl.render(Transform::Normal, clear, &[]);
    gl.bind();
    let (warm, _, _) = gl.renderer.read_pixels_xrgb(320, 200, Transform::Normal);
    let ptr = warm.as_ptr();
    let len = warm.len();
    for tf in [Transform::Normal, Transform::_90] {
        for _ in 0..50 {
            gl.bind();
            let (px, _, _) = gl.renderer.read_pixels_xrgb(320, 200, tf);
            assert_eq!(px.as_ptr(), ptr, "readback buffer was reallocated");
            assert_eq!(px.len(), len);
        }
    }

    drop(gl);
    let mut gl = Gl::new(200, 320);
    gl.render(
        Transform::_90,
        clear,
        &[RenderItem::Solid {
            rect: gefach::types::Rectangle::new(Point::new(0, 0), Size::new(40, 20)),
            color: Color32F::new(1.0, 0.0, 0.0, 1.0),
        }],
    );
    let (frame, w, h) = gl.pixels(Transform::_90);
    assert_eq!((w, h), (320, 200));
    assert!(near(sample(&frame, w, 8, 8), [255, 0, 0]), "unrotated top-left stays red");
    assert!(near(sample(&frame, w, 200, 100), [0, 0, 255]), "the rest stays the clear colour");
}

#[test]
fn image_copy_capture_full_vs_partial_blit_and_single_output_dirty_bit() {
    use wayland_client::protocol::wl_output;
    use wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1;
    use wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1;
    use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1;
    use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{
        ExtImageCopyCaptureManagerV1, Options,
    };
    use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1;

    let _gl_guard = gl_lock();
    let (mut display, mut state, _tmp) = fresh("gles-copy");
    add_output(&display, &mut state, "DP-2", 32, 16, 0);
    add_output(&display, &mut state, "HDMI-A-1", 32, 16, 32);
    state.needs_redraw = 0;

    #[derive(Default)]
    struct Cap {
        shm: Option<wl_shm::WlShm>,
        output: Option<wl_output::WlOutput>,
        sources: Option<ExtOutputImageCaptureSourceManagerV1>,
        copy: Option<ExtImageCopyCaptureManagerV1>,
        width: i32,
        height: i32,
    }
    impl Dispatch<wl_registry::WlRegistry, ()> for Cap {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            else {
                return;
            };
            match interface.as_str() {
                "wl_shm" if state.shm.is_none() => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "wl_output" if state.output.is_none() => {
                    state.output = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "ext_output_image_capture_source_manager_v1" if state.sources.is_none() => {
                    state.sources = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "ext_image_copy_capture_manager_v1" if state.copy.is_none() => {
                    state.copy = Some(registry.bind(name, version.min(1), qh, ()));
                }
                _ => {}
            }
        }
    }
    macro_rules! cap_sink {
        ($($iface:ty),* $(,)?) => {$(
            impl Dispatch<$iface, ()> for Cap {
                fn event(
                    _: &mut Self,
                    _: &$iface,
                    _: <$iface as wayland_client::Proxy>::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                }
            }
        )*};
    }
    cap_sink!(
        wl_shm::WlShm,
        wl_shm_pool::WlShmPool,
        wl_buffer::WlBuffer,
        wl_output::WlOutput,
        ExtImageCaptureSourceV1,
        ExtOutputImageCaptureSourceManagerV1,
        ExtImageCopyCaptureManagerV1,
        ExtImageCopyCaptureFrameV1,
    );
    impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for Cap {
        fn event(
            state: &mut Self,
            _: &ExtImageCopyCaptureSessionV1,
            event: <ExtImageCopyCaptureSessionV1 as wayland_client::Proxy>::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_session_v1::Event;
            if let Event::BufferSize {
                width,
                height,
            } = event
            {
                state.width = width as i32;
                state.height = height as i32;
            }
        }
    }

    let (server, client) = UnixStream::pair().unwrap();
    display.handle().insert_client(server, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(client).unwrap();
    let mut eq = conn.new_event_queue::<Cap>();
    let _registry = conn.display().get_registry(&eq.handle(), ());
    let mut cap = Cap::default();
    for _ in 0..8 {
        let _ = conn.flush();
        display.dispatch_clients(&mut state).unwrap();
        state.after_dispatch();
        let _ = display.flush_clients();
        eq.dispatch_pending(&mut cap).unwrap();
        if let Some(guard) = eq.prepare_read() {
            let _ = guard.read();
        }
        eq.dispatch_pending(&mut cap).unwrap();
    }
    fn pump_cap(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        conn: &Connection,
        eq: &mut wayland_client::EventQueue<Cap>,
        cap: &mut Cap,
    ) {
        for _ in 0..8 {
            let _ = conn.flush();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            let _ = display.flush_clients();
            eq.dispatch_pending(cap).unwrap();
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            eq.dispatch_pending(cap).unwrap();
        }
    }

    let qh = eq.handle();
    let source = cap.sources.as_ref().unwrap().create_source(cap.output.as_ref().unwrap(), &qh, ());
    let session = cap.copy.as_ref().unwrap().create_session(&source, Options::empty(), &qh, ());
    pump_cap(&mut display, &mut state, &conn, &mut eq, &mut cap);
    assert_eq!((cap.width, cap.height), (32, 16));

    let qh = eq.handle();
    let stride = cap.width * 4 + 8;
    let pool_len = stride * cap.height;
    let fd = shm_fd(&vec![0u8; pool_len as usize]);
    let pool = cap.shm.as_ref().unwrap().create_pool(fd.as_fd(), pool_len, &qh, ());
    let buffer =
        pool.create_buffer(0, cap.width, cap.height, stride, wl_shm::Format::Xrgb8888, &qh, ());
    let frame = session.create_frame(&qh, ());
    frame.attach_buffer(&buffer);
    frame.capture();
    pump_cap(&mut display, &mut state, &conn, &mut eq, &mut cap);
    assert!(state.output_needs_redraw(0), "capture dirties only DP-2");
    assert!(!state.output_needs_redraw(1), "HDMI-A-1 stays clean");

    let mut pending = state.image_copy.pending.pop().unwrap();
    pending.dest.x = 4;
    let server_buffer = pending.buffer.clone();
    gefach::wayland::shm::with_shm_buffer_contents_mut(&server_buffer, |dst, _| {
        dst.fill(0xAB);
    });
    let pattern = [9u8, 8, 7, 6];
    let mut fb = Vec::new();
    for _ in 0..(cap.width * cap.height) {
        fb.extend_from_slice(&pattern);
    }
    gefach::protocols::image_copy_capture::finish_image_copy(
        pending,
        &fb,
        cap.width as u32,
        cap.height as u32,
        &[],
        0,
        0,
        0,
        0,
    );
    gefach::wayland::shm::with_shm_buffer_contents(&server_buffer, |px, spec| {
        assert_eq!(spec.stride, stride);
        for x in 0..4 {
            assert_eq!(
                &px[x * 4..x * 4 + 4],
                &[0, 0, 0, 0],
                "partial blit zeros the uncovered strip"
            );
        }
        assert_eq!(&px[4 * 4..4 * 4 + 4], &pattern, "copied pixels land at dest.x");
        assert_eq!(px[spec.width as usize * 4], 0, "a partial blit zeros stride padding too");
    })
    .unwrap();

    frame.destroy();
    pump_cap(&mut display, &mut state, &conn, &mut eq, &mut cap);
    state.needs_redraw = 0;
    let qh = eq.handle();
    let frame = session.create_frame(&qh, ());
    frame.attach_buffer(&buffer);
    frame.capture();
    pump_cap(&mut display, &mut state, &conn, &mut eq, &mut cap);
    let pending = state.image_copy.pending.pop().unwrap();
    assert_eq!(pending.dest.x, 0);
    let server_buffer = pending.buffer.clone();
    gefach::wayland::shm::with_shm_buffer_contents_mut(&server_buffer, |dst, _| {
        dst.fill(0xAB);
    });
    gefach::protocols::image_copy_capture::finish_image_copy(
        pending,
        &fb,
        cap.width as u32,
        cap.height as u32,
        &[],
        0,
        0,
        0,
        0,
    );
    gefach::wayland::shm::with_shm_buffer_contents(&server_buffer, |px, spec| {
        assert_eq!(&px[0..4], &pattern, "a covering blit writes the first pixel");
        assert_eq!(
            px[spec.width as usize * 4],
            0xAB,
            "a covering blit does not clear stride padding"
        );
    })
    .unwrap();
    let _ = pool;
}

#[test]
fn opaque_fullscreen_shm_occludes_background_after_shm_buffer_taken() {
    let _gl_guard = gl_lock();
    let (mut display, mut state, _tmp) = fresh("gles-occlude");
    add_output(&display, &mut state, "OUT", 64, 48, 0);
    let mut link = connect(&mut display, &mut state);
    let qh = link.eq.handle();
    let fg = link.app.compositor.as_ref().unwrap().create_surface(&qh, ());
    let bg = link.app.compositor.as_ref().unwrap().create_surface(&qh, ());
    let mut red = Vec::new();
    let mut green = Vec::new();
    for _ in 0..(64 * 48) {
        red.extend_from_slice(&xrgb(255, 0, 0));
        green.extend_from_slice(&xrgb(0, 255, 0));
    }
    commit_shm(&mut link, &fg, &red, 64, 48, wl_shm::Format::Xrgb8888);
    commit_shm(&mut link, &bg, &green, 64, 48, wl_shm::Format::Argb8888);
    pump(&mut display, &mut state, &mut link);
    let fg_s = server_surface(&display, &link, &fg);
    let bg_s = server_surface(&display, &link, &bg);

    state.outputs[0].layer_map.map_layer(LayerSurfaceHandle {
        inner: Arc::new(Mutex::new(LayerSurfaceInner {
            wl_surface: bg_s.clone(),
            layer_surface: None,
            namespace: "wall".into(),
            layer: Layer::Background,
            size: (64, 48),
            anchor: Anchor::empty(),
            exclusive_zone: 0,
            margin: (0, 0, 0, 0),
            keyboard_interactivity: KeyboardInteractivity::None,
            pending_keyboard_interactivity: KeyboardInteractivity::None,
            initial_configure_sent: true,
            configured_size: (64, 48),
        })),
    });
    state.outputs[0].layer_map.arrange(Size::new(64, 48));

    let tl = gefach::wayland::xdg_shell::ToplevelHandle::default();
    {
        let mut inner = tl.inner.lock().unwrap();
        inner.wl_surface = Some(fg_s.clone());
        inner.geometry = Some(gefach::types::Rectangle::from_size(Size::new(64, 48)));
    }
    let id = state.register_new_view(tl, false);
    let idx = state.view_index_by_id(id).unwrap();
    state.views[idx].location = Point::new(0, 0);
    state.views[idx].placed = true;
    state.views[idx].fullscreen = true;
    state.views[idx].ssd_enabled = false;

    let mut gl = Gl::new(64, 48);
    gl.render(
        Transform::Normal,
        Color32F::new(0.0, 0.0, 0.0, 1.0),
        &[RenderItem::Surface {
            surface: fg_s.clone(),
            pos: Point::new(0, 0),
            size: Size::new(64, 48),
            clip: None,
        }],
    );
    assert!(SurfaceData::of(&fg_s).unwrap().inner.lock().unwrap().shm_released);
    assert!(SurfaceData::of(&fg_s).unwrap().inner.lock().unwrap().buffer.is_none());
    assert!(SurfaceData::of(&fg_s).unwrap().inner.lock().unwrap().buffer_opaque);

    let items = collect_output_render_items(&mut state, "OUT", false);
    let has_bg = items.iter().any(|item| match item {
        RenderItem::Surface {
            surface,
            ..
        } => surface == &bg_s,
        _ => false,
    });
    let has_fg = items.iter().any(|item| match item {
        RenderItem::Surface {
            surface,
            ..
        } => surface == &fg_s,
        _ => false,
    });
    assert!(
        !has_bg,
        "opaque fullscreen still occludes the wallpaper after the shm buffer is taken"
    );
    assert!(has_fg, "the fullscreen window itself is still painted from the cached texture");
}

#[test]
fn fire_and_doom_fire_gles_shader_burn_and_reveal() {
    use gefach::render::burn::{BurnAnimation, BurnDirection, BurnMyWindowTheme};
    use gefach::types::Rectangle;
    use std::time::Instant;

    let _gl_guard = gl_lock();
    let (mut display, mut state, _tmp) = fresh("gles-fire-themes");
    state.rc.burn_my_window_enable_on_open = true;
    state.rc.burn_my_window_enable_on_close = true;
    state.rc.burn_my_window_duration_ms = 600;
    add_output(&display, &mut state, "OUT", 120, 120, 0);
    let mut link = connect(&mut display, &mut state);
    let qh = link.eq.handle();
    let win_s = link.app.compositor.as_ref().unwrap().create_surface(&qh, ());

    // Two-tone 80x80 surface: top half blue, bottom half green.
    let mut px = Vec::with_capacity(80 * 80 * 4);
    for y in 0..80 {
        for _ in 0..80 {
            if y < 40 {
                px.extend_from_slice(&xrgb(0, 0, 255));
            } else {
                px.extend_from_slice(&xrgb(0, 255, 0));
            }
        }
    }
    commit_shm(&mut link, &win_s, &px, 80, 80, wl_shm::Format::Xrgb8888);
    pump(&mut display, &mut state, &mut link);
    let srv_win = server_surface(&display, &link, &win_s);

    let tl = gefach::wayland::xdg_shell::ToplevelHandle::default();
    {
        let mut inner = tl.inner.lock().unwrap();
        inner.wl_surface = Some(srv_win.clone());
        inner.geometry = Some(Rectangle::from_size(Size::new(80, 80)));
    }
    let vid = state.register_new_view(tl, false);
    let idx = state.view_index_by_id(vid).unwrap();
    state.views[idx].location = Point::new(20, 30);
    state.views[idx].placed = true;
    state.views[idx].burn_opened = true;
    state.views[idx].ssd_enabled = false;
    state.burn_animations.clear();

    let mut gl = Gl::new(120, 120);
    let clear = Color32F::new(0.0, 0.0, 0.0, 1.0);
    gl.render(
        Transform::Normal,
        clear,
        &[RenderItem::Surface {
            surface: srv_win.clone(),
            pos: Point::new(20, 30),
            size: Size::new(80, 80),
            clip: None,
        }],
    );
    assert!(SurfaceData::of(&srv_win).unwrap().inner.lock().unwrap().shm_released);
    assert!(SurfaceData::of(&srv_win).unwrap().inner.lock().unwrap().buffer.is_none());

    // Capture closing snapshot, destroy the surface, bake into offscreen FBO before pruning.
    let snap = state.capture_view_burn_snapshot(idx).expect("snapshot");
    let close_anim = BurnAnimation::close(BurnMyWindowTheme::Fire, 600, snap, Instant::now());
    let win_rect = close_anim.rect;
    let eff_rect = close_anim.padded_rect();
    let owner = close_anim.owner_token();
    let burn_id = close_anim.id;
    let seed = close_anim.seed;
    let snap_arc = match close_anim.source {
        gefach::render::burn::BurnSource::ClosedSnapshot(ref s) => s.clone(),
        _ => unreachable!(),
    };

    win_s.destroy();
    pump(&mut display, &mut state, &mut link);

    gl.bind();
    gl.renderer.bake_pending_burns(&gl.egl, std::slice::from_ref(&close_anim));
    let bound_after_bake = unsafe { gl.gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) };
    assert_eq!(bound_after_bake, gl.fbo.0.get() as i32, "bake must restore bound FBO");

    let make_item =
        |theme: BurnMyWindowTheme, dir: BurnDirection, prog: f32| RenderItem::BurnWindow {
            burn_id,
            owner: owner.clone(),
            theme,
            direction: dir,
            progress: prog,
            seed,
            origin: close_anim.origin,
            window_rect: win_rect,
            effect_rect: eff_rect,
            live_items: Vec::new(),
            snapshot: Some(snap_arc.clone()),
        };

    let mut mid_close_frames = Vec::new();
    for theme in [BurnMyWindowTheme::Fire, BurnMyWindowTheme::DoomFire] {
        // Close progress = 0.0: upright orientation (top blue, bottom green).
        gl.render(Transform::Normal, clear, &[make_item(theme, BurnDirection::Close, 0.0)]);
        let bound_after_render = unsafe { gl.gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) };
        assert_eq!(bound_after_render, gl.fbo.0.get() as i32, "render must restore bound FBO");
        let (f0, w, _) = gl.pixels(Transform::Normal);
        assert!(near(sample(&f0, w, 60, 45), [0, 0, 255]), "top half should be blue ({theme:?})");
        assert!(
            near(sample(&f0, w, 60, 95), [0, 255, 0]),
            "bottom half should be green ({theme:?})"
        );

        // Close progress = 0.5: top still blue, bottom burned away, fire (r > b) in the middle.
        gl.render(Transform::Normal, clear, &[make_item(theme, BurnDirection::Close, 0.5)]);
        let (f5, w, _) = gl.pixels(Transform::Normal);
        assert!(
            near(sample(&f5, w, 60, 34), [0, 0, 255]),
            "top survives blue at p=0.5 ({theme:?})"
        );
        assert!(
            near(sample(&f5, w, 60, 105), [0, 0, 0]),
            "bottom burned to clear at p=0.5 ({theme:?})"
        );
        let mut saw_fire = false;
        for y in 30..110 {
            for x in 20..100 {
                let p = sample(&f5, w, x, y);
                if p[2] > 180 && p[2] > p[0].saturating_add(80) {
                    saw_fire = true;
                    break;
                }
            }
            if saw_fire {
                break;
            }
        }
        assert!(saw_fire, "expected fire pixels (r > b) at p=0.5 ({theme:?})");

        if theme == BurnMyWindowTheme::DoomFire {
            // Window is 80x80 at (20, 30); cell = clamp(floor(80 / 28), 4, 12) = 4.
            let mut saw_uniform_fire_tile = false;
            for by in 0..20 {
                for bx in 0..20 {
                    let x0 = 20 + bx * 4;
                    let y0 = 30 + by * 4;
                    let base = sample(&f5, w, x0, y0);
                    if base[2] > 180 && base[2] > base[0].saturating_add(80) {
                        for dy in 0..4 {
                            for dx in 0..4 {
                                let p = sample(&f5, w, x0 + dx, y0 + dy);
                                assert_eq!(
                                    p, base,
                                    "doom-fire 4x4 tile at ({x0}, {y0}) must be uniform at ({dx}, {dy})"
                                );
                            }
                        }
                        saw_uniform_fire_tile = true;
                    }
                }
            }
            assert!(saw_uniform_fire_tile, "expected uniform 4x4 doom-fire tile in GLES");
        }
        mid_close_frames.push(f5);

        // Close progress = 1.0: window fully gone.
        gl.render(Transform::Normal, clear, &[make_item(theme, BurnDirection::Close, 1.0)]);
        let (f1, w, _) = gl.pixels(Transform::Normal);
        assert!(near(sample(&f1, w, 60, 45), [0, 0, 0]));
        assert!(near(sample(&f1, w, 60, 95), [0, 0, 0]));

        // Open direction: 0.0 clear, 0.5 bottom revealed green, 1.0 full upright window.
        gl.render(Transform::Normal, clear, &[make_item(theme, BurnDirection::Open, 0.0)]);
        let (o0, w, _) = gl.pixels(Transform::Normal);
        assert!(near(sample(&o0, w, 60, 45), [0, 0, 0]));
        assert!(near(sample(&o0, w, 60, 95), [0, 0, 0]));

        gl.render(Transform::Normal, clear, &[make_item(theme, BurnDirection::Open, 0.5)]);
        let (o5, w, _) = gl.pixels(Transform::Normal);
        assert!(near(sample(&o5, w, 60, 34), [0, 0, 0]), "open top hidden at p=0.5 ({theme:?})");
        assert!(
            near(sample(&o5, w, 60, 105), [0, 255, 0]),
            "open bottom revealed green at p=0.5 ({theme:?})"
        );

        gl.render(Transform::Normal, clear, &[make_item(theme, BurnDirection::Open, 1.0)]);
        let (o1, w, _) = gl.pixels(Transform::Normal);
        assert!(near(sample(&o1, w, 60, 45), [0, 0, 255]), "open top blue at p=1.0 ({theme:?})");
        assert!(
            near(sample(&o1, w, 60, 95), [0, 255, 0]),
            "open bottom green at p=1.0 ({theme:?})"
        );
    }

    assert_ne!(mid_close_frames[0], mid_close_frames[1], "fire and doom-fire frames must differ");

    // Dropping the BurnAnimation releases the cached burn texture on the next prune.
    assert_eq!(gl.renderer.cached_burn_count(), 1);
    drop(owner);
    drop(close_anim);
    gl.render(Transform::Normal, clear, &[]);
    assert_eq!(gl.renderer.cached_burn_count(), 0);
}

#[test]
fn all_burn_my_window_themes_gles_render_and_differ() {
    use gefach::render::burn::{BurnAnimation, BurnDirection, BurnMyWindowTheme, BurnPadding};
    use gefach::types::Rectangle;
    use std::time::Instant;

    let _gl_guard = gl_lock();
    let (mut display, mut state, _tmp) = fresh("gles-all-burn-themes");
    state.rc.burn_my_window_enable_on_open = true;
    state.rc.burn_my_window_enable_on_close = true;
    state.rc.burn_my_window_duration_ms = 600;
    add_output(&display, &mut state, "OUT", 200, 200, 0);
    let mut link = connect(&mut display, &mut state);
    let qh = link.eq.handle();
    let win_s = link.app.compositor.as_ref().unwrap().create_surface(&qh, ());

    let mut px = Vec::with_capacity(80 * 80 * 4);
    for y in 0..80 {
        for _ in 0..80 {
            if y < 40 {
                px.extend_from_slice(&xrgb(0, 0, 255));
            } else {
                px.extend_from_slice(&xrgb(0, 255, 0));
            }
        }
    }
    commit_shm(&mut link, &win_s, &px, 80, 80, wl_shm::Format::Xrgb8888);
    pump(&mut display, &mut state, &mut link);
    let srv_win = server_surface(&display, &link, &win_s);

    let tl = gefach::wayland::xdg_shell::ToplevelHandle::default();
    {
        let mut inner = tl.inner.lock().unwrap();
        inner.wl_surface = Some(srv_win.clone());
        inner.geometry = Some(Rectangle::from_size(Size::new(80, 80)));
    }
    let vid = state.register_new_view(tl, false);
    let idx = state.view_index_by_id(vid).unwrap();
    state.views[idx].location = Point::new(60, 50);
    state.views[idx].placed = true;
    state.views[idx].burn_opened = true;
    state.views[idx].ssd_enabled = false;
    state.burn_animations.clear();

    let mut gl = Gl::new(200, 200);
    let clear = Color32F::new(0.0, 0.0, 0.0, 1.0);
    gl.render(
        Transform::Normal,
        clear,
        &[RenderItem::Surface {
            surface: srv_win.clone(),
            pos: Point::new(60, 50),
            size: Size::new(80, 80),
            clip: None,
        }],
    );

    let snap = state.capture_view_burn_snapshot(idx).expect("snapshot");
    let close_anim = BurnAnimation::close(BurnMyWindowTheme::Fire, 600, snap, Instant::now())
        .with_origin((0.85, 0.15));
    let win_rect = close_anim.rect;
    let owner = close_anim.owner_token();
    let burn_id = close_anim.id;
    let seed = close_anim.seed;
    let origin = close_anim.origin;
    let snap_arc = match close_anim.source {
        gefach::render::burn::BurnSource::ClosedSnapshot(ref s) => s.clone(),
        _ => unreachable!(),
    };

    win_s.destroy();
    pump(&mut display, &mut state, &mut link);

    gl.bind();
    gl.renderer.bake_pending_burns(&gl.egl, std::slice::from_ref(&close_anim));
    let bound_after_bake = unsafe { gl.gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) };
    assert_eq!(bound_after_bake, gl.fbo.0.get() as i32, "bake must restore bound FBO");

    let mut mid_close_frames: Vec<(BurnMyWindowTheme, Vec<u8>)> = Vec::new();
    for theme in BurnMyWindowTheme::ALL {
        let eff_rect = BurnPadding::for_window(theme, win_rect.size).expand(win_rect);
        let make_item = |dir: BurnDirection, prog: f32| RenderItem::BurnWindow {
            burn_id,
            owner: owner.clone(),
            theme,
            direction: dir,
            progress: prog,
            seed,
            origin,
            window_rect: win_rect,
            effect_rect: eff_rect,
            live_items: Vec::new(),
            snapshot: Some(snap_arc.clone()),
        };

        // Close endpoints
        gl.render(Transform::Normal, clear, &[make_item(BurnDirection::Close, 0.0)]);
        assert_eq!(
            unsafe { gl.gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) },
            gl.fbo.0.get() as i32,
            "render must restore bound FBO ({theme:?})"
        );
        let (c0, w, _) = gl.pixels(Transform::Normal);
        assert!(near(sample(&c0, w, 100, 65), [0, 0, 255]), "close 0.0 top blue ({theme:?})");
        assert!(near(sample(&c0, w, 100, 115), [0, 255, 0]), "close 0.0 bottom green ({theme:?})");

        gl.render(Transform::Normal, clear, &[make_item(BurnDirection::Close, 1.0)]);
        let (c1, w, _) = gl.pixels(Transform::Normal);
        assert!(near(sample(&c1, w, 100, 65), [0, 0, 0]), "close 1.0 top clear ({theme:?})");
        assert!(near(sample(&c1, w, 100, 115), [0, 0, 0]), "close 1.0 bottom clear ({theme:?})");

        // Open endpoints
        gl.render(Transform::Normal, clear, &[make_item(BurnDirection::Open, 0.0)]);
        let (o0, w, _) = gl.pixels(Transform::Normal);
        assert!(near(sample(&o0, w, 100, 65), [0, 0, 0]), "open 0.0 top clear ({theme:?})");
        assert!(near(sample(&o0, w, 100, 115), [0, 0, 0]), "open 0.0 bottom clear ({theme:?})");

        gl.render(Transform::Normal, clear, &[make_item(BurnDirection::Open, 1.0)]);
        let (o1, w, _) = gl.pixels(Transform::Normal);
        assert!(near(sample(&o1, w, 100, 65), [0, 0, 255]), "open 1.0 top blue ({theme:?})");
        assert!(near(sample(&o1, w, 100, 115), [0, 255, 0]), "open 1.0 bottom green ({theme:?})");

        // Mid-close and mid-open frames must be visible and differ from both endpoints.
        gl.render(Transform::Normal, clear, &[make_item(BurnDirection::Close, 0.48)]);
        let (cm, _, _) = gl.pixels(Transform::Normal);
        assert_ne!(cm, c0, "mid-close must differ from start ({theme:?})");
        assert_ne!(cm, c1, "mid-close must differ from end ({theme:?})");

        gl.render(Transform::Normal, clear, &[make_item(BurnDirection::Open, 0.48)]);
        let (om, _, _) = gl.pixels(Transform::Normal);
        assert_ne!(om, o0, "mid-open must differ from start ({theme:?})");
        assert_ne!(om, o1, "mid-open must differ from end ({theme:?})");

        mid_close_frames.push((theme, cm));
    }

    for i in 0..mid_close_frames.len() {
        for j in (i + 1)..mid_close_frames.len() {
            assert_ne!(
                mid_close_frames[i].1, mid_close_frames[j].1,
                "{:?} and {:?} mid-close frames must differ",
                mid_close_frames[i].0, mid_close_frames[j].0
            );
        }
    }

    assert_eq!(gl.renderer.cached_burn_count(), 1);
    drop(owner);
    drop(close_anim);
    gl.render(Transform::Normal, clear, &[]);
    assert_eq!(gl.renderer.cached_burn_count(), 0);
}

#[test]
fn released_pixel_buffer_texture_is_redrawn_from_cache() {
    let _gl_guard = gl_lock();
    let mut gl = Gl::new(64, 64);
    gl.renderer.enable_cpu_release();
    let buffer =
        PixelBuffer::from_slice(&[255, 0, 0, 255], Fourcc::ABGR8888, (1, 1), 1, Transform::Normal);
    let item = RenderItem::Pixel {
        buffer: buffer.clone(),
        pos: Point::new(0, 0),
        size: Size::new(64, 64),
    };

    let blue = Color32F::new(0.0, 0.0, 1.0, 1.0);
    gl.render(Transform::Normal, blue, std::slice::from_ref(&item));
    assert!(buffer.bytes.is_empty(), "CPU copy must be released after the GL upload");
    let (first, w, _) = gl.pixels(Transform::Normal);
    assert!(near(sample(&first, w, 32, 32), [255, 0, 0]), "first frame draws the pixel buffer");

    // The cursor and dockapp tiles keep their cached PixelBuffer across frames.
    // Once the CPU copy is released, the cached GL texture must still draw.
    let green = Color32F::new(0.0, 1.0, 0.0, 1.0);
    gl.render(Transform::Normal, green, std::slice::from_ref(&item));
    let (second, w, _) = gl.pixels(Transform::Normal);
    assert!(
        near(sample(&second, w, 32, 32), [255, 0, 0]),
        "cached GL texture must keep drawing after CPU copy release"
    );
}
