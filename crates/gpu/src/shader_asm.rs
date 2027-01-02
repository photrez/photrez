//! Pure-Rust assembly of the HLSL fragment kernels.
//!
//! The GPU shader surface stays deliberately small: one fullscreen vertex
//! shader and two composite fragment kernels, [`Kernel::CompositeTile`] and
//! [`Kernel::CompositeClipBase`]. This module owns the source text; the
//! backend owns compilation and the constant buffers.

/// Byte size of the 16-byte aligned `CompositeParams` constant buffer (`13 * 16`).
pub const COMPOSITE_PARAMS_BYTES: u32 = 208;

/// One shader entry point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kernel {
    Vertex,
    CompositeTile,
    CompositeClipBase,
}

impl Kernel {
    pub const ALL: [Kernel; 3] = [
        Kernel::Vertex,
        Kernel::CompositeTile,
        Kernel::CompositeClipBase,
    ];

    pub fn entry(self) -> &'static str {
        match self {
            Kernel::Vertex => "vs_main",
            Kernel::CompositeTile => "ps_composite",
            Kernel::CompositeClipBase => "ps_composite_clip_base",
        }
    }

    /// The source text for this kernel.
    pub fn hlsl(self) -> String {
        match self {
            Kernel::Vertex => vertex_hlsl(),
            Kernel::CompositeTile => composite_hlsl(),
            Kernel::CompositeClipBase => composite_clip_base_hlsl(),
        }
    }
}

/// A pixel-shader profile. Both are compiled from the same source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderProfile {
    /// Direct3D feature level 10_1.
    Ps41,
    /// Direct3D feature level 11_0 and later.
    Ps50,
}

impl ShaderProfile {
    pub const ALL: [ShaderProfile; 2] = [ShaderProfile::Ps41, ShaderProfile::Ps50];

    pub fn target(self) -> &'static str {
        match self {
            ShaderProfile::Ps41 => "ps_4_1",
            ShaderProfile::Ps50 => "ps_5_0",
        }
    }
}

/// The vertex profile shared by every pass.
pub const VERTEX_TARGET: &str = "vs_4_1";

/// Fullscreen-triangle vertex shader: no vertex buffer, `SV_VertexID` only.
pub fn vertex_hlsl() -> String {
    r#"
struct VertexOut
{
    float4 position : SV_Position;
};

VertexOut vs_main(uint vertex_id : SV_VertexID)
{
    float2 corner = float2((vertex_id << 1) & 2, vertex_id & 2);
    VertexOut output;
    output.position = float4(corner * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return output;
}
"#
    .to_string()
}

/// The twelve blend functions over non-premultiplied channels, as a mode
/// switch. The order matches the compositor's `BlendMode` index.
fn blend_switch() -> String {
    let arms = [
        "0: return cs;",
        "1: return cb * cs;",
        "2: return cb + cs - cb * cs;",
        "3: return hard_light(cs, cb);",
        "4: return min(cb, cs);",
        "5: return max(cb, cs);",
        "6: return color_dodge(cb, cs);",
        "7: return color_burn(cb, cs);",
        "8: return soft_light(cb, cs);",
        "9: return hard_light(cb, cs);",
        "10: return abs(cb - cs);",
        "11: return cb + cs - 2.0 * cb * cs;",
    ];
    let mut text = String::from(
        "float blend_channel(uint mode, float cb, float cs)\n{\n    switch (mode)\n    {\n",
    );
    for arm in arms {
        text.push_str("    case ");
        text.push_str(arm);
        text.push('\n');
    }
    text.push_str("    default: return cs;\n    }\n}\n");
    text
}

fn composite_hlsl_common() -> String {
    let mut text = String::from(
        r#"
// One 256x256 straight-alpha RGBA8 slice per resident tile.
Texture2DArray<float4> tiles : register(t0);
// One R16_UINT slice per layer: pool slice per (tx, ty), 0xFFFF when blank.
Texture2DArray<uint> indirection : register(t1);
// The composite of the layers below.
Texture2D<float4> destination : register(t2);
// One 256x256 R8_UNORM slice per resident sparse mask tile.
Texture2DArray<float> mask_tiles : register(t3);
// One R16_UINT slice per layer: mask pool slice per (tx, ty), 0xFFFF when default.
Texture2DArray<uint> mask_indirection : register(t4);
// Effective coverage alpha recorded for the active clipping base layer.
Texture2D<float> clip_base_alpha : register(t5);

cbuffer CompositeParams : register(b0)
{
    float4 viewport;       // texture width, texture height, document width, document height
    float4 page;           // page origin x, y, page width, height (device pixels)
    float4 layer_size;     // layer width, layer height, opacity 0..255, lod
    float4 transform;      // x, y, scale x, scale y
    float4 rotation;       // cos(theta), sin(theta), flip h, flip v
    float4 adjust;         // brightness, contrast, saturation, unused
    uint4 misc;            // blend mode, indirection slice, unused, unused
    float4 crop;           // document offset x, y, cos(theta), sin(theta)
    float4 crop_pivot;     // frame centre x, y, has pivot, unused
    float4 mask_size;      // mask width, mask height, default 0..255, uniform effective 0..255
    float4 mask_transform; // mask x, y, scale x, scale y
    float4 mask_rotation;  // cos(theta), sin(theta), flip h, flip v
    uint4 mask_misc;       // mask mode (0/1/2), inverted, mask indirection slice, clip_to_base
};

struct EvalResult
{
    float4 color;
    float base_alpha;
};

uint div255(uint value)
{
    return (value + 127) / 255;
}

float4 adjust_pixel(float4 color)
{
    if (adjust.x == 0.0 && adjust.y == 0.0 && adjust.z == 0.0)
    {
        return color;
    }
    float b = clamp(adjust.x, -100.0, 100.0);
    float c = clamp(adjust.y, -100.0, 100.0);
    float s = clamp(adjust.z, -100.0, 100.0);
    float contrast_factor = (259.0 * (c + 255.0)) / (255.0 * (259.0 - c));
    float3 v = contrast_factor * (color.rgb - 0.5) + 0.5;
    float t = b / 100.0;
    if (t >= 0.0)
    {
        v = v + (1.0 - v) * t * 0.5;
    }
    else
    {
        v = v - v * (-t) * 0.5;
    }
    float lum = dot(v, float3(0.2126, 0.7152, 0.0722));
    v = lum + (v - lum) * (1.0 + s / 100.0);
    // The CPU kernel writes each adjusted texel back as a clamped 8-bit
    // value; quantize the same way so filtering averages the same numbers.
    return float4(round(clamp(v, 0.0, 1.0) * 255.0) / 255.0, color.a);
}

float2 document_to_layer(float2 document)
{
    float2 signed_scale = transform.zw;
    if (rotation.z > 0.5)
    {
        signed_scale.x = -signed_scale.x;
    }
    if (rotation.w > 0.5)
    {
        signed_scale.y = -signed_scale.y;
    }
    float2 centre = transform.xy + layer_size.xy * abs(transform.zw) * 0.5;
    float2 relative = document - centre;
    float2 local = float2(
        relative.x * rotation.x + relative.y * rotation.y,
        -relative.x * rotation.y + relative.y * rotation.x);
    return local / signed_scale + layer_size.xy * 0.5;
}

float2 texture_to_document(float2 pixel)
{
    float2 document = (pixel - page.xy) * viewport.zw / page.zw;
    // The live Crop preview pans/rotates the image under a fixed frame; match it exactly.
    if (crop_pivot.z > 0.5)
    {
        float2 relative = document - crop_pivot.xy - crop.xy;
        document = crop_pivot.xy + float2(
            relative.x * crop.z + relative.y * crop.w,
            -relative.x * crop.w + relative.y * crop.z);
    }
    else
    {
        document -= crop.xy;
    }
    return document;
}

float4 load_texel(int2 position)
{
    uint2 tile = uint2(position) / 256u;
    if (tile.x >= 64u || tile.y >= 64u)
    {
        return float4(0.0, 0.0, 0.0, 0.0);
    }
    uint slice = indirection.Load(int4(int2(tile), int(misc.y), 0));
    if (slice == 0xFFFFu)
    {
        return float4(0.0, 0.0, 0.0, 0.0);
    }
    uint2 local = uint2(position) % 256u;
    return adjust_pixel(tiles.Load(int4(int2(local), int(slice), 0)));
}

float load_mask_texel(int2 position)
{
    float default_norm = mask_size.z / 255.0;
    if (position.x < 0 || position.y < 0)
    {
        return default_norm;
    }
    uint2 tile = uint2(position) / 256u;
    if (tile.x >= 64u || tile.y >= 64u)
    {
        return default_norm;
    }
    uint slice = mask_indirection.Load(int4(int2(tile), int(mask_misc.z), 0));
    if (slice == 0xFFFFu)
    {
        return default_norm;
    }
    uint2 local = uint2(position) % 256u;
    return mask_tiles.Load(int4(int2(local), int(slice), 0));
}

uint sample_mask(float2 document)
{
    if (mask_misc.x == 1u)
    {
        return uint(round(clamp(mask_size.w, 0.0, 255.0)));
    }
    float2 signed_scale = mask_transform.zw;
    if (mask_rotation.z > 0.5)
    {
        signed_scale.x = -signed_scale.x;
    }
    if (mask_rotation.w > 0.5)
    {
        signed_scale.y = -signed_scale.y;
    }
    uint raw = uint(round(clamp(mask_size.z, 0.0, 255.0)));
    if (signed_scale.x != 0.0 && signed_scale.y != 0.0 && mask_size.x > 0.0 && mask_size.y > 0.0)
    {
        float2 centre = mask_transform.xy + mask_size.xy * abs(mask_transform.zw) * 0.5;
        float2 relative = document - centre;
        float2 local = float2(
            relative.x * mask_rotation.x + relative.y * mask_rotation.y,
            -relative.x * mask_rotation.y + relative.y * mask_rotation.x);
        float2 uv = local / signed_scale + mask_size.xy * 0.5;
        if (uv.x >= 0.0 && uv.x < mask_size.x && uv.y >= 0.0 && uv.y < mask_size.y)
        {
            float2 max_coord = max(mask_size.xy - 1.0, float2(0.0, 0.0));
            float2 sample_pos = clamp(uv - 0.5, 0.0, max_coord);
            int2 p0 = int2(floor(sample_pos));
            int2 p1 = min(p0 + 1, int2(mask_size.xy) - 1);
            float2 frac = sample_pos - floor(sample_pos);
            float s00 = load_mask_texel(p0);
            float s10 = load_mask_texel(int2(p1.x, p0.y));
            float s01 = load_mask_texel(int2(p0.x, p1.y));
            float s11 = load_mask_texel(p1);
            float top = s00 + (s10 - s00) * frac.x;
            float bottom = s01 + (s11 - s01) * frac.x;
            raw = uint(round(clamp(top + (bottom - top) * frac.y, 0.0, 1.0) * 255.0));
        }
    }
    if (mask_misc.y != 0u)
    {
        return 255u - raw;
    }
    return raw;
}

// Alpha-weighted bilinear, matching the CPU sampler: average colour weighted
// by alpha, then round once.
float4 sample_layer(float2 position, uint2 mip_dimensions)
{
    float2 p = clamp(position - 0.5, 0.0, float2(mip_dimensions) - 1.0);
    int2 p0 = int2(floor(p));
    int2 p1 = min(p0 + 1, int2(mip_dimensions) - 1);
    float2 f = p - floor(p);
    float4 s00 = load_texel(p0);
    float4 s10 = load_texel(int2(p1.x, p0.y));
    float4 s01 = load_texel(int2(p0.x, p1.y));
    float4 s11 = load_texel(p1);
    float w00 = (1.0 - f.x) * (1.0 - f.y);
    float w10 = f.x * (1.0 - f.y);
    float w01 = (1.0 - f.x) * f.y;
    float w11 = f.x * f.y;
    float alpha = 0.0;
    float3 color = float3(0.0, 0.0, 0.0);
    if (w00 > 0.0) { alpha += w00 * s00.a; color += w00 * s00.rgb * s00.a; }
    if (w10 > 0.0) { alpha += w10 * s10.a; color += w10 * s10.rgb * s10.a; }
    if (w01 > 0.0) { alpha += w01 * s01.a; color += w01 * s01.rgb * s01.a; }
    if (w11 > 0.0) { alpha += w11 * s11.a; color += w11 * s11.rgb * s11.a; }
    if (alpha <= 0.0)
    {
        return float4(0.0, 0.0, 0.0, 0.0);
    }
    return float4(color / alpha, alpha);
}

// The destination pixel's footprint in layer space gives its edge coverage,
// exactly like the CPU compositor's parallelogram overlap.
float layer_coverage(float2 pixel)
{
    float2 minimum = float2(1e30, 1e30);
    float2 maximum = float2(-1e30, -1e30);
    // `SV_Position` is the pixel centre; the footprint starts half a pixel
    // back, matching the CPU compositor's integer pixel square.
    float2 origin = floor(pixel);
    for (int i = 0; i < 4; i++)
    {
        float2 corner = origin + float2(float(i & 1), float((i >> 1) & 1));
        float2 local = document_to_layer(texture_to_document(corner));
        minimum = min(minimum, local);
        maximum = max(maximum, local);
    }
    float2 span = max(maximum - minimum, float2(1e-6, 1e-6));
    float2 overlap = max(min(maximum, layer_size.xy) - max(minimum, 0.0), 0.0);
    return clamp(min(overlap.x / span.x, overlap.y / span.y), 0.0, 1.0);
}

float hard_light(float cb, float cs)
{
    return cs <= 0.5 ? 2.0 * cb * cs : 1.0 - 2.0 * (1.0 - cb) * (1.0 - cs);
}

float color_dodge(float cb, float cs)
{
    if (cb <= 0.0) { return 0.0; }
    if (cs >= 1.0) { return 1.0; }
    return min(cb / (1.0 - cs), 1.0);
}

float color_burn(float cb, float cs)
{
    if (cb >= 1.0) { return 1.0; }
    if (cs <= 0.0) { return 0.0; }
    return 1.0 - min((1.0 - cb) / cs, 1.0);
}

float soft_light(float cb, float cs)
{
    if (cs <= 0.5)
    {
        return cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb);
    }
    float d = cb <= 0.25 ? ((16.0 * cb - 12.0) * cb + 4.0) * cb : sqrt(cb);
    return cb + (2.0 * cs - 1.0) * (d - cb);
}

"#,
    );
    text.push_str(&blend_switch());
    text.push_str(
        r#"
uint normal_channel(uint dst, uint src, uint sa, uint da, uint inv, uint out_a)
{
    uint src_premul = div255(src * sa);
    uint dst_premul = div255(dst * da);
    uint premul = min(src_premul + div255(dst_premul * inv), 255);
    return min((premul * 255 + out_a / 2) / out_a, 255);
}

uint blended_channel(uint mode, uint dst, uint src, uint sa, uint da, uint inv, uint out_a)
{
    float da_ratio = float(da) / 255.0;
    float cb = float(dst) / 255.0;
    float cs = float(src) / 255.0;
    float blended = clamp(blend_channel(mode, cb, cs), 0.0, 1.0);
    float cs_prime = clamp((1.0 - da_ratio) * cs + da_ratio * blended, 0.0, 1.0);
    uint cs_prime_u = uint(round(cs_prime * 255.0));
    uint src_premul = div255(cs_prime_u * sa);
    uint dst_premul = div255(dst * da);
    uint premul = min(src_premul + div255(dst_premul * inv), 255);
    return min((premul * 255 + out_a / 2) / out_a, 255);
}

EvalResult eval_composite(float2 pixel)
{
    EvalResult result;
    result.base_alpha = 0.0;
    float4 dst_color = destination.Load(int3(int2(pixel), 0));
    float2 document = texture_to_document(pixel);
    if (document.x < 0.0 || document.y < 0.0
        || document.x >= viewport.z || document.y >= viewport.w)
    {
        result.color = dst_color;
        return result;
    }
    float mip_scale = exp2(layer_size.w);
    uint2 mip_dimensions = uint2(ceil(layer_size.xy / mip_scale));
    float2 layer_position = document_to_layer(document) / mip_scale;
    float4 sampled = sample_layer(layer_position, mip_dimensions);
    float covered = layer_coverage(pixel);
    uint4 src = uint4(round(clamp(sampled, 0.0, 1.0) * 255.0));
    src.a = uint(round(float(src.a) * covered));
    if (mask_misc.x != 0u)
    {
        uint mask_val = sample_mask(document);
        src.a = div255(src.a * mask_val);
    }
    uint opacity = uint(layer_size.z);
    result.base_alpha = float(div255(src.a * opacity)) / 255.0;
    if (mask_misc.w != 0u)
    {
        uint clip_a = uint(round(clamp(clip_base_alpha.Load(int3(int2(pixel), 0)), 0.0, 1.0) * 255.0));
        src.a = div255(src.a * clip_a);
    }
    uint sa = div255(src.a * opacity);
    uint4 dst = uint4(round(dst_color * 255.0));
    if (sa == 0)
    {
        result.color = dst_color;
        return result;
    }
    uint mode = misc.x;
    if (mode == 0 && sa == 255)
    {
        result.color = float4(float3(src.rgb), 255.0) / 255.0;
        return result;
    }
    uint inv = 255 - sa;
    uint da = dst.a;
    uint out_a = min(sa + div255(da * inv), 255);
    if (out_a == 0)
    {
        result.color = float4(0.0, 0.0, 0.0, 0.0);
        return result;
    }
    uint3 rgb;
    if (mode == 0)
    {
        rgb = uint3(
            normal_channel(dst.x, src.x, sa, da, inv, out_a),
            normal_channel(dst.y, src.y, sa, da, inv, out_a),
            normal_channel(dst.z, src.z, sa, da, inv, out_a));
    }
    else
    {
        rgb = uint3(
            blended_channel(mode, dst.x, src.x, sa, da, inv, out_a),
            blended_channel(mode, dst.y, src.y, sa, da, inv, out_a),
            blended_channel(mode, dst.z, src.z, sa, da, inv, out_a));
    }
    result.color = float4(float3(rgb), float(out_a)) / 255.0;
    return result;
}
"#,
    );
    text
}

/// The composite kernel: indirection lookup, alpha-weighted 4-tap bilinear,
/// exact basic adjustment, layer masks, clipping masks, and source-over.
pub fn composite_hlsl() -> String {
    let mut text = composite_hlsl_common();
    text.push_str(
        r#"
float4 ps_composite(float4 position : SV_Position) : SV_Target
{
    return eval_composite(position.xy).color;
}
"#,
    );
    text
}

/// Composite kernel for a clipping base layer, writing both color and base coverage alpha.
pub fn composite_clip_base_hlsl() -> String {
    let mut text = composite_hlsl_common();
    text.push_str(
        r#"
struct ClipBaseOut
{
    float4 color : SV_Target0;
    float4 base_alpha : SV_Target1;
};

ClipBaseOut ps_composite_clip_base(float4 position : SV_Position)
{
    EvalResult evaluated = eval_composite(position.xy);
    ClipBaseOut output;
    output.color = evaluated.color;
    output.base_alpha = float4(evaluated.base_alpha, 0.0, 0.0, 1.0);
    return output;
}
"#,
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kernel_has_an_entry_point_and_source() {
        for kernel in Kernel::ALL {
            let source = kernel.hlsl();
            assert!(
                source.contains(kernel.entry()),
                "{kernel:?} source names its entry"
            );
            assert!(!source.contains("#include"), "no external includes");
        }
        assert_ne!(
            Kernel::CompositeTile.hlsl(),
            Kernel::CompositeClipBase.hlsl(),
            "distinct pixel entry points must hash to distinct cache keys"
        );
    }

    #[test]
    fn both_profiles_share_the_same_source() {
        assert_eq!(ShaderProfile::Ps41.target(), "ps_4_1");
        assert_eq!(ShaderProfile::Ps50.target(), "ps_5_0");
        assert_eq!(Kernel::CompositeTile.hlsl(), Kernel::CompositeTile.hlsl());
    }

    #[test]
    fn the_composite_kernel_carries_all_twelve_blends() {
        let source = composite_hlsl();
        for mode in crate::blend::BlendMode::ALL {
            assert!(
                source.contains(&format!("case {}:", mode.index())),
                "{mode:?} has a shader arm"
            );
        }
    }

    #[test]
    fn the_indirection_marker_matches_the_pool() {
        assert_eq!(crate::tile_pool::BLANK_SLICE, 0xFFFF);
        assert!(composite_hlsl().contains("0xFFFFu"));
    }

    #[test]
    fn composite_params_cbuffer_matches_byte_size() {
        let source = composite_hlsl();
        let start = source
            .find("cbuffer CompositeParams")
            .expect("CompositeParams cbuffer");
        let end = source[start..].find("};").expect("cbuffer end");
        let body = &source[start..start + end];
        let vec4_fields = body.matches("float4 ").count() + body.matches("uint4 ").count();
        assert_eq!((vec4_fields * 16) as u32, COMPOSITE_PARAMS_BYTES);
    }
}
