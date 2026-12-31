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
//! GLSL ES 1.00 fragment shaders for burn-my-window themes.
//!
//! Every shader consumes and outputs premultiplied RGBA matching
//! `glBlendFunc(ONE, ONE_MINUS_SRC_ALPHA)`, keeps `rgb <= a <= 1.0`,
//! and guarantees exact endpoints at `u_progress <= 0.001` and `>= 0.999`.

/// GLSL ES 1.00 fragment shader for smooth `fire` (`u_pixelated = 0.0`) and
/// pixelated `doom-fire` (`u_pixelated = 1.0`) open/close effects.
pub const FIRE_FRAG_SRC: &str = r#"
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D u_tex;
uniform float u_progress;
uniform float u_opening;
uniform float u_seed;
uniform float u_pixelated;
uniform vec2 u_win_size;
varying vec2 v_uv;

vec4 sample_win(vec2 uv) {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4(0.0);
    }
    return texture2D(u_tex, uv);
}

float hash12(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

float vnoise(vec2 p) {
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    float a = hash12(i);
    float b = hash12(i + vec2(1.0, 0.0));
    float c = hash12(i + vec2(0.0, 1.0));
    float d = hash12(i + vec2(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

float fbm(vec2 p) {
    float v = 0.0;
    float a = 0.5;
    vec2 shift = vec2(37.2, 17.7);
    for (int i = 0; i < 4; i++) {
        v += a * vnoise(p);
        p = p * 2.02 + shift;
        a *= 0.5;
    }
    return v;
}

vec3 fire_palette(float h) {
    vec3 c0 = vec3(0.07, 0.01, 0.01);
    vec3 c1 = vec3(0.38, 0.03, 0.01);
    vec3 c2 = vec3(0.82, 0.14, 0.02);
    vec3 c3 = vec3(0.98, 0.45, 0.04);
    vec3 c4 = vec3(1.00, 0.82, 0.18);
    vec3 c5 = vec3(1.00, 0.98, 0.82);
    vec3 col = mix(c0, c1, clamp(h / 0.18, 0.0, 1.0));
    col = mix(col, c2, clamp((h - 0.18) / 0.20, 0.0, 1.0));
    col = mix(col, c3, clamp((h - 0.38) / 0.20, 0.0, 1.0));
    col = mix(col, c4, clamp((h - 0.58) / 0.22, 0.0, 1.0));
    col = mix(col, c5, clamp((h - 0.80) / 0.20, 0.0, 1.0));
    return col;
}

void main() {
    float prog = clamp(u_progress, 0.0, 1.0);
    if (prog <= 0.001) {
        if (u_opening < 0.5) {
            gl_FragColor = sample_win(v_uv);
        } else {
            gl_FragColor = vec4(0.0);
        }
        return;
    }
    if (prog >= 0.999) {
        if (u_opening < 0.5) {
            gl_FragColor = vec4(0.0);
        } else {
            gl_FragColor = sample_win(v_uv);
        }
        return;
    }

    vec2 wsize = max(u_win_size, vec2(1.0));
    bool pixelated = u_pixelated > 0.5;
    float cell = pixelated
        ? clamp(floor(min(wsize.x, wsize.y) / 28.0), 4.0, 12.0)
        : clamp(min(wsize.x, wsize.y) / 28.0, 2.0, 4.0);
    vec2 px = v_uv * wsize;
    vec2 qcell = floor(px / cell);
    vec2 qpx = pixelated ? (qcell + 0.5) * cell : qcell * cell;
    vec2 quv = qpx / wsize;

    float x_coord = qpx.x / 36.0 + u_seed * 13.7;
    float col_shape = 0.55 * vnoise(vec2(x_coord * 0.85, u_seed * 3.1))
        + 0.30 * vnoise(vec2(x_coord * 2.1, u_seed * 7.3 + 5.0))
        + 0.15 * vnoise(vec2(x_coord * 5.2, prog * 4.5 + u_seed));
    float sweep = mix(1.22, -0.32, smoothstep(0.0, 0.92, prog));
    float front = sweep + (col_shape - 0.5) * 0.30;
    float turb = fbm(vec2(qpx.x / 28.0 + u_seed * 5.3, qpx.y / 28.0 + prog * 11.0));
    float burn_edge = front + (turb - 0.5) * 0.14;
    float d = quv.y - burn_edge;

    float survive;
    float scorch;
    if (pixelated) {
        if (u_opening < 0.5) {
            survive = step(d, 0.0);
            scorch = step(-0.075, d) * survive;
        } else {
            survive = step(0.0, d);
            scorch = step(d, 0.075) * survive;
        }
    } else if (u_opening < 0.5) {
        survive = 1.0 - smoothstep(-0.025, 0.015, d);
        scorch = smoothstep(-0.09, -0.01, d) * survive;
    } else {
        survive = smoothstep(-0.015, 0.025, d);
        scorch = (1.0 - smoothstep(0.01, 0.09, d)) * survive;
    }

    vec4 win = sample_win(v_uv);
    float src_a = sample_win(quv).a;
    float mask = max(
        src_a,
        max(
            sample_win(quv + vec2(0.0, 0.06)).a,
            max(
                sample_win(quv + vec2(0.0, 0.14)).a,
                sample_win(quv + vec2(0.0, 0.22)).a
            )
        )
    );
    mask = max(
        mask,
        0.7 * max(
            sample_win(quv + vec2(-0.03, 0.04)).a,
            sample_win(quv + vec2(0.03, 0.04)).a
        )
    );

    float band = (d <= 0.0) ? clamp(1.0 + d / 0.24, 0.0, 1.0) : clamp(1.0 - d / 0.16, 0.0, 1.0);
    float flame_turb = fbm(vec2(
        qpx.x / 18.0 + u_seed * 9.1,
        qpx.y / 22.0 + prog * 18.0
    ));
    float seam = exp(-abs(d) * 32.0);
    float envelope = smoothstep(0.0, 0.07, prog) * (1.0 - smoothstep(0.80, 1.0, prog));

    float spark_cell = hash12(qcell + vec2(floor(prog * 22.0), u_seed * 19.0));
    float spark_band = (d <= 0.0 && d > -0.32) ? clamp(1.0 + d / 0.32, 0.0, 1.0) : 0.0;
    float spark = step(0.965, spark_cell) * spark_band * 0.9;

    float heat = clamp((band * (0.45 + 0.85 * flame_turb) + seam * 0.72 + spark) * mask * envelope, 0.0, 1.0);
    float fire_alpha = pixelated ? step(0.16, heat) : smoothstep(0.06, 0.34, heat);
    float qheat = pixelated ? floor(heat * 7.0 + 0.5) / 7.0 : floor(heat * 18.0 + 0.5) / 18.0;
    vec3 fire_rgb = fire_palette(qheat);

    vec3 win_rgb = mix(win.rgb, win.rgb * 0.35 + vec3(0.45, 0.12, 0.02) * win.a, scorch * 0.85);
    vec4 win_out = vec4(win_rgb, win.a) * survive;
    vec4 fire_out = vec4(fire_rgb * fire_alpha, fire_alpha);
    gl_FragColor = clamp(fire_out + win_out * (1.0 - fire_alpha), 0.0, 1.0);
}
"#;

/// GLSL ES 1.00 fragment shader for `rgbwarp` (staggered RGB channel stretch and sweep).
pub const RGBWARP_FRAG_SRC: &str = r#"
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D u_tex;
uniform float u_progress;
uniform float u_opening;
varying vec2 v_uv;

vec4 sample_win(vec2 uv) {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4(0.0);
    }
    return texture2D(u_tex, uv);
}

vec4 rgbwarp_channel(vec2 uv, float p) {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || p >= 0.999) {
        return vec4(0.0);
    }
    float sweep = smoothstep(0.45, 1.0, p);
    float rem = 1.0 - sweep;
    if (rem <= 0.001 || uv.y > rem) {
        return vec4(0.0);
    }
    float yn = clamp(uv.y / rem, 0.0, 1.0);
    float stretch = 1.0 + 3.8 * smoothstep(0.0, 0.78, p);
    float sy = pow(max(yn, 0.0001), 1.0 / stretch);
    float drift = 0.22 * smoothstep(0.0, 0.85, p) * (1.0 - yn);
    float src_y = clamp(sy + drift * (1.0 - sweep), 0.0, 1.0);
    float edge_fade = 1.0 - smoothstep(max(rem - 0.04, 0.0), rem, uv.y);
    float fade = (1.0 - smoothstep(0.80, 1.0, p))
        * mix(1.0, edge_fade, smoothstep(0.0, 0.08, sweep));
    return sample_win(vec2(uv.x, src_y)) * fade;
}

void main() {
    float prog = clamp(u_progress, 0.0, 1.0);
    if (prog <= 0.001) {
        gl_FragColor = (u_opening < 0.5) ? sample_win(v_uv) : vec4(0.0);
        return;
    }
    if (prog >= 0.999) {
        gl_FragColor = (u_opening < 0.5) ? vec4(0.0) : sample_win(v_uv);
        return;
    }

    float t = (u_opening > 0.5) ? (1.0 - prog) : prog;
    float pr = clamp(t * 1.28, 0.0, 1.0);
    float pg = clamp(t * 1.12, 0.0, 1.0);
    float pb = clamp(t * 1.00, 0.0, 1.0);

    vec4 sr = rgbwarp_channel(v_uv, pr);
    vec4 sg = rgbwarp_channel(v_uv, pg);
    vec4 sb = rgbwarp_channel(v_uv, pb);

    float out_a = clamp(max(sr.a, max(sg.a, sb.a)), 0.0, 1.0);
    vec3 out_rgb = clamp(min(vec3(sr.r, sg.g, sb.b), vec3(out_a)), 0.0, 1.0);
    gl_FragColor = vec4(out_rgb, out_a);
}
"#;

/// GLSL ES 1.00 fragment shader for `incinerate` (expanding burning ring from origin with embers).
pub const INCINERATE_FRAG_SRC: &str = r#"
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D u_tex;
uniform float u_progress;
uniform float u_opening;
uniform float u_seed;
uniform vec2 u_win_size;
uniform vec2 u_origin;
varying vec2 v_uv;

vec4 sample_win(vec2 uv) {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4(0.0);
    }
    return texture2D(u_tex, uv);
}

float hash12(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

float vnoise(vec2 p) {
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    float a = hash12(i);
    float b = hash12(i + vec2(1.0, 0.0));
    float c = hash12(i + vec2(0.0, 1.0));
    float d = hash12(i + vec2(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

float fbm(vec2 p) {
    float v = 0.0;
    float a = 0.5;
    vec2 shift = vec2(37.2, 17.7);
    for (int i = 0; i < 4; i++) {
        v += a * vnoise(p);
        p = p * 2.02 + shift;
        a *= 0.5;
    }
    return v;
}

vec3 ember_palette(float h) {
    vec3 c0 = vec3(0.68, 0.14, 0.02);
    vec3 c1 = vec3(1.00, 0.62, 0.16);
    vec3 c2 = vec3(1.00, 0.97, 0.85);
    vec3 col = mix(c0, c1, clamp(h / 0.52, 0.0, 1.0));
    col = mix(col, c2, clamp((h - 0.52) / 0.48, 0.0, 1.0));
    return col;
}

void main() {
    float prog = clamp(u_progress, 0.0, 1.0);
    if (prog <= 0.001) {
        gl_FragColor = (u_opening < 0.5) ? sample_win(v_uv) : vec4(0.0);
        return;
    }
    if (prog >= 0.999) {
        gl_FragColor = (u_opening < 0.5) ? vec4(0.0) : sample_win(v_uv);
        return;
    }

    vec2 wsize = max(u_win_size, vec2(1.0));
    float norm = max(wsize.x, wsize.y);
    vec2 scale = wsize / norm;
    vec2 p = (v_uv - u_origin) * scale;
    float dist = length(p);

    float dx = max(u_origin.x, 1.0 - u_origin.x) * scale.x;
    float dy = max(u_origin.y, 1.0 - u_origin.y) * scale.y;
    float max_dist = sqrt(dx * dx + dy * dy);

    vec2 noise_p = v_uv * scale * 9.0 + vec2(u_seed * 4.3, u_seed * 7.1);
    float jagged = (fbm(noise_p) - 0.5) * 0.16
        + (fbm(noise_p * 2.3 - vec2(prog * 1.5, prog * 1.5)) - 0.5) * 0.06;
    float front = mix(-0.14, max_dist + 0.22, smoothstep(0.0, 0.90, prog)) + jagged;
    float d = dist - front;

    float survive;
    float scorch;
    float behind_dist;
    if (u_opening < 0.5) {
        survive = smoothstep(-0.012, 0.018, d);
        scorch = (1.0 - smoothstep(0.0, 0.075, d)) * survive;
        behind_dist = -d;
    } else {
        survive = 1.0 - smoothstep(-0.018, 0.012, d);
        scorch = (1.0 - smoothstep(0.0, 0.075, -d)) * survive;
        behind_dist = d;
    }

    vec4 win = sample_win(v_uv);
    float win_mask = max(
        win.a,
        max(
            max(sample_win(v_uv + vec2(0.025, 0.0)).a, sample_win(v_uv + vec2(-0.025, 0.0)).a),
            max(sample_win(v_uv + vec2(0.0, 0.025)).a, sample_win(v_uv + vec2(0.0, -0.025)).a)
        )
    );

    float env = smoothstep(0.0, 0.06, prog) * (1.0 - smoothstep(0.84, 1.0, prog));

    float rim = exp(-abs(d) * 52.0);
    float glow_noise = fbm(v_uv * scale * 14.0 + vec2(u_seed * 2.7 + prog * 3.0, prog * 4.5));
    float glow = exp(-abs(d) * 16.0) * (0.55 + 0.65 * glow_noise);

    vec2 ember_uv = v_uv * scale * 46.0 + vec2(u_seed * 5.9, prog * 7.5);
    vec2 ecell = floor(ember_uv);
    vec2 ef = fract(ember_uv) - vec2(0.5, 0.5);
    float e_rnd = hash12(ecell + vec2(floor(prog * 14.0), u_seed * 11.3));
    float e_dot = 1.0 - smoothstep(0.08, 0.28, length(ef));
    float e_band = (behind_dist > 0.0 && behind_dist < 0.26)
        ? (1.0 - behind_dist / 0.26)
        : 0.0;
    float spark = step(0.90, e_rnd) * e_dot * e_band * 1.15;

    float heat = clamp((rim * 1.25 + glow * 0.72 + spark) * win_mask * env, 0.0, 1.0);
    float fire_alpha = clamp(smoothstep(0.05, 0.38, heat) + rim * win_mask * env * 0.65, 0.0, 1.0);
    vec3 fire_rgb = ember_palette(clamp(heat * 0.9 + rim * 0.45, 0.0, 1.0));

    float smoke_band = (behind_dist > 0.0 && behind_dist < 0.18)
        ? (1.0 - behind_dist / 0.18)
        : 0.0;
    float smoke_noise = fbm(v_uv * scale * 10.0 + vec2(prog * 2.0, -prog * 3.2 + u_seed));
    float smoke_alpha = clamp(smoke_band * smoke_noise * 0.45 * win_mask * env * (1.0 - survive), 0.0, 0.55);
    vec4 smoke_out = vec4(vec3(0.08, 0.06, 0.05) * smoke_alpha, smoke_alpha);

    vec3 win_rgb = mix(win.rgb, win.rgb * 0.25 + vec3(0.32, 0.09, 0.02) * win.a, scorch * 0.85);
    vec4 win_out = vec4(min(win_rgb, vec3(win.a)), win.a) * survive;
    vec4 base = win_out + smoke_out * (1.0 - win_out.a);
    vec4 fire_out = vec4(fire_rgb * fire_alpha, fire_alpha);
    vec4 out_col = fire_out + base * (1.0 - fire_alpha);
    float out_a = clamp(out_col.a, 0.0, 1.0);
    gl_FragColor = vec4(clamp(min(out_col.rgb, vec3(out_a)), 0.0, 1.0), out_a);
}
"#;

/// GLSL ES 1.00 fragment shader for `matrix` (falling green digital rain columns).
pub const MATRIX_FRAG_SRC: &str = r#"
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D u_tex;
uniform float u_progress;
uniform float u_opening;
uniform float u_seed;
uniform vec2 u_win_size;
varying vec2 v_uv;

vec4 sample_win(vec2 uv) {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4(0.0);
    }
    return texture2D(u_tex, uv);
}

float hash12(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

float matrix_glyph(vec2 cell_id, vec2 cell_uv, float prog) {
    if (cell_uv.x < 0.14 || cell_uv.x > 0.86 || cell_uv.y < 0.10 || cell_uv.y > 0.90) {
        return 0.0;
    }
    vec2 inner = vec2((cell_uv.x - 0.14) / 0.72, (cell_uv.y - 0.10) / 0.80);
    float gx = floor(inner.x * 4.0);
    float gy = floor(inner.y * 6.0);
    float fx = fract(inner.x * 4.0);
    float fy = fract(inner.y * 6.0);
    float stroke_gap = step(0.12, fx) * step(fx, 0.88) * step(0.10, fy) * step(fy, 0.90);
    float tick = floor(prog * 14.0 + hash12(cell_id) * 7.0);
    float bit = hash12(cell_id * 3.17 + vec2(gx * 5.3 + gy * 11.9, tick * 1.73));
    float bar = (gy < 1.0 || gx < 1.0) ? step(0.32, bit) : step(0.52, bit);
    return bar * stroke_gap;
}

void main() {
    float prog = clamp(u_progress, 0.0, 1.0);
    if (prog <= 0.001) {
        gl_FragColor = (u_opening < 0.5) ? sample_win(v_uv) : vec4(0.0);
        return;
    }
    if (prog >= 0.999) {
        gl_FragColor = (u_opening < 0.5) ? vec4(0.0) : sample_win(v_uv);
        return;
    }

    vec2 wsize = max(u_win_size, vec2(1.0));
    float cell_w = clamp(floor(wsize.x / 46.0), 8.0, 16.0);
    float cell_h = cell_w * 1.35;
    vec2 px = v_uv * wsize;
    float col = floor(px.x / cell_w);
    float row = floor(px.y / cell_h);
    vec2 cell_uv = vec2(fract(px.x / cell_w), fract(px.y / cell_h));

    float delay = hash12(vec2(col, u_seed * 3.7)) * 0.35;
    float speed_r = hash12(vec2(col + 19.3, u_seed * 7.1));
    float span = (1.0 - delay) * mix(0.68, 1.0, speed_r);
    float col_p = clamp((prog - delay) / max(span, 0.05), 0.0, 1.0);
    float head_y = mix(-0.08, 1.72, col_p);
    float trail_len = 0.45 + 0.25 * hash12(vec2(col + 7.1, u_seed * 11.3));

    float survive;
    if (u_opening < 0.5) {
        survive = smoothstep(head_y - 0.015, head_y + 0.015, v_uv.y);
    } else {
        survive = 1.0 - smoothstep(head_y - 0.015, head_y + 0.015, v_uv.y);
    }

    vec4 win = sample_win(v_uv);
    float col_mask = (v_uv.x >= 0.0 && v_uv.x <= 1.0)
        ? sample_win(vec2(v_uv.x, clamp(v_uv.y, 0.01, 0.99))).a
        : 0.0;
    float env = smoothstep(0.0, 0.05, prog) * (1.0 - smoothstep(0.88, 1.0, prog));

    float dist_behind = head_y - v_uv.y;
    float trail = (dist_behind >= 0.0 && dist_behind <= trail_len)
        ? pow(max(1.0 - dist_behind / trail_len, 0.0001), 1.35)
        : 0.0;
    float head_glow = exp(-abs(dist_behind) * 34.0);
    float glyph = matrix_glyph(vec2(col, row), cell_uv, prog);

    float rain_strength = clamp((trail * (0.28 + 0.95 * glyph) + head_glow * (0.55 + 0.65 * glyph)) * col_mask * env, 0.0, 1.0);
    float rain_alpha = rain_strength;
    if (u_opening > 0.5) {
        rain_alpha *= mix(1.0, 0.65, survive);
    }
    vec3 dark_em = vec3(0.02, 0.30, 0.08);
    vec3 bright_g = vec3(0.10, 0.92, 0.30);
    vec3 head_c = vec3(0.78, 1.00, 0.85);
    vec3 rain_rgb = mix(dark_em, bright_g, clamp(trail * 1.15, 0.0, 1.0));
    rain_rgb = mix(rain_rgb, head_c, clamp(head_glow * 1.25, 0.0, 1.0));

    vec4 win_out = win * survive;
    vec4 rain_out = vec4(rain_rgb * rain_alpha, rain_alpha);
    vec4 out_col = rain_out + win_out * (1.0 - rain_alpha);
    float out_a = clamp(out_col.a, 0.0, 1.0);
    gl_FragColor = vec4(clamp(min(out_col.rgb, vec3(out_a)), 0.0, 1.0), out_a);
}
"#;

/// GLSL ES 1.00 fragment shader for `glide` (smooth 3D perspective tilt and fade).
pub const GLIDE_FRAG_SRC: &str = r#"
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D u_tex;
uniform float u_progress;
uniform float u_opening;
uniform vec2 u_win_size;
varying vec2 v_uv;

vec4 sample_win(vec2 uv) {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4(0.0);
    }
    return texture2D(u_tex, uv);
}

void main() {
    float prog = clamp(u_progress, 0.0, 1.0);
    if (prog <= 0.001) {
        gl_FragColor = (u_opening < 0.5) ? sample_win(v_uv) : vec4(0.0);
        return;
    }
    if (prog >= 0.999) {
        gl_FragColor = (u_opening < 0.5) ? vec4(0.0) : sample_win(v_uv);
        return;
    }

    float t = (u_opening > 0.5) ? (1.0 - prog) : prog;
    float e = t * t * (3.0 - 2.0 * t);

    float theta = 0.34 * e;
    float scale = mix(1.0, 0.88, e);
    float shift_y = 0.02 * e;
    float cam_z = 2.6;

    vec2 p = v_uv - vec2(0.5, 0.5);
    float denom = scale * (cos(theta) * cam_z + p.y * sin(theta));
    if (denom <= 0.05) {
        gl_FragColor = vec4(0.0);
        return;
    }
    float sy = (p.y - shift_y) * cam_z / denom;
    float z = -scale * sy * sin(theta);
    float sx = p.x * (cam_z + z) / (scale * cam_z);
    vec2 src_uv = vec2(sx + 0.5, sy + 0.5);

    vec2 wsize = max(u_win_size, vec2(1.0));
    float px_u = 1.0 / wsize.x;
    float px_v = 1.0 / wsize.y;
    float edge = smoothstep(0.0, px_u, src_uv.x)
        * (1.0 - smoothstep(1.0 - px_u, 1.0, src_uv.x))
        * smoothstep(0.0, px_v, src_uv.y)
        * (1.0 - smoothstep(1.0 - px_v, 1.0, src_uv.y));

    float alpha = (1.0 - e) * edge;
    vec4 out_col = sample_win(src_uv) * alpha;
    float out_a = clamp(out_col.a, 0.0, 1.0);
    gl_FragColor = vec4(clamp(min(out_col.rgb, vec3(out_a)), 0.0, 1.0), out_a);
}
"#;

/// GLSL ES 1.00 fragment shader for `broken-glass` (Voronoi shattering shards with gravity and glint).
pub const BROKEN_GLASS_FRAG_SRC: &str = r#"
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D u_tex;
uniform float u_progress;
uniform float u_opening;
uniform float u_seed;
uniform vec2 u_win_size;
uniform vec2 u_origin;
varying vec2 v_uv;

vec4 sample_win(vec2 uv) {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4(0.0);
    }
    return texture2D(u_tex, uv);
}

float hash12(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

vec2 hash22(vec2 p) {
    return vec2(hash12(p), hash12(p + vec2(37.1, 17.3)));
}

vec2 rot2(vec2 v, float a) {
    float c = cos(a);
    float s = sin(a);
    return vec2(v.x * c - v.y * s, v.x * s + v.y * c);
}

vec2 shard_rest_center(vec2 cell, float grid_scale, float seed) {
    vec2 jitter = hash22(cell + vec2(seed * 1.3, seed * 2.7));
    return (cell + vec2(0.16, 0.16) + 0.68 * jitter) / grid_scale;
}

void main() {
    float prog = clamp(u_progress, 0.0, 1.0);
    if (prog <= 0.001) {
        gl_FragColor = (u_opening < 0.5) ? sample_win(v_uv) : vec4(0.0);
        return;
    }
    if (prog >= 0.999) {
        gl_FragColor = (u_opening < 0.5) ? vec4(0.0) : sample_win(v_uv);
        return;
    }

    float t = (u_opening > 0.5) ? (1.0 - prog) : prog;
    vec2 wsize = max(u_win_size, vec2(1.0));
    float min_dim = min(wsize.x, wsize.y);
    vec2 aspect = wsize / min_dim;
    vec2 p = v_uv * aspect;
    vec2 orig_a = u_origin * aspect;
    float diag = max(length(aspect), 0.001);
    float grid_scale = 8.5;
    float crack_t = smoothstep(0.0, 0.14, t);

    float avg_burst = 0.36;
    float avg_grav = 1.15;
    float avg_st = clamp((t - 0.09) / 0.91, 0.0, 1.0);
    float avg_move = smoothstep(0.06, 1.0, avg_st);

    vec2 p_nograv = p - vec2(0.0, 0.5 * avg_grav * avg_move * avg_move);
    vec2 dv = p_nograv - orig_a;
    float dlen = length(dv);
    vec2 est_rest = orig_a + dv * max(0.0, (dlen - avg_burst * avg_move) / max(dlen, 0.0001));
    vec2 base_cell = floor(est_rest * grid_scale);

    vec4 best_col = vec4(0.0);
    float best_z = -1.0;
    float r_max = 1.02 / grid_scale;
    float r_max2 = r_max * r_max;

    for (int dy = -2; dy <= 2; dy++) {
        for (int dx = -2; dx <= 2; dx++) {
            vec2 cand = base_cell + vec2(float(dx), float(dy));
            vec2 rc = shard_rest_center(cand, grid_scale, u_seed);
            if (rc.x < -0.05 || rc.x > aspect.x + 0.05 || rc.y < -0.05 || rc.y > aspect.y + 0.05) {
                continue;
            }
            float rnd0 = hash12(cand + vec2(1.7, u_seed * 3.1));
            float rnd1 = hash12(cand + vec2(5.3, u_seed * 1.9));
            float rnd2 = hash12(cand + vec2(13.7, u_seed * 4.3));
            float rnd3 = hash12(cand + vec2(23.1, u_seed * 6.7));
            float z_order = hash12(cand + vec2(9.1, u_seed));

            float delay = clamp(length(rc - orig_a) / diag * 0.18 + rnd0 * 0.04, 0.0, 0.22);
            float st = clamp((t - delay) / max(1.0 - delay, 0.05), 0.0, 1.0);
            float move_t = smoothstep(0.06, 1.0, st);

            float burst = avg_burst + (rnd1 - 0.5) * 0.22;
            float grav = avg_grav + (rnd2 - 0.5) * 0.30;
            float ang_vel = (rnd3 - 0.5) * 8.0;

            vec2 dir_v = rc - orig_a;
            float dir_len = length(dir_v);
            vec2 dir = (dir_len > 0.0001) ? (dir_v / dir_len) : vec2(0.0, -1.0);
            vec2 cur_center = rc + dir * (burst * move_t) + vec2(0.0, 0.5 * grav * move_t * move_t);

            float angle = ang_vel * move_t;
            float s_scale = max(0.05, 1.0 - 0.50 * smoothstep(0.55, 1.0, st));
            vec2 local = rot2(p - cur_center, -angle) / s_scale;
            if (dot(local, local) > r_max2) {
                continue;
            }
            vec2 rest_p = rc + local;
            float d1 = dot(rest_p - rc, rest_p - rc);
            float d2 = 1e9;
            bool inside = true;
            for (int ny = -1; ny <= 1; ny++) {
                for (int nx = -1; nx <= 1; nx++) {
                    if (nx == 0 && ny == 0) {
                        continue;
                    }
                    vec2 nc = shard_rest_center(cand + vec2(float(nx), float(ny)), grid_scale, u_seed);
                    float nd = dot(rest_p - nc, rest_p - nc);
                    if (nd < d1) {
                        inside = false;
                        break;
                    }
                    if (nd < d2) {
                        d2 = nd;
                    }
                }
                if (!inside) {
                    break;
                }
            }
            if (!inside) {
                continue;
            }
            vec2 rest_uv = rest_p / aspect;
            vec4 w = sample_win(rest_uv);
            if (w.a <= 0.001 || z_order < best_z) {
                continue;
            }

            float edge_d = max(0.0, sqrt(d2) - sqrt(d1));
            float crack_line = (1.0 - smoothstep(0.001, 0.009, edge_d)) * crack_t;
            float bevel = (1.0 - smoothstep(0.004, 0.022, edge_d)) * crack_t;
            float glint = abs(sin(angle * 2.0 + rnd3 * 6.2831853)) * 0.28 * move_t;
            float fade = 1.0 - smoothstep(0.70, 1.0, st);

            vec3 rgb = mix(w.rgb, vec3(0.04) * w.a, crack_line * 0.55);
            rgb = mix(rgb, vec3(0.95, 0.98, 1.0) * w.a, bevel * 0.65);
            rgb += vec3(0.85, 0.93, 1.0) * glint * w.a;
            rgb = clamp(min(rgb, vec3(w.a)), 0.0, 1.0) * fade;
            best_col = vec4(rgb, w.a * fade);
            best_z = z_order;
        }
    }

    gl_FragColor = best_col;
}
"#;

/// GLSL ES 1.00 fragment shader for `apparition` (vortex suction and cloth-like flutter).
pub const APPARITION_FRAG_SRC: &str = r#"
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D u_tex;
uniform float u_progress;
uniform float u_opening;
uniform float u_seed;
uniform vec2 u_win_size;
varying vec2 v_uv;

vec4 sample_win(vec2 uv) {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4(0.0);
    }
    return texture2D(u_tex, uv);
}

float hash12(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

float vnoise(vec2 p) {
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    float a = hash12(i);
    float b = hash12(i + vec2(1.0, 0.0));
    float c = hash12(i + vec2(0.0, 1.0));
    float d = hash12(i + vec2(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

float fbm(vec2 p) {
    float v = 0.0;
    float a = 0.5;
    vec2 shift = vec2(37.2, 17.7);
    for (int i = 0; i < 4; i++) {
        v += a * vnoise(p);
        p = p * 2.02 + shift;
        a *= 0.5;
    }
    return v;
}

vec2 rot2(vec2 v, float a) {
    float c = cos(a);
    float s = sin(a);
    return vec2(v.x * c - v.y * s, v.x * s + v.y * c);
}

void main() {
    float prog = clamp(u_progress, 0.0, 1.0);
    if (prog <= 0.001) {
        gl_FragColor = (u_opening < 0.5) ? sample_win(v_uv) : vec4(0.0);
        return;
    }
    if (prog >= 0.999) {
        gl_FragColor = (u_opening < 0.5) ? vec4(0.0) : sample_win(v_uv);
        return;
    }

    float t = (u_opening > 0.5) ? (1.0 - prog) : prog;
    float e = t * t;
    vec2 wsize = max(u_win_size, vec2(1.0));
    vec2 aspect = wsize / min(wsize.x, wsize.y);
    vec2 c = vec2(0.5, 0.5);
    vec2 rel = (v_uv - c) * aspect;
    float r = length(rel);

    float suck_scale = 1.0 + 4.8 * e * (1.0 + 0.8 * t);
    float pinch = 1.0 + 0.85 * t * exp(-r * 2.2);
    float r_src = r * suck_scale * pinch;

    float twirl_dir = (fract(u_seed * 1.73) < 0.5) ? 1.0 : -1.0;
    float twirl_angle = twirl_dir * (2.6 * e + 3.2 * t * exp(-r * 1.9));
    vec2 twisted = (r > 0.0001) ? (rot2(rel, twirl_angle) * (r_src / r)) : vec2(0.0);

    float wave_amp = 0.075 * sin(t * 3.14159265) * (0.4 + 0.6 * t);
    float wx = sin(v_uv.y * 10.0 + t * 9.0 + u_seed * 3.1)
        + 0.5 * (fbm(v_uv * 4.5 + vec2(t * 3.0, u_seed)) - 0.5);
    float wy = cos(v_uv.x * 10.0 - t * 8.0 + u_seed * 5.7)
        + 0.5 * (fbm(v_uv * 4.5 + vec2(u_seed, -t * 3.0)) - 0.5);

    vec2 src_uv = c + twisted / aspect + vec2(wx, wy) * wave_amp;

    float px_u = 1.0 / wsize.x;
    float px_v = 1.0 / wsize.y;
    float edge = smoothstep(0.0, px_u, src_uv.x)
        * (1.0 - smoothstep(1.0 - px_u, 1.0, src_uv.x))
        * smoothstep(0.0, px_v, src_uv.y)
        * (1.0 - smoothstep(1.0 - px_v, 1.0, src_uv.y));

    float wisp = fbm(src_uv * 6.0 + vec2(u_seed * 2.3, t * 4.0));
    float alpha = (1.0 - smoothstep(0.15, 0.98, t + (wisp - 0.5) * 0.22 * t))
        * (1.0 - smoothstep(0.88, 1.0, t))
        * edge;

    vec4 out_col = sample_win(src_uv) * alpha;
    float out_a = clamp(out_col.a, 0.0, 1.0);
    gl_FragColor = vec4(clamp(min(out_col.rgb, vec3(out_a)), 0.0, 1.0), out_a);
}
"#;

/// GLSL ES 1.00 fragment shader for `aperture-panels` (mechanical sliding and yawing panels).
pub const APERTURE_PANELS_FRAG_SRC: &str = r#"
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D u_tex;
uniform float u_progress;
uniform float u_opening;
uniform float u_seed;
uniform vec2 u_win_size;
varying vec2 v_uv;

vec4 sample_win(vec2 uv) {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4(0.0);
    }
    return texture2D(u_tex, uv);
}

float hash12(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

void main() {
    float prog = clamp(u_progress, 0.0, 1.0);
    if (prog <= 0.001) {
        gl_FragColor = (u_opening < 0.5) ? sample_win(v_uv) : vec4(0.0);
        return;
    }
    if (prog >= 0.999) {
        gl_FragColor = (u_opening < 0.5) ? vec4(0.0) : sample_win(v_uv);
        return;
    }

    float t = (u_opening > 0.5) ? (1.0 - prog) : prog;
    vec2 wsize = max(u_win_size, vec2(1.0));
    float cols = clamp(floor(wsize.x / 52.0 + 0.5), 6.0, 16.0);
    float rows = clamp(floor(wsize.y / 140.0 + 0.5), 3.0, 6.0);

    if (v_uv.x < 0.0 || v_uv.x >= 1.0) {
        gl_FragColor = vec4(0.0);
        return;
    }

    float cx = floor(v_uv.x * cols);
    float col_u = (cx + 0.5) / cols;
    float edge_delay = (1.0 - abs(col_u - 0.5) * 2.0) * 0.42;
    float col_jitter = hash12(vec2(cx, u_seed * 5.3)) * 0.06;
    float col_delay = (edge_delay + col_jitter) * 0.85;
    float col_t = clamp((t - col_delay) / max(1.0 - col_delay, 0.15), 0.0, 1.0);

    float piston_sign = ((mod(cx, 2.0) < 0.5) ? 1.0 : -1.0)
        * ((hash12(vec2(cx + 3.1, u_seed)) < 0.25) ? -1.0 : 1.0);
    float piston_mag = 0.06 + 0.10 * hash12(vec2(cx + 11.7, u_seed * 2.9));
    float col_dy = piston_sign * piston_mag * smoothstep(0.0, 0.72, col_t);

    float vy = v_uv.y - col_dy;
    if (vy < 0.0 || vy >= 1.0) {
        gl_FragColor = vec4(0.0);
        return;
    }

    float cy = floor(vy * rows);
    float tile_delay = clamp(
        edge_delay + col_jitter + hash12(vec2(cx * 3.1 + cy, u_seed * 9.7)) * 0.05,
        0.0,
        0.56
    );
    float pt = clamp((t - tile_delay) / 0.42, 0.0, 1.0);
    if (pt >= 0.995) {
        gl_FragColor = vec4(0.0);
        return;
    }

    float scale_x = cos(pt * 1.5707963) * (1.0 - 0.12 * pt);
    float scale_y = 1.0 - 0.18 * pt * pt;
    if (scale_x <= 0.02) {
        gl_FragColor = vec4(0.0);
        return;
    }

    float lx = (v_uv.x * cols - cx) - 0.5;
    float ly = (vy * rows - cy) - 0.5;
    float tx = lx / scale_x;
    float ty = ly / scale_y;

    float gap = 0.035 * smoothstep(0.0, 0.22, pt);
    if (abs(tx) > 0.5 - gap || abs(ty) > 0.5 - gap) {
        gl_FragColor = vec4(0.0);
        return;
    }

    vec2 src_uv = vec2((cx + tx + 0.5) / cols, (cy + ty + 0.5) / rows);
    vec4 win = sample_win(src_uv);
    float shade = mix(1.0, 0.36, pt * pt);
    float bevel_on = smoothstep(0.01, 0.12, pt);
    float inner_w = 0.5 - gap;
    float light_e = ((tx < -inner_w + 0.08) || (ty < -inner_w + 0.08)) ? 0.16 : 0.0;
    float dark_e = ((tx > inner_w - 0.08) || (ty > inner_w - 0.08)) ? -0.14 : 0.0;
    float bevel = (light_e + dark_e) * bevel_on;
    float fade = 1.0 - smoothstep(0.86, 1.0, pt);

    vec3 rgb = clamp(min(win.rgb * shade + vec3(bevel) * win.a, vec3(win.a)), 0.0, 1.0);
    gl_FragColor = vec4(rgb, win.a) * fade;
}
"#;
