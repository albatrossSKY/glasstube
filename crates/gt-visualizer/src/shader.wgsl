// GlassTube Visualizer Studio — 10 Real-Time Ping-Pong WGSL Generative Shaders
// All uniforms are strictly 16-byte aligned to match `GpuUniforms` in `gpu.rs`.

struct Uniforms {
    // x = width, y = height, z = time, w = dt
    res_time: vec4<f32>,
    // x = mode (0..9), y = feedback_decay, z = vortex_taper, w = folds
    p0: vec4<f32>,
    // x = waveform_displacement, y = spread, z = line_width, w = halo
    p1: vec4<f32>,
    // x = speed, y = beat_reactivity, z = bass, w = mids
    p2: vec4<f32>,
    // x = treble, y = beat_energy, z = rms, w = frame_index
    p3: vec4<f32>,
    // 3-stop active palette colors
    col0: vec4<f32>,
    col1: vec4<f32>,
    col2: vec4<f32>,
    // 64 logarithmic FFT bands packed as 16 vec4s
    bands: array<vec4<f32>, 16>,
    // 64 waveform samples packed as 16 vec4s
    wave: array<vec4<f32>, 16>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var prev_tex: texture_2d<f32>;
@group(0) @binding(2) var prev_samp: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var verts = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let p = verts[vid];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

const PI: f32 = 3.14159265;
const TAU: f32 = 6.28318530;

fn sample_band(t: f32) -> f32 {
    let idx_f = clamp(t, 0.0, 0.999) * 63.0;
    let i0 = u32(floor(idx_f));
    let i1 = min(i0 + 1u, 63u);
    let f = fract(idx_f);
    let v0 = u.bands[i0 / 4u][i0 % 4u];
    let v1 = u.bands[i1 / 4u][i1 % 4u];
    return mix(v0, v1, f);
}

fn sample_wave(t: f32) -> f32 {
    let idx_f = fract(t) * 63.0;
    let i0 = u32(floor(idx_f));
    let i1 = (i0 + 1u) % 64u;
    let f = fract(idx_f);
    let v0 = u.wave[i0 / 4u][i0 % 4u];
    let v1 = u.wave[i1 / 4u][i1 % 4u];
    return mix(v0, v1, f);
}

fn rot2(p: vec2<f32>, a: f32) -> vec2<f32> {
    let c = cos(a);
    let s = sin(a);
    return vec2<f32>(p.x * c - p.y * s, p.x * s + p.y * c);
}

fn palette3(t: f32) -> vec3<f32> {
    let k = fract(t);
    if (k < 0.3333) {
        return mix(u.col0.rgb, u.col1.rgb, k * 3.0);
    } else if (k < 0.6666) {
        return mix(u.col1.rgb, u.col2.rgb, (k - 0.3333) * 3.0);
    } else {
        return mix(u.col2.rgb, u.col0.rgb, (k - 0.6666) * 3.0);
    }
}

fn hash21(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(123.34, 456.21));
    let d = dot(q, q + vec2<f32>(45.32, 45.32));
    return fract(q.x * q.y + d);
}

fn noise2(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u2 = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u2.x), mix(c, d, u2.x), u2.y);
}

fn fbm(p_in: vec2<f32>) -> f32 {
    var p = p_in;
    var v = 0.0;
    var a = 0.5;
    for (var i = 0; i < 4; i = i + 1) {
        v = v + a * noise2(p);
        p = rot2(p * 2.04, 0.58) + vec2<f32>(1.7, 9.2);
        a = a * 0.5;
    }
    return v;
}

// Mode 0: Smashing Acid Fractals (projectM / MilkDrop liquid cellular fractal feedback plasma)
fn mode_acid_fractals(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec3<f32> {
    let decay = u.p0.y;
    let taper = u.p0.z;
    let folds = max(u.p0.w, 2.0);
    let disp = u.p1.x;
    let spread = u.p1.y;
    let lw = u.p1.z;
    let halo = u.p1.w;
    let beat = u.p3.y * u.p2.y;
    let bass = u.p2.z;

    // Seamless MilkDrop organic swirl + outward zoom feedback (no radial hard seams)
    let d_uv = uv - vec2<f32>(0.5, 0.5);
    let r_uv = length(d_uv);
    let warp_ang = 0.011 * u.p2.x + 0.022 * sin(r_uv * 5.0 - t * 1.2) * (0.4 + bass);
    let zoom = 0.988 - 0.012 * beat - 0.006 * taper;
    let prev_uv = vec2<f32>(0.5, 0.5) + rot2(d_uv * zoom, warp_ang);
    let prev = textureSample(prev_tex, prev_samp, clamp(prev_uv, vec2<f32>(0.002), vec2<f32>(0.998))).rgb;

    // Rich liquid domain-warped cellular fractal plasma (Smashing Fractals aesthetic)
    let ang = atan2(p.y, p.x);
    let rad = length(p);
    let sector = TAU / max(folds, 3.0);
    let fold_a = abs(fract(ang / sector + 0.5) - 0.5) * sector;
    let p_fold = vec2<f32>(cos(fold_a), sin(fold_a)) * rad;

    let w_wave = sample_wave(clamp(rad * 0.35 + t * 0.08, 0.0, 0.99)) * disp * 0.45;
    var q = mix(p, p_fold, 0.45) * (1.25 + spread * 0.55);
    q = q + vec2<f32>(
        sin(q.y * 2.4 + t * 0.75 + w_wave) * 0.42,
        cos(q.x * 2.2 - t * 0.65 - w_wave) * 0.42,
    );

    var min_d = 10.0;
    var cell_energy = 0.0;
    var hue_acc = 0.0;
    var z = q;
    for (var i = 0; i < 4; i = i + 1) {
        let fi = f32(i);
        z = abs(z) / max(dot(z, z), 0.22) - vec2<f32>(0.92 + 0.14 * sin(t * 0.45 + fi), 0.78 + 0.16 * bass);
        z = rot2(z, 0.35 + 0.08 * sin(t * 0.3 + fi));
        let d_cell = abs(sin(z.x * 2.1 + t * 0.6) * cos(z.y * 2.1 - t * 0.5));
        min_d = min(min_d, d_cell);
        cell_energy = cell_energy + exp(-d_cell * (10.0 / max(lw, 0.3))) * (0.35 + 0.2 * fi);
        hue_acc = hue_acc + atan2(z.y, z.x) * 0.14 + length(z) * 0.18;
    }

    let band_val = sample_band(clamp(rad * 0.42, 0.0, 0.99));
    // Saturated psychedelic 3-stop palette cycling between deep acid violet, hot magenta, solar yellow & cyan
    let c_main = palette3(hue_acc * 0.65 + t * 0.14 + band_val * 0.3);
    let c_hot = palette3(hue_acc * 0.65 + 0.45 + t * 0.14);
    let vein = exp(-min_d * (16.0 / max(lw, 0.3))) * (0.65 + 0.85 * band_val + 0.65 * beat);
    let body = pow(clamp(cell_energy * 0.42, 0.0, 1.5), 1.35);

    let fresh = (c_main * body * 0.95 + c_hot * vein * 1.15) * (0.55 + 0.55 * halo);
    // Keep deep violet-black pockets so bright acid plasma cells pop vividly!
    let blended = prev * (decay * 0.84) + fresh * (1.0 - decay * 0.52);
    return max(blended - vec3<f32>(0.015), vec3<f32>(0.0));
}

// Mode 1: Feedback Dream (3D glowing vortex web filaments around a dark obsidian core!)
fn mode_feedback_dream(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec3<f32> {
    let decay = u.p0.y;
    let taper = u.p0.z;
    let folds = max(u.p0.w, 2.0);
    let disp = u.p1.x;
    let spread = u.p1.y;
    let lw = u.p1.z;
    let halo = u.p1.w;
    let beat = u.p3.y * u.p2.y;
    let bass = u.p2.z;

    // Gentle spiral zoom feedback toward outer edge so filaments weave luminous trails
    let d_uv = uv - vec2<f32>(0.5, 0.5);
    let swirl = 0.010 * u.p2.x + 0.014 * beat;
    let prev_uv = vec2<f32>(0.5, 0.5) + rot2(d_uv * (0.985 - 0.010 * taper), swirl);
    let prev = textureSample(prev_tex, prev_samp, clamp(prev_uv, vec2<f32>(0.002), vec2<f32>(0.998))).rgb;

    let rad = length(p);
    let ang = atan2(p.y, p.x);
    let core_r = 0.22 + 0.14 * taper + 0.05 * bass;

    // Dark velvet obsidian vortex core in center (matching Feedback Dream aesthetic!)
    let core_mask = smoothstep(core_r * 0.72, core_r * 1.18, rad);

    var filament_col = vec3<f32>(0.0);
    let strand_count = 6;
    for (var s = 0; s < strand_count; s = s + 1) {
        let fs = f32(s);
        let frac_s = fs / f32(strand_count);
        let band = sample_band(frac_s * 0.8 + 0.05);
        let wv = sample_wave(ang / TAU + fs * 0.17 + t * 0.06) * disp * 0.16;

        // Spiral hyperbolic filament radius modulated by folds & waveform
        let twist = ang * folds + t * (0.9 + fs * 0.18) * (1.0 - 2.0 * (fs % 2.0)) + rad * (4.5 * taper);
        let target_r = core_r
            + (0.14 + frac_s * 0.58 * spread)
            + sin(twist) * (0.09 + 0.16 * band * disp)
            + cos(ang * (folds + 2.0) - t * 1.3 + fs) * (0.05 + 0.08 * u.p2.w)
            + wv;

        let dist = abs(rad - target_r);
        let crisp = exp(-dist * (52.0 / max(lw, 0.25)));
        let bloom = exp(-dist * (12.0 / max(lw, 0.25))) * 0.36 * halo;

        let c = palette3(frac_s * 0.85 + t * 0.07 + rad * 0.25);
        filament_col = filament_col + c * (crisp * 1.15 + bloom) * (0.45 + 0.85 * band + 0.45 * beat);
    }

    // Subtle radial web spokes connecting filaments
    let spoke_wave = abs(sin(ang * folds * 2.0 + rad * 6.0 * taper - t * 1.1));
    let spoke = exp(-spoke_wave * (24.0 / max(lw, 0.3))) * smoothstep(core_r, core_r + 0.25, rad) * exp(-rad * 1.1);
    filament_col = filament_col + palette3(ang / TAU + t * 0.08) * spoke * (0.35 + u.p3.x * 0.8) * halo * 0.65;

    let composed = (prev * (decay * 0.93) + filament_col * (1.0 - decay * 0.45)) * (0.14 + 0.86 * core_mask);
    // Faint glowing rim around the obsidian core
    let rim = exp(-abs(rad - core_r) * 32.0) * (0.25 + 0.65 * bass + 0.5 * beat) * halo;
    return composed + u.col0.rgb * rim * 0.65;
}

// Mode 2: Vector Echoes (crisp 3D neon rainbow wireframe waveform depth corridor over deep black!)
fn mode_vector_echoes(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec3<f32> {
    let decay = u.p0.y;
    let taper = u.p0.z;
    let disp = u.p1.x;
    let spread = u.p1.y;
    let lw = u.p1.z;
    let halo = u.p1.w;
    let beat = u.p3.y * u.p2.y;

    let prev = textureSample(prev_tex, prev_samp, uv).rgb;
    var best_col = vec3<f32>(0.008, 0.010, 0.020);
    var glow_acc = vec3<f32>(0.0);

    // Subtle vanishing point breathing gently
    let vanish = vec2<f32>(0.0, 0.02 * sin(t * 0.45));
    let q = p - vanish;
    let ring_count = i32(clamp(10.0 + spread * 12.0, 10.0, 24.0));

    // Faint perspective corner rails guiding the 3D tunnel eye-lines
    let rail_slope = 0.56;
    let d_rail = min(abs(abs(q.y) - abs(q.x) * rail_slope), abs(q.x) * 1.4 + 0.5);
    let rail_fade = smoothstep(0.06, 0.35, length(q));
    best_col = best_col + vec3<f32>(0.10, 0.14, 0.24) * exp(-d_rail * 55.0) * rail_fade;

    for (var i = 0; i < 24; i = i + 1) {
        if (i >= ring_count) {
            break;
        }
        let fi = f32(i);
        // Smooth exponential depth progression so distant rings pack cleanly and near rings separate crisply
        let z_raw = fract(fi / f32(ring_count) - t * 0.22);
        let z = 0.16 + pow(z_raw, 1.35) * (1.85 + 0.9 * taper);

        // Project screen coordinate into this depth ring's local corridor plane
        let slice_p = q * z;
        let half_w = 1.05;
        let half_h = 0.58 + 0.03 * beat;
        if (abs(slice_p.x) > half_w + 0.08 || abs(slice_p.y) > half_h + 0.45) {
            continue;
        }

        let u_x = clamp((slice_p.x + half_w) / (half_w * 2.0), 0.0, 1.0);
        let edge_env = smoothstep(0.0, 0.16, u_x) * smoothstep(1.0, 0.84, u_x);
        let band = sample_band(abs(u_x - 0.5) * 2.0);
        let wv = sample_wave(u_x + fi * 0.045) * 0.18 * disp * edge_env;
        let wave_h = (wv + (band - 0.25) * 0.18 * disp * edge_env);

        // Clean rectangular wireframe tunnel walls + top/bottom live audio wave echoes
        let d_top = abs(slice_p.y - (half_h + wave_h));
        let d_bot = abs(slice_p.y + (half_h + wave_h * 0.85));
        let d_side = abs(abs(slice_p.x) - half_w) + max(0.0, abs(slice_p.y) - half_h);
        let d = min(min(d_top, d_bot), d_side);

        // Scale line thickness proportionally to depth so every wireframe stays razor sharp in screen pixels
        let px_d = d / max(z, 0.16);
        let thick = 0.0042 * max(lw, 0.35);
        let core = exp(-px_d / thick);
        let soft = exp(-px_d / (thick * 4.2)) * 0.16 * min(halo, 1.4);

        // Crisp depth cue: foreground bright, distant horizon fades smoothly into obsidian void
        let depth_fade = smoothstep(2.6, 0.28, z) * smoothstep(0.14, 0.24, z);

        // Full iridescent rainbow across horizontal corridor + depth shift (matching Vector Echoes!)
        let hue = fract(u_x * 0.92 + z_raw * 0.25 + t * 0.05);
        let c = palette3(hue);

        // Use max() for sharp foreground wireframe cores so overlapping depth rings NEVER blow out white!
        best_col = max(best_col, c * core * depth_fade * (0.95 + 0.35 * beat));
        glow_acc = glow_acc + c * soft * depth_fade * 0.45;
    }

    let fresh = best_col + min(glow_acc, vec3<f32>(0.65));
    // Gentle short trail persistence preserving crisp jet-black void contrast
    return max(prev * (decay * 0.38), fresh * 0.92) + fresh * 0.16;
}

// Mode 3: Circular Album Halo (radiant 360° orbital frequency spectrum + beat shockwaves)
fn mode_circular_halo(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec3<f32> {
    let decay = u.p0.y;
    let folds = max(u.p0.w, 1.0);
    let disp = u.p1.x;
    let spread = u.p1.y;
    let lw = u.p1.z;
    let halo = u.p1.w;
    let beat = u.p3.y * u.p2.y;
    let bass = u.p2.z;

    let d_uv = uv - vec2<f32>(0.5, 0.5);
    let prev_uv = vec2<f32>(0.5, 0.5) + d_uv * (0.988 - 0.012 * beat);
    let prev = textureSample(prev_tex, prev_samp, clamp(prev_uv, vec2<f32>(0.002), vec2<f32>(0.998))).rgb;

    let rad = length(p);
    let ang = atan2(p.y, p.x);
    let norm_a = fract(ang / TAU + 0.5);
    let mirror_a = abs(norm_a * 2.0 - 1.0);

    let band = sample_band(mirror_a);
    let wv = sample_wave(norm_a + t * 0.05) * 0.08 * disp;
    let base_r = 0.34 * spread + 0.06 * bass + 0.05 * beat;
    let outer_r = base_r + band * 0.36 * disp + wv;

    // Luminous spectrum ring + inner rim
    let d_outer = abs(rad - outer_r);
    let d_inner = abs(rad - base_r);
    let fill_band = smoothstep(outer_r + 0.015, outer_r - 0.015, rad) * smoothstep(base_r - 0.01, base_r + 0.01, rad);

    let spokes = 0.55 + 0.45 * cos(ang * 64.0);
    let c = palette3(mirror_a * 0.85 + t * 0.09);

    var fresh = c * fill_band * spokes * (0.45 + 0.85 * band);
    fresh = fresh + c * exp(-d_outer * (65.0 / max(lw, 0.3))) * 1.4 * halo;
    fresh = fresh + u.col2.rgb * exp(-d_inner * (55.0 / max(lw, 0.3))) * (0.7 + beat) * halo;

    // Expanding beat shockwave ring
    let shock_r = base_r + fract(t * 0.65) * 0.75;
    let shock = exp(-abs(rad - shock_r) * 38.0) * (1.0 - fract(t * 0.65)) * (0.25 + beat * 1.1);
    fresh = fresh + palette3(t * 0.2 + folds * 0.05) * shock * halo;

    return prev * (decay * 0.88) + fresh * (1.0 - decay * 0.42);
}

// Mode 4: Aurora Ribbons (layered silk curtains driven by bass, mids, treble)
fn mode_aurora_ribbons(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec3<f32> {
    let decay = u.p0.y;
    let disp = u.p1.x;
    let spread = u.p1.y;
    let lw = u.p1.z;
    let halo = u.p1.w;
    let beat = u.p3.y * u.p2.y;

    let prev_uv = uv + vec2<f32>(0.0, -0.003 * u.p2.x);
    let prev = textureSample(prev_tex, prev_samp, clamp(prev_uv, vec2<f32>(0.002), vec2<f32>(0.998))).rgb;

    var col = vec3<f32>(0.010, 0.014, 0.028);
    let ux = uv.x;

    for (var i = 0; i < 6; i = i + 1) {
        let fi = f32(i);
        let frac_i = fi / 5.0;
        let band = sample_band(clamp(ux * 0.7 + frac_i * 0.25, 0.0, 0.99));
        let wv = sample_wave(ux + fi * 0.13) * 0.16 * disp;

        let y_curve = (frac_i - 0.5) * 0.85 * spread
            + sin(p.x * (2.2 + fi * 0.45) + t * (0.7 + fi * 0.18)) * (0.14 + 0.18 * band * disp)
            + cos(p.x * 1.4 - t * 0.5 + fi) * 0.09
            + wv;

        let dy = p.y - y_curve;
        let curtain = exp(-abs(dy) * (16.0 / max(lw, 0.3))) * (0.35 + 0.85 * band + 0.35 * beat);
        let upward_shimmer = smoothstep(-0.02, 0.32, dy) * exp(-max(dy, 0.0) * 4.5) * (0.28 + 0.5 * band);
        let c = palette3(frac_i * 0.75 + ux * 0.35 + t * 0.05);
        col = col + c * (curtain * 0.95 + upward_shimmer * 0.55) * halo * 0.75;
    }

    return prev * (decay * 0.84) + col * (1.0 - decay * 0.45);
}

// Mode 5: Spiral Bloom (golden-angle recursive petals with optical feedback)
fn mode_spiral_bloom(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec3<f32> {
    let decay = u.p0.y;
    let taper = u.p0.z;
    let folds = max(u.p0.w, 3.0);
    let disp = u.p1.x;
    let lw = u.p1.z;
    let halo = u.p1.w;
    let beat = u.p3.y * u.p2.y;

    let d_uv = uv - vec2<f32>(0.5, 0.5);
    let prev_uv = vec2<f32>(0.5, 0.5) + rot2(d_uv * (0.978 - 0.014 * beat), 0.018 * u.p2.x);
    let prev = textureSample(prev_tex, prev_samp, clamp(prev_uv, vec2<f32>(0.002), vec2<f32>(0.998))).rgb;

    let rad = length(p);
    let ang = atan2(p.y, p.x);
    let band = sample_band(clamp(rad * 0.75, 0.0, 0.99));
    let wv = sample_wave(ang / TAU + t * 0.08) * 0.14 * disp;

    let petal_a = sin(ang * folds + rad * (5.0 + 4.0 * taper) - t * 1.6);
    let petal_b = cos(ang * (folds + 1.0) - rad * 3.5 + t * 1.1);
    let contour = abs(rad - (0.36 + 0.24 * petal_a * petal_b * disp + wv + 0.16 * band));

    let crisp = exp(-contour * (38.0 / max(lw, 0.3)));
    let bloom = exp(-contour * (9.0 / max(lw, 0.3))) * 0.38 * halo;
    let c = palette3(ang / TAU + rad * 0.55 - t * 0.1);
    let fresh = c * (crisp + bloom) * (0.45 + 0.85 * band + 0.55 * beat);

    return prev * (decay * 0.92) + fresh * (1.0 - decay * 0.45);
}

// Mode 6: Spectrum Starburst (3D warp-speed starfield & radial harmonic rays)
fn mode_starburst(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec3<f32> {
    let decay = u.p0.y;
    let folds = max(u.p0.w, 3.0);
    let disp = u.p1.x;
    let spread = u.p1.y;
    let lw = u.p1.z;
    let halo = u.p1.w;
    let beat = u.p3.y * u.p2.y;

    let d_uv = uv - vec2<f32>(0.5, 0.5);
    let prev_uv = vec2<f32>(0.5, 0.5) + d_uv * (0.965 - 0.020 * beat);
    let prev = textureSample(prev_tex, prev_samp, clamp(prev_uv, vec2<f32>(0.002), vec2<f32>(0.998))).rgb;

    let rad = max(length(p), 0.001);
    let ang = atan2(p.y, p.x);
    let sector_t = fract(ang / TAU + 0.5);
    let band = sample_band(fract(sector_t * 2.0));

    // Radial harmonic warp rays
    let ray_pattern = pow(max(0.0, cos(ang * folds * 3.0 + t * 0.6)), 6.0 / max(lw, 0.4));
    let ray_len = 0.25 + band * 0.72 * disp * spread;
    let ray_mask = smoothstep(ray_len + 0.12, ray_len * 0.3, rad) * smoothstep(0.03, 0.12, rad);
    let rays = palette3(sector_t + t * 0.08) * ray_pattern * ray_mask * (0.45 + 0.9 * band + 0.6 * beat) * halo;

    // 3D warp star particles flying outward
    var stars = vec3<f32>(0.0);
    for (var layer = 0; layer < 4; layer = layer + 1) {
        let fl = f32(layer);
        let z = fract(fl * 0.25 - t * 0.35);
        let scale = mix(14.0, 2.0, z) * spread;
        let cell = floor(p * scale);
        let local = fract(p * scale) - vec2<f32>(0.5, 0.5);
        let h = hash21(cell + vec2<f32>(fl * 19.3, fl * 7.1));
        if (h > 0.72) {
            let offset = vec2<f32>(hash21(cell + vec2<f32>(3.1, 1.7)), hash21(cell + vec2<f32>(9.2, 5.4))) - vec2<f32>(0.5);
            let d = length(local - offset * 0.6);
            let pt = exp(-d * (22.0 / max(lw, 0.35))) * smoothstep(0.0, 0.2, z) * smoothstep(1.0, 0.7, z);
            stars = stars + palette3(h + t * 0.1) * pt * (0.8 + beat * 0.9) * halo;
        }
    }

    return prev * (decay * 0.86) + (rays + stars) * (1.0 - decay * 0.35);
}

// Mode 7: Prism Cathedral (kaleidoscopic stained-glass crystal geometry)
fn mode_prism_cathedral(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec3<f32> {
    let decay = u.p0.y;
    let folds = max(u.p0.w, 3.0);
    let disp = u.p1.x;
    let lw = u.p1.z;
    let halo = u.p1.w;
    let beat = u.p3.y * u.p2.y;

    let d_uv = uv - vec2<f32>(0.5, 0.5);
    let prev_uv = vec2<f32>(0.5, 0.5) + rot2(d_uv * 0.988, -0.008 * u.p2.x);
    let prev = textureSample(prev_tex, prev_samp, clamp(prev_uv, vec2<f32>(0.002), vec2<f32>(0.998))).rgb;

    let ang = atan2(p.y, p.x);
    let rad = length(p);
    let sec = TAU / folds;
    let fa = abs(fract(ang / sec + 0.5) - 0.5) * sec;
    var q = vec2<f32>(cos(fa), sin(fa)) * rad;
    q = rot2(q, t * 0.22);

    var lattice = 0.0;
    var tint_t = 0.0;
    for (var i = 0; i < 4; i = i + 1) {
        let fi = f32(i);
        let band = sample_band(fi * 0.22 + 0.08);
        q = abs(q) - vec2<f32>(0.28 + 0.10 * band * disp, 0.22 + 0.08 * sin(t * 0.7 + fi));
        q = rot2(q, 0.48 + 0.12 * beat);
        let d = min(abs(q.x), abs(q.y));
        lattice = lattice + exp(-d * (34.0 / max(lw, 0.3))) * (0.4 + 0.7 * band);
        tint_t = tint_t + length(q) * 0.35;
    }

    let c = palette3(tint_t + t * 0.08);
    let fresh = c * lattice * halo * (0.55 + 0.5 * beat);
    return prev * (decay * 0.88) + fresh * (1.0 - decay * 0.45);
}

// Mode 8: Liquid Drift (domain-warped iridescent fluid marble waves)
fn mode_liquid_drift(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec3<f32> {
    let decay = u.p0.y;
    let disp = u.p1.x;
    let spread = u.p1.y;
    let halo = u.p1.w;
    let beat = u.p3.y * u.p2.y;
    let bass = u.p2.z;

    let prev = textureSample(prev_tex, prev_samp, uv).rgb;
    let q = p * (1.4 + 0.8 * spread);
    let w1 = fbm(q + vec2<f32>(t * 0.22, -t * 0.17));
    let w2 = fbm(q + vec2<f32>(w1 * 2.2 * disp, -w1 * 1.8) + vec2<f32>(-t * 0.14, t * 0.19));
    let wv = sample_wave(w2 + t * 0.06) * 0.25 * disp;
    let v = fbm(q + vec2<f32>(w2 * 2.4 + wv, w1 * 2.0));

    let band = sample_band(clamp(v, 0.0, 0.99));
    let c = palette3(v * 1.35 + w2 * 0.4 + t * 0.04);
    let ridge = pow(clamp(1.0 - abs(v * 2.0 - 1.0), 0.0, 1.0), 3.0) * (0.45 + 0.9 * band + 0.5 * beat);
    let fresh = c * (0.28 + 0.72 * v + ridge * halo * 0.8) * (0.65 + 0.45 * bass);

    return prev * (decay * 0.78) + fresh * (1.0 - decay * 0.58);
}

// Mode 9: Matrix LED (32-column studio spectrum wall with peak bloom & glass grid)
fn mode_matrix_led(uv: vec2<f32>, _p: vec2<f32>, t: f32) -> vec3<f32> {
    let decay = u.p0.y;
    let disp = u.p1.x;
    let halo = u.p1.w;
    let beat = u.p3.y * u.p2.y;

    let prev = textureSample(prev_tex, prev_samp, uv).rgb;
    let cols = 32.0;
    let rows = 20.0;

    let gx = uv.x * cols;
    let gy = (1.0 - uv.y) * rows;
    let col_idx = floor(gx);
    let cell = fract(vec2<f32>(gx, gy));

    let band = clamp(sample_band((col_idx + 0.5) / cols) * (0.85 + 0.35 * disp), 0.03, 1.0);
    let level_row = band * rows;

    let pad = 0.14;
    let in_cell = step(pad, cell.x) * step(cell.x, 1.0 - pad) * step(pad, cell.y) * step(cell.y, 1.0 - pad);
    let row_frac = (floor(gy) + 0.5) / rows;
    let lit = step(floor(gy), level_row);
    let peak_cap = step(abs(floor(gy) - floor(level_row)), 0.5);

    let led_col = palette3(row_frac * 0.75 + col_idx / cols * 0.25 + t * 0.02);
    let bg_led = vec3<f32>(0.04, 0.05, 0.08) * in_cell;
    let active_led = led_col * in_cell * lit * (0.75 + 0.35 * beat) * halo;
    let cap_glow = vec3<f32>(1.0, 0.98, 0.95) * in_cell * peak_cap * 0.95;

    // Soft glass reflection glow behind active bars
    let bloom = led_col * exp(-abs((1.0 - uv.y) - band) * 14.0) * 0.22 * halo;
    let fresh = bg_led + active_led + cap_glow + bloom;

    return prev * (decay * 0.60) + fresh * (1.0 - decay * 0.35);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let res = u.res_time.xy;
    let t = u.res_time.z * u.p2.x;
    let aspect = res.x / max(res.y, 1.0);
    let p = vec2<f32>((in.uv.x * 2.0 - 1.0) * aspect, (1.0 - in.uv.y * 2.0));

    let mode = u32(round(u.p0.x));
    var col = vec3<f32>(0.0);

    switch mode {
        case 0u: { col = mode_acid_fractals(in.uv, p, t); }
        case 1u: { col = mode_feedback_dream(in.uv, p, t); }
        case 2u: { col = mode_vector_echoes(in.uv, p, t); }
        case 3u: { col = mode_circular_halo(in.uv, p, t); }
        case 4u: { col = mode_aurora_ribbons(in.uv, p, t); }
        case 5u: { col = mode_spiral_bloom(in.uv, p, t); }
        case 6u: { col = mode_starburst(in.uv, p, t); }
        case 7u: { col = mode_prism_cathedral(in.uv, p, t); }
        case 8u: { col = mode_liquid_drift(in.uv, p, t); }
        default: { col = mode_matrix_led(in.uv, p, t); }
    }

    // Subtle filmic Reinhard tone mapping so intense blooms glow cleanly without harsh clipping
    let mapped = col / (vec3<f32>(1.0) + col * 0.55);
    let vignette = 1.0 - dot(in.uv - vec2<f32>(0.5), in.uv - vec2<f32>(0.5)) * 0.35;
    let final_rgb = clamp(mapped * vignette, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(final_rgb, 1.0);
}
