//! Pure-Rust WGSL shader assembly for the `wgpu` viewport backend.
//!
//! Uses only fragment-stage render-to-texture passes, uniform buffers, and
//! `textureLoad` so the shaders run identically on Vulkan and downlevel
//! OpenGL 3.3 / GLES 3.0 (`downlevel_webgl2_defaults()`, zero storage buffers).

pub const VERTEX_ENTRY: &str = "vs_main";
pub const COMPOSITE_ENTRY: &str = "fs_composite";
pub const COMPOSITE_CLIP_BASE_ENTRY: &str = "fs_composite_clip_base";
pub const BLIT_ENTRY: &str = "fs_blit";

/// Byte size of the std140-aligned `CompositeParams` uniform block (`13 * 16`).
pub const COMPOSITE_PARAMS_BYTES: u64 = 208;

fn blend_switch_wgsl() -> String {
    let arms = [
        "0u: { return cs; }",
        "1u: { return cb * cs; }",
        "2u: { return cb + cs - cb * cs; }",
        "3u: { return hard_light(cs, cb); }",
        "4u: { return min(cb, cs); }",
        "5u: { return max(cb, cs); }",
        "6u: { return color_dodge(cb, cs); }",
        "7u: { return color_burn(cb, cs); }",
        "8u: { return soft_light(cb, cs); }",
        "9u: { return hard_light(cb, cs); }",
        "10u: { return abs(cb - cs); }",
        "11u: { return cb + cs - 2.0 * cb * cs; }",
    ];
    let mut text = String::from(
        "fn blend_channel(mode: u32, cb: f32, cs: f32) -> f32 {\n    switch (mode) {\n",
    );
    for arm in arms {
        text.push_str("        case ");
        text.push_str(arm);
        text.push('\n');
    }
    text.push_str("        default: { return cs; }\n    }\n}\n");
    text
}

/// Fullscreen triangle vertex + composite fragment WGSL matching `composite_hlsl()`.
pub fn composite_wgsl() -> String {
    let mut text = String::from(
        r#"
struct CompositeParams {
    viewport: vec4<f32>,
    page: vec4<f32>,
    layer_size: vec4<f32>,
    transform: vec4<f32>,
    rotation: vec4<f32>,
    adjust: vec4<f32>,
    misc: vec4<u32>,
    crop: vec4<f32>,
    crop_pivot: vec4<f32>,
    mask_size: vec4<f32>,
    mask_transform: vec4<f32>,
    mask_rotation: vec4<f32>,
    mask_misc: vec4<u32>,
};

struct EvalResult {
    color: vec4<f32>,
    base_alpha: f32,
};

struct ClipBaseOut {
    @location(0) color: vec4<f32>,
    @location(1) base_alpha: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: CompositeParams;
@group(0) @binding(1) var tiles: texture_2d_array<f32>;
@group(0) @binding(2) var indirection: texture_2d_array<u32>;
@group(0) @binding(3) var destination: texture_2d<f32>;
@group(0) @binding(4) var mask_tiles: texture_2d_array<f32>;
@group(0) @binding(5) var mask_indirection: texture_2d_array<u32>;
@group(0) @binding(6) var clip_base_alpha: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vertex_id: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((vertex_id << 1u) & 2u), f32(vertex_id & 2u));
    return vec4<f32>(corner * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

fn div255(value: u32) -> u32 {
    return (value + 127u) / 255u;
}

fn adjust_pixel(color: vec4<f32>) -> vec4<f32> {
    if (params.adjust.x == 0.0 && params.adjust.y == 0.0 && params.adjust.z == 0.0) {
        return color;
    }
    let brightness = clamp(params.adjust.x, -100.0, 100.0);
    let contrast = clamp(params.adjust.y, -100.0, 100.0);
    let saturation = clamp(params.adjust.z, -100.0, 100.0);
    let contrast_factor = (259.0 * (contrast + 255.0)) / (255.0 * (259.0 - contrast));
    var rgb = contrast_factor * (color.rgb - vec3<f32>(0.5)) + vec3<f32>(0.5);
    let t = brightness / 100.0;
    if (t >= 0.0) {
        rgb = rgb + (vec3<f32>(1.0) - rgb) * (t * 0.5);
    } else {
        rgb = rgb - rgb * (-t * 0.5);
    }
    let lum = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    rgb = vec3<f32>(lum) + (rgb - vec3<f32>(lum)) * (1.0 + saturation / 100.0);
    let quantized = round(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0) / 255.0;
    return vec4<f32>(quantized, color.a);
}

fn document_to_layer(document: vec2<f32>) -> vec2<f32> {
    var signed_scale = params.transform.zw;
    if (params.rotation.z > 0.5) {
        signed_scale.x = -signed_scale.x;
    }
    if (params.rotation.w > 0.5) {
        signed_scale.y = -signed_scale.y;
    }
    let centre = params.transform.xy + params.layer_size.xy * abs(params.transform.zw) * 0.5;
    let relative = document - centre;
    let local = vec2<f32>(
        relative.x * params.rotation.x + relative.y * params.rotation.y,
        -relative.x * params.rotation.y + relative.y * params.rotation.x,
    );
    return local / signed_scale + params.layer_size.xy * 0.5;
}

fn texture_to_document(pixel: vec2<f32>) -> vec2<f32> {
    var document = (pixel - params.page.xy) * params.viewport.zw / params.page.zw;
    if (params.crop_pivot.z > 0.5) {
        let relative = document - params.crop_pivot.xy - params.crop.xy;
        document = params.crop_pivot.xy + vec2<f32>(
            relative.x * params.crop.z + relative.y * params.crop.w,
            -relative.x * params.crop.w + relative.y * params.crop.z,
        );
    } else {
        document = document - params.crop.xy;
    }
    return document;
}

fn load_texel(position: vec2<i32>) -> vec4<f32> {
    let tile = vec2<u32>(position) / vec2<u32>(256u);
    if (tile.x >= 64u || tile.y >= 64u) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let slice = textureLoad(indirection, vec2<i32>(tile), i32(params.misc.y), 0).r;
    if (slice == 0xFFFFu) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let local = vec2<u32>(position) % vec2<u32>(256u);
    let raw = textureLoad(tiles, vec2<i32>(local), i32(slice), 0);
    return adjust_pixel(raw);
}

fn load_mask_texel(position: vec2<i32>) -> f32 {
    let default_norm = params.mask_size.z / 255.0;
    if (position.x < 0 || position.y < 0) {
        return default_norm;
    }
    let tile = vec2<u32>(position) / vec2<u32>(256u);
    if (tile.x >= 64u || tile.y >= 64u) {
        return default_norm;
    }
    let slice = textureLoad(mask_indirection, vec2<i32>(tile), i32(params.mask_misc.z), 0).r;
    if (slice == 0xFFFFu) {
        return default_norm;
    }
    let local = vec2<u32>(position) % vec2<u32>(256u);
    return textureLoad(mask_tiles, vec2<i32>(local), i32(slice), 0).r;
}

fn sample_mask(document: vec2<f32>) -> u32 {
    if (params.mask_misc.x == 1u) {
        return u32(round(clamp(params.mask_size.w, 0.0, 255.0)));
    }
    var signed_scale = params.mask_transform.zw;
    if (params.mask_rotation.z > 0.5) {
        signed_scale.x = -signed_scale.x;
    }
    if (params.mask_rotation.w > 0.5) {
        signed_scale.y = -signed_scale.y;
    }
    var raw = u32(round(clamp(params.mask_size.z, 0.0, 255.0)));
    if (signed_scale.x != 0.0 && signed_scale.y != 0.0
        && params.mask_size.x > 0.0 && params.mask_size.y > 0.0) {
        let centre = params.mask_transform.xy + params.mask_size.xy * abs(params.mask_transform.zw) * 0.5;
        let relative = document - centre;
        let local = vec2<f32>(
            relative.x * params.mask_rotation.x + relative.y * params.mask_rotation.y,
            -relative.x * params.mask_rotation.y + relative.y * params.mask_rotation.x,
        );
        let uv = local / signed_scale + params.mask_size.xy * 0.5;
        if (uv.x >= 0.0 && uv.x < params.mask_size.x && uv.y >= 0.0 && uv.y < params.mask_size.y) {
            let max_coord = max(params.mask_size.xy - vec2<f32>(1.0), vec2<f32>(0.0));
            let sample_pos = clamp(uv - vec2<f32>(0.5), vec2<f32>(0.0), max_coord);
            let p0 = vec2<i32>(floor(sample_pos));
            let p1 = min(p0 + vec2<i32>(1), vec2<i32>(params.mask_size.xy) - vec2<i32>(1));
            let frac = sample_pos - floor(sample_pos);
            let s00 = load_mask_texel(p0);
            let s10 = load_mask_texel(vec2<i32>(p1.x, p0.y));
            let s01 = load_mask_texel(vec2<i32>(p0.x, p1.y));
            let s11 = load_mask_texel(p1);
            let top = s00 + (s10 - s00) * frac.x;
            let bottom = s01 + (s11 - s01) * frac.x;
            raw = u32(round(clamp(top + (bottom - top) * frac.y, 0.0, 1.0) * 255.0));
        }
    }
    if (params.mask_misc.y != 0u) {
        return 255u - raw;
    }
    return raw;
}

fn sample_layer(position: vec2<f32>, mip_dimensions: vec2<u32>) -> vec4<f32> {
    let max_coord = vec2<f32>(mip_dimensions) - vec2<f32>(1.0);
    let clamped = clamp(position - vec2<f32>(0.5), vec2<f32>(0.0), max_coord);
    let p0 = vec2<i32>(floor(clamped));
    let p1 = min(p0 + vec2<i32>(1), vec2<i32>(mip_dimensions) - vec2<i32>(1));
    let frac = clamped - floor(clamped);
    let s00 = load_texel(p0);
    let s10 = load_texel(vec2<i32>(p1.x, p0.y));
    let s01 = load_texel(vec2<i32>(p0.x, p1.y));
    let s11 = load_texel(p1);
    let w00 = (1.0 - frac.x) * (1.0 - frac.y);
    let w10 = frac.x * (1.0 - frac.y);
    let w01 = (1.0 - frac.x) * frac.y;
    let w11 = frac.x * frac.y;
    var alpha = 0.0;
    var color = vec3<f32>(0.0, 0.0, 0.0);
    if (w00 > 0.0) { alpha += w00 * s00.a; color += w00 * s00.rgb * s00.a; }
    if (w10 > 0.0) { alpha += w10 * s10.a; color += w10 * s10.rgb * s10.a; }
    if (w01 > 0.0) { alpha += w01 * s01.a; color += w01 * s01.rgb * s01.a; }
    if (w11 > 0.0) { alpha += w11 * s11.a; color += w11 * s11.rgb * s11.a; }
    if (alpha <= 0.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    return vec4<f32>(color / alpha, alpha);
}

fn layer_coverage(pixel: vec2<f32>) -> f32 {
    var minimum = vec2<f32>(1e30, 1e30);
    var maximum = vec2<f32>(-1e30, -1e30);
    let origin = floor(pixel);
    for (var i: u32 = 0u; i < 4u; i = i + 1u) {
        let corner = origin + vec2<f32>(f32(i & 1u), f32((i >> 1u) & 1u));
        let local = document_to_layer(texture_to_document(corner));
        minimum = min(minimum, local);
        maximum = max(maximum, local);
    }
    let span = max(maximum - minimum, vec2<f32>(1e-6, 1e-6));
    let overlap = max(
        min(maximum, params.layer_size.xy) - max(minimum, vec2<f32>(0.0)),
        vec2<f32>(0.0),
    );
    return clamp(min(overlap.x / span.x, overlap.y / span.y), 0.0, 1.0);
}

fn hard_light(cb: f32, cs: f32) -> f32 {
    if (cs <= 0.5) {
        return 2.0 * cb * cs;
    }
    return 1.0 - 2.0 * (1.0 - cb) * (1.0 - cs);
}

fn color_dodge(cb: f32, cs: f32) -> f32 {
    if (cb <= 0.0) { return 0.0; }
    if (cs >= 1.0) { return 1.0; }
    return min(cb / (1.0 - cs), 1.0);
}

fn color_burn(cb: f32, cs: f32) -> f32 {
    if (cb >= 1.0) { return 1.0; }
    if (cs <= 0.0) { return 0.0; }
    return 1.0 - min((1.0 - cb) / cs, 1.0);
}

fn soft_light(cb: f32, cs: f32) -> f32 {
    if (cs <= 0.5) {
        return cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb);
    }
    var d = sqrt(cb);
    if (cb <= 0.25) {
        d = ((16.0 * cb - 12.0) * cb + 4.0) * cb;
    }
    return cb + (2.0 * cs - 1.0) * (d - cb);
}

"#,
    );
    text.push_str(&blend_switch_wgsl());
    text.push_str(
        r#"
fn normal_channel(dst: u32, src: u32, src_alpha: u32, dst_alpha: u32, inv: u32, out_alpha: u32) -> u32 {
    let src_premul = div255(src * src_alpha);
    let dst_premul = div255(dst * dst_alpha);
    let premul = min(src_premul + div255(dst_premul * inv), 255u);
    return min((premul * 255u + out_alpha / 2u) / out_alpha, 255u);
}

fn blended_channel(
    mode: u32,
    dst: u32,
    src: u32,
    src_alpha: u32,
    dst_alpha: u32,
    inv: u32,
    out_alpha: u32,
) -> u32 {
    let dst_ratio = f32(dst_alpha) / 255.0;
    let cb = f32(dst) / 255.0;
    let cs = f32(src) / 255.0;
    let blended = clamp(blend_channel(mode, cb, cs), 0.0, 1.0);
    let cs_prime = clamp((1.0 - dst_ratio) * cs + dst_ratio * blended, 0.0, 1.0);
    let cs_prime_u = u32(round(cs_prime * 255.0));
    let src_premul = div255(cs_prime_u * src_alpha);
    let dst_premul = div255(dst * dst_alpha);
    let premul = min(src_premul + div255(dst_premul * inv), 255u);
    return min((premul * 255u + out_alpha / 2u) / out_alpha, 255u);
}

fn eval_composite(pixel: vec2<f32>) -> EvalResult {
    var result: EvalResult;
    result.base_alpha = 0.0;
    let dst_color = textureLoad(destination, vec2<i32>(pixel), 0);
    let document = texture_to_document(pixel);
    if (document.x < 0.0 || document.y < 0.0
        || document.x >= params.viewport.z || document.y >= params.viewport.w) {
        result.color = dst_color;
        return result;
    }
    let mip_scale = exp2(params.layer_size.w);
    let mip_dimensions = vec2<u32>(ceil(params.layer_size.xy / mip_scale));
    let layer_position = document_to_layer(document) / mip_scale;
    let sampled = sample_layer(layer_position, mip_dimensions);
    let covered = layer_coverage(pixel);
    var src = vec4<u32>(round(clamp(sampled, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0));
    src.a = u32(round(f32(src.a) * covered));
    if (params.mask_misc.x != 0u) {
        let mask_val = sample_mask(document);
        src.a = div255(src.a * mask_val);
    }
    let opacity = u32(params.layer_size.z);
    result.base_alpha = f32(div255(src.a * opacity)) / 255.0;
    if (params.mask_misc.w != 0u) {
        let clip_norm = textureLoad(clip_base_alpha, vec2<i32>(pixel), 0).r;
        let clip_a = u32(round(clamp(clip_norm, 0.0, 1.0) * 255.0));
        src.a = div255(src.a * clip_a);
    }
    let src_alpha = div255(src.a * opacity);
    let dst = vec4<u32>(round(dst_color * 255.0));
    if (src_alpha == 0u) {
        result.color = dst_color;
        return result;
    }
    let mode = params.misc.x;
    if (mode == 0u && src_alpha == 255u) {
        result.color = vec4<f32>(vec3<f32>(src.rgb), 255.0) / 255.0;
        return result;
    }
    let inv = 255u - src_alpha;
    let dst_alpha = dst.a;
    let out_alpha = min(src_alpha + div255(dst_alpha * inv), 255u);
    if (out_alpha == 0u) {
        result.color = vec4<f32>(0.0, 0.0, 0.0, 0.0);
        return result;
    }
    var rgb: vec3<u32>;
    if (mode == 0u) {
        rgb = vec3<u32>(
            normal_channel(dst.x, src.x, src_alpha, dst_alpha, inv, out_alpha),
            normal_channel(dst.y, src.y, src_alpha, dst_alpha, inv, out_alpha),
            normal_channel(dst.z, src.z, src_alpha, dst_alpha, inv, out_alpha),
        );
    } else {
        rgb = vec3<u32>(
            blended_channel(mode, dst.x, src.x, src_alpha, dst_alpha, inv, out_alpha),
            blended_channel(mode, dst.y, src.y, src_alpha, dst_alpha, inv, out_alpha),
            blended_channel(mode, dst.z, src.z, src_alpha, dst_alpha, inv, out_alpha),
        );
    }
    result.color = vec4<f32>(vec3<f32>(rgb), f32(out_alpha)) / 255.0;
    return result;
}

@fragment
fn fs_composite(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return eval_composite(position.xy).color;
}

@fragment
fn fs_composite_clip_base(@builtin(position) position: vec4<f32>) -> ClipBaseOut {
    let evaluated = eval_composite(position.xy);
    return ClipBaseOut(
        evaluated.color,
        vec4<f32>(evaluated.base_alpha, 0.0, 0.0, 1.0),
    );
}
"#,
    );
    text
}

/// Fullscreen copy pass into a caller-owned render target (`Rgba8Unorm` or `Bgra8Unorm`).
pub fn blit_wgsl() -> &'static str {
    r#"
@group(0) @binding(0) var source: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vertex_id: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((vertex_id << 1u) & 2u), f32(vertex_id & 2u));
    return vec4<f32>(corner * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

@fragment
fn fs_blit(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(source, vec2<i32>(position.xy), 0);
}
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composite_wgsl_declares_entries_all_blends_and_zero_storage() {
        let source = composite_wgsl();
        assert!(source.contains(&format!("fn {VERTEX_ENTRY}(")));
        assert!(source.contains(&format!("fn {COMPOSITE_ENTRY}(")));
        assert!(source.contains(&format!("fn {COMPOSITE_CLIP_BASE_ENTRY}(")));
        assert!(source.contains("0xFFFFu"));
        assert!(source.contains("var<uniform>"));
        assert!(!source.contains("var<storage"), "must stay GLES 3.0 safe");
        assert!(!source.contains("@compute"), "must stay fragment-only");
        for mode in crate::blend::BlendMode::ALL {
            assert!(
                source.contains(&format!("case {}u:", mode.index())),
                "{mode:?} missing in WGSL switch"
            );
        }
    }

    #[test]
    fn composite_params_layout_matches_std140_byte_size() {
        let source = composite_wgsl();
        let start = source
            .find("struct CompositeParams")
            .expect("CompositeParams struct");
        let end = source[start..].find("};").expect("struct end");
        let body = &source[start..start + end];
        let vec4_fields = body.matches("vec4<").count() as u64;
        assert_eq!(vec4_fields * 16, COMPOSITE_PARAMS_BYTES);
    }

    #[test]
    fn blit_wgsl_declares_vertex_and_fragment_entries() {
        let source = blit_wgsl();
        assert!(source.contains(&format!("fn {VERTEX_ENTRY}(")));
        assert!(source.contains(&format!("fn {BLIT_ENTRY}(")));
        assert!(!source.contains("var<storage"));
    }
}
