//! The paper-preview maths: how big the page is on screen and where the
//! document lands on it.

/// The left preview column's inner limits.
const MAX_PREVIEW_W: f32 = 580.0;
const MAX_PREVIEW_H: f32 = 440.0;
const MM_PER_INCH: f64 = 25.4;
const TARGET_PRINT_DPI: f64 = 300.0;

/// The paper preview in pixels plus the document's physical millimetres.
#[derive(Clone, Copy)]
pub(super) struct PagePreview {
    pub(super) page_w: f32,
    pub(super) page_h: f32,
    pub(super) page_mm: (f64, f64),
    pub(super) mm_to_px: f64,
    pub(super) doc_px_w: f32,
    pub(super) doc_px_h: f32,
    pub(super) doc_x: f32,
    pub(super) doc_y: f32,
    pub(super) left_mm: f64,
    pub(super) top_mm: f64,
    pub(super) ref_w_mm: f64,
    pub(super) ref_h_mm: f64,
    pub(super) effective_scale_percent: u32,
    pub(super) width_mm: f64,
    pub(super) height_mm: f64,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn page_preview(
    page_mm: (f64, f64),
    doc_px: (u32, u32),
    margins: f64,
    center: bool,
    left_offset_mm: f64,
    top_offset_mm: f64,
    scale_to_fit: bool,
    scale: u32,
) -> PagePreview {
    let (doc_w, doc_h) = (f64::from(doc_px.0.max(1)), f64::from(doc_px.1.max(1)));
    let page_h = MAX_PREVIEW_H;
    let natural_w = page_h * (page_mm.0 as f32) / (page_mm.1 as f32);
    let fit = (MAX_PREVIEW_W / natural_w).min(1.0);
    let page_h = page_h * fit;
    let page_w = natural_w * fit;
    let mm_to_px = f64::from(page_h) / page_mm.1;
    let available_w = (page_mm.0 - 2.0 * margins).max(0.1);
    let available_h = (page_mm.1 - 2.0 * margins).max(0.1);
    let ref_w_mm = doc_w / TARGET_PRINT_DPI * MM_PER_INCH;
    let ref_h_mm = doc_h / TARGET_PRINT_DPI * MM_PER_INCH;
    let (width_mm, height_mm, effective_scale_percent) = if scale_to_fit {
        let fit_mm_per_px = (available_w / doc_w).min(available_h / doc_h);
        let w = doc_w * fit_mm_per_px;
        let h = doc_h * fit_mm_per_px;
        let pct = ((w / ref_w_mm) * 100.0).round().clamp(1.0, 1000.0) as u32;
        (w, h, pct)
    } else {
        let clamped = scale.clamp(1, 1000);
        let factor = f64::from(clamped) / 100.0;
        (ref_w_mm * factor, ref_h_mm * factor, clamped)
    };
    let doc_px_w = ((width_mm * mm_to_px) as f32).max(1.0);
    let doc_px_h = ((height_mm * mm_to_px) as f32).max(1.0);
    let (left_mm, top_mm) = if center {
        ((page_mm.0 - width_mm) / 2.0, (page_mm.1 - height_mm) / 2.0)
    } else {
        (left_offset_mm, top_offset_mm)
    };
    let doc_x = (left_mm * mm_to_px) as f32;
    let doc_y = (top_mm * mm_to_px) as f32;
    PagePreview {
        page_w,
        page_h,
        page_mm,
        mm_to_px,
        doc_px_w,
        doc_px_h,
        doc_x,
        doc_y,
        left_mm,
        top_mm,
        ref_w_mm,
        ref_h_mm,
        effective_scale_percent,
        width_mm,
        height_mm,
    }
}

#[cfg(test)]
mod tests {
    use super::page_preview;

    #[test]
    fn the_fit_uses_the_binding_axis_and_keeps_the_ratio() {
        let p = page_preview((210.0, 297.0), (800, 600), 5.0, false, 5.0, 5.0, true, 100);
        assert_eq!(p.page_h, 440.0);
        let mm_to_px = 440.0 / 297.0;
        assert!((f64::from(p.doc_px_w) - 200.0 * mm_to_px).abs() < 1e-3);
        assert!((p.doc_px_h / p.doc_px_w - 600.0 / 800.0).abs() < 1e-4);
        assert!((f64::from(p.doc_x) - 5.0 * mm_to_px).abs() < 1e-4);
        assert!((f64::from(p.doc_y) - 5.0 * mm_to_px).abs() < 1e-4);
    }

    #[test]
    fn scale_100_percent_uses_physical_300_ppi_dimensions() {
        let p = page_preview((210.0, 297.0), (800, 600), 5.0, true, 5.0, 5.0, false, 100);
        assert!((p.width_mm - 800.0 / 300.0 * 25.4).abs() < 1e-4);
        assert!((p.height_mm - 600.0 / 300.0 * 25.4).abs() < 1e-4);
        let double = page_preview((210.0, 297.0), (800, 600), 5.0, true, 5.0, 5.0, false, 200);
        assert!((double.width_mm - p.width_mm * 2.0).abs() < 1e-4);
    }

    #[test]
    fn a_tall_document_is_limited_by_height_and_centering_splits_the_rest() {
        let p = page_preview((210.0, 297.0), (200, 800), 5.0, true, 5.0, 5.0, true, 100);
        assert!((p.height_mm - 287.0).abs() < 1e-6);
        assert!(
            (f64::from(p.doc_x) - (f64::from(p.page_w) - f64::from(p.doc_px_w)) / 2.0).abs() < 1e-3
        );
        assert!(p.doc_x > 5.0);
    }

    #[test]
    fn landscape_exchanges_the_axes_and_legal_landscape_fits_limits() {
        let portrait = page_preview((210.0, 297.0), (800, 600), 5.0, true, 5.0, 5.0, true, 100);
        let landscape = page_preview((297.0, 210.0), (800, 600), 5.0, true, 5.0, 5.0, true, 100);
        assert!(landscape.page_w > portrait.page_w);
        let legal = page_preview((355.6, 215.9), (800, 600), 5.0, true, 5.0, 5.0, true, 100);
        assert!(legal.page_w <= 580.0, "page width {}", legal.page_w);
        assert!(legal.page_h <= 440.0, "page height {}", legal.page_h);
    }

    #[test]
    fn a4_scale_to_fit_reports_the_true_physical_size() {
        let p = page_preview((210.0, 297.0), (800, 600), 5.0, true, 5.0, 5.0, true, 100);
        let ppi = super::super::quality::effective_ppi((800.0, 600.0), (p.width_mm, p.height_mm));
        assert_eq!(ppi, 102);
        assert_eq!(p.effective_scale_percent, 295);
    }
}
