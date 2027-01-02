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
//! Dynamic `dlopen` module loader, `mpsc` worker pool, and tile rendering for dockapps.

use std::ffi::{CString, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gefach_dockapp_abi::{
    DescriptorFn, DockappDescriptor, DockappParam, DockappPointerEvent, DockappRgba, DockappStyle,
    GEFACH_DOCKAPP_ABI_VERSION, GEFACH_DOCKAPP_SYMBOL, HostApi, WorkerDropFn, WorkerTaskFn,
};
use tiny_skia::{Pixmap, PremultipliedColorU8};
use tracing::{debug, info, warn};

use crate::icons::AppIconCache;
use crate::theme::Theme;
use crate::theme::border::paint_border_region;
use crate::theme::color::Rgba;
use crate::theme::font::{FontRenderer, Justification};
use crate::types::PixelBuffer;

const WORKER_THREAD_COUNT: usize = 2;
const WORKER_STACK_SIZE: usize = 256 * 1024;

pub struct WorkerTask {
    pub instance_id: u64,
    pub task_id: u64,
    task_data: *mut c_void,
    run: WorkerTaskFn,
    drop_data: WorkerDropFn,
}

unsafe impl Send for WorkerTask {}

impl Drop for WorkerTask {
    fn drop(&mut self) {
        if !self.task_data.is_null() {
            (self.drop_data)(self.task_data);
            self.task_data = std::ptr::null_mut();
        }
    }
}

pub struct WorkerResult {
    pub instance_id: u64,
    pub task_id: u64,
    pub data: Vec<u8>,
}

struct EmitCtx {
    instance_id: u64,
    task_id: u64,
    tx: mpsc::Sender<WorkerResult>,
    emitted: bool,
}

extern "C" fn emit_task_output(out_ctx: *mut c_void, data_ptr: *const u8, data_len: usize) {
    if out_ctx.is_null() {
        return;
    }
    let ctx = unsafe { &mut *(out_ctx as *mut EmitCtx) };
    ctx.emitted = true;
    let data = if data_ptr.is_null() || data_len == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(data_ptr, data_len) }.to_vec()
    };
    let _ = ctx.tx.send(WorkerResult {
        instance_id: ctx.instance_id,
        task_id: ctx.task_id,
        data,
    });
}

pub struct DockappWorkerPool {
    task_tx: Option<mpsc::Sender<WorkerTask>>,
    pub result_rx: mpsc::Receiver<WorkerResult>,
    threads: Vec<JoinHandle<()>>,
}

impl DockappWorkerPool {
    pub fn new() -> Self {
        let (task_tx, task_rx) = mpsc::channel::<WorkerTask>();
        let (result_tx, result_rx) = mpsc::channel::<WorkerResult>();
        let shared_rx = Arc::new(Mutex::new(task_rx));
        let mut threads = Vec::with_capacity(WORKER_THREAD_COUNT);
        for i in 0..WORKER_THREAD_COUNT {
            let rx = shared_rx.clone();
            let tx = result_tx.clone();
            let builder = thread::Builder::new()
                .name(format!("gefach-dockapp-worker-{i}"))
                .stack_size(WORKER_STACK_SIZE);
            match builder.spawn(move || {
                loop {
                    let task = {
                        let Ok(guard) = rx.lock() else {
                            break;
                        };
                        guard.recv()
                    };
                    let Ok(task) = task else {
                        break;
                    };
                    let mut emit_ctx = EmitCtx {
                        instance_id: task.instance_id,
                        task_id: task.task_id,
                        tx: tx.clone(),
                        emitted: false,
                    };
                    let raw_data = task.task_data;
                    (task.run)(raw_data, (&mut emit_ctx as *mut EmitCtx).cast(), emit_task_output);
                    if !emit_ctx.emitted {
                        // A failed poll still completes: the instance must clear its
                        // in_flight flag so the next tick can retry.
                        let _ = emit_ctx.tx.send(WorkerResult {
                            instance_id: emit_ctx.instance_id,
                            task_id: emit_ctx.task_id,
                            data: Vec::new(),
                        });
                    }
                    // Drop task_data via WorkerTask::drop right here on the worker thread.
                }
            }) {
                Ok(h) => threads.push(h),
                Err(err) => warn!("Failed to spawn dockapp worker thread {i}: {err}"),
            }
        }
        Self {
            task_tx: Some(task_tx),
            result_rx,
            threads,
        }
    }

    pub fn sender(&self) -> Option<mpsc::Sender<WorkerTask>> {
        self.task_tx.clone()
    }

    pub fn shutdown(&mut self) {
        self.task_tx.take();
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

impl Drop for DockappWorkerPool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct LoadedLibrary {
    handle: *mut c_void,
    descriptor: &'static DockappDescriptor,
    path: PathBuf,
}

impl LoadedLibrary {
    fn open(path: &Path) -> Option<Self> {
        let cpath = CString::new(path.as_os_str().to_string_lossy().as_bytes()).ok()?;
        let handle = unsafe { libc::dlopen(cpath.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            let err = unsafe {
                let p = libc::dlerror();
                if p.is_null() {
                    "unknown dlopen error".to_string()
                } else {
                    std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            };
            warn!("Failed to dlopen dockapp {}: {err}", path.display());
            return None;
        }
        let sym = unsafe { libc::dlsym(handle, GEFACH_DOCKAPP_SYMBOL.as_ptr().cast()) };
        if sym.is_null() {
            warn!("Dockapp {} is missing symbol gefach_dockapp_descriptor", path.display());
            unsafe {
                libc::dlclose(handle);
            }
            return None;
        }
        let desc_fn: DescriptorFn = unsafe { std::mem::transmute(sym) };
        let desc_ptr = desc_fn();
        if desc_ptr.is_null() {
            warn!("Dockapp {} returned null descriptor", path.display());
            unsafe {
                libc::dlclose(handle);
            }
            return None;
        }
        let descriptor: &'static DockappDescriptor = unsafe { &*desc_ptr };
        if descriptor.abi_version != GEFACH_DOCKAPP_ABI_VERSION {
            warn!(
                "Dockapp {} ABI mismatch: module={}, host={}",
                path.display(),
                descriptor.abi_version,
                GEFACH_DOCKAPP_ABI_VERSION
            );
            unsafe {
                libc::dlclose(handle);
            }
            return None;
        }
        let mod_ver = unsafe { ptr_to_str(descriptor.version_ptr, descriptor.version_len) };
        if mod_ver != crate::GEFACH_VERSION {
            warn!(
                "Dockapp {} version mismatch: module='{}', gefach='{}'",
                path.display(),
                mod_ver,
                crate::GEFACH_VERSION
            );
            unsafe {
                libc::dlclose(handle);
            }
            return None;
        }
        let mod_name = unsafe { ptr_to_str(descriptor.name_ptr, descriptor.name_len) };
        info!("Loaded dockapp '{}' v{} from {}", mod_name, mod_ver, path.display());
        Some(Self {
            handle,
            descriptor,
            path: path.to_path_buf(),
        })
    }
}

impl Drop for LoadedLibrary {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            debug!("Unloading dockapp library {}", self.path.display());
            unsafe {
                libc::dlclose(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

unsafe fn ptr_to_str<'a>(ptr: *const u8, len: usize) -> &'a str {
    if ptr.is_null() || len == 0 {
        return "";
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(slice).unwrap_or("")
}

pub fn find_dockapp_library(name: &str) -> Option<PathBuf> {
    let filenames = [
        format!("gefach-dockapp-{name}.so"),
        format!("libgefach_dockapp_{name}.so"),
        format!("libgefach_dockapp_{}.so", name.replace('-', "_")),
    ];
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(env_dirs) = std::env::var("GEFACH_DOCKAPP_DIR") {
        for part in env_dirs.split(':').filter(|s| !s.is_empty()) {
            dirs.push(PathBuf::from(part));
        }
    }
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            dirs.push(PathBuf::from(xdg).join("gefach/dockapps"));
        }
    } else if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            dirs.push(PathBuf::from(home).join(".local/share/gefach/dockapps"));
        }
    }
    let xdg_data_dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for part in xdg_data_dirs.split(':').filter(|s| !s.is_empty()) {
        dirs.push(PathBuf::from(part).join("gefach/dockapps"));
    }
    for sys in [
        "/usr/lib/gefach/dockapps",
        "/usr/local/lib/gefach/dockapps",
        "/usr/lib/x86_64-linux-gnu/gefach/dockapps",
        "/usr/lib/aarch64-linux-gnu/gefach/dockapps",
    ] {
        dirs.push(PathBuf::from(sys));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            dirs.push(exe_dir.to_path_buf());
            dirs.push(exe_dir.join("../lib/gefach/dockapps"));
            if let Some(parent) = exe_dir.parent() {
                dirs.push(parent.to_path_buf());
            }
        }
    }

    for dir in dirs {
        for fname in &filenames {
            let candidate = dir.join(fname);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

struct HostContext {
    instance_id: u64,
    task_tx: Mutex<Option<mpsc::Sender<WorkerTask>>>,
    dirty: Arc<AtomicBool>,
    font: RwLock<FontRenderer>,
    icon_theme: RwLock<Option<String>>,
    icons: Mutex<AppIconCache>,
}

extern "C" fn host_submit_task(
    host_ctx: *mut c_void,
    task_id: u64,
    task_data: *mut c_void,
    run: WorkerTaskFn,
    drop_data: WorkerDropFn,
) -> bool {
    if host_ctx.is_null() {
        if !task_data.is_null() {
            drop_data(task_data);
        }
        return false;
    }
    let ctx = unsafe { &*(host_ctx as *const HostContext) };
    let Ok(guard) = ctx.task_tx.lock() else {
        if !task_data.is_null() {
            drop_data(task_data);
        }
        return false;
    };
    let Some(tx) = guard.as_ref() else {
        if !task_data.is_null() {
            drop_data(task_data);
        }
        return false;
    };
    let task = WorkerTask {
        instance_id: ctx.instance_id,
        task_id,
        task_data,
        run,
        drop_data,
    };
    tx.send(task).is_ok()
}

#[allow(clippy::too_many_arguments)]
extern "C" fn host_draw_text(
    host_ctx: *mut c_void,
    rgba_buf: *mut u8,
    buf_w: u32,
    buf_h: u32,
    text_ptr: *const u8,
    text_len: usize,
    x: f32,
    y: f32,
    max_w: f32,
    height: f32,
    px_size: f32,
    color: DockappRgba,
    justify: u32,
) {
    if host_ctx.is_null()
        || rgba_buf.is_null()
        || buf_w == 0
        || buf_h == 0
        || text_ptr.is_null()
        || text_len == 0
    {
        return;
    }
    let byte_len = match (buf_w as usize).checked_mul(buf_h as usize).and_then(|n| n.checked_mul(4))
    {
        Some(n) if n <= 16 * 1024 * 1024 => n,
        _ => return,
    };
    let text = unsafe { ptr_to_str(text_ptr, text_len) };
    if text.is_empty() {
        return;
    }
    let ctx = unsafe { &*(host_ctx as *const HostContext) };
    let Ok(font) = ctx.font.read() else {
        return;
    };
    let slice = unsafe { std::slice::from_raw_parts_mut(rgba_buf, byte_len) };
    let Some(mut pm) =
        Pixmap::from_vec(slice.to_vec(), tiny_skia::IntSize::from_wh(buf_w, buf_h).unwrap())
    else {
        return;
    };
    let just = match justify {
        gefach_dockapp_abi::DOCKAPP_JUSTIFY_LEFT => Justification::Left,
        gefach_dockapp_abi::DOCKAPP_JUSTIFY_RIGHT => Justification::Right,
        _ => Justification::Center,
    };
    font.draw_text(
        &mut pm,
        text,
        x,
        y,
        max_w,
        height,
        px_size.clamp(6.0, 128.0),
        Rgba::new(color.r, color.g, color.b, color.a),
        just,
    );
    slice.copy_from_slice(pm.data());
}

extern "C" fn host_lookup_icon(
    host_ctx: *mut c_void,
    name_ptr: *const u8,
    name_len: usize,
    size: u32,
    out_rgba: *mut u8,
) -> bool {
    if host_ctx.is_null()
        || name_ptr.is_null()
        || name_len == 0
        || out_rgba.is_null()
        || size == 0
        || size > 256
    {
        return false;
    }
    let name = unsafe { ptr_to_str(name_ptr, name_len) };
    if name.is_empty() {
        return false;
    }
    let ctx = unsafe { &*(host_ctx as *const HostContext) };
    let theme = ctx.icon_theme.read().ok().and_then(|g| g.clone());
    let Ok(mut cache) = ctx.icons.lock() else {
        return false;
    };
    let Some(pix) = cache.icon_for_names(theme.as_deref(), &[name.to_string()], size) else {
        return false;
    };
    let need = (size as usize) * (size as usize) * 4;
    if pix.data().len() != need {
        return false;
    }
    let dst = unsafe { std::slice::from_raw_parts_mut(out_rgba, need) };
    dst.copy_from_slice(pix.data());
    true
}

extern "C" fn host_request_redraw(host_ctx: *mut c_void) {
    if host_ctx.is_null() {
        return;
    }
    let ctx = unsafe { &*(host_ctx as *const HostContext) };
    ctx.dirty.store(true, Ordering::Release);
}

pub fn to_abi_rgba(c: Rgba) -> DockappRgba {
    DockappRgba::new(c.r, c.g, c.b, c.a)
}

pub fn build_dockapp_style(theme: &Theme, default_font_size: f32, tile_size: i32) -> DockappStyle {
    DockappStyle {
        bg_color: to_abi_rgba(theme.dockapp.bg_color),
        font_color: to_abi_rgba(theme.dockapp.font_color),
        border_color: to_abi_rgba(theme.dockapp.border.primary_color()),
        font_size: theme.dockapp.font_size.unwrap_or(default_font_size).clamp(6.0, 128.0),
        tile_size: tile_size.max(1) as u32,
    }
}

pub struct DockappInstance {
    pub id: u64,
    pub name: String,
    lib: LoadedLibrary,
    instance_ptr: *mut c_void,
    host_ctx: *mut HostContext,
    dirty: Arc<AtomicBool>,
    pub cached_buffer: Option<PixelBuffer>,
    pub last_tick: Instant,
    inner_scratch: Vec<u8>,
}

impl DockappInstance {
    pub fn load(
        id: u64,
        name: &str,
        params: &[(String, String)],
        task_tx: mpsc::Sender<WorkerTask>,
        theme: &Theme,
        font: &FontRenderer,
        icon_theme: Option<&str>,
        default_font_size: f32,
        tile_size: i32,
    ) -> Option<Self> {
        let path = find_dockapp_library(name)?;
        let lib = LoadedLibrary::open(&path)?;
        let dirty = Arc::new(AtomicBool::new(true));
        let host_ctx = Box::into_raw(Box::new(HostContext {
            instance_id: id,
            task_tx: Mutex::new(Some(task_tx)),
            dirty: dirty.clone(),
            font: RwLock::new(font.clone()),
            icon_theme: RwLock::new(icon_theme.map(str::to_string)),
            icons: Mutex::new(AppIconCache::default()),
        }));
        let api = HostApi {
            host_ctx: host_ctx.cast(),
            submit_task: host_submit_task,
            draw_text: host_draw_text,
            lookup_icon: host_lookup_icon,
            request_redraw: host_request_redraw,
        };
        let abi_params: Vec<DockappParam> = params
            .iter()
            .map(|(k, v)| DockappParam {
                key_ptr: k.as_ptr(),
                key_len: k.len(),
                val_ptr: v.as_ptr(),
                val_len: v.len(),
            })
            .collect();
        let style = build_dockapp_style(theme, default_font_size, tile_size);
        let instance_ptr = (lib.descriptor.create)(
            api,
            style,
            if abi_params.is_empty() {
                std::ptr::null()
            } else {
                abi_params.as_ptr()
            },
            abi_params.len(),
        );
        if instance_ptr.is_null() {
            warn!("Dockapp '{}' create() returned null", name);
            unsafe {
                drop(Box::from_raw(host_ctx));
            }
            return None;
        }
        let mut inst = Self {
            id,
            name: name.to_string(),
            lib,
            instance_ptr,
            host_ctx,
            dirty,
            cached_buffer: None,
            last_tick: Instant::now(),
            inner_scratch: Vec::new(),
        };
        inst.render_tile(theme, tile_size);
        Some(inst)
    }

    pub fn update_style(
        &mut self,
        theme: &Theme,
        font: &FontRenderer,
        icon_theme: Option<&str>,
        default_font_size: f32,
        tile_size: i32,
    ) {
        let ctx = unsafe { &*self.host_ctx };
        if let Ok(mut g) = ctx.font.write() {
            *g = font.clone();
        }
        if let Ok(mut g) = ctx.icon_theme.write() {
            *g = icon_theme.map(str::to_string);
        }
        let style = build_dockapp_style(theme, default_font_size, tile_size);
        (self.lib.descriptor.update_style)(self.instance_ptr, style);
        self.dirty.store(true, Ordering::Release);
    }

    pub fn tick_interval(&self) -> Option<Duration> {
        let ms = self.lib.descriptor.tick_interval_ms;
        (ms > 0).then(|| Duration::from_millis(u64::from(ms)))
    }

    pub fn tick(&mut self, now: Instant, now_ms: u64) -> bool {
        let Some(interval) = self.tick_interval() else {
            return false;
        };
        if now.saturating_duration_since(self.last_tick) < interval {
            return false;
        }
        self.last_tick = now;
        let changed = (self.lib.descriptor.tick)(self.instance_ptr, now_ms);
        if changed {
            self.dirty.store(true, Ordering::Release);
        }
        changed
    }

    pub fn on_task_result(&mut self, task_id: u64, data: &[u8]) -> bool {
        let ptr = if data.is_empty() {
            std::ptr::null()
        } else {
            data.as_ptr()
        };
        let changed =
            (self.lib.descriptor.on_task_result)(self.instance_ptr, task_id, ptr, data.len());
        if changed {
            self.dirty.store(true, Ordering::Release);
        }
        changed
    }

    pub fn on_pointer(&mut self, event: DockappPointerEvent) -> bool {
        let changed = (self.lib.descriptor.on_pointer)(self.instance_ptr, event);
        if changed {
            self.dirty.store(true, Ordering::Release);
        }
        changed
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Acquire) || self.cached_buffer.is_none()
    }

    pub fn render_tile(&mut self, theme: &Theme, tile_size: i32) {
        let ts = tile_size.max(1);
        let Some(mut pixmap) = Pixmap::new(ts as u32, ts as u32) else {
            return;
        };
        let max_bw = (ts - 2).max(0) / 2;
        let bw = theme.dockapp.border_width.clamp(0, max_bw);
        if bw > 0 {
            paint_border_region(&mut pixmap, &theme.dockapp.border, ts, ts, bw, 0, 0, 0.0, false);
        }
        let inner = (ts - bw * 2).max(1);
        let need = (inner as usize) * (inner as usize) * 4;
        if self.inner_scratch.len() != need {
            self.inner_scratch.resize(need, 0);
        } else {
            self.inner_scratch.fill(0);
        }
        (self.lib.descriptor.render)(
            self.instance_ptr,
            self.inner_scratch.as_mut_ptr(),
            inner as u32,
            inner as u32,
        );
        let dst = pixmap.pixels_mut();
        for y in 0..inner {
            let py = (bw + y) as usize;
            let src_row = (y as usize) * (inner as usize) * 4;
            for x in 0..inner {
                let px = (bw + x) as usize;
                let si = src_row + (x as usize) * 4;
                dst[py * ts as usize + px] = PremultipliedColorU8::from_rgba(
                    self.inner_scratch[si],
                    self.inner_scratch[si + 1],
                    self.inner_scratch[si + 2],
                    self.inner_scratch[si + 3],
                )
                .unwrap_or(PremultipliedColorU8::TRANSPARENT);
            }
        }
        self.cached_buffer = Some(PixelBuffer::from_pixmap(pixmap));
        self.dirty.store(false, Ordering::Release);
    }

    pub fn set_pzdc_mode(&mut self, active: bool, texture: Option<(&[u8], u32, u32)>) {
        match texture {
            Some((pixels, width, height))
                if active && !pixels.is_empty() && width > 0 && height > 0 =>
            {
                (self.lib.descriptor.set_pzdc_mode)(
                    self.instance_ptr,
                    true,
                    pixels.as_ptr(),
                    width,
                    height,
                    width.saturating_mul(4),
                );
            }
            _ => {
                (self.lib.descriptor.set_pzdc_mode)(
                    self.instance_ptr,
                    active,
                    std::ptr::null(),
                    0,
                    0,
                    0,
                );
            }
        }
    }

    pub fn shutdown_instance(&mut self) {
        if !self.host_ctx.is_null() {
            let ctx = unsafe { &*self.host_ctx };
            if let Ok(mut guard) = ctx.task_tx.lock() {
                let _ = guard.take();
            }
        }
        if !self.instance_ptr.is_null() {
            (self.lib.descriptor.destroy)(self.instance_ptr);
            self.instance_ptr = std::ptr::null_mut();
        }
    }
}

impl Drop for DockappInstance {
    fn drop(&mut self) {
        self.shutdown_instance();
        if !self.host_ctx.is_null() {
            unsafe {
                drop(Box::from_raw(self.host_ctx));
            }
            self.host_ctx = std::ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    extern "C" fn task_without_output(
        _data: *mut c_void,
        _out_ctx: *mut c_void,
        _emit: gefach_dockapp_abi::TaskOutputFn,
    ) {
    }

    extern "C" fn drop_nothing(_data: *mut c_void) {}

    #[test]
    fn task_without_output_still_delivers_empty_result() {
        let pool = DockappWorkerPool::new();
        let tx = pool.sender().expect("worker sender");
        tx.send(WorkerTask {
            instance_id: 7,
            task_id: 9,
            task_data: std::ptr::null_mut(),
            run: task_without_output,
            drop_data: drop_nothing,
        })
        .expect("queue task");
        let result = pool.result_rx.recv_timeout(Duration::from_secs(2)).expect("completion");
        assert_eq!(result.instance_id, 7);
        assert_eq!(result.task_id, 9);
        assert!(result.data.is_empty());
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::atomic::AtomicU32;

    pub static POINTER_KIND: AtomicU32 = AtomicU32::new(u32::MAX);
    pub static POINTER_SCROLL_BITS: AtomicU32 = AtomicU32::new(0);

    pub fn reset_pointer() {
        POINTER_KIND.store(u32::MAX, Ordering::SeqCst);
        POINTER_SCROLL_BITS.store(0, Ordering::SeqCst);
    }

    extern "C" fn fake_create(
        _host: HostApi,
        _style: DockappStyle,
        _params: *const DockappParam,
        _params_len: usize,
    ) -> *mut c_void {
        std::ptr::null_mut()
    }
    extern "C" fn fake_destroy(_instance: *mut c_void) {}
    extern "C" fn fake_update_style(_instance: *mut c_void, _style: DockappStyle) {}
    extern "C" fn fake_tick(_instance: *mut c_void, _now_ms: u64) -> bool {
        false
    }
    extern "C" fn fake_on_task_result(
        _instance: *mut c_void,
        _task_id: u64,
        _data_ptr: *const u8,
        _data_len: usize,
    ) -> bool {
        false
    }
    extern "C" fn fake_on_pointer(_instance: *mut c_void, ev: DockappPointerEvent) -> bool {
        POINTER_KIND.store(ev.kind, Ordering::SeqCst);
        POINTER_SCROLL_BITS.store(ev.scroll_y.to_bits(), Ordering::SeqCst);
        false
    }
    extern "C" fn fake_render(
        _instance: *mut c_void,
        _out_rgba: *mut u8,
        _width: u32,
        _height: u32,
    ) {
    }
    extern "C" fn fake_set_pzdc_mode(
        _instance: *mut c_void,
        _active: bool,
        _texture_ptr: *const u8,
        _texture_width: u32,
        _texture_height: u32,
        _texture_stride: u32,
    ) {
    }

    static FAKE_DESCRIPTOR: DockappDescriptor = DockappDescriptor {
        abi_version: GEFACH_DOCKAPP_ABI_VERSION,
        name_ptr: std::ptr::null(),
        name_len: 0,
        version_ptr: std::ptr::null(),
        version_len: 0,
        tick_interval_ms: 0,
        create: fake_create,
        destroy: fake_destroy,
        update_style: fake_update_style,
        tick: fake_tick,
        on_task_result: fake_on_task_result,
        on_pointer: fake_on_pointer,
        render: fake_render,
        set_pzdc_mode: fake_set_pzdc_mode,
    };

    pub fn test_instance(id: u64, name: &str) -> DockappInstance {
        DockappInstance {
            id,
            name: name.to_string(),
            lib: LoadedLibrary {
                handle: std::ptr::null_mut(),
                descriptor: &FAKE_DESCRIPTOR,
                path: PathBuf::new(),
            },
            instance_ptr: std::ptr::null_mut(),
            host_ctx: std::ptr::null_mut(),
            dirty: Arc::new(AtomicBool::new(false)),
            cached_buffer: None,
            last_tick: Instant::now(),
            inner_scratch: Vec::new(),
        }
    }
}
