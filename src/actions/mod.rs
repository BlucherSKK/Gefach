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
