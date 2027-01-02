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
//! Unit and integration tests for pure-Rust `gefach`.

use gefach::actions::Action;
use gefach::config::keybind::{Keybind, KeybindTrigger, Modifiers, modifier_bit_for_keysym};
use gefach::config::mousebind::{MouseAction, MouseBind, MouseButton, MouseContext};
use gefach::config::rcxml::{
    KeyboardLayoutConfig, OutputConfig, OutputTransform, PlacementPolicy, RcXml,
};
use gefach::config::window_rules::glob_match;
use gefach::ipc::{LayoutCommand, LayoutIpcServer, LayoutSnapshot};
use gefach::menu::MenuConfig;
use gefach::output::layout::{
    clamp_pointer_to_outputs, layout_bounding_box, logical_output_size, output_index_at,
    select_best_mode_index,
};
use gefach::theme::Theme;
use gefach::theme::color::Rgba;
use gefach::types::{Point, Rectangle, Size, Transform};
use gefach::view::placement::place_window;
use gefach::view::snap::{SnapEdge, detect_snap_edge, snap_outer_geometry};
use gefach::view::ssd::SsdMetrics;
use xkbcommon::xkb::{self, Keysym, keysyms};

#[test]
fn parse_rcxml_outputs_three_monitor_setup() {
    let xml = r#"
    <gefach_config>
      <core>
        <decoration>server</decoration>
        <gap>4</gap>
      </core>
      <placement>
        <policy>center</policy>
      </placement>
      <desktops number="4" popupTime="500" prefix="WS" />
      <outputs>
        <output name="Virtual-1" mode="1280x720@60" pos="720,0" transform="normal" scale="1" primary="yes" />
        <output name="Virtual-2" mode="720x480@75" pos="0,120" transform="normal" scale="1" />
        <output name="Virtual-3" mode="720x360@30" pos="2000,0" transform="90" scale="1" />
      </outputs>
      <keyboard>
        <default />
        <keybind key="W-Return">
          <action name="Execute" command="foot" />
        </keybind>
      </keyboard>
    </gefach_config>
    "#;

    let mut rc = RcXml::default();
    rc.merge_xml(xml).expect("valid rc.xml");
    assert_eq!(rc.decoration, gefach::config::DecorationMode::Server);
    assert_eq!(rc.gap, 4);
    assert_eq!(rc.placement_policy, PlacementPolicy::Center);
    assert_eq!(rc.workspace_names, vec!["WS 1", "WS 2", "WS 3", "WS 4"]);
    assert_eq!(rc.outputs.len(), 3);

    let o1 = rc.output_config_for("Virtual-1").unwrap();
    assert_eq!(o1.mode, Some((1280, 720, Some(60_000))));
    assert_eq!(o1.pos, Some((720, 0)));
    assert_eq!(o1.transform, OutputTransform::Normal);
    assert!(o1.primary);

    let o2 = rc.output_config_for("Virtual-2").unwrap();
    assert_eq!(o2.mode, Some((720, 480, Some(75_000))));
    assert_eq!(o2.pos, Some((0, 120)));
    assert_eq!(o2.transform, OutputTransform::Normal);

    let o3 = rc.output_config_for("Virtual-3").unwrap();
    assert_eq!(o3.mode, Some((720, 360, Some(30_000))));
    assert_eq!(o3.pos, Some((2000, 0)));
    assert_eq!(o3.transform, OutputTransform::Rotate90);

    // Confirm W-Return was overridden to "foot"
    let wr = rc.keybinds.iter().find(|k| k.raw_spec == "W-Return").unwrap();
    assert_eq!(
        wr.actions,
        vec![Action::Execute {
            command: "foot".to_string()
        }]
    );
}

#[test]
fn output_mode_and_pos_parsing() {
    assert_eq!(OutputConfig::parse_mode("1280x720@60"), Some((1280, 720, Some(60_000))));
    assert_eq!(OutputConfig::parse_mode("720x480@75Hz"), Some((720, 480, Some(75_000))));
    assert_eq!(OutputConfig::parse_mode("720x360@30fps"), Some((720, 360, Some(30_000))));
    assert_eq!(OutputConfig::parse_mode("1920x1080"), Some((1920, 1080, None)));
    assert_eq!(OutputConfig::parse_pos("720, 0"), Some((720, 0)));
    assert_eq!(OutputConfig::parse_pos("2000,0"), Some((2000, 0)));
}

#[test]
fn three_monitor_geometry_and_pointer_clamping() {
    let primary_sz = logical_output_size(1280, 720, Transform::Normal, 1.0);
    let left_sz = logical_output_size(720, 480, Transform::Normal, 1.0);
    let right_sz = logical_output_size(720, 360, Transform::_90, 1.0);

    assert_eq!(primary_sz, Size::from((1280, 720)));
    assert_eq!(left_sz, Size::from((720, 480)));
    assert_eq!(right_sz, Size::from((360, 720))); // Vertical rotation swaps W/H!

    let primary = Rectangle::new(Point::from((720, 0)), primary_sz);
    let left = Rectangle::new(Point::from((0, 120)), left_sz);
    let right = Rectangle::new(Point::from((2000, 0)), right_sz);
    let layout = [left, primary, right];

    let bounds = layout_bounding_box(&layout);
    assert_eq!(bounds, Rectangle::new(Point::from((0, 0)), Size::from((2360, 720))));

    // Inside primary stays unchanged
    assert_eq!(
        clamp_pointer_to_outputs(Point::from((1000.0, 360.0)), &layout),
        Point::from((1000.0, 360.0))
    );

    // Dead space above left monitor (x=300, y=50) clamps down to y=120 on left monitor
    let clamped = clamp_pointer_to_outputs(Point::from((300.0, 50.0)), &layout);
    assert_eq!(clamped, Point::from((300.0, 120.0)));

    // Far right clamps inside vertical monitor (x=2359)
    let clamped_r = clamp_pointer_to_outputs(Point::from((2600.0, 500.0)), &layout);
    assert_eq!(clamped_r, Point::from((2359.0, 500.0)));

    // Output hit detection
    assert_eq!(output_index_at(Point::from((100.0, 200.0)), &layout), Some(0)); // left
    assert_eq!(output_index_at(Point::from((1200.0, 360.0)), &layout), Some(1)); // primary
    assert_eq!(output_index_at(Point::from((2100.0, 600.0)), &layout), Some(2)); // right vertical
}

#[test]
fn select_mode_closest_refresh() {
    let modes =
        vec![(1280, 720, 59_940, false), (1280, 720, 60_000, true), (1280, 720, 75_000, false)];
    assert_eq!(select_best_mode_index(&modes, 1280, 720, Some(60_000)), Some(1));
    assert_eq!(select_best_mode_index(&modes, 1280, 720, Some(75_000)), Some(2));
    assert_eq!(select_best_mode_index(&modes, 1920, 1080, Some(60_000)), None);
}

#[test]
fn themerc_and_color_parsing() {
    assert_eq!(Rgba::parse("#fff"), Some(Rgba::rgb(255, 255, 255)));
    assert_eq!(Rgba::parse("#283342"), Some(Rgba::rgb(0x28, 0x33, 0x42)));
    assert_eq!(Rgba::parse("#8080b380"), Some(Rgba::new(0x80, 0x80, 0xb3, 0x80)));
    assert_eq!(Rgba::parse("cyan"), Some(Rgba::rgb(0, 255, 255)));
    assert_eq!(Rgba::parse("Dark-Cyan"), Some(Rgba::rgb(0x00, 0x8b, 0x8b)));
    assert_eq!(Rgba::parse("lime"), Some(Rgba::rgb(0, 255, 0)));
    assert_eq!(Rgba::parse("green"), Some(Rgba::rgb(0, 128, 0)));
    assert!(Rgba::parse("not-a-color").is_none());

    let mut theme = Theme::default();
    theme.apply_str(
        "border.width: 2\n\
         window.active.title.bg.color: #112233\n\
         window.button.height: 28\n",
    );
    assert_eq!(theme.border_width, 2);
    assert_eq!(theme.active.title_bg.color, Rgba::rgb(0x11, 0x22, 0x33));
    assert_eq!(theme.titlebar_height, 28);
    assert_eq!(theme.osd_border_width, 2);

    let mut rc = RcXml::default();
    rc.merge_xml(
        r#"<gefach_config><theme>
            <overwrite>
              <item name="osd.border.color">#4b4c65</item>
              <item name="border.width" value="3" />
            </overwrite>
           </theme></gefach_config>"#,
    )
    .unwrap();
    assert_eq!(
        rc.theme_overwrite,
        vec![
            ("osd.border.color".to_string(), "#4b4c65".to_string()),
            ("border.width".to_string(), "3".to_string()),
        ]
    );
    theme.apply_overwrite(&rc.theme_overwrite);
    assert_eq!(theme.osd_border_color, Rgba::rgb(0x4b, 0x4c, 0x65));
    assert_eq!(theme.border_width, 3);
}

#[test]
fn menu_xml_parsing() {
    let xml = r#"
    <openbox_menu>
      <menu id="root-menu">
        <separator label="Main" />
        <item label="Terminal">
          <action name="Execute" command="foot" />
        </item>
        <menu id="sub" label="More">
          <item label="Exit"><action name="Exit" /></item>
        </menu>
      </menu>
    </openbox_menu>
    "#;
    let mut cfg = MenuConfig::default_menus();
    cfg.merge_xml(xml).unwrap();
    let root = cfg.menus.get("root-menu").unwrap();
    assert_eq!(root.items.len(), 3);
    assert!(cfg.menus.contains_key("sub"));
}

#[test]
fn keybind_and_mousebind_matching() {
    let (mods, ks) = Keybind::parse_combo("A-S-Tab").unwrap();
    let kb = Keybind {
        raw_spec: "A-S-Tab".to_string(),
        trigger: KeybindTrigger::Keysym {
            modifiers: mods,
            keysym: ks,
        },
        modifiers: mods,
        keysym: ks,
        on_release: false,
        allow_when_locked: false,
        actions: vec![Action::PreviousWindow],
    };
    assert!(kb.matches(
        Modifiers::ALT | Modifiers::SHIFT,
        Keysym::new(keysyms::KEY_ISO_Left_Tab),
        Keysym::new(keysyms::KEY_Tab),
    ));

    let (mmods, btn) = MouseBind::parse_button_spec("W-Left").unwrap();
    assert_eq!(mmods, Modifiers::SUPER);
    assert_eq!(btn, MouseButton::Left);
    assert!(MouseContext::Frame.matches_target(MouseContext::Titlebar));
    assert!(MouseContext::Border.matches_target(MouseContext::BRCorner));
    assert_eq!(MouseAction::from_name("DoubleClick"), Some(MouseAction::DoubleClick));
}

#[test]
fn placement_and_snapping_math() {
    let rc = RcXml::default();
    let usable = Rectangle::new(Point::from((720, 0)), Size::from((1280, 720)));
    let metrics = SsdMetrics {
        border_width: 1,
        titlebar_height: 26,
        hit_margin: 8,
        corner_range: 13,
    };
    let pos = place_window(
        PlacementPolicy::Center,
        Size::from((640, 400)),
        metrics,
        usable,
        Point::from((1000.0, 300.0)),
        &[],
        0,
        &rc,
    );
    // Centered outer rect width = 642 -> ox = 720 + (1280-642)/2 = 1039 -> client x = 1040
    assert_eq!(pos.x, 1040);

    let left_snap = snap_outer_geometry(SnapEdge::Left, usable, 0);
    assert_eq!(left_snap, Rectangle::new(Point::from((720, 0)), Size::from((640, 720))));
    assert_eq!(detect_snap_edge(Point::from((722.0, 360.0)), usable, &rc), Some(SnapEdge::Left));
    assert_eq!(detect_snap_edge(Point::from((1300.0, 2.0)), usable, &rc), Some(SnapEdge::Maximize));
}

#[test]
fn glob_match_window_rules() {
    assert!(glob_match("foot*", "footclient"));
    assert!(glob_match("*term?", "xterm1"));
    assert!(!glob_match("firefox", "chromium"));
}

#[test]
fn pure_rust_xkb_us_ru_and_xkbcli_validation() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let keymap =
        xkb::Keymap::new_from_names(&ctx, "", "", "us,ru", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS)
            .expect("pure-Rust keymap builds");

    assert_eq!(keymap.num_layouts(), 2);
    assert_eq!(keymap.layout_get_name(0), "English (US)");
    assert_eq!(keymap.layout_get_name(1), "Russian");
    assert_eq!(keymap.layouts().collect::<Vec<_>>(), vec!["English (US)", "Russian"]);

    let mut state = xkb::State::new(&keymap);
    // evdev A = 30 -> XKB keycode = 38
    let key_a = xkb::Keycode::new(38);
    let key_shift = xkb::Keycode::new(50);
    let key_caps = xkb::Keycode::new(66);

    assert_eq!(state.key_get_one_sym(key_a).raw(), keysyms::KEY_a);
    state.update_key(key_shift, xkb::KeyDirection::Down);
    assert_eq!(state.key_get_one_sym(key_a).raw(), keysyms::KEY_A);
    state.update_key(key_shift, xkb::KeyDirection::Up);

    // Switch to Russian (group 1)
    state.update_mask(0, 0, 0, 0, 0, 1);
    assert!(state.layout_index_is_active(1, xkb::STATE_LAYOUT_EFFECTIVE));
    assert_eq!(state.key_get_one_sym(key_a).raw(), keysyms::KEY_Cyrillic_ef);
    // CapsLock toggles uppercase in Russian too
    state.update_key(key_caps, xkb::KeyDirection::Down);
    state.update_key(key_caps, xkb::KeyDirection::Up);
    assert_eq!(state.key_get_one_sym(key_a).raw(), keysyms::KEY_Cyrillic_EF);
    // Layout 0 raw symbol stays Latin 'a'
    assert_eq!(keymap.key_get_syms_by_level(key_a, 0, 0)[0].raw(), keysyms::KEY_a);

    // Confirm generated keymap has NO grp:* switching actions
    let text = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
    assert!(!text.contains("LockGroup"));
    assert!(text.contains("name[group1]=\"English (US)\""));
    assert!(text.contains("name[group2]=\"Russian\""));

    // Validate generated XKB text with real libxkbcommon CLI if available on host
    if let Ok(status) = Command::new("which").arg("xkbcli").stdout(Stdio::null()).status() {
        if status.success() {
            let mut child = Command::new("xkbcli")
                .args(["compile-keymap", "--test"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn xkbcli");
            child.stdin.as_mut().unwrap().write_all(text.as_bytes()).unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "xkbcli compile-keymap rejected our generated keymap:\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn rcxml_layouts_actions_and_modifier_chord_parsing() {
    let xml = r#"
    <gefach_config>
      <keyboard>
        <default />
        <layouts>
          <layout code="us" short="EN" name="English" />
          <layout code="ru" short="RU" name="Русский" />
        </layouts>
        <layoutSocket>/tmp/test-gefach-layout.sock</layoutSocket>
        <keybind key="A-Shift">
          <action name="NextLayout" />
        </keybind>
        <keybind key="C-Shift">
          <action name="PreviousLayout" />
        </keybind>
        <keybind key="W-1">
          <action name="SetLayout" layout="ru" />
        </keybind>
      </keyboard>
    </gefach_config>
    "#;
    let mut rc = RcXml::default();
    rc.merge_xml(xml).expect("valid rc.xml");
    assert_eq!(rc.keyboard_layouts.len(), 2);
    assert_eq!(rc.keyboard_layouts[0].short, "EN");
    assert_eq!(rc.keyboard_layouts[1].name, "Русский");
    assert_eq!(
        rc.layout_socket.as_deref(),
        Some(std::path::Path::new("/tmp/test-gefach-layout.sock"))
    );

    let alt_shift = rc.keybinds.iter().find(|k| k.raw_spec == "A-Shift").unwrap();
    assert_eq!(alt_shift.trigger, KeybindTrigger::ModifierChord(Modifiers::ALT | Modifiers::SHIFT));
    assert!(alt_shift.on_release);
    assert_eq!(alt_shift.actions, vec![Action::NextLayout]);

    let w1 = rc.keybinds.iter().find(|k| k.raw_spec == "W-1").unwrap();
    assert_eq!(
        w1.actions,
        vec![Action::SetLayout {
            layout: "ru".to_string()
        }]
    );

    // Also test comma-separated shorthand
    let mut rc2 = RcXml::default();
    rc2.merge_xml("<gefach_config><keyboard><layouts>ru,us</layouts></keyboard></gefach_config>")
        .unwrap();
    assert_eq!(
        rc2.keyboard_layouts,
        vec![KeyboardLayoutConfig::from_code("ru"), KeyboardLayoutConfig::from_code("us"),]
    );
}

#[test]
fn modifier_chord_and_layout_independent_keybind_matching() {
    let trig = Keybind::parse_trigger("A-Shift").unwrap();
    assert_eq!(trig, KeybindTrigger::ModifierChord(Modifiers::ALT | Modifiers::SHIFT));
    assert_eq!(modifier_bit_for_keysym(Keysym::new(keysyms::KEY_Alt_L)), Some(Modifiers::ALT));
    assert_eq!(modifier_bit_for_keysym(Keysym::new(keysyms::KEY_Shift_R)), Some(Modifiers::SHIFT));

    let wa_trig = Keybind::parse_trigger("W-a").unwrap();
    let (mods, ks) = match wa_trig {
        KeybindTrigger::Keysym {
            modifiers,
            keysym,
        } => (modifiers, keysym),
        _ => panic!("expected keysym trigger"),
    };
    let kb = Keybind {
        raw_spec: "W-a".to_string(),
        trigger: wa_trig,
        modifiers: mods,
        keysym: ks,
        on_release: false,
        allow_when_locked: false,
        actions: vec![Action::ToggleMaximize {
            horizontal: true,
            vertical: true,
        }],
    };
    // Simulate Russian layout active: raw/base is Cyrillic_ef, latin fallback is 'a'
    assert!(kb.matches_key(
        Modifiers::SUPER,
        Keysym::new(keysyms::KEY_Cyrillic_ef),
        Keysym::new(keysyms::KEY_Cyrillic_ef),
        Keysym::new(keysyms::KEY_a),
    ));
}

#[test]
fn layout_ipc_unix_socket_streaming_and_commands() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("gefach-layout.sock");
    let snap_us = LayoutSnapshot {
        index: 0,
        code: "us".to_string(),
        name: "English (US)".to_string(),
        short: "US".to_string(),
        layouts: vec!["us".to_string(), "ru".to_string()],
        capslock: false,
        numlock: false,
    };
    let snap_ru = LayoutSnapshot {
        index: 1,
        code: "ru".to_string(),
        name: "Russian".to_string(),
        short: "RU".to_string(),
        layouts: vec!["us".to_string(), "ru".to_string()],
        capslock: true,
        numlock: true,
    };

    let (mut server, listener) = LayoutIpcServer::bind(sock_path.clone(), &snap_us).unwrap();
    let client = UnixStream::connect(&sock_path).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let (accepted, _) = listener.accept().unwrap();
    let (client_id, _read_clone) = server.add_client(accepted).unwrap();

    let mut reader = BufReader::new(client.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(
        line,
        "{\"text\":\"US\",\"alt\":\"us\",\"tooltip\":\"English (US)\",\"class\":\"us\",\"index\":0,\"code\":\"us\",\"name\":\"English (US)\",\"layouts\":[\"us\",\"ru\"],\"capslock\":false,\"numlock\":false}\n"
    );

    // Broadcast switch to RU
    server.broadcast(&snap_ru);
    line.clear();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("\"code\":\"ru\""));
    assert!(line.contains("\"text\":\"RU\""));
    assert!(line.contains("\"capslock\":true"));
    assert!(line.contains("\"numlock\":true"));

    // Send commands from client
    let mut writer = client;
    writer.write_all(b"next\nset us\nprev\nget\n").unwrap();
    writer.flush().unwrap();
    let (cmds, closed) = server.read_client_commands(client_id);
    assert!(!closed);
    assert_eq!(
        cmds,
        vec![LayoutCommand::Next, LayoutCommand::Set("us".to_string()), LayoutCommand::Prev,]
    );
    // `get` immediately responded with latest snapshot (RU)
    line.clear();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("\"code\":\"ru\""));

    // Dropping server removes socket file
    drop(server);
    assert!(!sock_path.exists());
}

#[test]
fn rcxml_environment_and_autostart_parsing() {
    use gefach::config::rcxml::{AutostartEntry, EnvVarConfig};
    use gefach::config::session::apply_environment;

    let xml = r#"
    <gefach_config>
      <environment>
        <var name="GEFACH_TEST_BASE" value="alpha" />
        <var name="GEFACH_TEST_DERIVED" value="$GEFACH_TEST_BASE/beta" />
        <var name="GEFACH_TEST_BASE" value="gamma" append="yes" />
      </environment>
      <autostart>
        <exec>waybar</exec>
        <exec command="foot" delay="1000" />
      </autostart>
    </gefach_config>
    "#;
    let mut rc = RcXml::default();
    rc.merge_xml(xml).expect("valid rc.xml");
    assert_eq!(
        rc.environment,
        vec![
            EnvVarConfig {
                name: "GEFACH_TEST_BASE".to_string(),
                value: "alpha".to_string(),
                append: false,
            },
            EnvVarConfig {
                name: "GEFACH_TEST_DERIVED".to_string(),
                value: "$GEFACH_TEST_BASE/beta".to_string(),
                append: false,
            },
            EnvVarConfig {
                name: "GEFACH_TEST_BASE".to_string(),
                value: "gamma".to_string(),
                append: true,
            },
        ]
    );
    assert_eq!(
        rc.autostart,
        vec![
            AutostartEntry {
                command: "waybar".to_string(),
                delay_ms: 0,
            },
            AutostartEntry {
                command: "foot".to_string(),
                delay_ms: 1000,
            },
        ]
    );

    apply_environment(&rc.environment);
    assert_eq!(std::env::var("GEFACH_TEST_DERIVED").unwrap(), "alpha/beta");
    assert_eq!(std::env::var("GEFACH_TEST_BASE").unwrap(), "alpha:gamma");
    unsafe {
        std::env::remove_var("GEFACH_TEST_BASE");
        std::env::remove_var("GEFACH_TEST_DERIVED");
    }
}

#[test]
fn ensure_user_config_creates_defaults_without_overwriting() {
    use gefach::config::seed_default_config_dir;

    let tmp = tempfile::tempdir().unwrap();
    let cfg_dir = tmp.path().join("gefach");
    assert!(!cfg_dir.exists());

    assert!(seed_default_config_dir(&cfg_dir).unwrap());
    let rc_path = cfg_dir.join("rc.xml");
    let menu_path = cfg_dir.join("menu.xml");
    let theme_path = cfg_dir.join("themerc-override");
    assert!(rc_path.is_file());
    assert!(menu_path.is_file());
    assert!(theme_path.is_file());

    let rc_text = std::fs::read_to_string(&rc_path).unwrap();
    assert!(rc_text.contains("<gefach_config>"));
    let loaded = RcXml::load_from_path(&rc_path);
    assert!(!loaded.autostart.iter().any(|e| e.command == "waybar"));
    let menu_text = std::fs::read_to_string(&menu_path).unwrap();
    assert!(menu_text.contains(r#"command="foot""#));

    // Existing user edits must never be overwritten.
    let custom_rc = "<gefach_config><core><gap>9</gap></core></gefach_config>\n";
    let custom_menu = "<openbox_menu><menu id=\"root-menu\" /></openbox_menu>\n";
    std::fs::write(&rc_path, custom_rc).unwrap();
    std::fs::write(&menu_path, custom_menu).unwrap();

    assert!(!seed_default_config_dir(&cfg_dir).unwrap());
    assert_eq!(std::fs::read_to_string(&rc_path).unwrap(), custom_rc);
    assert_eq!(std::fs::read_to_string(&menu_path).unwrap(), custom_menu);

    // Upgrade protection: even if only menu.xml exists (no rc.xml), do not auto-generate defaults.
    let upgrade_dir = tmp.path().join("upgrade");
    std::fs::create_dir_all(&upgrade_dir).unwrap();
    std::fs::write(upgrade_dir.join("menu.xml"), custom_menu).unwrap();
    assert!(!seed_default_config_dir(&upgrade_dir).unwrap());
    assert!(!upgrade_dir.join("rc.xml").exists());
}

#[test]
fn pure_rust_xkb_extended_layouts_and_xkbcli() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    for combo in ["us,ru,de,ua", "fr,es,gb,by", "pl,us"] {
        let km = xkb::Keymap::new_from_names(
            &ctx,
            "",
            "",
            combo,
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .expect("keymap builds");
        let text = km.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
        assert!(!text.contains("LockGroup"));
        if let Ok(status) = Command::new("which").arg("xkbcli").stdout(Stdio::null()).status() {
            if status.success() {
                let mut child = Command::new("xkbcli")
                    .args(["compile-keymap", "--test"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .expect("spawn xkbcli");
                child.stdin.as_mut().unwrap().write_all(text.as_bytes()).unwrap();
                let output = child.wait_with_output().unwrap();
                assert!(
                    output.status.success(),
                    "xkbcli rejected {combo}:\n{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        }
    }

    // Spot-check German QWERTZ (Y/Z swap + ö) and French AZERTY (A/Q swap)
    let de_km =
        xkb::Keymap::new_from_names(&ctx, "", "", "de", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS)
            .unwrap();
    let de_st = xkb::State::new(&de_km);
    assert_eq!(de_st.key_get_one_sym(xkb::Keycode::new(29)).raw(), keysyms::KEY_z);
    assert_eq!(de_st.key_get_one_sym(xkb::Keycode::new(52)).raw(), keysyms::KEY_y);
    assert_eq!(de_st.key_get_one_sym(xkb::Keycode::new(47)).raw(), keysyms::KEY_odiaeresis);

    let fr_km =
        xkb::Keymap::new_from_names(&ctx, "", "", "fr", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS)
            .unwrap();
    let fr_st = xkb::State::new(&fr_km);
    assert_eq!(fr_st.key_get_one_sym(xkb::Keycode::new(24)).raw(), keysyms::KEY_a);
    assert_eq!(fr_st.key_get_one_sym(xkb::Keycode::new(38)).raw(), keysyms::KEY_q);

    // Spot-check Ukrainian (і on AC02, ї on AD12)
    let ua_km =
        xkb::Keymap::new_from_names(&ctx, "", "", "ua", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS)
            .unwrap();
    let ua_st = xkb::State::new(&ua_km);
    assert_eq!(ua_st.key_get_one_sym(xkb::Keycode::new(39)).raw(), keysyms::KEY_Ukrainian_i);
    assert_eq!(ua_st.key_get_one_sym(xkb::Keycode::new(35)).raw(), keysyms::KEY_Ukrainian_yi);
}

#[test]
fn rcxml_custom_switch_and_configure_later() {
    let custom_xml = r#"
    <gefach_config>
      <keyboard>
        <default />
        <layouts>
          <layout code="us" short="US" name="English (US)" />
          <layout code="de" short="DE" name="German" />
        </layouts>
        <keybind key="A-Shift">
          <action name="None" />
        </keybind>
        <keybind key="W-space">
          <action name="NextLayout" />
        </keybind>
      </keyboard>
    </gefach_config>
    "#;
    let mut rc = RcXml::default();
    rc.merge_xml(custom_xml).unwrap();
    assert!(!rc.keybinds.iter().any(|k| k.raw_spec == "A-Shift"));
    assert!(
        rc.keybinds
            .iter()
            .any(|k| k.raw_spec == "W-space" && k.actions == vec![Action::NextLayout])
    );

    let later_xml = r#"
    <gefach_config>
      <keyboard>
        <default />
        <keybind key="A-Shift">
          <action name="None" />
        </keybind>
      </keyboard>
    </gefach_config>
    "#;
    let mut rc2 = RcXml::default();
    rc2.merge_xml(later_xml).unwrap();
    assert!(!rc2.keybinds.iter().any(|k| k.actions.contains(&Action::NextLayout)));
}

#[test]
fn software_renderer_draws_solid_and_pixel_buffer() {
    use gefach::render::RenderItem;
    use gefach::render::software::SoftwareRenderer;
    use gefach::types::{Color32F, Fourcc, PixelBuffer};

    let mut renderer = SoftwareRenderer::new();
    let px =
        PixelBuffer::from_slice(&[10, 20, 30, 255], Fourcc::ARGB8888, (1, 1), 1, Transform::Normal);
    let items = vec![
        RenderItem::Solid {
            rect: Rectangle::new(Point::new(2, 2), Size::new(4, 4)),
            color: Color32F::new(1.0, 0.0, 0.0, 1.0),
        },
        RenderItem::Pixel {
            buffer: px,
            pos: Point::new(0, 0),
            size: Size::new(1, 1),
        },
    ];
    renderer.render_items(8, 8, Color32F::new(0.0, 0.0, 0.0, 1.0), &items);
    assert_eq!(&renderer.pixels[0..4], &[10, 20, 30, 255]);
    let red_off = (2 * 8 + 2) * 4;
    assert_eq!(&renderer.pixels[red_off..red_off + 4], &[0, 0, 255, 255]);
}

#[test]
fn font_renderer_builtin_fallback_draws_ascii_and_cyrillic() {
    use gefach::theme::font::{FontRenderer, Justification};
    use tiny_skia::Pixmap;

    let font = FontRenderer::without_system_font();
    assert!(!font.has_font());

    let mut pm_ascii = Pixmap::new(200, 24).unwrap();
    font.draw_text(
        &mut pm_ascii,
        "Gefach Terminal",
        4.0,
        0.0,
        192.0,
        24.0,
        12.0,
        Rgba::rgb(255, 255, 255),
        Justification::Left,
    );
    let ascii_lit = pm_ascii.pixels().iter().filter(|p| p.alpha() > 0).count();
    assert!(ascii_lit > 40, "expected built-in fallback ASCII pixels, got {ascii_lit}");

    let mut pm_cyr = Pixmap::new(200, 24).unwrap();
    font.draw_text(
        &mut pm_cyr,
        "Привет Ёж",
        4.0,
        0.0,
        192.0,
        24.0,
        12.0,
        Rgba::rgb(255, 255, 255),
        Justification::Left,
    );
    let cyr_lit = pm_cyr.pixels().iter().filter(|p| p.alpha() > 0).count();
    assert!(cyr_lit > 40, "expected built-in fallback Cyrillic pixels, got {cyr_lit}");
}

#[test]
fn modifier_chord_fires_on_first_press_after_typing_and_alt_tab() {
    use gefach::input::ModifierChordState;

    let mut chord = ModifierChordState::default();

    // 1. Typing regular keys with no modifiers must NOT dirty future chords.
    chord.on_key_press(None, Modifiers::empty());
    chord.on_key_press(None, Modifiers::empty());
    assert!(!chord.dirty);
    assert!(chord.peak.is_empty());

    // First Alt+Shift press (Alt -> Shift) fires immediately on first release, and only once.
    chord.on_key_press(Some(Modifiers::ALT), Modifiers::ALT);
    chord.on_key_press(Some(Modifiers::SHIFT), Modifiers::ALT | Modifiers::SHIFT);
    assert_eq!(
        chord.candidate_on_modifier_release(false, false),
        Some(Modifiers::ALT | Modifiers::SHIFT)
    );
    chord.finish_modifier_release(true, Modifiers::SHIFT);
    assert_eq!(chord.candidate_on_modifier_release(false, false), None);
    chord.finish_modifier_release(false, Modifiers::empty());
    assert_eq!(chord, ModifierChordState::default());

    // Reverse order (Shift -> Alt) also fires immediately after typing.
    chord.on_key_press(None, Modifiers::empty());
    chord.on_key_press(Some(Modifiers::SHIFT), Modifiers::SHIFT);
    chord.on_key_press(Some(Modifiers::ALT), Modifiers::ALT | Modifiers::SHIFT);
    assert_eq!(
        chord.candidate_on_modifier_release(false, false),
        Some(Modifiers::ALT | Modifiers::SHIFT)
    );
    chord.finish_modifier_release(true, Modifiers::ALT);
    chord.finish_modifier_release(false, Modifiers::empty());

    // 2. Alt+Tab dirties chord and cycle commit resets cleanly so next Alt+Shift fires on first press.
    chord.on_key_press(Some(Modifiers::ALT), Modifiers::ALT);
    chord.on_key_press(None, Modifiers::ALT); // Tab
    assert!(chord.dirty);
    assert_eq!(chord.candidate_on_modifier_release(true, false), None);
    // Simulate cycle commit on releasing Alt.
    chord.finish_modifier_release(true, Modifiers::empty());
    assert_eq!(chord, ModifierChordState::default());

    chord.on_key_press(Some(Modifiers::ALT), Modifiers::ALT);
    chord.on_key_press(Some(Modifiers::SHIFT), Modifiers::ALT | Modifiers::SHIFT);
    assert_eq!(
        chord.candidate_on_modifier_release(false, false),
        Some(Modifiers::ALT | Modifiers::SHIFT)
    );
    chord.finish_modifier_release(true, Modifiers::SHIFT);
    chord.finish_modifier_release(false, Modifiers::empty());

    // 3. Shift+'a' dirties chord, resets on Shift release, next Alt+Shift fires on first press.
    chord.on_key_press(Some(Modifiers::SHIFT), Modifiers::SHIFT);
    chord.on_key_press(None, Modifiers::SHIFT); // 'a'
    assert_eq!(chord.candidate_on_modifier_release(false, false), None);
    chord.finish_modifier_release(false, Modifiers::empty());
    assert_eq!(chord, ModifierChordState::default());

    chord.on_key_press(Some(Modifiers::ALT), Modifiers::ALT);
    chord.on_key_press(Some(Modifiers::SHIFT), Modifiers::ALT | Modifiers::SHIFT);
    assert_eq!(
        chord.candidate_on_modifier_release(false, false),
        Some(Modifiers::ALT | Modifiers::SHIFT)
    );
    chord.finish_modifier_release(true, Modifiers::SHIFT);
    chord.finish_modifier_release(false, Modifiers::empty());

    // 4. Unmodified mouse click does NOT dirty future Alt+Shift.
    chord.on_pointer_activity();
    assert!(!chord.dirty);
    chord.on_key_press(Some(Modifiers::ALT), Modifiers::ALT);
    chord.on_key_press(Some(Modifiers::SHIFT), Modifiers::ALT | Modifiers::SHIFT);
    assert_eq!(
        chord.candidate_on_modifier_release(false, false),
        Some(Modifiers::ALT | Modifiers::SHIFT)
    );
    chord.finish_modifier_release(true, Modifiers::SHIFT);
    chord.finish_modifier_release(false, Modifiers::empty());

    // Modified mouse click (W held + click) DOES dirty W so releasing W won't spuriously fire.
    chord.on_key_press(Some(Modifiers::SUPER), Modifiers::SUPER);
    chord.on_pointer_activity();
    assert!(chord.dirty);
    assert_eq!(chord.candidate_on_modifier_release(false, false), None);
    chord.finish_modifier_release(false, Modifiers::empty());
    assert_eq!(chord, ModifierChordState::default());
}

#[test]
fn dmabuf_v4_feedback_format_table_packing() {
    use gefach::wayland::dmabuf::{DmabufFormatEntry, build_feedback_format_table};

    let entries = vec![
        DmabufFormatEntry {
            format: 0x3432_5258, // XR24
            modifier: 0,
        },
        DmabufFormatEntry {
            format: 0x3432_5241, // AR24
            modifier: 0x0200_0000_0000_0001,
        },
    ];
    let (table, indices) = build_feedback_format_table(&entries);
    assert_eq!(table.len(), 32);
    assert_eq!(u32::from_ne_bytes(table[0..4].try_into().unwrap()), 0x3432_5258);
    assert_eq!(u32::from_ne_bytes(table[4..8].try_into().unwrap()), 0);
    assert_eq!(u64::from_ne_bytes(table[8..16].try_into().unwrap()), 0);
    assert_eq!(u32::from_ne_bytes(table[16..20].try_into().unwrap()), 0x3432_5241);
    assert_eq!(u32::from_ne_bytes(table[20..24].try_into().unwrap()), 0);
    assert_eq!(u64::from_ne_bytes(table[24..32].try_into().unwrap()), 0x0200_0000_0000_0001);

    assert_eq!(indices.len(), 4);
    assert_eq!(u16::from_ne_bytes(indices[0..2].try_into().unwrap()), 0);
    assert_eq!(u16::from_ne_bytes(indices[2..4].try_into().unwrap()), 1);
}

#[test]
fn dmabuf_v4_feedback_wayland_roundtrip() {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use gefach::state::{GefachClientState, GefachState};
    use gefach::wayland::dmabuf::{DmabufFormatEntry, DmabufState};
    use wayland_client::protocol::wl_registry;
    use wayland_client::{Connection, Dispatch, QueueHandle};
    use wayland_protocols::wp::linux_dmabuf::zv1::client::{
        zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1},
        zwp_linux_dmabuf_v1::{self, ZwpLinuxDmabufV1},
    };
    use wayland_server::Display;

    #[derive(Default)]
    struct ClientData {
        dmabuf: Option<ZwpLinuxDmabufV1>,
        feedback: Option<ZwpLinuxDmabufFeedbackV1>,
        legacy_format_events: usize,
        legacy_modifier_events: usize,
        table_bytes: Option<Vec<u8>>,
        main_device: Option<Vec<u8>>,
        tranche_target_device: Option<Vec<u8>>,
        saw_tranche_flags: bool,
        tranche_formats: Option<Vec<u8>>,
        saw_tranche_done: bool,
        saw_done: bool,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for ClientData {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                if interface == "zwp_linux_dmabuf_v1" {
                    assert_eq!(version, 4);
                    let dmabuf = registry.bind::<ZwpLinuxDmabufV1, _, _>(name, 4, qh, ());
                    let fb = dmabuf.get_default_feedback(qh, ());
                    state.dmabuf = Some(dmabuf);
                    state.feedback = Some(fb);
                }
            }
        }
    }

    impl Dispatch<ZwpLinuxDmabufV1, ()> for ClientData {
        fn event(
            state: &mut Self,
            _: &ZwpLinuxDmabufV1,
            event: zwp_linux_dmabuf_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                zwp_linux_dmabuf_v1::Event::Format {
                    ..
                } => state.legacy_format_events += 1,
                zwp_linux_dmabuf_v1::Event::Modifier {
                    ..
                } => state.legacy_modifier_events += 1,
                _ => {}
            }
        }
    }

    impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for ClientData {
        fn event(
            state: &mut Self,
            _: &ZwpLinuxDmabufFeedbackV1,
            event: zwp_linux_dmabuf_feedback_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                zwp_linux_dmabuf_feedback_v1::Event::FormatTable {
                    fd,
                    size,
                } => {
                    let mut file = std::fs::File::from(fd);
                    let mut buf = vec![0u8; size as usize];
                    file.read_exact(&mut buf).expect("read format_table");
                    state.table_bytes = Some(buf);
                }
                zwp_linux_dmabuf_feedback_v1::Event::MainDevice {
                    device,
                } => state.main_device = Some(device),
                zwp_linux_dmabuf_feedback_v1::Event::TrancheTargetDevice {
                    device,
                } => state.tranche_target_device = Some(device),
                zwp_linux_dmabuf_feedback_v1::Event::TrancheFlags {
                    ..
                } => state.saw_tranche_flags = true,
                zwp_linux_dmabuf_feedback_v1::Event::TrancheFormats {
                    indices,
                } => state.tranche_formats = Some(indices),
                zwp_linux_dmabuf_feedback_v1::Event::TrancheDone => state.saw_tranche_done = true,
                zwp_linux_dmabuf_feedback_v1::Event::Done => state.saw_done = true,
                _ => {}
            }
        }
    }

    let entries = vec![
        DmabufFormatEntry {
            format: 0x3432_5258,
            modifier: 0,
        },
        DmabufFormatEntry {
            format: 0x3432_5241,
            modifier: 0x0200_0000_0000_0001,
        },
    ];
    let dev_id: u64 = 0x00e2_0080;

    let tmp_cfg = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let mut dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "test-dmabuf-v4".to_string(),
        None,
        Some(tmp_cfg.path().to_path_buf()),
        false,
    );
    state.dmabuf_state = Some(DmabufState::new(&dh, entries.clone(), dev_id));

    let (server_sock, client_sock) = UnixStream::pair().unwrap();
    dh.insert_client(server_sock, Arc::new(GefachClientState::default())).unwrap();

    let conn = Connection::from_socket(client_sock).unwrap();
    let mut eq = conn.new_event_queue::<ClientData>();
    let qh = eq.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut cdata = ClientData::default();

    // Pump both ends until all feedback events (including Done) arrive.
    for _ in 0..8 {
        conn.flush().unwrap();
        display.dispatch_clients(&mut state).unwrap();
        state.after_dispatch();
        display.flush_clients().unwrap();
        eq.dispatch_pending(&mut cdata).unwrap();
        if let Some(guard) = eq.prepare_read() {
            let _ = guard.read();
        }
        eq.dispatch_pending(&mut cdata).unwrap();
        if cdata.saw_done {
            break;
        }
    }

    assert_eq!(cdata.legacy_format_events, 0);
    assert_eq!(cdata.legacy_modifier_events, 0);
    assert_eq!(cdata.main_device.as_deref(), Some(&dev_id.to_ne_bytes()[..]));
    assert_eq!(cdata.tranche_target_device.as_deref(), Some(&dev_id.to_ne_bytes()[..]));
    assert!(cdata.saw_tranche_flags);
    assert!(cdata.saw_tranche_done);
    assert!(cdata.saw_done);

    let table = cdata.table_bytes.expect("format_table received");
    assert_eq!(table.len(), entries.len() * 16);
    assert_eq!(u32::from_ne_bytes(table[0..4].try_into().unwrap()), entries[0].format);
    assert_eq!(u64::from_ne_bytes(table[8..16].try_into().unwrap()), entries[0].modifier);
    assert_eq!(u32::from_ne_bytes(table[16..20].try_into().unwrap()), entries[1].format);
    assert_eq!(u64::from_ne_bytes(table[24..32].try_into().unwrap()), entries[1].modifier);

    let indices = cdata.tranche_formats.expect("tranche_formats received");
    assert_eq!(indices.len(), 4);
    assert_eq!(u16::from_ne_bytes(indices[0..2].try_into().unwrap()), 0);
    assert_eq!(u16::from_ne_bytes(indices[2..4].try_into().unwrap()), 1);
}

fn make_headless_state_with_views(
    specs: &[(&str, &str, usize)],
) -> (
    wayland_server::Display<gefach::state::GefachState>,
    gefach::state::GefachState,
    tempfile::TempDir,
    Vec<u64>,
) {
    use gefach::state::GefachState;
    use gefach::view::View;
    use gefach::wayland::xdg_shell::ToplevelHandle;
    use wayland_server::Display;

    let tmp_cfg = tempfile::tempdir().unwrap();
    let display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state = GefachState::new(
        dh,
        "test-win-d".to_string(),
        None,
        Some(tmp_cfg.path().to_path_buf()),
        false,
    );
    let mut ids = Vec::new();
    for &(app_id, title, ws) in specs {
        let tl = ToplevelHandle::default();
        {
            let mut inner = tl.inner.lock().unwrap();
            inner.app_id = app_id.to_string();
            inner.title = title.to_string();
        }
        let id = state.next_view_id;
        state.next_view_id += 1;
        state.views.push(View::new(id, tl, ws, true));
        ids.push(id);
    }
    (display, state, tmp_cfg, ids)
}

#[test]
fn toggle_show_desktop_minimizes_and_restores_without_closing() {
    let (_display, mut state, _tmp, ids) = make_headless_state_with_views(&[
        ("app-a", "Window A", 0),
        ("app-b", "Window B", 0),
        ("app-c", "Window C", 0),
    ]);
    let (a, b, c) = (ids[0], ids[1], ids[2]);

    // Individually minimize C and focus B.
    state.focus_view(Some(c));
    state.execute_action(&Action::Iconify, Some(c));
    state.focus_view(Some(b));
    assert_eq!(state.active_view_id, Some(b));

    // Win+D minimizes visible windows (A, B) without closing any window.
    state.execute_action(&Action::ToggleShowDesktop, None);
    assert_eq!(state.views.len(), 3);
    assert_eq!(state.active_view_id, None);
    for v in &state.views {
        assert!(v.minimized, "expected view {} minimized", v.id);
        assert!(!v.is_visible_on_workspace(0));
    }

    // Pressing Win+D again restores A and B, keeps individually minimized C minimized, focuses B.
    state.execute_action(&Action::ToggleShowDesktop, None);
    assert_eq!(state.views.len(), 3);
    let va = state.views.iter().find(|v| v.id == a).unwrap();
    let vb = state.views.iter().find(|v| v.id == b).unwrap();
    let vc = state.views.iter().find(|v| v.id == c).unwrap();
    assert!(!va.minimized);
    assert!(!vb.minimized);
    assert!(vc.minimized);
    assert_eq!(state.active_view_id, Some(b));
}

#[test]
fn alt_tab_includes_minimized_and_restores_single_window_after_show_desktop() {
    let (_display, mut state, _tmp, ids) =
        make_headless_state_with_views(&[("app-a", "Window A", 0), ("app-b", "Window B", 0)]);
    let (a, b) = (ids[0], ids[1]);
    state.focus_view(Some(b));

    state.execute_action(&Action::ToggleShowDesktop, None);
    assert_eq!(state.active_view_id, None);

    // First Alt+Tab after Win+D shows BOTH minimized windows and selects index 0 (B).
    state.execute_action(&Action::NextWindow, None);
    let cycle = state.cycle.as_ref().expect("cycle OSD should open for minimized windows");
    let cycle_ids: Vec<u64> = cycle.entries.iter().map(|e| e.view_id).collect();
    assert_eq!(cycle_ids, vec![b, a]);
    assert!(cycle.entries.iter().all(|e| e.label.contains("[minimized]")));
    assert_eq!(cycle.selected, 0);
    assert_eq!(cycle.selected_view_id(), Some(b));

    // Step forward to A and activate it: only A is restored, B stays minimized.
    state.execute_action(&Action::NextWindow, None);
    let selected = state.cycle.take().unwrap().selected_view_id().unwrap();
    assert_eq!(selected, a);
    state.activate_view(selected);

    let va = state.views.iter().find(|v| v.id == a).unwrap();
    let vb = state.views.iter().find(|v| v.id == b).unwrap();
    assert!(!va.minimized);
    assert!(va.is_visible_on_workspace(0));
    assert!(vb.minimized);
    assert_eq!(state.active_view_id, Some(a));

    // Alt+Tab again still includes both A (active) and B (minimized), selecting B at index 1.
    state.execute_action(&Action::NextWindow, None);
    let cycle2 = state.cycle.as_ref().expect("cycle OSD should open");
    let cycle2_ids: Vec<u64> = cycle2.entries.iter().map(|e| e.view_id).collect();
    assert_eq!(cycle2_ids, vec![a, b]);
    assert_eq!(cycle2.selected, 1);
    assert_eq!(cycle2.selected_view_id(), Some(b));
}

#[test]
fn single_minimized_window_and_new_window_after_show_desktop() {
    use gefach::view::View;
    use gefach::wayland::xdg_shell::ToplevelHandle;

    let (_display, mut state, _tmp, ids) =
        make_headless_state_with_views(&[("foot", "Terminal", 0)]);
    let a = ids[0];

    state.focus_view(Some(a));
    state.execute_action(&Action::Iconify, Some(a));
    assert!(state.views[0].minimized);

    // Alt+Tab opens with the single minimized window selected at index 0.
    state.execute_action(&Action::NextWindow, None);
    let cycle = state.cycle.as_ref().expect("single minimized window should appear in Alt+Tab");
    assert_eq!(cycle.entries.len(), 1);
    assert_eq!(cycle.selected, 0);
    assert_eq!(cycle.selected_view_id(), Some(a));
    state.cycle = None;

    // Immediate switch restores and focuses A.
    state.execute_action(&Action::NextWindowImmediate, None);
    assert!(!state.views[0].minimized);
    assert_eq!(state.active_view_id, Some(a));

    // After Win+D, opening a new window D makes D immediately visible while A stays minimized.
    state.execute_action(&Action::ToggleShowDesktop, None);
    assert!(state.views[0].minimized);

    let tl_d = ToplevelHandle::default();
    {
        let mut inner = tl_d.inner.lock().unwrap();
        inner.app_id = "new-app".to_string();
        inner.title = "New Window".to_string();
    }
    let d = state.next_view_id;
    state.next_view_id += 1;
    state.views.push(View::new(d, tl_d, 0, true));
    state.focus_view(Some(d));

    let va = state.views.iter().find(|v| v.id == a).unwrap();
    let vd = state.views.iter().find(|v| v.id == d).unwrap();
    assert!(va.minimized);
    assert!(!vd.minimized);
    assert!(vd.is_visible_on_workspace(0));

    state.execute_action(&Action::NextWindow, None);
    let cycle_ids: Vec<u64> =
        state.cycle.as_ref().unwrap().entries.iter().map(|e| e.view_id).collect();
    assert_eq!(cycle_ids, vec![d, a]);
}

#[test]
fn client_list_combined_menu_targets_and_restores_minimized_window() {
    use gefach::menu::MenuItem;

    let (_display, mut state, _tmp, ids) =
        make_headless_state_with_views(&[("app-a", "Alpha", 0), ("app-b", "Beta", 0)]);
    let a = ids[0];
    state.focus_view(Some(a));
    state.execute_action(&Action::ToggleShowDesktop, None);
    assert!(state.views.iter().find(|v| v.id == a).unwrap().minimized);

    state.open_menu_by_id("client-list-combined-menu", true, None);
    let menu = state.open_menu.take().expect("client-list-combined-menu opened");
    let item_a = menu
        .items
        .into_iter()
        .find_map(|item| match item {
            MenuItem::Action {
                label,
                actions,
                target_view_id,
            } if target_view_id == Some(a) => Some((label, actions, target_view_id)),
            _ => None,
        })
        .expect("entry for window A with target_view_id=Some(a)");

    assert!(item_a.0.contains("[minimized]"));
    for act in item_a.1 {
        state.execute_action(&act, item_a.2);
    }

    let va = state.views.iter().find(|v| v.id == a).unwrap();
    assert!(!va.minimized);
    assert!(va.is_visible_on_workspace(0));
    assert_eq!(state.active_view_id, Some(a));
    assert_eq!(state.views.last().map(|v| v.id), Some(a));
}

#[test]
fn firefox_subsurface_empty_input_region_passes_clicks_to_parent() {
    use std::os::unix::io::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use gefach::input::{ButtonState, InputEvent, handle_input_event};
    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::state::{GefachClientState, GefachState};
    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm, wl_shm_pool,
        wl_subcompositor, wl_subsurface, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_server::Display;

    #[derive(Default)]
    struct CData {
        compositor: Option<wl_compositor::WlCompositor>,
        subcompositor: Option<wl_subcompositor::WlSubcompositor>,
        shm: Option<wl_shm::WlShm>,
        wm_base: Option<xdg_wm_base::XdgWmBase>,
        seat: Option<wl_seat::WlSeat>,
        pointer: Option<wl_pointer::WlPointer>,
        enter_surfaces: Vec<wayland_client::backend::ObjectId>,
        buttons: Vec<(u32, wl_pointer::ButtonState)>,
        frames: usize,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for CData {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => {
                        state.compositor = Some(reg.bind(name, version.min(6), qh, ()));
                    }
                    "wl_subcompositor" => {
                        state.subcompositor = Some(reg.bind(name, 1, qh, ()));
                    }
                    "wl_shm" => {
                        state.shm = Some(reg.bind(name, version.min(2), qh, ()));
                    }
                    "xdg_wm_base" => {
                        state.wm_base = Some(reg.bind(name, version.min(5), qh, ()));
                    }
                    "wl_seat" => {
                        let seat: wl_seat::WlSeat = reg.bind(name, version.min(8), qh, ());
                        state.pointer = Some(seat.get_pointer(qh, ()));
                        state.seat = Some(seat);
                    }
                    _ => {}
                }
            }
        }
    }

    impl Dispatch<wl_compositor::WlCompositor, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_subcompositor::WlSubcompositor, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_subcompositor::WlSubcompositor,
            _: wl_subcompositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_subsurface::WlSubsurface, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_subsurface::WlSubsurface,
            _: wl_subsurface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_region::WlRegion, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_region::WlRegion,
            _: wl_region::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_buffer::WlBuffer, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_buffer::WlBuffer,
            _: wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for CData {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for CData {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for CData {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_seat::WlSeat, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_seat::WlSeat,
            _: wl_seat::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_pointer::WlPointer, ()> for CData {
        fn event(
            state: &mut Self,
            _: &wl_pointer::WlPointer,
            ev: wl_pointer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match ev {
                wl_pointer::Event::Enter {
                    surface,
                    ..
                } => {
                    state.enter_surfaces.push(surface.id());
                }
                wl_pointer::Event::Button {
                    button,
                    state: WEnum::Value(st),
                    ..
                } => {
                    state.buttons.push((button, st));
                }
                wl_pointer::Event::Frame => {
                    state.frames += 1;
                }
                _ => {}
            }
        }
    }

    let pump = |conn: &Connection,
                display: &mut Display<GefachState>,
                state: &mut GefachState,
                eq: &mut wayland_client::EventQueue<CData>,
                cdata: &mut CData| {
        for _ in 0..4 {
            conn.flush().unwrap();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            display.flush_clients().unwrap();
            eq.dispatch_pending(cdata).unwrap();
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            eq.dispatch_pending(cdata).unwrap();
        }
    };

    let tmp_cfg = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let mut dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "test-firefox-clicks".to_string(),
        None,
        Some(tmp_cfg.path().to_path_buf()),
        false,
    );
    let mode = OutputModeInfo {
        width: 1280,
        height: 720,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "TEST-1".to_string(),
        "test".to_string(),
        (320, 180),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((0, 0)),
        Transform::Normal,
        1.0,
        true,
    ));
    state.refresh_outputs_and_notify();

    let (server_sock, client_sock) = UnixStream::pair().unwrap();
    dh.insert_client(server_sock, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(client_sock).unwrap();
    let mut eq = conn.new_event_queue::<CData>();
    let qh = eq.handle();
    let _reg = conn.display().get_registry(&qh, ());
    let mut cdata = CData::default();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    let comp = cdata.compositor.clone().unwrap();
    let subcomp = cdata.subcompositor.clone().unwrap();
    let shm = cdata.shm.clone().unwrap();
    let wm = cdata.wm_base.clone().unwrap();

    // Create a shared 400x300 SHM buffer.
    let (w, h) = (400i32, 300i32);
    let stride = w * 4;
    let size = (stride * h) as usize;
    let shm_file = tempfile::tempfile().unwrap();
    shm_file.set_len(size as u64).unwrap();
    let pool = shm.create_pool(shm_file.as_fd(), size as i32, &qh, ());
    let buf = pool.create_buffer(0, w, h, stride, wl_shm::Format::Argb8888, &qh, ());

    // Parent GTK3-style xdg_toplevel surface.
    let parent = comp.create_surface(&qh, ());
    let xdg_surf = wm.get_xdg_surface(&parent, &qh, ());
    let _toplevel = xdg_surf.get_toplevel(&qh, ());
    xdg_surf.set_window_geometry(0, 0, w, h);
    parent.attach(Some(&buf), 0, 0);
    parent.commit();

    // Child WebRender-style subsurface with EMPTY input region destroyed BEFORE commit.
    let child = comp.create_surface(&qh, ());
    let _sub = subcomp.get_subsurface(&child, &parent, &qh, ());
    let empty_region = comp.create_region(&qh, ());
    child.set_input_region(Some(&empty_region));
    empty_region.destroy();
    child.attach(Some(&buf), 0, 0);
    child.commit();
    parent.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    let view_loc = state.views[0].location;
    let server_parent_wl = state.views[0].toplevel.wl_surface();
    let server_child_wl = gefach::wayland::compositor::SurfaceData::of(&server_parent_wl)
        .unwrap()
        .inner
        .lock()
        .unwrap()
        .subsurfaces[0]
        .clone();

    // Move cursor into client area and click.
    let cx = (view_loc.x + 100) as f64 / 1280.0;
    let cy = (view_loc.y + 100) as f64 / 720.0;
    handle_input_event(
        &mut state,
        InputEvent::PointerMotionAbsolute {
            norm_x: cx,
            norm_y: cy,
            time_msec: 10,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Pressed,
            time_msec: 11,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Released,
            time_msec: 12,
        },
    );
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    assert_eq!(
        cdata.enter_surfaces,
        vec![parent.id()],
        "click must reach parent surface, not WebRender subsurface"
    );
    assert_eq!(
        cdata.buttons,
        vec![(0x110, wl_pointer::ButtonState::Pressed), (0x110, wl_pointer::ButtonState::Released),]
    );
    assert!(cdata.frames >= 3);

    // Non-empty input region with a subtracted hole: hole passes through to parent, rest hits child.
    let hole_region = comp.create_region(&qh, ());
    hole_region.add(0, 0, w, h);
    hole_region.subtract(50, 50, 100, 100);
    child.set_input_region(Some(&hole_region));
    hole_region.destroy();
    child.commit();
    parent.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    let hit_hole = state
        .surface_under(Point::from(((view_loc.x + 100) as f64, (view_loc.y + 100) as f64)))
        .map(|(s, _)| s);
    let hit_solid = state
        .surface_under(Point::from(((view_loc.x + 250) as f64, (view_loc.y + 200) as f64)))
        .map(|(s, _)| s);
    assert_eq!(hit_hole, Some(server_parent_wl.clone()));
    assert_eq!(hit_solid, Some(server_child_wl.clone()));

    // set_input_region(None) resets subsurface to accept input everywhere again.
    child.set_input_region(None);
    child.commit();
    parent.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    let hit_reset = state
        .surface_under(Point::from(((view_loc.x + 100) as f64, (view_loc.y + 100) as f64)))
        .map(|(s, _)| s);
    assert_eq!(hit_reset, Some(server_child_wl));

    // GTK toplevel buffer smaller than xdg window geometry, render subsurface
    // refuses input. The click must still enter the parent surface.
    let tiny = pool.create_buffer(0, 1, 1, 4, wl_shm::Format::Argb8888, &qh, ());
    xdg_surf.set_window_geometry(0, 0, w, h);
    parent.attach(Some(&tiny), 0, 0);
    parent.commit();
    let empty_again = comp.create_region(&qh, ());
    child.set_input_region(Some(&empty_again));
    empty_again.destroy();
    child.commit();
    parent.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    let hit_tiny = state
        .surface_under(Point::from(((view_loc.x + 100) as f64, (view_loc.y + 100) as f64)))
        .map(|(s, _)| s);
    assert_eq!(
        hit_tiny,
        Some(server_parent_wl.clone()),
        "tiny toplevel buffer must still hit the parent"
    );

    cdata.enter_surfaces.clear();
    cdata.buttons.clear();
    handle_input_event(
        &mut state,
        InputEvent::PointerMotionAbsolute {
            norm_x: cx,
            norm_y: cy,
            time_msec: 20,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Pressed,
            time_msec: 21,
        },
    );
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    assert!(
        cdata.enter_surfaces.is_empty() || cdata.enter_surfaces == vec![parent.id()],
        "unexpected pointer enter: {:?}",
        cdata.enter_surfaces
    );
    assert_eq!(cdata.buttons, vec![(0x110, wl_pointer::ButtonState::Pressed)]);
}

#[test]
fn decoration_no_disables_titlebar_without_client_csd() {
    use gefach::config::DecorationMode;

    let mut rc = RcXml::default();
    rc.merge_xml(r#"<gefach_config><core><decoration>no</decoration></core></gefach_config>"#)
        .unwrap();
    assert_eq!(rc.decoration, DecorationMode::None);
    assert!(!rc.decoration.draw_ssd());

    rc.merge_xml(r#"<gefach_config><core><decoration>client</decoration></core></gefach_config>"#)
        .unwrap();
    assert_eq!(rc.decoration, DecorationMode::Client);

    rc.merge_xml(r#"<gefach_config><core><decoration>none</decoration></core></gefach_config>"#)
        .unwrap();
    assert_eq!(rc.decoration, DecorationMode::None);
}

#[test]
fn xdg_popup_anchor_gravity_hit_test_and_click_delivery() {
    use std::os::unix::io::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use gefach::input::{ButtonState, InputEvent, handle_input_event};
    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::state::{GefachClientState, GefachState};
    use gefach::wayland::xdg_shell::PositionerState;
    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
    use wayland_protocols::xdg::shell::client::{
        xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base,
    };
    use wayland_protocols::xdg::shell::server::xdg_positioner::{Anchor, Gravity};
    use wayland_server::Display;

    // Verify PositionerState anchor/gravity math directly.
    let pos = PositionerState {
        size: (120, 80),
        anchor_rect: (200, 100, 50, 30),
        offset: (4, -2),
        anchor: Anchor::BottomRight,
        gravity: Gravity::BottomLeft,
        constraint_adjustment: 0,
    };
    // Anchor point = (250, 130); BottomLeft gravity -> (250 - 120, 130) = (130, 130); + offset -> (134, 128).
    assert_eq!(pos.get_geometry(), Rectangle::new(Point::new(134, 128), Size::new(120, 80)));

    #[derive(Default)]
    struct CData {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        wm_base: Option<xdg_wm_base::XdgWmBase>,
        seat: Option<wl_seat::WlSeat>,
        pointer: Option<wl_pointer::WlPointer>,
        enter_surfaces: Vec<wayland_client::backend::ObjectId>,
        buttons: Vec<(u32, wl_pointer::ButtonState)>,
        popup_done: bool,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for CData {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => {
                        state.compositor = Some(reg.bind(name, version.min(6), qh, ()))
                    }
                    "wl_shm" => state.shm = Some(reg.bind(name, version.min(2), qh, ())),
                    "xdg_wm_base" => state.wm_base = Some(reg.bind(name, version.min(5), qh, ())),
                    "wl_seat" => {
                        let seat: wl_seat::WlSeat = reg.bind(name, version.min(8), qh, ());
                        state.pointer = Some(seat.get_pointer(qh, ()));
                        state.seat = Some(seat);
                    }
                    _ => {}
                }
            }
        }
    }

    impl Dispatch<wl_compositor::WlCompositor, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_buffer::WlBuffer, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_buffer::WlBuffer,
            _: wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for CData {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_positioner::XdgPositioner, ()> for CData {
        fn event(
            _: &mut Self,
            _: &xdg_positioner::XdgPositioner,
            _: xdg_positioner::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for CData {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for CData {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<xdg_popup::XdgPopup, ()> for CData {
        fn event(
            state: &mut Self,
            _: &xdg_popup::XdgPopup,
            ev: xdg_popup::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_popup::Event::PopupDone = ev {
                state.popup_done = true;
            }
        }
    }
    impl Dispatch<wl_seat::WlSeat, ()> for CData {
        fn event(
            _: &mut Self,
            _: &wl_seat::WlSeat,
            _: wl_seat::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_pointer::WlPointer, ()> for CData {
        fn event(
            state: &mut Self,
            _: &wl_pointer::WlPointer,
            ev: wl_pointer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match ev {
                wl_pointer::Event::Enter {
                    surface,
                    ..
                } => state.enter_surfaces.push(surface.id()),
                wl_pointer::Event::Button {
                    button,
                    state: WEnum::Value(st),
                    ..
                } => state.buttons.push((button, st)),
                _ => {}
            }
        }
    }

    let pump = |conn: &Connection,
                display: &mut Display<GefachState>,
                state: &mut GefachState,
                eq: &mut wayland_client::EventQueue<CData>,
                cdata: &mut CData| {
        for _ in 0..4 {
            conn.flush().unwrap();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            display.flush_clients().unwrap();
            eq.dispatch_pending(cdata).unwrap();
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            eq.dispatch_pending(cdata).unwrap();
        }
    };

    let tmp_cfg = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let mut dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "test-popup".to_string(),
        None,
        Some(tmp_cfg.path().to_path_buf()),
        false,
    );
    let mode = OutputModeInfo {
        width: 1280,
        height: 720,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "TEST-1".to_string(),
        "test".to_string(),
        (320, 180),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((0, 0)),
        Transform::Normal,
        1.0,
        true,
    ));
    state.refresh_outputs_and_notify();

    let (server_sock, client_sock) = UnixStream::pair().unwrap();
    dh.insert_client(server_sock, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(client_sock).unwrap();
    let mut eq = conn.new_event_queue::<CData>();
    let qh = eq.handle();
    let _reg = conn.display().get_registry(&qh, ());
    let mut cdata = CData::default();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    let comp = cdata.compositor.clone().unwrap();
    let shm = cdata.shm.clone().unwrap();
    let wm = cdata.wm_base.clone().unwrap();
    let seat = cdata.seat.clone().unwrap();

    let shm_file = tempfile::tempfile().unwrap();
    shm_file.set_len((400 * 300 * 4) as u64).unwrap();
    let pool = shm.create_pool(shm_file.as_fd(), 400 * 300 * 4, &qh, ());
    let parent_buf = pool.create_buffer(0, 400, 300, 400 * 4, wl_shm::Format::Argb8888, &qh, ());
    let popup_buf = pool.create_buffer(0, 120, 80, 120 * 4, wl_shm::Format::Argb8888, &qh, ());

    let parent = comp.create_surface(&qh, ());
    let parent_xdg = wm.get_xdg_surface(&parent, &qh, ());
    let _tl = parent_xdg.get_toplevel(&qh, ());
    parent_xdg.set_window_geometry(0, 0, 400, 300);
    parent.attach(Some(&parent_buf), 0, 0);
    parent.commit();

    let positioner = wm.create_positioner(&qh, ());
    positioner.set_size(120, 80);
    positioner.set_anchor_rect(200, 100, 50, 30);
    positioner.set_anchor(xdg_positioner::Anchor::BottomRight);
    positioner.set_gravity(xdg_positioner::Gravity::BottomLeft);

    let popup_surf = comp.create_surface(&qh, ());
    let popup_xdg = wm.get_xdg_surface(&popup_surf, &qh, ());
    let popup = popup_xdg.get_popup(Some(&parent_xdg), &positioner, &qh, ());
    popup.grab(&seat, 1);
    popup_surf.attach(Some(&popup_buf), 0, 0);
    popup_surf.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    let view_loc = state.views[0].location;
    let expected_popup_loc: Point<i32, gefach::types::Logical> =
        Point::new(view_loc.x + 130, view_loc.y + 130);
    let server_popup_wl = state.xdg_shell_state.popups[0].wl_surface.clone();
    assert_eq!(
        state.xdg_shell_state.popups[0].geometry,
        Rectangle::new(Point::new(130, 130), Size::new(120, 80))
    );
    assert_eq!(
        state
            .surface_under(Point::from((
                (expected_popup_loc.x + 20) as f64,
                (expected_popup_loc.y + 20) as f64
            )))
            .map(|(s, _)| s),
        Some(server_popup_wl)
    );

    // Move and click inside popup.
    let px = (expected_popup_loc.x + 20) as f64 / 1280.0;
    let py = (expected_popup_loc.y + 20) as f64 / 720.0;
    handle_input_event(
        &mut state,
        InputEvent::PointerMotionAbsolute {
            norm_x: px,
            norm_y: py,
            time_msec: 20,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Pressed,
            time_msec: 21,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Released,
            time_msec: 22,
        },
    );
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    assert_eq!(cdata.enter_surfaces.last(), Some(&popup_surf.id()));
    assert_eq!(
        cdata.buttons,
        vec![(0x110, wl_pointer::ButtonState::Pressed), (0x110, wl_pointer::ButtonState::Released),]
    );
    assert!(!cdata.popup_done);

    // Click outside popup -> dismisses grabbed popup with PopupDone.
    let ox = 10.0 / 1280.0;
    let oy = 10.0 / 720.0;
    handle_input_event(
        &mut state,
        InputEvent::PointerMotionAbsolute {
            norm_x: ox,
            norm_y: oy,
            time_msec: 30,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Pressed,
            time_msec: 31,
        },
    );
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    assert!(cdata.popup_done);
}

#[test]
fn window_switcher_osd_config_parsing_and_output_filtering() {
    use gefach::config::rcxml::WindowSwitcherOutputFilter;
    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::render::{RenderItem, collect_output_render_items};

    // 1. Config parsing variants
    let mut rc = RcXml::default();
    rc.merge_xml(
        r#"<gefach_config><windowSwitcher><osd show="no" /></windowSwitcher></gefach_config>"#,
    )
    .unwrap();
    assert!(!rc.switcher_osd_show);

    let mut rc = RcXml::default();
    rc.merge_xml(r#"<gefach_config><windowSwitcher><osd output="focused" /></windowSwitcher></gefach_config>"#).unwrap();
    assert!(rc.switcher_osd_show);
    assert_eq!(rc.switcher_output_filter, WindowSwitcherOutputFilter::Focused);

    let mut rc = RcXml::default();
    rc.merge_xml(r#"<gefach_config><windowSwitcher><osd output="cursor" /></windowSwitcher></gefach_config>"#).unwrap();
    assert_eq!(rc.switcher_output_filter, WindowSwitcherOutputFilter::Cursor);

    let mut rc = RcXml::default();
    rc.merge_xml(r#"<gefach_config><windowSwitcher><osd output="primary" /></windowSwitcher></gefach_config>"#).unwrap();
    assert_eq!(rc.switcher_output_filter, WindowSwitcherOutputFilter::Primary);

    let mut rc = RcXml::default();
    rc.merge_xml(r#"<gefach_config><windowSwitcher><osd output="HDMI-A-1" /></windowSwitcher></gefach_config>"#).unwrap();
    assert_eq!(
        rc.switcher_output_filter,
        WindowSwitcherOutputFilter::Named("HDMI-A-1".to_string())
    );

    let mut rc = RcXml::default();
    rc.merge_xml(r#"<gefach_config><windowSwitcher><osd><show>no</show><output>cursor</output></osd></windowSwitcher></gefach_config>"#).unwrap();
    assert!(!rc.switcher_osd_show);
    assert_eq!(rc.switcher_output_filter, WindowSwitcherOutputFilter::Cursor);

    let mut rc = RcXml::default();
    rc.merge_xml(r#"<gefach_config><windowSwitcher show="no" /></gefach_config>"#).unwrap();
    assert!(!rc.switcher_osd_show);

    let mut rc = RcXml::default();
    rc.merge_xml(
        r#"<gefach_config><theme><font name="Iosevka" size="24" /></theme>
           <windowSwitcher><osd fontSize="18" /></windowSwitcher></gefach_config>"#,
    )
    .unwrap();
    assert_eq!(rc.switcher_osd_font_size, Some(18.0));
    assert_eq!(rc.switcher_osd_font_px(), 18.0);
    assert!((rc.font_osd.size - 24.0).abs() < 0.1);

    // 2. Multi-monitor render filtering
    let (_display, mut state, _tmp, ids) =
        make_headless_state_with_views(&[("app-a", "Window A", 0), ("app-b", "Window B", 0)]);
    let dh = state.display_handle.clone();
    let mode = OutputModeInfo {
        width: 1280,
        height: 720,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "DP-1".to_string(),
        "primary".to_string(),
        (320, 180),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((0, 0)),
        Transform::Normal,
        1.0,
        true,
    ));
    state.outputs.push(OutputState::new(
        &dh,
        "HDMI-A-1".to_string(),
        "secondary".to_string(),
        (320, 180),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((1280, 0)),
        Transform::Normal,
        1.0,
        false,
    ));
    // Place active view B on secondary monitor (HDMI-A-1) and cursor on primary (DP-1).
    let b = ids[1];
    state.views.iter_mut().find(|v| v.id == b).unwrap().location = Point::from((1400, 100));
    state.focus_view(Some(b));
    state.cursor_pos = Point::from((100.0, 100.0));
    // Keep views minimized so SSD titlebars aren't emitted; also check exact OSD buffer ID.
    for v in &mut state.views {
        v.minimized = true;
    }

    state.execute_action(&Action::NextWindow, None);
    let osd_buf_id = state.cycle.as_ref().unwrap().osd_buffer.as_ref().unwrap().0.id;

    let has_osd = |st: &mut gefach::state::GefachState, out: &str| -> bool {
        collect_output_render_items(st, out, false).iter().any(|item| match item {
            RenderItem::Pixel {
                buffer,
                ..
            } => buffer.id == osd_buf_id,
            _ => false,
        })
    };

    // show = false -> neither monitor
    state.rc.switcher_osd_show = false;
    state.rc.switcher_output_filter = WindowSwitcherOutputFilter::All;
    assert!(!has_osd(&mut state, "DP-1"));
    assert!(!has_osd(&mut state, "HDMI-A-1"));

    // All -> both monitors
    state.rc.switcher_osd_show = true;
    state.rc.switcher_output_filter = WindowSwitcherOutputFilter::All;
    assert!(has_osd(&mut state, "DP-1"));
    assert!(has_osd(&mut state, "HDMI-A-1"));

    // Focused follows keyboard focus. preview moves it to the highlighted window,
    // which is A at 0,0 on DP-1 (B was focused, so the first step selects A).
    state.rc.switcher_output_filter = WindowSwitcherOutputFilter::Focused;
    assert!(has_osd(&mut state, "DP-1"));
    assert!(!has_osd(&mut state, "HDMI-A-1"));

    // Cursor -> only DP-1 (where cursor at 100,100 lives)
    state.rc.switcher_output_filter = WindowSwitcherOutputFilter::Cursor;
    assert!(has_osd(&mut state, "DP-1"));
    assert!(!has_osd(&mut state, "HDMI-A-1"));

    // Primary -> only DP-1
    state.rc.switcher_output_filter = WindowSwitcherOutputFilter::Primary;
    assert!(has_osd(&mut state, "DP-1"));
    assert!(!has_osd(&mut state, "HDMI-A-1"));

    // Named("HDMI-A-1") -> only HDMI-A-1
    state.rc.switcher_output_filter = WindowSwitcherOutputFilter::Named("HDMI-A-1".to_string());
    assert!(!has_osd(&mut state, "DP-1"));
    assert!(has_osd(&mut state, "HDMI-A-1"));
}

fn tap_key(state: &mut gefach::state::GefachState, keycode: u32, pressed: bool) {
    use gefach::input::{InputEvent, KeyState, handle_input_event};
    handle_input_event(
        state,
        InputEvent::Keyboard {
            keycode,
            state: if pressed {
                KeyState::Pressed
            } else {
                KeyState::Released
            },
            time_msec: 1,
        },
    );
}

fn chord(state: &mut gefach::state::GefachState, first: u32, second: u32) {
    tap_key(state, first, true);
    tap_key(state, second, true);
    tap_key(state, second, false);
    tap_key(state, first, false);
}

#[test]
fn alt_shift_switches_us_ru_once_per_gesture() {
    let (_display, mut state, _tmp, _ids) = make_headless_state_with_views(&[]);
    state
        .rc
        .merge_xml(
            r#"<gefach_config><keyboard>
            <layouts>
              <layout code="us" short="US" name="English (US)" />
              <layout code="ru" short="RU" name="Russian" />
            </layouts>
            <default/>
            <keybind key="A-Shift"><action name="NextLayout"/></keybind>
            </keyboard></gefach_config>"#,
        )
        .unwrap();
    state.seat.keyboard.reload_keymap("us,ru");
    state.active_layout_index = 0;
    state.seat.keyboard.set_layout(0, 1);

    let alt = 56u32;
    let shift = 42u32;
    chord(&mut state, alt, shift);
    assert_eq!(state.active_layout_index, 1, "Alt then Shift switches once");
    chord(&mut state, shift, alt);
    assert_eq!(state.active_layout_index, 0, "Shift then Alt on the Russian group switches once");

    tap_key(&mut state, alt, true);
    tap_key(&mut state, alt, true);
    tap_key(&mut state, shift, true);
    tap_key(&mut state, shift, false);
    tap_key(&mut state, alt, false);
    assert_eq!(state.active_layout_index, 1, "a repeated Alt press still switches once");
}

#[test]
fn super_tab_holds_switcher_until_super_release() {
    use gefach::render::{RenderItem, collect_output_render_items};

    let (_display, mut state, _tmp, ids) =
        make_headless_state_with_views(&[("app-a", "Window A", 0), ("app-b", "Window B", 0)]);
    state
        .rc
        .merge_xml(
            r#"<gefach_config><keyboard>
            <default/>
            <keybind key="W-Tab"><action name="NextWindow"/></keybind>
            <keybind key="A-Tab"><action name="NextWindow"/></keybind>
            </keyboard>
            <windowSwitcher><osd output="cursor" /></windowSwitcher>
            </gefach_config>"#,
        )
        .unwrap();

    let dh = state.display_handle.clone();
    let mode = gefach::output::OutputModeInfo {
        width: 800,
        height: 600,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(gefach::output::OutputState::new(
        &dh,
        "DP-1".into(),
        "primary".into(),
        (300, 170),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((0, 0)),
        Transform::Normal,
        1.0,
        true,
    ));
    state.outputs.push(gefach::output::OutputState::new(
        &dh,
        "HDMI-A-1".into(),
        "secondary".into(),
        (300, 170),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((800, 0)),
        Transform::Normal,
        1.0,
        false,
    ));
    state.views.iter_mut().find(|v| v.id == ids[1]).unwrap().location = Point::from((900, 40));
    state.views.iter_mut().find(|v| v.id == ids[1]).unwrap().placed = true;
    state.focus_view(Some(ids[0]));
    state.cursor_pos = Point::from((100.0, 100.0));

    let super_l = 125u32;
    let tab = 15u32;
    tap_key(&mut state, super_l, true);
    tap_key(&mut state, tab, true);
    tap_key(&mut state, tab, false);
    assert!(state.cycle.is_some(), "Super+Tab stays open after Tab is released");
    let osd_id = state.cycle.as_ref().unwrap().osd_buffer.as_ref().unwrap().0.id;
    let osd_on = |st: &mut gefach::state::GefachState, name: &str| {
        collect_output_render_items(st, name, false).iter().any(|item| match item {
            RenderItem::Pixel {
                buffer,
                ..
            } => buffer.id == osd_id,
            _ => false,
        })
    };
    let outline_on_other = collect_output_render_items(&mut state, "HDMI-A-1", false)
        .iter()
        .any(|item| matches!(item, RenderItem::Solid { .. }));
    assert!(osd_on(&mut state, "DP-1"), "cursor output shows the switcher OSD");
    assert!(!osd_on(&mut state, "HDMI-A-1"), "cursor filter hides the OSD on the other monitor");
    assert!(outline_on_other, "the other monitor outlines the selected window");
    tap_key(&mut state, super_l, false);
    assert!(state.cycle.is_none(), "releasing Super commits the switcher");

    let alt = 56u32;
    tap_key(&mut state, alt, true);
    tap_key(&mut state, tab, true);
    tap_key(&mut state, tab, false);
    assert!(state.cycle.is_some(), "Alt+Tab stays open after Tab is released");
    tap_key(&mut state, alt, false);
    assert!(state.cycle.is_none(), "releasing Alt commits the switcher");
}

#[test]
fn window_switcher_order_preview_unshade_and_thumbnail_style() {
    use gefach::config::rcxml::{WindowSwitcherOrder, WindowSwitcherOsdStyle};

    let mut rc = RcXml::default();
    rc.merge_xml(
        r#"<gefach_config><windowSwitcher preview="no" unshade="no" order="age">
            <osd style="thumbnail" />
           </windowSwitcher></gefach_config>"#,
    )
    .unwrap();
    assert!(!rc.switcher_preview);
    assert!(!rc.switcher_unshade);
    assert_eq!(rc.switcher_order, WindowSwitcherOrder::Age);
    assert_eq!(rc.switcher_osd_style, WindowSwitcherOsdStyle::Thumbnail);
    rc.merge_xml(
        r#"<gefach_config><windowSwitcher>
            <preview>yes</preview><unshade>yes</unshade><order>focus</order>
           </windowSwitcher></gefach_config>"#,
    )
    .unwrap();
    assert!(rc.switcher_preview);
    assert!(rc.switcher_unshade);
    assert_eq!(rc.switcher_order, WindowSwitcherOrder::Focus);

    let (_display, mut state, _tmp, ids) = make_headless_state_with_views(&[
        ("app-a", "Window A", 0),
        ("app-b", "Window B", 0),
        ("app-c", "Window C", 0),
    ]);
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    state.focus_view(Some(c));
    state.focus_view(Some(a));
    state.rc.switcher_preview = false;
    state.rc.switcher_unshade = false;

    state.rc.switcher_order = WindowSwitcherOrder::Focus;
    state.execute_action(&Action::NextWindow, None);
    let focus_ids: Vec<u64> =
        state.cycle.as_ref().unwrap().entries.iter().map(|e| e.view_id).collect();
    assert_eq!(focus_ids, vec![a, c, b]);
    assert_eq!(state.cycle.as_ref().unwrap().selected_view_id(), Some(c));
    assert!(state.cycle.as_ref().unwrap().thumbs.is_empty());
    let order_before: Vec<u64> = state.views.iter().map(|v| v.id).collect();
    assert_eq!(order_before, vec![a, b, c], "preview=no does not raise the highlighted window");
    state.dismiss_switcher(true);

    state.rc.switcher_order = WindowSwitcherOrder::Age;
    state.execute_action(&Action::NextWindow, None);
    let age_ids: Vec<u64> =
        state.cycle.as_ref().unwrap().entries.iter().map(|e| e.view_id).collect();
    assert_eq!(age_ids, vec![a, b, c]);
    assert_eq!(state.cycle.as_ref().unwrap().selected_view_id(), Some(b));
    state.dismiss_switcher(true);

    state.rc.switcher_order = WindowSwitcherOrder::Focus;
    state.rc.switcher_osd_style = WindowSwitcherOsdStyle::Thumbnail;
    state.execute_action(&Action::NextWindow, None);
    let cycle = state.cycle.as_ref().unwrap();
    assert_eq!(cycle.thumbs.len(), cycle.entries.len());
    assert!(cycle.thumbs.iter().all(|slot| slot.rect.size.w > 0 && slot.rect.size.h > 0));
    state.dismiss_switcher(true);
    state.rc.switcher_osd_style = WindowSwitcherOsdStyle::Classic;

    state.views.iter_mut().find(|v| v.id == a).unwrap().shaded = true;
    state.rc.switcher_unshade = true;
    state.rc.switcher_preview = false;
    state.execute_action(&Action::NextWindow, None);
    // Focus order starts on the previously focused window, so force the shaded one.
    {
        let cycle = state.cycle.as_mut().unwrap();
        cycle.selected = cycle.entries.iter().position(|e| e.view_id == a).unwrap();
    }
    state.sync_switcher_visuals();
    assert!(!state.views.iter().find(|v| v.id == a).unwrap().shaded);
    state.dismiss_switcher(true);
    assert!(state.views.iter().find(|v| v.id == a).unwrap().shaded);

    state.execute_action(&Action::NextWindow, None);
    {
        let cycle = state.cycle.as_mut().unwrap();
        cycle.selected = cycle.entries.iter().position(|e| e.view_id == a).unwrap();
    }
    state.sync_switcher_visuals();
    state.commit_switcher();
    assert!(!state.views.iter().find(|v| v.id == a).unwrap().shaded);
    assert_eq!(state.active_view_id, Some(a));

    state.views.iter_mut().find(|v| v.id == b).unwrap().minimized = true;
    state.rc.switcher_preview = true;
    state.rc.switcher_unshade = false;
    state.focus_view(Some(a));
    let order_before: Vec<u64> = state.views.iter().map(|v| v.id).collect();
    state.execute_action(&Action::NextWindow, None);
    {
        let cycle = state.cycle.as_mut().unwrap();
        cycle.selected = cycle.entries.iter().position(|e| e.view_id == b).unwrap();
    }
    state.sync_switcher_visuals();
    assert!(!state.views.iter().find(|v| v.id == b).unwrap().minimized);
    assert_eq!(state.views.last().map(|v| v.id), Some(b));
    state.dismiss_switcher(true);
    assert!(state.views.iter().find(|v| v.id == b).unwrap().minimized);
    let order_after: Vec<u64> = state.views.iter().map(|v| v.id).collect();
    assert_eq!(order_after, order_before);
    assert_eq!(state.active_view_id, Some(a));
}

#[test]
fn classic_osd_draws_app_icon_and_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("icons").join("TestTheme").join("16x16/apps");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.parent().unwrap().parent().unwrap().join("index.theme"),
        "[Icon Theme]\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\nType=Fixed\n",
    )
    .unwrap();
    let write_png = |name: &str, rgba: &[u8]| {
        let file = std::fs::File::create(root.join(name)).unwrap();
        let mut enc = png::Encoder::new(file, 2, 2);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(rgba).unwrap();
    };
    write_png("foot.png", &[255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255]);
    write_png("gefach.png", &[0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255]);

    let (_display, mut state, _tmp, _ids) =
        make_headless_state_with_views(&[("foot", "Foot", 0), ("no-such-app", "Missing", 0)]);
    state.icons.extra_bases.push(tmp.path().join("icons"));
    state.rc.icon_theme_name = Some("TestTheme".to_string());
    state.rc.fallback_app_icon = "gefach".to_string();
    {
        let missing = state.views.iter_mut().find(|v| v.app_id() == "no-such-app").unwrap();
        missing.client_icon_name = Some("no-such-icon".to_string());
        missing.client_icon_rgba = Some((2, 2, vec![0; 16]));
    }
    state.rc.switcher_osd_style = gefach::config::rcxml::WindowSwitcherOsdStyle::Classic;
    state.focus_view(Some(_ids[0]));
    state.execute_action(&Action::NextWindow, None);
    let buf = &state.cycle.as_ref().unwrap().osd_buffer.as_ref().unwrap().0;
    let swizzle_rb =
        matches!(buf.format, gefach::types::Fourcc::ABGR8888 | gefach::types::Fourcc::XBGR8888);
    let has = |r: u8, g: u8, b: u8| {
        buf.bytes.lock().chunks_exact(4).any(|px| {
            let (pr, pg, pb) = if swizzle_rb {
                (px[0], px[1], px[2])
            } else {
                (px[2], px[1], px[0])
            };
            pr == r && pg == g && pb == b && px[3] == 255
        })
    };
    assert!(has(255, 0, 0), "app id foot draws its icon");
    assert!(has(0, 255, 0), "a missing app id draws fallbackAppIcon");
}

#[test]
fn resize_to_keeps_the_side_that_was_not_set() {
    let doc = roxmltree::Document::parse(r#"<action name="ResizeTo" height="720"/>"#).unwrap();
    let parsed = Action::from_xml(doc.root_element()).unwrap();
    assert!(matches!(
        parsed,
        Action::ResizeTo {
            width: None,
            height: Some(720),
        }
    ));
    let doc = roxmltree::Document::parse(r#"<action name="ResizeTo"><width>1100</width></action>"#)
        .unwrap();
    let parsed = Action::from_xml(doc.root_element()).unwrap();
    assert!(matches!(
        parsed,
        Action::ResizeTo {
            width: Some(1100),
            height: None,
        }
    ));

    let (_display, mut state, _tmp, ids) =
        make_headless_state_with_views(&[("app-a", "Window A", 0)]);
    let id = ids[0];
    state.views[0].toplevel.inner.lock().unwrap().geometry =
        Some(Rectangle::new(Point::new(40, 50), Size::new(900, 500)));
    state.views[0].location = Point::from((40, 50));
    state.execute_action(
        &Action::ResizeTo {
            width: None,
            height: Some(720),
        },
        Some(id),
    );
    assert_eq!(state.views[0].toplevel.inner.lock().unwrap().pending_size, Some((900, 720)));
    state.execute_action(
        &Action::ResizeTo {
            width: Some(1100),
            height: None,
        },
        Some(id),
    );
    assert_eq!(state.views[0].toplevel.inner.lock().unwrap().pending_size, Some((1100, 500)));
}

#[test]
fn resize_to_then_center_follows_the_size_the_client_commits() {
    use gefach::output::{OutputModeInfo, OutputState};

    let (_display, mut state, _tmp, ids) = make_headless_state_with_views(&[("mpv", "video", 0)]);
    let id = ids[0];
    let dh = state.display_handle.clone();
    let mode = OutputModeInfo {
        width: 1920,
        height: 1080,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "DP-1".to_string(),
        "primary".to_string(),
        (320, 180),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((0, 0)),
        Transform::Normal,
        1.0,
        true,
    ));
    state.refresh_outputs_and_notify();

    state.views[0].toplevel.inner.lock().unwrap().geometry =
        Some(Rectangle::new(Point::new(0, 0), Size::new(400, 1000)));
    state.views[0].location = Point::from((10, 10));

    let centered = |state: &gefach::state::GefachState, w: i32, h: i32| {
        let view = state.views.iter().find(|v| v.id == id).unwrap();
        let metrics = view.ssd_metrics(&state.theme, &state.rc);
        let usable = state.outputs[0].usable_area;
        let outer_w = w + metrics.border_width * 2;
        let outer_h = h + metrics.border_width * 2 + metrics.titlebar_height;
        let outer_x = usable.loc.x + (usable.size.w - outer_w) / 2;
        let outer_y = usable.loc.y + (usable.size.h - outer_h) / 2;
        Point::from((
            outer_x + metrics.border_width,
            outer_y + metrics.border_width + metrics.titlebar_height,
        ))
    };

    state.execute_action(
        &Action::ResizeTo {
            width: Some(1280),
            height: Some(720),
        },
        Some(id),
    );
    state.execute_action(
        &Action::MoveToCenter {
            outputs: "nocursor nofocus".to_string(),
        },
        Some(id),
    );
    // The buffer is still 400x1000. The center uses the configure that was just sent.
    assert_eq!(state.views[0].location, centered(&state, 1280, 720));
    assert_ne!(state.views[0].location, centered(&state, 400, 1000));

    // Vertical video: mpv commits the aspect, not the requested box.
    state.views[0].toplevel.inner.lock().unwrap().geometry =
        Some(Rectangle::new(Point::new(0, 0), Size::new(405, 720)));
    state.note_view_size_changed(id);
    assert_eq!(state.views[0].location, centered(&state, 405, 720));

    state.views[0].location = Point::from((0, 0));
    state.execute_action(
        &Action::MoveToCenter {
            outputs: "nocursor nofocus".to_string(),
        },
        Some(id),
    );
    assert_eq!(
        state.views[0].location,
        centered(&state, 405, 720),
        "a later center uses the committed size, not the stale configure"
    );
}

#[test]
fn move_to_center_outputs_monitor_cursor_and_focus() {
    use gefach::actions::parse_move_to_center_outputs;
    use gefach::output::{OutputModeInfo, OutputState};

    let named = parse_move_to_center_outputs("HDMI-A-1, cursor nofocus");
    assert_eq!(named.output_name.as_deref(), Some("HDMI-A-1"));
    assert!(named.warp_cursor);
    assert!(named.cursor_output);
    assert!(!named.focus_window);
    assert!(!named.focus_output);

    let defaults = parse_move_to_center_outputs("");
    assert!(defaults.output_name.is_none());
    assert!(!defaults.warp_cursor);
    assert!(defaults.focus_window);

    let cursor_then_off = parse_move_to_center_outputs("cursor nocursor");
    assert!(!cursor_then_off.warp_cursor);
    assert!(!cursor_then_off.cursor_output);

    let (_display, mut state, _tmp, ids) =
        make_headless_state_with_views(&[("app-a", "Window A", 0), ("app-b", "Window B", 0)]);
    let dh = state.display_handle.clone();
    let mode = OutputModeInfo {
        width: 1280,
        height: 720,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "DP-1".to_string(),
        "primary".to_string(),
        (320, 180),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((0, 0)),
        Transform::Normal,
        1.0,
        true,
    ));
    state.outputs.push(OutputState::new(
        &dh,
        "HDMI-A-1".to_string(),
        "secondary".to_string(),
        (320, 180),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((1280, 0)),
        Transform::Normal,
        1.0,
        false,
    ));
    state.refresh_outputs_and_notify();

    let (a, b) = (ids[0], ids[1]);
    state.views.iter_mut().find(|v| v.id == a).unwrap().location = Point::from((40, 40));
    state.views.iter_mut().find(|v| v.id == b).unwrap().location = Point::from((80, 80));
    state.focus_view(Some(b));
    state.cursor_pos = Point::from((100.0, 100.0));
    let cursor_before = state.cursor_pos;

    state.execute_action(
        &Action::MoveToCenter {
            outputs: "HDMI-A-1 nocursor nofocus".to_string(),
        },
        Some(a),
    );
    assert_eq!(state.active_view_id, Some(b));
    assert_eq!(state.cursor_pos, cursor_before);
    let usable = state.outputs.iter().find(|o| o.name == "HDMI-A-1").unwrap().usable_area;
    let outer =
        state.views.iter().find(|v| v.id == a).unwrap().outer_geometry(&state.theme, &state.rc);
    let cx = outer.loc.x + outer.size.w / 2;
    let cy = outer.loc.y + outer.size.h / 2;
    let ux = usable.loc.x + usable.size.w / 2;
    let uy = usable.loc.y + usable.size.h / 2;
    assert!((cx - ux).abs() <= 1);
    assert!((cy - uy).abs() <= 1);
    assert!(outer.loc.x >= 1280);

    state.cursor_pos = Point::from((200.0, 200.0));
    state.execute_action(
        &Action::MoveToCenter {
            outputs: "cursor nofocus".to_string(),
        },
        Some(a),
    );
    assert_eq!(state.active_view_id, Some(b));
    let outer =
        state.views.iter().find(|v| v.id == a).unwrap().outer_geometry(&state.theme, &state.rc);
    assert!(outer.loc.x < 1280, "cursor token uses the output under the pointer");
    let mid_x = outer.loc.x as f64 + outer.size.w as f64 * 0.5;
    let mid_y = outer.loc.y as f64 + outer.size.h as f64 * 0.5;
    assert!((state.cursor_pos.x - mid_x).abs() < 1.0);
    assert!((state.cursor_pos.y - mid_y).abs() < 1.0);

    state.views.iter_mut().find(|v| v.id == b).unwrap().location = Point::from((1500, 80));
    state.focus_view(Some(b));
    state.cursor_pos = Point::from((100.0, 100.0));
    state.execute_action(
        &Action::MoveToCenter {
            outputs: "focus nocursor".to_string(),
        },
        Some(a),
    );
    assert_eq!(state.active_view_id, Some(a));
    assert_eq!(state.cursor_pos, Point::from((100.0, 100.0)));
    let outer =
        state.views.iter().find(|v| v.id == a).unwrap().outer_geometry(&state.theme, &state.rc);
    assert!(outer.loc.x >= 1280, "focus token uses the focused window's output");
}

#[test]
fn activation_requires_a_recent_user_serial() {
    let (_display, mut state, _tmp, _ids) = make_headless_state_with_views(&[]);
    assert!(!state.user_serial_is_fresh(None));
    assert!(!state.user_serial_is_fresh(Some(7)));
    state.note_user_serial(7);
    assert!(state.user_serial_is_fresh(Some(7)));
    let stale = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(6)).unwrap();
    state.user_serials.clear();
    state.user_serials.push_back((7, stale));
    assert!(!state.user_serial_is_fresh(Some(7)));
}

#[test]
fn nemo_style_drag_and_drop_reaches_the_surface_under_the_pointer() {
    use std::os::unix::io::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use gefach::input::{ButtonState, InputEvent, handle_input_event};
    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::state::{GefachClientState, GefachState};
    use gefach::wayland::compositor::SurfaceData;
    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
        wl_data_source, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, event_created_child};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_server::Display;

    #[derive(Default)]
    struct DnD {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        wm_base: Option<xdg_wm_base::XdgWmBase>,
        seat: Option<wl_seat::WlSeat>,
        pointer: Option<wl_pointer::WlPointer>,
        data_manager: Option<wl_data_device_manager::WlDataDeviceManager>,
        data_device: Option<wl_data_device::WlDataDevice>,
        press_serial: Option<u32>,
        offer: Option<wl_data_offer::WlDataOffer>,
        mimes: Vec<String>,
        entered: bool,
        dropped: bool,
        performed: bool,
        finished: bool,
        action_bits: u32,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for DnD {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => {
                        state.compositor = Some(reg.bind(name, version.min(6), qh, ()))
                    }
                    "wl_shm" => state.shm = Some(reg.bind(name, version.min(1), qh, ())),
                    "xdg_wm_base" => state.wm_base = Some(reg.bind(name, version.min(1), qh, ())),
                    "wl_seat" => {
                        let seat: wl_seat::WlSeat = reg.bind(name, version.min(5), qh, ());
                        state.pointer = Some(seat.get_pointer(qh, ()));
                        state.seat = Some(seat);
                    }
                    "wl_data_device_manager" => {
                        state.data_manager = Some(reg.bind(name, version.min(3), qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }

    macro_rules! ignore {
        ($ty:ty, $ev:ty) => {
            impl Dispatch<$ty, ()> for DnD {
                fn event(
                    _: &mut Self,
                    _: &$ty,
                    _: $ev,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                }
            }
        };
    }
    ignore!(wl_compositor::WlCompositor, wl_compositor::Event);
    ignore!(wl_surface::WlSurface, wl_surface::Event);
    ignore!(wl_shm::WlShm, wl_shm::Event);
    ignore!(wl_shm_pool::WlShmPool, wl_shm_pool::Event);
    ignore!(wl_buffer::WlBuffer, wl_buffer::Event);
    ignore!(wl_seat::WlSeat, wl_seat::Event);
    ignore!(wl_data_device_manager::WlDataDeviceManager, wl_data_device_manager::Event);

    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for DnD {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for DnD {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for DnD {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_pointer::WlPointer, ()> for DnD {
        fn event(
            state: &mut Self,
            _: &wl_pointer::WlPointer,
            ev: wl_pointer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_pointer::Event::Button {
                serial,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } = ev
            {
                state.press_serial = Some(serial);
            }
        }
    }
    impl Dispatch<wl_data_device::WlDataDevice, ()> for DnD {
        event_created_child!(DnD, wl_data_device::WlDataDevice, [
            0 => (wl_data_offer::WlDataOffer, ())
        ]);

        fn event(
            state: &mut Self,
            _: &wl_data_device::WlDataDevice,
            ev: wl_data_device::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match ev {
                wl_data_device::Event::DataOffer {
                    id,
                } => state.offer = Some(id),
                wl_data_device::Event::Enter {
                    ..
                } => state.entered = true,
                wl_data_device::Event::Drop => state.dropped = true,
                _ => {}
            }
        }
    }
    impl Dispatch<wl_data_offer::WlDataOffer, ()> for DnD {
        fn event(
            state: &mut Self,
            _: &wl_data_offer::WlDataOffer,
            ev: wl_data_offer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_data_offer::Event::Offer {
                mime_type,
            } = ev
            {
                state.mimes.push(mime_type);
            }
        }
    }
    impl Dispatch<wl_data_source::WlDataSource, ()> for DnD {
        fn event(
            state: &mut Self,
            _: &wl_data_source::WlDataSource,
            ev: wl_data_source::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match ev {
                wl_data_source::Event::DndDropPerformed => state.performed = true,
                wl_data_source::Event::DndFinished => state.finished = true,
                wl_data_source::Event::Action {
                    dnd_action,
                } => {
                    state.action_bits = match dnd_action {
                        WEnum::Value(action) => action.bits(),
                        WEnum::Unknown(bits) => bits,
                    };
                }
                _ => {}
            }
        }
    }

    let pump = |conn: &Connection,
                display: &mut Display<GefachState>,
                state: &mut GefachState,
                eq: &mut wayland_client::EventQueue<DnD>,
                cdata: &mut DnD| {
        for _ in 0..6 {
            conn.flush().unwrap();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            display.flush_clients().unwrap();
            eq.dispatch_pending(cdata).unwrap();
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            eq.dispatch_pending(cdata).unwrap();
        }
    };

    let tmp_cfg = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let mut dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "test-dnd".to_string(),
        None,
        Some(tmp_cfg.path().to_path_buf()),
        false,
    );
    let mode = OutputModeInfo {
        width: 1280,
        height: 720,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "TEST-1".to_string(),
        "test".to_string(),
        (320, 180),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((0, 0)),
        Transform::Normal,
        1.0,
        true,
    ));
    state.refresh_outputs_and_notify();

    let (server_sock, client_sock) = UnixStream::pair().unwrap();
    dh.insert_client(server_sock, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(client_sock).unwrap();
    let mut eq = conn.new_event_queue::<DnD>();
    let qh = eq.handle();
    let _reg = conn.display().get_registry(&qh, ());
    let mut cdata = DnD::default();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    cdata.data_device = Some(cdata.data_manager.as_ref().unwrap().get_data_device(
        cdata.seat.as_ref().unwrap(),
        &qh,
        (),
    ));
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    let comp = cdata.compositor.clone().unwrap();
    let shm = cdata.shm.clone().unwrap();
    let wm = cdata.wm_base.clone().unwrap();
    let device = cdata.data_device.clone().unwrap();
    let manager = cdata.data_manager.clone().unwrap();

    let (w, h) = (200i32, 120i32);
    let stride = w * 4;
    let size = (stride * h) as usize;
    let shm_file = tempfile::tempfile().unwrap();
    shm_file.set_len(size as u64).unwrap();
    let pool = shm.create_pool(shm_file.as_fd(), size as i32, &qh, ());
    let buf = pool.create_buffer(0, w, h, stride, wl_shm::Format::Argb8888, &qh, ());

    let origin = comp.create_surface(&qh, ());
    let xdg_surf = wm.get_xdg_surface(&origin, &qh, ());
    let _toplevel = xdg_surf.get_toplevel(&qh, ());
    origin.attach(Some(&buf), 0, 0);
    origin.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    origin.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    let view_loc = state.views[0].location;
    let px = (view_loc.x + 40) as f64;
    let py = (view_loc.y + 30) as f64;
    handle_input_event(
        &mut state,
        InputEvent::PointerMotionAbsolute {
            norm_x: px / 1280.0,
            norm_y: py / 720.0,
            time_msec: 1,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Pressed,
            time_msec: 2,
        },
    );
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    let serial = cdata.press_serial.expect("button press serial");

    let source = manager.create_data_source(&qh, ());
    source.offer("text/uri-list".to_string());
    source.offer("x-special/gnome-copied-files".to_string());
    source.set_actions(
        wl_data_device_manager::DndAction::Copy | wl_data_device_manager::DndAction::Move,
    );
    let icon = comp.create_surface(&qh, ());
    icon.attach(Some(&buf), 0, 0);
    icon.offset(-4, -6);
    icon.commit();
    device.start_drag(Some(&source), &origin, Some(&icon), serial);
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    assert!(cdata.entered, "target must receive wl_data_device.enter");
    assert!(cdata.mimes.iter().any(|mime| mime == "text/uri-list"));
    let drag_icon = state.data_device_state.drag_icon().expect("drag icon");
    let hotspot = SurfaceData::of(&drag_icon).unwrap().inner.lock().unwrap().buffer_origin;
    assert_eq!(hotspot, (-4, -6));

    let offer = cdata.offer.clone().unwrap();
    offer.accept(serial, Some("text/uri-list".to_string()));
    offer.set_actions(
        wl_data_device_manager::DndAction::Copy | wl_data_device_manager::DndAction::Move,
        wl_data_device_manager::DndAction::Move,
    );
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    assert_eq!(cdata.action_bits, wl_data_device_manager::DndAction::Move.bits());

    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Released,
            time_msec: 3,
        },
    );
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    assert!(cdata.dropped, "button release over an accepted surface sends drop");
    assert!(cdata.performed, "source receives dnd_drop_performed");

    offer.finish();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    assert!(cdata.finished, "offer.finish sends dnd_finished");
    assert!(state.data_device_state.drag_icon().is_none());
}

#[test]
fn toplevel_drag_follows_the_pointer_and_stays_on_empty_drop() {
    use std::os::unix::io::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use gefach::input::{ButtonState, InputEvent, handle_input_event};
    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::state::{GefachClientState, GefachState};
    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
        wl_data_source, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, event_created_child};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_protocols::xdg::toplevel_drag::v1::client::{
        xdg_toplevel_drag_manager_v1, xdg_toplevel_drag_v1,
    };
    use wayland_server::Display;

    #[derive(Default)]
    struct DnD {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        wm_base: Option<xdg_wm_base::XdgWmBase>,
        seat: Option<wl_seat::WlSeat>,
        pointer: Option<wl_pointer::WlPointer>,
        data_manager: Option<wl_data_device_manager::WlDataDeviceManager>,
        drag_manager: Option<xdg_toplevel_drag_manager_v1::XdgToplevelDragManagerV1>,
        data_device: Option<wl_data_device::WlDataDevice>,
        press_serial: Option<u32>,
        performed: bool,
        finished: bool,
        cancelled: bool,
        dropped: bool,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for DnD {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => {
                        state.compositor = Some(reg.bind(name, version.min(6), qh, ()))
                    }
                    "wl_shm" => state.shm = Some(reg.bind(name, version.min(1), qh, ())),
                    "xdg_wm_base" => state.wm_base = Some(reg.bind(name, version.min(1), qh, ())),
                    "wl_seat" => {
                        let seat: wl_seat::WlSeat = reg.bind(name, version.min(5), qh, ());
                        state.pointer = Some(seat.get_pointer(qh, ()));
                        state.seat = Some(seat);
                    }
                    "wl_data_device_manager" => {
                        state.data_manager = Some(reg.bind(name, version.min(3), qh, ()));
                    }
                    "xdg_toplevel_drag_manager_v1" => {
                        state.drag_manager = Some(reg.bind(name, version.min(1), qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }

    macro_rules! ignore {
        ($ty:ty, $ev:ty) => {
            impl Dispatch<$ty, ()> for DnD {
                fn event(
                    _: &mut Self,
                    _: &$ty,
                    _: $ev,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                }
            }
        };
    }
    ignore!(wl_compositor::WlCompositor, wl_compositor::Event);
    ignore!(wl_surface::WlSurface, wl_surface::Event);
    ignore!(wl_shm::WlShm, wl_shm::Event);
    ignore!(wl_shm_pool::WlShmPool, wl_shm_pool::Event);
    ignore!(wl_buffer::WlBuffer, wl_buffer::Event);
    ignore!(wl_seat::WlSeat, wl_seat::Event);
    ignore!(wl_data_device_manager::WlDataDeviceManager, wl_data_device_manager::Event);
    ignore!(
        xdg_toplevel_drag_manager_v1::XdgToplevelDragManagerV1,
        xdg_toplevel_drag_manager_v1::Event
    );
    ignore!(xdg_toplevel_drag_v1::XdgToplevelDragV1, xdg_toplevel_drag_v1::Event);

    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for DnD {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for DnD {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for DnD {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_pointer::WlPointer, ()> for DnD {
        fn event(
            state: &mut Self,
            _: &wl_pointer::WlPointer,
            ev: wl_pointer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_pointer::Event::Button {
                serial,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } = ev
            {
                state.press_serial = Some(serial);
            }
        }
    }
    impl Dispatch<wl_data_device::WlDataDevice, ()> for DnD {
        event_created_child!(DnD, wl_data_device::WlDataDevice, [
            0 => (wl_data_offer::WlDataOffer, ())
        ]);

        fn event(
            state: &mut Self,
            _: &wl_data_device::WlDataDevice,
            ev: wl_data_device::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_data_device::Event::Drop = ev {
                state.dropped = true;
            }
        }
    }
    impl Dispatch<wl_data_offer::WlDataOffer, ()> for DnD {
        fn event(
            _: &mut Self,
            _: &wl_data_offer::WlDataOffer,
            _: wl_data_offer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_data_source::WlDataSource, ()> for DnD {
        fn event(
            state: &mut Self,
            _: &wl_data_source::WlDataSource,
            ev: wl_data_source::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match ev {
                wl_data_source::Event::DndDropPerformed => state.performed = true,
                wl_data_source::Event::DndFinished => state.finished = true,
                wl_data_source::Event::Cancelled => state.cancelled = true,
                _ => {}
            }
        }
    }

    let pump = |conn: &Connection,
                display: &mut Display<GefachState>,
                state: &mut GefachState,
                eq: &mut wayland_client::EventQueue<DnD>,
                cdata: &mut DnD| {
        for _ in 0..6 {
            conn.flush().unwrap();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            display.flush_clients().unwrap();
            eq.dispatch_pending(cdata).unwrap();
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            eq.dispatch_pending(cdata).unwrap();
        }
    };

    let tmp_cfg = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let mut dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "test-toplevel-drag".to_string(),
        None,
        Some(tmp_cfg.path().to_path_buf()),
        false,
    );
    let mode = OutputModeInfo {
        width: 1280,
        height: 720,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "TEST-1".to_string(),
        "test".to_string(),
        (320, 180),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((0, 0)),
        Transform::Normal,
        1.0,
        true,
    ));
    state.refresh_outputs_and_notify();

    let (server_sock, client_sock) = UnixStream::pair().unwrap();
    dh.insert_client(server_sock, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(client_sock).unwrap();
    let mut eq = conn.new_event_queue::<DnD>();
    let qh = eq.handle();
    let _reg = conn.display().get_registry(&qh, ());
    let mut cdata = DnD::default();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    cdata.data_device = Some(cdata.data_manager.as_ref().unwrap().get_data_device(
        cdata.seat.as_ref().unwrap(),
        &qh,
        (),
    ));
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    assert!(cdata.drag_manager.is_some(), "xdg_toplevel_drag_manager_v1 is advertised");

    let comp = cdata.compositor.clone().unwrap();
    let shm = cdata.shm.clone().unwrap();
    let wm = cdata.wm_base.clone().unwrap();
    let device = cdata.data_device.clone().unwrap();
    let manager = cdata.data_manager.clone().unwrap();
    let drag_manager = cdata.drag_manager.clone().unwrap();

    let (w, h) = (200i32, 120i32);
    let stride = w * 4;
    let size = (stride * h) as usize;
    let shm_file = tempfile::tempfile().unwrap();
    shm_file.set_len(size as u64).unwrap();
    let pool = shm.create_pool(shm_file.as_fd(), size as i32, &qh, ());
    let buf = pool.create_buffer(0, w, h, stride, wl_shm::Format::Argb8888, &qh, ());

    let origin = comp.create_surface(&qh, ());
    let origin_xdg = wm.get_xdg_surface(&origin, &qh, ());
    let _origin_toplevel = origin_xdg.get_toplevel(&qh, ());
    origin.attach(Some(&buf), 0, 0);
    origin.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    origin.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    let view_loc = state.views[0].location;
    handle_input_event(
        &mut state,
        InputEvent::PointerMotionAbsolute {
            norm_x: (view_loc.x + 40) as f64 / 1280.0,
            norm_y: (view_loc.y + 30) as f64 / 720.0,
            time_msec: 1,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Pressed,
            time_msec: 2,
        },
    );
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    let serial = cdata.press_serial.expect("button press serial");

    let source = manager.create_data_source(&qh, ());
    source.offer("text/uri-list".to_string());
    source.set_actions(wl_data_device_manager::DndAction::Copy);
    let toplevel_drag = drag_manager.get_xdg_toplevel_drag(&source, &qh, ());
    device.start_drag(Some(&source), &origin, None, serial);
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    let torn = comp.create_surface(&qh, ());
    let torn_xdg = wm.get_xdg_surface(&torn, &qh, ());
    let torn_toplevel = torn_xdg.get_toplevel(&qh, ());
    toplevel_drag.attach(&torn_toplevel, 30, 40);
    torn.attach(Some(&buf), 0, 0);
    torn.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);

    let (nx, ny) = (800.0, 500.0);
    handle_input_event(
        &mut state,
        InputEvent::PointerMotionAbsolute {
            norm_x: nx / 1280.0,
            norm_y: ny / 720.0,
            time_msec: 3,
        },
    );
    let dragged = state.views.iter().find(|view| view.dnd_passthrough).expect("attached window");
    assert_eq!(dragged.location, Point::from((nx as i32 - 30, ny as i32 - 40)));
    assert!(state.interactive_move.is_some());

    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Released,
            time_msec: 4,
        },
    );
    pump(&conn, &mut display, &mut state, &mut eq, &mut cdata);
    assert!(!cdata.dropped, "empty space is not a data drop");
    assert!(cdata.performed, "attached toplevel drop sends dnd_drop_performed");
    assert!(cdata.finished, "attached toplevel drop sends dnd_finished");
    assert!(!cdata.cancelled);
    assert!(state.interactive_move.is_none());
    assert!(state.views.iter().any(|view| view.location == Point::from((770, 460))));
}

#[test]
fn labwc_protocol_globals_are_advertised() {
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use wayland_client::protocol::wl_registry;
    use wayland_client::{Connection, Dispatch, QueueHandle};
    use wayland_server::Display;

    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::state::{GefachClientState, GefachState};

    struct Names(Arc<Mutex<Vec<String>>>);

    impl Dispatch<wl_registry::WlRegistry, ()> for Names {
        fn event(
            state: &mut Self,
            _: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                interface,
                ..
            } = event
            {
                state.0.lock().unwrap().push(interface);
            }
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let mut dh = display.handle();
    let mut state =
        GefachState::new(dh.clone(), "proto".into(), None, Some(tmp.path().to_path_buf()), false);
    let mode = OutputModeInfo {
        width: 800,
        height: 600,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "TEST-1".into(),
        "test".into(),
        (300, 200),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::from((0, 0)),
        Transform::Normal,
        1.0,
        true,
    ));

    let (server_sock, client_sock) = UnixStream::pair().unwrap();
    dh.insert_client(server_sock, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(client_sock).unwrap();
    let mut eq = conn.new_event_queue::<Names>();
    let qh = eq.handle();
    let names = Arc::new(Mutex::new(Vec::new()));
    let _reg = conn.display().get_registry(&qh, ());
    let mut cdata = Names(names.clone());
    for _ in 0..4 {
        conn.flush().unwrap();
        display.dispatch_clients(&mut state).unwrap();
        state.after_dispatch();
        display.flush_clients().unwrap();
        eq.dispatch_pending(&mut cdata).unwrap();
        if let Some(guard) = eq.prepare_read() {
            let _ = guard.read();
        }
        eq.dispatch_pending(&mut cdata).unwrap();
    }
    let got = names.lock().unwrap().clone();
    for iface in [
        "wl_fixes",
        "wp_presentation",
        "wp_alpha_modifier_v1",
        "wp_tearing_control_manager_v1",
        "zwp_idle_inhibit_manager_v1",
        "ext_idle_notifier_v1",
        "zwp_pointer_gestures_v1",
        "wp_color_representation_manager_v1",
        "wp_color_manager_v1",
        "zwlr_foreign_toplevel_manager_v1",
        "ext_workspace_manager_v1",
        "xdg_wm_dialog_v1",
        "xdg_toplevel_icon_manager_v1",
        "zxdg_exporter_v1",
        "zxdg_importer_v1",
        "zxdg_exporter_v2",
        "zxdg_importer_v2",
        "zwp_text_input_manager_v3",
        "zwp_input_method_manager_v2",
        "zwlr_virtual_pointer_manager_v1",
        "zwp_virtual_keyboard_manager_v1",
        "zwp_tablet_manager_v2",
        "wp_security_context_manager_v1",
        "zwlr_gamma_control_manager_v1",
        "zwlr_export_dmabuf_manager_v1",
        "xdg_toplevel_drag_manager_v1",
    ] {
        assert!(got.iter().any(|name| name == iface), "missing global {iface}");
    }
    assert!(!got.iter().any(|name| name == "wp_linux_drm_syncobj_manager_v1"));
    assert!(!got.iter().any(|name| name == "wp_drm_lease_device_v1"));
    assert!(!got.iter().any(|name| name == "xwayland_shell_v1"));
    assert!(!got.iter().any(|name| name == "zwp_xwayland_keyboard_grab_manager_v1"));
}

#[test]
fn xwayland_shell_is_visible_only_to_its_client() {
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use wayland_client::protocol::wl_registry;
    use wayland_client::{Connection, Dispatch, QueueHandle};
    use wayland_server::Display;

    use gefach::state::{GefachClientState, GefachState};

    struct Names(Arc<Mutex<Vec<String>>>);

    impl Dispatch<wl_registry::WlRegistry, ()> for Names {
        fn event(
            state: &mut Self,
            _: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                interface,
                ..
            } = event
            {
                state.0.lock().unwrap().push(interface);
            }
        }
    }

    fn seen(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        client: GefachClientState,
    ) -> Vec<String> {
        let (server_sock, client_sock) = UnixStream::pair().unwrap();
        display.handle().insert_client(server_sock, Arc::new(client)).unwrap();
        let conn = Connection::from_socket(client_sock).unwrap();
        let mut eq = conn.new_event_queue::<Names>();
        let qh = eq.handle();
        let names = Arc::new(Mutex::new(Vec::new()));
        let _reg = conn.display().get_registry(&qh, ());
        let mut cdata = Names(names.clone());
        for _ in 0..4 {
            conn.flush().unwrap();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            display.flush_clients().unwrap();
            eq.dispatch_pending(&mut cdata).unwrap();
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            eq.dispatch_pending(&mut cdata).unwrap();
        }
        names.lock().unwrap().clone()
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state = GefachState::new(dh, "xwl".into(), None, Some(tmp.path().to_path_buf()), false);
    let xwl = seen(&mut display, &mut state, GefachClientState::xwayland());
    assert!(xwl.iter().any(|name| name == "xwayland_shell_v1"));
    assert!(xwl.iter().any(|name| name == "zwp_xwayland_keyboard_grab_manager_v1"));

    let off_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        off_dir.path().join("rc.xml"),
        "<openbox_config><core><xwayland>no</xwayland></core></openbox_config>",
    )
    .unwrap();
    let mut off_display: Display<GefachState> = Display::new().unwrap();
    let off_dh = off_display.handle();
    let mut off =
        GefachState::new(off_dh, "xwl-off".into(), None, Some(off_dir.path().to_path_buf()), false);
    let hidden = seen(&mut off_display, &mut off, GefachClientState::xwayland());
    assert!(!hidden.iter().any(|name| name == "xwayland_shell_v1"));
    assert!(!hidden.iter().any(|name| name == "zwp_xwayland_keyboard_grab_manager_v1"));
}

#[test]
fn ssd_cache_survives_surface_commits_without_rerasterizing() {
    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::state::GefachState;
    use gefach::types::Subpixel;
    use gefach::wayland::xdg_shell::{ToplevelHandle, ToplevelInner};
    use std::sync::{Arc, Mutex};
    use wayland_server::Display;

    let tmp = tempfile::tempdir().unwrap();
    let display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "ssd-cache".into(),
        None,
        Some(tmp.path().to_path_buf()),
        false,
    );
    let mode = OutputModeInfo {
        width: 1280,
        height: 720,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "TEST-1".into(),
        "test".into(),
        (320, 180),
        Subpixel::Unknown,
        vec![mode],
        mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    ));

    let handle = ToplevelHandle {
        inner: Arc::new(Mutex::new(ToplevelInner {
            title: "Hello".into(),
            title_serial: 1,
            geometry: Some(Rectangle::new(Point::new(0, 0), Size::new(400, 300))),
            ..ToplevelInner::default()
        })),
    };
    let vid = state.register_new_view(handle, true);
    let idx = state.view_index_by_id(vid).unwrap();
    let first_id = {
        let GefachState {
            views,
            theme,
            rc,
            font,
            ..
        } = &mut state;
        views[idx].ensure_ssd_cache(true, theme, rc, font).unwrap().titlebar.as_ref().unwrap().0.id
    };

    // Calling ensure_ssd_cache again with identical key and no title_serial bump reuses buffer.
    let second_id = {
        let GefachState {
            views,
            theme,
            rc,
            font,
            ..
        } = &mut state;
        views[idx].ensure_ssd_cache(true, theme, rc, font).unwrap().titlebar.as_ref().unwrap().0.id
    };
    assert_eq!(first_id, second_id);

    // Changing title_serial forces a fresh titlebar buffer.
    state.views[idx].toplevel.inner.lock().unwrap().title = "World".into();
    state.views[idx].toplevel.inner.lock().unwrap().title_serial = 2;
    let third_id = {
        let GefachState {
            views,
            theme,
            rc,
            font,
            ..
        } = &mut state;
        views[idx].ensure_ssd_cache(true, theme, rc, font).unwrap().titlebar.as_ref().unwrap().0.id
    };
    assert_ne!(first_id, third_id);
}

#[test]
fn needs_redraw_clears_and_marks_only_affected_output() {
    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::state::GefachState;
    use gefach::types::Subpixel;
    use wayland_server::Display;

    let tmp = tempfile::tempdir().unwrap();
    let display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state =
        GefachState::new(dh.clone(), "dirty".into(), None, Some(tmp.path().to_path_buf()), false);
    let mode = OutputModeInfo {
        width: 800,
        height: 600,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "OUT-0".into(),
        "out0".into(),
        (200, 150),
        Subpixel::Unknown,
        vec![mode],
        mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    ));
    state.outputs.push(OutputState::new(
        &dh,
        "OUT-1".into(),
        "out1".into(),
        (200, 150),
        Subpixel::Unknown,
        vec![mode],
        mode,
        Point::new(800, 0),
        Transform::Normal,
        1.0,
        false,
    ));

    state.clear_output_redraw(0);
    state.clear_output_redraw(1);
    assert!(!state.output_needs_redraw(0));
    assert!(!state.output_needs_redraw(1));
    assert!(!state.tick_timers());
    assert!(!state.output_needs_redraw(0));
    assert!(!state.output_needs_redraw(1));

    state.mark_rect_dirty(Rectangle::new(Point::new(900, 50), Size::new(100, 100)));
    assert!(!state.output_needs_redraw(0));
    assert!(state.output_needs_redraw(1));
}

#[test]
fn font_ellipsize_linear_pass_ascii_and_cyrillic() {
    use gefach::theme::font::FontRenderer;
    use std::borrow::Cow;

    let font = FontRenderer::without_system_font();
    assert!(matches!(font.ellipsize_cow("Hi", 10.0, 200.0), Cow::Borrowed("Hi")));
    let cut = font.ellipsize("Привет мир и все окна", 10.0, 60.0);
    assert!(cut.ends_with("..."), "expected ellipsis, got {cut:?}");
    assert!(font.ellipsize("Привет", 10.0, 10.0).is_empty());
}

#[test]
fn layer_shell_keyboard_interactivity_focus_and_restore() {
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_registry, wl_seat, wl_shm, wl_shm_pool,
        wl_surface,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_protocols_wlr::layer_shell::v1::client::{
        zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
        zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
    };
    use wayland_server::Display;

    use gefach::input::{ButtonState, InputEvent, KeyState, handle_input_event};
    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::state::{GefachClientState, GefachState};
    use gefach::types::{Point, Subpixel, Transform};

    #[derive(Default)]
    struct TestClient {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        seat: Option<wl_seat::WlSeat>,
        keyboard: Option<wl_keyboard::WlKeyboard>,
        xdg_wm_base: Option<xdg_wm_base::XdgWmBase>,
        layer_shell: Option<ZwlrLayerShellV1>,
        surface: Option<wl_surface::WlSurface>,
        xdg_surface: Option<xdg_surface::XdgSurface>,
        toplevel: Option<xdg_toplevel::XdgToplevel>,
        layer_surface: Option<ZwlrLayerSurfaceV1>,
        buffer: Option<wl_buffer::WlBuffer>,
        configured_serial: Option<u32>,
        kb_events: Vec<String>,
        keys: Vec<(u32, bool)>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for TestClient {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => {
                        state.compositor = Some(reg.bind(name, version.min(6), qh, ()));
                    }
                    "wl_shm" => state.shm = Some(reg.bind(name, version.min(1), qh, ())),
                    "wl_seat" => state.seat = Some(reg.bind(name, version.min(8), qh, ())),
                    "xdg_wm_base" => {
                        state.xdg_wm_base = Some(reg.bind(name, version.min(5), qh, ()));
                    }
                    "zwlr_layer_shell_v1" => {
                        state.layer_shell = Some(reg.bind(name, version.min(4), qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }

    impl Dispatch<wl_compositor::WlCompositor, ()> for TestClient {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for TestClient {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for TestClient {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for TestClient {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_buffer::WlBuffer, ()> for TestClient {
        fn event(
            _: &mut Self,
            _: &wl_buffer::WlBuffer,
            _: wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_seat::WlSeat, ()> for TestClient {
        fn event(
            state: &mut Self,
            seat: &wl_seat::WlSeat,
            ev: wl_seat::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_seat::Event::Capabilities {
                capabilities: WEnum::Value(caps),
            } = ev
            {
                if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                    state.keyboard = Some(seat.get_keyboard(qh, ()));
                }
            }
        }
    }
    impl Dispatch<wl_keyboard::WlKeyboard, ()> for TestClient {
        fn event(
            state: &mut Self,
            _: &wl_keyboard::WlKeyboard,
            ev: wl_keyboard::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match ev {
                wl_keyboard::Event::Enter {
                    ..
                } => state.kb_events.push("enter".into()),
                wl_keyboard::Event::Leave {
                    ..
                } => state.kb_events.push("leave".into()),
                wl_keyboard::Event::Key {
                    key,
                    state: WEnum::Value(st),
                    ..
                } => state.keys.push((key, st == wl_keyboard::KeyState::Pressed)),
                _ => {}
            }
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for TestClient {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for TestClient {
        fn event(
            state: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
                state.configured_serial = Some(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for TestClient {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<ZwlrLayerShellV1, ()> for TestClient {
        fn event(
            _: &mut Self,
            _: &ZwlrLayerShellV1,
            _: wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<ZwlrLayerSurfaceV1, ()> for TestClient {
        fn event(
            state: &mut Self,
            ls: &ZwlrLayerSurfaceV1,
            ev: zwlr_layer_surface_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let zwlr_layer_surface_v1::Event::Configure {
                serial,
                ..
            } = ev
            {
                ls.ack_configure(serial);
                state.configured_serial = Some(serial);
            }
        }
    }

    fn make_buffer(
        c: &mut TestClient,
        qh: &QueueHandle<TestClient>,
        w: i32,
        h: i32,
    ) -> wl_buffer::WlBuffer {
        let shm = c.shm.as_ref().unwrap();
        let stride = w * 4;
        let size = stride * h;
        let f = tempfile::tempfile().unwrap();
        f.set_len(size as u64).unwrap();
        let pool = shm.create_pool(f.as_fd(), size, qh, ());
        let buf = pool.create_buffer(0, w, h, stride, wl_shm::Format::Argb8888, qh, ());
        pool.destroy();
        buf
    }

    fn pump(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        clients: &mut [(
            &Connection,
            &mut wayland_client::EventQueue<TestClient>,
            &mut TestClient,
        )],
    ) {
        for _ in 0..4 {
            for (conn, _, _) in clients.iter() {
                let _ = conn.flush();
            }
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            display.flush_clients().unwrap();
            for (_, eq, data) in clients.iter_mut() {
                eq.dispatch_pending(*data).unwrap();
                if let Some(guard) = eq.prepare_read() {
                    let _ = guard.read();
                }
                eq.dispatch_pending(*data).unwrap();
            }
        }
    }

    fn spawn_client(
        display: &mut Display<GefachState>,
    ) -> (Connection, wayland_client::EventQueue<TestClient>, TestClient) {
        let (srv, cli) = UnixStream::pair().unwrap();
        display.handle().insert_client(srv, Arc::new(GefachClientState::default())).unwrap();
        let conn = Connection::from_socket(cli).unwrap();
        let eq = conn.new_event_queue::<TestClient>();
        let qh = eq.handle();
        let _reg = conn.display().get_registry(&qh, ());
        (conn, eq, TestClient::default())
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "layer-kb".into(),
        None,
        Some(tmp.path().to_path_buf()),
        false,
    );
    let mode = OutputModeInfo {
        width: 800,
        height: 600,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "TEST-0".into(),
        "test0".into(),
        (200, 150),
        Subpixel::Unknown,
        vec![mode],
        mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    ));

    let (conn_a, mut eq_a, mut a) = spawn_client(&mut display);
    let (conn_b, mut eq_b, mut b) = spawn_client(&mut display);
    let qh_a = eq_a.handle();
    let qh_b = eq_b.handle();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );

    // Client A maps a normal xdg_toplevel and receives keyboard focus.
    let surf_a = a.compositor.as_ref().unwrap().create_surface(&qh_a, ());
    let xs_a = a.xdg_wm_base.as_ref().unwrap().get_xdg_surface(&surf_a, &qh_a, ());
    let tl_a = xs_a.get_toplevel(&qh_a, ());
    surf_a.commit();
    let buf_a = make_buffer(&mut a, &qh_a, 200, 150);
    a.surface = Some(surf_a.clone());
    a.xdg_surface = Some(xs_a);
    a.toplevel = Some(tl_a);
    a.buffer = Some(buf_a.clone());
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    surf_a.attach(Some(&buf_a), 0, 0);
    surf_a.commit();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    let view_a = state.active_view_id.expect("client A view should be active");
    assert_eq!(a.kb_events.last().map(String::as_str), Some("enter"));

    // Exclusive layer surface commits without buffer first: configure sent, focus NOT stolen.
    let surf_b = b.compositor.as_ref().unwrap().create_surface(&qh_b, ());
    let ls_b = b.layer_shell.as_ref().unwrap().get_layer_surface(
        &surf_b,
        None,
        Layer::Overlay,
        "rofi".into(),
        &qh_b,
        (),
    );
    ls_b.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
    ls_b.set_size(0, 0);
    ls_b.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    surf_b.commit();
    let buf_b = make_buffer(&mut b, &qh_b, 800, 600);
    b.surface = Some(surf_b.clone());
    b.layer_surface = Some(ls_b.clone());
    b.buffer = Some(buf_b.clone());
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert!(b.configured_serial.is_some());
    assert!(b.kb_events.is_empty(), "unmapped layer surface must not steal focus");
    assert_eq!(a.kb_events.last().map(String::as_str), Some("enter"));

    // Attaching a buffer maps the exclusive layer surface and transfers keyboard focus to B.
    surf_b.attach(Some(&buf_b), 0, 0);
    surf_b.commit();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert_eq!(a.kb_events.last().map(String::as_str), Some("leave"));
    assert_eq!(b.kb_events.last().map(String::as_str), Some("enter"));

    handle_input_event(
        &mut state,
        InputEvent::Keyboard {
            keycode: 30,
            state: KeyState::Pressed,
            time_msec: 1,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::Keyboard {
            keycode: 30,
            state: KeyState::Released,
            time_msec: 2,
        },
    );
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert!(a.keys.is_empty(), "client A must not receive keys while B is exclusive");
    assert_eq!(b.keys, vec![(30, true), (30, false)]);

    // focus_view must not steal focus from an exclusive overlay.
    state.focus_view(Some(view_a));
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert_eq!(b.kb_events.last().map(String::as_str), Some("enter"));

    // Unmapping with a None buffer restores focus to client A.
    surf_b.attach(None, 0, 0);
    surf_b.commit();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert_eq!(b.kb_events.last().map(String::as_str), Some("leave"));
    assert_eq!(a.kb_events.last().map(String::as_str), Some("enter"));

    // Re-mapping exclusive and destroying the layer surface restores focus to A.
    surf_b.attach(Some(&buf_b), 0, 0);
    surf_b.commit();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert_eq!(b.kb_events.last().map(String::as_str), Some("enter"));
    ls_b.destroy();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert_eq!(a.kb_events.last().map(String::as_str), Some("enter"));

    // OnDemand: does not steal on map, acquires on click, returns to already-active view A.
    let ls_od = b.layer_shell.as_ref().unwrap().get_layer_surface(
        &surf_b,
        None,
        Layer::Overlay,
        "od".into(),
        &qh_b,
        (),
    );
    ls_od.set_anchor(Anchor::Top | Anchor::Left);
    ls_od.set_size(200, 100);
    ls_od.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
    surf_b.attach(Some(&buf_b), 0, 0);
    surf_b.commit();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert_eq!(a.kb_events.last().map(String::as_str), Some("enter"));
    handle_input_event(
        &mut state,
        InputEvent::PointerMotionAbsolute {
            norm_x: 0.05,
            norm_y: 0.05,
            time_msec: 3,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Pressed,
            time_msec: 4,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Released,
            time_msec: 5,
        },
    );
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert_eq!(b.kb_events.last().map(String::as_str), Some("enter"));
    state.focus_view(Some(view_a));
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert_eq!(a.kb_events.last().map(String::as_str), Some("enter"));

    // KeyboardInteractivity::None: never takes focus on map or click.
    ls_od.set_keyboard_interactivity(KeyboardInteractivity::None);
    surf_b.commit();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Pressed,
            time_msec: 6,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Released,
            time_msec: 7,
        },
    );
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert_eq!(a.kb_events.last().map(String::as_str), Some("enter"));

    // Abrupt client disconnect (kill -9 rofi) on an exclusive surface restores focus to A.
    let (conn_c, mut eq_c, mut c) = spawn_client(&mut display);
    let qh_c = eq_c.handle();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_c, &mut eq_c, &mut c)],
    );
    let surf_c = c.compositor.as_ref().unwrap().create_surface(&qh_c, ());
    let ls_c = c.layer_shell.as_ref().unwrap().get_layer_surface(
        &surf_c,
        None,
        Layer::Overlay,
        "rofi-crash".into(),
        &qh_c,
        (),
    );
    ls_c.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
    ls_c.set_size(0, 0);
    ls_c.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    let buf_c = make_buffer(&mut c, &qh_c, 800, 600);
    surf_c.attach(Some(&buf_c), 0, 0);
    surf_c.commit();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_c, &mut eq_c, &mut c)],
    );
    assert_eq!(c.kb_events.last().map(String::as_str), Some("enter"));
    assert_eq!(a.kb_events.last().map(String::as_str), Some("leave"));
    drop(ls_c);
    drop(surf_c);
    drop(buf_c);
    drop(c);
    drop(qh_c);
    drop(eq_c);
    // Force EPOLLHUP synchronously even if a parallel test is mid-fork().
    {
        use std::os::fd::{AsFd, AsRawFd};
        unsafe {
            libc::shutdown(conn_c.as_fd().as_raw_fd(), libc::SHUT_RDWR);
        }
    }
    drop(conn_c);
    pump(&mut display, &mut state, &mut [(&conn_a, &mut eq_a, &mut a)]);
    assert_eq!(a.kb_events.last().map(String::as_str), Some("enter"));
    handle_input_event(
        &mut state,
        InputEvent::Keyboard {
            keycode: 31,
            state: KeyState::Pressed,
            time_msec: 8,
        },
    );
    pump(&mut display, &mut state, &mut [(&conn_a, &mut eq_a, &mut a)]);
    assert_eq!(a.keys.last().copied(), Some((31, true)));
}

#[test]
fn xwayland_grab_keeps_keys_on_a_wayland_window() {
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use wayland_client::protocol::{
        wl_compositor, wl_keyboard, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_protocols::xwayland::keyboard_grab::zv1::client::{
        zwp_xwayland_keyboard_grab_manager_v1::ZwpXwaylandKeyboardGrabManagerV1,
        zwp_xwayland_keyboard_grab_v1::ZwpXwaylandKeyboardGrabV1,
    };
    use wayland_server::Display;

    use gefach::input::{InputEvent, KeyState, handle_input_event};
    use gefach::state::{GefachClientState, GefachState};

    #[derive(Default)]
    struct Client {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        seat: Option<wl_seat::WlSeat>,
        keyboard: Option<wl_keyboard::WlKeyboard>,
        xdg_wm_base: Option<xdg_wm_base::XdgWmBase>,
        grab_manager: Option<ZwpXwaylandKeyboardGrabManagerV1>,
        keys: Vec<(u32, bool)>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Client {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => {
                        state.compositor = Some(reg.bind(name, version.min(6), qh, ()));
                    }
                    "wl_shm" => state.shm = Some(reg.bind(name, version.min(1), qh, ())),
                    "wl_seat" => state.seat = Some(reg.bind(name, version.min(8), qh, ())),
                    "xdg_wm_base" => {
                        state.xdg_wm_base = Some(reg.bind(name, version.min(5), qh, ()));
                    }
                    "zwp_xwayland_keyboard_grab_manager_v1" => {
                        state.grab_manager = Some(reg.bind(name, version.min(1), qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }
    impl Dispatch<wl_compositor::WlCompositor, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wayland_client::protocol::wl_buffer::WlBuffer, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wayland_client::protocol::wl_buffer::WlBuffer,
            _: wayland_client::protocol::wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_keyboard::WlKeyboard, ()> for Client {
        fn event(
            state: &mut Self,
            _: &wl_keyboard::WlKeyboard,
            ev: wl_keyboard::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(st),
                ..
            } = ev
            {
                state.keys.push((key, st == wl_keyboard::KeyState::Pressed));
            }
        }
    }
    impl Dispatch<wl_seat::WlSeat, ()> for Client {
        fn event(
            state: &mut Self,
            seat: &wl_seat::WlSeat,
            ev: wl_seat::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_seat::Event::Capabilities {
                capabilities: WEnum::Value(caps),
            } = ev
            {
                if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                    state.keyboard = Some(seat.get_keyboard(qh, ()));
                }
            }
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Client {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for Client {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Client {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<ZwpXwaylandKeyboardGrabManagerV1, ()> for Client {
        fn event(
            _: &mut Self,
            _: &ZwpXwaylandKeyboardGrabManagerV1,
            _: wayland_protocols::xwayland::keyboard_grab::zv1::client::zwp_xwayland_keyboard_grab_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<ZwpXwaylandKeyboardGrabV1, ()> for Client {
        fn event(
            _: &mut Self,
            _: &ZwpXwaylandKeyboardGrabV1,
            _: wayland_protocols::xwayland::keyboard_grab::zv1::client::zwp_xwayland_keyboard_grab_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    fn pump(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        clients: &mut [(&Connection, &mut wayland_client::EventQueue<Client>, &mut Client)],
    ) {
        for _ in 0..4 {
            for (conn, _, _) in clients.iter() {
                let _ = conn.flush();
            }
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            display.flush_clients().unwrap();
            for (_, eq, data) in clients.iter_mut() {
                eq.dispatch_pending(*data).unwrap();
                if let Some(guard) = eq.prepare_read() {
                    let _ = guard.read();
                }
                eq.dispatch_pending(*data).unwrap();
            }
        }
    }

    fn spawn(
        display: &mut Display<GefachState>,
        data: GefachClientState,
    ) -> (Connection, wayland_client::EventQueue<Client>, Client) {
        let (srv, cli) = UnixStream::pair().unwrap();
        display.handle().insert_client(srv, Arc::new(data)).unwrap();
        let conn = Connection::from_socket(cli).unwrap();
        let eq = conn.new_event_queue::<Client>();
        let _reg = conn.display().get_registry(&eq.handle(), ());
        (conn, eq, Client::default())
    }

    fn tap(state: &mut GefachState, keycode: u32) {
        handle_input_event(
            state,
            InputEvent::Keyboard {
                keycode,
                state: KeyState::Pressed,
                time_msec: 1,
            },
        );
        handle_input_event(
            state,
            InputEvent::Keyboard {
                keycode,
                state: KeyState::Released,
                time_msec: 2,
            },
        );
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state =
        GefachState::new(dh, "grab-kb".into(), None, Some(tmp.path().to_path_buf()), false);
    let (conn_a, mut eq_a, mut wayland) = spawn(&mut display, GefachClientState::default());
    let (conn_x, mut eq_x, mut xwayland) = spawn(&mut display, GefachClientState::xwayland());
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut wayland), (&conn_x, &mut eq_x, &mut xwayland)],
    );

    let qh_a = eq_a.handle();
    let surf = wayland.compositor.as_ref().unwrap().create_surface(&qh_a, ());
    let xs = wayland.xdg_wm_base.as_ref().unwrap().get_xdg_surface(&surf, &qh_a, ());
    let _tl = xs.get_toplevel(&qh_a, ());
    surf.commit();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut wayland), (&conn_x, &mut eq_x, &mut xwayland)],
    );
    let shm = wayland.shm.as_ref().unwrap();
    let file = tempfile::tempfile().unwrap();
    file.set_len(200 * 150 * 4).unwrap();
    let pool = shm.create_pool(file.as_fd(), 200 * 150 * 4, &qh_a, ());
    let buf = pool.create_buffer(0, 200, 150, 800, wl_shm::Format::Argb8888, &qh_a, ());
    pool.destroy();
    surf.attach(Some(&buf), 0, 0);
    surf.commit();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut wayland), (&conn_x, &mut eq_x, &mut xwayland)],
    );
    let view = state.active_view_id.expect("wayland toplevel");

    let qh_x = eq_x.handle();
    let grab_surf = xwayland.compositor.as_ref().unwrap().create_surface(&qh_x, ());
    let seat = xwayland.seat.as_ref().unwrap();
    let _grab = xwayland.grab_manager.as_ref().unwrap().grab_keyboard(&grab_surf, seat, &qh_x, ());
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut wayland), (&conn_x, &mut eq_x, &mut xwayland)],
    );

    wayland.keys.clear();
    xwayland.keys.clear();
    tap(&mut state, 30);
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut wayland), (&conn_x, &mut eq_x, &mut xwayland)],
    );
    assert_eq!(wayland.keys, vec![(30, true), (30, false)], "wayland window keeps the keyboard");
    assert!(xwayland.keys.is_empty(), "grab must not take keys from a wayland window");

    let idx = state.view_index_by_id(view).unwrap();
    state.views[idx].x11_window = Some(7);
    state.sync_keyboard_focus();
    wayland.keys.clear();
    xwayland.keys.clear();
    tap(&mut state, 31);
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut wayland), (&conn_x, &mut eq_x, &mut xwayland)],
    );
    assert!(wayland.keys.is_empty(), "x11 focus sends keys to the grab");
    assert_eq!(xwayland.keys, vec![(31, true), (31, false)]);

    let idx = state.view_index_by_id(view).unwrap();
    state.views[idx].x11_window = None;
    state.sync_keyboard_focus();
    wayland.keys.clear();
    xwayland.keys.clear();
    tap(&mut state, 32);
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut wayland), (&conn_x, &mut eq_x, &mut xwayland)],
    );
    assert_eq!(wayland.keys, vec![(32, true), (32, false)]);
    assert!(xwayland.keys.is_empty());
}

#[test]
fn raise_retargets_wheel_without_moving_the_cursor() {
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_server::Display;

    use gefach::input::{AxisSource, InputEvent, handle_input_event};
    use gefach::state::{GefachClientState, GefachState};
    use gefach::types::Point;

    #[derive(Default)]
    struct Client {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        seat: Option<wl_seat::WlSeat>,
        pointer: Option<wl_pointer::WlPointer>,
        xdg_wm_base: Option<xdg_wm_base::XdgWmBase>,
        enters: u32,
        axes: u32,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Client {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => {
                        state.compositor = Some(reg.bind(name, version.min(6), qh, ()));
                    }
                    "wl_shm" => state.shm = Some(reg.bind(name, version.min(1), qh, ())),
                    "wl_seat" => state.seat = Some(reg.bind(name, version.min(8), qh, ())),
                    "xdg_wm_base" => {
                        state.xdg_wm_base = Some(reg.bind(name, version.min(5), qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }
    impl Dispatch<wl_compositor::WlCompositor, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_buffer::WlBuffer, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_buffer::WlBuffer,
            _: wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_seat::WlSeat, ()> for Client {
        fn event(
            state: &mut Self,
            seat: &wl_seat::WlSeat,
            ev: wl_seat::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_seat::Event::Capabilities {
                capabilities: WEnum::Value(caps),
            } = ev
            {
                if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                    state.pointer = Some(seat.get_pointer(qh, ()));
                }
            }
        }
    }
    impl Dispatch<wl_pointer::WlPointer, ()> for Client {
        fn event(
            state: &mut Self,
            _: &wl_pointer::WlPointer,
            ev: wl_pointer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match ev {
                wl_pointer::Event::Enter {
                    ..
                } => state.enters += 1,
                wl_pointer::Event::Axis {
                    ..
                } => state.axes += 1,
                _ => {}
            }
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Client {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for Client {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Client {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    fn pump(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        clients: &mut [(&Connection, &mut wayland_client::EventQueue<Client>, &mut Client)],
    ) {
        for _ in 0..4 {
            for (conn, _, _) in clients.iter() {
                let _ = conn.flush();
            }
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            display.flush_clients().unwrap();
            for (_, eq, data) in clients.iter_mut() {
                eq.dispatch_pending(*data).unwrap();
                if let Some(guard) = eq.prepare_read() {
                    let _ = guard.read();
                }
                eq.dispatch_pending(*data).unwrap();
            }
        }
    }

    fn map_window(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        conn: &Connection,
        eq: &mut wayland_client::EventQueue<Client>,
        client: &mut Client,
    ) -> u64 {
        let qh = eq.handle();
        let surf = client.compositor.as_ref().unwrap().create_surface(&qh, ());
        let xs = client.xdg_wm_base.as_ref().unwrap().get_xdg_surface(&surf, &qh, ());
        let _tl = xs.get_toplevel(&qh, ());
        surf.commit();
        pump(display, state, &mut [(conn, eq, client)]);
        let shm = client.shm.as_ref().unwrap();
        let file = tempfile::tempfile().unwrap();
        file.set_len(200 * 150 * 4).unwrap();
        let pool = shm.create_pool(file.as_fd(), 200 * 150 * 4, &qh, ());
        let buf = pool.create_buffer(0, 200, 150, 800, wl_shm::Format::Argb8888, &qh, ());
        pool.destroy();
        surf.attach(Some(&buf), 0, 0);
        surf.commit();
        pump(display, state, &mut [(conn, eq, client)]);
        state.active_view_id.expect("mapped view")
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state =
        GefachState::new(dh, "ptr-raise".into(), None, Some(tmp.path().to_path_buf()), false);
    let (conn_a, mut eq_a, mut a) = {
        let (srv, cli) = UnixStream::pair().unwrap();
        display.handle().insert_client(srv, Arc::new(GefachClientState::default())).unwrap();
        let conn = Connection::from_socket(cli).unwrap();
        let eq = conn.new_event_queue::<Client>();
        let _reg = conn.display().get_registry(&eq.handle(), ());
        (conn, eq, Client::default())
    };
    let (conn_b, mut eq_b, mut b) = {
        let (srv, cli) = UnixStream::pair().unwrap();
        display.handle().insert_client(srv, Arc::new(GefachClientState::default())).unwrap();
        let conn = Connection::from_socket(cli).unwrap();
        let eq = conn.new_event_queue::<Client>();
        let _reg = conn.display().get_registry(&eq.handle(), ());
        (conn, eq, Client::default())
    };
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );

    let id_a = map_window(&mut display, &mut state, &conn_a, &mut eq_a, &mut a);
    let id_b = map_window(&mut display, &mut state, &conn_b, &mut eq_b, &mut b);
    for id in [id_a, id_b] {
        let idx = state.view_index_by_id(id).unwrap();
        state.views[idx].location = Point::new(100, 100);
        state.views[idx].placed = true;
    }
    state.cursor_pos = Point::new(140.0, 140.0);
    state.sync_pointer_focus();
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    let enters_before = a.enters;
    state.raise_view(id_a);
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert!(a.enters > enters_before, "raising a window under a still cursor sends enter");

    a.axes = 0;
    b.axes = 0;
    handle_input_event(
        &mut state,
        InputEvent::PointerAxis {
            horizontal: 0.0,
            vertical: 10.0,
            horizontal_v120: None,
            vertical_v120: Some(120),
            source: AxisSource::Wheel,
            time_msec: 5,
        },
    );
    pump(
        &mut display,
        &mut state,
        &mut [(&conn_a, &mut eq_a, &mut a), (&conn_b, &mut eq_b, &mut b)],
    );
    assert_eq!(a.axes, 1, "wheel goes to the window now under the cursor");
    assert_eq!(b.axes, 0);
}

#[test]
fn keybind_hides_press_and_release_from_the_client() {
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use wayland_client::protocol::{
        wl_compositor, wl_keyboard, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_server::Display;

    use gefach::actions::Action;
    use gefach::config::keybind::{Keybind, KeybindTrigger};
    use gefach::input::{InputEvent, KeyState, handle_input_event};
    use gefach::state::{GefachClientState, GefachState};

    #[derive(Default)]
    struct Client {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        seat: Option<wl_seat::WlSeat>,
        keyboard: Option<wl_keyboard::WlKeyboard>,
        xdg_wm_base: Option<xdg_wm_base::XdgWmBase>,
        keys: Vec<(u32, bool)>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Client {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => {
                        state.compositor = Some(reg.bind(name, version.min(6), qh, ()));
                    }
                    "wl_shm" => state.shm = Some(reg.bind(name, version.min(1), qh, ())),
                    "wl_seat" => state.seat = Some(reg.bind(name, version.min(8), qh, ())),
                    "xdg_wm_base" => {
                        state.xdg_wm_base = Some(reg.bind(name, version.min(5), qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }
    impl Dispatch<wl_compositor::WlCompositor, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wayland_client::protocol::wl_buffer::WlBuffer, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wayland_client::protocol::wl_buffer::WlBuffer,
            _: wayland_client::protocol::wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_seat::WlSeat, ()> for Client {
        fn event(
            state: &mut Self,
            seat: &wl_seat::WlSeat,
            ev: wl_seat::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_seat::Event::Capabilities {
                capabilities: WEnum::Value(caps),
            } = ev
            {
                if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                    state.keyboard = Some(seat.get_keyboard(qh, ()));
                }
            }
        }
    }
    impl Dispatch<wl_keyboard::WlKeyboard, ()> for Client {
        fn event(
            state: &mut Self,
            _: &wl_keyboard::WlKeyboard,
            ev: wl_keyboard::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(st),
                ..
            } = ev
            {
                state.keys.push((key, st == wl_keyboard::KeyState::Pressed));
            }
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Client {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for Client {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Client {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    fn pump(
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        conn: &Connection,
        eq: &mut wayland_client::EventQueue<Client>,
        client: &mut Client,
    ) {
        for _ in 0..4 {
            let _ = conn.flush();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            display.flush_clients().unwrap();
            eq.dispatch_pending(client).unwrap();
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            eq.dispatch_pending(client).unwrap();
        }
    }

    fn tap(state: &mut GefachState, keycode: u32, pressed: bool, time_msec: u32) {
        handle_input_event(
            state,
            InputEvent::Keyboard {
                keycode,
                state: if pressed {
                    KeyState::Pressed
                } else {
                    KeyState::Released
                },
                time_msec,
            },
        );
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state =
        GefachState::new(dh, "bind-swallow".into(), None, Some(tmp.path().to_path_buf()), false);
    let (srv, cli) = UnixStream::pair().unwrap();
    display.handle().insert_client(srv, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(cli).unwrap();
    let mut eq = conn.new_event_queue::<Client>();
    let _reg = conn.display().get_registry(&eq.handle(), ());
    let mut client = Client::default();
    pump(&mut display, &mut state, &conn, &mut eq, &mut client);

    let qh = eq.handle();
    let surf = client.compositor.as_ref().unwrap().create_surface(&qh, ());
    let xs = client.xdg_wm_base.as_ref().unwrap().get_xdg_surface(&surf, &qh, ());
    let _tl = xs.get_toplevel(&qh, ());
    surf.commit();
    pump(&mut display, &mut state, &conn, &mut eq, &mut client);
    let file = tempfile::tempfile().unwrap();
    file.set_len(200 * 150 * 4).unwrap();
    let pool = client.shm.as_ref().unwrap().create_pool(file.as_fd(), 200 * 150 * 4, &qh, ());
    let buf = pool.create_buffer(0, 200, 150, 800, wl_shm::Format::Argb8888, &qh, ());
    pool.destroy();
    surf.attach(Some(&buf), 0, 0);
    surf.commit();
    pump(&mut display, &mut state, &conn, &mut eq, &mut client);
    assert!(state.active_view_id.is_some());

    let trigger = Keybind::parse_trigger("W-S-r").unwrap();
    let KeybindTrigger::Keysym {
        modifiers,
        keysym,
    } = trigger
    else {
        panic!("W-S-r is a keysym bind");
    };
    state.rc.keybinds.insert(
        0,
        Keybind {
            raw_spec: "W-S-r".into(),
            trigger,
            modifiers,
            keysym,
            on_release: false,
            allow_when_locked: false,
            actions: vec![Action::Reconfigure],
        },
    );

    client.keys.clear();
    state.rc.keyboard_layouts = vec![
        gefach::config::KeyboardLayoutConfig::from_code("us"),
        gefach::config::KeyboardLayoutConfig::from_code("ru"),
    ];
    state.seat.keyboard.reload_keymap("us,ru");
    state.set_layout_index(1);
    pump(&mut display, &mut state, &conn, &mut eq, &mut client);
    client.keys.clear();

    tap(&mut state, 125, true, 1);
    tap(&mut state, 42, true, 2);
    tap(&mut state, 19, true, 3);
    assert!(state.consumed_keys.contains(&19), "press is remembered across reconfigure");
    state.reconfigure();
    assert!(state.consumed_keys.contains(&19), "reconfigure keeps the swallowed press");
    tap(&mut state, 19, false, 4);
    tap(&mut state, 42, false, 5);
    tap(&mut state, 125, false, 6);
    tap(&mut state, 20, true, 7);
    tap(&mut state, 20, false, 8);
    pump(&mut display, &mut state, &conn, &mut eq, &mut client);

    assert!(state.pending_reconfigure, "W-S-r runs the compositor bind");
    assert!(!client.keys.iter().any(|(code, _)| *code == 19), "bound key stays in the compositor");
    assert_eq!(
        client.keys.iter().filter(|(code, _)| *code == 20).copied().collect::<Vec<_>>(),
        vec![(20, true), (20, false)]
    );
}

/// Firefox sets one clipboard source on every `wl_data_device` it owns.
/// The second `set_selection` must not be a fatal "data source already used".
#[test]
fn firefox_copy_reuses_one_data_source_on_two_devices() {
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use gefach::state::{GefachClientState, GefachState};
    use wayland_client::protocol::{
        wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source, wl_registry, wl_seat,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle};
    use wayland_server::Display;

    #[derive(Default)]
    struct Clip {
        seat: Option<wl_seat::WlSeat>,
        manager: Option<wl_data_device_manager::WlDataDeviceManager>,
        cancelled: u32,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Clip {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_seat" => state.seat = Some(reg.bind(name, version.min(5), qh, ())),
                    "wl_data_device_manager" => {
                        state.manager = Some(reg.bind(name, version.min(3), qh, ()))
                    }
                    _ => {}
                }
            }
        }
    }
    impl Dispatch<wl_seat::WlSeat, ()> for Clip {
        fn event(
            _: &mut Self,
            _: &wl_seat::WlSeat,
            _: wl_seat::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for Clip {
        fn event(
            _: &mut Self,
            _: &wl_data_device_manager::WlDataDeviceManager,
            _: wl_data_device_manager::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_data_device::WlDataDevice, ()> for Clip {
        fn event(
            _: &mut Self,
            _: &wl_data_device::WlDataDevice,
            _: wl_data_device::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_data_offer::WlDataOffer, ()> for Clip {
        fn event(
            _: &mut Self,
            _: &wl_data_offer::WlDataOffer,
            _: wl_data_offer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_data_source::WlDataSource, ()> for Clip {
        fn event(
            state: &mut Self,
            _: &wl_data_source::WlDataSource,
            ev: wl_data_source::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if matches!(ev, wl_data_source::Event::Cancelled) {
                state.cancelled += 1;
            }
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state =
        GefachState::new(dh, "firefox-copy".into(), None, Some(tmp.path().to_path_buf()), false);
    let (srv, cli) = UnixStream::pair().unwrap();
    display.handle().insert_client(srv, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(cli).unwrap();
    let mut eq = conn.new_event_queue::<Clip>();
    let qh = eq.handle();
    let _reg = conn.display().get_registry(&qh, ());
    let mut clip = Clip::default();

    let pump = |display: &mut Display<GefachState>,
                state: &mut GefachState,
                conn: &Connection,
                eq: &mut wayland_client::EventQueue<Clip>,
                clip: &mut Clip| {
        for _ in 0..4 {
            conn.flush().unwrap();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            display.flush_clients().unwrap();
            eq.dispatch_pending(clip).unwrap();
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            eq.dispatch_pending(clip).unwrap();
        }
    };
    pump(&mut display, &mut state, &conn, &mut eq, &mut clip);

    let seat = clip.seat.as_ref().unwrap();
    let manager = clip.manager.as_ref().unwrap();
    let first = manager.get_data_device(seat, &qh, ());
    let second = manager.get_data_device(seat, &qh, ());
    let source = manager.create_data_source(&qh, ());
    source.offer("text/plain".to_string());
    source.offer("text/plain;charset=utf-8".to_string());
    first.set_selection(Some(&source), 1);
    pump(&mut display, &mut state, &conn, &mut eq, &mut clip);
    assert!(state.data_device_state.clipboard.is_some(), "first set_selection owns the clipboard");

    second.set_selection(Some(&source), 2);
    pump(&mut display, &mut state, &conn, &mut eq, &mut clip);
    assert!(
        state.data_device_state.clipboard.is_some(),
        "second set_selection keeps the clipboard"
    );
    assert_eq!(clip.cancelled, 0, "reusing the source must not cancel it");
}

#[test]
fn disable_floating_render_paints_only_the_dragged_frame() {
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use wayland_client::protocol::{wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface};
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
    use wayland_server::Display;
    use wayland_server::Resource;
    use wayland_server::protocol::wl_surface::WlSurface;

    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::render::{RenderItem, collect_output_render_items};
    use gefach::state::{GefachClientState, GefachState, InteractiveMove, InteractiveResize};
    use gefach::types::Subpixel;
    use gefach::view::ssd::ResizeEdge;
    use gefach::wayland::xdg_shell::{ToplevelHandle, ToplevelInner};

    #[derive(Default)]
    struct Client {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Client {
        fn event(
            state: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => {
                        state.compositor = Some(reg.bind(name, version.min(6), qh, ()));
                    }
                    "wl_shm" => state.shm = Some(reg.bind(name, version.min(1), qh, ())),
                    _ => {}
                }
            }
        }
    }
    impl Dispatch<wl_compositor::WlCompositor, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wayland_client::protocol::wl_buffer::WlBuffer, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wayland_client::protocol::wl_buffer::WlBuffer,
            _: wayland_client::protocol::wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "float-frame".into(),
        None,
        Some(tmp.path().to_path_buf()),
        false,
    );
    state.boot_splash = false;
    let mode = OutputModeInfo {
        width: 1280,
        height: 720,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "TEST-1".into(),
        "test".into(),
        (320, 180),
        Subpixel::Unknown,
        vec![mode],
        mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    ));

    let (srv, cli) = UnixStream::pair().unwrap();
    let server_client =
        display.handle().insert_client(srv, Arc::new(GefachClientState::default())).unwrap();
    let server_id = server_client.id();
    let conn = Connection::from_socket(cli).unwrap();
    let mut eq = conn.new_event_queue::<Client>();
    let qh = eq.handle();
    let _reg = conn.display().get_registry(&qh, ());
    let mut client = Client::default();
    for _ in 0..4 {
        conn.flush().unwrap();
        display.dispatch_clients(&mut state).unwrap();
        state.after_dispatch();
        display.flush_clients().unwrap();
        eq.dispatch_pending(&mut client).unwrap();
        if let Some(guard) = eq.prepare_read() {
            let _ = guard.read();
        }
        eq.dispatch_pending(&mut client).unwrap();
    }

    let (w, h) = (200i32, 120i32);

    let server_of = |display: &Display<GefachState>, proxy: &wl_surface::WlSurface| -> WlSurface {
        let object = display
            .handle()
            .backend_handle()
            .object_for_protocol_id(
                server_id.clone(),
                <WlSurface as Resource>::interface(),
                <wl_surface::WlSurface as Proxy>::id(proxy).protocol_id(),
            )
            .unwrap();
        <WlSurface as Resource>::from_id(&display.handle(), object).unwrap()
    };

    let mut map = |display: &mut Display<GefachState>,
                   state: &mut GefachState,
                   at: Point<i32, gefach::types::Logical>|
     -> (u64, WlSurface) {
        let stride = w * 4;
        let bytes = (stride * h) as usize;
        let file = tempfile::tempfile().unwrap();
        file.set_len(bytes as u64).unwrap();
        let pool = client.shm.as_ref().unwrap().create_pool(file.as_fd(), bytes as i32, &qh, ());
        let buf = pool.create_buffer(0, w, h, stride, wl_shm::Format::Argb8888, &qh, ());
        pool.destroy();
        let surf = client.compositor.as_ref().unwrap().create_surface(&qh, ());
        surf.attach(Some(&buf), 0, 0);
        surf.commit();
        for _ in 0..4 {
            conn.flush().unwrap();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            display.flush_clients().unwrap();
            eq.dispatch_pending(&mut client).unwrap();
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            eq.dispatch_pending(&mut client).unwrap();
        }
        let server = server_of(display, &surf);
        let handle = ToplevelHandle {
            inner: Arc::new(Mutex::new(ToplevelInner {
                wl_surface: Some(server.clone()),
                geometry: Some(Rectangle::new(Point::new(0, 0), Size::new(w, h))),
                title: "Frame".into(),
                title_serial: 1,
                ..ToplevelInner::default()
            })),
        };
        let id = state.register_new_view(handle, true);
        let idx = state.view_index_by_id(id).unwrap();
        state.views[idx].location = at;
        state.views[idx].placed = true;
        (id, server)
    };

    let (id_a, surf_a) = map(&mut display, &mut state, Point::new(40, 80));
    let (id_b, surf_b) = map(&mut display, &mut state, Point::new(360, 80));

    let painted = |state: &mut GefachState, surface: &WlSurface| -> bool {
        collect_output_render_items(state, "TEST-1", false).iter().any(|item| match item {
            RenderItem::Surface {
                surface: got,
                ..
            } => got == surface,
            _ => false,
        })
    };
    let solid_count = |state: &mut GefachState| -> usize {
        collect_output_render_items(state, "TEST-1", false)
            .iter()
            .filter(|item| matches!(item, RenderItem::Solid { .. }))
            .count()
    };

    assert!(!state.rc.disable_floating_render);
    state.interactive_move = Some(InteractiveMove {
        view_id: id_a,
        start_cursor: Point::from((0.0, 0.0)),
        start_location: Point::new(40, 80),
        pending_snap: None,
    });
    assert!(painted(&mut state, &surf_a), "default keeps the dragged buffer");
    assert!(painted(&mut state, &surf_b));

    state.rc.disable_floating_render = true;
    assert!(!painted(&mut state, &surf_a), "the dragged buffer is omitted");
    assert!(painted(&mut state, &surf_b), "a resting window still paints");
    let with_ssd = solid_count(&mut state);
    assert!(with_ssd >= 3, "server borders stay, count {with_ssd}");

    state.interactive_move = None;
    state.interactive_resize = Some(InteractiveResize {
        view_id: id_a,
        edges: ResizeEdge::Right,
        start_cursor: Point::from((0.0, 0.0)),
        start_client: Rectangle::new(Point::new(40, 80), Size::new(w, h)),
        last_configured_size: Size::new(w, h),
    });
    assert!(painted(&mut state, &surf_a), "resize still draws contents");
    state.interactive_resize = None;

    state.toplevel_drag_view = Some(id_b);
    assert!(painted(&mut state, &surf_a));
    assert!(!painted(&mut state, &surf_b), "a toplevel drag hides that buffer");
    state.toplevel_drag_view = None;
    assert!(painted(&mut state, &surf_a));
    assert!(painted(&mut state, &surf_b));

    let idx = state.view_index_by_id(id_a).unwrap();
    state.views[idx].ssd_enabled = false;
    state.views[idx].mark_ssd_dirty();
    let resting = solid_count(&mut state);
    state.interactive_move = Some(InteractiveMove {
        view_id: id_a,
        start_cursor: Point::from((0.0, 0.0)),
        start_location: Point::new(40, 80),
        pending_snap: None,
    });
    assert!(!painted(&mut state, &surf_a));
    let outlined = solid_count(&mut state);
    assert!(
        outlined >= resting + 4,
        "a window without SSD gets a hollow outline ({resting} -> {outlined})"
    );
}

#[test]
fn snap_maximize_uses_cursor_output_and_clips_oversized_csd_until_commit() {
    use std::os::unix::io::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::render::software::SoftwareRenderer;
    use gefach::render::{RenderItem, collect_output_render_items};
    use gefach::state::{GefachClientState, GefachState, InteractiveMove};
    use gefach::types::Color32F;
    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_server::Display;

    #[derive(Default)]
    struct Cli {
        comp: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        wm: Option<xdg_wm_base::XdgWmBase>,
    }
    impl Dispatch<wl_registry::WlRegistry, ()> for Cli {
        fn event(
            c: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => c.comp = Some(reg.bind(name, version.min(4), qh, ())),
                    "wl_shm" => c.shm = Some(reg.bind(name, 1, qh, ())),
                    "xdg_wm_base" => c.wm = Some(reg.bind(name, version.min(5), qh, ())),
                    _ => {}
                }
            }
        }
    }
    impl Dispatch<wl_compositor::WlCompositor, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_buffer::WlBuffer, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_buffer::WlBuffer,
            _: wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Cli {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for Cli {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let mut dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "test-snap-clip".to_string(),
        None,
        Some(tmp.path().to_path_buf()),
        false,
    );
    state.rc.margins.push(gefach::config::rcxml::MarginOverride {
        output: Some("SMALL".to_string()),
        top: 40,
        bottom: 0,
        left: 0,
        right: 0,
    });
    let big_mode = OutputModeInfo {
        width: 1000,
        height: 600,
        refresh_mhz: 60_000,
        preferred: true,
    };
    let small_mode = OutputModeInfo {
        width: 400,
        height: 300,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "BIG".to_string(),
        "big".to_string(),
        (300, 180),
        gefach::types::Subpixel::None,
        vec![big_mode],
        big_mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    ));
    state.outputs.push(OutputState::new(
        &dh,
        "SMALL".to_string(),
        "small".to_string(),
        (200, 150),
        gefach::types::Subpixel::None,
        vec![small_mode],
        small_mode,
        Point::new(1000, 0),
        Transform::Normal,
        1.0,
        false,
    ));
    state.refresh_outputs_and_notify();

    let (srv_sock, cli_sock) = UnixStream::pair().unwrap();
    dh.insert_client(srv_sock, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(cli_sock).unwrap();
    let mut eq = conn.new_event_queue::<Cli>();
    let qh = eq.handle();
    let mut cli = Cli::default();
    let _reg = conn.display().get_registry(&qh, ());
    let pump = |conn: &Connection,
                display: &mut Display<GefachState>,
                state: &mut GefachState,
                eq: &mut wayland_client::EventQueue<Cli>,
                cli: &mut Cli| {
        for _ in 0..3 {
            let _ = conn.flush();
            let _ = display.dispatch_clients(state);
            let _ = display.flush_clients();
            let _ = eq.dispatch_pending(cli);
            let _ = conn.prepare_read().and_then(|g| g.read().ok());
            let _ = eq.dispatch_pending(cli);
        }
    };
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);

    // Oversized red surface (700x500) with a 20px CSD shadow margin on left/top.
    let (bw, bh) = (700i32, 500i32);
    let len = (bw * bh * 4) as usize;
    let file = tempfile::tempfile().unwrap();
    file.set_len(len as u64).unwrap();
    {
        use std::io::Write;
        let mut f = file.try_clone().unwrap();
        let row: Vec<u8> = [0u8, 0, 255, 255].repeat(bw as usize); // BGRA red
        for _ in 0..bh {
            f.write_all(&row).unwrap();
        }
    }
    let pool = cli.shm.as_ref().unwrap().create_pool(file.as_fd(), len as i32, &qh, ());
    let buf = pool.create_buffer(0, bw, bh, bw * 4, wl_shm::Format::Argb8888, &qh, ());
    let surf = cli.comp.as_ref().unwrap().create_surface(&qh, ());
    let xs = cli.wm.as_ref().unwrap().get_xdg_surface(&surf, &qh, ());
    let _tl = xs.get_toplevel(&qh, ());
    xs.set_window_geometry(20, 20, 660, 460);
    surf.attach(Some(&buf), 0, 0);
    surf.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);

    let vid = state.views[0].id;
    let srv_surf = state.views[0].toplevel.wl_surface();
    // Place window so its center stays on BIG (x < 1000) while the pointer snaps on SMALL (x >= 1000).
    state.views[0].location = Point::new(500, 100);
    state.cursor_pos = Point::from((1200.0, 42.0));
    state.interactive_move = Some(InteractiveMove {
        view_id: vid,
        start_cursor: Point::from((600.0, 120.0)),
        start_location: Point::new(500, 100),
        pending_snap: Some(SnapEdge::Maximize),
    });
    state.finish_interactive_grab();

    let small_usable = state.outputs[1].usable_area;
    assert_eq!(small_usable, Rectangle::new(Point::new(1000, 40), Size::new(400, 260)));
    assert_eq!(state.views[0].constrained_outer, Some(small_usable));
    assert!(state.views[0].maximized.is_both());
    let metrics = state.views[0].ssd_metrics(&state.theme, &state.rc);
    let expected_client = gefach::view::snap::outer_to_client_rect(small_usable, metrics);
    assert_eq!(state.views[0].location, expected_client.loc);
    assert_eq!(
        state.views[0].toplevel.inner.lock().unwrap().pending_size,
        Some((expected_client.size.w, expected_client.size.h))
    );

    // Neighbor BIG must receive zero render items for this constrained view.
    let big_items = collect_output_render_items(&mut state, "BIG", false);
    assert!(
        !big_items.iter().any(
            |item| matches!(item, RenderItem::Surface { surface, .. } if surface == &srv_surf)
        ),
        "constrained snap-maximize window must not spill onto BIG"
    );

    // Target SMALL must clamp SSD and pass clip matching client area inside usable_area.
    let small_items = collect_output_render_items(&mut state, "SMALL", false);
    let expected_clip_local = Rectangle::new(
        Point::new(expected_client.loc.x - 1000, expected_client.loc.y),
        expected_client.size,
    );
    let mut saw_surface = false;
    for item in &small_items {
        match item {
            RenderItem::Solid {
                rect,
                ..
            } => {
                assert!(rect.loc.y >= 40, "SSD border spilled into top margin: {rect:?}");
                assert!(rect.loc.x >= 0 && rect.loc.x + rect.size.w <= 400);
                assert!(rect.loc.y + rect.size.h <= 300);
            }
            RenderItem::Pixel {
                pos,
                size,
                ..
            } => {
                assert!(pos.y >= 40, "SSD titlebar spilled into top margin: {pos:?} {size:?}");
                assert!(pos.x >= 0 && pos.x + size.w <= 400);
                assert!(pos.y + size.h <= 300);
            }
            RenderItem::Surface {
                surface,
                clip,
                ..
            } if surface == &srv_surf => {
                saw_surface = true;
                assert_eq!(*clip, Some(expected_clip_local));
            }
            _ => {}
        }
    }
    assert!(saw_surface, "client surface should render on SMALL");

    // SoftwareRenderer must leave the top margin band (y < 40) pure backdrop blue.
    let mut sw = SoftwareRenderer::new();
    sw.render_items(400, 300, Color32F::new(0.0, 0.0, 1.0, 1.0), &small_items);
    for y in 0..40usize {
        for x in 0..400usize {
            let i = (y * 400 + x) * 4;
            assert_eq!(
                &sw.pixels[i..i + 3],
                &[255, 0, 0],
                "top margin pixel ({x},{y}) polluted by snapped window"
            );
        }
    }

    // Check SSD hit-testing matches clamped outer frame.
    let clamped_outer = state.views[0].outer_geometry(&state.theme, &state.rc);
    assert_eq!(clamped_outer, small_usable);
}

#[test]
fn xdg_window_geometry_is_double_buffered_and_shrink_dirties_old_bounds() {
    use std::os::unix::io::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::state::{GefachClientState, GefachState};
    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_server::Display;

    #[derive(Default)]
    struct Cli {
        comp: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        wm: Option<xdg_wm_base::XdgWmBase>,
    }
    impl Dispatch<wl_registry::WlRegistry, ()> for Cli {
        fn event(
            c: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => c.comp = Some(reg.bind(name, version.min(4), qh, ())),
                    "wl_shm" => c.shm = Some(reg.bind(name, 1, qh, ())),
                    "xdg_wm_base" => c.wm = Some(reg.bind(name, version.min(5), qh, ())),
                    _ => {}
                }
            }
        }
    }
    impl Dispatch<wl_compositor::WlCompositor, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_buffer::WlBuffer, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_buffer::WlBuffer,
            _: wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Cli {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for Cli {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let mut dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "test-double-buf".to_string(),
        None,
        Some(tmp.path().to_path_buf()),
        false,
    );
    let mode = OutputModeInfo {
        width: 500,
        height: 400,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "LEFT".to_string(),
        "left".to_string(),
        (200, 160),
        gefach::types::Subpixel::None,
        vec![mode],
        mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    ));
    state.outputs.push(OutputState::new(
        &dh,
        "RIGHT".to_string(),
        "right".to_string(),
        (200, 160),
        gefach::types::Subpixel::None,
        vec![mode],
        mode,
        Point::new(500, 0),
        Transform::Normal,
        1.0,
        false,
    ));
    state.refresh_outputs_and_notify();

    let (srv_sock, cli_sock) = UnixStream::pair().unwrap();
    dh.insert_client(srv_sock, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(cli_sock).unwrap();
    let mut eq = conn.new_event_queue::<Cli>();
    let qh = eq.handle();
    let mut cli = Cli::default();
    let _reg = conn.display().get_registry(&qh, ());
    let pump = |conn: &Connection,
                display: &mut Display<GefachState>,
                state: &mut GefachState,
                eq: &mut wayland_client::EventQueue<Cli>,
                cli: &mut Cli| {
        for _ in 0..3 {
            let _ = conn.flush();
            let _ = display.dispatch_clients(state);
            let _ = display.flush_clients();
            let _ = eq.dispatch_pending(cli);
            let _ = conn.prepare_read().and_then(|g| g.read().ok());
            let _ = eq.dispatch_pending(cli);
        }
    };
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);

    let file = tempfile::tempfile().unwrap();
    file.set_len((700 * 300 * 4) as u64).unwrap();
    let pool = cli.shm.as_ref().unwrap().create_pool(file.as_fd(), 700 * 300 * 4, &qh, ());
    let big_buf = pool.create_buffer(0, 700, 300, 700 * 4, wl_shm::Format::Argb8888, &qh, ());
    let small_buf = pool.create_buffer(0, 200, 150, 200 * 4, wl_shm::Format::Argb8888, &qh, ());
    let surf = cli.comp.as_ref().unwrap().create_surface(&qh, ());
    let xs = cli.wm.as_ref().unwrap().get_xdg_surface(&surf, &qh, ());
    let _tl = xs.get_toplevel(&qh, ());
    xs.set_window_geometry(0, 0, 700, 300);
    surf.attach(Some(&big_buf), 0, 0);
    surf.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);

    state.views[0].location = Point::new(50, 50);
    // Commit once at the spanning location so last_damage_bounds covers both LEFT and RIGHT.
    surf.attach(Some(&big_buf), 0, 0);
    surf.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);

    assert_eq!(state.views[0].toplevel.geometry().size, Size::new(700, 300));

    // Sending set_window_geometry WITHOUT commit must NOT update committed geometry.
    xs.set_window_geometry(0, 0, 200, 150);
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert_eq!(
        state.views[0].toplevel.geometry().size,
        Size::new(700, 300),
        "set_window_geometry must wait for wl_surface.commit"
    );

    // Clear dirty bits, then commit the smaller geometry.
    state.needs_redraw = 0;
    surf.attach(Some(&small_buf), 0, 0);
    surf.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);

    assert_eq!(state.views[0].toplevel.geometry().size, Size::new(200, 150));
    assert!(state.output_needs_redraw(0), "new output LEFT must be dirtied");
    assert!(
        state.output_needs_redraw(1),
        "old overhanging output RIGHT must also be dirtied on shrink"
    );
}

#[test]
fn drag_unmaximize_without_natural_geometry_sends_unmaximized_configure() {
    let (_display, mut state, _tmp, ids) = make_headless_state_with_views(&[("app", "win", 0)]);
    let id = ids[0];
    state.views[0].maximized = gefach::view::MaximizeState {
        horizontal: true,
        vertical: true,
    };
    state.views[0].natural_geometry = None;
    state.views[0].constrained_outer = Some(Rectangle::new(Point::new(0, 0), Size::new(1280, 720)));
    state.views[0].toplevel.set_maximized(true);
    state.views[0].toplevel.set_pending_size(Some((1280, 720)));
    state.views[0].location = Point::new(0, 30);
    state.interactive_move = Some(gefach::state::InteractiveMove {
        view_id: id,
        start_cursor: Point::from((400.0, 10.0)),
        start_location: Point::new(0, 30),
        pending_snap: None,
    });

    state.update_interactive_grab(Point::from((400.0, 300.0)));
    assert!(!state.views[0].maximized.is_any());
    assert!(state.views[0].constrained_outer.is_none());
    assert!(!state.views[0].toplevel.inner.lock().unwrap().maximized);
    assert!(state.views[0].toplevel.inner.lock().unwrap().pending_size.is_none());
    let mv = state.interactive_move.as_ref().unwrap();
    assert_eq!(mv.start_cursor, Point::from((400.0, 300.0)));
    assert_eq!(mv.start_location, state.views[0].location);
}

#[test]
fn xwayland_stale_geometry_and_client_configure_do_not_move_maximized_view() {
    use gefach::xwayland::{self, HostEvent};

    let (_display, mut state, _tmp, ids) = make_headless_state_with_views(&[("xapp", "xwin", 0)]);
    let id = ids[0];
    let xid = 42u32;
    state.views[0].x11_window = Some(xid);
    state.views[0].location = Point::new(100, 100);
    state.views[0].toplevel.inner.lock().unwrap().geometry =
        Some(Rectangle::new(Point::new(0, 0), Size::new(600, 400)));
    state.cursor_pos = Point::from((640.0, 5.0));

    // Seed Xwayland window entry & initial sent geometry.
    xwayland::dispatch(
        &mut state,
        HostEvent::Created {
            id: xid,
        },
    );
    xwayland::sync_views(&mut state);

    // Snap-maximize the X11 view.
    state.snap_view_to_edge(id, SnapEdge::Maximize);
    let max_loc = state.views[0].location;
    let max_size = state.views[0].toplevel.inner.lock().unwrap().pending_size.unwrap();
    xwayland::sync_views(&mut state);

    // Stale ConfigureNotify from earlier drag position must not pull the window off-screen.
    xwayland::dispatch(
        &mut state,
        HostEvent::Geometry {
            id: xid,
            x: 900,
            y: 500,
            w: 600,
            h: 400,
            override_redirect: false,
        },
    );
    assert_eq!(state.views[0].location, max_loc);

    // Client ConfigureRequest while maximized must not override location or size.
    xwayland::dispatch(
        &mut state,
        HostEvent::ClientConfigure {
            id: xid,
            x: 850,
            y: 450,
            w: 600,
            h: 400,
            mask: 1 | 2 | 4 | 8,
        },
    );
    assert_eq!(state.views[0].location, max_loc);
    assert_eq!(
        state.views[0].toplevel.inner.lock().unwrap().geometry.unwrap().size,
        Size::new(max_size.0, max_size.1)
    );
}

#[test]
fn snap_preview_renders_above_other_windows_by_default() {
    use std::os::unix::io::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::render::{RenderItem, collect_output_render_items};
    use gefach::state::{GefachClientState, GefachState};
    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_server::Display;

    #[derive(Default)]
    struct Cli {
        comp: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        wm: Option<xdg_wm_base::XdgWmBase>,
    }
    impl Dispatch<wl_registry::WlRegistry, ()> for Cli {
        fn event(
            c: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => c.comp = Some(reg.bind(name, version.min(4), qh, ())),
                    "wl_shm" => c.shm = Some(reg.bind(name, 1, qh, ())),
                    "xdg_wm_base" => c.wm = Some(reg.bind(name, version.min(5), qh, ())),
                    _ => {}
                }
            }
        }
    }
    impl Dispatch<wl_compositor::WlCompositor, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_buffer::WlBuffer, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_buffer::WlBuffer,
            _: wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Cli {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for Cli {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let mut dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "test-snap-layer".to_string(),
        None,
        Some(tmp.path().to_path_buf()),
        false,
    );
    let mode = OutputModeInfo {
        width: 800,
        height: 600,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "OUT".to_string(),
        "out".to_string(),
        (300, 200),
        gefach::types::Subpixel::None,
        vec![mode],
        mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    ));
    state.refresh_outputs_and_notify();

    let (srv_sock, cli_sock) = UnixStream::pair().unwrap();
    dh.insert_client(srv_sock, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(cli_sock).unwrap();
    let mut eq = conn.new_event_queue::<Cli>();
    let qh = eq.handle();
    let mut cli = Cli::default();
    let _reg = conn.display().get_registry(&qh, ());
    let pump = |conn: &Connection,
                display: &mut Display<GefachState>,
                state: &mut GefachState,
                eq: &mut wayland_client::EventQueue<Cli>,
                cli: &mut Cli| {
        for _ in 0..3 {
            let _ = conn.flush();
            let _ = display.dispatch_clients(state);
            let _ = display.flush_clients();
            let _ = eq.dispatch_pending(cli);
            let _ = conn.prepare_read().and_then(|g| g.read().ok());
            let _ = eq.dispatch_pending(cli);
        }
    };
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);

    let file = tempfile::tempfile().unwrap();
    file.set_len((200 * 150 * 4) as u64).unwrap();
    let pool = cli.shm.as_ref().unwrap().create_pool(file.as_fd(), 200 * 150 * 4, &qh, ());
    let buf = pool.create_buffer(0, 200, 150, 200 * 4, wl_shm::Format::Argb8888, &qh, ());
    let surf = cli.comp.as_ref().unwrap().create_surface(&qh, ());
    let xs = cli.wm.as_ref().unwrap().get_xdg_surface(&surf, &qh, ());
    let _tl = xs.get_toplevel(&qh, ());
    xs.set_window_geometry(0, 0, 200, 150);
    surf.attach(Some(&buf), 0, 0);
    surf.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);

    let preview = Rectangle::new(Point::new(0, 0), Size::new(400, 600));
    state.snap_preview = Some(gefach::view::snap::SnapPreview::settled(SnapEdge::Left, preview));
    let srv_surf = state.views[0].toplevel.wl_surface();

    // Default: snap preview renders after (above) the window surface.
    assert!(state.rc.snap_overlay_on_top);
    let items_above = collect_output_render_items(&mut state, "OUT", false);
    let surf_idx = items_above
        .iter()
        .position(|i| matches!(i, RenderItem::Surface { surface, .. } if surface == &srv_surf))
        .expect("window surface painted");
    let preview_idx = items_above
        .iter()
        .position(|i| matches!(i, RenderItem::Solid { rect, .. } if *rect == preview))
        .expect("snap preview painted");
    assert!(preview_idx > surf_idx, "snap preview must render above windows by default");

    // Explicit opt-out: <placement>below</placement> renders snap preview below windows.
    state.rc.snap_overlay_on_top = false;
    let items_below = collect_output_render_items(&mut state, "OUT", false);
    let surf_idx_b = items_below
        .iter()
        .position(|i| matches!(i, RenderItem::Surface { surface, .. } if surface == &srv_surf))
        .expect("window surface painted");
    let preview_idx_b = items_below
        .iter()
        .position(|i| matches!(i, RenderItem::Solid { rect, .. } if *rect == preview))
        .expect("snap preview painted");
    assert!(preview_idx_b < surf_idx_b, "below placement must render snap preview under windows");
}

#[test]
fn snap_preview_animation_lifecycle_and_edge_switch() {
    use std::time::{Duration, Instant};

    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::render::{RenderItem, collect_output_render_items};
    use gefach::state::InteractiveMove;

    let (_display, mut state, _tmp, ids) = make_headless_state_with_views(&[("app", "win", 0)]);
    let dh = state.display_handle.clone();
    let mode = OutputModeInfo {
        width: 800,
        height: 600,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "OUT".to_string(),
        "out".to_string(),
        (300, 200),
        gefach::types::Subpixel::None,
        vec![mode],
        mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    ));
    state.refresh_outputs_and_notify();
    state.views[0].ssd_enabled = false;
    state.rc.snap_overlay_animation_enabled = true;
    state.rc.snap_overlay_animation_duration_ms = 200;

    state.interactive_move = Some(InteractiveMove {
        view_id: ids[0],
        start_cursor: Point::from((400.0, 300.0)),
        start_location: Point::new(100, 100),
        pending_snap: None,
    });

    // Entering top edge starts animation.
    state.update_interactive_grab(Point::from((400.0, 2.0)));
    let first = state.snap_preview.expect("top preview started");
    assert_eq!(first.edge, SnapEdge::Maximize);
    assert!(!first.animation_done);
    assert_eq!(state.snap_preview_animating_rect(), Some(first.target));

    // Moving along the same edge preserves started_at.
    std::thread::sleep(Duration::from_millis(5));
    state.update_interactive_grab(Point::from((450.0, 2.0)));
    let same = state.snap_preview.expect("top preview still active");
    assert_eq!(same.started_at, first.started_at);

    // Switching to a corner restarts the animation.
    state.update_interactive_grab(Point::from((2.0, 2.0)));
    let corner = state.snap_preview.expect("corner preview started");
    assert_eq!(corner.edge, SnapEdge::TopLeft);
    assert!(corner.started_at > first.started_at);

    // Right at t = 0, preview is fully transparent (no solid quads emitted) and stays animating.
    let now = Instant::now();
    // Keep started_at ahead of the render timestamp so the t == 0 frame is
    // deterministic even when the machine is loaded.
    state.snap_preview.as_mut().unwrap().started_at = now + Duration::from_secs(1);
    let items_t0 = collect_output_render_items(&mut state, "OUT", false);
    assert!(!items_t0.iter().any(|i| matches!(i, RenderItem::Solid { .. })));
    assert!(state.snap_preview_animating_rect().is_some());

    // Mid-animation: preview is smaller than target, anchored at TopLeft (0, 0), with alpha < full.
    let target = corner.target;
    state.snap_preview.as_mut().unwrap().started_at = now - Duration::from_secs_f64(0.2 * 0.6125);
    let items_mid = collect_output_render_items(&mut state, "OUT", false);
    let (mid_rect, mid_color) = items_mid
        .iter()
        .find_map(|i| match i {
            RenderItem::Solid {
                rect,
                color,
            } => Some((*rect, *color)),
            _ => None,
        })
        .expect("mid-animation fill rendered");
    assert_eq!(mid_rect.loc, target.loc);
    assert!(mid_rect.size.w < target.size.w && mid_rect.size.w > target.size.w / 2);
    assert!(mid_rect.size.h < target.size.h && mid_rect.size.h > target.size.h / 2);
    let full_fill_a = (0x55 as f32) / 255.0;
    assert!(mid_color.a > 0.0 && mid_color.a < full_fill_a);
    assert!(state.snap_preview_animating_rect().is_some());

    // After duration: exact target rect, full fill alpha, animation marked done.
    state.snap_preview.as_mut().unwrap().started_at = now - Duration::from_millis(250);
    let items_done = collect_output_render_items(&mut state, "OUT", false);
    let (done_rect, done_color) = items_done
        .iter()
        .find_map(|i| match i {
            RenderItem::Solid {
                rect,
                color,
            } => Some((*rect, *color)),
            _ => None,
        })
        .expect("settled fill rendered");
    assert_eq!(done_rect, target);
    assert!((done_color.a - full_fill_a).abs() < 1e-4);
    assert!(state.snap_preview_animating_rect().is_none());
}

#[test]
fn subsurface_sync_caches_commits_and_position_until_parent_commit() {
    use std::os::unix::io::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::render::{RenderItem, collect_output_render_items};
    use gefach::state::{GefachClientState, GefachState};
    use gefach::wayland::compositor::{SurfaceData, surface_hit_test};
    use wayland_client::protocol::{
        wl_buffer, wl_callback, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_subcompositor,
        wl_subsurface, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
    use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_server::Display;

    #[derive(Default)]
    struct Cli {
        comp: Option<wl_compositor::WlCompositor>,
        subcomp: Option<wl_subcompositor::WlSubcompositor>,
        shm: Option<wl_shm::WlShm>,
        wm: Option<xdg_wm_base::XdgWmBase>,
        viewporter: Option<wp_viewporter::WpViewporter>,
        released: Vec<u32>,
        frame_done: u32,
    }
    impl Dispatch<wl_registry::WlRegistry, ()> for Cli {
        fn event(
            c: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => c.comp = Some(reg.bind(name, version.min(4), qh, ())),
                    "wl_subcompositor" => c.subcomp = Some(reg.bind(name, 1, qh, ())),
                    "wl_shm" => c.shm = Some(reg.bind(name, 1, qh, ())),
                    "xdg_wm_base" => c.wm = Some(reg.bind(name, version.min(5), qh, ())),
                    "wp_viewporter" => c.viewporter = Some(reg.bind(name, 1, qh, ())),
                    _ => {}
                }
            }
        }
    }
    impl Dispatch<wl_compositor::WlCompositor, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_subcompositor::WlSubcompositor, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_subcompositor::WlSubcompositor,
            _: wl_subcompositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_subsurface::WlSubsurface, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_subsurface::WlSubsurface,
            _: wl_subsurface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_buffer::WlBuffer, ()> for Cli {
        fn event(
            c: &mut Self,
            buf: &wl_buffer::WlBuffer,
            ev: wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if matches!(ev, wl_buffer::Event::Release) {
                c.released.push(buf.id().protocol_id());
            }
        }
    }
    impl Dispatch<wl_callback::WlCallback, ()> for Cli {
        fn event(
            c: &mut Self,
            _: &wl_callback::WlCallback,
            ev: wl_callback::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if matches!(ev, wl_callback::Event::Done { .. }) {
                c.frame_done += 1;
            }
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Cli {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for Cli {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wp_viewporter::WpViewporter, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wp_viewporter::WpViewporter,
            _: wp_viewporter::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wp_viewport::WpViewport, ()> for Cli {
        fn event(
            _: &mut Self,
            _: &wp_viewport::WpViewport,
            _: wp_viewport::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let mut dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "test-subsurface-sync".to_string(),
        None,
        Some(tmp.path().to_path_buf()),
        false,
    );
    let mode = OutputModeInfo {
        width: 800,
        height: 600,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "OUT".to_string(),
        "out".to_string(),
        (300, 200),
        gefach::types::Subpixel::None,
        vec![mode],
        mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    ));
    state.refresh_outputs_and_notify();

    let (srv_sock, cli_sock) = UnixStream::pair().unwrap();
    dh.insert_client(srv_sock, Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(cli_sock).unwrap();
    let mut eq = conn.new_event_queue::<Cli>();
    let qh = eq.handle();
    let mut cli = Cli::default();
    let _reg = conn.display().get_registry(&qh, ());

    let pump = |conn: &Connection,
                display: &mut Display<GefachState>,
                state: &mut GefachState,
                eq: &mut wayland_client::EventQueue<Cli>,
                cli: &mut Cli| {
        for _ in 0..3 {
            let _ = conn.flush();
            let _ = display.dispatch_clients(state);
            let _ = display.flush_clients();
            let _ = eq.dispatch_pending(cli);
            let _ = conn.prepare_read().and_then(|g| g.read().ok());
            let _ = eq.dispatch_pending(cli);
        }
    };
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);

    let len = (200 * 150 * 4) as usize;
    let file = tempfile::tempfile().unwrap();
    file.set_len(len as u64).unwrap();
    let pool = cli.shm.as_ref().unwrap().create_pool(file.as_fd(), len as i32, &qh, ());
    let p_buf = pool.create_buffer(0, 100, 100, 400, wl_shm::Format::Argb8888, &qh, ());
    let c_buf1 = pool.create_buffer(0, 200, 150, 800, wl_shm::Format::Argb8888, &qh, ());
    let c_buf2 = pool.create_buffer(0, 160, 120, 640, wl_shm::Format::Argb8888, &qh, ());
    let c_buf3 = pool.create_buffer(0, 80, 60, 320, wl_shm::Format::Argb8888, &qh, ());

    let parent = cli.comp.as_ref().unwrap().create_surface(&qh, ());
    let xs = cli.wm.as_ref().unwrap().get_xdg_surface(&parent, &qh, ());
    let _tl = xs.get_toplevel(&qh, ());
    xs.set_window_geometry(0, 0, 100, 100);
    parent.attach(Some(&p_buf), 0, 0);
    parent.commit();

    let child = cli.comp.as_ref().unwrap().create_surface(&qh, ());
    let sub = cli.subcomp.as_ref().unwrap().get_subsurface(&child, &parent, &qh, ());
    let vp = cli.viewporter.as_ref().unwrap().get_viewport(&child, &qh, ());
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);

    let srv_parent = state.views[0].toplevel.wl_surface();
    let srv_child =
        SurfaceData::of(&srv_parent).unwrap().inner.lock().unwrap().subsurfaces[0].clone();

    // New subsurface starts synchronized: child commit & set_position must not apply yet.
    sub.set_position(15, 25);
    vp.set_source(0.0, 0.0, 120.0, 90.0);
    child.attach(Some(&c_buf1), 0, 0);
    child.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);

    {
        let st = SurfaceData::of(&srv_child).unwrap();
        let cst = st.inner.lock().unwrap();
        assert_eq!(cst.subsurface_pos, Point::new(0, 0));
        assert_eq!(cst.logical_size(), Size::new(0, 0));
        assert!(cst.buffer.is_none());
    }

    // Replacing a cached buffer while still synced immediately releases the superseded buffer.
    child.attach(Some(&c_buf2), 0, 0);
    let _cb = child.frame(&qh, ());
    child.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert!(
        cli.released.contains(&c_buf1.id().protocol_id()),
        "superseded buffer in synced cache must be released"
    );
    assert!(SurfaceData::of(&srv_child).unwrap().inner.lock().unwrap().buffer.is_none());

    // Parent commit atomically applies child's position, viewport_src size (not 160x120), buffer, and frame cb.
    parent.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    {
        let st = SurfaceData::of(&srv_child).unwrap();
        let cst = st.inner.lock().unwrap();
        assert_eq!(cst.subsurface_pos, Point::new(15, 25));
        assert_eq!(cst.logical_size(), Size::new(120, 90));
        assert!(cst.buffer.is_some());
    }
    state.send_queued_frame_callbacks(1);
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert_eq!(cli.frame_done, 1);

    // place_below(parent) is double-buffered on parent commit and affects both render order and hit-testing.
    sub.place_below(&parent);
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    let before_commit = collect_output_render_items(&mut state, "OUT", false);
    let p_pos = before_commit
        .iter()
        .position(|i| matches!(i, RenderItem::Surface { surface, .. } if surface == &srv_parent))
        .unwrap();
    let c_pos = before_commit
        .iter()
        .position(|i| matches!(i, RenderItem::Surface { surface, .. } if surface == &srv_child))
        .unwrap();
    assert!(c_pos > p_pos, "place_below must wait for parent commit");

    parent.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    let after_below = collect_output_render_items(&mut state, "OUT", false);
    let p_pos = after_below
        .iter()
        .position(|i| matches!(i, RenderItem::Surface { surface, .. } if surface == &srv_parent))
        .unwrap();
    let c_pos = after_below
        .iter()
        .position(|i| matches!(i, RenderItem::Surface { surface, .. } if surface == &srv_child))
        .unwrap();
    assert!(c_pos < p_pos, "place_below must render child behind parent");
    assert_eq!(
        surface_hit_test(&srv_parent, Point::from((30.0, 40.0))).map(|(s, _)| s),
        Some(srv_parent.clone())
    );

    sub.place_above(&parent);
    parent.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    let after_above = collect_output_render_items(&mut state, "OUT", false);
    let p_pos = after_above
        .iter()
        .position(|i| matches!(i, RenderItem::Surface { surface, .. } if surface == &srv_parent))
        .unwrap();
    let c_pos = after_above
        .iter()
        .position(|i| matches!(i, RenderItem::Surface { surface, .. } if surface == &srv_child))
        .unwrap();
    assert!(c_pos > p_pos, "place_above must render child above parent");
    assert_eq!(
        surface_hit_test(&srv_parent, Point::from((30.0, 40.0))).map(|(s, _)| s),
        Some(srv_child.clone())
    );

    // set_desync flushes cached state immediately, while set_position stays double-buffered.
    vp.set_source(0.0, 0.0, 80.0, 60.0);
    child.attach(Some(&c_buf3), 0, 0);
    child.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert_eq!(SurfaceData::logical_size(&srv_child), Size::new(120, 90));
    sub.set_desync();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert_eq!(SurfaceData::logical_size(&srv_child), Size::new(80, 60));

    sub.set_position(40, 50);
    vp.set_source(0.0, 0.0, 40.0, 30.0);
    child.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert_eq!(SurfaceData::logical_size(&srv_child), Size::new(40, 30));
    assert_eq!(
        SurfaceData::of(&srv_child).unwrap().inner.lock().unwrap().subsurface_pos,
        Point::new(15, 25)
    );
    parent.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert_eq!(
        SurfaceData::of(&srv_child).unwrap().inner.lock().unwrap().subsurface_pos,
        Point::new(40, 50)
    );
}

#[test]
fn burn_my_window_disabled_by_default_and_lifecycle() {
    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::render::burn::{BurnDirection, BurnSource};
    use gefach::render::software::SoftwareRenderer;
    use gefach::render::{RenderItem, collect_output_render_items, presented_surfaces};
    use gefach::state::{GefachClientState, GefachState};
    use gefach::types::Color32F;
    use std::os::fd::AsFd;
    use std::time::{Duration, Instant};
    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle};
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_server::Display;

    #[derive(Default)]
    struct BurnCli {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        xdg_wm_base: Option<xdg_wm_base::XdgWmBase>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for BurnCli {
        fn event(
            c: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => {
                        c.compositor = Some(reg.bind(name, version.min(6), qh, ()));
                    }
                    "wl_shm" => {
                        c.shm = Some(reg.bind(name, version.min(1), qh, ()));
                    }
                    "xdg_wm_base" => {
                        c.xdg_wm_base = Some(reg.bind(name, version.min(3), qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }
    impl Dispatch<wl_compositor::WlCompositor, ()> for BurnCli {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for BurnCli {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for BurnCli {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for BurnCli {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_buffer::WlBuffer, ()> for BurnCli {
        fn event(
            _: &mut Self,
            _: &wl_buffer::WlBuffer,
            _: wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for BurnCli {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for BurnCli {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for BurnCli {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    fn pump(
        conn: &Connection,
        display: &mut Display<GefachState>,
        state: &mut GefachState,
        eq: &mut wayland_client::EventQueue<BurnCli>,
        cli: &mut BurnCli,
    ) {
        for _ in 0..4 {
            let _ = conn.flush();
            let _ = display.dispatch_clients(state);
            state.after_dispatch();
            let _ = display.flush_clients();
            let _ = eq.dispatch_pending(cli);
            if let Some(guard) = eq.prepare_read() {
                let _ = guard.read();
            }
            let _ = eq.dispatch_pending(cli);
        }
    }

    fn make_solid_buf(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<BurnCli>,
        w: i32,
        h: i32,
        bgra: [u8; 4],
    ) -> (std::fs::File, wl_buffer::WlBuffer) {
        let len = (w * h * 4) as usize;
        let mut f = tempfile::tempfile().unwrap();
        let mut data = Vec::with_capacity(len);
        for _ in 0..(w * h) {
            data.extend_from_slice(&bgra);
        }
        std::io::Write::write_all(&mut f, &data).unwrap();
        let pool = shm.create_pool(f.as_fd(), len as i32, qh, ());
        let buf = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, qh, ());
        pool.destroy();
        (f, buf)
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let mut dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "test-burn-my-window".to_string(),
        None,
        Some(tmp.path().to_path_buf()),
        false,
    );
    let mode = OutputModeInfo {
        width: 400,
        height: 300,
        refresh_mhz: 60_000,
        preferred: true,
    };
    state.outputs.push(OutputState::new(
        &dh,
        "OUT".to_string(),
        "out".to_string(),
        (300, 200),
        gefach::types::Subpixel::None,
        vec![mode],
        mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    ));
    state.workspaces.reconfigure(&gefach::config::rcxml::RcXml {
        workspace_names: vec!["1".into(), "2".into()],
        ..Default::default()
    });
    assert!(!state.rc.burn_my_window_enable_on_open);
    assert!(!state.rc.burn_my_window_enable_on_close);

    let (srv_sock, cli_sock) = std::os::unix::net::UnixStream::pair().unwrap();
    dh.insert_client(srv_sock, std::sync::Arc::new(GefachClientState::default())).unwrap();
    let conn = Connection::from_socket(cli_sock).unwrap();
    let mut eq = conn.new_event_queue::<BurnCli>();
    let qh = eq.handle();
    let _reg = conn.display().get_registry(&qh, ());
    let mut cli = BurnCli::default();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);

    let comp = cli.compositor.clone().unwrap();
    let shm = cli.shm.clone().unwrap();
    let wm = cli.xdg_wm_base.clone().unwrap();
    let (_f1, buf_blue) = make_solid_buf(&shm, &qh, 100, 80, [255, 0, 0, 255]);

    // 1. Disabled by default: opening and closing produces no burn animations.
    let s1 = comp.create_surface(&qh, ());
    let x1 = wm.get_xdg_surface(&s1, &qh, ());
    let t1 = x1.get_toplevel(&qh, ());
    s1.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    s1.attach(Some(&buf_blue), 0, 0);
    s1.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert!(state.burn_animations.is_empty());
    t1.destroy();
    x1.destroy();
    s1.destroy();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert!(state.burn_animations.is_empty());
    assert!(state.views.is_empty());

    // 2. enable-on-open=yes, enable-on-close=no: opening emits BurnWindow, keeps surface presented,
    // retires boot_splash; closing produces no burn animation.
    state.rc.burn_my_window_enable_on_open = true;
    state.rc.burn_my_window_enable_on_close = false;
    state.rc.burn_my_window_duration_ms = 500;
    state.boot_splash = true;

    let s2 = comp.create_surface(&qh, ());
    let x2 = wm.get_xdg_surface(&s2, &qh, ());
    let t2 = x2.get_toplevel(&qh, ());
    s2.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    s2.attach(Some(&buf_blue), 0, 0);
    s2.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    let srv_s2 = state.views[0].toplevel.wl_surface();
    assert_eq!(state.burn_animations.len(), 1);
    assert_eq!(state.burn_animations[0].direction, BurnDirection::Open);

    let open_items = collect_output_render_items(&mut state, "OUT", false);
    assert!(open_items.iter().any(|i| matches!(
        i,
        RenderItem::BurnWindow {
            direction: BurnDirection::Open,
            ..
        }
    )));
    assert!(presented_surfaces(&open_items).contains(&srv_s2));
    assert!(!state.boot_splash, "opening BurnWindow should still retire boot splash");

    let expired = state.burn_animations[0].started_at + Duration::from_millis(600);
    assert!(state.tick_burn_animations(expired));
    assert!(state.burn_animations.is_empty());

    t2.destroy();
    x2.destroy();
    s2.destroy();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert!(state.views.is_empty());
    assert!(state.burn_animations.is_empty());

    // 3. enable-on-open=no, enable-on-close=yes: opening emits no burn animation; closing via
    // xdg_toplevel.destroy creates a Close snapshot and renders fire in SoftwareRenderer.
    state.rc.burn_my_window_enable_on_open = false;
    state.rc.burn_my_window_enable_on_close = true;

    let s2c = comp.create_surface(&qh, ());
    let x2c = wm.get_xdg_surface(&s2c, &qh, ());
    let t2c = x2c.get_toplevel(&qh, ());
    s2c.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    s2c.attach(Some(&buf_blue), 0, 0);
    s2c.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert!(state.burn_animations.is_empty());

    t2c.destroy();
    x2c.destroy();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    s2c.destroy();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert!(state.views.is_empty());
    assert_eq!(state.burn_animations.len(), 1);
    assert_eq!(state.burn_animations[0].direction, BurnDirection::Close);
    assert!(matches!(state.burn_animations[0].source, BurnSource::ClosedSnapshot(_)));

    // Set progress to ~0.5 and render with SoftwareRenderer for both Fire and DoomFire.
    state.burn_animations[0].started_at = Instant::now() - Duration::from_millis(250);
    for theme in [
        gefach::render::burn::BurnMyWindowTheme::Fire,
        gefach::render::burn::BurnMyWindowTheme::DoomFire,
    ] {
        state.burn_animations[0].theme = theme;
        let close_items = collect_output_render_items(&mut state, "OUT", false);
        let mut sw = SoftwareRenderer::new();
        sw.render_items(400, 300, Color32F::new(0.0, 0.0, 0.0, 1.0), &close_items);
        let saw_fire =
            sw.pixels.chunks_exact(4).any(|px| px[2] > 180 && px[2] > px[0].saturating_add(80));
        assert!(saw_fire, "SoftwareRenderer should draw fire pixels on closing window ({theme:?})");
    }

    let done_at = Instant::now() + Duration::from_millis(500);
    state.tick_burn_animations(done_at);
    assert!(state.burn_animations.is_empty());

    // 4. GTK-style null-buffer attach+commit before xdg_toplevel.destroy still captures snapshot.
    let s3 = comp.create_surface(&qh, ());
    let x3 = wm.get_xdg_surface(&s3, &qh, ());
    let t3 = x3.get_toplevel(&qh, ());
    s3.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    s3.attach(Some(&buf_blue), 0, 0);
    s3.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    state.burn_animations.clear();

    s3.attach(None, 0, 0);
    s3.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    t3.destroy();
    x3.destroy();
    s3.destroy();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert_eq!(state.burn_animations.len(), 1);
    assert_eq!(state.burn_animations[0].direction, BurnDirection::Close);
    state.burn_animations.clear();

    // 5. Closing a minimized or other-workspace window does not spawn a burn animation.
    let s4 = comp.create_surface(&qh, ());
    let x4 = wm.get_xdg_surface(&s4, &qh, ());
    let t4 = x4.get_toplevel(&qh, ());
    s4.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    s4.attach(Some(&buf_blue), 0, 0);
    s4.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    state.burn_animations.clear();
    state.views[0].minimized = true;
    t4.destroy();
    x4.destroy();
    s4.destroy();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert!(state.burn_animations.is_empty());

    let s5 = comp.create_surface(&qh, ());
    let x5 = wm.get_xdg_surface(&s5, &qh, ());
    let t5 = x5.get_toplevel(&qh, ());
    s5.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    s5.attach(Some(&buf_blue), 0, 0);
    s5.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    state.burn_animations.clear();
    state.views[0].workspace = 1;
    t5.destroy();
    x5.destroy();
    s5.destroy();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert!(state.burn_animations.is_empty());

    // 6. Reconfigure clears only the disabled direction (and pending_close_burn when close is off).
    state.rc.burn_my_window_enable_on_open = true;
    state.rc.burn_my_window_enable_on_close = true;

    let s6 = comp.create_surface(&qh, ());
    let x6 = wm.get_xdg_surface(&s6, &qh, ());
    let t6 = x6.get_toplevel(&qh, ());
    s6.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    s6.attach(Some(&buf_blue), 0, 0);
    s6.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    t6.destroy();
    x6.destroy();
    s6.destroy();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert!(state.burn_animations.iter().any(|a| a.direction == BurnDirection::Close));

    let s7 = comp.create_surface(&qh, ());
    let x7 = wm.get_xdg_surface(&s7, &qh, ());
    let _t7 = x7.get_toplevel(&qh, ());
    s7.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    s7.attach(Some(&buf_blue), 0, 0);
    s7.commit();
    pump(&conn, &mut display, &mut state, &mut eq, &mut cli);
    assert!(state.burn_animations.iter().any(|a| a.direction == BurnDirection::Open));
    assert!(state.burn_animations.iter().any(|a| a.direction == BurnDirection::Close));

    let s7_srv = state.views[0].toplevel.wl_surface();
    state.capture_closing_burn_for_surface(&s7_srv);
    assert!(state.views[0].pending_close_burn.is_some());

    // Turn off only open: Open animation is removed, Close animation and pending snapshot stay.
    std::fs::write(
        tmp.path().join("rc.xml"),
        "<gefach_config><burnMyWindow><enable-on-open>no</enable-on-open><enable-on-close>yes</enable-on-close></burnMyWindow></gefach_config>",
    )
    .unwrap();
    state.reconfigure();
    assert!(!state.rc.burn_my_window_enable_on_open);
    assert!(state.rc.burn_my_window_enable_on_close);
    assert!(state.burn_animations.iter().all(|a| a.direction == BurnDirection::Close));
    assert_eq!(state.burn_animations.len(), 1);
    assert!(state.views[0].pending_close_burn.is_some());

    // Turn off close as well: Close animation and pending_close_burn are cleared.
    std::fs::write(
        tmp.path().join("rc.xml"),
        "<gefach_config><burnMyWindow><enable-on-open>no</enable-on-open><enable-on-close>no</enable-on-close></burnMyWindow></gefach_config>",
    )
    .unwrap();
    state.reconfigure();
    assert!(!state.rc.burn_my_window_enable_on_open);
    assert!(!state.rc.burn_my_window_enable_on_close);
    assert!(state.burn_animations.is_empty());
    assert!(state.views[0].pending_close_burn.is_none());
}

#[test]
fn clicking_link_transfers_focus_to_browser_via_xdg_activation() {
    use std::os::unix::io::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use gefach::input::{ButtonState, InputEvent, handle_input_event};
    use gefach::output::{OutputModeInfo, OutputState};
    use gefach::state::{GefachClientState, GefachState};
    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
    use wayland_protocols::xdg::activation::v1::client::{
        xdg_activation_token_v1, xdg_activation_v1,
    };
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
    use wayland_server::Display;

    #[derive(Default)]
    struct Client {
        compositor: Option<wl_compositor::WlCompositor>,
        shm: Option<wl_shm::WlShm>,
        wm_base: Option<xdg_wm_base::XdgWmBase>,
        seat: Option<wl_seat::WlSeat>,
        pointer: Option<wl_pointer::WlPointer>,
        keyboard: Option<wl_keyboard::WlKeyboard>,
        activation: Option<xdg_activation_v1::XdgActivationV1>,
        press_serial: Option<u32>,
        token: Option<String>,
        entered_keyboard: bool,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Client {
        fn event(
            s: &mut Self,
            reg: &wl_registry::WlRegistry,
            ev: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = ev
            {
                match interface.as_str() {
                    "wl_compositor" => {
                        s.compositor = Some(reg.bind(name, version.min(6), qh, ()));
                    }
                    "wl_shm" => s.shm = Some(reg.bind(name, version.min(1), qh, ())),
                    "xdg_wm_base" => s.wm_base = Some(reg.bind(name, version.min(1), qh, ())),
                    "wl_seat" => {
                        let seat: wl_seat::WlSeat = reg.bind(name, version.min(5), qh, ());
                        s.pointer = Some(seat.get_pointer(qh, ()));
                        s.keyboard = Some(seat.get_keyboard(qh, ()));
                        s.seat = Some(seat);
                    }
                    "xdg_activation_v1" => {
                        s.activation = Some(reg.bind(name, version.min(1), qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }
    impl Dispatch<wl_compositor::WlCompositor, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_compositor::WlCompositor,
            _: wl_compositor::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm::WlShm, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_shm_pool::WlShmPool, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_buffer::WlBuffer, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_buffer::WlBuffer,
            _: wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_surface::WlSurface, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_surface::WlSurface,
            _: wl_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_seat::WlSeat, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_seat::WlSeat,
            _: wl_seat::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<wl_pointer::WlPointer, ()> for Client {
        fn event(
            s: &mut Self,
            _: &wl_pointer::WlPointer,
            ev: wl_pointer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_pointer::Event::Button {
                serial,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } = ev
            {
                s.press_serial = Some(serial);
            }
        }
    }
    impl Dispatch<wl_keyboard::WlKeyboard, ()> for Client {
        fn event(
            s: &mut Self,
            _: &wl_keyboard::WlKeyboard,
            ev: wl_keyboard::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if matches!(ev, wl_keyboard::Event::Enter { .. }) {
                s.entered_keyboard = true;
            }
        }
    }
    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Client {
        fn event(
            _: &mut Self,
            wm: &xdg_wm_base::XdgWmBase,
            ev: xdg_wm_base::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping {
                serial,
            } = ev
            {
                wm.pong(serial);
            }
        }
    }
    impl Dispatch<xdg_surface::XdgSurface, ()> for Client {
        fn event(
            _: &mut Self,
            xs: &xdg_surface::XdgSurface,
            ev: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure {
                serial,
            } = ev
            {
                xs.ack_configure(serial);
            }
        }
    }
    impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Client {
        fn event(
            _: &mut Self,
            _: &xdg_toplevel::XdgToplevel,
            _: xdg_toplevel::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<xdg_activation_v1::XdgActivationV1, ()> for Client {
        fn event(
            _: &mut Self,
            _: &xdg_activation_v1::XdgActivationV1,
            _: xdg_activation_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<xdg_activation_token_v1::XdgActivationTokenV1, ()> for Client {
        fn event(
            s: &mut Self,
            _: &xdg_activation_token_v1::XdgActivationTokenV1,
            ev: xdg_activation_token_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_activation_token_v1::Event::Done {
                token,
            } = ev
            {
                s.token = Some(token);
            }
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let rc_path = tmp.path().join("rc.xml");
    std::fs::write(&rc_path, "<gefach_config><desktops number=\"2\"/></gefach_config>").unwrap();
    let mut display: Display<GefachState> = Display::new().unwrap();
    let dh = display.handle();
    let mut state = GefachState::new(
        dh.clone(),
        "act-test".into(),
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
    state.outputs.push(OutputState::new(
        &dh,
        "HEADLESS-1".into(),
        "Test".into(),
        (320, 180),
        gefach::types::Subpixel::Unknown,
        vec![mode],
        mode,
        Point::new(0, 0),
        Transform::Normal,
        1.0,
        true,
    ));
    state.refresh_outputs_and_notify();

    let connect = |display: &mut Display<GefachState>| {
        let (srv, cli) = UnixStream::pair().unwrap();
        display.handle().insert_client(srv, Arc::new(GefachClientState::default())).unwrap();
        let conn = Connection::from_socket(cli).unwrap();
        let eq = conn.new_event_queue::<Client>();
        let _reg = conn.display().get_registry(&eq.handle(), ());
        (conn, eq, Client::default())
    };
    let pump_both = |display: &mut Display<GefachState>,
                     state: &mut GefachState,
                     ca: &Connection,
                     ea: &mut wayland_client::EventQueue<Client>,
                     sa: &mut Client,
                     cb: &Connection,
                     eb: &mut wayland_client::EventQueue<Client>,
                     sb: &mut Client| {
        for _ in 0..4 {
            let _ = ca.flush();
            let _ = cb.flush();
            display.dispatch_clients(state).unwrap();
            state.after_dispatch();
            let _ = display.flush_clients();
            let _ = ea.dispatch_pending(sa);
            if let Some(g) = ca.prepare_read() {
                let _ = g.read();
            }
            let _ = ea.dispatch_pending(sa);
            let _ = eb.dispatch_pending(sb);
            if let Some(g) = cb.prepare_read() {
                let _ = g.read();
            }
            let _ = eb.dispatch_pending(sb);
        }
    };
    let make_toplevel = |conn: &Connection,
                         eq: &mut wayland_client::EventQueue<Client>,
                         cli: &mut Client,
                         display: &mut Display<GefachState>,
                         state: &mut GefachState| {
        let qh = eq.handle();
        let surf = cli.compositor.as_ref().unwrap().create_surface(&qh, ());
        let xs = cli.wm_base.as_ref().unwrap().get_xdg_surface(&surf, &qh, ());
        let tl = xs.get_toplevel(&qh, ());
        surf.commit();
        let f = tempfile::tempfile().unwrap();
        f.set_len(200 * 200 * 4).unwrap();
        let pool = cli.shm.as_ref().unwrap().create_pool(f.as_fd(), 200 * 200 * 4, &qh, ());
        let buf = pool.create_buffer(0, 200, 200, 200 * 4, wl_shm::Format::Xrgb8888, &qh, ());
        let _ = (conn, display, state);
        (surf, xs, tl, pool, buf)
    };

    let (ca, mut ea, mut sa) = connect(&mut display);
    let (cb, mut eb, mut sb) = connect(&mut display);
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);

    let (surf_a, _xs_a, _tl_a, _pool_a, buf_a) =
        make_toplevel(&ca, &mut ea, &mut sa, &mut display, &mut state);
    surf_a.attach(Some(&buf_a), 0, 0);
    surf_a.commit();
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);
    let app_a_id = state.views[0].id;
    state.views[0].location = Point::new(100, 100);
    state.views[0].placed = true;
    state.views[0].workspace = 0;

    let (surf_b, _xs_b, _tl_b, _pool_b, buf_b) =
        make_toplevel(&cb, &mut eb, &mut sb, &mut display, &mut state);
    surf_b.attach(Some(&buf_b), 0, 0);
    surf_b.commit();
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);
    let browser_b_id = state.views[1].id;
    state.views[1].workspace = 1;
    state.views[1].minimized = false;
    state.focus_view(Some(app_a_id));
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);
    sb.entered_keyboard = false;

    // 1. Move cursor over app_a and click (real press + release).
    handle_input_event(
        &mut state,
        InputEvent::PointerMotionAbsolute {
            norm_x: 150.0 / 1280.0,
            norm_y: 150.0 / 720.0,
            time_msec: 10,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Pressed,
            time_msec: 11,
        },
    );
    handle_input_event(
        &mut state,
        InputEvent::PointerButton {
            button_code: 0x110,
            state: ButtonState::Released,
            time_msec: 12,
        },
    );
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);
    let click_serial = sa.press_serial.expect("app_a received wl_pointer.button press serial");
    assert!(
        state.user_serial_is_fresh(Some(click_serial)),
        "client press serial MUST be recorded as a fresh user serial"
    );

    // 2. app_a mints an xdg_activation token using that press serial; browser_b activates with it.
    let tok = sa.activation.as_ref().unwrap().get_activation_token(&ea.handle(), ());
    tok.set_serial(click_serial, sa.seat.as_ref().unwrap());
    tok.commit();
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);
    let token_str = sa.token.take().expect("activation token done");
    sb.activation.as_ref().unwrap().activate(token_str, &surf_b);
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);

    assert_eq!(state.workspaces.current, 1, "activating browser switches workspace");
    assert_eq!(state.active_view_id, Some(browser_b_id), "browser receives focus");
    assert!(sb.entered_keyboard, "browser received wl_keyboard.enter");

    // 3. Focused app passing set_surface WITHOUT set_serial works while user gesture is fresh.
    state.workspaces.current = 0;
    state.focus_view(Some(app_a_id));
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);
    let tok2 = sa.activation.as_ref().unwrap().get_activation_token(&ea.handle(), ());
    tok2.set_surface(&surf_a);
    tok2.commit();
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);
    let token2 = sa.token.take().expect("surface token done");
    sb.activation.as_ref().unwrap().activate(token2, &surf_b);
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);
    assert_eq!(state.active_view_id, Some(browser_b_id));

    // 4. Unfocused background notification without a valid serial is STILL rejected.
    state.workspaces.current = 0;
    state.focus_view(Some(app_a_id));
    state.user_serials.clear();
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);
    let tok3 = sb.activation.as_ref().unwrap().get_activation_token(&eb.handle(), ());
    tok3.set_surface(&surf_b);
    tok3.commit();
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);
    let token3 = sb.token.take().expect("unfocused token done");
    sb.activation.as_ref().unwrap().activate(token3, &surf_b);
    pump_both(&mut display, &mut state, &ca, &mut ea, &mut sa, &cb, &mut eb, &mut sb);
    assert_eq!(state.active_view_id, Some(app_a_id), "unfocused notification must not steal focus");
    assert!(state.activation_pending_surfaces.is_empty());
}

#[test]
fn caps_and_num_lock_toggle_in_keyboard_state() {
    use gefach::wayland::seat::{KeyFilterResult, KeyboardState};

    let mut kb = KeyboardState::new("us", 500, 30);
    assert!(!kb.caps_lock());
    assert!(!kb.num_lock());
    kb.process_key(58, true, 1, 0, |_, _| KeyFilterResult::Forward);
    kb.process_key(58, false, 2, 0, |_, _| KeyFilterResult::Forward);
    assert!(kb.caps_lock());
    kb.process_key(69, true, 3, 0, |_, _| KeyFilterResult::Forward);
    kb.process_key(69, false, 4, 0, |_, _| KeyFilterResult::Forward);
    assert!(kb.num_lock());
    kb.process_key(58, true, 5, 0, |_, _| KeyFilterResult::Forward);
    kb.process_key(58, false, 6, 0, |_, _| KeyFilterResult::Forward);
    assert!(!kb.caps_lock());
    kb.process_key(69, true, 7, 0, |_, _| KeyFilterResult::Forward);
    kb.process_key(69, false, 8, 0, |_, _| KeyFilterResult::Forward);
    assert!(!kb.num_lock());
}
