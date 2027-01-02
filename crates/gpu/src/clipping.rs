//! Clipping-run grouping, mask tile visibility, and below-cache boundary guards.

use crate::frame::{CropPreview, FrameSource, GpuLayerMask, Viewport};

/// Mask evaluation mode encoded into `CompositeParams.mask_misc.x`.
pub(crate) const MASK_MODE_NONE: u32 = 0;
pub(crate) const MASK_MODE_UNIFORM: u32 = 1;
pub(crate) const MASK_MODE_SAMPLED: u32 = 2;

/// Per-layer clipping participation resolved bottom-up for one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LayerClipPlan {
    pub skip: bool,
    pub record_base_alpha: bool,
    pub clipped_to_base: bool,
    pub clip_base_index: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BaseState {
    Hidden(usize),
    Visible(usize),
}

/// Resolve bottom-up clipping runs matching `crates/render/src/compositor.rs`.
pub(crate) fn resolve_clip_plan(source: &dyn FrameSource) -> Vec<LayerClipPlan> {
    let count = source.layer_count();
    let mut plans = Vec::with_capacity(count);
    let mut base_state: Option<BaseState> = None;

    for index in 0..count {
        let layer = source.layer(index);
        let is_clipped = layer.clipping_mask;
        let mask_hidden = layer.mask.is_some_and(GpuLayerMask::is_fully_hidden);
        let (sx, sy) = layer.transform.signed_scale();
        let degenerate = layer.width == 0 || layer.height == 0 || sx == 0.0 || sy == 0.0;
        let layer_hidden = !layer.visible || layer.opacity == 0 || mask_hidden || degenerate;

        if layer_hidden {
            if !is_clipped {
                base_state = Some(BaseState::Hidden(index));
            }
            let clip_base_index = if is_clipped {
                base_state.map(|state| match state {
                    BaseState::Hidden(base) | BaseState::Visible(base) => base,
                })
            } else {
                None
            };
            plans.push(LayerClipPlan {
                skip: true,
                record_base_alpha: false,
                clipped_to_base: is_clipped && matches!(base_state, Some(BaseState::Visible(_))),
                clip_base_index,
            });
            continue;
        }

        if is_clipped {
            match base_state {
                Some(BaseState::Hidden(base_index)) => {
                    plans.push(LayerClipPlan {
                        skip: true,
                        record_base_alpha: false,
                        clipped_to_base: false,
                        clip_base_index: Some(base_index),
                    });
                }
                Some(BaseState::Visible(base_index)) => {
                    plans[base_index].record_base_alpha = true;
                    plans.push(LayerClipPlan {
                        skip: false,
                        record_base_alpha: false,
                        clipped_to_base: true,
                        clip_base_index: Some(base_index),
                    });
                }
                None => {
                    // Orphan clipped layer at the bottom renders unclipped.
                    plans.push(LayerClipPlan {
                        skip: false,
                        record_base_alpha: false,
                        clipped_to_base: false,
                        clip_base_index: None,
                    });
                }
            }
            continue;
        }

        base_state = Some(BaseState::Visible(index));
        plans.push(LayerClipPlan {
            skip: false,
            record_base_alpha: false,
            clipped_to_base: false,
            clip_base_index: None,
        });
    }

    plans
}

/// Clamp the below-layer cache split so it never resumes mid-way inside a clipping run.
pub(crate) fn safe_below_cache_active(plan: &[LayerClipPlan], active: usize) -> usize {
    if active == 0 || active >= plan.len() {
        return active;
    }
    match plan[active].clip_base_index {
        Some(base_index) => base_index,
        None => active,
    }
}

/// Visible LOD 0 mask tile range `(tx0, ty0, tx1, ty1)` intersecting the viewport document rect.
pub(crate) fn visible_mask_tiles(
    viewport: &Viewport,
    mask: &GpuLayerMask,
    crop: CropPreview,
) -> Option<(u32, u32, u32, u32)> {
    if viewport.page_width <= 0.0
        || viewport.page_height <= 0.0
        || mask.width == 0
        || mask.height == 0
    {
        return None;
    }
    let (sx, sy) = mask.transform.signed_scale();
    if sx == 0.0 || sy == 0.0 {
        return None;
    }
    let mut doc_left = f32::INFINITY;
    let mut doc_top = f32::INFINITY;
    let mut doc_right = f32::NEG_INFINITY;
    let mut doc_bottom = f32::NEG_INFINITY;
    for (px, py) in [
        (0.0, 0.0),
        (viewport.texture_width as f32, 0.0),
        (0.0, viewport.texture_height as f32),
        (
            viewport.texture_width as f32,
            viewport.texture_height as f32,
        ),
    ] {
        let (x, y) = viewport.texture_to_document(px, py);
        let (x, y) = crop.inverse(x, y);
        doc_left = doc_left.min(x);
        doc_top = doc_top.min(y);
        doc_right = doc_right.max(x);
        doc_bottom = doc_bottom.max(y);
    }
    let left = doc_left.max(0.0);
    let top = doc_top.max(0.0);
    let right = doc_right.min(viewport.document_width as f32);
    let bottom = doc_bottom.min(viewport.document_height as f32);
    if right <= left || bottom <= top {
        return None;
    }
    let (cx, cy) = mask.transform.centre(mask.width, mask.height);
    let theta = f64::from(mask.transform.rotation_degrees).to_radians();
    let (sin, cos) = theta.sin_cos();
    let mut min_u = f64::INFINITY;
    let mut min_v = f64::INFINITY;
    let mut max_u = f64::NEG_INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for (x, y) in [(left, top), (right, top), (left, bottom), (right, bottom)] {
        let rx = f64::from(x) - cx;
        let ry = f64::from(y) - cy;
        let u = (rx * cos + ry * sin) / sx + f64::from(mask.width) / 2.0;
        let v = (-rx * sin + ry * cos) / sy + f64::from(mask.height) / 2.0;
        min_u = min_u.min(u);
        min_v = min_v.min(v);
        max_u = max_u.max(u);
        max_v = max_v.max(v);
    }
    let tiles_x = mask.width.div_ceil(256);
    let tiles_y = mask.height.div_ceil(256);
    let margin = 2.0;
    let tx0 = ((min_u - margin).max(0.0) / 256.0).floor() as u32;
    let ty0 = ((min_v - margin).max(0.0) / 256.0).floor() as u32;
    let tx1 = (((max_u + margin).max(0.0) / 256.0).ceil() as u32).min(tiles_x);
    let ty1 = (((max_v + margin).max(0.0) / 256.0).ceil() as u32).min(tiles_y);
    if tx1 <= tx0 || ty1 <= ty0 {
        return None;
    }
    Some((tx0, ty0, tx1, ty1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adjustment::BasicAdjustment;
    use crate::blend::BlendMode;
    use crate::frame::{LayerDesc, LayerTransform, TileData};

    struct PlanSource(Vec<LayerDesc>);

    impl FrameSource for PlanSource {
        fn layer_count(&self) -> usize {
            self.0.len()
        }

        fn layer(&self, index: usize) -> LayerDesc {
            self.0[index]
        }

        fn tile(&self, _layer: usize, _lod: u32, _tx: u32, _ty: u32) -> Option<TileData<'_>> {
            None
        }
    }

    fn base_desc(uid: u64) -> LayerDesc {
        LayerDesc {
            uid,
            width: 32,
            height: 32,
            opacity: 255,
            blend: BlendMode::Normal,
            adjustment: BasicAdjustment::NONE,
            transform: LayerTransform::IDENTITY,
            visible: true,
            mask: None,
            clipping_mask: false,
        }
    }

    #[test]
    fn hidden_base_hides_clipped_children_and_orphan_renders_unclipped() {
        let mut orphan = base_desc(1);
        orphan.clipping_mask = true;

        let mut hidden_base = base_desc(2);
        hidden_base.visible = false;

        let mut skipped_child = base_desc(3);
        skipped_child.clipping_mask = true;

        let visible_base = base_desc(4);

        let mut child_a = base_desc(5);
        child_a.clipping_mask = true;

        let mut child_b = base_desc(6);
        child_b.clipping_mask = true;

        let top = base_desc(7);

        let source = PlanSource(vec![
            orphan,
            hidden_base,
            skipped_child,
            visible_base,
            child_a,
            child_b,
            top,
        ]);
        let plan = resolve_clip_plan(&source);
        assert!(!plan[0].skip && !plan[0].clipped_to_base);
        assert!(plan[1].skip && !plan[1].record_base_alpha);
        assert!(plan[2].skip && plan[2].clip_base_index == Some(1));
        assert!(!plan[3].skip && plan[3].record_base_alpha && !plan[3].clipped_to_base);
        assert!(!plan[4].skip && plan[4].clipped_to_base && plan[4].clip_base_index == Some(3));
        assert!(!plan[5].skip && plan[5].clipped_to_base && plan[5].clip_base_index == Some(3));
        assert!(!plan[6].skip && !plan[6].clipped_to_base && !plan[6].record_base_alpha);

        assert_eq!(safe_below_cache_active(&plan, 0), 0);
        assert_eq!(safe_below_cache_active(&plan, 3), 3);
        assert_eq!(safe_below_cache_active(&plan, 4), 3);
        assert_eq!(safe_below_cache_active(&plan, 5), 3);
        assert_eq!(safe_below_cache_active(&plan, 6), 6);
    }

    #[test]
    fn uniform_hide_all_mask_on_base_hides_clipped_children() {
        let mut base = base_desc(1);
        base.mask = Some(GpuLayerMask {
            enabled: true,
            inverted: false,
            default_value: 0,
            width: 32,
            height: 32,
            transform: LayerTransform::IDENTITY,
            is_uniform: true,
        });
        let mut child = base_desc(2);
        child.clipping_mask = true;
        let source = PlanSource(vec![base, child]);
        let plan = resolve_clip_plan(&source);
        assert!(plan[0].skip);
        assert!(plan[1].skip);
    }

    #[test]
    fn zero_opacity_clipped_child_preserves_clip_base_for_later_siblings() {
        let viewport = Viewport {
            texture_width: 8,
            texture_height: 8,
            document_width: 8,
            document_height: 8,
            page_x: 0.0,
            page_y: 0.0,
            page_width: 8.0,
            page_height: 8.0,
        };
        let mut frame = crate::frame::tests::TestFrame::new(viewport);
        let fill = |layer: &mut crate::frame::tests::TestLayer, rgba: [u8; 4]| {
            for tile in layer.tiles.iter_mut().flatten() {
                for px in tile.pixels.as_chunks_mut::<4>().0 {
                    *px = rgba;
                }
            }
        };

        let base = frame.push(
            crate::frame::tests::test_layer_desc(1, 8, 8, BlendMode::Normal, 255),
            1,
            1,
        );
        fill(base, [255, 0, 0, 255]);

        let mid = frame.push(
            crate::frame::tests::test_layer_desc(2, 8, 8, BlendMode::Normal, 0),
            1,
            1,
        );
        mid.desc.clipping_mask = true;
        fill(mid, [0, 255, 0, 255]);

        let top = frame.push(
            crate::frame::tests::test_layer_desc(3, 8, 8, BlendMode::Normal, 255),
            1,
            1,
        );
        top.desc.clipping_mask = true;
        fill(top, [0, 0, 255, 255]);

        let plan = resolve_clip_plan(&frame);
        assert!(plan[0].record_base_alpha);
        assert!(plan[1].skip && plan[1].clipped_to_base && plan[1].clip_base_index == Some(0));
        assert!(!plan[2].skip && plan[2].clipped_to_base && plan[2].clip_base_index == Some(0));

        let rendered = crate::reference::render(&frame, viewport);
        assert_eq!(&rendered[..4], &[0, 0, 255, 255]);
    }
}
