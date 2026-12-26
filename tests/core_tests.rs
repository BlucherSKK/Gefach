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
    assert!(rc.server_side_deco);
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

    let mut theme = Theme::default();
    theme.apply_str(
        "border.width: 2\n\
         window.active.title.bg.color: #112233\n\
         window.button.height: 28\n",
    );
    assert_eq!(theme.border_width, 2);
    assert_eq!(theme.active.title_bg.color, Rgba::rgb(0x11, 0x22, 0x33));
    assert_eq!(theme.titlebar_height, 28);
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
    };
    let snap_ru = LayoutSnapshot {
        index: 1,
        code: "ru".to_string(),
        name: "Russian".to_string(),
        short: "RU".to_string(),
        layouts: vec!["us".to_string(), "ru".to_string()],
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
        "{\"text\":\"US\",\"alt\":\"us\",\"tooltip\":\"English (US)\",\"class\":\"us\",\"index\":0,\"code\":\"us\",\"name\":\"English (US)\",\"layouts\":[\"us\",\"ru\"]}\n"
    );

    // Broadcast switch to RU
    server.broadcast(&snap_ru);
    line.clear();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("\"code\":\"ru\""));
    assert!(line.contains("\"text\":\"RU\""));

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
