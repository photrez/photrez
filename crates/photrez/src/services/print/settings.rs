use super::PrintError;

pub(crate) const DMPAPER_USER: i16 = 256;
pub(crate) const MAX_CUSTOM_PAPER_MM: f64 = i16::MAX as f64 / 10.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Orientation {
    #[default]
    Portrait,
    Landscape,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PrintSettings {
    pub(super) selected_printer: Option<String>,
    pub(super) copies: u32,
    pub(super) paper_index: i16,
    paper_width_mm: f64,
    paper_height_mm: f64,
    pub(super) orientation: Orientation,
    pub(super) margin_left_mm: f64,
    pub(super) margin_right_mm: f64,
    pub(super) margin_top_mm: f64,
    pub(super) margin_bottom_mm: f64,
    pub(super) center_on_page: bool,
    pub(super) left_offset_mm: f64,
    pub(super) top_offset_mm: f64,
    pub(super) scale_to_fit: bool,
    pub(super) scale_percent: u32,
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            selected_printer: None,
            copies: 1,
            paper_index: 9,
            paper_width_mm: 210.0,
            paper_height_mm: 297.0,
            orientation: Orientation::Portrait,
            margin_left_mm: 5.0,
            margin_right_mm: 5.0,
            margin_top_mm: 5.0,
            margin_bottom_mm: 5.0,
            center_on_page: true,
            left_offset_mm: 5.0,
            top_offset_mm: 5.0,
            scale_to_fit: true,
            scale_percent: 100,
        }
    }
}

impl PrintSettings {
    pub(crate) fn set_paper(&mut self, index: i16, width_mm: f64, height_mm: f64) -> (f64, f64) {
        self.paper_index = index;
        self.paper_width_mm = width_mm;
        self.paper_height_mm = height_mm;
        self.canonicalize_paper()
    }

    pub(crate) fn set_orientation(&mut self, orientation: Orientation) -> (f64, f64) {
        self.orientation = orientation;
        self.canonicalize_paper()
    }

    pub(crate) fn oriented_dimensions(&self) -> (f64, f64) {
        match self.orientation {
            Orientation::Portrait => (self.paper_width_mm, self.paper_height_mm),
            Orientation::Landscape => (self.paper_height_mm, self.paper_width_mm),
        }
    }

    #[cfg(test)]
    pub(crate) fn paper_index(&self) -> i16 {
        self.paper_index
    }

    #[cfg(test)]
    pub(crate) fn margins_mm(&self) -> [f64; 4] {
        [
            self.margin_left_mm,
            self.margin_right_mm,
            self.margin_top_mm,
            self.margin_bottom_mm,
        ]
    }

    #[cfg(test)]
    pub(crate) fn validate_for_test(&self) -> Result<(), PrintError> {
        self.validate()
    }

    pub(crate) fn set_copies(&mut self, copies: u32) {
        self.copies = copies.clamp(1, 999);
    }

    pub(crate) fn set_selected_printer(&mut self, printer: Option<String>) {
        self.selected_printer = printer;
    }

    pub(crate) fn set_offsets(&mut self, left_mm: f64, top_mm: f64) {
        if left_mm.is_finite() {
            self.left_offset_mm = left_mm;
        }
        if top_mm.is_finite() {
            self.top_offset_mm = top_mm;
        }
    }

    /// Symmetric page margins plus the dialog's placement options.
    pub(crate) fn set_layout(
        &mut self,
        margins_mm: f64,
        center_on_page: bool,
        scale_to_fit: bool,
        scale_percent: u32,
    ) {
        self.margin_left_mm = margins_mm;
        self.margin_right_mm = margins_mm;
        self.margin_top_mm = margins_mm;
        self.margin_bottom_mm = margins_mm;
        self.center_on_page = center_on_page;
        self.scale_to_fit = scale_to_fit;
        self.scale_percent = scale_percent.clamp(1, 1000);
    }

    pub(super) fn validate(&self) -> Result<(), PrintError> {
        if !self.paper_width_mm.is_finite()
            || !self.paper_height_mm.is_finite()
            || self.paper_width_mm <= 0.0
            || self.paper_height_mm <= 0.0
        {
            return Err(PrintError::validation(
                "Paper dimensions must be finite and positive",
            ));
        }
        if self.paper_index == DMPAPER_USER
            && (self.paper_width_mm > MAX_CUSTOM_PAPER_MM
                || self.paper_height_mm > MAX_CUSTOM_PAPER_MM)
        {
            return Err(PrintError::resource_limit(
                "Paper dimensions exceed the printer DEVMODE limit",
            ));
        }

        let margins = [
            self.margin_left_mm,
            self.margin_right_mm,
            self.margin_top_mm,
            self.margin_bottom_mm,
        ];
        if margins
            .iter()
            .any(|margin| !margin.is_finite() || *margin < 0.0)
        {
            return Err(PrintError::validation(
                "Print margins must be finite and non-negative",
            ));
        }
        let (paper_width_mm, paper_height_mm) = self.oriented_dimensions();
        if self.margin_left_mm + self.margin_right_mm >= paper_width_mm
            || self.margin_top_mm + self.margin_bottom_mm >= paper_height_mm
        {
            return Err(PrintError::validation(
                "Print margins leave no printable page area",
            ));
        }
        if self.copies == 0 {
            return Err(PrintError::validation("Invalid print settings"));
        }
        if self
            .selected_printer
            .as_deref()
            .is_some_and(|printer| printer.contains('\0'))
        {
            return Err(PrintError::validation(
                "Printer name contains a null character",
            ));
        }
        Ok(())
    }

    fn canonicalize_paper(&mut self) -> (f64, f64) {
        if self.paper_width_mm > self.paper_height_mm {
            std::mem::swap(&mut self.paper_width_mm, &mut self.paper_height_mm);
        }
        self.oriented_dimensions()
    }
}

#[cfg(test)]
mod tests {
    use super::{Orientation, PrintSettings};
    use crate::services::print::PrintError;

    #[test]
    fn defaults_match_the_existing_print_settings() {
        let settings = PrintSettings::default();
        assert_eq!(settings.paper_index, 9);
        assert_eq!(settings.oriented_dimensions(), (210.0, 297.0));
        assert_eq!(settings.copies, 1);
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn paper_is_canonical_and_orientation_returns_effective_dimensions() {
        let mut settings = PrintSettings::default();
        assert_eq!(settings.set_paper(256, 300.0, 200.0), (200.0, 300.0));
        assert_eq!(
            settings.set_orientation(Orientation::Portrait),
            (200.0, 300.0)
        );
        assert_eq!(
            settings.set_orientation(Orientation::Landscape),
            (300.0, 200.0)
        );
    }

    #[test]
    fn copies_are_clamped_and_zero_is_rejected_by_validation() {
        let mut settings = PrintSettings::default();
        settings.set_copies(0);
        assert_eq!(settings.copies, 1);
        let settings = PrintSettings {
            copies: 0,
            ..PrintSettings::default()
        };
        assert!(matches!(settings.validate(), Err(PrintError::Service(_))));
    }

    #[test]
    fn invalid_paper_and_margin_values_are_typed_validation_errors() {
        let settings = PrintSettings {
            paper_width_mm: f64::NAN,
            ..PrintSettings::default()
        };
        assert!(matches!(settings.validate(), Err(PrintError::Service(_))));

        let settings = PrintSettings {
            margin_left_mm: f64::INFINITY,
            ..PrintSettings::default()
        };
        assert!(matches!(settings.validate(), Err(PrintError::Service(_))));

        let settings = PrintSettings {
            margin_left_mm: 210.0,
            ..PrintSettings::default()
        };
        assert!(matches!(settings.validate(), Err(PrintError::Service(_))));
    }
}
