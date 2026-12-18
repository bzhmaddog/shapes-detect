//! Writes [Shapes] as an SVG in mm: see [to_svg].

use std::fmt::Write;

use crate::{P2, Placed, Shapes, written};

/// Space around the shapes, in mm.
const MARGIN: f32 = 1.0;

/// The shapes as an SVG document sized in mm: the outline in a group `outline`, the holes in
/// a group `holes`. Choices left are written as their default pick.
pub fn to_svg(shapes: &Shapes) -> String {
    let (outline, holes) = written(shapes);
    let points: Vec<P2> = outline
        .iter()
        .chain(&holes)
        .flat_map(Placed::outline)
        .collect();
    let (x, y, w, h) = if points.is_empty() {
        (0.0, 0.0, 1.0, 1.0)
    } else {
        let lo = [0, 1].map(|k| points.iter().map(|p| p[k]).fold(f32::MAX, f32::min));
        let hi = [0, 1].map(|k| points.iter().map(|p| p[k]).fold(f32::MIN, f32::max));
        (
            lo[0] - MARGIN,
            lo[1] - MARGIN,
            hi[0] - lo[0] + 2.0 * MARGIN,
            hi[1] - lo[1] + 2.0 * MARGIN,
        )
    };
    let (x, y, w, h) = (num(x), num(y), num(w), num(h));
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}mm\" height=\"{h}mm\" \
         viewBox=\"{x} {y} {w} {h}\">\n"
    );
    for (id, shapes) in [("outline", outline.as_slice()), ("holes", &holes)] {
        let _ = writeln!(
            svg,
            "<g id=\"{id}\" fill=\"none\" stroke=\"black\" stroke-width=\"0.1\">"
        );
        for shape in shapes {
            svg.push_str(&element(shape));
            svg.push('\n');
        }
        svg.push_str("</g>\n");
    }
    svg.push_str("</svg>\n");
    svg
}

/// A number with up to 4 decimals, trailing zeros dropped.
pub(crate) fn num(v: f32) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// The attribute turning a shape by `rotation` degrees around `center`, if it is turned.
fn turn(rotation: f32, center: P2) -> String {
    if rotation == 0.0 {
        String::new()
    } else {
        format!(
            " transform=\"rotate({} {} {})\"",
            num(rotation),
            num(center[0]),
            num(center[1])
        )
    }
}

/// One shape as an SVG element.
fn element(shape: &Placed) -> String {
    match shape {
        Placed::Ellipse {
            center,
            size,
            rotation,
        } => {
            let (cx, cy) = (num(center[0]), num(center[1]));
            let turn = turn(*rotation, *center);
            if shape.is_circle() {
                format!(
                    "<circle cx=\"{cx}\" cy=\"{cy}\" r=\"{}\"{turn}/>",
                    num(size[0] / 2.0)
                )
            } else {
                format!(
                    "<ellipse cx=\"{cx}\" cy=\"{cy}\" rx=\"{}\" ry=\"{}\"{turn}/>",
                    num(size[0] / 2.0),
                    num(size[1] / 2.0)
                )
            }
        }
        Placed::Rect {
            center,
            size,
            rotation,
            radius,
        } => {
            // As the DXF has it: SVG would cap rx and ry each on its own side.
            let r = num(radius.min(size[0] / 2.0).min(size[1] / 2.0));
            format!(
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{r}\" ry=\"{r}\"{}/>",
                num(center[0] - size[0] / 2.0),
                num(center[1] - size[1] / 2.0),
                num(size[0]),
                num(size[1]),
                turn(*rotation, *center)
            )
        }
        Placed::Polygon { points, handles } => {
            let at = |p: P2| format!("{} {}", num(p[0]), num(p[1]));
            let n = points.len();
            let mut d = String::new();
            for i in 0..n {
                let j = (i + 1) % n;
                if i == 0 {
                    let _ = write!(d, "M{}", at(points[0]));
                }
                let handle = |i: usize, k: usize| handles.get(i).map_or([0.0; 2], |h| h[k]);
                let (out, into) = (handle(i, 1), handle(j, 0));
                if out == [0.0; 2] && into == [0.0; 2] {
                    let _ = write!(d, " L{}", at(points[j]));
                } else {
                    let (a, b) = (points[i], points[j]);
                    let _ = write!(
                        d,
                        " C{} {} {}",
                        at([a[0] + out[0], a[1] + out[1]]),
                        at([b[0] + into[0], b[1] + into[1]]),
                        at(b)
                    );
                }
            }
            if n > 0 {
                d.push_str(" Z");
            }
            format!("<path d=\"{d}\"/>")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Choice, Placement, detect, sample_plate_png};

    fn parses(svg: &str) {
        usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap();
    }

    fn outline_only(p: Placed) -> Shapes {
        Shapes {
            outline: Some(p),
            ..Shapes::default()
        }
    }

    #[test]
    fn the_plate_is_an_outline_group_and_a_holes_group() {
        let shapes = detect(&sample_plate_png(), &Placement::image([0.25; 2])).unwrap();
        let svg = to_svg(&shapes);
        parses(&svg);
        assert!(svg.contains("id=\"outline\"") && svg.contains("id=\"holes\""));
        let holes = &svg[svg.find("id=\"holes\"").unwrap()..];
        assert_eq!(holes.matches("<circle").count(), 3, "{svg}");
        assert_eq!(holes.matches("<rect").count(), 1, "{svg}");
        assert_eq!(holes.matches("/>").count(), 4, "{svg}");
        assert!(
            svg.contains("mm\" height=\"") && svg.contains("mm\" viewBox"),
            "{svg}"
        );
    }

    #[test]
    fn sizes_are_in_mm() {
        let svg = to_svg(&outline_only(Placed::Rect {
            center: [50.0, 30.0],
            size: [40.0, 20.0],
            rotation: 0.0,
            radius: 5.0,
        }));
        parses(&svg);
        assert!(
            svg.contains("x=\"30\" y=\"20\" width=\"40\" height=\"20\" rx=\"5\""),
            "{svg}"
        );
        assert!(svg.contains("width=\"42mm\" height=\"22mm\""), "{svg}");
        assert!(svg.contains("viewBox=\"29 19 42 22\""), "{svg}");
    }

    #[test]
    fn corners_rounder_than_the_rect_are_capped_at_its_half_side() {
        let svg = to_svg(&outline_only(Placed::Rect {
            center: [50.0, 30.0],
            size: [40.0, 10.0],
            rotation: 0.0,
            radius: 8.0,
        }));
        parses(&svg);
        assert!(svg.contains("rx=\"5\" ry=\"5\""), "{svg}");
    }

    #[test]
    fn an_empty_result_is_a_valid_empty_svg() {
        let svg = to_svg(&Shapes::default());
        parses(&svg);
        assert!(svg.contains("viewBox=\"0 0 1 1\""), "{svg}");
        assert!(!svg.contains("NaN") && !svg.contains("inf"), "{svg}");
    }

    #[test]
    fn choices_left_are_written_as_their_default_pick() {
        let ellipse = Placed::Ellipse {
            center: [20.0, 20.0],
            size: [10.0, 11.0],
            rotation: 0.0,
        };
        let circle = Placed::Ellipse {
            center: [20.0, 20.0],
            size: [10.5, 10.5],
            rotation: 0.0,
        };
        let shapes = Shapes {
            choices: vec![Choice {
                outline: true,
                options: vec![ellipse, circle],
            }],
            ..Shapes::default()
        };
        let svg = to_svg(&shapes);
        parses(&svg);
        assert!(
            svg.contains("<circle") && svg.contains("r=\"5.25\""),
            "{svg}"
        );
        assert!(!svg.contains("<ellipse"), "{svg}");
    }

    #[test]
    fn rotated_shapes_are_turned_clockwise() {
        let svg = to_svg(&outline_only(Placed::Rect {
            center: [50.0, 30.0],
            size: [40.0, 20.0],
            rotation: 30.0,
            radius: 0.0,
        }));
        parses(&svg);
        assert!(svg.contains("transform=\"rotate(30 50 30)\""), "{svg}");
    }

    #[test]
    fn sharp_corners_stay_straight_lines() {
        // Corners 0 and 1 are sharp; the side 1 to 2 curves (corner 2's in handle), and so
        // does 2 to 3 (corner 2's out handle); 3 to 0 has corner 3's out handle.
        let svg = to_svg(&outline_only(Placed::Polygon {
            points: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            handles: vec![
                [[0.0; 2]; 2],
                [[0.0; 2]; 2],
                [[-2.0, 0.0], [0.0, 2.0]],
                [[0.0, -2.0], [0.0, -2.0]],
            ],
        }));
        parses(&svg);
        let d = &svg[svg.find(" d=\"").unwrap()..];
        let d = &d[4..d.find("\"/>").unwrap()];
        assert_eq!(
            d, "M0 0 L10 0 C10 0 8 10 10 10 C10 12 0 8 0 10 C0 8 0 0 0 0 Z",
            "{svg}"
        );
    }

    #[test]
    fn numbers_drop_trailing_zeros_and_negative_zero() {
        assert_eq!(num(1.5), "1.5");
        assert_eq!(num(2.0), "2");
        assert_eq!(num(-0.00001), "0");
        assert_eq!(num(0.123456), "0.1235");
    }
}
