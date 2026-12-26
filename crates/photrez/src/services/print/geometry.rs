use super::PrintError;

#[cfg(test)]
pub(crate) const PPI: f64 = 96.0;
pub(crate) const MM_PER_INCH: f64 = 25.4;

#[cfg(test)]
pub(crate) fn mm_to_unit(mm: f64, unit: &str) -> f64 {
    match unit {
        "mm" => mm,
        "cm" => mm / 10.0,
        "in" => mm / MM_PER_INCH,
        "px" => mm / MM_PER_INCH * PPI,
        _ => mm,
    }
}

#[cfg(test)]
pub(crate) fn unit_to_mm(value: f64, unit: &str) -> f64 {
    match unit {
        "mm" => value,
        "cm" => value * 10.0,
        "in" => value * MM_PER_INCH,
        "px" => value / PPI * MM_PER_INCH,
        _ => value,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PrintRect {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) width: i32,
    pub(super) height: i32,
}

pub(super) fn printable_rect(
    paper_width_mm: f64,
    paper_height_mm: f64,
    dpi_x: f64,
    dpi_y: f64,
    hardware_offset_x: i32,
    hardware_offset_y: i32,
    margins_mm: [f64; 4],
) -> Result<PrintRect, PrintError> {
    let page_width = mm_to_pixels(paper_width_mm, dpi_x)?;
    let page_height = mm_to_pixels(paper_height_mm, dpi_y)?;
    let left = mm_to_pixels(margins_mm[0], dpi_x)?;
    let right = mm_to_pixels(margins_mm[1], dpi_x)?;
    let top = mm_to_pixels(margins_mm[2], dpi_y)?;
    let bottom = mm_to_pixels(margins_mm[3], dpi_y)?;
    let width = page_width
        .checked_sub(left)
        .and_then(|width| width.checked_sub(right))
        .ok_or_else(|| PrintError::resource_limit("Print width overflow"))?;
    let height = page_height
        .checked_sub(top)
        .and_then(|height| height.checked_sub(bottom))
        .ok_or_else(|| PrintError::resource_limit("Print height overflow"))?;

    if width <= 0 || height <= 0 {
        return Err(PrintError::validation(
            "Print margins leave no printable page area",
        ));
    }

    Ok(PrintRect {
        // The GDI origin already sits at the hardware offset; subtract it.
        x: left.saturating_sub(hardware_offset_x),
        y: top.saturating_sub(hardware_offset_y),
        width,
        height,
    })
}

#[cfg(test)]
pub(super) fn fit_dimensions(
    source_width: u32,
    source_height: u32,
    area_width: i32,
    area_height: i32,
) -> Result<(i32, i32), PrintError> {
    if source_width == 0 || source_height == 0 || area_width <= 0 || area_height <= 0 {
        return Err(PrintError::validation(
            "Print image dimensions must be positive",
        ));
    }

    if i64::from(source_width) == i64::from(area_width)
        && i64::from(source_height) == i64::from(area_height)
    {
        return Ok((area_width, area_height));
    }

    let scale = (area_width as f64 / f64::from(source_width))
        .min(area_height as f64 / f64::from(source_height));
    let width = (f64::from(source_width) * scale) as i32;
    let height = (f64::from(source_height) * scale) as i32;
    if width <= 0 || height <= 0 {
        return Err(PrintError::validation(
            "Print image cannot fit the printable area",
        ));
    }
    Ok((width, height))
}

pub(crate) const TARGET_PRINT_DPI: f64 = 300.0;

pub(super) struct PlacementInput {
    pub(super) source_width: u32,
    pub(super) source_height: u32,
    pub(super) area: PrintRect,
    pub(super) dpi_x: f64,
    pub(super) dpi_y: f64,
    pub(super) hardware_offset_x: i32,
    pub(super) hardware_offset_y: i32,
    pub(super) center_on_page: bool,
    pub(super) left_offset_mm: f64,
    pub(super) top_offset_mm: f64,
    pub(super) scale_to_fit: bool,
    pub(super) scale_percent: u32,
}

/// The document rect: fitted or scaled at 300 PPI physical size, then centered or offset.
pub(super) fn placement(input: &PlacementInput) -> Result<PrintRect, PrintError> {
    if input.source_width == 0
        || input.source_height == 0
        || input.area.width <= 0
        || input.area.height <= 0
        || !input.dpi_x.is_finite()
        || !input.dpi_y.is_finite()
        || input.dpi_x <= 0.0
        || input.dpi_y <= 0.0
    {
        return Err(PrintError::validation(
            "Print image dimensions or printer DPI must be positive",
        ));
    }
    let (width, height) = if input.scale_to_fit {
        let area_w_mm = f64::from(input.area.width) / input.dpi_x * MM_PER_INCH;
        let area_h_mm = f64::from(input.area.height) / input.dpi_y * MM_PER_INCH;
        let mm_per_px = (area_w_mm / f64::from(input.source_width))
            .min(area_h_mm / f64::from(input.source_height));
        let w = mm_to_pixels(f64::from(input.source_width) * mm_per_px, input.dpi_x)?.max(1);
        let h = mm_to_pixels(f64::from(input.source_height) * mm_per_px, input.dpi_y)?.max(1);
        (w, h)
    } else {
        let factor = f64::from(input.scale_percent.clamp(1, 1000)) / 100.0;
        let ref_w_mm = f64::from(input.source_width) / TARGET_PRINT_DPI * MM_PER_INCH;
        let ref_h_mm = f64::from(input.source_height) / TARGET_PRINT_DPI * MM_PER_INCH;
        let w = mm_to_pixels(ref_w_mm * factor, input.dpi_x)?.max(1);
        let h = mm_to_pixels(ref_h_mm * factor, input.dpi_y)?.max(1);
        (w, h)
    };
    let (x, y) = if input.center_on_page {
        (
            input.area.x + (input.area.width - width) / 2,
            input.area.y + (input.area.height - height) / 2,
        )
    } else {
        let left_px = signed_mm_to_pixels(input.left_offset_mm, input.dpi_x)?;
        let top_px = signed_mm_to_pixels(input.top_offset_mm, input.dpi_y)?;
        (
            left_px.saturating_sub(input.hardware_offset_x),
            top_px.saturating_sub(input.hardware_offset_y),
        )
    };
    Ok(PrintRect {
        x,
        y,
        width,
        height,
    })
}

fn signed_mm_to_pixels(mm: f64, dpi: f64) -> Result<i32, PrintError> {
    if !mm.is_finite() || !dpi.is_finite() || dpi <= 0.0 {
        return Err(PrintError::validation(
            "Invalid print offset or printer DPI",
        ));
    }
    let pixels = (mm / MM_PER_INCH * dpi).round();
    if pixels < f64::from(i32::MIN) || pixels > f64::from(i32::MAX) {
        return Err(PrintError::resource_limit(
            "Print offset exceeds GDI limits",
        ));
    }
    Ok(pixels as i32)
}

fn mm_to_pixels(mm: f64, dpi: f64) -> Result<i32, PrintError> {
    if !mm.is_finite() || mm < 0.0 || !dpi.is_finite() || dpi <= 0.0 {
        return Err(PrintError::validation(
            "Invalid print dimensions or printer DPI",
        ));
    }
    let pixels = (mm / MM_PER_INCH * dpi).round();
    if pixels > f64::from(i32::MAX) {
        return Err(PrintError::resource_limit(
            "Print dimensions exceed GDI limits",
        ));
    }
    Ok(pixels as i32)
}

#[cfg(test)]
mod tests {
    use super::{
        PlacementInput, PrintRect, fit_dimensions, mm_to_unit, placement, printable_rect,
        unit_to_mm,
    };

    #[test]
    fn physical_units_round_trip() {
        for unit in ["mm", "cm", "in", "px"] {
            let mm = 25.4;
            assert!((unit_to_mm(mm_to_unit(mm, unit), unit) - mm).abs() < 0.001);
        }
        assert_eq!(mm_to_unit(42.0, "unknown"), 42.0);
        assert_eq!(unit_to_mm(42.0, "unknown"), 42.0);
    }

    /// The print-geometry expectations, kept as an independent comparison
    /// table: exact conversion anchors, zero/negative identity, and the
    /// large-value case.
    #[test]
    fn legacy_unit_conversion_cases_match() {
        assert!((mm_to_unit(25.4, "in") - 1.0).abs() < 0.001);
        assert!((mm_to_unit(10.0, "cm") - 1.0).abs() < 0.001);
        assert!((mm_to_unit(1.0, "mm") - 1.0).abs() < 0.001);
        assert!((mm_to_unit(25.4, "px") - 96.0).abs() < 0.001);
        assert!((unit_to_mm(1.0, "in") - 25.4).abs() < 0.001);
        assert!((unit_to_mm(1.0, "cm") - 10.0).abs() < 0.001);
        assert!((unit_to_mm(96.0, "px") - 25.4).abs() < 0.001);

        for mm in [0.0, 1.0, 25.4, 100.0, 297.0, 1000.0] {
            for unit in ["mm", "cm", "in", "px"] {
                let back = unit_to_mm(mm_to_unit(mm, unit), unit);
                assert!((mm - back).abs() < 0.001, "{mm} mm via {unit}");
            }
        }

        assert_eq!(mm_to_unit(0.0, "px"), 0.0);
        assert!((mm_to_unit(-25.4, "in") + 1.0).abs() < 0.001);
        assert!((unit_to_mm(-1.0, "in") + 25.4).abs() < 0.001);

        let huge = 1_000_000.0;
        assert!((mm_to_unit(huge, "cm") - huge / 10.0).abs() < 0.001);
        assert!((unit_to_mm(mm_to_unit(huge, "cm"), "cm") - huge).abs() < 0.1);
        assert!((unit_to_mm(300.0, "px") - 300.0 / 96.0 * 25.4).abs() < 0.001);
    }

    #[test]
    fn printable_area_subtracts_the_hardware_offset_and_each_margin() {
        let rect = printable_rect(210.0, 297.0, 96.0, 96.0, 10, 20, [3.0, 4.0, 5.0, 6.0])
            .expect("valid printable area");
        assert_eq!((rect.x, rect.y), (1, -1));
        assert_eq!((rect.width, rect.height), (768, 1081));
    }

    #[test]
    fn placement_centers_or_uses_explicit_offsets() {
        let area = PrintRect {
            x: 10,
            y: 20,
            width: 400,
            height: 300,
        };
        let centered = placement(&PlacementInput {
            source_width: 100,
            source_height: 50,
            area,
            dpi_x: 300.0,
            dpi_y: 300.0,
            hardware_offset_x: 0,
            hardware_offset_y: 0,
            center_on_page: true,
            left_offset_mm: 5.0,
            top_offset_mm: 5.0,
            scale_to_fit: true,
            scale_percent: 100,
        })
        .expect("centered");
        assert_eq!((centered.width, centered.height), (400, 200));
        assert_eq!((centered.x, centered.y), (10, 70));

        let offset = placement(&PlacementInput {
            source_width: 100,
            source_height: 50,
            area,
            dpi_x: 300.0,
            dpi_y: 300.0,
            hardware_offset_x: 0,
            hardware_offset_y: 0,
            center_on_page: false,
            left_offset_mm: 25.4,
            top_offset_mm: 12.7,
            scale_to_fit: true,
            scale_percent: 100,
        })
        .expect("offset");
        assert_eq!((offset.x, offset.y), (300, 150));
        assert_eq!((offset.width, offset.height), (400, 200));
    }

    #[test]
    fn placement_scales_from_physical_300_ppi_size_when_not_fitting() {
        let area = PrintRect {
            x: 0,
            y: 0,
            width: 400,
            height: 300,
        };
        let full = placement(&PlacementInput {
            source_width: 100,
            source_height: 50,
            area,
            dpi_x: 300.0,
            dpi_y: 300.0,
            hardware_offset_x: 0,
            hardware_offset_y: 0,
            center_on_page: true,
            left_offset_mm: 0.0,
            top_offset_mm: 0.0,
            scale_to_fit: true,
            scale_percent: 50,
        })
        .expect("fit");
        assert_eq!((full.width, full.height), (400, 200));
        let physical = placement(&PlacementInput {
            source_width: 100,
            source_height: 50,
            area,
            dpi_x: 300.0,
            dpi_y: 300.0,
            hardware_offset_x: 0,
            hardware_offset_y: 0,
            center_on_page: true,
            left_offset_mm: 0.0,
            top_offset_mm: 0.0,
            scale_to_fit: false,
            scale_percent: 100,
        })
        .expect("100% physical @ 300 DPI");
        assert_eq!((physical.width, physical.height), (100, 50));
        assert_eq!((physical.x, physical.y), (150, 125));
    }

    #[test]
    fn image_is_scaled_to_fit_without_changing_aspect_ratio() {
        assert_eq!(fit_dimensions(100, 50, 200, 200).expect("fit"), (200, 100));
        assert_eq!(
            fit_dimensions(100, 50, 100, 50).expect("exact fit"),
            (100, 50)
        );
    }
}
