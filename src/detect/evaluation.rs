//! Detection measured against test sheets: panel images whose outline and holes are
//! known (`tests/fixtures/detect`, each with a JSON file of what is on it). Each shape
//! expected is matched with the shape found nearest to it, and compared; the report says
//! how each one did, so that a change to detection shows what it made better or worse.
//! [detection_is_no_worse_than_recorded] holds it to the results recorded.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::*;
use crate::detect;

/// Where the sheets and their expected values are.
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/detect")
}

/// A corner: where its sides meet, in mm, and its radius (0 when sharp).
type Corner = (P2, f32);

/// A shape expected, in mm from the panel's top-left corner.
#[derive(Clone, Debug)]
struct Expected {
    name: String,
    kind: Kind,
    /// The middle of its box (for a shape known by name only, where it was drawn).
    center: P2,
}

#[derive(Clone, Debug)]
enum Kind {
    Circle {
        d: f32,
    },
    Ellipse {
        w: f32,
        h: f32,
    },
    Rect {
        w: f32,
        h: f32,
        r: f32,
    },
    /// Every corner known.
    Polygon {
        corners: Vec<Corner>,
    },
    /// A polygon described only in words (a keyhole): any polygon will do.
    Described,
    /// An outline of straight lines and circle's arcs, as points along it (a closed
    /// ring).
    Path {
        ring: Vec<P2>,
    },
}

/// Corners `points` (a closed polygon) rounded by `outward` where the polygon turns
/// outward (convex) and by `inward` where it turns inward.
fn rounded_corners(points: &[P2], outward: f32, inward: f32) -> Vec<Corner> {
    let n = points.len();
    // Twice its signed area: the turns that go its way are its outward corners.
    let area: f32 = (0..n)
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum();
    (0..n)
        .map(|i| {
            let (a, p, b) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
            let turn = (p[0] - a[0]) * (b[1] - p[1]) - (p[1] - a[1]) * (b[0] - p[0]);
            (p, if turn * area > 0.0 { outward } else { inward })
        })
        .collect()
}

/// The points along a path read from `v` (see [Kind::Path]): from its `start` through
/// each of its `parts`' `to`, straight, or clockwise on the image (y down) round the
/// part's `center` when it has one, a degree apart; closed.
fn path_ring(v: &Value) -> Vec<P2> {
    let mut ring = vec![pair(&v["start"])];
    for part in v["parts"].as_array().into_iter().flatten() {
        let (from, to) = (ring[ring.len() - 1], pair(&part["to"]));
        if part["center"].is_array() {
            let c = pair(&part["center"]);
            let r = (from[0] - c[0]).hypot(from[1] - c[1]);
            let angle = |p: P2| (p[1] - c[1]).atan2(p[0] - c[0]);
            let a0 = angle(from);
            let sweep = (angle(to) - a0).rem_euclid(2.0 * PI);
            let steps = (sweep.to_degrees().ceil() as usize).max(1);
            ring.extend((1..steps).map(|i| {
                let a = a0 + sweep * i as f32 / steps as f32;
                [c[0] + r * a.cos(), c[1] + r * a.sin()]
            }));
        }
        ring.push(to);
    }
    ring
}

/// How far the points of polygon `a` stray from polygon `b` (two rings), at most.
fn apart(a: &[P2], b: &[P2]) -> f32 {
    a.iter()
        .map(|p| {
            (b.windows(2))
                .map(|w| off_segment(*p, w[0], w[1]))
                .fold(f32::INFINITY, f32::min)
        })
        .fold(0.0, f32::max)
}

impl Expected {
    fn read(v: &Value) -> Self {
        let f = |k: &str| v[k].as_f64().unwrap_or(0.0) as f32;
        let at = [f("cx"), f("cy")];
        let (kind, center) = match v["kind"].as_str().unwrap_or_default() {
            "circle" => (Kind::Circle { d: f("d") }, at),
            "ellipse" => (
                Kind::Ellipse {
                    w: f("w"),
                    h: f("h"),
                },
                at,
            ),
            "rect" => (
                Kind::Rect {
                    w: f("w"),
                    h: f("h"),
                    r: f("r"),
                },
                at,
            ),
            "polygon" | "polygon (rounded)" if v["pts"].is_array() => {
                let points: Vec<P2> = (v["pts"].as_array().into_iter().flatten())
                    .map(|p| {
                        let c = |i: usize| p[i].as_f64().unwrap_or(0.0) as f32;
                        [at[0] + c(0), at[1] + c(1)]
                    })
                    .collect();
                let (lo, hi) = bounds_of(&points);
                let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
                let corners = rounded_corners(&points, f("convex_R"), f("concave_R"));
                (Kind::Polygon { corners }, mid)
            }
            "polygon" | "polygon (rounded)" => (Kind::Described, at),
            "path" => {
                let ring = path_ring(v);
                let (lo, hi) = bounds_of(&ring);
                let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
                (Kind::Path { ring }, mid)
            }
            other => panic!("unknown kind {other}"),
        };
        let label = kind.label();
        let name = match (v["name"].as_str(), v["note"].as_str()) {
            (Some(n), _) if !n.is_empty() => format!("{label} {n}"),
            (_, Some(n)) if !n.is_empty() => format!("{label} {n}"),
            _ => label,
        };
        Self { name, kind, center }
    }

    /// How far from its center a shape found may lie and still be this one.
    fn reach(&self) -> f32 {
        let size = match &self.kind {
            Kind::Circle { d } => *d,
            Kind::Ellipse { w, h } | Kind::Rect { w, h, .. } => w.min(*h),
            Kind::Polygon { corners } => {
                let (lo, hi) = bounds_of(&corners.iter().map(|c| c.0).collect::<Vec<_>>());
                (hi[0] - lo[0]).min(hi[1] - lo[1])
            }
            Kind::Described => 16.0,
            Kind::Path { ring } => {
                let (lo, hi) = bounds_of(ring);
                (hi[0] - lo[0]).min(hi[1] - lo[1])
            }
        };
        (size / 2.0).max(1.0)
    }
}

impl Kind {
    fn label(&self) -> String {
        match self {
            Kind::Circle { d } => format!("circle Ø{d}"),
            Kind::Ellipse { w, h } => format!("ellipse {w}×{h}"),
            Kind::Rect { w, h, r } => format!("rect {w}×{h} r{r}"),
            Kind::Polygon { corners } => {
                let round = corners.iter().filter(|c| c.1 > 0.0).count();
                format!("polygon {}c {round}r", corners.len())
            }
            Kind::Described => "polygon".into(),
            Kind::Path { .. } => "path".into(),
        }
    }
}

/// The corners of a polygon found: a curve joining two of its points is a rounded corner,
/// where the lines its ends go along meet, of the radius of the circle's arc it stands
/// for; any other point is a sharp corner.
fn corners_of(points: &[P2], handles: &[[P2; 2]]) -> Vec<Corner> {
    let n = points.len();
    let h = |i: usize, k: usize| handles.get(i).map_or([0.0; 2], |h| h[k]);
    let curved = |i: usize| h(i, 1) != [0.0; 2] && h((i + 1) % n, 0) != [0.0; 2];
    let unit = |v: P2| {
        let l = v[0].hypot(v[1]).max(1e-9);
        [v[0] / l, v[1] / l]
    };
    let mut out = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        if curved(i) {
            let (a, b) = (points[i], points[j]);
            let (da, db) = (unit(h(i, 1)), unit(h(j, 0)));
            let corner =
                meet((a, da), (b, db)).unwrap_or([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]);
            let along = (a[0] - corner[0]).hypot(a[1] - corner[1]);
            // The corner's angle between its sides, halved.
            let half = 0.5 * (-(da[0] * db[0] + da[1] * db[1])).clamp(-1.0, 1.0).acos();
            out.push((corner, along * half.tan()));
        } else if !curved((i + n - 1) % n) {
            out.push((points[i], 0.0));
        }
    }
    out
}

/// The largest error of corners `want` against corners `got` (shifted by `origin`):
/// each one wanted to the nearest got, by its place and its radius. Infinite unless
/// there are as many.
fn corners_error(want: &[Corner], got: &[Corner], origin: P2) -> f32 {
    if want.len() != got.len() {
        return f32::INFINITY;
    }
    want.iter()
        .map(|(q, r)| {
            let (d, g) = got
                .iter()
                .map(|(p, s)| ((p[0] - origin[0] - q[0]).hypot(p[1] - origin[1] - q[1]), *s))
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap_or((f32::INFINITY, 0.0));
            d.max((g - r).abs())
        })
        .fold(0.0, f32::max)
}

/// A shape found: what it starts as, and every fit offered for it.
#[derive(Clone, Debug)]
struct Got {
    pick: Placed,
    options: Vec<Placed>,
}

/// How a shape found compares with the one expected: the largest error of its sizes
/// (its corners, for a polygon) and of its place, in mm; `None` when it isn't of that
/// kind.
fn error(e: &Expected, p: &Placed, origin: P2) -> Option<(f32, f32)> {
    let c = p.center();
    let off = (c[0] - origin[0] - e.center[0]).hypot(c[1] - origin[1] - e.center[1]);
    // Width and height as drawn, a quarter turn swapping them.
    let upright = |size: P2, rotation: f32| {
        let quarter = (rotation.rem_euclid(180.0) - 90.0).abs() < 1.0;
        if quarter { [size[1], size[0]] } else { size }
    };
    let size_err = match (&e.kind, p) {
        (Kind::Circle { d }, Placed::Ellipse { size, .. }) if p.is_circle() => (size[0] - d).abs(),
        (Kind::Ellipse { w, h }, Placed::Ellipse { size, rotation, .. }) if !p.is_circle() => {
            let s = upright(*size, *rotation);
            (s[0] - w).abs().max((s[1] - h).abs())
        }
        (
            Kind::Rect { w, h, r },
            Placed::Rect {
                size,
                rotation,
                radius,
                ..
            },
        ) => {
            let s = upright(*size, *rotation);
            (s[0] - w)
                .abs()
                .max((s[1] - h).abs())
                .max((radius - r).abs())
        }
        (Kind::Polygon { corners }, Placed::Polygon { points, handles }) => {
            corners_error(corners, &corners_of(points, handles), origin)
        }
        (Kind::Described, Placed::Polygon { .. }) => 0.0,
        (Kind::Path { ring }, Placed::Polygon { .. }) => {
            let found: Vec<P2> = (p.outline().iter())
                .map(|q| [q[0] - origin[0], q[1] - origin[1]])
                .collect();
            apart(ring, &found).max(apart(&found, ring))
        }
        _ => return None,
    };
    Some((size_err, off))
}

/// One line of the report.
#[derive(Debug)]
struct Line {
    name: String,
    /// Found, and of the kind expected among the fits offered.
    found: bool,
    offered: bool,
    /// The fit picked to start with is of the kind expected.
    picked: bool,
    size_err: f32,
    off: f32,
    got: String,
}

impl Line {
    fn status(&self) -> &'static str {
        match (self.found, self.offered, self.picked) {
            (false, ..) => "MISSING",
            (true, false, _) => "WRONG KIND",
            (true, true, false) => "not picked",
            _ => "ok",
        }
    }

    fn text(&self) -> String {
        format!(
            "{:<34} {:<11} size {:>6} place {:>6}  {}",
            self.name,
            self.status(),
            mm(self.size_err),
            mm(self.off),
            self.got
        )
    }
}

fn mm(v: f32) -> String {
    if v.is_finite() {
        format!("{v:.2}")
    } else {
        "-".into()
    }
}

fn describe(p: &Placed) -> String {
    match p {
        Placed::Ellipse { size, .. } if p.is_circle() => format!("circle Ø{:.2}", size[0]),
        Placed::Ellipse { size, rotation, .. } => {
            format!("ellipse {:.2}×{:.2} {rotation:.0}°", size[0], size[1])
        }
        Placed::Rect {
            size,
            radius,
            rotation,
            ..
        } => format!(
            "rect {:.2}×{:.2} r{:.2} {rotation:.0}°",
            size[0], size[1], radius
        ),
        Placed::Polygon { points, handles } => {
            let c = corners_of(points, handles);
            let round: Vec<String> = (c.iter())
                .filter(|c| c.1 > 0.0)
                .map(|c| format!("{:.1}", c.1))
                .collect();
            if round.is_empty() {
                format!("polygon {}c", c.len())
            } else {
                format!("polygon {}c r[{}]", c.len(), round.join(" "))
            }
        }
    }
}

/// What was found on a sheet compared with what was expected: a line for the outline
/// and for each hole, and the shapes found that no hole expected matches.
struct Report {
    lines: Vec<Line>,
    extra: Vec<String>,
    unrecognized: usize,
    /// Why detection refused the sheet, when it did.
    problem: Option<String>,
}

impl Report {
    fn text(&self, title: &str) -> String {
        let mut s = format!("== {title}\n");
        if let Some(p) = &self.problem {
            s += &format!("refused: {p}\n");
        }
        for l in &self.lines {
            s += &l.text();
            s.push('\n');
        }
        for e in &self.extra {
            s += &format!("extra: {e}\n");
        }
        if self.unrecognized > 0 {
            s += &format!("unrecognized: {}\n", self.unrecognized);
        }
        s
    }
}

/// A sheet: its image, its size in mm, where the panel's top-left corner is on it (mm),
/// and the outline and holes expected.
struct Sheet {
    file: String,
    image_mm: P2,
    origin: P2,
    outline: Expected,
    holes: Vec<Expected>,
}

/// Detects the shapes on `sheet` and compares them with what is expected.
fn evaluate(sheet: &Sheet) -> Report {
    let path = fixtures().join(&sheet.file);
    let origin = sheet.origin;
    let png = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let img = image::load_from_memory(&png).unwrap();
    // The image's top-left corner on the page's.
    let image_mm = sheet.image_mm;
    let placement = Placement::image([
        image_mm[0] / img.width() as f32,
        image_mm[1] / img.height() as f32,
    ]);
    let shapes = match detect(&png, &placement) {
        Ok(s) => s,
        // Refused: nothing found, and why.
        Err(p) => {
            let missing = |e: &Expected| Line {
                name: e.name.clone(),
                found: false,
                offered: false,
                picked: false,
                size_err: f32::INFINITY,
                off: f32::INFINITY,
                got: String::new(),
            };
            return Report {
                lines: std::iter::once(&sheet.outline)
                    .chain(&sheet.holes)
                    .map(missing)
                    .collect(),
                extra: Vec::new(),
                unrecognized: 0,
                problem: Some(format!("{p:?}")),
            };
        }
    };
    let one = |p: &Placed| Got {
        pick: p.clone(),
        options: vec![p.clone()],
    };
    let chosen = |c: &Choice| Got {
        pick: c.options[c.default_pick()].clone(),
        options: c.options.clone(),
    };
    let mut got: Vec<Got> = shapes.groups.iter().flatten().map(one).collect();
    got.extend(shapes.choices.iter().filter(|c| !c.outline).map(chosen));
    let found_outline = (shapes.outline.as_ref().map(one))
        .or_else(|| shapes.choices.iter().find(|c| c.outline).map(chosen));
    let line = |e: &Expected, g: Option<&Got>| {
        let Some(g) = g else {
            return Line {
                name: e.name.clone(),
                found: false,
                offered: false,
                picked: false,
                size_err: f32::INFINITY,
                off: f32::INFINITY,
                got: String::new(),
            };
        };
        let best = (g.options.iter())
            .filter_map(|p| error(e, p, origin))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let fallback = || {
            let c = g.pick.center();
            (
                f32::INFINITY,
                (c[0] - origin[0] - e.center[0]).hypot(c[1] - origin[1] - e.center[1]),
            )
        };
        let (size_err, off) = best.unwrap_or_else(fallback);
        Line {
            name: e.name.clone(),
            found: true,
            offered: best.is_some(),
            picked: error(e, &g.pick, origin).is_some(),
            size_err,
            off,
            got: (g.options.iter())
                .map(|p| {
                    let d = describe(p);
                    if *p == g.pick { format!("[{d}]") } else { d }
                })
                .collect::<Vec<_>>()
                .join(" | "),
        }
    };
    let mut lines = vec![line(&sheet.outline, found_outline.as_ref())];
    // Nearest first, each shape found matched once.
    let holes = &sheet.holes;
    let mut taken = vec![false; got.len()];
    let mut pairs: Vec<(usize, usize, f32)> = Vec::new();
    for (i, e) in holes.iter().enumerate() {
        for (j, g) in got.iter().enumerate() {
            let c = g.pick.center();
            let d = (c[0] - origin[0] - e.center[0]).hypot(c[1] - origin[1] - e.center[1]);
            if d <= e.reach() {
                pairs.push((i, j, d));
            }
        }
    }
    pairs.sort_by(|a, b| a.2.total_cmp(&b.2));
    let mut matched = vec![None; holes.len()];
    for (i, j, _) in pairs {
        if matched[i].is_none() && !taken[j] {
            matched[i] = Some(j);
            taken[j] = true;
        }
    }
    for (i, e) in holes.iter().enumerate() {
        lines.push(line(e, matched[i].map(|j| &got[j])));
    }
    let extra = (got.iter().zip(&taken))
        .filter(|(_, t)| !**t)
        .map(|(g, _)| {
            let c = g.pick.center();
            format!(
                "{} at ({:.2}, {:.2})",
                describe(&g.pick),
                c[0] - origin[0],
                c[1] - origin[1]
            )
        })
        .collect();
    Report {
        lines,
        extra,
        unrecognized: shapes.unrecognized,
        problem: None,
    }
}

/// A JSON file of the fixtures, read.
fn json(name: &str) -> Value {
    let path = fixtures().join(name);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn num(v: &Value) -> f32 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}")) as f32
}

fn pair(v: &Value) -> P2 {
    [num(&v[0]), num(&v[1])]
}

fn holes(v: &Value) -> Vec<Expected> {
    (v.as_array().into_iter().flatten())
        .map(Expected::read)
        .collect()
}

/// The panel's outline when it is a rounded rectangle `size` mm.
fn rect_outline(size: P2, radius: f32) -> Expected {
    Expected {
        name: "outline".into(),
        kind: Kind::Rect {
            w: size[0],
            h: size[1],
            r: radius,
        },
        center: [size[0] / 2.0, size[1] / 2.0],
    }
}

/// The panel's outline when it is a rectangle with notches cut in its sides: its corners,
/// each notch's two at its mouth and two inside.
fn notched_outline(v: &Value) -> Expected {
    let [w, h] = pair(&v["panel_mm"]);
    let (outer, mouth) = (num(&v["outer_corner_R"]), num(&v["notch_mouth_corner_R"]));
    let mut corners: Vec<Corner> = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]
        .into_iter()
        .map(|p| (p, outer))
        .collect();
    for (side, notch) in v["notches"].as_object().into_iter().flatten() {
        let b = &notch["bounds_mm"];
        let [x0, y0, x1, y1] = [num(&b[0]), num(&b[1]), num(&b[2]), num(&b[3])];
        let inner = num(&notch["inner_corner_R"]);
        // Its mouth on the panel's edge, its inside within.
        let (mouths, insides) = match side.as_str() {
            "top" => ([[x0, 0.0], [x1, 0.0]], [[x0, y1], [x1, y1]]),
            "bottom" => ([[x0, h], [x1, h]], [[x0, y0], [x1, y0]]),
            "left" => ([[0.0, y0], [0.0, y1]], [[x1, y0], [x1, y1]]),
            "right" => ([[w, y0], [w, y1]], [[x0, y0], [x0, y1]]),
            other => panic!("unknown side {other}"),
        };
        corners.extend(mouths.map(|p| (p, mouth)));
        corners.extend(insides.map(|p| (p, inner)));
    }
    Expected {
        name: "outline".into(),
        kind: Kind::Polygon { corners },
        center: [w / 2.0, h / 2.0],
    }
}

/// Every sheet: the all-in-one sheet, the outline variants, the scanned panels, the router
/// plate, then the bleed and crop mark scenarios.
fn sheets() -> Vec<Sheet> {
    let all = json("detect_all_in_one_expected_values.json");
    let margin = num(&all["margin_mm"]);
    let px = pair(&all["image_px"]);
    let mm_per_px = num(&all["mm_per_px"]);
    let mut out = vec![Sheet {
        file: all["file"].as_str().unwrap().into(),
        image_mm: [px[0] * mm_per_px, px[1] * mm_per_px],
        origin: [margin, margin],
        outline: notched_outline(&all),
        holes: holes(&all["holes"]),
    }];
    let variants = json("detect_outline_variants_expected_values.json");
    let margin = num(&variants["margin_mm"]);
    for (file, v) in variants["files"].as_object().into_iter().flatten() {
        out.push(Sheet {
            file: file.clone(),
            image_mm: pair(&variants["image_mm"]),
            origin: [margin, margin],
            outline: rect_outline(pair(&variants["panel_mm"]), num(&v["outline_radius_mm"])),
            holes: Vec::new(),
        });
    }
    // A scanned panel, then the same with artwork-like tones on it: light patches, white
    // specks, white spots against holes.
    let panel = json("detect_panel_expected_values.json");
    let px = pair(&panel["image_px"]);
    let mm_per_px = num(&panel["mm_per_px"]);
    for file in panel["files"].as_array().into_iter().flatten() {
        let mut outline = Expected::read(&panel["outline"]);
        outline.name = "outline".into();
        out.push(Sheet {
            file: file.as_str().unwrap().into(),
            image_mm: [px[0] * mm_per_px, px[1] * mm_per_px],
            origin: [0.0, 0.0],
            outline,
            holes: holes(&panel["holes"]),
        });
    }
    // A scanned plate whose outline and window are straight lines and circle's arcs.
    let plate = json("detect_router_plate_expected_values.json");
    let px = pair(&plate["image_px"]);
    let mm_per_px = num(&plate["mm_per_px"]);
    let mut outline = Expected::read(&plate["outline"]);
    outline.name = "outline".into();
    out.push(Sheet {
        file: plate["file"].as_str().unwrap().into(),
        image_mm: [px[0] * mm_per_px, px[1] * mm_per_px],
        origin: [0.0, 0.0],
        outline,
        holes: holes(&plate["holes"]),
    });
    // Panels with bleed, safe-zone and crop mark lines around or inside them, which are
    // no part of the outline.
    for name in [
        "detect_bleed_expected_values.json",
        "detect_cutmarks_expected_values.json",
    ] {
        let v = json(name);
        let margin = num(&v["margin_mm"]);
        let px = pair(&v["image_px"]);
        let mm_per_px = num(&v["mm_per_px"]);
        for (file, f) in v["files"].as_object().into_iter().flatten() {
            let o = &f["expected_outline"];
            let size = [num(&o["width"]), num(&o["height"])];
            let mut outline = rect_outline(size, num(&o["corner_R"]));
            outline.center = [num(&o["x"]) + size[0] / 2.0, num(&o["y"]) + size[1] / 2.0];
            out.push(Sheet {
                file: file.clone(),
                image_mm: [px[0] * mm_per_px, px[1] * mm_per_px],
                origin: [margin, margin],
                outline,
                holes: Vec::new(),
            });
        }
    }
    out
}

/// The reports of every sheet, by file name.
fn reports() -> Vec<(String, Report)> {
    // Each sheet on a thread of its own: they take a while one after the other.
    let sheets = sheets();
    std::thread::scope(|scope| {
        let runs: Vec<_> = (sheets.iter())
            .map(|s| scope.spawn(move || (s.file.clone(), evaluate(s))))
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    })
}

/// Prints how detection does on every sheet:
/// `cargo test detection_report -- --ignored --nocapture`.
#[test]
#[ignore]
fn detection_report() {
    let reports = reports();
    if std::env::var("DETECT_REPORT").is_ok_and(|v| v == "full") {
        for (name, report) in &reports {
            println!("{}", report.text(name));
        }
        return;
    }
    println!("{}", summary(&reports));
}

#[test]
fn the_summary_counts_each_sheet_and_lists_what_to_look_at() {
    let line = |name: &str, found: bool, size_err: f32| Line {
        name: name.into(),
        found,
        offered: found,
        picked: found,
        size_err,
        off: 0.0,
        got: "x".repeat(80),
    };
    let report = Report {
        lines: vec![
            line("outline", true, 0.1),
            line("circle Ø3", false, f32::INFINITY),
        ],
        extra: vec!["circle Ø1".into()],
        unrecognized: 0,
        problem: None,
    };
    let s = summary(&[("detect_sheet_300dpi.png".into(), report)]);
    let row = s.lines().find(|l| l.starts_with("sheet ")).map(|_| ());
    assert!(row.is_some(), "{s}");
    assert!(
        s.lines().any(|l| l.split_whitespace().collect::<Vec<_>>()
            == ["sheet", "2", "1", "0", "0", "1", "1", "0.10", "0.00"]),
        "{s}"
    );
    assert!(s.contains("  circle Ø3") && s.contains("missing"), "{s}");
    assert!(s.contains("  extra: circle Ø1"), "{s}");
    // The outline, within the errors allowed, isn't listed; a long text is cut.
    assert!(!s.contains("  outline"), "{s}");
    assert!(!s.contains(&"x".repeat(60)), "{s}");
}

/// Errors larger than this, in mm, are listed in the summary.
const NOTABLE: f32 = 0.5;

/// A sheet's file name, short: without its detect_ prefix, its resolution (_300dpi) and
/// its .png.
fn short(name: &str) -> &str {
    let name = name.strip_prefix("detect_").unwrap_or(name);
    let name = name.strip_suffix(".png").unwrap_or(name);
    match name.rsplit_once('_') {
        Some((head, dpi))
            if dpi.ends_with("dpi") && dpi[..dpi.len() - 3].parse::<u32>().is_ok() =>
        {
            head
        }
        _ => name,
    }
}

/// `text` cut to `n` characters, an ellipsis ending it when cut.
fn cut(text: &str, n: usize) -> String {
    if text.chars().count() <= n {
        return text.to_owned();
    }
    text.chars().take(n - 1).chain(['…']).collect()
}

/// The reports in short: a row per sheet (how many shapes of each status, extra shapes
/// found, the largest errors), then the shapes to look at: of the wrong kind, missing,
/// or off by more than [NOTABLE].
fn summary(reports: &[(String, Report)]) -> String {
    let width = (reports.iter().map(|(n, _)| short(n).len()).max()).unwrap_or(5);
    let row = |cells: [String; 9]| {
        let [a, b, c, d, e, f, g, h, i] = cells;
        format!("{a:<width$}  {b:>6} {c:>4} {d:>10} {e:>5} {f:>7} {g:>5} {h:>9} {i:>9}\n")
    };
    let mut s = row([
        "sheet",
        "shapes",
        "ok",
        "not picked",
        "wrong",
        "missing",
        "extra",
        "max size",
        "max place",
    ]
    .map(String::from));
    let mut notable = String::new();
    let mut totals = [0usize; 6];
    for (name, r) in reports {
        let count = |st: &str| r.lines.iter().filter(|l| l.status() == st).count();
        let worst = |f: fn(&Line) -> f32| {
            (r.lines.iter().map(f).filter(|v| v.is_finite()))
                .fold(None, |m: Option<f32>, v| Some(m.map_or(v, |m| m.max(v))))
                .map_or("-".to_owned(), |v| format!("{v:.2}"))
        };
        let counts = [
            r.lines.len(),
            count("ok"),
            count("not picked"),
            count("WRONG KIND"),
            count("MISSING"),
            r.extra.len() + r.unrecognized,
        ];
        for (t, v) in totals.iter_mut().zip(counts) {
            *t += v;
        }
        let [n, ok, np, wrong, missing, extra] = counts.map(|v| v.to_string());
        let (size, place) = (worst(|l| l.size_err), worst(|l| l.off));
        s += &row([
            short(name).into(),
            n,
            ok,
            np,
            wrong,
            missing,
            extra,
            size,
            place,
        ]);
        let mut lines = Vec::new();
        if let Some(p) = &r.problem {
            lines.push(format!("  refused: {p}"));
        }
        for l in &r.lines {
            let why = match l.status() {
                "MISSING" => "missing".to_owned(),
                "WRONG KIND" => "wrong kind".to_owned(),
                _ if !l.size_err.is_finite() => "corners differ".to_owned(),
                _ if l.size_err > NOTABLE => format!("size off {:.2}", l.size_err),
                _ if l.off > NOTABLE => format!("place off {:.2}", l.off),
                _ => continue,
            };
            lines.push(format!(
                "  {:<34} {:<15} found {}",
                l.name,
                why,
                cut(&l.got, 60)
            ));
        }
        for e in &r.extra {
            lines.push(format!("  extra: {e}"));
        }
        if !lines.is_empty() {
            notable += &format!("{}\n{}\n", short(name), lines.join("\n"));
        }
    }
    let [n, ok, np, wrong, missing, extra] = totals.map(|v| v.to_string());
    s += &row([
        "total".into(),
        n,
        ok,
        np,
        wrong,
        missing,
        extra,
        String::new(),
        String::new(),
    ]);
    if !notable.is_empty() {
        s += &format!(
            "\nTo look at (wrong kind, missing, corners or sizes off by more than {NOTABLE} mm):\n{notable}"
        );
    }
    s
}

/// Where the results recorded to compare with are.
fn baseline_path() -> PathBuf {
    fixtures().join("baseline.json")
}

/// A report as recorded: each line's status and errors (`null` for none), and how many
/// shapes were found that nothing expected matches.
fn recorded(report: &Report) -> Value {
    let v = |x: f32| {
        if x.is_finite() {
            serde_json::json!((x as f64 * 100.0).round() / 100.0)
        } else {
            Value::Null
        }
    };
    let lines: Vec<Value> = (report.lines.iter())
        .map(|l| {
            serde_json::json!({
                "name": l.name,
                "status": l.status(),
                "size": v(l.size_err),
                "place": v(l.off),
            })
        })
        .collect();
    serde_json::json!({
        "lines": lines,
        "extra": report.extra.len(),
        "unrecognized": report.unrecognized,
        "problem": report.problem,
    })
}

/// How good a status is: higher is better.
fn rank(status: &str) -> u8 {
    match status {
        "ok" => 3,
        "not picked" => 2,
        "WRONG KIND" => 1,
        _ => 0,
    }
}

/// Errors may grow by this much (mm) before a line counts as worse: what a change of a
/// pixel's rounding moves.
const SLACK: f64 = 0.05;

/// What got worse and what got better from `before` to `now` (two recorded reports).
fn compare(before: &Value, now: &Value) -> (Vec<String>, Vec<String>) {
    let (mut worse, mut better) = (Vec::new(), Vec::new());
    let empty = Vec::new();
    let lines = |v: &Value| v["lines"].as_array().unwrap_or(&empty).clone();
    let (was, is) = (lines(before), lines(now));
    if was.len() != is.len() {
        worse.push(format!("{} lines, {} recorded", is.len(), was.len()));
        return (worse, better);
    }
    let err = |v: &Value| v.as_f64().unwrap_or(f64::INFINITY);
    let show = |e: f64| {
        if e.is_finite() {
            format!("{e:.2}")
        } else {
            "-".into()
        }
    };
    for (i, (a, b)) in was.iter().zip(&is).enumerate() {
        let name = format!("{i} {}", b["name"].as_str().unwrap_or_default());
        let (sa, sb) = (
            a["status"].as_str().unwrap_or_default(),
            b["status"].as_str().unwrap_or_default(),
        );
        let mut say = |what: &str, from: String, to: String, up: bool| {
            let line = format!("{name}: {what} {from} -> {to}");
            if up {
                better.push(line)
            } else {
                worse.push(line)
            }
        };
        if rank(sb) != rank(sa) {
            say("status", sa.into(), sb.into(), rank(sb) > rank(sa));
        }
        for key in ["size", "place"] {
            let (ea, eb) = (err(&a[key]), err(&b[key]));
            let changed = !(ea.is_infinite() && eb.is_infinite()) && (eb - ea).abs() > SLACK;
            if changed || ea.is_infinite() != eb.is_infinite() {
                say(key, show(ea), show(eb), eb < ea);
            }
        }
    }
    if before["problem"] != now["problem"] {
        let line = format!("refused: {} -> {}", before["problem"], now["problem"]);
        if now["problem"].is_null() {
            better.push(line)
        } else {
            worse.push(line)
        }
    }
    for key in ["extra", "unrecognized"] {
        let (a, b) = (before[key].as_u64(), now[key].as_u64());
        if b > a {
            worse.push(format!("{key}: {a:?} -> {b:?}"));
        } else if b < a {
            better.push(format!("{key}: {a:?} -> {b:?}"));
        }
    }
    (worse, better)
}

/// Detection does no worse on any sheet than the results recorded in `baseline.json`,
/// and no better either without them recorded again, so that each change shows in it:
/// `DETECT_BASELINE=update cargo test detection_is_no_worse` records them.
#[test]
fn detection_is_no_worse_than_recorded() {
    let reports = reports();
    let now: serde_json::Map<String, Value> = (reports.iter())
        .map(|(name, r)| (name.clone(), recorded(r)))
        .collect();
    let now = Value::Object(now);
    let path = baseline_path();
    if std::env::var("DETECT_BASELINE").as_deref() == Ok("update") {
        let text = serde_json::to_string_pretty(&now).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
        println!("Results recorded in {}.", path.display());
        return;
    }
    let before: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| panic!("no results recorded in {}", path.display()));
    let (mut worse, mut better) = (Vec::new(), Vec::new());
    let sheets = |v: &Value| v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>());
    if sheets(&before) != sheets(&now) {
        worse.push(format!(
            "sheets {:?}, recorded {:?}",
            sheets(&now),
            sheets(&before)
        ));
    }
    for (name, report) in &reports {
        let (w, b) = compare(&before[name], &now[name]);
        if !w.is_empty() || !b.is_empty() {
            println!("{}", report.text(name));
        }
        worse.extend(w.into_iter().map(|l| format!("{name}: {l}")));
        better.extend(b.into_iter().map(|l| format!("{name}: {l}")));
    }
    assert!(
        worse.is_empty(),
        "detection got worse:\n{}",
        worse.join("\n")
    );
    assert!(
        better.is_empty(),
        "detection got better: record it with make evaluate-detection BASELINE=update\n{}",
        better.join("\n")
    );
    println!(
        "No change from the results recorded ({} sheets).",
        reports.len()
    );
}
