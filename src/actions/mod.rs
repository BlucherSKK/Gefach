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
//! Action definitions and XML parsing matching `gefach-actions(5)`.

use roxmltree::Node;

use crate::config::rcxml::{parse_actions, parse_bool};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    Close,
    Kill,
    Debug,
    Execute {
        command: String,
    },
    Exit,
    Reconfigure,
    ShowMenu {
        menu: String,
        at_cursor: bool,
    },
    Focus,
    Unfocus,
    Raise,
    Lower,
    Iconify,
    Move,
    Resize,
    MoveTo {
        x: i32,
        y: i32,
    },
    MoveRelative {
        x: i32,
        y: i32,
    },
    /// `None` keeps the current size of that side. `0` used to be sent as 1px
    /// and the window disappeared.
    ResizeTo {
        width: Option<i32>,
        height: Option<i32>,
    },
    ResizeRelative {
        left: i32,
        right: i32,
        top: i32,
        bottom: i32,
    },
    MoveToEdge {
        direction: String,
    },
    MoveToCursor,
    /// Center the window. `outputs` is a space- or comma-separated list: an output
    /// name, plus `cursor`/`nocursor` and `focus`/`nofocus`.
    MoveToCenter {
        outputs: String,
    },
    GrowToEdge {
        direction: String,
    },
    ShrinkToEdge {
        direction: String,
    },
    Maximize {
        horizontal: bool,
        vertical: bool,
    },
    UnMaximize {
        horizontal: bool,
        vertical: bool,
    },
    ToggleMaximize {
        horizontal: bool,
        vertical: bool,
    },
    ToggleFullscreen,
    SetFullscreen,
    UnsetFullscreen,
    SetDecorations {
        decorations: String,
    },
    ToggleDecorations,
    ToggleAlwaysOnTop,
    ToggleAlwaysOnBottom,
    ToggleOmnipresent,
    Shade,
    Unshade,
    ToggleShade,
    SnapToEdge {
        direction: String,
        combine: bool,
    },
    ToggleSnapToEdge {
        direction: String,
        combine: bool,
    },
    SnapToRegion {
        region: String,
    },
    ToggleSnapToRegion {
        region: String,
    },
    UnSnap,
    GoToDesktop {
        to: String,
        wrap: bool,
    },
    SendToDesktop {
        to: String,
        follow: bool,
        wrap: bool,
    },
    ToggleShowDesktop,
    NextWindow,
    PreviousWindow,
    NextWindowImmediate,
    PreviousWindowImmediate,
    FocusOutput {
        output: Option<String>,
        direction: Option<String>,
        wrap: bool,
    },
    MoveToOutput {
        output: Option<String>,
        direction: Option<String>,
        wrap: bool,
    },
    FitToOutput,
    AutoPlace {
        policy: Option<String>,
    },
    ToggleKeybinds,
    WarpCursor {
        to: String,
        x: i32,
        y: i32,
    },
    HideCursor,
    VirtualOutputAdd {
        output_name: Option<String>,
    },
    VirtualOutputRemove {
        output_name: Option<String>,
    },
    NextLayout,
    PreviousLayout,
    SetLayout {
        layout: String,
    },
    If {
        /// Empty query keeps the old behavior: always run `then`.
        query_identifier: Option<String>,
        query_title: Option<String>,
        query_shaded: Option<bool>,
        query_maximized: Option<bool>,
        then_actions: Vec<Action>,
        else_actions: Vec<Action>,
    },
    ForEach {
        then_actions: Vec<Action>,
    },
}

/// How `MoveToCenter` reads its `outputs` parameter.
///
/// Tokens are separated by whitespace or commas. A token that is not one of the
/// four keywords is an output name. `cursor` warps the pointer to the window and,
/// when no output name is given, picks the output under the pointer. `nocursor`
/// leaves the pointer alone. `focus` focuses the window and, when no output name
/// and no `cursor` selection apply, picks the focused output. `nofocus` does not
/// change focus. The last copy of a keyword wins. With nothing set, the window
/// stays on the output that already contains it, the pointer does not move, and
/// the window is focused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveToCenterOutputs {
    pub output_name: Option<String>,
    pub cursor_output: bool,
    pub focus_output: bool,
    pub warp_cursor: bool,
    pub focus_window: bool,
}

pub fn parse_move_to_center_outputs(raw: &str) -> MoveToCenterOutputs {
    let mut spec = MoveToCenterOutputs {
        output_name: None,
        cursor_output: false,
        focus_output: false,
        warp_cursor: false,
        focus_window: true,
    };
    for token in raw.split(|c: char| c.is_whitespace() || c == ',') {
        if token.is_empty() {
            continue;
        }
        match token.to_ascii_lowercase().as_str() {
            "cursor" => {
                spec.warp_cursor = true;
                spec.cursor_output = true;
            }
            "nocursor" => {
                spec.warp_cursor = false;
                spec.cursor_output = false;
            }
            "focus" => {
                spec.focus_window = true;
                spec.focus_output = true;
            }
            "nofocus" => {
                spec.focus_window = false;
                spec.focus_output = false;
            }
            _ => spec.output_name = Some(token.to_string()),
        }
    }
    spec
}

impl Action {
    pub fn from_xml(node: Node) -> Option<Self> {
        let name = node.attribute("name")?;

        let attr_or_child = |key: &str| -> Option<String> {
            if let Some(v) = node.attribute(key) {
                return Some(v.to_string());
            }
            for child in node.children().filter(|n| n.is_element()) {
                if child.tag_name().name().eq_ignore_ascii_case(key) {
                    return Some(child.text().unwrap_or("").trim().to_string());
                }
            }
            None
        };

        let parse_axes = |default_both: bool| -> (bool, bool) {
            match attr_or_child("direction").map(|s| s.to_ascii_lowercase()).as_deref() {
                Some("horizontal") => (true, false),
                Some("vertical") => (false, true),
                Some("both") => (true, true),
                _ => (default_both, default_both),
            }
        };

        match name.to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "close" => Some(Self::Close),
            "kill" => Some(Self::Kill),
            "debug" => Some(Self::Debug),
            "execute" => {
                let command = attr_or_child("command")
                    .or_else(|| attr_or_child("execute"))
                    .unwrap_or_default();
                Some(Self::Execute {
                    command,
                })
            }
            "exit" => Some(Self::Exit),
            "reconfigure" => Some(Self::Reconfigure),
            "showmenu" => Some(Self::ShowMenu {
                menu: attr_or_child("menu").unwrap_or_else(|| "root-menu".to_string()),
                at_cursor: attr_or_child("atCursor").map(|v| parse_bool(&v, true)).unwrap_or(true),
            }),
            "focus" => Some(Self::Focus),
            "unfocus" => Some(Self::Unfocus),
            "raise" => Some(Self::Raise),
            "lower" => Some(Self::Lower),
            "iconify" => Some(Self::Iconify),
            "move" => Some(Self::Move),
            "resize" => Some(Self::Resize),
            "moveto" => Some(Self::MoveTo {
                x: attr_or_child("x").and_then(|s| s.parse().ok()).unwrap_or(0),
                y: attr_or_child("y").and_then(|s| s.parse().ok()).unwrap_or(0),
            }),
            "moverelative" => Some(Self::MoveRelative {
                x: attr_or_child("x").and_then(|s| s.parse().ok()).unwrap_or(0),
                y: attr_or_child("y").and_then(|s| s.parse().ok()).unwrap_or(0),
            }),
            "resizeto" => Some(Self::ResizeTo {
                width: attr_or_child("width").and_then(|s| s.parse().ok()),
                height: attr_or_child("height").and_then(|s| s.parse().ok()),
            }),
            "resizerelative" => Some(Self::ResizeRelative {
                left: attr_or_child("left").and_then(|s| s.parse().ok()).unwrap_or(0),
                right: attr_or_child("right").and_then(|s| s.parse().ok()).unwrap_or(0),
                top: attr_or_child("top").and_then(|s| s.parse().ok()).unwrap_or(0),
                bottom: attr_or_child("bottom").and_then(|s| s.parse().ok()).unwrap_or(0),
            }),
            "movetoedge" => Some(Self::MoveToEdge {
                direction: attr_or_child("direction").unwrap_or_else(|| "left".to_string()),
            }),
            "movetocursor" => Some(Self::MoveToCursor),
            "movetocenter" => Some(Self::MoveToCenter {
                outputs: attr_or_child("outputs").unwrap_or_default(),
            }),
            "growtoedge" => Some(Self::GrowToEdge {
                direction: attr_or_child("direction").unwrap_or_else(|| "right".to_string()),
            }),
            "shrinktoedge" => Some(Self::ShrinkToEdge {
                direction: attr_or_child("direction").unwrap_or_else(|| "left".to_string()),
            }),
            "maximize" => {
                let (h, v) = parse_axes(true);
                Some(Self::Maximize {
                    horizontal: h,
                    vertical: v,
                })
            }
            "unmaximize" => {
                let (h, v) = parse_axes(true);
                Some(Self::UnMaximize {
                    horizontal: h,
                    vertical: v,
                })
            }
            "togglemaximize" => {
                let (h, v) = parse_axes(true);
                Some(Self::ToggleMaximize {
                    horizontal: h,
                    vertical: v,
                })
            }
            "togglefullscreen" => Some(Self::ToggleFullscreen),
            "setfullscreen" => Some(Self::SetFullscreen),
            "unsetfullscreen" => Some(Self::UnsetFullscreen),
            "setdecorations" => Some(Self::SetDecorations {
                decorations: attr_or_child("decorations").unwrap_or_else(|| "full".to_string()),
            }),
            "toggledecorations" => Some(Self::ToggleDecorations),
            "togglealwaysontop" => Some(Self::ToggleAlwaysOnTop),
            "togglealwaysonbottom" => Some(Self::ToggleAlwaysOnBottom),
            "toggleomnipresent" => Some(Self::ToggleOmnipresent),
            "shade" => Some(Self::Shade),
            "unshade" => Some(Self::Unshade),
            "toggleshade" => Some(Self::ToggleShade),
            "snaptoedge" => Some(Self::SnapToEdge {
                direction: attr_or_child("direction").unwrap_or_else(|| "left".to_string()),
                combine: attr_or_child("combine").map(|v| parse_bool(&v, false)).unwrap_or(false),
            }),
            "togglesnaptoedge" => Some(Self::ToggleSnapToEdge {
                direction: attr_or_child("direction").unwrap_or_else(|| "left".to_string()),
                combine: attr_or_child("combine").map(|v| parse_bool(&v, false)).unwrap_or(false),
            }),
            "snaptoregion" => Some(Self::SnapToRegion {
                region: attr_or_child("region").unwrap_or_default(),
            }),
            "togglesnaptoregion" => Some(Self::ToggleSnapToRegion {
                region: attr_or_child("region").unwrap_or_default(),
            }),
            "unsnap" => Some(Self::UnSnap),
            "gotodesktop" => Some(Self::GoToDesktop {
                to: attr_or_child("to").unwrap_or_else(|| "right".to_string()),
                wrap: attr_or_child("wrap").map(|v| parse_bool(&v, true)).unwrap_or(true),
            }),
            "sendtodesktop" => Some(Self::SendToDesktop {
                to: attr_or_child("to").unwrap_or_else(|| "right".to_string()),
                follow: attr_or_child("follow").map(|v| parse_bool(&v, true)).unwrap_or(true),
                wrap: attr_or_child("wrap").map(|v| parse_bool(&v, true)).unwrap_or(true),
            }),
            "toggleshowdesktop" => Some(Self::ToggleShowDesktop),
            "nextwindow" => Some(Self::NextWindow),
            "previouswindow" => Some(Self::PreviousWindow),
            "nextwindowimmediate" => Some(Self::NextWindowImmediate),
            "previouswindowimmediate" => Some(Self::PreviousWindowImmediate),
            "focusoutput" => Some(Self::FocusOutput {
                output: attr_or_child("output"),
                direction: attr_or_child("direction"),
                wrap: attr_or_child("wrap").map(|v| parse_bool(&v, false)).unwrap_or(false),
            }),
            "movetooutput" => Some(Self::MoveToOutput {
                output: attr_or_child("output"),
                direction: attr_or_child("direction"),
                wrap: attr_or_child("wrap").map(|v| parse_bool(&v, false)).unwrap_or(false),
            }),
            "fittooutput" => Some(Self::FitToOutput),
            "autoplace" => Some(Self::AutoPlace {
                policy: attr_or_child("policy"),
            }),
            "togglekeybinds" => Some(Self::ToggleKeybinds),
            "warpcursor" => Some(Self::WarpCursor {
                to: attr_or_child("to").unwrap_or_else(|| "output".to_string()),
                x: attr_or_child("x").and_then(|s| s.parse().ok()).unwrap_or(0),
                y: attr_or_child("y").and_then(|s| s.parse().ok()).unwrap_or(0),
            }),
            "hidecursor" => Some(Self::HideCursor),
            "virtualoutputadd" => Some(Self::VirtualOutputAdd {
                output_name: attr_or_child("output_name"),
            }),
            "virtualoutputremove" => Some(Self::VirtualOutputRemove {
                output_name: attr_or_child("output_name"),
            }),
            "nextlayout" => Some(Self::NextLayout),
            "previouslayout" | "prevlayout" => Some(Self::PreviousLayout),
            "setlayout" => Some(Self::SetLayout {
                layout: attr_or_child("layout").or_else(|| attr_or_child("to")).unwrap_or_default(),
            }),
            "if" => {
                let query =
                    node.children().find(|n| n.is_element() && n.tag_name().name() == "query");
                let query_text = |name: &str| -> Option<String> {
                    query.and_then(|q| {
                        q.children()
                            .find(|n| n.is_element() && n.tag_name().name() == name)
                            .and_then(|n| n.text())
                            .map(|t| t.trim().to_string())
                            .filter(|t| !t.is_empty())
                    })
                };
                let then_actions = node
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "then")
                    .map(parse_actions)
                    .unwrap_or_default();
                let else_actions = node
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "else")
                    .map(parse_actions)
                    .unwrap_or_default();
                Some(Self::If {
                    query_identifier: query_text("identifier"),
                    query_title: query_text("title"),
                    query_shaded: query_text("shaded").map(|v| parse_bool(&v, false)),
                    query_maximized: query_text("maximized").map(|v| parse_bool(&v, false)),
                    then_actions,
                    else_actions,
                })
            }
            "foreach" => {
                let then_actions = node
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "then")
                    .map(parse_actions)
                    .unwrap_or_else(|| parse_actions(node));
                Some(Self::ForEach {
                    then_actions,
                })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roxmltree::Document;

    fn parse_action(xml: &str) -> Option<Action> {
        let wrapped = format!("<root>{xml}</root>");
        let doc = Document::parse(&wrapped).expect("xml");
        Action::from_xml(doc.root_element().first_element_child().expect("element"))
    }

    #[test]
    fn move_to_center_outputs_tokens_defaults_and_last_wins() {
        assert_eq!(
            parse_move_to_center_outputs(""),
            MoveToCenterOutputs {
                output_name: None,
                cursor_output: false,
                focus_output: false,
                warp_cursor: false,
                focus_window: true,
            }
        );
        assert_eq!(
            parse_move_to_center_outputs("HDMI-A-1, cursor nofocus"),
            MoveToCenterOutputs {
                output_name: Some("HDMI-A-1".into()),
                cursor_output: true,
                focus_output: false,
                warp_cursor: true,
                focus_window: false,
            }
        );
        assert_eq!(
            parse_move_to_center_outputs("cursor nocursor focus nofocus   DP-2"),
            MoveToCenterOutputs {
                output_name: Some("DP-2".into()),
                cursor_output: false,
                focus_output: false,
                warp_cursor: false,
                focus_window: false,
            }
        );
        assert_eq!(
            parse_move_to_center_outputs("nofocus,focus,cursor,nocursor"),
            MoveToCenterOutputs {
                output_name: None,
                cursor_output: false,
                focus_output: true,
                warp_cursor: false,
                focus_window: true,
            }
        );
        assert_eq!(
            parse_move_to_center_outputs("left right"),
            MoveToCenterOutputs {
                output_name: Some("right".into()),
                ..parse_move_to_center_outputs("")
            }
        );
    }

    #[test]
    fn action_from_xml_covers_every_variant_and_default() {
        let cases: Vec<(&str, Action)> = vec![
            (r#"<action name="none"/>"#, Action::None),
            (r#"<action name="CLOSE"/>"#, Action::Close),
            (r#"<action name="kill"/>"#, Action::Kill),
            (r#"<action name="debug"/>"#, Action::Debug),
            (
                r#"<action name="execute" command="firefox"/>"#,
                Action::Execute {
                    command: "firefox".into(),
                },
            ),
            (
                r#"<action name="execute"><execute>wmctrl -l</execute></action>"#,
                Action::Execute {
                    command: "wmctrl -l".into(),
                },
            ),
            (
                r#"<action name="execute"/>"#,
                Action::Execute {
                    command: String::new(),
                },
            ),
            (r#"<action name="exit"/>"#, Action::Exit),
            (r#"<action name="reconfigure"/>"#, Action::Reconfigure),
            (
                r#"<action name="showmenu"/>"#,
                Action::ShowMenu {
                    menu: "root-menu".into(),
                    at_cursor: true,
                },
            ),
            (
                r#"<action name="showmenu" menu="app"><atCursor>no</atCursor></action>"#,
                Action::ShowMenu {
                    menu: "app".into(),
                    at_cursor: false,
                },
            ),
            (r#"<action name="focus"/>"#, Action::Focus),
            (r#"<action name="unfocus"/>"#, Action::Unfocus),
            (r#"<action name="raise"/>"#, Action::Raise),
            (r#"<action name="lower"/>"#, Action::Lower),
            (r#"<action name="iconify"/>"#, Action::Iconify),
            (r#"<action name="move"/>"#, Action::Move),
            (r#"<action name="resize"/>"#, Action::Resize),
            (
                r#"<action name="moveto" x="10" y="-20"/>"#,
                Action::MoveTo {
                    x: 10,
                    y: -20,
                },
            ),
            (
                r#"<action name="moveto"><x>7</x><y>8</y></action>"#,
                Action::MoveTo {
                    x: 7,
                    y: 8,
                },
            ),
            (
                r#"<action name="moverelative" x="3" y="4"/>"#,
                Action::MoveRelative {
                    x: 3,
                    y: 4,
                },
            ),
            (
                r#"<action name="moverelative"><x>5</x><y>6</y></action>"#,
                Action::MoveRelative {
                    x: 5,
                    y: 6,
                },
            ),
            (
                r#"<action name="resizeto" width="300" height="200"/>"#,
                Action::ResizeTo {
                    width: Some(300),
                    height: Some(200),
                },
            ),
            (
                r#"<action name="resizeto"><width>55</width></action>"#,
                Action::ResizeTo {
                    width: Some(55),
                    height: None,
                },
            ),
            (
                r#"<action name="resizerelative" left="1" right="2" top="3" bottom="4"/>"#,
                Action::ResizeRelative {
                    left: 1,
                    right: 2,
                    top: 3,
                    bottom: 4,
                },
            ),
            (
                r#"<action name="resizerelative"><left>5</left><bottom>6</bottom></action>"#,
                Action::ResizeRelative {
                    left: 5,
                    right: 0,
                    top: 0,
                    bottom: 6,
                },
            ),
            (
                r#"<action name="movetoedge"/>"#,
                Action::MoveToEdge {
                    direction: "left".into(),
                },
            ),
            (
                r#"<action name="movetoedge"><direction>top</direction></action>"#,
                Action::MoveToEdge {
                    direction: "top".into(),
                },
            ),
            (r#"<action name="movetocursor"/>"#, Action::MoveToCursor),
            (
                r#"<action name="movetocenter"/>"#,
                Action::MoveToCenter {
                    outputs: String::new(),
                },
            ),
            (
                r#"<action name="movetocenter" outputs="cursor"/>"#,
                Action::MoveToCenter {
                    outputs: "cursor".into(),
                },
            ),
            (
                r#"<action name="growtoedge"/>"#,
                Action::GrowToEdge {
                    direction: "right".into(),
                },
            ),
            (
                r#"<action name="growtoedge" direction="down"/>"#,
                Action::GrowToEdge {
                    direction: "down".into(),
                },
            ),
            (
                r#"<action name="shrinktoedge"/>"#,
                Action::ShrinkToEdge {
                    direction: "left".into(),
                },
            ),
            (
                r#"<action name="shrinktoedge" direction="up"/>"#,
                Action::ShrinkToEdge {
                    direction: "up".into(),
                },
            ),
            (
                r#"<action name="maximize"/>"#,
                Action::Maximize {
                    horizontal: true,
                    vertical: true,
                },
            ),
            (
                r#"<action name="maximize" direction="horizontal"/>"#,
                Action::Maximize {
                    horizontal: true,
                    vertical: false,
                },
            ),
            (
                r#"<action name="maximize"><direction>vertical</direction></action>"#,
                Action::Maximize {
                    horizontal: false,
                    vertical: true,
                },
            ),
            (
                r#"<action name="maximize" direction="both"/>"#,
                Action::Maximize {
                    horizontal: true,
                    vertical: true,
                },
            ),
            (
                r#"<action name="maximize" direction="weird"/>"#,
                Action::Maximize {
                    horizontal: true,
                    vertical: true,
                },
            ),
            (
                r#"<action name="unmaximize" direction="horizontal"/>"#,
                Action::UnMaximize {
                    horizontal: true,
                    vertical: false,
                },
            ),
            (
                r#"<action name="unmaximize" direction="vertical"/>"#,
                Action::UnMaximize {
                    horizontal: false,
                    vertical: true,
                },
            ),
            (
                r#"<action name="togglemaximize" direction="vertical"/>"#,
                Action::ToggleMaximize {
                    horizontal: false,
                    vertical: true,
                },
            ),
            (r#"<action name="togglefullscreen"/>"#, Action::ToggleFullscreen),
            (r#"<action name="setfullscreen"/>"#, Action::SetFullscreen),
            (r#"<action name="unsetfullscreen"/>"#, Action::UnsetFullscreen),
            (
                r#"<action name="setdecorations"/>"#,
                Action::SetDecorations {
                    decorations: "full".into(),
                },
            ),
            (
                r#"<action name="setdecorations"><decorations>none</decorations></action>"#,
                Action::SetDecorations {
                    decorations: "none".into(),
                },
            ),
            (r#"<action name="toggledecorations"/>"#, Action::ToggleDecorations),
            (r#"<action name="togglealwaysontop"/>"#, Action::ToggleAlwaysOnTop),
            (r#"<action name="togglealwaysonbottom"/>"#, Action::ToggleAlwaysOnBottom),
            (r#"<action name="toggleomnipresent"/>"#, Action::ToggleOmnipresent),
            (r#"<action name="shade"/>"#, Action::Shade),
            (r#"<action name="unshade"/>"#, Action::Unshade),
            (r#"<action name="toggleshade"/>"#, Action::ToggleShade),
            (
                r#"<action name="snaptoedge"/>"#,
                Action::SnapToEdge {
                    direction: "left".into(),
                    combine: false,
                },
            ),
            (
                r#"<action name="snaptoedge" direction="right" combine="yes"/>"#,
                Action::SnapToEdge {
                    direction: "right".into(),
                    combine: true,
                },
            ),
            (
                r#"<action name="togglesnaptoedge"/>"#,
                Action::ToggleSnapToEdge {
                    direction: "left".into(),
                    combine: false,
                },
            ),
            (
                r#"<action name="togglesnaptoedge" direction="top" combine="no"/>"#,
                Action::ToggleSnapToEdge {
                    direction: "top".into(),
                    combine: false,
                },
            ),
            (
                r#"<action name="snaptoregion"/>"#,
                Action::SnapToRegion {
                    region: String::new(),
                },
            ),
            (
                r#"<action name="snaptoregion" region="left"/>"#,
                Action::SnapToRegion {
                    region: "left".into(),
                },
            ),
            (
                r#"<action name="togglesnaptoregion" region="center"/>"#,
                Action::ToggleSnapToRegion {
                    region: "center".into(),
                },
            ),
            (r#"<action name="unsnap"/>"#, Action::UnSnap),
            (
                r#"<action name="gotodesktop"/>"#,
                Action::GoToDesktop {
                    to: "right".into(),
                    wrap: true,
                },
            ),
            (
                r#"<action name="gotodesktop" to="1" wrap="no"/>"#,
                Action::GoToDesktop {
                    to: "1".into(),
                    wrap: false,
                },
            ),
            (
                r#"<action name="sendtodesktop"/>"#,
                Action::SendToDesktop {
                    to: "right".into(),
                    follow: true,
                    wrap: true,
                },
            ),
            (
                r#"<action name="sendtodesktop" to="2" follow="no" wrap="no"/>"#,
                Action::SendToDesktop {
                    to: "2".into(),
                    follow: false,
                    wrap: false,
                },
            ),
            (r#"<action name="toggleshowdesktop"/>"#, Action::ToggleShowDesktop),
            (r#"<action name="nextwindow"/>"#, Action::NextWindow),
            (r#"<action name="previouswindow"/>"#, Action::PreviousWindow),
            (r#"<action name="nextwindowimmediate"/>"#, Action::NextWindowImmediate),
            (r#"<action name="previouswindowimmediate"/>"#, Action::PreviousWindowImmediate),
            (
                r#"<action name="focusoutput"/>"#,
                Action::FocusOutput {
                    output: None,
                    direction: None,
                    wrap: false,
                },
            ),
            (
                r#"<action name="focusoutput" output="DP-1" direction="right" wrap="yes"/>"#,
                Action::FocusOutput {
                    output: Some("DP-1".into()),
                    direction: Some("right".into()),
                    wrap: true,
                },
            ),
            (
                r#"<action name="movetooutput"><output>HDMI-1</output><direction>left</direction><wrap>yes</wrap></action>"#,
                Action::MoveToOutput {
                    output: Some("HDMI-1".into()),
                    direction: Some("left".into()),
                    wrap: true,
                },
            ),
            (r#"<action name="fittooutput"/>"#, Action::FitToOutput),
            (
                r#"<action name="autoplace"/>"#,
                Action::AutoPlace {
                    policy: None,
                },
            ),
            (
                r#"<action name="autoplace" policy="center"/>"#,
                Action::AutoPlace {
                    policy: Some("center".into()),
                },
            ),
            (r#"<action name="togglekeybinds"/>"#, Action::ToggleKeybinds),
            (
                r#"<action name="warpcursor"/>"#,
                Action::WarpCursor {
                    to: "output".into(),
                    x: 0,
                    y: 0,
                },
            ),
            (
                r#"<action name="warpcursor" to="window" x="12" y="34"/>"#,
                Action::WarpCursor {
                    to: "window".into(),
                    x: 12,
                    y: 34,
                },
            ),
            (r#"<action name="hidecursor"/>"#, Action::HideCursor),
            (
                r#"<action name="virtualoutputadd"/>"#,
                Action::VirtualOutputAdd {
                    output_name: None,
                },
            ),
            (
                r#"<action name="virtualoutputadd" output_name="V-1"/>"#,
                Action::VirtualOutputAdd {
                    output_name: Some("V-1".into()),
                },
            ),
            (
                r#"<action name="virtualoutputremove"/>"#,
                Action::VirtualOutputRemove {
                    output_name: None,
                },
            ),
            (
                r#"<action name="virtualoutputremove"><output_name>V-1</output_name></action>"#,
                Action::VirtualOutputRemove {
                    output_name: Some("V-1".into()),
                },
            ),
            (r#"<action name="nextlayout"/>"#, Action::NextLayout),
            (r#"<action name="previouslayout"/>"#, Action::PreviousLayout),
            (r#"<action name="prevlayout"/>"#, Action::PreviousLayout),
            (
                r#"<action name="setlayout" layout="us"/>"#,
                Action::SetLayout {
                    layout: "us".into(),
                },
            ),
            (
                r#"<action name="setlayout"><to>ru</to></action>"#,
                Action::SetLayout {
                    layout: "ru".into(),
                },
            ),
            (
                r#"<action name="setlayout"/>"#,
                Action::SetLayout {
                    layout: String::new(),
                },
            ),
        ];
        for (xml, expected) in cases {
            assert_eq!(parse_action(xml), Some(expected), "{xml}");
        }
        assert_eq!(parse_action(r#"<action name="not-an-action"/>"#), None);
        assert_eq!(parse_action(r#"<action/>"#), None);

        // Attribute wins over a same-named child element.
        assert_eq!(
            parse_action(
                r#"<action name="execute" command="attr"><command>child</command></action>"#
            ),
            Some(Action::Execute {
                command: "attr".into()
            })
        );
    }

    #[test]
    fn action_if_and_foreach_parse_query_then_else_and_fallbacks() {
        let action = parse_action(
            r#"<action name="if">
                <other><identifier>wrong</identifier></other>
                <query>
                    <other>fake</other>
                    <identifier>real</identifier>
                    <title>My Window</title>
                    <shaded>yes</shaded>
                    <maximized>no</maximized>
                </query>
                <other><action name="Exit"/></other>
                <then><action name="Close"/></then>
                <other2><action name="Exit"/></other2>
                <else><action name="Kill"/></else>
            </action>"#,
        )
        .unwrap();
        assert_eq!(
            action,
            Action::If {
                query_identifier: Some("real".into()),
                query_title: Some("My Window".into()),
                query_shaded: Some(true),
                query_maximized: Some(false),
                then_actions: vec![Action::Close],
                else_actions: vec![Action::Kill],
            }
        );

        // Blank query fields are ignored rather than producing empty strings.
        let blank = parse_action(
            r#"<action name="if"><query><identifier>   </identifier><title> </title></query></action>"#,
        )
        .unwrap();
        assert_eq!(
            blank,
            Action::If {
                query_identifier: None,
                query_title: None,
                query_shaded: None,
                query_maximized: None,
                then_actions: vec![],
                else_actions: vec![],
            }
        );

        let foreach_then = parse_action(
            r#"<action name="foreach">
                <other><action name="Exit"/></other>
                <then><action name="Close"/></then>
            </action>"#,
        )
        .unwrap();
        assert_eq!(
            foreach_then,
            Action::ForEach {
                then_actions: vec![Action::Close],
            }
        );
        let foreach_fallback =
            parse_action(r#"<action name="foreach"><action name="Shade"/></action>"#).unwrap();
        assert_eq!(
            foreach_fallback,
            Action::ForEach {
                then_actions: vec![Action::Shade],
            }
        );
    }
}
