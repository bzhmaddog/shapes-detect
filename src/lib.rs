//! Finds a panel's outline and holes on an image (a PNG or JPEG scan, photo or drawing of
//! the panel), in mm: see [detect].

mod detect;
mod dxf;
mod placement;
mod progress;
mod svg;

pub use detect::{
    Choice, Dim, IMAGE_EXTENSIONS, MAX_DETECT_SIDE, MIN_HOLE_MM, MIN_PX_PER_MM, MIN_SIDE, Placed,
    Problem, Shapes, detect_with, ellipse_of, group, group_exact, group_typed, panel_center,
    rounded_rect_of,
};
#[cfg(any(test, feature = "test-support"))]
pub use detect::{plate_png, sample_plate_png};
pub use dxf::to_dxf;
pub use placement::{Affine, P2, Placement};
pub use progress::{Progress, Step};
pub use svg::to_svg;

/// The shapes on `image` (a PNG or JPEG file), placed by `at`; fails with what makes the
/// image unfit. [detect_with], without progress.
pub fn detect(image: &[u8], at: &Placement) -> Result<Shapes, Problem> {
    detect_with(image, at, &())
}

/// The outline and holes to write: the choices left replaced by their default picks.
pub(crate) fn written(shapes: &Shapes) -> (Option<Placed>, Vec<Placed>) {
    let resolved = shapes.resolve(&[], &[]);
    (
        resolved.outline,
        resolved.groups.into_iter().flatten().collect(),
    )
}

/// Whether shapes are detected on a file named `file_name`: its extension is one of
/// [IMAGE_EXTENSIONS], in any case.
pub fn reads_as_image(file_name: &str) -> bool {
    let ext = std::path::Path::new(file_name)
        .extension()
        .map(|x| x.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    IMAGE_EXTENSIONS.contains(&ext.as_str())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    #[test]
    fn shapes_are_in_the_image_frame_by_default() {
        // The plate: 600 × 400 px at 0.25 mm/px; its plate from (50, 50) to (550, 350) px.
        let s = detect(&sample_plate_png(), &Placement::image([0.25; 2])).unwrap();
        match s.outline.unwrap() {
            Placed::Rect { center, size, .. } => {
                assert!((center[0] - 75.0).abs() < 0.3 && (center[1] - 50.0).abs() < 0.3);
                assert!((size[0] - 125.0).abs() < 0.5 && (size[1] - 75.0).abs() < 0.5);
            }
            p => panic!("{p:?}"),
        }
    }

    #[test]
    fn dpi_is_25_4_mm_per_inch() {
        assert_eq!(Placement::dpi(254.0).mm_per_px, [0.1, 0.1]);
    }

    /// A [Progress] keeping what it is set to, canceled once `canceled` is set.
    #[derive(Default)]
    struct Recorded {
        steps: RefCell<Vec<(Step, f32)>>,
        canceled: Cell<bool>,
    }

    impl Progress for Recorded {
        fn set(&self, step: Step, fraction: f32) {
            self.steps.borrow_mut().push((step, fraction));
        }

        fn is_canceled(&self) -> bool {
            self.canceled.get()
        }
    }

    #[test]
    fn progress_goes_through_the_steps_and_stops_when_canceled() {
        let at = Placement::image([0.25; 2]);
        let progress = Recorded::default();
        assert!(detect_with(&sample_plate_png(), &at, &progress).is_ok());
        let steps = progress.steps.take();
        assert_eq!(steps.first(), Some(&(Step::Reading, 0.0)));
        // Each step once, in order, and the fractions growing.
        let mut order: Vec<Step> = steps.iter().map(|s| s.0).collect();
        order.dedup();
        assert_eq!(order, [Step::Reading, Step::Regions, Step::Fitting]);
        assert!(steps.windows(2).all(|w| w[0].1 <= w[1].1), "{steps:?}");
        let last = steps.last().unwrap().1;
        assert!(last > 0.9, "{last}");
        progress.canceled.set(true);
        assert_eq!(
            detect_with(&sample_plate_png(), &at, &progress),
            Err(Problem::Canceled)
        );
    }

    #[test]
    fn not_an_image_is_refused() {
        assert_eq!(
            detect(b"not a png", &Placement::image([0.25; 2])),
            Err(Problem::NotImage)
        );
        assert_eq!(
            panel_center(b"not a png", &Placement::image([0.25; 2])),
            Err(Problem::Unreadable)
        );
    }

    #[test]
    fn image_files_are_known_by_extension() {
        assert!(reads_as_image("a.PNG") && reads_as_image("b.jpeg") && reads_as_image("c.jpg"));
        assert!(!reads_as_image("d.dxf") && !reads_as_image("e.svg") && !reads_as_image("f.pdf"));
    }
}
