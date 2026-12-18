//! The glass and blur shaders for the Direct3D 11 renderer. They are not
//! written by hand: naga (the WGSL compiler wgpu itself uses) translates
//! `glass.wgsl` and `blur.wgsl` to HLSL, and `for_d3d11` makes the changes
//! Direct3D 11's compiler (fxc) needs, none of which changes a result:
//! - naga's Direct3D 12 sampler heap becomes plain sampler registers;
//! - the wall texture's size is read once per pixel instead of inside
//!   `wallUV` (fxc refuses a size query inside a loop it cannot unroll);
//! - loops are marked `[loop]`, so fxc does not try to unroll them.
//! The HLSL and the compiled bytecode (`shaders/*.cso`, so no compiler is
//! needed at run time) are checked in; `hlsl_and_bytecode_are_current` fails
//! when a WGSL file changed and they were not made again
//! (`GLASSSTAT_BLESS=1 cargo test --release hlsl`).

#[cfg(test)]
pub const GLASS: &str = include_str!("glass.hlsl");
#[cfg(test)]
pub const BLUR: &str = include_str!("blur.hlsl");

/// Sets a flag where two textures of one size differ (see `live::Compare`).
#[cfg(test)]
pub const COMPARE: &str = "Texture2D<float4> a : register(t0);
Texture2D<float4> b : register(t1);
RWBuffer<uint> flag : register(u0);
[numthreads(16, 16, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint w, h;
    a.GetDimensions(w, h);
    if (id.x >= w || id.y >= h) return;
    if (any(a.Load(int3(id.xy, 0)) != b.Load(int3(id.xy, 0)))) flag[0] = 1;
}
";

/// (file, source, entry point, target): every shader the renderer uses.
#[cfg(test)]
pub const SHADERS: [(&str, &str, &str, &str); 7] = [
    ("glass_vs", GLASS, "vs", "vs_5_0"),
    ("glass_fs", GLASS, "fs", "ps_5_0"),
    ("blur_vs", BLUR, "vs", "vs_5_0"),
    ("blur_down", BLUR, "down", "ps_5_0"),
    ("blur_across", BLUR, "across", "ps_5_0"),
    ("blur_along", BLUR, "along", "ps_5_0"),
    ("compare", COMPARE, "main", "cs_5_0"),
];

pub const GLASS_VS: &[u8] = include_bytes!("shaders/glass_vs.cso");
pub const GLASS_FS: &[u8] = include_bytes!("shaders/glass_fs.cso");
pub const BLUR_DOWN: &[u8] = include_bytes!("shaders/blur_down.cso");
pub const BLUR_ACROSS: &[u8] = include_bytes!("shaders/blur_across.cso");
pub const BLUR_ALONG: &[u8] = include_bytes!("shaders/blur_along.cso");
pub const COMPARE_CS: &[u8] = include_bytes!("shaders/compare.cso");

/// See the module comment. None if naga's text is not as expected.
#[cfg(test)]
pub fn for_d3d11(hlsl: &str) -> Option<String> {
    let mut out = String::with_capacity(hlsl.len());
    let mut found = 0;
    let mut in_fs = false;
    for line in hlsl.lines() {
        let t = line.trim();
        if t.starts_with("SamplerState nagaSamplerHeap")
            || t.starts_with("SamplerComparisonState nagaComparisonSamplerHeap")
            || t.starts_with("StructuredBuffer<uint> nagaGroup0SamplerIndexArray")
        {
            found += 1;
            continue;
        }
        // static const SamplerState samp = nagaSamplerHeap[nagaGroup0SamplerIndexArray[4]];
        if let Some(rest) = t.strip_prefix("static const SamplerState ") {
            let (name, index) = rest.split_once(" = nagaSamplerHeap[nagaGroup0SamplerIndexArray[")?;
            let index: u32 = index.strip_suffix("]];")?.parse().ok()?;
            out.push_str(&format!("SamplerState {name} : register(s{index});\n"));
            found += 1;
            continue;
        }
        if t.contains("nagaSamplerHeap") || t.contains("SamplerIndexArray") {
            return None;
        }
        let mut line = line.to_string();
        if t == "while(true) {" {
            line = line.replace("while(true)", "[loop] while(true)");
        }
        line = line.replace("NagaDimensions2D(wall)", "naga_wall_size");
        out.push_str(&line);
        out.push('\n');
        if t.starts_with("Texture2D<float4> wall : ") {
            out.push_str("static uint2 naga_wall_size;\n");
        }
        if t.starts_with("float4 fs(") {
            in_fs = true;
        } else if in_fs && t == "{" {
            out.push_str("    naga_wall_size = NagaDimensions2D(wall);\n");
            in_fs = false;
        }
    }
    (found == 4).then_some(out)
}

#[cfg(test)]
pub fn translate(wgsl: &str) -> String {
    use naga::back::hlsl;
    let module = naga::front::wgsl::parse_str(wgsl).expect("WGSL parses");
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
        .validate(&module)
        .expect("WGSL validates");
    // wgpu's own options for its Direct3D backend, but shader model 5.0
    // (Direct3D 11) and no loop bounding (every loop here ends by its own
    // condition; naga's bound only guards against a compiler assuming an
    // endless loop away)
    let options = hlsl::Options { shader_model: hlsl::ShaderModel::V5_0, force_loop_bounding: false, ..Default::default() };
    let mut text = String::new();
    let pipeline = hlsl::PipelineOptions::default();
    hlsl::Writer::new(&mut text, &options, &pipeline).write(&module, &info, None).expect("HLSL written");
    for_d3d11(&text).expect("naga's sampler heap as expected")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hlsl_and_bytecode_are_current() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/glass");
        let bless = std::env::var_os("GLASSSTAT_BLESS").is_some();
        for (wgsl, hlsl, now) in [("glass.wgsl", "glass.hlsl", GLASS), ("blur.wgsl", "blur.hlsl", BLUR)] {
            let made = translate(&std::fs::read_to_string(dir.join(wgsl)).unwrap());
            if bless {
                std::fs::write(dir.join(hlsl), &made).unwrap();
            } else {
                assert!(made == now.replace("\r\n", "\n"), "{hlsl} is out of date: GLASSSTAT_BLESS=1 cargo test --release hlsl");
            }
        }
        if bless {
            // the bytecode of the HLSL just written: run the test again after
            return;
        }
        // fxc takes minutes over the glass shader: run it only where the source,
        // the settings or the checked-in file differ from what was last built
        let cso = std::env::var_os("GLASSSTAT_BLESS_CSO").is_some();
        let always = cso || std::env::var_os("GLASSSTAT_FXC").is_some();
        let list = dir.join("shaders/fingerprints.txt");
        let known = std::fs::read_to_string(&list).unwrap_or_default().replace("\r\n", "\n");
        let mut now = String::new();
        std::fs::create_dir_all(dir.join("shaders")).unwrap();
        for (file, source, entry, target) in SHADERS {
            let source = source.replace("\r\n", "\n");
            let path = dir.join(format!("shaders/{file}.cso"));
            let built = std::fs::read(&path).unwrap_or_default();
            let line = fingerprint(file, &source, entry, target, &built);
            if always || !known.lines().any(|l| l == line) {
                let code = super::super::d3d::compile(&source, entry, target).expect(file);
                if cso {
                    std::fs::write(&path, &code).unwrap();
                } else {
                    assert!(built == code, "{file}.cso is out of date: GLASSSTAT_BLESS_CSO=1 cargo test --release hlsl");
                    assert!(known.lines().any(|l| l == line), "shaders/fingerprints.txt is out of date: GLASSSTAT_BLESS_CSO=1 cargo test --release hlsl");
                }
                now += &(fingerprint(file, &source, entry, target, &code) + "\n");
            }
        }
        if cso {
            std::fs::write(&list, now).unwrap();
        }
    }

    /// FNV-1a: stable between builds, which std's hasher does not promise.
    fn fnv(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
    }

    fn fingerprint(file: &str, source: &str, entry: &str, target: &str, built: &[u8]) -> String {
        let (a, b) = super::super::d3d::FLAGS;
        let asked = format!("{entry} {target} {a} {b}\n{source}");
        format!("{file} {:016x} {:016x}", fnv(asked.as_bytes()), fnv(built))
    }

    #[test]
    fn a_change_of_source_or_bytecode_changes_the_fingerprint() {
        let of = |source, built| fingerprint("a", source, "fs", "ps_5_0", built);
        assert_eq!(of("x", b"1"), of("x", b"1"));
        assert!(of("x", b"1") != of("y", b"1") && of("x", b"1") != of("x", b"2"));
        assert_eq!(fnv(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn the_sampler_heap_becomes_plain_registers() {
        let naga = "SamplerState nagaSamplerHeap[2048]: register(s0, space0);\n\
            SamplerComparisonState nagaComparisonSamplerHeap[2048]: register(s0, space1);\n\
            StructuredBuffer<uint> nagaGroup0SamplerIndexArray : register(t0, space255);\n\
            static const SamplerState samp = nagaSamplerHeap[nagaGroup0SamplerIndexArray[4]];\n\
            float4 f() { return 0; }\n";
        assert_eq!(for_d3d11(naga).unwrap(), "SamplerState samp : register(s4);\nfloat4 f() { return 0; }\n");
        // anything else that uses the heap is not understood
        assert_eq!(for_d3d11("x = nagaSamplerHeap[3];\n"), None);
    }

    #[test]
    fn the_wall_size_is_read_once_per_pixel() {
        let naga = "SamplerState nagaSamplerHeap[2048]: register(s0, space0);\n\
            SamplerComparisonState nagaComparisonSamplerHeap[2048]: register(s0, space1);\n\
            StructuredBuffer<uint> nagaGroup0SamplerIndexArray : register(t0, space255);\n\
            static const SamplerState samp = nagaSamplerHeap[nagaGroup0SamplerIndexArray[4]];\n\
            Texture2D<float4> wall : register(t1);\n\
            float2 u() { float2 tex = float2(NagaDimensions2D(wall));\n    while(true) {\n break; }\n return tex; }\n\
            float4 fs(FragmentInput_fs i) : SV_Target0\n{\n    return 0;\n}\n";
        let out = for_d3d11(naga).unwrap();
        assert!(out.contains("Texture2D<float4> wall : register(t1);\nstatic uint2 naga_wall_size;\n"));
        assert!(out.contains("float2(naga_wall_size)"));
        assert!(out.contains("[loop] while(true)"));
        assert!(out.contains("{\n    naga_wall_size = NagaDimensions2D(wall);\n    return 0;"));
    }
}
