// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//! End-to-end integration tests for textured/per-side borders and Window Maker-style dockapps.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gefach::config::rcxml::RcXml;
use gefach::dockapps::{
    DockAnchor, DockBehavior, DockEdge, DockPosition, dock_rect_for, reserve_dock_usable_area,
};
use gefach::ipc::{LayoutCommand, LayoutIpcServer, LayoutSnapshot};
use gefach::output::{OutputModeInfo, OutputState};
use gefach::render::collect_output_render_items;
use gefach::state::GefachState;
use gefach::theme::Theme;
use gefach::theme::border::{BorderStyle, BorderTexture};
use gefach::theme::color::Rgba;
use gefach::theme::font::FontRenderer;
use gefach::types::{Point, Rectangle, Size, Subpixel, Transform};
use gefach::view::View;
use gefach::view::snap::{EdgeResistance, apply_screen_edge_resistance_per_edge};
use gefach::view::ssd::{SsdMetrics, render_ssd};
use gefach::wayland::xdg_shell::ToplevelHandle;
use wayland_server::Display;

fn find_dockapp_dir() -> PathBuf {
    let exe = std::env::current_exe().expect("current_exe");
    // Normal cargo puts the test in target/<profile>/deps/; llvm-cov uses
    // target/llvm-cov-target/<profile>/build/<crate>/<hash>/out/. Walk up to
    // the profile directory that holds the built dockapp cdylibs.
    let fallback = exe.parent().unwrap().parent().unwrap().to_path_buf();
    let mut dir = exe.parent().map(PathBuf::from);
    while let Some(candidate) = dir {
        let name = candidate.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !matches!(name, "deps" | "out" | "build")
            && candidate.join("libgefach_dockapp_gfclock.so").is_file()
        {
            return candidate;
        }
        dir = candidate.parent().map(PathBuf::from);
    }
    fallback
}

fn skip_or_fail_missing_dockapp(message: String) {
    if std::env::var_os("GEFACH_REQUIRE_DOCKAPPS").is_some() {
        panic!("{message}");
    }
    eprintln!("{message}");
}

fn make_state_with_config(xml: &str) -> (Display<GefachState>, GefachState, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let rc_path = tmp.path().join("rc.xml");
    std::fs::write(&rc_path, xml).unwrap();

    let display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "test-dockapps".to_string(),
        Some(rc_path),
        Some(tmp.path().to_path_buf()),
        false,
    );
    let mode = OutputModeInfo {
        width: 1280,
        height: 720,
        refresh_mhz: 60_000,
        preferred: true,
    };
    let out = OutputState::new(
        &dh,
        "HEADLESS-1".to_string(),
        "Test Output".to_string(),
        (320, 180),
        Subpixel::Unknown,
        vec![mode],
        mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    );
    state.outputs.push(out);
    state.refresh_outputs_and_notify();
    (display, state, tmp)
}

fn add_window(state: &mut GefachState, x: i32, y: i32, w: i32, h: i32) -> u64 {
    let tl = ToplevelHandle::default();
    tl.inner.lock().unwrap().geometry = Some(Rectangle::new(Point::new(0, 0), Size::new(w, h)));
    let id = state.next_view_id;
    state.next_view_id += 1;
    let mut v = View::new(id, tl, 0, true);
    v.location = Point::new(x, y);
    v.placed = true;
    state.views.push(v);
    id
}

#[test]
fn rcxml_parses_border_overwrites_and_dockapps() {
    let xml = r##"
    <gefach_config>
      <theme>
        <name>default</name>
        <overwrite>
          <item name="window.active.border" type="sidecolor" color-up="#ff0000" color-dowm="#00ff00" color-left="#0000ff" color-right="yellow" />
          <item name="window.inactive.border" type="texture" color="#ff00ff" texture="/tmp/unused.png" />
          <item name="dockapp.bg.color">#102030</item>
          <item name="dockapp.font.color">#f0f0f0</item>
          <item name="dockapp.font.size">9</item>
          <item name="dockapp.border.width">2</item>
        </overwrite>
        <font place="DockApp"><name>DejaVu Sans</name><size>10</size></font>
      </theme>
      <dockapps enabled="yes" size="64" position="left-quarter" resistance="12" gap="4">
        <dockapp name="gfclock" format="12h" />
        <dockapp name="gfsystemtray" />
        <dockapp name="gfinfo" interface="lo" />
        <dockapp name="gfeyes" />
        <dockapp name="gfsreensaver" style="donut" />
        <dockapp name="gfmix" step="10" />
      </dockapps>
    </gefach_config>
    "##;
    let mut rc = RcXml::default();
    rc.merge_xml(xml).unwrap();

    assert_eq!(rc.theme_border_overwrites.len(), 2);
    assert_eq!(rc.theme_border_overwrites[0].color_down.as_deref(), Some("#00ff00"));
    assert_eq!(rc.theme_border_overwrites[1].kind.as_deref(), Some("texture"));
    // color must be ignored for type="texture"
    assert_eq!(rc.theme_border_overwrites[1].color, None);
    assert_eq!(rc.font_dockapp.as_ref().map(|f| f.family.as_str()), Some("DejaVu Sans"));

    assert!(rc.dockapps.enabled);
    assert_eq!(rc.dockapps.size, 64);
    assert_eq!(
        rc.dockapps.position,
        DockPosition {
            edge: DockEdge::Left,
            anchor: DockAnchor::Quarter,
        }
    );
    assert_eq!(rc.dockapps.resistance, 12);
    assert_eq!(rc.dockapps.gap, 4);
    assert_eq!(rc.dockapps.behavior, gefach::dockapps::DockBehavior::Reserve);
    assert_eq!(rc.dockapps.items.len(), 6);
    assert_eq!(rc.dockapps.items[4].name, "gfscreensaver");
    assert_eq!(rc.dockapps.items[4].params, vec![("style".to_string(), "donut".to_string())]);

    let mut theme = Theme::default();
    theme.apply_overwrite(&rc.theme_overwrite);
    theme.apply_border_overwrites(&rc.theme_border_overwrites[..1], None);
    assert!(matches!(theme.active.border, BorderStyle::SideColor { .. }));
    assert_eq!(theme.dockapp.bg_color, Rgba::rgb(0x10, 0x20, 0x30));
    assert_eq!(theme.dockapp.font_color, Rgba::rgb(0xf0, 0xf0, 0xf0));
    assert_eq!(theme.dockapp.font_size, Some(9.0));
    assert_eq!(theme.dockapp.border_width, 2);
}

#[test]
fn rcxml_parses_dockapps_behavior() {
    let mut rc = RcXml::default();
    rc.merge_xml(
        r#"<gefach_config><dockapps behavior="below"><dockapp name="gfclock"/></dockapps></gefach_config>"#,
    )
    .unwrap();
    assert_eq!(rc.dockapps.behavior, DockBehavior::Below);
    assert!(!rc.dockapps.behavior.reserves());

    rc.merge_xml(
        r#"<gefach_config><dockapps><behavior>above</behavior><dockapp name="gfeyes"/></dockapps></gefach_config>"#,
    )
    .unwrap();
    assert_eq!(rc.dockapps.behavior, DockBehavior::Above);
    assert!(rc.dockapps.behavior.draws_above());
    assert!(!rc.dockapps.behavior.reserves());
}

#[test]
fn all_seven_dockapp_modules_load_render_run_mpsc_drag_and_shift_windows() {
    let dock_dir = find_dockapp_dir();
    let all_present =
        ["gfclock", "gfsystemtray", "gfinfo", "gfeyes", "gfscreensaver", "gfmix", "gflayout"]
            .iter()
            .all(|n| dock_dir.join(format!("libgefach_dockapp_{n}.so")).is_file());
    if !all_present {
        skip_or_fail_missing_dockapp(format!(
            "Skipping dynamic dlopen test because dockapp .so files are not built yet in {}",
            dock_dir.display()
        ));
        return;
    }

    unsafe {
        std::env::set_var("GEFACH_DOCKAPP_DIR", &dock_dir);
    }

    let xml = r#"
    <gefach_config>
      <resistance>
        <screenEdgeStrength>20</screenEdgeStrength>
      </resistance>
      <dockapps enabled="yes" size="64" position="right-center" resistance="16" gap="2">
        <dockapp name="gfclock" format="24h" />
        <dockapp name="gfsystemtray" backend="dummy" />
        <dockapp name="gfinfo" interface="lo" />
        <dockapp name="gfeyes" />
        <dockapp name="gfscreensaver" style="gears" />
        <dockapp name="gfmix" backend="dummy" step="5" />
        <dockapp name="gflayout" />
      </dockapps>
    </gefach_config>
    "#;
    let (_display, mut state, _tmp) = make_state_with_config(xml);
    assert_eq!(state.dockapps.len(), 7, "all 7 dockapp modules should dlopen cleanly");
    assert!(state.dockapps.is_visible());

    // Output usable area reserves 64 (dock) + 16 (resistance) = 80 px on the right.
    let expected_right = reserve_dock_usable_area(
        Rectangle::new(Point::new(0, 0), Size::new(1280, 720)),
        DockEdge::Right,
        64,
        16,
    );
    assert_eq!(state.outputs[0].usable_area, expected_right);

    // Every tile produced non-empty rendered pixels.
    for (buf, rect) in state.dockapps.tile_buffers() {
        assert_eq!(rect.size, Size::new(64, 64));
        assert!(buf.bytes.lock().iter().any(|&b| b != 0));
    }

    // Scene includes all 7 dockapp tiles.
    let items = collect_output_render_items(&mut state, "HEADLESS-1", false);
    let pixel_items = items
        .iter()
        .filter(|i| matches!(i, gefach::render::RenderItem::Pixel { size, .. } if *size == Size::new(64, 64)))
        .count();
    assert_eq!(pixel_items, 7);

    // Pointer move notifies gfeyes and click/scroll interact with modules cleanly.
    assert!(state.dockapps.on_pointer_move_global(Point::new(100.0, 100.0), &state.theme));
    let screensaver_tile = 4;
    assert!(state.dockapps.on_pointer_click(
        screensaver_tile,
        Point::new(20.0, 20.0),
        Point::new(1236.0, 300.0),
        gefach_dockapp_abi::DOCKAPP_BUTTON_LEFT,
        &state.theme,
    ));
    let mix_tile = 5;
    assert!(state.dockapps.on_pointer_scroll(
        mix_tile,
        Point::new(20.0, 20.0),
        Point::new(1236.0, 400.0),
        -15.0,
        &state.theme,
    ));

    // Allow mpsc worker threads to deliver initial/triggered task results and tick cleanly.
    std::thread::sleep(Duration::from_millis(80));
    let _ = state.dockapps.tick(Instant::now() + Duration::from_secs(2), &state.theme);

    // Place a floating window touching the left edge, and one resting on the
    // right usable edge (the old dock inset). Drag the dock to left-quarter.
    let vid = add_window(&mut state, 10, 120, 300, 200);
    let vid_right = add_window(&mut state, 0, 80, 300, 180);
    // Sits on `vid` but is inset from every usable edge, the way Firefox sits on Kate.
    let vid_stack = add_window(&mut state, 120, 180, 80, 60);
    let stack_before = state
        .views
        .iter()
        .find(|v| v.id == vid_stack)
        .unwrap()
        .frame_geometry(&state.theme, &state.rc)
        .loc
        .x;
    {
        let v = state.views.iter_mut().find(|v| v.id == vid_right).unwrap();
        let outer = v.outer_geometry(&state.theme, &state.rc);
        let usable_right = state.outputs[0].usable_area.loc.x + state.outputs[0].usable_area.size.w;
        v.location.x += usable_right - (outer.loc.x + outer.size.w);
    }
    state.start_dock_drag(Point::new(1248.0, 360.0));
    state.update_dock_drag(Point::new(8.0, 180.0));
    let expected_snap = dock_rect_for(
        Rectangle::new(Point::new(0, 0), Size::new(1280, 720)),
        DockPosition {
            edge: DockEdge::Left,
            anchor: DockAnchor::Quarter,
        },
        7,
        64,
        2,
    );
    assert_eq!(state.snap_preview.map(|p| p.target), Some(expected_snap));
    state.finish_dock_drag();
    assert!(state.snap_preview.is_none());
    assert_eq!(state.dockapps.panels[0].position.edge, DockEdge::Left);
    assert_eq!(state.dockapps.panels[0].position.anchor, DockAnchor::Quarter);

    // Floating window must have been shifted rightward past dock (64) + resistance (16) = 80 px.
    let v = state.views.iter().find(|v| v.id == vid).unwrap();
    let outer = v.outer_geometry(&state.theme, &state.rc);
    assert!(
        outer.loc.x >= 80,
        "expected window outer.x >= 80 after dock moved left, got {}",
        outer.loc.x
    );
    let v_right = state.views.iter().find(|v| v.id == vid_right).unwrap();
    let outer_right = v_right.outer_geometry(&state.theme, &state.rc);
    let screen_right =
        state.outputs[0].logical_geometry().loc.x + state.outputs[0].logical_geometry().size.w;
    assert_eq!(
        outer_right.loc.x + outer_right.size.w,
        screen_right,
        "window resting on the old right inset should follow the released edge"
    );
    let stack_after = state
        .views
        .iter()
        .find(|v| v.id == vid_stack)
        .unwrap()
        .frame_geometry(&state.theme, &state.rc)
        .loc
        .x;
    assert!(
        stack_after > stack_before,
        "window stacked on a shifted window should follow it, {stack_before} -> {stack_after}"
    );

    // Clean teardown joins worker threads before dlclose.
    state.dockapps.clear();
    assert!(state.dockapps.is_empty());
}

#[test]
fn ssd_renders_sidecolor_and_texture_borders_and_window_drag_uses_additive_dock_resistance() {
    let rc = RcXml::default();
    let font = FontRenderer::load(None);
    let mut theme = Theme::default();
    theme.border_width = 4;
    theme.titlebar_height = 24;
    let metrics = SsdMetrics::compute(true, true, &theme, &rc);
    let client = Size::new(200, 120);

    // Solid color border emits no side border pixel buffers (rendered as solid quads).
    theme.active.border = BorderStyle::Color(Rgba::rgb(0x40, 0x50, 0x60));
    let solid_ssd =
        render_ssd(client, "Solid", true, false, false, None, metrics, &theme, &rc, &font);
    assert!(solid_ssd.side_borders.is_empty());

    // Per-side color border emits 3 side border pixel buffers (left, right, bottom).
    theme.active.border = BorderStyle::SideColor {
        up: Rgba::rgb(0xff, 0x00, 0x00),
        down: Rgba::rgb(0x00, 0xff, 0x00),
        left: Rgba::rgb(0x00, 0x00, 0xff),
        right: Rgba::rgb(0xff, 0xff, 0x00),
    };
    let side_ssd =
        render_ssd(client, "Sides", true, false, false, None, metrics, &theme, &rc, &font);
    assert_eq!(side_ssd.side_borders.len(), 3);
    for (buf, _, _) in &side_ssd.side_borders {
        assert!(buf.bytes.lock().iter().any(|&b| b != 0));
    }

    // Textured border also emits 3 non-empty side border pixel buffers.
    let mut tex_px = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16u8 {
        for x in 0..16u8 {
            tex_px.extend_from_slice(&[x * 16, y * 16, 0xaa, 0xff]);
        }
    }
    let tex = Arc::new(BorderTexture::from_rgba(16, 16, tex_px).expect("valid texture"));
    theme.active.border = BorderStyle::Texture {
        texture: tex,
        fallback: Rgba::rgb(0x22, 0x22, 0x22),
    };
    let tex_ssd = render_ssd(client, "Tex", true, false, false, None, metrics, &theme, &rc, &font);
    assert_eq!(tex_ssd.side_borders.len(), 3);
    for (buf, _, _) in &tex_ssd.side_borders {
        assert!(buf.bytes.lock().iter().any(|&b| b != 0));
    }

    // Additive window edge resistance: screenEdgeStrength (20) + dock resistance (16) = 36 on Right.
    let usable = reserve_dock_usable_area(
        Rectangle::new(Point::new(0, 0), Size::new(1280, 720)),
        DockEdge::Right,
        64,
        16,
    );
    assert_eq!(usable.size.w, 1200);
    let base_only = EdgeResistance::uniform(20);
    let mut combined = base_only;
    combined.right += 16;

    // 25 px overshoot past right edge (1200): resisted by combined (36), breaks through base (20).
    let proposed_25 = Rectangle::new(Point::new(925, 100), Size::new(300, 200));
    let res_base_25 = apply_screen_edge_resistance_per_edge(proposed_25, usable, base_only);
    let res_comb_25 = apply_screen_edge_resistance_per_edge(proposed_25, usable, combined);
    assert_eq!(res_base_25.x, 925);
    assert_eq!(res_comb_25.x, 900);

    // 40 px overshoot past right edge (1200): breaks through combined (36).
    let proposed_40 = Rectangle::new(Point::new(940, 100), Size::new(300, 200));
    let res_comb_40 = apply_screen_edge_resistance_per_edge(proposed_40, usable, combined);
    assert_eq!(res_comb_40.x, 940);
}

#[test]
fn rcxml_parses_multi_dock_panels_and_fullscreen_behaviors() {
    let xml = r#"
    <gefach_config>
      <dockapps enabled="yes" size="64" resistance="8" gap="2">
        <dock position="right-center" behavior="reserve-below-fullscreen">
          <dockapp name="gfclock" />
        </dock>
        <dock position="left-center" size="48" behavior="reserve-below-focused-fullscreen">
          <dockapp name="gfinfo" mode="sandwich" />
        </dock>
      </dockapps>
    </gefach_config>
    "#;
    let mut rc = RcXml::default();
    rc.merge_xml(xml).unwrap();
    let docks = rc.dockapps.resolved_docks();
    assert_eq!(docks.len(), 2);
    assert_eq!(docks[0].size, 64);
    assert_eq!(docks[0].resistance, 8);
    assert_eq!(docks[0].gap, 2);
    assert_eq!(
        docks[0].position,
        DockPosition {
            edge: DockEdge::Right,
            anchor: DockAnchor::Center,
        }
    );
    assert_eq!(docks[0].behavior, DockBehavior::ReserveBelowFullscreen);
    assert_eq!(docks[1].size, 48);
    assert_eq!(docks[1].resistance, 8);
    assert_eq!(
        docks[1].position,
        DockPosition {
            edge: DockEdge::Left,
            anchor: DockAnchor::Center,
        }
    );
    assert_eq!(docks[1].behavior, DockBehavior::ReserveBelowFocusedFullscreen);
    assert_eq!(docks[1].items[0].name, "gfinfo");
}

#[test]
fn fullscreen_reserve_behaviors_overlap_rejection_nearest_snap_and_gfinfo_sandwich() {
    let dock_dir = find_dockapp_dir();
    let all_present = ["gfclock", "gfinfo", "gfeyes"]
        .iter()
        .all(|n| dock_dir.join(format!("libgefach_dockapp_{n}.so")).is_file());
    if !all_present {
        skip_or_fail_missing_dockapp(format!(
            "Skipping dynamic dlopen test because dockapp .so files are not built yet in {}",
            dock_dir.display()
        ));
        return;
    }
    unsafe {
        std::env::set_var("GEFACH_DOCKAPP_DIR", &dock_dir);
    }

    // 1. Two docks at the same position: 1st is visible, 2nd is hidden due to overlap.
    let overlap_xml = r#"
    <gefach_config>
      <dockapps enabled="yes" size="64">
        <dock position="right-center" behavior="reserve-below-fullscreen">
          <dockapp name="gfclock" />
        </dock>
        <dock position="right-center">
          <dockapp name="gfeyes" />
        </dock>
      </dockapps>
    </gefach_config>
    "#;
    let (_display, mut state, _tmp) = make_state_with_config(overlap_xml);
    assert_eq!(state.dockapps.panels.len(), 2);
    assert!(state.dockapps.panels[0].is_visible());
    assert!(!state.dockapps.panels[1].is_visible());
    assert!(state.dockapps.panels[1].config_conflict);
    let items = collect_output_render_items(&mut state, "HEADLESS-1", false);
    let pixel_items = items
        .iter()
        .filter(|i| matches!(i, gefach::render::RenderItem::Pixel { size, .. } if *size == Size::new(64, 64)))
        .count();
    assert_eq!(pixel_items, 1, "only non-overlapping first dock should render");

    // 2. Two docks at different positions + fullscreen visibility behaviors + second monitor.
    let multi_xml = r#"
    <gefach_config>
      <dockapps enabled="yes" size="64" resistance="8">
        <dock position="right-center" behavior="reserve-below-fullscreen">
          <dockapp name="gfclock" />
        </dock>
        <dock position="left-center" behavior="reserve-below-focused-fullscreen">
          <dockapp name="gfinfo" metric="cpu-load,ram-load,gpu-temp" />
        </dock>
      </dockapps>
    </gefach_config>
    "#;
    let (display, mut state, _tmp) = make_state_with_config(multi_xml);
    let mode = OutputModeInfo {
        width: 1280,
        height: 720,
        refresh_mhz: 60_000,
        preferred: true,
    };
    let out2 = OutputState::new(
        &display.handle(),
        "HEADLESS-2".to_string(),
        "Second Output".to_string(),
        (320, 180),
        Subpixel::Unknown,
        vec![mode],
        mode,
        Point::new(1280, 0),
        Transform::Normal,
        1.0,
        false,
    );
    state.outputs.push(out2);
    state.refresh_outputs_and_notify();

    assert!(state.dockapps.panels[0].is_visible());
    assert!(state.dockapps.panels[1].is_visible());
    // Both reserve 64 + 8 = 72 px on HEADLESS-1.
    assert_eq!(
        state.outputs[0].usable_area,
        Rectangle::new(Point::new(72, 0), Size::new(1136, 720))
    );
    assert!(state.dock_draws_above(0));
    assert!(state.dock_draws_above(1));

    // Add a fullscreen window on HEADLESS-1 and a normal window on HEADLESS-2.
    let fs_id = add_window(&mut state, 0, 0, 1280, 720);
    state.set_view_fullscreen(fs_id, true);
    let other_id = add_window(&mut state, 1400, 100, 400, 300);

    // Fullscreen focused on HEADLESS-1: both reserve docks drop below windows.
    state.focus_view(Some(fs_id));
    assert!(!state.dock_draws_above(0));
    assert!(!state.dock_draws_above(1));
    assert_eq!(
        state.outputs[0].usable_area,
        Rectangle::new(Point::new(72, 0), Size::new(1136, 720))
    );

    // Pointer click over dock 1 while focused fullscreen is covering it hits the window, not dock.
    let dock1_center = Point::new(
        state.dockapps.panels[1].dock_rect.loc.x as f64 + 16.0,
        state.dockapps.panels[1].dock_rect.loc.y as f64 + 16.0,
    );
    assert!(state.view_under(dock1_center).is_some());

    // Move focus to HEADLESS-2: dock 0 stays below fullscreen, dock 1 returns above!
    state.focus_view(Some(other_id));
    assert!(!state.dock_draws_above(0));
    assert!(state.dock_draws_above(1));

    // Confirm render list includes dock 1 (above) even when dock 0 is below.
    let items = collect_output_render_items(&mut state, "HEADLESS-1", false);
    let dock_pixels = items
        .iter()
        .filter(|i| matches!(i, gefach::render::RenderItem::Pixel { size, .. } if *size == Size::new(64, 64)))
        .count();
    assert!(dock_pixels >= 1);

    // 3. Dragging dock 0 onto dock 1's occupied left-center snaps to nearest free position instead.
    let left_center = DockPosition {
        edge: DockEdge::Left,
        anchor: DockAnchor::Center,
    };
    state.start_dock_drag_panel(0, Point::new(1248.0, 360.0));
    state.update_dock_drag(Point::new(8.0, 360.0));
    let drag = state.dock_drag.expect("drag active");
    assert!(drag.has_candidate);
    assert_ne!(drag.candidate_pos, left_center);
    let expected_snap = dock_rect_for(
        Rectangle::new(Point::new(0, 0), Size::new(1280, 720)),
        drag.candidate_pos,
        1,
        64,
        0,
    );
    assert_eq!(state.snap_preview.map(|p| p.target), Some(expected_snap));
    state.finish_dock_drag();
    assert_eq!(state.dockapps.panels[1].position, left_center);
    assert_ne!(state.dockapps.panels[0].position, left_center);
    assert!(state.dockapps.panels[0].is_visible());
    assert!(state.dockapps.panels[1].is_visible());

    // 4. gfinfo sandwich mode cycles metrics on RMB (next) and LMB (prev) via dlopen module.
    assert!(state.dockapps.on_pointer_click_panel(
        1,
        0,
        Point::new(20.0, 20.0),
        dock1_center,
        gefach_dockapp_abi::DOCKAPP_BUTTON_RIGHT,
        &state.theme,
    ));
    assert!(state.dockapps.on_pointer_click_panel(
        1,
        0,
        Point::new(20.0, 20.0),
        dock1_center,
        gefach_dockapp_abi::DOCKAPP_BUTTON_LEFT,
        &state.theme,
    ));

    state.dockapps.clear();
    assert!(state.dockapps.is_empty());
}

#[test]
fn gflayout_follows_layout_ipc_socket_and_clicks_cycle() {
    let dock_dir = find_dockapp_dir();
    if !dock_dir.join("libgefach_dockapp_gflayout.so").is_file() {
        skip_or_fail_missing_dockapp(format!(
            "Skipping gflayout IPC test because the module is not built yet in {}",
            dock_dir.display()
        ));
        return;
    }
    unsafe {
        std::env::set_var("GEFACH_DOCKAPP_DIR", &dock_dir);
    }

    let tmp = tempfile::tempdir().unwrap();
    let socket_path = tmp.path().join("layout.sock");
    let initial = LayoutSnapshot {
        index: 0,
        code: "us".to_string(),
        name: "English (US)".to_string(),
        short: "US".to_string(),
        layouts: vec!["us".to_string(), "ru".to_string()],
        capslock: false,
        numlock: false,
    };
    let (mut server, listener) = LayoutIpcServer::bind(socket_path.clone(), &initial).unwrap();
    let xml = format!(
        r#"<gefach_config><dockapps enabled="yes" size="64"><dockapp name="gflayout" socket="{}" /></dockapps></gefach_config>"#,
        socket_path.display()
    );
    let (_display, mut state, _tmp) = make_state_with_config(&xml);
    assert_eq!(state.dockapps.len(), 1, "gflayout should load");

    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(err) => panic!("accept failed: {err}"),
        }
    };
    let (client_id, _read_clone) = server.add_client(stream).expect("layout client");

    let mut now = Instant::now();
    now += Duration::from_secs(1);
    let _ = state.dockapps.tick(now, &state.theme);
    let us_pixels = state
        .dockapps
        .tile_buffers()
        .next()
        .map(|(buf, _)| buf.bytes.lock().to_vec())
        .expect("gflayout tile");
    assert!(us_pixels.iter().any(|&b| b != 0));

    // Left click asks the compositor for the next layout.
    assert!(state.dockapps.on_pointer_click(
        0,
        Point::new(20.0, 20.0),
        Point::new(1200.0, 300.0),
        gefach_dockapp_abi::DOCKAPP_BUTTON_LEFT,
        &state.theme,
    ));
    std::thread::sleep(Duration::from_millis(5));
    let (commands, closed) = server.read_client_commands(client_id);
    assert!(!closed);
    assert_eq!(commands, vec![LayoutCommand::Next]);

    let next = LayoutSnapshot {
        index: 1,
        code: "ru".to_string(),
        name: "Russian".to_string(),
        short: "RU".to_string(),
        layouts: vec!["us".to_string(), "ru".to_string()],
        capslock: false,
        numlock: false,
    };
    server.broadcast(&next);
    now += Duration::from_secs(1);
    let _ = state.dockapps.tick(now, &state.theme);
    let ru_pixels = state
        .dockapps
        .tile_buffers()
        .next()
        .map(|(buf, _)| buf.bytes.lock().to_vec())
        .expect("gflayout tile");
    assert_ne!(us_pixels, ru_pixels, "layout change should repaint the tile");

    // Caps Lock toggles the footer even when the layout did not change.
    let caps_on = LayoutSnapshot {
        capslock: true,
        ..next.clone()
    };
    server.broadcast(&caps_on);
    now += Duration::from_secs(1);
    let _ = state.dockapps.tick(now, &state.theme);
    let caps_pixels = state
        .dockapps
        .tile_buffers()
        .next()
        .map(|(buf, _)| buf.bytes.lock().to_vec())
        .expect("gflayout tile");
    assert_ne!(ru_pixels, caps_pixels, "Caps Lock change should repaint the tile");

    // Num Lock toggles its own footer label too.
    let num_on = LayoutSnapshot {
        numlock: true,
        ..caps_on.clone()
    };
    server.broadcast(&num_on);
    now += Duration::from_secs(1);
    let _ = state.dockapps.tick(now, &state.theme);
    let num_pixels = state
        .dockapps
        .tile_buffers()
        .next()
        .map(|(buf, _)| buf.bytes.lock().to_vec())
        .expect("gflayout tile");
    assert_ne!(caps_pixels, num_pixels, "Num Lock change should repaint the tile");

    // Right click asks for the previous layout.
    assert!(state.dockapps.on_pointer_click(
        0,
        Point::new(20.0, 20.0),
        Point::new(1200.0, 300.0),
        gefach_dockapp_abi::DOCKAPP_BUTTON_RIGHT,
        &state.theme,
    ));
    std::thread::sleep(Duration::from_millis(5));
    let (commands, closed) = server.read_client_commands(client_id);
    assert!(!closed);
    assert_eq!(commands, vec![LayoutCommand::Prev]);

    state.dockapps.clear();
}

#[test]
fn dockapp_tick_marks_only_its_output_dirty() {
    let dock_dir = find_dockapp_dir();
    if !dock_dir.join("libgefach_dockapp_gfscreensaver.so").is_file() {
        skip_or_fail_missing_dockapp(format!(
            "Skipping per-output dockapp tick test because the module is not built yet in {}",
            dock_dir.display()
        ));
        return;
    }
    unsafe {
        std::env::set_var("GEFACH_DOCKAPP_DIR", &dock_dir);
    }

    let xml = r#"
    <gefach_config>
      <dockapps enabled="yes" size="64">
        <dockapp name="gfscreensaver" style="gears" />
      </dockapps>
    </gefach_config>
    "#;
    let (display, mut state, _tmp) = make_state_with_config(xml);
    let mode = OutputModeInfo {
        width: 1280,
        height: 720,
        refresh_mhz: 60_000,
        preferred: true,
    };
    let out2 = OutputState::new(
        &display.handle(),
        "HEADLESS-2".to_string(),
        "Second Output".to_string(),
        (320, 180),
        Subpixel::Unknown,
        vec![mode],
        mode,
        Point::new(1280, 0),
        Transform::Normal,
        1.0,
        false,
    );
    state.outputs.push(out2);
    state.refresh_outputs_and_notify();

    // Let the initial worker frame arrive, consume it, and clear both outputs.
    std::thread::sleep(Duration::from_millis(150));
    let _ = state.tick_timers();
    state.clear_output_redraw(0);
    state.clear_output_redraw(1);
    assert!(!state.output_needs_redraw(0));
    assert!(!state.output_needs_redraw(1));

    // Force a fresh screensaver frame and wait for the worker result.
    let _ = state.dockapps.tick(Instant::now() + Duration::from_secs(2), &state.theme);
    std::thread::sleep(Duration::from_millis(150));
    assert!(state.tick_timers());
    assert!(state.output_needs_redraw(0), "dock output must be repainted");
    assert!(
        !state.output_needs_redraw(1),
        "unrelated output must not be repainted for a dockapp update"
    );
}

#[test]
fn pzdc_guard_replaces_live_dockapp_tile_with_check_texture_and_restores() {
    let dock_dir = find_dockapp_dir();
    if !dock_dir.join("libgefach_dockapp_gfclock.so").is_file() {
        skip_or_fail_missing_dockapp(format!(
            "Skipping PZDCguard dockapp test because dockapp .so files are not built yet in {}",
            dock_dir.display()
        ));
        return;
    }
    unsafe {
        std::env::set_var("GEFACH_DOCKAPP_DIR", &dock_dir);
    }
    let xml = r#"
    <gefach_config>
      <dockapps enabled="yes" size="64" position="right-center">
        <dockapp name="gfclock" format="24h" />
      </dockapps>
    </gefach_config>
    "#;
    let (_display, mut state, _tmp) = make_state_with_config(xml);
    assert_eq!(state.dockapps.len(), 1);
    let before = state.dockapps.tile_buffers().next().expect("live tile").0.bytes.to_vec();
    assert!(before.iter().any(|&b| b != 0));

    assert!(state.enter_pzdc_guard("test", true));
    assert!(state.pzdc_guard_active());
    assert!(state.dockapps.is_pzdc_active());
    let after = state.dockapps.tile_buffers().next().expect("pzdc tile").0.bytes.to_vec();
    assert_ne!(after, before);
    // CHECK RAM|VRAM texture has warm yellow/red warning pixels.
    assert!(
        after.chunks_exact(4).any(|px| px[0] > 150 && px[1] > 100 && px[2] < 140),
        "dockapp tile must contain the baked CHECK RAM|VRAM texture"
    );

    assert!(state.exit_pzdc_guard());
    assert!(!state.dockapps.is_pzdc_active());
    let restored = state.dockapps.tile_buffers().next().expect("restored tile").0.bytes.to_vec();
    assert!(restored.iter().any(|&b| b != 0));
}
