//! Writes [Shapes] as a DXF in mm: see [to_dxf].

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use dxf::entities::{Circle, Ellipse, Entity, EntityType, LwPolyline};
use dxf::enums::{AcadVersion, Units};
use dxf::tables::Layer;
use dxf::{Drawing, LwPolylineVertex, Point, Vector};

use crate::{P2, Placed, Shapes, written};

/// Segments and gaps shorter than this, in mm, are not written.
const MIN_LENGTH: f64 = 1e-4;

/// How far a curve may stray from the segments written for it, in mm: its control points
/// lie this close to their chord.
const FLATNESS: f64 = 0.01;

/// How many times a curve may be split in two.
const MAX_SPLITS: u32 = 16;

/// The shapes as an ASCII DXF in mm (R2000): the outline on the layer `OUTLINE`, the holes on
/// `HOLES`. Y is flipped, as DXF's y points up. Choices left are written as their default
/// pick.
pub fn to_dxf(shapes: &Shapes) -> Vec<u8> {
    let (outline, holes) = written(shapes);
    let mut drawing = Drawing::new();
    drawing.header.version = AcadVersion::R2000;
    drawing.header.default_drawing_units = Units::Millimeters;
    for name in ["OUTLINE", "HOLES"] {
        drawing.add_layer(Layer {
            name: name.into(),
            ..Layer::default()
        });
    }
    for (layer, shapes) in [("OUTLINE", outline.as_slice()), ("HOLES", &holes)] {
        for shape in shapes {
            let mut entity = Entity::new(entity(shape));
            entity.common.layer = layer.into();
            drawing.add_entity(entity);
        }
    }
    let mut bytes = Vec::new();
    drawing
        .save(&mut bytes)
        .expect("writing to memory does not fail");
    bytes
}

/// A point on the page, as DXF has it: y up.
fn at(p: [f64; 2]) -> Point {
    Point::new(p[0], -p[1], 0.0)
}

/// A page point from an f32 one.
fn wide(p: P2) -> [f64; 2] {
    [f64::from(p[0]), f64::from(p[1])]
}

/// One shape as a DXF entity.
fn entity(shape: &Placed) -> EntityType {
    match shape {
        Placed::Ellipse {
            center,
            size,
            rotation,
        } => {
            if shape.is_circle() {
                return EntityType::Circle(Circle::new(
                    at(wide(*center)),
                    f64::from(size[0]) / 2.0,
                ));
            }
            // The major axis is the longer of the two, turned by the rotation (clockwise on
            // the page, so counterclockwise by minus that once y is flipped).
            let (sin, cos) = f64::from(*rotation).to_radians().sin_cos();
            let (long, short, axis) = if size[0] >= size[1] {
                (size[0], size[1], [cos, sin])
            } else {
                (size[1], size[0], [-sin, cos])
            };
            let half = f64::from(long) / 2.0;
            EntityType::Ellipse(Ellipse {
                center: at(wide(*center)),
                major_axis: Vector::new(axis[0] * half, -axis[1] * half, 0.0),
                minor_axis_ratio: f64::from(short / long),
                start_parameter: 0.0,
                end_parameter: TAU,
                ..Ellipse::default()
            })
        }
        Placed::Rect {
            center,
            size,
            rotation,
            radius,
        } => {
            let turn = f64::from(*rotation).to_radians().sin_cos();
            let center = wide(*center);
            let page = |p: [f64; 2]| {
                [
                    center[0] + p[0] * turn.1 - p[1] * turn.0,
                    center[1] + p[0] * turn.0 + p[1] * turn.1,
                ]
            };
            let half = [f64::from(size[0]) / 2.0, f64::from(size[1]) / 2.0];
            let r = f64::from(*radius).min(half[0]).min(half[1]);
            let vertices = if r < MIN_LENGTH {
                let corners = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
                corners
                    .iter()
                    .map(|c| vertex(page([c[0] * half[0], c[1] * half[1]]), 0.0))
                    .collect()
            } else {
                rounded(half, r)
                    .into_iter()
                    .map(|(p, bulge)| vertex(page(p), bulge))
                    .collect()
            };
            polyline(vertices)
        }
        Placed::Polygon { points, handles } => {
            let n = points.len();
            let mut vertices = Vec::new();
            for i in 0..n {
                let j = (i + 1) % n;
                let handle = |i: usize, k: usize| handles.get(i).map_or([0.0; 2], |h| h[k]);
                let (out, into) = (handle(i, 1), handle(j, 0));
                let (a, b) = (wide(points[i]), wide(points[j]));
                vertices.push(vertex(a, 0.0));
                if out != [0.0; 2] || into != [0.0; 2] {
                    let curve = [
                        a,
                        [a[0] + f64::from(out[0]), a[1] + f64::from(out[1])],
                        [b[0] + f64::from(into[0]), b[1] + f64::from(into[1])],
                        b,
                    ];
                    flatten(curve, MAX_SPLITS, &mut vertices);
                }
            }
            polyline(vertices)
        }
    }
}

/// A closed polyline of these vertices.
fn polyline(vertices: Vec<LwPolylineVertex>) -> EntityType {
    let mut line = LwPolyline::default();
    line.set_is_closed(true);
    line.vertices = vertices;
    EntityType::LwPolyline(line)
}

/// A polyline vertex at a page point (y flipped), starting a segment with this bulge.
fn vertex(p: [f64; 2], bulge: f64) -> LwPolylineVertex {
    LwPolylineVertex {
        x: p[0],
        y: -p[1],
        bulge,
        ..LwPolylineVertex::default()
    }
}

/// A side of a rounded rectangle: a line, or an arc of this angle in radians.
struct Side {
    from: [f64; 2],
    to: [f64; 2],
    angle: Option<f64>,
}

/// The vertices and bulges of a rectangle of half sizes `half`, centered on the origin,
/// with corners rounded by `r`, clockwise on the page. Sides shorter than [MIN_LENGTH] are
/// left out, and arcs left side by side are one (up to a half circle).
fn rounded(half: [f64; 2], r: f64) -> Vec<([f64; 2], f64)> {
    let ([hx, hy], quarter) = (half, Some(FRAC_PI_2));
    let side = |from, to, angle| Side { from, to, angle };
    let mut sides = vec![
        side([hx - r, -hy], [hx, -hy + r], quarter),
        side([hx, -hy + r], [hx, hy - r], None),
        side([hx, hy - r], [hx - r, hy], quarter),
        side([hx - r, hy], [-hx + r, hy], None),
        side([-hx + r, hy], [-hx, hy - r], quarter),
        side([-hx, hy - r], [-hx, -hy + r], None),
        side([-hx, -hy + r], [-hx + r, -hy], quarter),
        side([-hx + r, -hy], [hx - r, -hy], None),
    ];
    sides.retain(|s| s.angle.is_some() || length(s.from, s.to) >= MIN_LENGTH);
    let mut merged: Vec<Side> = Vec::new();
    for s in sides {
        match (merged.last_mut(), s.angle) {
            (Some(last), Some(angle)) if last.angle.is_some_and(|a| a + angle <= PI + 1e-9) => {
                last.angle = last.angle.map(|a| a + angle);
                last.to = s.to;
            }
            _ => merged.push(s),
        }
    }
    // The last arc and the first may meet around the start.
    if merged.len() > 1 {
        let (first, last) = (&merged[0], &merged[merged.len() - 1]);
        if let (Some(a), Some(b)) = (first.angle, last.angle)
            && a + b <= PI + 1e-9
        {
            let first = merged.remove(0);
            let last = merged.last_mut().expect("there was a last one");
            last.angle = Some(a + b);
            last.to = first.to;
        }
    }
    // Clockwise on the page is clockwise once y is flipped: negative bulges.
    merged
        .into_iter()
        .map(|s| (s.from, s.angle.map_or(0.0, |a| -(a / 4.0).tan())))
        .collect()
}

fn length(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Appends the points of a cubic Bezier but its last, split until its control points lie
/// within [FLATNESS] of the chord (a straight curve is its first point alone).
fn flatten(c: [[f64; 2]; 4], splits: u32, out: &mut Vec<LwPolylineVertex>) {
    if splits == 0 || flat(c) {
        return;
    }
    let mid = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let (ab, bc, cd) = (mid(c[0], c[1]), mid(c[1], c[2]), mid(c[2], c[3]));
    let (abc, bcd) = (mid(ab, bc), mid(bc, cd));
    let m = mid(abc, bcd);
    flatten([c[0], ab, abc, m], splits - 1, out);
    out.push(vertex(m, 0.0));
    flatten([m, bcd, cd, c[3]], splits - 1, out);
}

/// Whether both inner control points lie within [FLATNESS] of the chord.
fn flat(c: [[f64; 2]; 4]) -> bool {
    let chord = length(c[0], c[3]);
    let away = |p: [f64; 2]| {
        if chord < MIN_LENGTH {
            length(c[0], p)
        } else {
            ((c[3][0] - c[0][0]) * (p[1] - c[0][1]) - (c[3][1] - c[0][1]) * (p[0] - c[0][0])).abs()
                / chord
        }
    };
    away(c[1]) <= FLATNESS && away(c[2]) <= FLATNESS
}

#[cfg(test)]
mod tests {
    use dxf::entities::EntityType;

    use super::*;
    use crate::{Choice, Placement, detect, sample_plate_png, to_svg};

    fn load(bytes: &[u8]) -> Drawing {
        Drawing::load(&mut &bytes[..]).unwrap()
    }

    fn outline_only(p: Placed) -> Shapes {
        Shapes {
            outline: Some(p),
            ..Shapes::default()
        }
    }

    /// The only entity of a drawing, as a polyline's (closed, vertices).
    fn polyline(drawing: &Drawing) -> (bool, Vec<dxf::LwPolylineVertex>) {
        let entities: Vec<_> = drawing.entities().collect();
        assert_eq!(entities.len(), 1);
        match &entities[0].specific {
            EntityType::LwPolyline(p) => (p.is_closed(), p.vertices.clone()),
            e => panic!("{e:?}"),
        }
    }

    fn rect(size: P2, radius: f32, rotation: f32) -> Placed {
        Placed::Rect {
            center: [0.0, 0.0],
            size,
            rotation,
            radius,
        }
    }

    #[test]
    fn the_plate_is_on_outline_and_holes_layers() {
        let shapes = detect(&sample_plate_png(), &Placement::image([0.25; 2])).unwrap();
        let drawing = load(&to_dxf(&shapes));
        assert!(drawing.header.version >= AcadVersion::R2000);
        assert_eq!(drawing.header.default_drawing_units, Units::Millimeters);
        let on = |layer: &str| -> Vec<&Entity> {
            drawing
                .entities()
                .filter(|e| e.common.layer == layer)
                .collect()
        };
        assert_eq!(on("OUTLINE").len(), 1);
        let holes = on("HOLES");
        assert_eq!(holes.len(), 4);
        let circles = holes
            .iter()
            .filter(|e| matches!(e.specific, EntityType::Circle(_)))
            .count();
        let polylines = holes
            .iter()
            .filter(|e| matches!(e.specific, EntityType::LwPolyline(_)))
            .count();
        assert_eq!((circles, polylines), (3, 1));
        assert_eq!(drawing.entities().count(), 5);
    }

    #[test]
    fn y_is_flipped() {
        let circle = Placed::Ellipse {
            center: [10.0, 20.0],
            size: [4.0, 4.0],
            rotation: 0.0,
        };
        let drawing = load(&to_dxf(&outline_only(circle)));
        let entities: Vec<_> = drawing.entities().collect();
        match &entities[0].specific {
            EntityType::Circle(c) => {
                assert!((c.center.x - 10.0).abs() < 1e-6, "{c:?}");
                assert!((c.center.y + 20.0).abs() < 1e-6, "{c:?}");
                assert!((c.radius - 2.0).abs() < 1e-6, "{c:?}");
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn a_rounded_rect_is_a_closed_polyline_with_quarter_arcs() {
        let drawing = load(&to_dxf(&outline_only(rect([40.0, 20.0], 5.0, 0.0))));
        let (closed, vertices) = polyline(&drawing);
        assert!(closed);
        assert_eq!(vertices.len(), 8);
        let arcs: Vec<f64> = vertices
            .iter()
            .map(|v| v.bulge)
            .filter(|b| *b != 0.0)
            .collect();
        assert_eq!(arcs.len(), 4);
        // Clockwise on the page: clockwise once y is flipped, so negative bulges.
        let quarter = (std::f64::consts::PI / 8.0).tan();
        assert!(arcs.iter().all(|b| (b + quarter).abs() < 1e-5), "{arcs:?}");
    }

    #[test]
    fn a_fully_rounded_slot_has_no_duplicate_vertices() {
        let drawing = load(&to_dxf(&outline_only(rect([40.0, 10.0], 5.0, 0.0))));
        let (closed, v) = polyline(&drawing);
        assert!(closed);
        assert_eq!(v.len(), 4, "{v:?}");
        for i in 0..v.len() {
            let next = &v[(i + 1) % v.len()];
            let gap = (v[i].x - next.x).hypot(v[i].y - next.y);
            assert!(gap >= 1e-4, "{v:?}");
        }
        let mut bulges: Vec<f64> = v.iter().map(|v| v.bulge.abs()).collect();
        bulges.sort_by(f64::total_cmp);
        assert!(
            bulges[..2].iter().all(|b| *b == 0.0)
                && bulges[2..].iter().all(|b| (b - 1.0).abs() < 1e-5),
            "{v:?}"
        );
    }

    #[test]
    fn a_vertical_slot_has_no_duplicate_vertices_either() {
        let drawing = load(&to_dxf(&outline_only(rect([10.0, 40.0], 5.0, 0.0))));
        let (_, v) = polyline(&drawing);
        assert_eq!(v.len(), 4, "{v:?}");
        for i in 0..v.len() {
            let next = &v[(i + 1) % v.len()];
            assert!((v[i].x - next.x).hypot(v[i].y - next.y) >= 1e-4, "{v:?}");
        }
    }

    #[test]
    fn an_ellipse_keeps_its_axes_and_rotation() {
        let ellipse = Placed::Ellipse {
            center: [0.0, 0.0],
            size: [20.0, 10.0],
            rotation: 30.0,
        };
        let drawing = load(&to_dxf(&outline_only(ellipse)));
        let entities: Vec<_> = drawing.entities().collect();
        match &entities[0].specific {
            EntityType::Ellipse(e) => {
                let (x, y) = (e.major_axis.x, e.major_axis.y);
                assert!((x.hypot(y) - 10.0).abs() < 1e-6, "{e:?}");
                assert!((y.atan2(x).to_degrees() + 30.0).abs() < 1e-6, "{e:?}");
                assert!((e.minor_axis_ratio - 0.5).abs() < 1e-6, "{e:?}");
                assert!(e.start_parameter.abs() < 1e-9, "{e:?}");
                assert!(
                    (e.end_parameter - std::f64::consts::TAU).abs() < 1e-9,
                    "{e:?}"
                );
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn a_tall_ellipse_has_its_major_axis_along_its_height() {
        let ellipse = Placed::Ellipse {
            center: [0.0, 0.0],
            size: [10.0, 20.0],
            rotation: 0.0,
        };
        let drawing = load(&to_dxf(&outline_only(ellipse)));
        match &drawing.entities().next().unwrap().specific {
            EntityType::Ellipse(e) => {
                assert!(e.major_axis.x.abs() < 1e-9 && (e.major_axis.y.abs() - 10.0).abs() < 1e-9);
                assert!((e.minor_axis_ratio - 0.5).abs() < 1e-6);
            }
            e => panic!("{e:?}"),
        }
    }

    /// A point of the cubic Bezier with control points `c`, at `t`.
    fn bezier(c: [[f64; 2]; 4], t: f64) -> [f64; 2] {
        let u = 1.0 - t;
        [0, 1].map(|k| {
            u * u * u * c[0][k]
                + 3.0 * u * u * t * c[1][k]
                + 3.0 * u * t * t * c[2][k]
                + t * t * t * c[3][k]
        })
    }

    #[test]
    fn bezier_corners_are_flattened_within_0_01_mm() {
        // Corner 2 is rounded: the side 1 to 2 is a curve (corner 2's in handle); the
        // other sides are straight.
        let poly = Placed::Polygon {
            points: vec![[0.0, 0.0], [30.0, 0.0], [30.0, 30.0], [0.0, 30.0]],
            handles: vec![
                [[0.0; 2]; 2],
                [[0.0; 2]; 2],
                [[-12.0, 0.0], [0.0; 2]],
                [[0.0; 2]; 2],
            ],
        };
        let drawing = load(&to_dxf(&outline_only(poly)));
        let (closed, v) = polyline(&drawing);
        assert!(closed);
        assert!(v.iter().all(|v| v.bulge == 0.0));
        let at = |i: usize| [v[i].x, v[i].y];
        // The straight side 0 to 1 is one segment, so is 2 to 3 and 3 to 0.
        assert_eq!((at(0), at(1)), ([0.0, 0.0], [30.0, 0.0]));
        let last = v.len() - 1;
        assert_eq!((at(last - 1), at(last)), ([30.0, -30.0], [0.0, -30.0]));
        // The curve: its vertices from (30, 0) to (30, 30) on the page.
        assert!(last - 1 > 4, "{v:?}");
        let curve = [[30.0, 0.0], [30.0, 0.0], [18.0, 30.0], [30.0, 30.0]];
        // Every point of the true curve is within 0.01 mm of the written segments.
        let segments: Vec<([f64; 2], [f64; 2])> = (1..last - 1)
            .map(|i| ([at(i)[0], -at(i)[1]], [at(i + 1)[0], -at(i + 1)[1]]))
            .collect();
        for k in 0..=1000 {
            let q = bezier(curve, f64::from(k) / 1000.0);
            let nearest = segments
                .iter()
                .map(|s| distance_to_segment(q, *s))
                .fold(f64::MAX, f64::min);
            assert!(nearest < 0.01, "{q:?} is {nearest} mm from the polyline");
        }
    }

    /// How far `p` is from the segment `s`.
    fn distance_to_segment(p: [f64; 2], s: ([f64; 2], [f64; 2])) -> f64 {
        let (a, b) = s;
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
    }

    #[test]
    fn an_empty_result_is_a_valid_drawing() {
        let drawing = load(&to_dxf(&Shapes::default()));
        assert_eq!(drawing.entities().count(), 0);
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
        let drawing = load(&to_dxf(&shapes));
        let entities: Vec<_> = drawing.entities().collect();
        assert_eq!(entities.len(), 1);
        match &entities[0].specific {
            EntityType::Circle(c) => assert!((c.radius - 5.25).abs() < 1e-6, "{c:?}"),
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn svg_and_dxf_turn_a_rotated_rect_the_same_way() {
        let placed = Placed::Rect {
            center: [50.0, 30.0],
            size: [40.0, 20.0],
            rotation: 30.0,
            radius: 0.0,
        };
        let shapes = outline_only(placed);
        // The SVG's first corner: (x, y) turned by rotate(30 cx cy).
        let svg = to_svg(&shapes);
        let attr = |name: &str| -> f64 {
            let at = svg.find(name).unwrap() + name.len();
            svg[at..at + svg[at..].find('"').unwrap()].parse().unwrap()
        };
        let (x, y) = (attr(" x=\""), attr(" y=\""));
        let (cx, cy) = (50.0, 30.0);
        let (sin, cos) = 30f64.to_radians().sin_cos();
        let (dx, dy) = (x - cx, y - cy);
        let svg_corner = [cx + dx * cos - dy * sin, cy + dx * sin + dy * cos];
        let (_, v) = polyline(&load(&to_dxf(&shapes)));
        assert!(
            (v[0].x - svg_corner[0]).abs() < 1e-3,
            "{v:?} {svg_corner:?}"
        );
        assert!(
            (-v[0].y - svg_corner[1]).abs() < 1e-3,
            "{v:?} {svg_corner:?}"
        );
    }
}
