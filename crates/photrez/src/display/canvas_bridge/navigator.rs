use super::*;

#[derive(Clone, Copy, Debug)]
pub(crate) struct NavigatorLayout {
    pub scale: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub width: f32,
    pub height: f32,
}

/// The Navigator's thumbnail box, centred in
/// that box regardless of the document aspect.
pub(crate) fn navigator_layout(doc_w: f32, doc_h: f32) -> Option<NavigatorLayout> {
    if !doc_w.is_finite() || !doc_h.is_finite() || doc_w <= 0. || doc_h <= 0. {
        return None;
    }
    let scale = (NAV_BOX_W / doc_w).min(NAV_BOX_H / doc_h);
    let width = doc_w * scale;
    let height = doc_h * scale;
    Some(NavigatorLayout {
        scale,
        offset_x: (NAV_BOX_W - width) / 2.,
        offset_y: (NAV_BOX_H - height) / 2.,
        width,
        height,
    })
}

/// Horizontal origin of the centred thumbnail box, shared by paint and clicks.
pub(crate) fn navigator_origin_x(bounds: Bounds<Pixels>) -> f32 {
    f32::from(bounds.origin.x) + (f32::from(bounds.size.width) - NAV_BOX_W) / 2.0
}

/// A bounded, mip-sampled Navigator thumbnail; display-only, not document truth.
pub(crate) struct NavigatorPreview {
    pub(crate) doc_id: String,
    pub(crate) image: Arc<RenderImage>,
}

/// A rectangle in preview-box coordinates: `(x, y, width, height)`.
type NavRect = (f32, f32, f32, f32);

/// The viewport rectangle in thumbnail pixels.
///
/// It is deliberately not clamped to the document. At a zoom that shows more
/// than the page, the frame is wider and taller than the thumbnail, and the
/// preview cuts it. Clamping to the page collapses the indicator onto the page
/// border, which reads as a frame around the artboard instead of a viewport.
pub(crate) fn navigator_viewport_frame(
    camera: Camera,
    viewport: (f32, f32),
    layout: &NavigatorLayout,
) -> Option<NavRect> {
    if !(camera.zoom.is_finite()) || camera.zoom <= 0. {
        return None;
    }
    let width = viewport.0 / camera.zoom * layout.scale;
    let height = viewport.1 / camera.zoom * layout.scale;
    if !(width.is_finite()) || !(height.is_finite()) || width <= 0. || height <= 0. {
        return None;
    }
    Some((
        layout.offset_x + -camera.x / camera.zoom * layout.scale,
        layout.offset_y + -camera.y / camera.zoom * layout.scale,
        width,
        height,
    ))
}

/// What the indicator actually paints inside a preview box: the soft fill over
/// the part that survives the cut, then each edge only where it was not cut.
///
/// The preview box clips its content, so an edge that falls outside
/// the preview disappears. Redrawing it along the clip line would put two
/// horizontal rules across the thumbnail that do not belong there.
/// Rectangles are `(x, y, width, height)`; edges come back 1 px thick.
pub(crate) fn navigator_indicator_paint(
    frame: NavRect,
    box_rect: NavRect,
) -> (Option<NavRect>, Vec<NavRect>) {
    let (fx, fy, fw, fh) = frame;
    let (bx, by, bw, bh) = box_rect;
    let left = fx.max(bx);
    let top = fy.max(by);
    let right = (fx + fw).min(bx + bw);
    let bottom = (fy + fh).min(by + bh);
    if right <= left || bottom <= top {
        return (None, Vec::new());
    }
    let fill = Some((left, top, right - left, bottom - top));
    let mut edges = Vec::new();
    if fx >= bx && fx + 1. <= right {
        edges.push((fx, top, 1., bottom - top));
    }
    let fr = fx + fw;
    if fr > left && fr <= bx + bw {
        edges.push((fr - 1., top, 1., bottom - top));
    }
    if fy >= by && fy + 1. <= bottom {
        edges.push((left, fy, right - left, 1.));
    }
    let fb = fy + fh;
    if fb > top && fb <= by + bh {
        edges.push((left, fb - 1., right - left, 1.));
    }
    (fill, edges)
}

/// The Navigator pane: the composited page scaled into its 208x88 box plus the
/// accent viewport frame. `None` for `canvas_image` draws just the panel.
pub(crate) fn navigator_element(
    canvas_image: Option<&CanvasImage>,
    preview: Option<&NavigatorPreview>,
    camera: Option<Camera>,
    main_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    navigator_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
) -> impl IntoElement {
    let images: Vec<(TileRect, Arc<RenderImage>)> =
        canvas_image.map(super::base_images).unwrap_or_default();
    let doc_size = canvas_image.map(|canvas| (canvas.width as f32, canvas.height as f32));
    // The paint closure must be 'static: keep only the preview's image handle.
    let preview_image = preview.map(|preview| Arc::clone(&preview.image));
    canvas(
        move |bounds, _window, _cx| {
            navigator_bounds.set(Some(bounds));
            bounds
        },
        move |bounds, _paint_bounds, window, _cx| {
            let Some((doc_w, doc_h)) = doc_size else {
                return;
            };
            let Some(layout) = navigator_layout(doc_w, doc_h) else {
                return;
            };
            let origin_x = navigator_origin_x(bounds);
            // Vertically only the top pads, so the 16px stays there.
            let origin_y = f32::from(bounds.origin.y) + NAV_PAD;
            let thumb_x = origin_x + layout.offset_x;
            let thumb_y = origin_y + layout.offset_y;
            if let Some(preview_image) = &preview_image {
                let destination = Bounds {
                    origin: point(px(thumb_x), px(thumb_y)),
                    size: size(px(layout.width), px(layout.height)),
                };
                let _ = window.paint_image(
                    destination,
                    destination,
                    Corners::default(),
                    Arc::clone(preview_image),
                    0,
                    false,
                );
            } else {
                for (rect, image) in &images {
                    let Some((left, top, tile_w, tile_h)) = tile_destination(
                        thumb_x,
                        thumb_y,
                        layout.width,
                        layout.height,
                        doc_w,
                        doc_h,
                        *rect,
                        1.,
                    ) else {
                        continue;
                    };
                    let tile_bounds = Bounds {
                        origin: point(px(left), px(top)),
                        size: size(px(tile_w), px(tile_h)),
                    };
                    let _ = window.paint_image(
                        bounds,
                        tile_bounds,
                        Corners::default(),
                        Arc::clone(image),
                        0,
                        false,
                    );
                }
            }
            let Some(main) = main_bounds.get() else {
                return;
            };
            let viewport_w: f32 = main.size.width.into();
            let viewport_h: f32 = main.size.height.into();
            let Some(camera) = camera.or_else(|| Camera::fit(viewport_w, viewport_h, doc_w, doc_h))
            else {
                return;
            };
            let Some(frame) = navigator_viewport_frame(camera, (viewport_w, viewport_h), &layout)
            else {
                return;
            };
            let (soft, edges) = navigator_indicator_paint(frame, (0., 0., NAV_BOX_W, NAV_BOX_H));
            let place = |rect: NavRect| Bounds {
                origin: point(px(origin_x + rect.0), px(origin_y + rect.1)),
                size: size(px(rect.2), px(rect.3)),
            };
            if let Some(soft) = soft {
                window.paint_quad(fill(place(soft), color::TOOL_MARK_08));
            }
            for edge in edges {
                window.paint_quad(fill(place(edge), color::TOOL_MARK));
            }
        },
    )
    .w_full()
    .h(px(NAV_H - NAV_HEADER_H - 1.0))
    // The navigator body is the panel tone (30,30,30 in
    // `shell-navigator.png`), not the canvas tone; the dock shows no canvas
    // surface here.
    .bg(color::PANEL)
}

/// 16px padding around the Navigator canvas.
pub(crate) const NAV_PAD: f32 = 16.;
/// The thumbnail box inside that padding. The navigator canvas clips to this
/// rect, and the viewport indicator is cut by it rather than by the document.
pub(crate) const NAV_BOX_W: f32 = 208.;
pub(crate) const NAV_BOX_H: f32 = 88.;
const NAV_H: f32 = 185.;
const NAV_HEADER_H: f32 = 38.;

/// Category of a smart alignment or equal-spacing guide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmartGuideKind {
    Canvas,
    Layer,
    Gap,
}

/// Typed smart guide segment in document space.
#[derive(Clone, Debug, PartialEq)]
pub struct SmartGuide {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub kind: SmartGuideKind,
    pub is_dashed: bool,
    pub label: Option<String>,
}

impl SmartGuide {
    pub fn axis(vertical: bool, position: f64, kind: SmartGuideKind) -> Self {
        let span = f64::from(super::MAX_CANVAS_DIM) * 4.0;
        if vertical {
            Self {
                x1: position,
                y1: -span,
                x2: position,
                y2: span,
                kind,
                is_dashed: true,
                label: None,
            }
        } else {
            Self {
                x1: -span,
                y1: position,
                x2: span,
                y2: position,
                kind,
                is_dashed: true,
                label: None,
            }
        }
    }

    pub fn is_vertical(&self) -> bool {
        (self.x1 - self.x2).abs() < 1e-6
    }

    pub fn is_horizontal(&self) -> bool {
        (self.y1 - self.y2).abs() < 1e-6
    }

    #[cfg(test)]
    pub fn axis_position(&self) -> (bool, f64) {
        if self.is_vertical() {
            (true, self.x1)
        } else {
            (false, self.y1)
        }
    }
}

/// Crop geometry uses document space; its shield is clipped to the viewport.
#[derive(Clone, Default)]
pub(crate) struct CanvasOverlay {
    /// The committed or live pixel selection, painted as
    /// double-stroke marching ants (the ellipse shape draws a dashed ellipse).
    pub selection: Option<SelectionOverlay>,
    /// The rotate-cursor sprite following the pointer during Crop or Selection
    /// rotation.
    pub rotate_cursor: Option<RotateCursorOverlay>,
    /// Crop frame `(x, y, width, height)`.
    pub crop: Option<(f64, f64, f64, f64)>,
    /// Modern drag-create outline in absolute window coordinates.
    pub crop_create_preview: Option<(f64, f64, f64, f64)>,
    /// Classic Crop frame rotation; Modern keeps its frame axis-aligned.
    pub crop_rotation: f64,
    /// Fill style for the area outside the crop frame.
    pub crop_delete_pixels: bool,
    /// Composition guides drawn inside the crop frame.
    pub crop_guides: crate::crop_geometry::CropGuides,
    /// A viewport-sized derived image replaces the untransformed page while active.
    pub crop_preview_active: bool,
    /// The live Crop pan/rotate is applied (CPU bitmap or GPU shader).
    pub crop_transform_active: bool,
    /// Move-tool transform frame: four visual corners and eight handle points
    /// in document space.
    pub transform: Option<TransformFrame>,
    /// Mode B (interactive handles) when true; Mode A (corner brackets) when
    /// false. Only consulted while `transform` is present.
    pub transform_controls: bool,
    /// Typed smart-guide lines rendered over the canvas.
    pub guides: Vec<SmartGuide>,
    /// Move-tool layer marquee `(x, y, width, height)` in document space.
    pub move_marquee: Option<(f64, f64, f64, f64)>,
    /// Move-tool hover outline as document-space corners (TL, TR, BR, BL).
    pub hover_highlight: Option<[[f64; 2]; 4]>,
    /// Brush/eraser ring painted at the pointer (screen-visible cursor).
    pub brush_cursor: Option<BrushCursor>,
    /// Painted tool icon when the OS has no native tool cursor.
    pub tool_cursor: Option<ToolCursorOverlay>,
    /// Live gradient drag line while the Gradient tool is drawing.
    pub gradient_line: Option<GradientLine>,
    /// Live Shape drag preview: the rasterized shape and where it paints.
    pub shape_preview: Option<ShapePreview>,
    /// Live Area Text drag box `(x, y, width, height)` in document space.
    pub text_box_preview: Option<(f64, f64, f64, f64)>,
    /// Live cross-document drop footprint `(x, y, width, height)` in target document space.
    pub cross_doc_drop_preview: Option<(f64, f64, f64, f64)>,
}

/// What the cached Shape drag preview was built from.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShapePreviewKey {
    pub document_id: String,
    pub rect: (f64, f64, f64, f64),
    pub params: photrez_core::document::layer_params::ShapeParams,
    /// Display scale the bitmap was rasterized at; painting stretches it back.
    pub scale: f64,
    pub flip_h: bool,
    pub flip_v: bool,
}

/// The in-progress Shape drag: its document rect and the rasterized image.
#[derive(Clone)]
pub(crate) struct ShapePreview {
    pub rect: (f64, f64, f64, f64),
    pub image: Arc<RenderImage>,
}

/// The gradient line and endpoint handles shown while a
/// gradient drag is in progress.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GradientLine {
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub radial: bool,
}

/// The brush ring in window space, ready for the paint call. A view of its
/// own repaints it without rebuilding the shell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BrushRing {
    pub center: [f32; 2],
    pub radii: [f32; 2],
    pub rotation: f32,
    pub crosshair: bool,
}

/// Painted tool icon when native cursors are unavailable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolCursorOverlay {
    pub position: [f32; 2],
    pub index: u8,
}

/// The brush cursor ring: it marks the 20% alpha contour of the
/// active brush profile and follows the active layer's scale and rotation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BrushCursor {
    /// Ring centre in document space.
    pub center: [f64; 2],
    /// Ring radii in document units after the layer transform.
    pub radii: [f64; 2],
    /// Layer rotation in radians.
    pub rotation: f64,
    /// The eraser paints no centre crosshair.
    pub crosshair: bool,
}

/// One pixel selection as the display paints it, in document space. `angle`
/// rotates the rectangle about its centre (core `SelectionState.angle`);
/// `edit_mode` paints the transform chrome: the eight resize
/// handles, the rotation connector and the rotate pin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SelectionOverlay {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub ellipse: bool,
    pub angle: f64,
    pub inverted: bool,
    pub edit_mode: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TransformFrame {
    pub corners: [[f64; 2]; 4],
    pub handles: [[f64; 2]; 8],
    /// Per-handle paint flags in `handles` order, so an active resize can keep
    /// only the handle it drags.
    pub handles_visible: [bool; 8],
    /// The 20 px top rotate pin; hidden during a Move or a corner-band rotate.
    pub show_pin: bool,
}

/// The rotate-cursor sprite painted at the pointer: the
/// 32-unit white/black arrow glyph rotated by `angle` degrees. The
/// system cursor stays visible beside it until the owner rules on cursor
/// hiding (gpui exposes no hide API), so this is a disclosed difference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RotateCursorOverlay {
    /// Window-space pointer position.
    pub position: [f32; 2],
    /// Sprite angle in degrees (pointer angle about the rotation centre
    /// plus this sprite's 45-degree base tilt).
    pub angle: f32,
}
