//! Finds a panel's outline and holes on an image (a PNG or JPEG scan, photo or drawing of
//! the panel), in mm: see [detect].

mod detect;
mod dxf;
mod placement;
mod progress;
mod svg;

pub use detect::{
    Choice, Dim, IMAGE_EXTENSIONS, MAX_DETECT_SIDE, MIN_HOLE_MM, MIN_PX_PER_MM, MIN_SIDE, Options,
    Placed, Problem, Shapes, Tolerance, detect_with, ellipse_of, group, group_exact, group_typed,
    outline_points, panel_center, rounded_rect_of,
};
#[cfg(any(test, feature = "test-support"))]
pub use detect::{plate_png, sample_plate_png};
pub use dxf::to_dxf;
pub use placement::{Affine, P2, Placement};
pub use progress::{Progress, Step};
pub use svg::to_svg;

/// The shapes on `image` (a PNG or JPEG file), placed by `at`; fails with what makes the
/// image unfit. [detect_with], with the default [Options] and without progress.
pub fn detect(image: &[u8], at: &Placement) -> Result<Shapes, Problem> {
    detect_with(image, at, &Options::default(), &())
}

/// The outline and holes to write, as they are: the choices left replaced by their
/// default picks, the holes not grouped again.
pub(crate) fn written(shapes: &Shapes) -> (Option<Placed>, Vec<Placed>) {
    let mut outline = shapes.outline.clone();
    let mut holes: Vec<Placed> = shapes.groups.iter().flatten().cloned().collect();
    for c in &shapes.choices {
        let Some(p) = c.options.get(c.default_pick()).cloned() else {
            continue;
        };
        if c.outline {
            outline = Some(p);
        } else {
            holes.push(p);
        }
    }
    (outline, holes)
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
        assert!(detect_with(&sample_plate_png(), &at, &Options::default(), &progress).is_ok());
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
            detect_with(&sample_plate_png(), &at, &Options::default(), &progress),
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
        assert_eq!(
            outline_points(b"not a png", &Placement::image([0.25; 2])),
            Err(Problem::Unreadable)
        );
    }

    #[test]
    fn the_outer_shapes_edge_is_given_as_found() {
        // The plate, from (50, 50) to (550, 350) px, at 0.25 mm/px; the image counted in
        // twice its pixels gives the same place.
        for (size_px, mm) in [(None, 0.25), (Some([1200, 800]), 0.125)] {
            let at = Placement {
                size_px,
                ..Placement::image([mm; 2])
            };
            let ring = outline_points(&sample_plate_png(), &at).unwrap();
            assert!(ring.len() >= 4);
            let bound = |axis: usize, pick: fn(f32, f32) -> f32| {
                ring.iter().map(|p| p[axis]).reduce(pick).unwrap()
            };
            let found = [
                bound(0, f32::min),
                bound(1, f32::min),
                bound(0, f32::max),
                bound(1, f32::max),
            ];
            for (v, expected) in found.iter().zip([12.5, 12.5, 137.5, 87.5]) {
                assert!((v - expected).abs() < 0.3, "{found:?}");
            }
            // Clockwise on the image (y down), its holes left out: the plate's area.
            let area: f32 = (0..ring.len())
                .map(|i| (ring[i], ring[(i + 1) % ring.len()]))
                .map(|(a, b)| (a[0] * b[1] - b[0] * a[1]) / 2.0)
                .sum();
            assert!((area - 125.0 * 75.0).abs() < 100.0, "{area}");
        }
    }

    #[test]
    fn holes_are_written_at_their_own_sizes() {
        let circle = |d: f32, x: f32| Placed::Ellipse {
            center: [x, 0.0],
            size: [d; 2],
            rotation: 0.0,
        };
        // Close enough to be grouped, at sizes not rounded to a tenth.
        let shapes = Shapes {
            groups: vec![vec![circle(3.0, 0.0)], vec![circle(3.35, 10.0)]],
            ..Shapes::default()
        };
        let (_, holes) = written(&shapes);
        assert_eq!(holes, [circle(3.0, 0.0), circle(3.35, 10.0)]);
    }

    #[test]
    fn a_scale_not_positive_and_finite_is_refused() {
        let low = Err(Problem::LowResolution { px_per_mm: 0.0 });
        let none = Err(Problem::LowResolution { px_per_mm: 0.0 });
        for mm in [0.0, -0.25, f32::NAN, f32::INFINITY] {
            let at = Placement::image([mm; 2]);
            assert_eq!(detect(&sample_plate_png(), &at), low);
            assert_eq!(outline_points(&sample_plate_png(), &at).map(|_| ()), none);
            assert_eq!(panel_center(&sample_plate_png(), &at).map(|_| ()), none);
        }
        let at = Placement {
            size_px: Some([0, 0]),
            ..Placement::image([0.25; 2])
        };
        assert_eq!(detect(&sample_plate_png(), &at), low);
        assert_eq!(outline_points(&sample_plate_png(), &at).map(|_| ()), none);
        assert_eq!(panel_center(&sample_plate_png(), &at).map(|_| ()), none);
    }

    #[test]
    fn image_files_are_known_by_extension() {
        assert!(reads_as_image("a.PNG") && reads_as_image("b.jpeg") && reads_as_image("c.jpg"));
        assert!(!reads_as_image("d.dxf") && !reads_as_image("e.svg") && !reads_as_image("f.pdf"));
    }
}
