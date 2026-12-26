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
//! Window rules matching (`app_id` / `title` glob patterns).

use crate::actions::Action;

#[derive(Debug, Clone, Default)]
pub struct WindowRule {
    pub identifier: Option<String>,
    pub title: Option<String>,
    pub match_once: bool,
    pub server_decoration: Option<bool>,
    pub skip_taskbar: Option<bool>,
    pub ignore_configure_request: Option<bool>,
    pub fixed_position: Option<bool>,
    pub actions: Vec<Action>,
    pub matched: bool,
}

impl WindowRule {
    pub fn matches(&self, app_id: &str, title: &str) -> bool {
        if self.match_once && self.matched {
            return false;
        }
        if let Some(ref pat) = self.identifier {
            if !glob_match(pat, app_id) {
                return false;
            }
        }
        if let Some(ref pat) = self.title {
            if !glob_match(pat, title) {
                return false;
            }
        }
        self.identifier.is_some() || self.title.is_some()
    }
}

/// Simple case-insensitive glob matcher supporting `*` and `?`.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(star) = star_idx {
            pi = star + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }

    pi == p.len()
}
