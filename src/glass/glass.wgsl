// Liquid glass, a compact port of slab/engine/glass-engine.js
// (sdCorner, refractOf, the dispersion split and part of colorOps).

// One shape. kind: 0 glass body, 1 glass tile, 2 flat fill, 3 lens (a clear
// pill or knob that bends what is under it, labels included).
// A tile's color.xy moves its label; color.z caps its corner radius (px).
struct Slab {
    rect: vec4f,  // x, y, w, h in window px
    style: vec4f, // kind, dark tile (0/1), label scale, lens strength
    color: vec4f, // flat fill colour
}

struct Globals {
    size: vec2f,       // window size, px
    origin: vec2f,     // window top-left on screen, px
    screen: vec2f,     // screen size, px
    hover: f32,        // hovered slab index, -1 = none
    count: f32,
    live: f32,         // 1 = `wall` is a screen capture centred on the window
    scale: f32,        // physical px per logical px
    apple: f32,        // Apple look on the body: 0 off, 1 dock dark, 2 dock light, 3 clear, 4 regular
    look: array<vec4f, 5>, // user settings, in the order of settings.rs
    slabs: array<Slab, 96>,
}

@group(0) @binding(0) var<uniform> G: Globals;
@group(0) @binding(1) var wall: texture_2d<f32>;    // sharp wallpaper
@group(0) @binding(2) var frosted: texture_2d<f32>; // blurred wallpaper
@group(0) @binding(3) var labels: texture_2d<f32>;  // text, window sized
@group(0) @binding(4) var samp: sampler;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}

// Wallpaper drawn in "fill" mode: scaled to cover the screen, centred.
fn wallUV(p: vec2f) -> vec2f {
    let tex = vec2f(textureDimensions(wall));
    if (G.live > 0.5) {
        return (p + 0.5 * (tex - G.size)) / tex;
    }
    let scale = max(G.screen.x / tex.x, G.screen.y / tex.y);
    return (G.origin + p - 0.5 * G.screen) / (tex * scale) + 0.5;
}

// Box with squircle (continuous) corners: x = signed distance (< 0 inside),
// yz = outward normal. The corner is a superellipse of order K.
fn sdBox(p: vec2f, half: vec2f, r: f32, K: f32) -> vec3f {
    let q = abs(p) - half + r;
    var sd: f32;
    var g: vec2f;
    if (q.x > 0.0 && q.y > 0.0) {
        let m = pow(pow(q.x, K) + pow(q.y, K), 1.0 / K);
        sd = m - r;
        g = normalize(pow(q / m, vec2f(K - 1.0)));
    } else if (q.x > q.y) {
        sd = q.x - r;
        g = vec2f(1.0, 0.0);
    } else {
        sd = q.y - r;
        g = vec2f(0.0, 1.0);
    }
    return vec3f(sd, g * select(vec2f(-1.0), vec2f(1.0), p >= vec2f(0.0)));
}

fn backdrop(p: vec2f, frostMix: f32) -> vec3f {
    let uv = wallUV(p);
    let a = textureSampleLevel(wall, samp, uv, 0.0).rgb;
    let b = textureSampleLevel(frosted, samp, uv, 0.0).rgb;
    return mix(a, b, frostMix);
}

// Apple's iPhone glass, dark: regular and clear, from glass-probe `GLASS_RECIPE.md`
// (2026-12-18; numbers from its `recipe\*.json`). Lengths marked 3 are px at 3x.
fn lumaOf(c: vec3f) -> f32 {
    return dot(c, vec3f(0.2126, 0.7152, 0.0722));
}

// The sharp picture alone: backdrop() would read the frosted one too.
fn sharp(p: vec2f) -> vec3f {
    return textureSampleLevel(wall, samp, wallUV(p), 0.0).rgb;
}

// The sharp picture under a gaussian of `sigma` window px.
fn soft(p: vec2f, sigma: f32) -> vec3f {
    if (sigma < 0.35) { return sharp(p); }
    var sum = vec3f(0.0);
    var all = 0.0;
    for (var y = -4; y <= 4; y++) {
        for (var x = -4; x <= 4; x++) {
            let o = vec2f(f32(x), f32(y)) * 0.55;  // close enough not to ghost
            let w = exp(-0.5 * dot(o, o));
            sum += w * sharp(p + o * sigma);
            all += w;
        }
    }
    return sum / all;
}

// Grey out (0-255) for grey in, at this shortest side in points.
fn toneOf(y: f32, side: f32) -> f32 {
    var t = array<array<f32, 16>, 4>(
        array<f32, 16>(32.00000, 48.00000, 64.00000, 79.00000, 93.00000, 106.00000, 118.00000, 129.00000, 139.00000, 148.00000, 157.00000, 164.00000, 171.00000, 176.00000, 181.00000, 185.00000),
        array<f32, 16>(32.00000, 48.00000, 63.00000, 77.00000, 90.00000, 102.00000, 114.00000, 124.00000, 133.00000, 141.00000, 148.00000, 154.00000, 158.00000, 162.00000, 164.00000, 166.00000),
        array<f32, 16>(32.00000, 47.00000, 62.00000, 76.00000, 88.00000, 100.00000, 111.00000, 120.00000, 128.00000, 135.00000, 141.00000, 145.00000, 148.00000, 150.00000, 151.00000, 150.00000),
        array<f32, 16>(32.00000, 47.00000, 61.00000, 75.00000, 88.00000, 99.00000, 110.00000, 119.00000, 127.00000, 134.00000, 139.00000, 143.00000, 146.00000, 147.00000, 148.00000, 146.00000));
    var at = array<f32, 4>(64.0, 84.0, 100.0, 110.0);
    var k = 0u;
    while (k < 2u && side > at[k + 1u]) { k++; }
    let between = clamp((side - at[k]) / (at[k + 1u] - at[k]), 0.0, 1.0);
    let v = clamp(y * 15.0, 0.0, 14.9999);
    let j = u32(v);
    let f = v - f32(j);
    return mix(mix(t[k][j], t[k][j + 1u], f), mix(t[k + 1u][j], t[k + 1u][j + 1u], f), between);
}

fn edgeLight(d3: f32, n: vec2f, clear: bool) -> f32 {
    var q = array<f32, 20>(0.45640, -0.03284, 1.00677, -0.30586, 0.02974, 0.05517, 0.01396, -0.06254, -0.02377, -0.01213, 0.01719, -0.02205, 0.05737, -0.03661, 0.00322, -0.00110, 0.01158, -0.01885, -0.00934, -0.00009);
    var l = array<f32, 10>(-0.09983, 0.00843, -0.39130, 0.01451, 0.18104, 0.00877, -0.00172, -0.04514, -0.01471, -0.01173);
    if (clear) {
        q = array<f32, 20>(0.55182, -0.00851, 1.04435, -0.12296, 0.01393, 0.05433, 0.00220, 0.01895, -0.11310, 0.02271, 0.06988, 0.00132, 0.01866, -0.06123, -0.00964, 0.01917, 0.00007, -0.02744, -0.02284, 0.00150);
        l = array<f32, 10>(-0.08605, -0.00587, -0.29928, -0.08668, 0.10994, 0.01258, -0.00431, -0.04008, -0.01761, -0.06203);
    }
    var widths = array<f32, 4>(1.0, 3.0, 9.0, 30.0);
    var c = 0.0;
    for (var k = 0u; k < 4u; k++) {
        let j = k * 5u;
        c += exp(-d3 / widths[k]) * (q[j] + q[j + 1u] * n.y + q[j + 2u] * n.y * n.y + q[j + 3u] * abs(n.x)
            + q[j + 4u] * n.x * n.x * n.y);
    }
    var at = array<f32, 2>(0.5, 2.8);
    var wide = array<f32, 2>(1.0, 1.6);
    for (var k = 0u; k < 2u; k++) {
        let j = k * 5u;
        let x = (d3 - at[k]) / wide[k];
        c += exp(-x * x) * (l[j] + l[j + 1u] * n.y + l[j + 2u] * n.y * n.y + l[j + 3u] * abs(n.x)
            + l[j + 4u] * n.x * n.x * n.y * n.y);
    }
    return c;
}

// `radius` and `squircle`: the outline being drawn, which stays as it is; only
// the direction of the bend follows Apple's wider circular corner.
fn appleGlass(p: vec2f, pc: vec2f, half: vec2f, radius: f32, squircle: bool, sd: f32, clear: bool) -> vec3f {
    let s = max(G.scale, 0.1);
    let u = s / 3.0;                       // window px in one 3x px
    let short = min(half.x, half.y);
    let side = 2.0 * short / s;            // shortest side, pt
    let d = max(-sd, 0.0);
    let reach = select(1.0, 1.528, squircle);
    let n = normalize(sdBox(pc, half, min(radius * reach, short), 2.0).yz + vec2f(1e-6, 0.0));
    var amount = min(0.5 * side, 60.0);
    var height = min(0.25 * side, 20.0);
    if (clear) {
        amount = min(0.65 * side, 60.0);
        height = 20.0;
    }
    let t = clamp(d / (height * s), 0.0, 1.0);
    let q = p - n * amount * s * (1.0 - sqrt(max(1.0 - (1.0 - t) * (1.0 - t), 0.0)));
    var c: vec3f;
    if (clear) {
        let b = soft(q, 1.000 * u);
        let y = lumaOf(b);
        c = vec3f(0.1262) + 0.9483 * (vec3f(y) + 0.9665 * (b - vec3f(y)));
    } else {
        let big = 1.0 / (1.0 + exp(-(side * 3.0 - 349.957) / 28.708));
        let sigma = min(0.728 + (6.771 - 0.728) * big + 0.208 * exp(-d / u / 63.119), 18.0);
        let bent = soft(q, sigma * u);
        let spread = 6.576 * u;
        var other = soft(p, spread);
        let opacity = clamp((side - 64.0) / 120.0, 0.0, 0.8);
        if (opacity > 0.0) {
            let reachOut = 0.35 * side * s;
            let k = clamp(1.0 - d / reachOut, 0.0, 1.0);
            other = max(other, soft(p + n * reachOut * (1.0 - sqrt(max(1.0 - k * k, 0.0))), spread));
        }
        let base = lumaOf(bent);
        var w = 0.716;
        if (lumaOf(other) > base) {
            w = 0.18 * pow(clamp(1.0 - base, 0.0001, 1.0), 3.212) * opacity / 0.8;
        }
        let rgb = mix(bent, other, clamp(w, 0.0, 1.0));
        let y = lumaOf(rgb);
        let f = vec3f(0.125 + y) + 1.3 * (rgb - vec3f(y));
        c = f * (toneOf(y, side) / 255.0) / max(lumaOf(f), 0.001);
    }
    // the rim's lines are about one 3x px wide: average them over what this
    // pixel covers (at 3x that is one reading, as fitted)
    let taps = select(4u, 1u, u > 0.999);
    var rim = 0.0;
    for (var i = 0u; i < taps; i++) {
        rim += edgeLight(max(d + (f32(i) + 0.5) / f32(taps) - 0.5, 0.0) / u, n, clear);
    }
    return clamp(c + vec3f(rim / f32(taps)), vec3f(0.0), vec3f(1.0));
}

// Copied from win-glass `glass.wgsl` (the strip has no tiles),
// plus the trial's edge bleed (win-glass-trials\law\out\terms-*-knee.json).
// Apple's iPad dock and icon tiles, dark and light, each fitted to its own screenshot
// (`apple = on | dark | light`). Fitted at 2 px a point: `two` turns window px into those.
// Written by win-glass-trials\law\port_app.py; numbers and method in its README.
fn appleDockDark(p: vec2f, sd: f32, outward: vec2f) -> vec3f {
    let two = 2.0 / max(G.scale, 1.0);
    let depth = max(-sd, 0.0) * two;
    let n = normalize(outward + vec2f(1e-6, 0.0));
    // the bend: a quarter circle from the rim
    let edge = clamp(1.0 - depth / 27.070, 0.0, 1.0);
    let f = 1.0 - sqrt(max(1.0 - edge * edge, 0.0));
    let behind = backdrop(p - n * (58.537 * f / two), G.look[0].w);
    let luma = dot(behind, vec3f(0.2126, 0.7152, 0.0722));
    var c = vec3f(0.72335 * luma + 0.06952) + 1.08503 * (behind - vec3f(luma));
    // light by depth and by which way the rim faces
    var light = array<f32, 20>(-0.02285, 0.00452, 0.01396, -0.03821, -0.01243, 0.02689, 0.00257, 0.03553, -0.02330, -0.01851, 0.02758, 0.00402, -0.01219, -0.01644, -0.00777, 0.03613, -0.00201, -0.03980, -0.05041, 0.00080);
    var widths = array<f32, 4>(1.0, 3.0, 9.0, 24.0);
    for (var k = 0u; k < 4u; k++) {
        let j = k * 5u;
        c += vec3f(exp(-depth / widths[k]) * (light[j] + light[j + 1u] * n.y + light[j + 2u] * n.y * n.y
            + light[j + 3u] * abs(n.x) + light[j + 4u] * n.x * n.x * n.y));
    }
    // edge bleed: the soft surroundings showing at the rim
    var far = vec3f(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            far += backdrop(p + vec2f(f32(x), f32(y)) * (26.0 / two), 1.0);
        }
    }
    c += (exp(-depth / 6.0) * 0.13513 + exp(-depth / 18.0) * -0.04200 + exp(-depth / 50.0) * 0.00104) * (far / 9.0 - behind);
    // the bends of the tone curve, then the thin outline
    c += vec3f(-0.01223 * max(luma - 0.29412, 0.0));
    c += vec3f(-0.06238 * max(luma - 0.41176, 0.0));
    c += vec3f(-0.08730 * max(luma - 0.54902, 0.0));
    c += vec3f(-0.03494 * max(luma - 0.68627, 0.0));
    let e0 = exp(-((depth - 0.4) / 0.9) * ((depth - 0.4) / 0.9));
    c += vec3f(e0 * (0.06896 + 0.01756 * n.y + 0.03974 * n.y * n.y + 0.04670 * abs(n.x) + -0.00819 * n.x * n.x * n.y * n.y));
    let e1 = exp(-((depth - 2.2) / 1.3) * ((depth - 2.2) / 1.3));
    c += vec3f(e1 * (0.00714 + -0.00057 * n.y + -0.00497 * n.y * n.y + -0.00375 * abs(n.x) + -0.00548 * n.x * n.x * n.y * n.y));
    return clamp(c, vec3f(0.0), vec3f(1.0));
}

fn appleDockLight(p: vec2f, sd: f32, outward: vec2f) -> vec3f {
    let two = 2.0 / max(G.scale, 1.0);
    let depth = max(-sd, 0.0) * two;
    let n = normalize(outward + vec2f(1e-6, 0.0));
    // the bend: a quarter circle from the rim
    let edge = clamp(1.0 - depth / 26.802, 0.0, 1.0);
    let f = 1.0 - sqrt(max(1.0 - edge * edge, 0.0));
    let behind = backdrop(p - n * (58.377 * f / two), G.look[0].w);
    let luma = dot(behind, vec3f(0.2126, 0.7152, 0.0722));
    var c = vec3f(0.74747 * luma + 0.14912) + 1.24200 * (behind - vec3f(luma));
    // light by depth and by which way the rim faces
    var light = array<f32, 20>(0.02798, 0.00159, 0.03595, -0.03747, -0.00175, 0.05916, -0.00050, 0.04375, -0.04804, -0.01144, 0.02469, 0.00257, -0.00250, -0.03542, -0.01087, 0.00981, -0.00136, -0.01480, -0.00864, 0.00851);
    var widths = array<f32, 4>(1.0, 3.0, 9.0, 24.0);
    for (var k = 0u; k < 4u; k++) {
        let j = k * 5u;
        c += vec3f(exp(-depth / widths[k]) * (light[j] + light[j + 1u] * n.y + light[j + 2u] * n.y * n.y
            + light[j + 3u] * abs(n.x) + light[j + 4u] * n.x * n.x * n.y));
    }
    // edge bleed: the soft surroundings showing at the rim
    var far = vec3f(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            far += backdrop(p + vec2f(f32(x), f32(y)) * (26.0 / two), 1.0);
        }
    }
    c += (exp(-depth / 6.0) * 0.02286 + exp(-depth / 18.0) * 0.00707 + exp(-depth / 50.0) * -0.00449) * (far / 9.0 - behind);
    // the bends of the tone curve, then the thin outline
    c += vec3f(0.01125 * max(luma - 0.29412, 0.0));
    c += vec3f(0.01108 * max(luma - 0.41176, 0.0));
    c += vec3f(-0.05674 * max(luma - 0.54902, 0.0));
    c += vec3f(0.05714 * max(luma - 0.68627, 0.0));
    let e0 = exp(-((depth - 0.4) / 0.9) * ((depth - 0.4) / 0.9));
    c += vec3f(e0 * (0.12636 + -0.00031 * n.y + 0.10543 * n.y * n.y + -0.06006 * abs(n.x) + -0.06483 * n.x * n.x * n.y * n.y));
    let e1 = exp(-((depth - 2.2) / 1.3) * ((depth - 2.2) / 1.3));
    c += vec3f(e1 * (0.02342 + -0.00062 * n.y + -0.03167 * n.y * n.y + -0.02117 * abs(n.x) + -0.03834 * n.x * n.x * n.y * n.y));
    return clamp(c, vec3f(0.0), vec3f(1.0));
}

fn glass(p: vec2f, under: vec3f, i: u32) -> vec3f {
    let tile = G.slabs[i].style.x == 1.0;
    let s = G.slabs[i].rect;
    let half = s.zw * 0.5;
    let pc = p - (s.xy + half);
    let short = min(half.x, half.y);
    // far from the shape and its shadow: nothing to do
    let apart = abs(pc) - half;
    if (max(apart.x, apart.y) > short * 0.35) { return under; }
    var radius = short * select(G.look[4].z, G.look[4].w, tile);
    // color.z of a tile: largest corner radius in px (big cards stay modest)
    if (tile && G.slabs[i].color.z > 0.0) { radius = min(radius, G.slabs[i].color.z); }
    let d = sdBox(pc, half, radius, G.look[4].y);
    // soft drop shadow
    var out = under * (1.0 - G.look[4].x * select(1.0, 0.75, tile) * (1.0 - smoothstep(0.0, short * 0.35, max(d.x, 0.0))));
    let cover = 1.0 - smoothstep(-0.7, 0.7, d.x);
    if (cover <= 0.0) { return out; }
    if (G.apple > 0.5 && i == 0u && !tile) {
        if (G.apple > 2.5) { return mix(out, appleGlass(p, pc, half, radius, G.look[4].y > 2.05, d.x, G.apple < 3.5), cover); }
        if (G.apple > 1.5) { return mix(out, appleDockLight(p, d.x, d.yz), cover); }
        return mix(out, appleDockDark(p, d.x, d.yz), cover);
    }

    // slab's dome refraction (refractOf): sample toward the centre,
    // offset = -n * proximity^curve * refract * short half-edge
    // The bevel is a fixed width at most, so a large pane bends only at its rim
    // and shows what is behind its middle as it is.
    let bevel = min(short, 35.2 * max(G.scale, 1.0));
    let prox = 1.0 - clamp(-d.x / bevel, 0.0, 1.0);
    var c: vec3f;
    if (prox <= 0.0) {
        // inside the bevel nothing bends: what is behind, frosted, in one look
        c = backdrop(p, G.look[0].w * select(1.0, G.look[1].w, tile));
    } else {
    // refraction normal: blend to the stadium normal away from the rim (slab geoOf)
    let n = normalize(mix(d.yz, sdBox(pc, half, short, G.look[4].y).yz, smoothstep(0.0, 0.35 * short, -d.x)) + vec2f(1e-6, 0.0));
    let refr = G.look[0].x * select(1.0, G.look[1].z, tile);
    let off = -n * pow(prox, G.look[0].y) * refr * bevel;
    let disp = 0.28 * G.look[0].z * pow(prox, 1.8);
    // soften the rim so what it bends does not stand out
    let frostMix = mix(G.look[0].w * select(1.0, G.look[1].w, tile), G.look[1].x, pow(prox, G.look[1].y));
    // one tap per channel: the split is the dispersion
    c = vec3f(
        backdrop(p + off * (1.0 + disp), frostMix).r,
        backdrop(p + off, frostMix).g,
        backdrop(p + off * (1.0 - disp), frostMix).b,
    );
    }

    // the dock body is smoked glass: a little darker than what is behind,
    // in neutral grey (a coloured smoke tinted every flyout magenta)
    if (i == 0u) {
        c = mix(c * G.look[2].w, vec3f(0.125, 0.125, 0.13), G.look[3].x);
    }

    // "Default" icon style: nearly opaque dark tiles under the colour icons
    if (G.slabs[i].style.y > 0.5) {
        c = mix(c, vec3f(0.064, 0.064, 0.068), G.look[3].y);
    }

    // slight saturation and lift, then a thin edge lit from the top left
    let luma = dot(c, vec3f(0.2126, 0.7152, 0.0722));
    c = max(mix(vec3f(luma), c, G.look[2].x), vec3f(0.0));
    c = mix(c, vec3f(1.0), select(G.look[2].y, G.look[2].z, f32(i) == G.hover));
    let lit = abs(dot(d.yz, normalize(vec2f(-0.5, -1.0))));
    let edge = 1.0 - smoothstep(0.3, 1.9, -d.x);
    c = mix(c, vec3f(1.0), min(edge * (0.08 + 0.3 * pow(lit, 3.0)) * G.look[3].z, 1.0));
    c += (1.0 - smoothstep(0.0, 7.0, -d.x)) * pow(lit, 4.0) * G.look[3].w;

    return mix(out, c, cover);
}

// A rounded pill, circular ends.
fn pill(p: vec2f, rect: vec4f) -> vec3f {
    let half = rect.zw * 0.5;
    return sdBox(p - (rect.xy + half), half, min(half.x, half.y), 2.0);
}

fn coverage(d: f32) -> f32 {
    return 1.0 - smoothstep(-0.7, 0.7, d);
}

// Everything except lenses, up to slab n, as seen at p.
fn scene(p: vec2f, n: u32) -> vec3f {
    var c = textureSampleLevel(wall, samp, wallUV(p), 0.0).rgb;
    for (var i = 0u; i < n; i++) {
        let kind = G.slabs[i].style.x;
        if (kind < 2.0) {
            c = glass(p, c, i);
        } else if (kind == 4.0) {
            c = barBody(p, c, G.slabs[i], i);
        } else if (kind == 2.0) {
            let col = G.slabs[i].color;
            // style.y: a corner radius; 0 means round ends
            let rect = G.slabs[i].rect;
            let r = G.slabs[i].style.y;
            var d = pill(p, rect).x;
            if (r > 0.0) {
                d = sdBox(p - rect.xy - rect.zw * 0.5, rect.zw * 0.5, r, 2.6).x;
            }
            c = mix(c, col.rgb, col.a * coverage(d));
        }
    }
    return c;
}

// Text and icons at p. They grow and shrink with their tile.
fn label(p: vec2f) -> vec4f {
    var q = p;
    var under = false;  // inside a tile now
    var vacated = false; // in the slot of a tile that has moved away
    for (var i = 0u; i < min(u32(G.count), 96u); i++) {
        let s = G.slabs[i];
        // a lifted pill bar swells its labels and icons with it (style.z = 1 / zoom)
        if (s.style.x == 4.0 && s.style.z > 0.0) {
            let rel = p - (s.rect.xy + s.rect.zw * 0.5);
            if (all(abs(rel) <= s.rect.zw * 0.5)) {
                q = p - rel + rel * s.style.z;
            }
        }
        if (s.style.x == 1.0) {
            let rel = p - (s.rect.xy + s.rect.zw * 0.5);
            if (all(abs(rel) <= s.rect.zw * 0.5)) {
                q = p - rel + rel * s.style.z - s.color.xy;
                under = true;
            } else if (s.color.x != 0.0 && all(abs(rel + s.color.xy) <= s.rect.zw * 0.5)) {
                vacated = true;
            }
        }
    }
    // its ink is painted there, but travels with the tile
    if (vacated && !under) {
        return vec4f(0.0);
    }
    return textureSampleLevel(labels, samp, q / G.size, 0.0);
}

fn labelled(p: vec2f, c: vec3f) -> vec3f {
    let t = label(p);
    return mix(c, t.rgb, t.a);
}

// ---- The Portfolio's tab bar (Frame::pill_bar) ----
// A translation of the slab engine the Portfolio vendors
// (Portfolio public/vendor/glass/glass-engine.js, WGSL_GLASS) for one bar and
// its pill, with the values the header passes (tune.ts SITE_TUNE_DARK,
// SITE_BAR_DARK). Engine lengths are CSS px; here 1 CSS px = G.scale px.

const AA_PX: f32 = 1.5; // engine AA_PX: coverage AA half-width, CSS px

// The chosen option's colour: labels are painted at LABEL_DIM (frame.rs) and
// lit to SELECT_TINT per pixel wherever the pill covers them, so the colour
// follows the glass as it moves. Apple's tab bar (Glass/bar-pill.mov): blue
// rgb(10,139,250) under the pill, white (248) outside. Change the colour here.
const SELECT_TINT: vec3f = vec3f(10.0 / 255.0, 139.0 / 255.0, 250.0 / 255.0);
const LABEL_DIM: f32 = 0.973;

// held, the chosen ink is lighter (the recording: 49,192,253; SELECT_TINT at rest)
const HELD_TINT: vec3f = vec3f(49.0 / 255.0, 192.0 / 255.0, 253.0 / 255.0);
var<private> ink_tint: vec3f = vec3f(10.0 / 255.0, 139.0 / 255.0, 250.0 / 255.0);

fn selected(t: vec4f) -> vec4f {
    return vec4f(t.rgb * ink_tint, min(t.a / LABEL_DIM, 1.0));
}

// engine sdCorner with every radius = the short half-edge (a pill: corner 1)
fn sdStadium(pw: vec2f, half: vec2f) -> vec3f {
    let r = min(half.x, half.y);
    let q = abs(pw) - half + r;
    let sd = min(max(q.x, q.y), 0.0) + length(max(q, vec2f(0.0))) - r;
    var g: vec2f;
    if (q.x > 0.0 && q.y > 0.0) {
        g = normalize(q);
    } else if (q.x > q.y) {
        g = vec2f(1.0, 0.0);
    } else {
        g = vec2f(0.0, 1.0);
    }
    return vec3f(sd, g * select(vec2f(-1.0), vec2f(1.0), pw >= vec2f(0.0)));
}

// engine geoOf: squash and stretch along the motion (morph = amount, direction),
// SDF in warped space, gradient pulled back through the warp's Jacobian. A
// stadium's interior normal is already the stadium one, so nr = n.
// pc: CSS px from the centre. Returns (sd, n.x, n.y).
fn pillGeo(pc: vec2f, half: vec2f, morph: f32) -> vec3f {
    let amt = clamp(abs(morph), 0.0, 4.0);
    if (amt <= 1e-4) {
        return sdStadium(pc, half);
    }
    let d = vec2f(sign(morph), 0.0);
    let a = max(1.0 + amt, 0.2);
    let pu = dot(pc, d);
    let bulge = 1.0 + 0.25 * clamp(amt, 0.0, 1.0);
    let au = select(a, a * bulge, pu > 0.0);
    let ap = 1.0 / a;
    let pw = (pu / au) * d + (pc - pu * d) / ap;
    let s = sdStadium(pw, half);
    let nu = dot(s.yz, d);
    let gw = (nu / au) * d + (s.yz - nu * d) / ap;
    let gl = max(length(gw), 1e-4);
    return vec3f(s.x / gl, gw / gl);
}

// engine colorOps: saturation, white lift, border ring, specular rim.
// border = edge brightness bb; light from `angle` (deg, -90 = top), power 8.
fn pillColorOps(cIn: vec3f, sd: f32, n: vec2f, short: f32, sat: f32, lift: f32, bw: f32, bb: f32, spec: f32, angle: f32) -> vec3f {
    let l = dot(cIn, vec3f(0.2126, 0.7152, 0.0722));
    var c = max(mix(vec3f(l), cIn, sat), vec3f(0.0)) + vec3f(lift);
    let depth = -sd;
    c += vec3f((1.0 - smoothstep(bw - 0.7 / max(G.scale, 1.0), bw + 0.7 / max(G.scale, 1.0), depth)) * bb);
    let ang = radians(angle);
    let ndl = dot(n, vec2f(cos(ang), sin(ang)));
    let lobe = pow(max(ndl, 0.0), 8.0) + 0.35 * pow(max(-ndl, 0.0), 8.0);
    let sw = max(max(bw, 1.0) * 2.0, 0.12 * short) + AA_PX;
    c += vec3f(spec * lobe * (1.0 - smoothstep(0.0, sw, depth)));
    return c;
}

// The bar (SITE_BAR_DARK glass on the black page): its body colour is the
// measured one (rgb 46), rim and specular through colorOps with
// borderBrightness 0.7, specular 1 from -60 deg (BAR_DARK_PARAMS).
// Set while a pill looks at its bar: the bar's lit edge through the lens made a
// second ring inside the pill's own.
var<private> through_lens: f32 = 0.0;

// The tab bar's body, from the iOS 26 stills (Glass/calib, third run of the fit,
// 2026-12-14): what is behind, blurred very little and bent inward by the shift
// measured on Apple's bar, toned with its face colour values, the colour
// directly behind showing toward the rim. Over another shape (a window pane)
// `under` is kept, which is frosted already, and only toned.
const BAR_BLUR: f32 = 0.5;      // blur radius, pt (sigma is 0.6 of it)
const BAR_AMB: f32 = 0.295;     // the colour behind, at the rim
const BAR_AMB_W: f32 = 24.0;    // and how far in it fades, pt
const BAR_AMB_GAIN: f32 = 0.755;
// the resting pill over the bar: frost and colour
const REST_BLUR: f32 = 3.17;    // blur radius, pt
const REST_SAT: f32 = 2.12;
const REST_GAIN: f32 = 0.853;
const REST_LIFT: f32 = -0.0485;
var<private> blur_radius: f32 = 0.5;

// Apple's bar: depth from the rim -> inward shift, both pt
fn bar_bend(depth: f32) -> f32 {
    var d = array<f32, 9>(0.0, 0.333, 1.667, 3.333, 5.333, 7.667, 10.333, 13.667, 15.5);
    var m = array<f32, 9>(5.0, 8.6, 15.93, 13.27, 7.37, 3.17, 1.3, 0.2, 0.0);
    let q = clamp(depth, 0.0, 15.5);
    var i = 0;
    while (i < 7 && q >= d[i + 1]) {
        i++;
    }
    return mix(m[i], m[i + 1], (q - d[i]) / (d[i + 1] - d[i]));
}

fn covered_by_shape(p: vec2f, i: u32) -> bool {
    for (var j = 0u; j < i; j++) {
        let t = G.slabs[j];
        if ((t.style.x < 2.0 || t.style.x == 2.0) && all(p >= t.rect.xy) && all(p <= t.rect.xy + t.rect.zw)) {
            return true;
        }
    }
    return false;
}

fn blurred(p: vec2f) -> vec3f {
    let r = blur_radius * max(G.scale, 1.0);
    if (blur_radius > 1.0) {
        // a wide frost: 9 x 9, close enough together that an edge does not step
        let sigma = 0.6 * r;
        var sum = vec3f(0.0);
        var total = 0.0;
        for (var y = -4; y <= 4; y++) {
            for (var x = -4; x <= 4; x++) {
                let o = vec2f(f32(x), f32(y)) * 0.6;
                let w = exp(-0.5 * dot(o, o));
                sum += w * textureSampleLevel(wall, samp, wallUV(p + o * sigma), 0.0).rgb;
                total += w;
            }
        }
        return sum / total;
    }
    // 5 x 5, binomial: close enough together that a thin line does not ghost
    var k = array<f32, 5>(1.0, 4.0, 6.0, 4.0, 1.0);
    var c = vec3f(0.0);
    for (var y = 0; y < 5; y++) {
        for (var x = 0; x < 5; x++) {
            let at = p + vec2f(f32(x - 2), f32(y - 2)) * 0.6 * r;
            c += k[x] * k[y] * textureSampleLevel(wall, samp, wallUV(at), 0.0).rgb;
        }
    }
    return c / 256.0;
}

// Apple's face colour: saturation 1.3, then black .125, middle .525, white .725
fn toned(c: vec3f, boost: f32) -> vec3f {
    let y = dot(c, vec3f(0.2126, 0.7152, 0.0722));
    let k = clamp(mix(vec3f(y), c, 1.3), vec3f(0.0), vec3f(1.0));
    let low = mix(vec3f(0.125), vec3f(0.525), k * 2.0);
    let high = mix(vec3f(0.525), vec3f(0.725), k * 2.0 - 1.0);
    return select(high, low, k < vec3f(0.5)) + vec3f(boost);
}

fn barFrost(p: vec2f, under: vec3f, s: Slab, i: u32, sd: f32, n: vec2f) -> vec3f {
    let sc = max(G.scale, 1.0);
    var behind = under;
    var near = under;
    if (!covered_by_shape(p, i)) {
        behind = blurred(p - n * bar_bend(-sd) * sc);
        near = blurred(p);
    }
    // s.color.r carries the held bar's light: 29/255 at rest
    let c = toned(behind, s.color.r - 29.0 / 255.0);
    let amb = BAR_AMB * exp(-max(-sd, 0.0) / BAR_AMB_W);
    return clamp(mix(c, near * BAR_AMB_GAIN, amb), vec3f(0.0), vec3f(1.0));
}

fn barBody(p: vec2f, under: vec3f, s: Slab, i: u32) -> vec3f {
    let sc = max(G.scale, 1.0);
    let half = s.rect.zw * 0.5 / sc;
    let g = sdStadium((p - s.rect.xy) / sc - half, half);
    let cover = 1.0 - smoothstep(-0.7, 0.7, g.x * sc);
    if (cover <= 0.0) { return under; }
    let short = min(half.x, half.y);
    let bw = max(AA_PX * 0.6, 0.0);
    var body = s.color.rgb;
    if (s.style.y > 0.5) {
        body = barFrost(p, under, s, i, g.x, g.yz);
    }
    let c = pillColorOps(body, g.x, g.yz, short, 1.0, 0.0, bw, BAR_RIM * (1.0 - through_lens), BAR_SPEC * (1.0 - through_lens), -60.0);
    return mix(under, c, cover * s.color.a);
}

// What the tab component paints into the bar's content canvas (tabContent
// paint): the bar's rim stroke (bar text colour at T.rim 0.12, T.rimWidth 0.5
// px, inset by half the width) and the labels; T.overhang 0, so no page band.
// Premultiplied, at q in window px.
// `z`: from q to where the labels are read (the held lens magnifies them).
fn pillContent(q: vec2f, bar: vec4f, z: vec2f) -> vec4f {
    let sc = max(G.scale, 1.0);
    let half = bar.zw * 0.5 / sc;
    let sb = sdStadium((q - bar.xy) / sc - half, half).x;
    let lw = 0.5;
    let rim = CONTENT_RIM * clamp(lw * sc + 0.5 - abs(sb + 0.5 * lw) * sc, 0.0, 1.0);
    let t = selected(label(q + z));
    let lab = vec4f(t.rgb * t.a, t.a);
    return lab + vec4f(vec3f(0.988), 1.0) * rim * (1.0 - lab.a);
}

// engine cntAA: three taps along the normal where the map compresses
fn pillContentAA(q: vec2f, bar: vec4f, st: vec2f, aa: bool, z: vec2f) -> vec4f {
    if (!aa) { return pillContent(q, bar, z); }
    return (pillContent(q - st, bar, z) + pillContent(q, bar, z) * 2.0 + pillContent(q + st, bar, z)) * 0.25;
}

struct PillOut {
    under: vec3f, // what is around the pill, with its drop shadow
    c: vec3f,     // the pill
    cover: f32,
}

// Held lens, tuned to Apple's controls (Glass/ScreenRecording_12-14-2026
// 01-29-38_1.mov, fitted in device px at 3x; lengths here in pt = logical px).
// Same refined Portfolio port as before; these replace or add parameters.
// DIRECTION: at the rim the sample moves INWARD (toward the centre), as the
// Portfolio's refractOf / lensPoint; the interior is seen slightly shrunk
// (barShrink), here by a fixed length per axis instead of 10%.
const LENS_BAND: f32 = 12.305;   // rim band width, pt (Apple: one size for every knob)
const LENS_BEND: f32 = 0.788;   // inward shift at the rim = BEND x BAND (about 9.7 pt)
const LENS_FALL: f32 = 4.848;    // falloff power over the band (slope > 1 at the rim: a fold, as recorded)
const LENS_SHR_X: f32 = 5.158;   // interior shrink, pt added to the half width
const LENS_SHR_Y: f32 = 5.603;   // and to the half height
const LENS_OVAL: f32 = 0.465;   // normal blended toward an ellipse's (gradientOvalization)
const LENS_TWIST: f32 = 4.489;   // pill: R/B split along the rim's tangent, pt
const LENS_TWIST_BAND: f32 = 11.69; // over this depth from the rim, pt
const KNOB_GAIN: f32 = 0.832;   // knob interior: backdrop x gain + lift
const KNOB_LIFT: f32 = 0.09;
const SLIDER_SHR_X: f32 = 0.184; // the slider knob (color.z = 2) magnifies a little across
const SLIDER_SHR_Y: f32 = 0.0;
const PILL_SHR_X: f32 = 2.543;   // the pill's own interior shrink, pt (the knobs use LENS_SHR_*)
const PILL_SHR_Y: f32 = 4.637;
const PILL_OVAL: f32 = 0.0; // the pill's own normal blend (long shapes hook less)
const CONTENT_RIM: f32 = 0.0;   // the bar's rim stroke in the lensed ink (the Portfolio's .12)
const BAR_RIM: f32 = 0.134;       // bar: brightness of its edge ring
const BAR_SPEC: f32 = 0.141;       // and of its lit edge
const PILL_BAND: f32 = 6.513;   // the pill's own rim band, bend and falloff (the knobs use LENS_*)
const PILL_BEND: f32 = 0.955;
const PILL_FALL: f32 = 1.0;
const PILL_SOFT: f32 = 0.525;      // blur across the bent bar edge (the dark arcs' inner edge), pt
const PILL_DISP: f32 = 0.0;      // x the port's colour split of the lensed ink
const PILL_ZOOM_FADE: f32 = 30.0; // the zoom's run-out at the pill's ends, pt
const PILL_REACH: f32 = 0.0;     // pt further out than barShrink that the ends read the ink
const PILL_IRIS: f32 = 0.0;      // rainbow just inside the pill's rim, strongest at its corners
const PILL_ZOOM: f32 = 1.0;     // bar-pill.mov: held label 1.25x, icon 1.23x, with the bar's 1.07x outside
const PILL_GAIN: f32 = 0.987;     // bar-pill.mov: held lens 50 over the held bar 41
const PILL_LIFT: f32 = 0.074;
const LENS_INNER: f32 = 0.231;   // inner shade toward the rim (the recording's darker rim band)
const LENS_INNER_W: f32 = 9.026; // its width, pt
const LENS_INNER_DIR: f32 = 0.667; // 0 even all round .. 1 only on the lower left (light from the upper right)
const KNOB_RIM: f32 = 0.597;     // knob: x the port's border ring brightness
const KNOB_SPEC: f32 = 0.716;    // knob: x the port's specular
const PILL_RIM: f32 = 0.570;       // pill: x the port's border ring (bar-pill.mov: a thin rim ~+50 over the inside)
const PILL_SPEC: f32 = 0.259;      // pill: x the port's specular (a faint glow ~+15 under the rim)

// The pill: engine fs_glass + glassColor for the tabs indicator (material
// "clear", indicator params curve 5) nested in the bar, with its content lens.
// style.z = deform (signed by the motion's direction), style.w = the liquid
// amount `a` (REST 0 .. ACTIVE 1), color = the bar's rect.
// style.y: 0 = a knob (toggle, slider); else the bar's pill (its labels lensed),
// and for the tab bar the number of tabs.
fn pillLens(p: vec2f, s: Slab, n: u32, cIn: vec3f) -> PillOut {
    let sc = max(G.scale, 1.0);
    let isPill = s.style.y > 0.5;
    let ctr = s.rect.xy + 0.5 * s.rect.zw;
    let pc = (p - ctr) / sc;
    let half = s.rect.zw * 0.5 / sc;
    let short = min(half.x, half.y);
    let g = pillGeo(pc, half, s.style.z);
    let sd = g.x;
    let nr = normalize(mix(g.yz, normalize(pc / (half * half) + vec2f(1e-6, 0.0)), select(LENS_OVAL, PILL_OVAL, isPill)));
    // makeLiquid lerpParams(REST, ACTIVE, a): REST = LIQUID_REST + tabs rest
    // {tint .16, frost 6, contentMix 0, specular .55, specularAngle -45},
    // ACTIVE = activeOf() with SITE_TUNE_DARK
    let a = clamp(s.style.w, 0.0, 1.0);
    let k = a;                              // contentMix 0 -> 1
    let refract = mix(0.9, 1.4, a);         // LIQUID_REST .9 -> T.refract
    let disp = mix(0.3, 0.36, a);           // .3 -> T.dispersion (as the source and bar-pill.mov)
    let lift = mix(0.16, select(0.0, -0.089, isPill), a);          // tint .16 -> T.tint
    let sat = mix(1.3, select(1.1, 1.463, isPill), a);           // saturation
    let border = mix(0.45, select(0.6, 0.289, isPill), a);        // border
    let spec = mix(0.55, select(0.35, 0.533, isPill), a);        // specular
    let angle = mix(-45.0, select(-90.0, -90.5, isPill), a);       // specularAngle
    let shDark = mix(0.0, select(0.18, 0.036, isPill), a);       // shadow.dark
    let shSpread = mix(0.45, select(0.3, 1.0, isPill), a);      // shadow.spread
    let shThick = mix(3.5, select(3.0, 0.5, isPill), a);        // shadow.thick

    // fs_glass: drop shadow outside, coverage
    let dn = max(sd, 0.0) / short;
    let sh = pow(1.0 - smoothstep(0.0, max(shSpread, 1e-4), dn), clamp(shThick, 0.1, 20.0)) * shDark;
    let under = cIn * (1.0 - sh);
    let cover = 1.0 - smoothstep(-0.7, 0.7, sd * sc);
    if (cover <= 0.001) {
        return PillOut(under, under, 0.0);
    }

    // refractOf (curve 5): the backdrop offset
    let prox = 1.0 - clamp(-sd / short, 0.0, 1.0);
    let off = -nr * pow(prox, 5.0) * refract * short;

    // lensPoint / content block (L2 = band .45, bend .305, falloff 4.5, zoom 0;
    // L4 = barShrink .1, counterZoom 0, lensModel 0)
    // band, bend and falloff fitted to the recording (was .45 x short, .305, 4.5),
    // barShrink a fixed length per axis (was 1 + .1 k)
    let bw = max(min(select(LENS_BAND, PILL_BAND, isPill), short), 1.0);
    let tr = 1.0 - clamp(-sd / bw, 0.0, 1.0);
    let A = select(LENS_BEND, PILL_BEND, isPill) * k;
    let fall = select(LENS_FALL, PILL_FALL, isPill);
    let trn = pow(tr, fall);
    let dtr = fall * pow(tr, fall - 1.0);
    let S = -A * bw * trn;
    var e = select(vec2f(LENS_SHR_X, LENS_SHR_Y), vec2f(PILL_SHR_X, PILL_SHR_Y), isPill);
    if (!isPill && s.color.z == 2.0) { e = vec2f(SLIDER_SHR_X, SLIDER_SHR_Y); }
    let shr = 1.0 + e / half * k;
    let base = pc * shr;
    let kA = min(1.0, k * 10.0);

    // the parent (the bar) seen through the same lens (lensPoint, "edge fix"):
    // its body, bent exactly like its painted content. INWARD at the rim.
    let lp = base - nr * A * bw * trn;
    let q = ctr + mix(pc + off, lp, kA) * sc;
    // the tab bar's ink at rest is the recording's (23,156,252)
    ink_tint = mix(select(SELECT_TINT, vec3f(23.0, 156.0, 252.0) / 255.0, s.style.y > 1.5), HELD_TINT, a);
    through_lens = select(0.0, k, isPill);
    var c = scene(q, n);
    // the bar's bent edge is soft in the recording: four taps across it
    let soft = nr * PILL_SOFT * k * sc;
    let soften = isPill && PILL_SOFT * k * tr > 0.01;
    if (soften) {
        c = 0.25 * (scene(q - soft, n) + scene(q - 0.33 * soft, n) + scene(q + 0.33 * soft, n) + scene(q + soft, n));
    }
    if (isPill) {
        // the pill's colour split runs along the rim (blue one way, red the
        // other), not across it; the knobs show none
        let tw = vec2f(-nr.y, nr.x) * LENS_TWIST * k * (1.0 - smoothstep(0.75 * LENS_TWIST_BAND, LENS_TWIST_BAND, -sd)) * sc;
        if (dot(tw, tw) > 0.01) {
            // two taps a side: the recorded fringes are soft
            var split = vec2f(0.0);
            for (var t = 0; t < 7; t++) {
                let d = (0.2 + 0.22 * f32(t)) * tw;
                split += vec2f(scene(q - d, n).r, scene(q + d, n).b) / 7.0;
            }
            // green a little too, so the steps read as a ramp, not three blocks
            let mid = 0.5 * (scene(q - 0.3 * tw, n).g + scene(q + 0.3 * tw, n).g);
            // the recording's ramps are paler than a bare split
            c = mix(c, vec3f(split.x, mid, split.y), 0.482);
        }
    }
    through_lens = 0.0;
    // the recording's interior: a little darker, a little lifted (labels are not)
    c = c * mix(1.0, select(KNOB_GAIN, PILL_GAIN, isPill), a) + vec3f(select(KNOB_LIFT, PILL_LIFT, isPill) * a);

    // content: fringeSoft .6 spreads, widens and softens the split
    if (kA > 0.0 && isPill) {
        let fsft = 0.6;
        let dsp = 0.28 * disp * PILL_DISP * mix(tr, sqrt(tr), fsft) * (1.0 + 1.5 * fsft);
        let fp = abs(1.0 - A * dtr);
        let st = nr * clamp(fp, 0.0, 24.0) / 3.0 * sc;
        let aa = fp > 1.5;
        let bar = s.color;
        let at = ctr + (base + nr * S) * sc;
        // labels and icons under the held lens are magnified about its centre
        // Across, the magnifying dies out toward the ends and turns into the port's
        // shrink (and PILL_REACH pt more), so the ink beyond the pill is squeezed
        // into its rim: the next icon's slab and label's streaks
        let zk = mix(1.0, PILL_ZOOM, k);
        let ends = smoothstep(0.0, max(PILL_ZOOM_FADE, 1e-3), half.x - abs(pc.x));
        // the tab bar magnifies each item about its own tab's centre, so ink does
        // not slide while the pill moves (style.y = its number of tabs; 1: none)
        var ax = 0.0;
        if (s.style.y > 1.5) {
            let pitch = bar.z / (s.style.y + 0.07);
            let tab = clamp(floor((p.x - bar.x - 0.5 * bar.z) / pitch + 0.5 * s.style.y), 0.0, s.style.y - 1.0);
            ax = (bar.x + 0.5 * bar.z + (tab + 0.5 - 0.5 * s.style.y) * pitch - ctr.x) / sc;
        }
        var sx = pc.x / zk; // text options: magnified evenly
        if (s.style.y > 1.5) {
            sx = mix(pc.x * shr.x + PILL_REACH * k * pc.x / half.x, ax + (pc.x - ax) / zk, ends);
        }
        let z = (vec2f(sx, pc.y / zk) - pc * shr) * sc;
        var tG = pillContentAA(at, bar, st, aa, z) * kA;
        var tR = tG;
        var tB = tG;
        if (dsp * abs(S) > 0.05) {
            tR = pillContentAA(ctr + (base + nr * S * (1.0 + dsp)) * sc, bar, st, aa, z) * kA;
            tB = pillContentAA(ctr + (base + nr * S * (1.0 - dsp)) * sc, bar, st, aa, z) * kA;
            let tM1 = pillContentAA(ctr + (base + nr * S * (1.0 + 0.5 * dsp)) * sc, bar, st, aa, z) * kA;
            let tM2 = pillContentAA(ctr + (base + nr * S * (1.0 - 0.5 * dsp)) * sc, bar, st, aa, z) * kA;
            let av = (tR + tM1 + tG + tM2 + tB) * 0.2;
            let fw = 0.75 * fsft;
            tR = mix(tR, av, fw);
            tB = mix(tB, av, fw);
            tG = mix(tG, av, fw);
        }
        c = vec3f(c.r * (1.0 - tR.a) + tR.r, c.g * (1.0 - tG.a) + tG.g, c.b * (1.0 - tB.a) + tB.b);
        // lens rim: outline .22 over .75 px, fringe .25 over .6 px
        let dpx = -sd;
        let ow = 0.75;
        let fr = 0.6 * (1.0 + 2.0 * fsft);
        let dark = 1.0 - smoothstep(0.2 * ow, ow, dpx);
        let e0 = ow + 0.1;
        let eR = 1.0 - smoothstep(e0, e0 + fr, dpx);
        let eG = 1.0 - smoothstep(e0 + 0.5 * fr, e0 + 1.5 * fr, dpx);
        let eB = 1.0 - smoothstep(e0 + fr, e0 + 2.0 * fr, dpx);
        let fringe = vec3f(eR - eG, eG - 0.5 * (eR + eB), eB - eG) * 0.12 * (1.0 - 0.5 * fsft);
        c = mix(c, c * 0.45, dark * kA * 0.22 * (1.0 - 0.6 * dot(c, vec3f(0.2126, 0.7152, 0.0722)))) + fringe * kA;
    }
    // colorOps of the pill (border: legacy band width and brightness)
    let rw = max(border * border * 0.04 * short, AA_PX * 0.6);
    let away = 0.5 + 0.5 * dot(nr, vec2f(-0.8, 0.6));
    c *= 1.0 - select(LENS_INNER, 0.0, isPill) * a * pow(1.0 - clamp(-sd / LENS_INNER_W, 0.0, 1.0), 2.0) * mix(1.0, away * 2.0, LENS_INNER_DIR);
    let rimK = select(KNOB_RIM, PILL_RIM, isPill);
    let specK = select(KNOB_SPEC, PILL_SPEC, isPill);
    var res = pillColorOps(c, sd, nr, short, sat, lift, rw, (0.10 + border * 0.22) * rimK, spec * specK, angle);
    if (!isPill) {
        // a knob: what is drawn on top of it is not bent
        return PillOut(under, labelled(p, res), cover);
    }
    // warm outside, then green, then blue
    let d3 = (vec3f(-sd) - vec3f(1.3, 2.4, 3.6)) / 1.3;
    let corner = 0.03 + 0.97 * clamp(2.2 * abs(nr.x * nr.y), 0.0, 1.0);
    res += exp(-d3 * d3) * vec3f(0.45, 0.9, 1.0) * PILL_IRIS * corner * a;
    // restDim .78 (the port's .88 left the resting pill blacker than the recording's): darker body at rest, fading out with the lens
    if (s.style.y > 1.5) {
        // Apple's resting pill: the bar beneath frosted, its colours kept
        if (kA < 1.0) {
            blur_radius = REST_BLUR;
            let f = scene(p, n);
            blur_radius = BAR_BLUR;
            let y = dot(f, vec3f(0.2126, 0.7152, 0.0722));
            let frost = mix(vec3f(y), f, REST_SAT) * REST_GAIN + vec3f(REST_LIFT);
            res = mix(res, clamp(frost, vec3f(0.0), vec3f(1.0)), 1.0 - kA);
        }
    } else {
        res *= 1.0 - 0.78 * (1.0 - kA);
    }
    // the DOM labels lie above the glass, cross-faded to 1 - kA inside the pill
    let t = selected(label(p));
    res = mix(res, t.rgb, t.a * (1.0 - kA));
    return PillOut(under, res, cover);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let p = pos.xy;
    let n = min(u32(G.count), 96u);
    var c = scene(p, n);
    var covered = 0.0; // how much of p already has its labels, through a lens
    var out_labels = vec3f(0.0);
    for (var i = 0u; i < n; i++) {
        let s = G.slabs[i];
        if (s.style.x != 3.0) { continue; }
        // the tab bar's pill is drawn at rest too; a knob only while lifted
        if (s.style.y < 0.5 && s.style.w <= 0.001) { continue; }
        let r = pillLens(p, s, n, c);
        c = r.under;
        // only where it covers: another lens may already have drawn here
        if (r.cover > 0.0) {
            out_labels = r.c;
            covered = r.cover;
        }
    }
    return vec4f(mix(labelled(p, c), out_labels, covered), 1.0);
}
