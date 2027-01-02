//! Pure-Rust Metal Shading Language (MSL) shader assembly for the macOS backend.

pub const VERTEX_ENTRY: &str = "vs_main";
pub const COMPOSITE_ENTRY: &str = "fs_composite";
pub const COMPOSITE_CLIP_BASE_ENTRY: &str = "fs_composite_clip_base";

/// Byte size of the 16-byte aligned `CompositeParams` buffer (`13 * 16`).
pub const COMPOSITE_PARAMS_BYTES: usize = 208;

/// Uniform payload matching MSL `struct CompositeParams`.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug)]
pub struct CompositeParams {
    pub viewport: [f32; 4],
    pub page: [f32; 4],
    pub layer_size: [f32; 4],
    pub transform: [f32; 4],
    pub rotation: [f32; 4],
    pub adjust: [f32; 4],
    pub misc: [u32; 4],
    pub crop: [f32; 4],
    pub crop_pivot: [f32; 4],
    pub mask_size: [f32; 4],
    pub mask_transform: [f32; 4],
    pub mask_rotation: [f32; 4],
    pub mask_misc: [u32; 4],
}

fn blend_switch_msl() -> String {
    let arms = [
        "0u: return cs;",
        "1u: return cb * cs;",
        "2u: return cb + cs - cb * cs;",
        "3u: return hard_light(cs, cb);",
        "4u: return min(cb, cs);",
        "5u: return max(cb, cs);",
        "6u: return color_dodge(cb, cs);",
        "7u: return color_burn(cb, cs);",
        "8u: return soft_light(cb, cs);",
        "9u: return hard_light(cb, cs);",
        "10u: return abs(cb - cs);",
        "11u: return cb + cs - 2.0 * cb * cs;",
    ];
    let mut text =
        String::from("float blend_channel(uint mode, float cb, float cs) {\n    switch (mode) {\n");
    for arm in arms {
        text.push_str("        case ");
        text.push_str(arm);
        text.push('\n');
    }
    text.push_str("        default: return cs;\n    }\n}\n");
    text
}

/// Fullscreen triangle vertex + composite fragment MSL matching `composite_hlsl()`.
pub fn composite_msl() -> String {
    let mut text = String::from(
        r#"#include <metal_stdlib>
using namespace metal;

struct CompositeParams {
    float4 viewport;
    float4 page;
    float4 layer_size;
    float4 transform;
    float4 rotation;
    float4 adjust;
    uint4 misc;
    float4 crop;
    float4 crop_pivot;
    float4 mask_size;
    float4 mask_transform;
    float4 mask_rotation;
    uint4 mask_misc;
};

struct VertexOut {
    float4 position [[position]];
};

struct EvalResult {
    float4 color;
    float base_alpha;
};

struct ClipBaseOut {
    float4 color [[color(0)]];
    float4 base_alpha [[color(1)]];
};

vertex VertexOut vs_main(uint vertex_id [[vertex_id]]) {
    float2 corner = float2(float((vertex_id << 1u) & 2u), float(vertex_id & 2u));
    VertexOut out;
    out.position = float4(corner * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return out;
}

uint div255(uint value) {
    return (value + 127u) / 255u;
}

float4 adjust_pixel(constant CompositeParams& params, float4 color) {
    if (params.adjust.x == 0.0 && params.adjust.y == 0.0 && params.adjust.z == 0.0) {
        return color;
    }
    float brightness = clamp(params.adjust.x, -100.0, 100.0);
    float contrast = clamp(params.adjust.y, -100.0, 100.0);
    float saturation = clamp(params.adjust.z, -100.0, 100.0);
    float contrast_factor = (259.0 * (contrast + 255.0)) / (255.0 * (259.0 - contrast));
    float3 rgb = contrast_factor * (color.rgb - float3(0.5)) + float3(0.5);
    float t = brightness / 100.0;
    if (t >= 0.0) {
        rgb = rgb + (float3(1.0) - rgb) * (t * 0.5);
    } else {
        rgb = rgb - rgb * (-t * 0.5);
    }
    float lum = dot(rgb, float3(0.2126, 0.7152, 0.0722));
    rgb = float3(lum) + (rgb - float3(lum)) * (1.0 + saturation / 100.0);
    float3 quantized = rint(clamp(rgb, float3(0.0), float3(1.0)) * 255.0) / 255.0;
    return float4(quantized, color.a);
}

float2 document_to_layer(constant CompositeParams& params, float2 document) {
    float2 signed_scale = params.transform.zw;
    if (params.rotation.z > 0.5) {
        signed_scale.x = -signed_scale.x;
    }
    if (params.rotation.w > 0.5) {
        signed_scale.y = -signed_scale.y;
    }
    float2 centre = params.transform.xy + params.layer_size.xy * abs(params.transform.zw) * 0.5;
    float2 relative = document - centre;
    float2 local = float2(
        relative.x * params.rotation.x + relative.y * params.rotation.y,
        -relative.x * params.rotation.y + relative.y * params.rotation.x
    );
    return local / signed_scale + params.layer_size.xy * 0.5;
}

float2 texture_to_document(constant CompositeParams& params, float2 pixel) {
    float2 document = (pixel - params.page.xy) * params.viewport.zw / params.page.zw;
    if (params.crop_pivot.z > 0.5) {
        float2 relative = document - params.crop_pivot.xy - params.crop.xy;
        document = params.crop_pivot.xy + float2(
            relative.x * params.crop.z + relative.y * params.crop.w,
            -relative.x * params.crop.w + relative.y * params.crop.z
        );
    } else {
        document = document - params.crop.xy;
    }
    return document;
}

float4 load_texel(
    constant CompositeParams& params,
    texture2d_array<float, access::read> tiles,
    texture2d_array<uint, access::read> indirection,
    int2 position
) {
    if (position.x < 0 || position.y < 0) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }
    uint2 tile = uint2(position) / uint2(256u);
    if (tile.x >= 64u || tile.y >= 64u) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }
    uint slice = indirection.read(tile, params.misc.y, 0u).r;
    if (slice == 0xFFFFu) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }
    uint2 local = uint2(position) % uint2(256u);
    float4 raw = tiles.read(local, slice, 0u);
    return adjust_pixel(params, raw);
}

float load_mask_texel(
    constant CompositeParams& params,
    texture2d_array<float, access::read> mask_tiles,
    texture2d_array<uint, access::read> mask_indirection,
    int2 position
) {
    float default_norm = params.mask_size.z / 255.0;
    if (position.x < 0 || position.y < 0) {
        return default_norm;
    }
    uint2 tile = uint2(position) / uint2(256u);
    if (tile.x >= 64u || tile.y >= 64u) {
        return default_norm;
    }
    uint slice = mask_indirection.read(tile, params.mask_misc.z, 0u).r;
    if (slice == 0xFFFFu) {
        return default_norm;
    }
    uint2 local = uint2(position) % uint2(256u);
    return mask_tiles.read(local, slice, 0u).r;
}

uint sample_mask(
    constant CompositeParams& params,
    texture2d_array<float, access::read> mask_tiles,
    texture2d_array<uint, access::read> mask_indirection,
    float2 document
) {
    if (params.mask_misc.x == 1u) {
        return uint(round(clamp(params.mask_size.w, 0.0, 255.0)));
    }
    float2 signed_scale = params.mask_transform.zw;
    if (params.mask_rotation.z > 0.5) {
        signed_scale.x = -signed_scale.x;
    }
    if (params.mask_rotation.w > 0.5) {
        signed_scale.y = -signed_scale.y;
    }
    uint raw = uint(round(clamp(params.mask_size.z, 0.0, 255.0)));
    if (signed_scale.x != 0.0 && signed_scale.y != 0.0
        && params.mask_size.x > 0.0 && params.mask_size.y > 0.0) {
        float2 centre = params.mask_transform.xy + params.mask_size.xy * abs(params.mask_transform.zw) * 0.5;
        float2 relative = document - centre;
        float2 local = float2(
            relative.x * params.mask_rotation.x + relative.y * params.mask_rotation.y,
            -relative.x * params.mask_rotation.y + relative.y * params.mask_rotation.x
        );
        float2 uv = local / signed_scale + params.mask_size.xy * 0.5;
        if (uv.x >= 0.0 && uv.x < params.mask_size.x && uv.y >= 0.0 && uv.y < params.mask_size.y) {
            float2 max_coord = max(params.mask_size.xy - float2(1.0), float2(0.0));
            float2 sample_pos = clamp(uv - float2(0.5), float2(0.0), max_coord);
            int2 p0 = int2(floor(sample_pos));
            int2 p1 = min(p0 + int2(1), int2(params.mask_size.xy) - int2(1));
            float2 frac = sample_pos - floor(sample_pos);
            float s00 = load_mask_texel(params, mask_tiles, mask_indirection, p0);
            float s10 = load_mask_texel(params, mask_tiles, mask_indirection, int2(p1.x, p0.y));
            float s01 = load_mask_texel(params, mask_tiles, mask_indirection, int2(p0.x, p1.y));
            float s11 = load_mask_texel(params, mask_tiles, mask_indirection, p1);
            float top = s00 + (s10 - s00) * frac.x;
            float bottom = s01 + (s11 - s01) * frac.x;
            raw = uint(round(clamp(top + (bottom - top) * frac.y, 0.0, 1.0) * 255.0));
        }
    }
    if (params.mask_misc.y != 0u) {
        return 255u - raw;
    }
    return raw;
}

float4 sample_layer(
    constant CompositeParams& params,
    texture2d_array<float, access::read> tiles,
    texture2d_array<uint, access::read> indirection,
    float2 position,
    uint2 mip_dimensions
) {
    float2 max_coord = float2(mip_dimensions) - float2(1.0);
    float2 clamped = clamp(position - float2(0.5), float2(0.0), max_coord);
    int2 p0 = int2(floor(clamped));
    int2 p1 = min(p0 + int2(1), int2(mip_dimensions) - int2(1));
    float2 frac = clamped - floor(clamped);
    float4 s00 = load_texel(params, tiles, indirection, p0);
    float4 s10 = load_texel(params, tiles, indirection, int2(p1.x, p0.y));
    float4 s01 = load_texel(params, tiles, indirection, int2(p0.x, p1.y));
    float4 s11 = load_texel(params, tiles, indirection, p1);
    float w00 = (1.0 - frac.x) * (1.0 - frac.y);
    float w10 = frac.x * (1.0 - frac.y);
    float w01 = (1.0 - frac.x) * frac.y;
    float w11 = frac.x * frac.y;
    float alpha = 0.0;
    float3 color = float3(0.0, 0.0, 0.0);
    if (w00 > 0.0) { alpha += w00 * s00.a; color += w00 * s00.rgb * s00.a; }
    if (w10 > 0.0) { alpha += w10 * s10.a; color += w10 * s10.rgb * s10.a; }
    if (w01 > 0.0) { alpha += w01 * s01.a; color += w01 * s01.rgb * s01.a; }
    if (w11 > 0.0) { alpha += w11 * s11.a; color += w11 * s11.rgb * s11.a; }
    if (alpha <= 0.0) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }
    return float4(color / alpha, alpha);
}

float layer_coverage(constant CompositeParams& params, float2 pixel) {
    float2 minimum = float2(1e30, 1e30);
    float2 maximum = float2(-1e30, -1e30);
    float2 origin = floor(pixel);
    for (uint i = 0u; i < 4u; i = i + 1u) {
        float2 corner = origin + float2(float(i & 1u), float((i >> 1u) & 1u));
        float2 local = document_to_layer(params, texture_to_document(params, corner));
        minimum = min(minimum, local);
        maximum = max(maximum, local);
    }
    float2 span = max(maximum - minimum, float2(1e-6, 1e-6));
    float2 overlap = max(
        min(maximum, params.layer_size.xy) - max(minimum, float2(0.0)),
        float2(0.0)
    );
    return clamp(min(overlap.x / span.x, overlap.y / span.y), 0.0, 1.0);
}

float hard_light(float cb, float cs) {
    if (cs <= 0.5) {
        return 2.0 * cb * cs;
    }
    return 1.0 - 2.0 * (1.0 - cb) * (1.0 - cs);
}

float color_dodge(float cb, float cs) {
    if (cb <= 0.0) { return 0.0; }
    if (cs >= 1.0) { return 1.0; }
    return min(cb / (1.0 - cs), 1.0);
}

float color_burn(float cb, float cs) {
    if (cb >= 1.0) { return 1.0; }
    if (cs <= 0.0) { return 0.0; }
    return 1.0 - min((1.0 - cb) / cs, 1.0);
}

float soft_light(float cb, float cs) {
    if (cs <= 0.5) {
        return cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb);
    }
    float d = sqrt(cb);
    if (cb <= 0.25) {
        d = ((16.0 * cb - 12.0) * cb + 4.0) * cb;
    }
    return cb + (2.0 * cs - 1.0) * (d - cb);
}

"#,
    );
    text.push_str(&blend_switch_msl());
    text.push_str(
        r#"
uint normal_channel(uint dst, uint src, uint src_alpha, uint dst_alpha, uint inv, uint out_alpha) {
    uint src_premul = div255(src * src_alpha);
    uint dst_premul = div255(dst * dst_alpha);
    uint premul = min(src_premul + div255(dst_premul * inv), 255u);
    return min((premul * 255u + out_alpha / 2u) / out_alpha, 255u);
}

uint blended_channel(
    uint mode,
    uint dst,
    uint src,
    uint src_alpha,
    uint dst_alpha,
    uint inv,
    uint out_alpha
) {
    float dst_ratio = float(dst_alpha) / 255.0;
    float cb = float(dst) / 255.0;
    float cs = float(src) / 255.0;
    float blended = clamp(blend_channel(mode, cb, cs), 0.0, 1.0);
    float cs_prime = clamp((1.0 - dst_ratio) * cs + dst_ratio * blended, 0.0, 1.0);
    uint cs_prime_u = uint(round(cs_prime * 255.0));
    uint src_premul = div255(cs_prime_u * src_alpha);
    uint dst_premul = div255(dst * dst_alpha);
    uint premul = min(src_premul + div255(dst_premul * inv), 255u);
    return min((premul * 255u + out_alpha / 2u) / out_alpha, 255u);
}

EvalResult eval_composite(
    constant CompositeParams& params,
    texture2d_array<float, access::read> tiles,
    texture2d_array<uint, access::read> indirection,
    texture2d<float, access::read> destination,
    texture2d_array<float, access::read> mask_tiles,
    texture2d_array<uint, access::read> mask_indirection,
    texture2d<float, access::read> clip_base_alpha,
    float2 pixel
) {
    EvalResult result;
    result.base_alpha = 0.0;
    float4 dst_color = destination.read(uint2(pixel), 0u);
    float2 document = texture_to_document(params, pixel);
    if (document.x < 0.0 || document.y < 0.0
        || document.x >= params.viewport.z || document.y >= params.viewport.w) {
        result.color = dst_color;
        return result;
    }
    float mip_scale = exp2(params.layer_size.w);
    uint2 mip_dimensions = uint2(ceil(params.layer_size.xy / mip_scale));
    float2 layer_position = document_to_layer(params, document) / mip_scale;
    float4 sampled = sample_layer(params, tiles, indirection, layer_position, mip_dimensions);
    float covered = layer_coverage(params, pixel);
    uint4 src = uint4(round(clamp(sampled, float4(0.0), float4(1.0)) * 255.0));
    src.a = uint(round(float(src.a) * covered));
    if (params.mask_misc.x != 0u) {
        uint mask_val = sample_mask(params, mask_tiles, mask_indirection, document);
        src.a = div255(src.a * mask_val);
    }
    uint opacity = uint(params.layer_size.z);
    result.base_alpha = float(div255(src.a * opacity)) / 255.0;
    if (params.mask_misc.w != 0u) {
        float clip_norm = clip_base_alpha.read(uint2(pixel), 0u).r;
        uint clip_a = uint(round(clamp(clip_norm, 0.0, 1.0) * 255.0));
        src.a = div255(src.a * clip_a);
    }
    uint src_alpha = div255(src.a * opacity);
    uint4 dst = uint4(round(dst_color * 255.0));
    if (src_alpha == 0u) {
        result.color = dst_color;
        return result;
    }
    uint mode = params.misc.x;
    if (mode == 0u && src_alpha == 255u) {
        result.color = float4(float3(src.rgb), 255.0) / 255.0;
        return result;
    }
    uint inv = 255u - src_alpha;
    uint dst_alpha = dst.a;
    uint out_alpha = min(src_alpha + div255(dst_alpha * inv), 255u);
    if (out_alpha == 0u) {
        result.color = float4(0.0, 0.0, 0.0, 0.0);
        return result;
    }
    uint3 rgb;
    if (mode == 0u) {
        rgb = uint3(
            normal_channel(dst.x, src.x, src_alpha, dst_alpha, inv, out_alpha),
            normal_channel(dst.y, src.y, src_alpha, dst_alpha, inv, out_alpha),
            normal_channel(dst.z, src.z, src_alpha, dst_alpha, inv, out_alpha)
        );
    } else {
        rgb = uint3(
            blended_channel(mode, dst.x, src.x, src_alpha, dst_alpha, inv, out_alpha),
            blended_channel(mode, dst.y, src.y, src_alpha, dst_alpha, inv, out_alpha),
            blended_channel(mode, dst.z, src.z, src_alpha, dst_alpha, inv, out_alpha)
        );
    }
    result.color = float4(float3(rgb), float(out_alpha)) / 255.0;
    return result;
}

fragment float4 fs_composite(
    VertexOut input [[stage_in]],
    constant CompositeParams& params [[buffer(0)]],
    texture2d_array<float, access::read> tiles [[texture(0)]],
    texture2d_array<uint, access::read> indirection [[texture(1)]],
    texture2d<float, access::read> destination [[texture(2)]],
    texture2d_array<float, access::read> mask_tiles [[texture(3)]],
    texture2d_array<uint, access::read> mask_indirection [[texture(4)]],
    texture2d<float, access::read> clip_base_alpha [[texture(5)]]
) {
    return eval_composite(
        params,
        tiles,
        indirection,
        destination,
        mask_tiles,
        mask_indirection,
        clip_base_alpha,
        input.position.xy
    ).color;
}

fragment ClipBaseOut fs_composite_clip_base(
    VertexOut input [[stage_in]],
    constant CompositeParams& params [[buffer(0)]],
    texture2d_array<float, access::read> tiles [[texture(0)]],
    texture2d_array<uint, access::read> indirection [[texture(1)]],
    texture2d<float, access::read> destination [[texture(2)]],
    texture2d_array<float, access::read> mask_tiles [[texture(3)]],
    texture2d_array<uint, access::read> mask_indirection [[texture(4)]],
    texture2d<float, access::read> clip_base_alpha [[texture(5)]]
) {
    EvalResult evaluated = eval_composite(
        params,
        tiles,
        indirection,
        destination,
        mask_tiles,
        mask_indirection,
        clip_base_alpha,
        input.position.xy
    );
    ClipBaseOut out;
    out.color = evaluated.color;
    out.base_alpha = float4(evaluated.base_alpha, 0.0, 0.0, 1.0);
    return out;
}
"#,
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn composite_msl_declares_entries_all_blends_and_no_external_includes() {
        let source = composite_msl();
        assert!(source.contains("#include <metal_stdlib>"));
        assert!(
            !source.contains("#include \""),
            "MSL must not use external quoted includes"
        );
        assert!(source.contains(&format!("vertex VertexOut {VERTEX_ENTRY}(")));
        assert!(source.contains(&format!("fragment float4 {COMPOSITE_ENTRY}(")));
        assert!(source.contains(&format!(
            "fragment ClipBaseOut {COMPOSITE_CLIP_BASE_ENTRY}("
        )));
        assert!(source.contains("0xFFFFu"));
        assert!(source.contains("texture2d_array<float, access::read>"));
        assert!(source.contains("texture2d_array<uint, access::read>"));
        assert!(source.contains("texture2d<float, access::read>"));
        for mode in crate::blend::BlendMode::ALL {
            assert!(
                source.contains(&format!("case {}u:", mode.index())),
                "{mode:?} missing in MSL switch"
            );
        }
    }

    #[test]
    fn composite_params_layout_matches_metal_16_byte_alignment() {
        assert_eq!(size_of::<CompositeParams>(), COMPOSITE_PARAMS_BYTES);
        assert_eq!(align_of::<CompositeParams>(), 16);
        assert_eq!(offset_of!(CompositeParams, viewport), 0);
        assert_eq!(offset_of!(CompositeParams, page), 16);
        assert_eq!(offset_of!(CompositeParams, layer_size), 32);
        assert_eq!(offset_of!(CompositeParams, transform), 48);
        assert_eq!(offset_of!(CompositeParams, rotation), 64);
        assert_eq!(offset_of!(CompositeParams, adjust), 80);
        assert_eq!(offset_of!(CompositeParams, misc), 96);
        assert_eq!(offset_of!(CompositeParams, crop), 112);
        assert_eq!(offset_of!(CompositeParams, crop_pivot), 128);
        assert_eq!(offset_of!(CompositeParams, mask_size), 144);
        assert_eq!(offset_of!(CompositeParams, mask_transform), 160);
        assert_eq!(offset_of!(CompositeParams, mask_rotation), 176);
        assert_eq!(offset_of!(CompositeParams, mask_misc), 192);

        let source = composite_msl();
        let start = source
            .find("struct CompositeParams")
            .expect("CompositeParams struct");
        let end = source[start..].find("};").expect("struct end");
        let body = &source[start..start + end];
        let vec4_fields = body.matches("float4 ").count() + body.matches("uint4 ").count();
        assert_eq!(vec4_fields * 16, COMPOSITE_PARAMS_BYTES);
    }
}
