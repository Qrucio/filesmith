//! Reader preferences belong to the document. Never retain its decoded pages,
//! text, search terms or transient tools when the file closes.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    fit: PdfFitMode,
    rotation: u8,
    mode: PdfViewMode,
    text_size: f32,
    text_progress: Option<f32>,
    sidebar_open: bool,
    sidebar_tab: PdfSideTab,
    pan_x: f32,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            fit: PdfFitMode::Width,
            rotation: 0,
            mode: PdfViewMode::Read,
            text_size: 14.5,
            text_progress: None,
            sidebar_open: false,
            sidebar_tab: PdfSideTab::Pages,
            pan_x: 0.,
        }
    }
}

impl Preferences {
    pub(crate) fn capture(d: &Doc) -> Self {
        Self {
            fit: d.pdf_fit_mode,
            rotation: d.pdf_rotation,
            mode: d.pdf_mode,
            text_size: d.pdf_reflow_size,
            text_progress: d.pdf_reflow_progress,
            sidebar_open: d.pdf_sidebar_open,
            sidebar_tab: d.pdf_side_tab,
            pan_x: d.pdf_scroll[0],
        }
    }

    pub(crate) fn apply(&self, d: &mut Doc) {
        d.pdf_fit_mode = match self.fit {
            PdfFitMode::Custom(z) => PdfFitMode::Custom(z.clamp(0.1, 8.)),
            fit => fit,
        };
        d.pdf_rotation = self.rotation % 4;
        d.pdf_mode = self.mode;
        d.pdf_reflow_size = self.text_size.clamp(11., 24.);
        d.pdf_reflow_progress = self.text_progress.map(|p| p.clamp(0., 1.));
        d.pdf_sidebar_open = self.sidebar_open;
        d.pdf_side_tab = self.sidebar_tab;
        d.pdf_scroll[0] = self.pan_x.max(0.);
    }
}

/// Apply rotation to the worker's initial layout before requesting a raster.
/// The render key and its width must agree with the first frame of the reader.
pub(crate) fn prepare_opening_page(data: &mut crate::DocumentData, rotation: u8) {
    for (_, r) in &mut data.pages {
        *r = (*r + rotation % 4) % 4;
    }
}

pub(crate) fn opening_dimensions(
    ratio: f32,
    rotation: u8,
    size: Option<(f32, f32)>,
    fit: PdfFitMode,
    stage_w: f32,
) -> (f32, f32) {
    let ratio = if rotation % 2 == 1 {
        1. / ratio.max(0.25)
    } else {
        ratio.max(0.25)
    };
    let width = match fit {
        PdfFitMode::Custom(z) => custom_width(size, rotation, z),
        PdfFitMode::Grid(n) => grid_cell_width(stage_w, n.clamp(2, 16)),
        // The actual window height is not known on the worker. Fit width is
        // an upper bound for both fit modes, so the first page stays sharp.
        PdfFitMode::Width | PdfFitMode::Page => (stage_w - STACK_PAD_X * 2.).max(240.),
    };
    (ratio, width)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_zoom_matches_first_raster_and_clamps_pan_to_new_window() {
        let mut s = State::empty();
        let mut d = State::make_doc(1, None, "test".into(), Kind::Pdf);
        d.pdf_fit_mode = PdfFitMode::Custom(2.);
        d.pdf_scroll = [1350., 0.];
        d.pdf_rotation = 1;
        d.pdf_sidebar_open = true;
        d.pdf_side_tab = PdfSideTab::Outline;
        let saved = serde_json::to_string(&Preferences::capture(&d)).unwrap();
        let mut d = State::make_doc(2, None, "test".into(), Kind::Pdf);
        serde_json::from_str::<Preferences>(&saved)
            .unwrap()
            .apply(&mut d);
        assert_eq!(d.pdf_fit_mode, PdfFitMode::Custom(2.));
        assert!(d.pdf_sidebar_open);
        assert_eq!(d.pdf_side_tab, PdfSideTab::Outline);
        d.data.pages = vec![(1, 0)];
        prepare_opening_page(&mut d.data, d.pdf_rotation);
        assert_eq!(d.data.pages[0].1, 1);
        d.pdf_ratios = vec![0.75];
        d.pdf_meta.sizes = vec![(450., 600.)];
        let (ratio, w) = opening_dimensions(0.75, 1, Some((450., 600.)), d.pdf_fit_mode, 1024.);
        assert_eq!(page_dimensions(&d, 1, 1, 1024., 768.), (w, w / ratio));
        assert_eq!(w, 1600.);
        d.pdf_anchor_frac = 0.25;
        s.docs.push(d);
        s.active = Some(0);
        restore_pdf_anchor(&mut s, 1024., 768., &mut Tx::default());
        assert_eq!(s.doc().unwrap().pdf_scroll, [600., 300.]);
    }

    #[test]
    fn saved_reading_zoom_and_overview_are_distinct_on_a_wider_screen() {
        for mode in [
            PdfFitMode::Custom(1.08),
            PdfFitMode::Page,
            PdfFitMode::Grid(4),
        ] {
            let mut d = State::make_doc(1, None, "book".into(), Kind::Pdf);
            d.pdf_fit_mode = mode;
            let saved = serde_json::to_string(&Preferences::capture(&d)).unwrap();
            let mut restored = State::make_doc(2, None, "book".into(), Kind::Pdf);
            serde_json::from_str::<Preferences>(&saved)
                .unwrap()
                .apply(&mut restored);
            restored.data.pages = (1..=40).map(|n| (n, 0)).collect();
            restored.pdf_last_stage_w = 2560.;
            restored.pdf_height = 840.;
            assert_eq!(restored.pdf_fit_mode, mode);
            assert_eq!(
                grid_columns(&restored),
                if mode == PdfFitMode::Grid(4) { 4 } else { 1 }
            );
        }
    }

    #[test]
    fn fit_page_uses_slot_fraction_including_landscape_margins() {
        let mut d = State::make_doc(1, None, "pages".into(), Kind::Pdf);
        d.pdf_fit_mode = PdfFitMode::Page;
        d.data.pages = vec![(1, 0), (2, 0), (3, 0)];
        d.pdf_ratios = vec![0.75, 2., 0.75];
        d.pdf_anchor_page = 1;
        d.pdf_anchor_frac = 0.25;
        assert_eq!(anchor_y(&d, 840., 600.), 750.);
    }

    #[test]
    fn text_view_and_position_survive_an_unloaded_tab() {
        let mut d = State::make_doc(1, None, "text".into(), Kind::Pdf);
        d.pdf_mode = PdfViewMode::Reflow;
        d.pdf_reflow_progress = Some(0.42);
        d.pdf_reflow_size = 20.5;
        let mut fresh = State::make_doc(2, None, "text".into(), Kind::Pdf);
        Preferences::capture(&d).apply(&mut fresh);
        assert_eq!(fresh.pdf_mode, PdfViewMode::Reflow);
        assert_eq!(fresh.pdf_reflow_size, 20.5);
        assert_eq!(fresh.pdf_reflow_progress, Some(0.42));
    }
}
