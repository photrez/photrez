//! Brush/eraser stroke construction for the native pointer path.

use std::rc::Rc;

use photrez_core::raster::brush::engine::BrushStrokeEngine;
use photrez_core::raster::brush::tip::{BrushTip, TipSpec, build_brush_tip_data};
use photrez_core::raster::paint::raster::RasterDab;

use super::{BrushStroke, BrushTarget};

/// Build the data-resolution tip for one stroke. The diameter-space
/// diagnostic buffers are not produced: the native rasterizer reads only
/// the data-resolution mask.
pub fn build_tip(size: f64, hardness: f64, color: [u8; 4]) -> BrushTip {
    build_brush_tip_data(&TipSpec::new(
        size,
        hardness,
        [color[0], color[1], color[2]],
    ))
}

/// Start a stroke with its first dab at the pointer-down point. The tip is
/// supplied by the caller so a settings-keyed cache can own the build.
pub fn begin_stroke(
    target: BrushTarget,
    x: f64,
    y: f64,
    size: f64,
    eraser: bool,
    dab_alpha: f64,
    tip: Rc<BrushTip>,
) -> BrushStroke {
    let mut engine = BrushStrokeEngine::new(size);
    engine.begin(x, y);
    assemble(
        target,
        engine,
        vec![RasterDab {
            x,
            y,
            alpha: dab_alpha,
        }],
        (x, y),
        tip,
        eraser,
        dab_alpha,
    )
}

/// Continue from `anchor` without re-stamping it, then interpolate on update.
pub fn begin_continuation(
    target: BrushTarget,
    anchor: (f64, f64),
    size: f64,
    eraser: bool,
    dab_alpha: f64,
    tip: Rc<BrushTip>,
) -> BrushStroke {
    let mut engine = BrushStrokeEngine::new(size);
    engine.begin(anchor.0, anchor.1);
    assemble(target, engine, Vec::new(), anchor, tip, eraser, dab_alpha)
}

fn assemble(
    target: BrushTarget,
    engine: BrushStrokeEngine,
    dabs: Vec<RasterDab>,
    last: (f64, f64),
    tip: Rc<BrushTip>,
    eraser: bool,
    dab_alpha: f64,
) -> BrushStroke {
    let (target_width, target_height) = (target.width, target.height);
    BrushStroke {
        target,
        engine,
        dabs,
        buffer: photrez_core::raster::brush::stroke_buffer::ActiveStrokeBuffer::new(
            target_width,
            target_height,
        ),
        rasterized: 0,
        tip,
        eraser,
        dab_alpha,
        last,
    }
}
