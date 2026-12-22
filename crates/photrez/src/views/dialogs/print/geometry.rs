//! The paper-preview maths: how big the page is on screen and where the
//! document lands on it.

/// The left preview column's inner limits.
const MAX_PREVIEW_W: f32 = 580.0;
const MAX_PREVIEW_H: f32 = 440.0;

/// The paper preview in pixels plus the document's physical millimetres.
#[derive(Clone, Copy)]
pub(super) struct PagePreview {
    pub(super) page_w: f32,
    pub(super) page_h: f32,
    pub(super) page_mm: (f64, f64),
    pub(super) doc_px_w: f32,
    pub(super) doc_px_h: f32,
    pub(super) doc_x: f32,
    pub(super) doc_y: f32,
    pub(super) fit_mm: f64,
    pub(super) width_mm: f64,
    pub(super) height_mm: f64,
}

pub(super) fn page_preview(
    page_mm: (f64, f64),
    doc_px: (u32, u32),
    margins: f64,
    center: bool,
    scale_to_fit: bool,
    scale: u32,
) -> PagePreview {
    let (doc_w, doc_h) = (f64::from(doc_px.0), f64::from(doc_px.1));
    let page_h = MAX_PREVIEW_H;
    let natural_w = page_h * (page_mm.0 as f32) / (page_mm.1 as f32);
    let fit = (MAX_PREVIEW_W / natural_w).min(1.0);
    let page_h = page_h * fit;
    let page_w = natural_w * fit;
    let mm_to_px = f64::from(page_h) / page_mm.1;
    let available_w = (page_mm.0 - 2.0 * margins).max(0.1);
    let available_h = (page_mm.1 - 2.0 * margins).max(0.1);
    let fit_mm = (available_w / doc_w).min(available_h / doc_h);
    let factor = if scale_to_fit {
        1.0
    } else {
        f64::from(scale) / 100.0
    };
    let mm_per_px = fit_mm * factor;
    let width_mm = doc_w * mm_per_px;
    let height_mm = doc_h * mm_per_px;
    let doc_px_w = ((width_mm * mm_to_px) as f32).max(8.0);
    let doc_px_h = ((height_mm * mm_to_px) as f32).max(8.0);
    let (doc_x, doc_y) = if center {
        ((page_w - doc_px_w) / 2.0, (page_h - doc_px_h) / 2.0)
    } else {
        ((margins * mm_to_px) as f32, (margins * mm_to_px) as f32)
    };
    PagePreview {
        page_w,
        page_h,
        page_mm,
        doc_px_w,
        doc_px_h,
        doc_x,
        doc_y,
        fit_mm,
        width_mm,
        height_mm,
    }
}

#[cfg(test)]
mod tests {
    use super::page_preview;

    /// The width axis binds for 800x600 on A4, in millimetres converted to px.
    #[test]
    fn the_fit_uses_the_binding_axis_and_keeps_the_ratio() {
        let p = page_preview((210.0, 297.0), (800, 600), 5.0, false, true, 100);
        assert_eq!(p.page_h, 440.0);
        let mm_to_px = 440.0 / 297.0;
        assert!((f64::from(p.doc_px_w) - 200.0 * mm_to_px).abs() < 1e-3);
        assert!((p.doc_px_h / p.doc_px_w - 600.0 / 800.0).abs() < 1e-4);
        assert!((f64::from(p.doc_x) - 5.0 * mm_to_px).abs() < 1e-4);
        assert!((f64::from(p.doc_y) - 5.0 * mm_to_px).abs() < 1e-4);
    }

    /// The physical size is documented in millimetres, not preview pixels.
    #[test]
    fn the_physical_size_is_reported_in_millimetres() {
        let p = page_preview((210.0, 297.0), (800, 600), 5.0, true, true, 100);
        assert!((p.width_mm - 200.0).abs() < 1e-6);
        assert!((p.height_mm - 150.0).abs() < 1e-6);
        let half = page_preview((210.0, 297.0), (800, 600), 5.0, true, false, 50);
        assert!((half.width_mm - 100.0).abs() < 1e-6);
        assert!((half.height_mm - 75.0).abs() < 1e-6);
        assert!((half.doc_px_w - p.doc_px_w * 0.5).abs() < 1e-3);
    }

    /// A tall document on the same paper is limited by the page height instead,
    /// and centring then splits the leftover width.
    #[test]
    fn a_tall_document_is_limited_by_height_and_centering_splits_the_rest() {
        let p = page_preview((210.0, 297.0), (200, 800), 5.0, true, true, 100);
        assert!((p.height_mm - 287.0).abs() < 1e-6);
        assert!(
            (f64::from(p.doc_x) - (f64::from(p.page_w) - f64::from(p.doc_px_w)) / 2.0).abs() < 1e-4
        );
        assert!(p.doc_x > 5.0);
    }

    /// Landscape exchanges the paper's axes, and a percentage scales the fitted
    /// size rather than replacing it.
    #[test]
    fn landscape_exchanges_the_axes_and_a_percentage_scales_the_fit() {
        let portrait = page_preview((210.0, 297.0), (800, 600), 5.0, true, true, 100);
        let landscape = page_preview((297.0, 210.0), (800, 600), 5.0, true, true, 100);
        assert!(landscape.page_w > portrait.page_w);
        let half = page_preview((210.0, 297.0), (800, 600), 5.0, true, false, 50);
        assert!((half.doc_px_w - portrait.doc_px_w * 0.5).abs() < 1e-3);
        assert!((half.doc_px_w - portrait.doc_px_w * 0.5).abs() < 1e-3);
    }

    /// Legal Landscape is wider than the column: the page scales to 580px.
    #[test]
    fn legal_landscape_fits_both_preview_limits() {
        let p = page_preview((355.6, 215.9), (800, 600), 5.0, true, true, 100);
        assert!(p.page_w <= 580.0, "page width {}", p.page_w);
        assert!(p.page_h <= 440.0, "page height {}", p.page_h);
        let ratio = p.page_w / p.page_h;
        assert!((ratio - 355.6 / 215.9).abs() < 0.01, "aspect kept: {ratio}");
    }

    /// The reported case: 800x600 on A4 at Scale to Fit is 200 x 150 mm, ~102 PPI.
    #[test]
    fn a4_scale_to_fit_reports_the_true_physical_size() {
        let p = page_preview((210.0, 297.0), (800, 600), 5.0, true, true, 100);
        let ppi = super::super::quality::effective_ppi((800.0, 600.0), (p.width_mm, p.height_mm));
        assert_eq!(ppi, 102);
        let landscape = page_preview((297.0, 210.0), (800, 600), 5.0, true, true, 100);
        assert!((landscape.height_mm - 200.0).abs() < 1e-6);
    }
}
