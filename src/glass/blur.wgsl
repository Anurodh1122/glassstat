// The frosted backdrop, made on the GPU: a quarter-size copy, then a
// separable Gaussian.

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}

// Average of the 4x4 source texels behind a quarter-size pixel.
@fragment
fn down(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(src));
    let uv = pos.xy * 4.0 / size;
    let d = 1.0 / size;
    return 0.25 * (textureSampleLevel(src, samp, uv + d, 0.0) + textureSampleLevel(src, samp, uv - d, 0.0)
        + textureSampleLevel(src, samp, uv + vec2f(d.x, -d.y), 0.0)
        + textureSampleLevel(src, samp, uv + vec2f(-d.x, d.y), 0.0));
}

fn gauss(pos: vec2f, step: vec2f) -> vec4f {
    let size = vec2f(textureDimensions(src));
    var sum = vec4f(0.0);
    var total = 0.0;
    for (var i = -10; i <= 10; i++) {
        let w = exp(-f32(i * i) / 50.0); // sigma 5
        sum += w * textureSampleLevel(src, samp, (pos + step * f32(i)) / size, 0.0);
        total += w;
    }
    return sum / total;
}

@fragment
fn across(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return gauss(pos.xy, vec2f(1.0, 0.0));
}

@fragment
fn along(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return gauss(pos.xy, vec2f(0.0, 1.0));
}
