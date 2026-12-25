//! Finding a panel's outline and holes on an image (a PNG or JPEG scan, photo or
//! drawing of the panel).
//!
//! The image is checked first ([`Problem`]): large enough, sharp enough, two clear tones
//! (Otsu's threshold must split it well), and a panel standing clear of the image's edges.
//! Then it is split in two at that threshold. The background is the tone along the edges;
//! the panel is the largest region of the other tone. Two kinds of image are read:
//!
//! - **Silhouettes**: the panel is solid (a scan of the plate, a filled drawing): its
//!   outline is its edge, its holes the regions of background inside it.
//! - **Line drawings**: the panel is thin lines: its outline is the largest region the
//!   lines close, its holes the other closed regions inside it, both grown by the lines'
//!   width so the shapes run along the lines' middle.
//!
//! Each region is fitted with an ellipse (a circle when round) or a rectangle with rounded
//! corners, kept only when the fit covers it closely: text and odd shapes are counted, not
//! guessed. When both cover it about as well (a near-circle that is also a rectangle with
//! fully rounded ends), the user chooses ([Choice]). Holes are then grouped by kind and
//! size, one element each.

use std::f32::consts::PI;

use image::GrayImage;

use crate::progress::{Progress, Step, Steps};
use crate::{P2, Placement};

/// The image files shapes can be detected on.
pub const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];
/// Smallest width or height of an image, in pixels.
pub const MIN_SIDE: usize = 200;
/// Fewest pixels per mm: below this, small holes are a few pixels across.
pub const MIN_PX_PER_MM: f32 = 2.0;
/// How well the threshold must split the image's tones (Otsu's separability, 0 to 1).
const MIN_SEPARABILITY: f32 = 0.85;
/// When no threshold splits the tones well (artwork on the panel, with every tone from
/// dark to near white), the background may still be plain paper: the edges' tone, flat.
/// Then a pixel is of the panel when it differs from that tone by more than this many
/// levels (or four times the edges' own spread, when more), so that only paper is
/// background, not the panel's light tones, nor a highlight whose grain sets it apart.
const PAPER_TOLERANCE: u8 = 2;
/// The most the edges' tones may spread (their median deviation from their middle) for
/// them to be plain paper; a dim or unevenly lit photo spreads more.
const MAX_PAPER_SPREAD: u8 = 6;
/// Specks of paper tone narrower than about twice this, in pixels, are taken as of the
/// panel (white specks in its artwork), so that one touching a hole isn't joined to it.
const SPECK_RADIUS: usize = 2;
/// On plain paper (see [PAPER_TOLERANCE]), how much the panel's tone must differ from the
/// paper's (darker, or lighter on dark paper) just around a hole (its pixels within [EDGE_BAND] of it, on average): a hole is cut,
/// its edge a sharp step to the plate, where a white area of the artwork fades into light
/// gray.
const EDGE_CONTRAST: f32 = 35.0;
/// As [EDGE_CONTRAST], for a region that is a circle: the artwork's light areas are seldom
/// round, so a hole edged by a light line, or cut through a light part of it, needs less;
/// a round highlight fading into the artwork still has less than this.
const ROUND_EDGE_CONTRAST: f32 = 22.0;
/// Width of the band around a hole whose tone [EDGE_CONTRAST] measures, in pixels.
const EDGE_BAND: usize = 3;
/// On plain paper, a hole joined to a white area of the artwork beside it is the circle
/// inside it whose edge the region's follows along at least this part of its way round
/// (a circle cut, the rest the artwork's): that circle is the hole.
const CIRCLE_SUPPORT: f32 = 0.6;
/// Part of the pixels along the image's edges that must be background.
const MIN_BORDER_AGREEMENT: f32 = 0.9;
/// Smallest part of the image the panel must cover.
const MIN_PANEL_AREA: f32 = 0.1;
/// Pixels of background added around an image with transparency (see [flatten]).
const TRANSPARENT_PAD: u32 = 4;
/// A panel filling at least this part of its box is solid (a silhouette), not lines.
const SOLID_FILL: f32 = 0.3;
/// Smallest hole kept, in mm across: smaller regions are text or dust.
pub const MIN_HOLE_MM: f32 = 2.5;
/// Pixels a fit may miss, as a part of the region's area, besides those along its edge.
const FIT_TOLERANCE: f32 = 0.06;
/// How far a traced polygon may stray from the region's outline, as a share of its
/// larger side (at least a pixel).
const TRACE_TOLERANCE: f32 = 0.01;
/// The least tolerance of a traced outline, in pixels: a pixel's steps stray by about as
/// much from the line they follow.
const MIN_TRACE_TOLERANCE: f32 = 1.0;
/// The largest tolerance of a traced outline, as a share of its larger side.
const MAX_TRACE_SHARE: f32 = 0.02;
/// Holes whose sizes differ by less than this part (or 0.5 mm) are one group.
const GROUP_TOLERANCE: f32 = 0.05;
/// Both fits within the tolerance, and missing pixel counts closer than this part of it:
/// the user chooses between them.
const AMBIGUOUS: f32 = 0.5;
/// An ellipse whose width and height differ by less than this part may be a circle
/// scanned a little out of round: the user is offered both.
const NEAR_ROUND: f32 = 0.1;

/// Largest width or height of the image shapes are detected on, in pixels: a larger one
/// is reduced to it first (at 4096 px across
/// 300 mm, a pixel is 0.07 mm: finer than the sizes' 0.1 mm), so that a large scan
/// takes a moment, not seconds, and less memory.
pub const MAX_DETECT_SIDE: u32 = 4096;
/// Share of the progress bar taken by reading the image (decoding, reducing, making it
/// gray), then by finding its regions; fitting the shapes takes the rest.
const READ_SHARE: f32 = 0.3;
const REGIONS_SHARE: f32 = 0.4;

/// Why shapes can't be detected on an image, or the panel found on it to center it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Problem {
    /// Not an image file (a vector drawing such as a DXF or an SVG), or not loaded.
    NotImage,
    /// Fewer than [MIN_SIDE] pixels wide or high.
    TooSmall,
    /// Fewer than [MIN_PX_PER_MM] pixels per mm at the image's scale.
    LowResolution { px_per_mm: f32 },
    /// No threshold splits its tones clearly: a dim, blurred or unevenly lit photo.
    LowContrast,
    /// Its edges aren't one tone: the panel runs off the image, or the background isn't
    /// plain.
    Cropped,
    /// No region large enough to be the panel.
    NoPanel,
    /// The image's pixels can't be had: its file is missing or can't be decoded.
    Unreadable,
    /// The user canceled it.
    Canceled,
}

/// What it says, in English.
impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Problem::NotImage => write!(
                f,
                "Shapes can't be detected on this file: only on an image (PNG, JPEG)."
            ),
            Problem::TooSmall => write!(
                f,
                "The image is too small: it needs at least {MIN_SIDE} pixels on each side."
            ),
            Problem::LowResolution { px_per_mm } => write!(
                f,
                "The image has {px_per_mm:.1} pixels per mm at its size, fewer than {MIN_PX_PER_MM}. Use a finer scan, or check its size."
            ),
            Problem::LowContrast => write!(
                f,
                "The image has no two clear tones. Use a scan or a drawing of the panel, dark on light or light on dark, evenly lit."
            ),
            Problem::Cropped => write!(
                f,
                "The image's edges are not plain background. Leave a margin of plain background around the panel."
            ),
            Problem::NoPanel => write!(
                f,
                "No panel found: its shape must cover at least a tenth of the image."
            ),
            Problem::Unreadable => write!(f, "The image can't be read: it is missing or damaged."),
            Problem::Canceled => write!(f, "Detection was canceled."),
        }
    }
}

impl std::error::Error for Problem {}

/// A shape fitted to a region, in image pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    /// Width and height; equal for a circle.
    Ellipse { size: P2 },
    /// Width, height and corner radius.
    Rect { size: P2, radius: f32 },
}

/// A shape found: its center and fit, in image pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    pub center: P2,
    pub fit: Fit,
    /// Another fit covering the region about as well as `fit`: the user chooses.
    pub alt: Option<Fit>,
}

/// What [detect] found on an image.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Detection {
    /// The panel's outline, when it could be fitted.
    pub outline: Option<Found>,
    pub holes: Vec<Found>,
    /// The outline traced, when no shape fits it closely.
    pub outline_traced: Option<Traced>,
    /// The holes no shape fits closely, traced.
    pub traced: Vec<Traced>,
    /// Regions large enough to be holes that no shape fits closely and that could not be
    /// traced either.
    pub unrecognized: usize,
}

/// A region no shape fits closely, in image pixels: its outline as a polygon, and the
/// rounded rectangle closest to it, about `center`, for the user to choose from.
#[derive(Clone, Debug, PartialEq)]
pub struct Traced {
    pub points: Vec<P2>,
    /// Each point's Bezier handles, in and out, from the point: an arc is points joined
    /// by curves (a quarter turn at most each), a rounded corner two points joined by a
    /// curve. Empty when every side is straight.
    pub handles: Vec<[P2; 2]>,
    pub center: P2,
    pub rect: Fit,
}

/// A size of a shape found that the user can set (see [Placed::dimensions]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dim {
    Diameter,
    Width,
    Height,
    Radius,
}

/// A shape found, on the page: center and size in mm, clockwise rotation in degrees; or a
/// polygon, its corners on the page.
#[derive(Clone, Debug, PartialEq)]
pub enum Placed {
    Ellipse {
        center: P2,
        size: P2,
        rotation: f32,
    },
    Rect {
        center: P2,
        size: P2,
        rotation: f32,
        radius: f32,
    },
    /// A region no ellipse or rectangle fits, traced: its corners, clockwise on the page.
    /// An imported path's corners have Bezier handles: each corner's in and out, from the
    /// corner, as a path shape has them; none (empty) for straight sides.
    Polygon {
        points: Vec<P2>,
        handles: Vec<[P2; 2]>,
    },
}

impl Placed {
    pub fn size(&self) -> P2 {
        match self {
            Placed::Ellipse { size, .. } | Placed::Rect { size, .. } => *size,
            Placed::Polygon { .. } => {
                let (lo, hi) = self.polygon_bounds();
                [hi[0] - lo[0], hi[1] - lo[1]]
            }
        }
    }

    /// Its center on the page, in mm: a polygon's is the middle of its bounds.
    pub fn center(&self) -> P2 {
        match self {
            Placed::Ellipse { center, .. } | Placed::Rect { center, .. } => *center,
            Placed::Polygon { .. } => {
                let (lo, hi) = self.polygon_bounds();
                [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0]
            }
        }
    }

    /// A polygon's bounds, curves and all: its corners alone when its sides are straight.
    fn polygon_bounds(&self) -> (P2, P2) {
        match self {
            Placed::Polygon { points, handles } if handles.is_empty() => bounds_of(points),
            _ => bounds_of(&self.outline()),
        }
    }

    /// Its width and height in mm, before rotation; a polygon's bounds.
    pub fn dimensions_box(&self) -> P2 {
        self.size()
    }

    /// A polygon traced, not a fitted shape.
    pub fn is_polygon(&self) -> bool {
        matches!(self, Placed::Polygon { .. })
    }

    /// Gives it size `s`; a polygon keeps its own.
    fn set_size(&mut self, s: P2) {
        match self {
            Placed::Ellipse { size, .. } | Placed::Rect { size, .. } => *size = s,
            Placed::Polygon { .. } => {}
        }
    }

    /// Moves it by `d` mm on the page.
    pub fn translate(&mut self, d: P2) {
        match self {
            Placed::Ellipse { center, .. } | Placed::Rect { center, .. } => {
                *center = [center[0] + d[0], center[1] + d[1]];
            }
            Placed::Polygon { points, .. } => {
                for p in points {
                    *p = [p[0] + d[0], p[1] + d[1]];
                }
            }
        }
    }

    /// The sizes the user can set on it, with their values in mm: a circle's diameter; an
    /// ellipse's width and height; a rectangle's width, height and corner radius.
    pub fn dimensions(&self) -> Vec<(Dim, f32)> {
        match *self {
            Placed::Ellipse { size, .. } if self.is_circle() => vec![(Dim::Diameter, size[0])],
            Placed::Ellipse { size, .. } => vec![(Dim::Width, size[0]), (Dim::Height, size[1])],
            Placed::Rect { size, radius, .. } => vec![
                (Dim::Width, size[0]),
                (Dim::Height, size[1]),
                (Dim::Radius, radius),
            ],
            Placed::Polygon { .. } => Vec::new(),
        }
    }

    /// Sets one of its [dimensions](Self::dimensions) to `v` mm (more than 0; a radius
    /// can be 0), its center kept. A rectangle's corner radius stays at most half its
    /// shorter side.
    pub fn set_dimension(&mut self, dim: Dim, v: f32) {
        if !v.is_finite() || v < 0.0 || v == 0.0 && dim != Dim::Radius {
            return;
        }
        // Only what it has: a circle's diameter, not its width.
        if !self.dimensions().iter().any(|&(d, _)| d == dim) {
            return;
        }
        match (&mut *self, dim) {
            (Placed::Ellipse { size, .. }, Dim::Diameter) => *size = [v, v],
            (Placed::Ellipse { size, .. } | Placed::Rect { size, .. }, Dim::Width) => size[0] = v,
            (Placed::Ellipse { size, .. } | Placed::Rect { size, .. }, Dim::Height) => size[1] = v,
            (Placed::Rect { radius, .. }, Dim::Radius) => *radius = v,
            _ => return,
        }
        if let Placed::Rect { size, radius, .. } = self {
            *radius = radius.min(size[0].min(size[1]) / 2.0);
        }
    }

    /// How far `p` (on the page, mm) is from its edge: along the line from its center
    /// for an ellipse (close to the true distance near its edge).
    pub fn edge_distance(&self, p: P2) -> f32 {
        let local = |center: P2, rotation: f32| {
            let (sin, cos) = rotation.to_radians().sin_cos();
            let d = [p[0] - center[0], p[1] - center[1]];
            [d[0] * cos + d[1] * sin, -d[0] * sin + d[1] * cos]
        };
        match *self {
            Placed::Ellipse {
                center,
                size,
                rotation,
            } => {
                let [x, y] = local(center, rotation);
                let (a, b) = (size[0] / 2.0, size[1] / 2.0);
                let r = x.hypot(y);
                if r < 1e-6 || a <= 0.0 || b <= 0.0 {
                    return a.min(b);
                }
                let q = ((x / a).powi(2) + (y / b).powi(2)).sqrt();
                (r - r / q).abs()
            }
            Placed::Rect {
                center,
                size,
                rotation,
                radius,
            } => {
                let [x, y] = local(center, rotation);
                let r = radius.clamp(0.0, size[0].min(size[1]) / 2.0);
                let q = [x.abs() - (size[0] / 2.0 - r), y.abs() - (size[1] / 2.0 - r)];
                let out = q[0].max(0.0).hypot(q[1].max(0.0));
                (out + q[0].max(q[1]).min(0.0) - r).abs()
            }
            Placed::Polygon { .. } => {
                let ring = self.outline();
                ring.windows(2)
                    .map(|w| off_segment(p, w[0], w[1]))
                    .fold(f32::MAX, f32::min)
            }
        }
    }

    /// A round ellipse.
    pub fn is_circle(&self) -> bool {
        matches!(self, Placed::Ellipse { size, .. } if size[0] == size[1])
    }

    /// Points along its edge on the page, in mm, as a closed ring (the last point joins
    /// the first): to draw it before it is added.
    pub fn outline(&self) -> Vec<P2> {
        let (center, rotation, local): (P2, f32, Vec<P2>) = match *self {
            Placed::Polygon {
                ref points,
                ref handles,
            } => {
                let n = points.len();
                let mut ring = Vec::new();
                for i in 0..n {
                    let (a, b) = (points[i], points[(i + 1) % n]);
                    let handle = |j: usize, k: usize| handles.get(j).map_or([0.0; 2], |h| h[k]);
                    let (out, into) = (handle(i, 1), handle((i + 1) % n, 0));
                    ring.push(a);
                    if out == [0.0; 2] && into == [0.0; 2] {
                        continue;
                    }
                    // The curve to the next corner, in short lines.
                    let c = [
                        a,
                        [a[0] + out[0], a[1] + out[1]],
                        [b[0] + into[0], b[1] + into[1]],
                        b,
                    ];
                    for s in 1..16 {
                        let t = s as f32 / 16.0;
                        let u = 1.0 - t;
                        let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                        ring.push([0, 1].map(|k| (0..4).map(|j| w[j] * c[j][k]).sum()));
                    }
                }
                ring.extend(points.first());
                return ring;
            }
            Placed::Ellipse {
                center,
                size,
                rotation,
            } => {
                let n = 72;
                let ring = (0..n)
                    .map(|i| {
                        let a = i as f32 / n as f32 * 2.0 * PI;
                        [size[0] / 2.0 * a.cos(), size[1] / 2.0 * a.sin()]
                    })
                    .collect();
                (center, rotation, ring)
            }
            Placed::Rect {
                center,
                size,
                rotation,
                radius,
            } => {
                let r = radius.clamp(0.0, size[0].min(size[1]) / 2.0);
                let (hw, hh) = (size[0] / 2.0 - r, size[1] / 2.0 - r);
                let mut ring = Vec::new();
                // Each corner's quarter circle, clockwise from the bottom right (y down).
                for k in 0..4 {
                    let start = k as f32 * PI / 2.0;
                    let mid = start + PI / 4.0;
                    let c = [hw * mid.cos().signum(), hh * mid.sin().signum()];
                    let steps = if r > 0.0 { 12 } else { 0 };
                    for s in 0..=steps {
                        let a = start + s as f32 / steps.max(1) as f32 * PI / 2.0;
                        ring.push([c[0] + r * a.cos(), c[1] + r * a.sin()]);
                    }
                }
                ring.dedup();
                (center, rotation, ring)
            }
        };
        // Turned clockwise on the page (y down), about its center.
        let (sin, cos) = rotation.to_radians().sin_cos();
        local
            .into_iter()
            .map(|[x, y]| [center[0] + x * cos - y * sin, center[1] + x * sin + y * cos])
            .collect()
    }
}

/// What [detect_with] found on an image, on the page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shapes {
    /// The outline, unless it is among the `choices`.
    pub outline: Option<Placed>,
    /// The holes, in groups of one kind and size (see [group]), but those among the
    /// `choices`.
    pub groups: Vec<Vec<Placed>>,
    /// Regions large enough to be holes that no shape fits closely.
    pub unrecognized: usize,
    /// Paths of an imported drawing left out by the caller (lines that don't close,
    /// shapes outside the outline or inside a hole); detection leaves it at 0.
    pub ignored: usize,
    /// Shapes two fits suit about as well, for the user to choose (see [Shapes::resolve]).
    pub choices: Vec<Choice>,
}

/// A shape found that several fits suit about as well: the user chooses one.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// The panel's outline, not a hole.
    pub outline: bool,
    /// The fits, the closer first: two of an ellipse, a circle and a rounded rectangle.
    pub options: Vec<Placed>,
}

impl Choice {
    /// The fit picked to start with: the circle when the choice is between a circle and
    /// an ellipse (a hole is most likely round), else the closer.
    pub fn default_pick(&self) -> usize {
        let ellipse = |p: &Placed| matches!(p, Placed::Ellipse { .. }) && !p.is_circle();
        let circle = self.options.iter().position(Placed::is_circle);
        // A rounded rectangle is easier to change than a polygon.
        let rect = self
            .options
            .iter()
            .position(|p| matches!(p, Placed::Rect { .. }));
        match (circle, rect) {
            (Some(i), _) if self.options.iter().any(ellipse) => i,
            (_, Some(i)) if self.options.iter().any(Placed::is_polygon) => i,
            _ => 0,
        }
    }

    /// Moves the shape by `d` mm on the page, in every fit.
    pub fn translate(&mut self, d: P2) {
        for p in &mut self.options {
            p.translate(d);
        }
    }
}

impl Shapes {
    /// The shapes with the user's choices made: `picks` holds the fit chosen for each of
    /// the `choices` ([Choice::default_pick] for those it lacks), `None` for one the user
    /// dismissed, which is left out. The holes are grouped again,
    /// `typed` saying for each of the `choices` whether the user typed the fit's sizes:
    /// a group with such a hole takes its sizes, not the group's average (see
    /// [group_typed]).
    pub fn resolve(&self, picks: &[Option<usize>], typed: &[bool]) -> Shapes {
        let mut outline = self.outline.clone();
        let mut holes: Vec<(Placed, bool)> = self
            .groups
            .iter()
            .flatten()
            .map(|p| (p.clone(), false))
            .collect();
        for (i, c) in self.choices.iter().enumerate() {
            let pick = match picks.get(i) {
                Some(Some(pick)) => *pick,
                Some(None) => continue,
                None => c.default_pick(),
            };
            let Some(p) = c.options.get(pick).or(c.options.first()).cloned() else {
                continue;
            };
            if c.outline {
                outline = Some(p);
            } else {
                holes.push((p, typed.get(i).copied().unwrap_or(false)));
            }
        }
        Shapes {
            outline,
            groups: group_typed(holes),
            unrecognized: self.unrecognized,
            ignored: self.ignored,
            choices: Vec::new(),
        }
    }
}

/// The kind of a shape: 0 for a circle, 1 for an ellipse, 2 for a rectangle.
fn kind(p: &Placed) -> u8 {
    match p {
        _ if p.is_circle() => 0,
        Placed::Ellipse { .. } => 1,
        Placed::Rect { .. } => 2,
        Placed::Polygon { .. } => 3,
    }
}

/// Whether two shapes are of one kind and size, as [group] puts them together.
fn alike(a: &Placed, b: &Placed) -> bool {
    // Each polygon is a shape of its own.
    !a.is_polygon()
        && kind(a) == kind(b)
        && size_close(a.size()[0], b.size()[0])
        && size_close(a.size()[1], b.size()[1])
}

/// How closely a traced outline (a polygon of lines and arcs) follows the edge it is traced
/// on: how far its lines and arcs may stray from it. The finer, the more points. Circles,
/// ellipses and rounded rectangles are fitted whatever it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Tolerance {
    /// By the outline's size: a quarter of a hundredth of its larger side, from 1.25 to 3
    /// pixels of the image.
    #[default]
    Auto,
    /// 0.5 mm: few points, a rough edge made smooth.
    Coarse,
    /// 0.2 mm.
    Fine,
    /// 0.1 mm.
    Finest,
    /// 0.05 mm: as close as the image's pixels allow, at 500 dpi or less.
    Ultra,
    /// This many mm; a pixel when it is less (or no number), and a fiftieth of the
    /// outline's larger side when it is more.
    Mm(f32),
}

impl Tolerance {
    /// The tolerance in mm; `None` for [Tolerance::Auto].
    pub fn mm(self) -> Option<f32> {
        match self {
            Tolerance::Auto => None,
            Tolerance::Coarse => Some(0.5),
            Tolerance::Fine => Some(0.2),
            Tolerance::Finest => Some(0.1),
            Tolerance::Ultra => Some(0.05),
            Tolerance::Mm(mm) => Some(mm),
        }
    }
}

/// How [detect_with] detects; the default as [detect](crate::detect) does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Options {
    /// How closely traced outlines follow their edges.
    pub tolerance: Tolerance,
}

impl Options {
    /// These options with tolerance `tolerance`.
    pub fn with_tolerance(self, tolerance: Tolerance) -> Self {
        Self { tolerance }
    }
}

/// The shapes on `image` (a PNG or JPEG file), placed by `at` and detected as `options`
/// say; fails with what makes the image unfit. Says how far it is in `progress`, and stops (with [Problem::Canceled]) once it
/// is canceled there: it runs on a thread of its own.
pub fn detect_with(
    image: &[u8],
    at: &Placement,
    options: &Options,
    progress: &dyn Progress,
) -> Result<Shapes, Problem> {
    let progress = &Steps::new(progress);
    progress.set(Step::Reading, 0.0);
    let decoded = image::load_from_memory(image).map_err(|_| Problem::NotImage)?;
    let size_px = at.size_px.unwrap_or([decoded.width(), decoded.height()]);
    check(progress, READ_SHARE / 3.0)?;
    let decoded = reduced(decoded);
    check(progress, READ_SHARE * 2.0 / 3.0)?;
    let (img, pad) = flatten(&decoded);
    drop(decoded);
    check(progress, READ_SHARE)?;
    // The placement's pixels may be the image's at another size.
    let k = [
        size_px[0] as f32 / (img.width() - 2 * pad).max(1) as f32,
        size_px[1] as f32 / (img.height() - 2 * pad).max(1) as f32,
    ];
    let pad = pad as f32;
    let mm = [at.mm_per_px[0] * k[0], at.mm_per_px[1] * k[1]];
    // A scale that isn't positive and finite reads as no resolution at all.
    let px_per_mm = if mm.iter().all(|v| v.is_finite() && *v > 0.0) {
        1.0 / mm[0].max(mm[1]).max(1e-6)
    } else {
        0.0
    };
    let found = detect_gray_with(&img, px_per_mm, options.tolerance, progress)?;
    drop(img);
    let m = at.to_page;
    let rotation = at.rotation_deg;
    let place = |at: P2, fit: Fit| {
        let center = m.apply([(at[0] - pad) * k[0], (at[1] - pad) * k[1]]);
        match fit {
            Fit::Ellipse { size } => {
                // Round on the image, round on the page; a near-round one is left for
                // the user to choose.
                let round = size[0] == size[1];
                let size = [size[0] * mm[0], size[1] * mm[1]];
                let size = if round && size_close(size[0], size[1]) {
                    [(size[0] + size[1]) / 2.0; 2]
                } else {
                    size
                };
                Placed::Ellipse {
                    center,
                    size,
                    rotation,
                }
            }
            Fit::Rect { size, radius } => Placed::Rect {
                center,
                size: [size[0] * mm[0], size[1] * mm[1]],
                rotation,
                radius: radius * mm[0].min(mm[1]),
            },
        }
    };
    let mut shapes = Shapes {
        unrecognized: found.unrecognized,
        ..Shapes::default()
    };
    // A polygon traced, or the rounded rectangle of its box.
    let traced = |t: &Traced| {
        let points = t
            .points
            .iter()
            .map(|p| m.apply([(p[0] - pad) * k[0], (p[1] - pad) * k[1]]))
            .collect();
        // Handles are lengths: turned and scaled, not moved.
        let handles = (t.handles.iter())
            .map(|h| {
                h.map(|v| {
                    let v = [v[0] * k[0], v[1] * k[1]];
                    [m.a * v[0] + m.c * v[1], m.b * v[0] + m.d * v[1]]
                })
            })
            .collect();
        let mut rect = place(t.center, t.rect);
        round_sizes(&mut rect);
        let polygon = Placed::Polygon { points, handles };
        vec![polygon, rect]
    };
    // The fits of a shape, the closer first, and a circle after a near-round ellipse (in
    // place of a rounded rectangle, when the ellipse is the closer).
    let options = |f: &Found| {
        let mut v = vec![place(f.center, f.fit)];
        v.extend(f.alt.map(|alt| place(f.center, alt)));
        v.iter_mut().for_each(round_sizes);
        let ellipse = v.iter().position(|p| matches!(p, Placed::Ellipse { .. }));
        if let Some(i) = ellipse
            && let Placed::Ellipse {
                center,
                size,
                rotation,
            } = v[i]
            && !v[i].is_circle()
            && (size[0] - size[1]).abs() <= NEAR_ROUND * size[0].max(size[1])
        {
            let d = (size[0] + size[1]) / 2.0;
            let mut circle = Placed::Ellipse {
                center,
                size: [d, d],
                rotation,
            };
            round_sizes(&mut circle);
            v.insert(i + 1, circle);
            // The closer fit an ellipse this round, a rounded rectangle about as close is
            // one with fully rounded ends: the ellipse or the circle, not it.
            if i == 0 {
                v.retain(|p| !matches!(p, Placed::Rect { .. }));
            }
        }
        // Fits alike once rounded: one.
        v.dedup();
        v
    };
    if let Some(o) = &found.outline {
        match options(o) {
            v if v.len() > 1 => shapes.choices.push(Choice {
                outline: true,
                options: v,
            }),
            v => shapes.outline = v.first().cloned(),
        }
    } else if let Some(t) = &found.outline_traced {
        shapes.choices.push(Choice {
            outline: true,
            options: traced(t),
        });
    }
    let mut holes = Vec::new();
    let mut asked = Vec::new();
    for h in &found.holes {
        match options(h) {
            v if v.len() > 1 => asked.push(Choice {
                outline: false,
                options: v,
            }),
            v => holes.extend(v.first().cloned()),
        }
    }
    for t in &found.traced {
        asked.push(Choice {
            outline: false,
            options: traced(t),
        });
    }
    // One at a time, as read: top to bottom, then left to right.
    let at = |c: &Choice| c.options[0].center();
    asked.sort_by(|a, b| {
        at(a)[1]
            .total_cmp(&at(b)[1])
            .then(at(a)[0].total_cmp(&at(b)[0]))
    });
    shapes.choices.extend(asked);
    shapes.groups = group(holes);
    Ok(shapes)
}

/// Sets how far detection is (0 to 1), unless it was canceled.
fn check(progress: &Steps, fraction: f32) -> Result<(), Problem> {
    if progress.is_canceled() {
        return Err(Problem::Canceled);
    }
    let stage = progress.step();
    progress.set(stage, fraction);
    Ok(())
}

/// `img`, reduced to at most [MAX_DETECT_SIDE] pixels across if larger, keeping its
/// proportions.
fn reduced(img: image::DynamicImage) -> image::DynamicImage {
    reduced_to(img, MAX_DETECT_SIDE)
}

/// `img`, reduced to at most `max` pixels across if larger, keeping its proportions.
fn reduced_to(img: image::DynamicImage, max: u32) -> image::DynamicImage {
    let side = img.width().max(img.height());
    if side <= max {
        return img;
    }
    let k = max as f64 / side as f64;
    let w = ((img.width() as f64 * k).round() as u32).max(1);
    let h = ((img.height() as f64 * k).round() as u32).max(1);
    // Averaging each block of pixels: as good as a finer filter for edges at this
    // reduction, and several times quicker on a large scan.
    img.thumbnail_exact(w, h)
}

/// The image in gray, and the pixels added on each side. Its transparent parts are made
/// background: laid over white when what is opaque is mostly dark (a dark plate), over
/// black otherwise (the color under a transparent pixel is often the plate's, which would
/// hide holes and margins). An image with transparency gets [TRANSPARENT_PAD] pixels of
/// that background around it, as what lies outside it is transparent too: a plate cut out
/// to its edges then stands clear of them.
fn flatten(img: &image::DynamicImage) -> (GrayImage, u32) {
    // Converted once: a large image takes a while.
    if !img.color().has_alpha() {
        return (img.to_luma8(), 0);
    }
    let la = img.to_luma_alpha8();
    if la.pixels().all(|p| p.0[1] == 255) {
        let gray = la.pixels().map(|p| p.0[0]).collect();
        let gray = GrayImage::from_raw(la.width(), la.height(), gray);
        return (gray.expect("one byte per pixel"), 0);
    }
    let (sum, n) = la
        .pixels()
        .filter(|p| p.0[1] >= 128)
        .fold((0u64, 0u64), |(s, n), p| (s + p.0[0] as u64, n + 1));
    let back: u32 = if n > 0 && sum / n < 128 { 255 } else { 0 };
    let pad = TRANSPARENT_PAD;
    let (w, h) = (la.width(), la.height());
    let flat = GrayImage::from_fn(w + 2 * pad, h + 2 * pad, |x, y| {
        let (Some(x), Some(y)) = (x.checked_sub(pad), y.checked_sub(pad)) else {
            return image::Luma([back as u8]);
        };
        if x >= w || y >= h {
            return image::Luma([back as u8]);
        }
        let [l, a] = la.get_pixel(x, y).0;
        let (l, a) = (l as u32, a as u32);
        image::Luma([((l * a + back * (255 - a) + 127) / 255) as u8])
    });
    (flat, pad)
}

/// Whether two lengths in mm are the same within [GROUP_TOLERANCE], or 0.5 mm.
fn size_close(a: f32, b: f32) -> bool {
    (a - b).abs() <= (GROUP_TOLERANCE * a.max(b)).max(0.5)
}

/// Holes in groups of the same kind (circle, ellipse or rectangle) and size, the largest
/// first; each hole of a group gets the group's average size (and corner radius).
pub fn group(holes: Vec<Placed>) -> Vec<Vec<Placed>> {
    group_typed(holes.into_iter().map(|p| (p, false)).collect())
}

/// Holes of the same kind and size (within `EXACT_SIZE_MM`) in groups, the largest
/// first, their sizes kept as they are: for shapes read from a drawing, whose sizes are
/// exact, unlike those measured on an image. A shape turned a quarter, its sides
/// swapped, is the same size. Polygons are grouped when they are the same shape (see
/// `same_polygon`).
pub fn group_exact(holes: Vec<Placed>) -> Vec<Vec<Placed>> {
    let same = |a: f32, b: f32| (a - b).abs() <= EXACT_SIZE_MM;
    let sides = |p: &Placed| {
        let [w, h] = p.size();
        [w.min(h), w.max(h)]
    };
    let (polygons, shapes): (Vec<Placed>, Vec<Placed>) =
        holes.into_iter().partition(Placed::is_polygon);
    let mut groups: Vec<Vec<Placed>> = by_kind_and_size(
        shapes,
        |p| p,
        |a, b| {
            kind(a) == kind(b)
                && same(sides(a)[0], sides(b)[0])
                && same(sides(a)[1], sides(b)[1])
                && same(radius_of(a), radius_of(b))
        },
    );
    // Each with the first group of its shape: two shapes the same size needn't be the
    // same, so the same ones may not come in a row.
    let mut alike: Vec<Vec<Placed>> = Vec::new();
    for p in polygons {
        match alike.iter_mut().find(|g| same_polygon(&g[0], &p)) {
            Some(g) => g.push(p),
            None => alike.push(vec![p]),
        }
    }
    groups.extend(alike);
    groups.sort_by(|a, b| area(&b[0]).total_cmp(&area(&a[0])));
    groups
}

/// Whether polygons `a` and `b` are the same shape: one moved onto the other (not
/// turned nor mirrored), each corner, and its curve's handles, on the other's within
/// `EXACT_SIZE_MM`, counting from any of its corners, and either way round (a drawing's
/// copies of a shape may be drawn one way or the other).
fn same_polygon(a: &Placed, b: &Placed) -> bool {
    let (
        Placed::Polygon {
            points: pa,
            handles: ha,
        },
        Placed::Polygon {
            points: pb,
            handles: hb,
        },
    ) = (a, b)
    else {
        return false;
    };
    let n = pa.len();
    if n == 0 || pb.len() != n || ha.len() != hb.len() {
        return false;
    }
    let (ca, cb) = (a.center(), b.center());
    let near =
        |p: P2, q: P2| (p[0] - q[0]).abs() <= EXACT_SIZE_MM && (p[1] - q[1]).abs() <= EXACT_SIZE_MM;
    let at = |p: P2, c: P2| [p[0] - c[0], p[1] - c[1]];
    // `b`'s corner `j`, its handles in and out, walked forward or backward (then its
    // corners in the reverse order, each one's in handle its out one).
    let b_corner = |j: usize, back: bool| {
        let j = if back { n - 1 - j } else { j };
        let h = hb.get(j).map(|&[i, o]| if back { [o, i] } else { [i, o] });
        (at(pb[j], cb), h)
    };
    let corner = |i: usize, j: usize, back: bool| {
        let (p, h) = b_corner(j, back);
        near(at(pa[i], ca), p)
            && match (ha.get(i), h) {
                (Some(a), Some(b)) => near(a[0], b[0]) && near(a[1], b[1]),
                _ => true,
            }
    };
    [false, true]
        .into_iter()
        .any(|back| (0..n).any(|k| (0..n).all(|i| corner(i, (i + k) % n, back))))
}

/// Sizes read from a drawing this close (mm) are one size.
const EXACT_SIZE_MM: f32 = 0.01;

/// A shape's area as its bounds have it.
fn area(p: &Placed) -> f32 {
    p.size()[0] * p.size()[1]
}

/// A rectangle's corner radius; 0 for other shapes.
fn radius_of(p: &Placed) -> f32 {
    match p {
        Placed::Rect { radius, .. } => *radius,
        Placed::Ellipse { .. } | Placed::Polygon { .. } => 0.0,
    }
}

/// `items` (their shapes `shape` gives) sorted by kind, then the largest first, and cut
/// where two in a row aren't `alike`.
fn by_kind_and_size<T>(
    mut items: Vec<T>,
    shape: impl Fn(&T) -> &Placed,
    alike: impl Fn(&Placed, &Placed) -> bool,
) -> Vec<Vec<T>> {
    items.sort_by(|a, b| {
        let (a, b) = (shape(a), shape(b));
        kind(a).cmp(&kind(b)).then(area(b).total_cmp(&area(a)))
    });
    let mut groups: Vec<Vec<T>> = Vec::new();
    for h in items {
        match groups.last_mut() {
            Some(g) if alike(shape(&g[0]), shape(&h)) => g.push(h),
            _ => groups.push(vec![h]),
        }
    }
    groups
}

/// As [group], each hole saying whether the user typed its sizes: a group with such
/// holes gets their average size instead, the sizes typed kept as they are.
pub fn group_typed(holes: Vec<(Placed, bool)>) -> Vec<Vec<Placed>> {
    let groups = by_kind_and_size(holes, |(p, _)| p, alike);
    let mut groups: Vec<Vec<Placed>> = groups
        .into_iter()
        .map(|g| {
            let typed: Vec<Placed> = g
                .iter()
                .filter(|(_, t)| *t)
                .map(|(p, _)| p.clone())
                .collect();
            let all: Vec<Placed> = g.iter().map(|(p, _)| p.clone()).collect();
            let mut out = all.clone();
            if typed.is_empty() {
                // An average of sizes found: rounded as they are.
                even_out(&mut out, &all);
                out.iter_mut().for_each(round_sizes);
            } else {
                even_out(&mut out, &typed);
            }
            out
        })
        .collect();
    groups.sort_by(|a, b| area(&b[0]).total_cmp(&area(&a[0])));
    groups
}

/// How far a polygon's outline may be from a rounded rectangle for it to be offered as
/// one, in mm, at least; and as a share of the rectangle's shorter side.
const RECT_OF_POLYGON_MM: f32 = 0.1;
const RECT_OF_POLYGON_SHARE: f32 = 0.02;

/// The rounded rectangle, turned as needed, that closed outline `points` (on the page,
/// mm, y down) follows closely, if there is one: a polygon simple enough to be one. Its
/// sides lie along the outline's longest straight piece (or the page's axes), its corner
/// radius the one that keeps it closest.
pub fn rounded_rect_of(points: &[P2]) -> Option<Placed> {
    let mut ring = points.to_vec();
    if ring.first() == ring.last() {
        ring.pop();
    }
    if ring.len() < 4 {
        return None;
    }
    // Each side and its middle, so a long side far from the rectangle is seen.
    let samples: Vec<P2> = (0..ring.len())
        .flat_map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            [a, [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]]
        })
        .collect();
    let area = (0..ring.len())
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f32>()
        .abs()
        / 2.0;
    let longest = (0..ring.len())
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            (b[1] - a[1]).atan2(b[0] - a[0])
        })
        .zip((0..ring.len()).map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            (b[0] - a[0]).hypot(b[1] - a[1])
        }))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0.0, |(a, _)| a);
    let mut best: Option<(f32, Placed)> = None;
    for angle in [0.0, longest] {
        // A quarter turn either way is the same rectangle.
        let q = std::f32::consts::FRAC_PI_2;
        let angle = angle - (angle / q).round() * q;
        let (sin, cos) = angle.sin_cos();
        let local: Vec<P2> = samples
            .iter()
            .map(|p| [p[0] * cos + p[1] * sin, -p[0] * sin + p[1] * cos])
            .collect();
        let (lo, hi) = bounds_of(&local);
        let size = [hi[0] - lo[0], hi[1] - lo[1]];
        if size[0].min(size[1]) <= 1e-3 {
            continue;
        }
        let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        let half = [size[0] / 2.0, size[1] / 2.0];
        // How far a point is from the edge of the rectangle rounded by r.
        let off = |p: &P2, r: f32| {
            let q = [
                (p[0] - mid[0]).abs() - (half[0] - r),
                (p[1] - mid[1]).abs() - (half[1] - r),
            ];
            let out = q[0].max(0.0).hypot(q[1].max(0.0));
            (out + q[0].max(q[1]).min(0.0) - r).abs()
        };
        let most = size[0].min(size[1]) / 2.0;
        let (r, worst) = (0..=60)
            .map(|k| {
                let r = most * k as f32 / 60.0;
                (r, local.iter().map(|p| off(p, r)).fold(0.0f32, f32::max))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        let rect_area = size[0] * size[1] - (4.0 - PI) * r * r;
        let tolerance = (RECT_OF_POLYGON_SHARE * size[0].min(size[1])).max(RECT_OF_POLYGON_MM);
        if worst > tolerance || (area - rect_area).abs() > 2.0 * RECT_OF_POLYGON_SHARE * rect_area {
            continue;
        }
        if best.as_ref().is_some_and(|(w, _)| *w <= worst) {
            continue;
        }
        let center = [mid[0] * cos - mid[1] * sin, mid[0] * sin + mid[1] * cos];
        let mut rect = Placed::Rect {
            center,
            size,
            rotation: angle.to_degrees(),
            radius: if r < RECT_OF_POLYGON_MM { 0.0 } else { r },
        };
        round_sizes(&mut rect);
        best = Some((worst, rect));
    }
    best.map(|(_, r)| r)
}

/// The ellipse (a circle when round), turned as needed, that closed outline `points`
/// (on the page, mm, y down) follows closely, if there is one, within the tolerances of
/// [rounded_rect_of]. Its axes lie along the outline's main directions (or the page's).
pub fn ellipse_of(points: &[P2]) -> Option<Placed> {
    let mut ring = points.to_vec();
    if ring.first() == ring.last() {
        ring.pop();
    }
    if ring.len() < 4 {
        return None;
    }
    let n = ring.len();
    // Each side and its middle, so a straight side far from the ellipse is seen.
    let samples: Vec<P2> = (0..n)
        .flat_map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            [a, [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]]
        })
        .collect();
    let area = (0..n)
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f32>()
        .abs()
        / 2.0;
    let mean = [0, 1].map(|k| ring.iter().map(|p| p[k]).sum::<f32>() / n as f32);
    let moment = |i: usize, j: usize| {
        ring.iter()
            .map(|p| (p[i] - mean[i]) * (p[j] - mean[j]))
            .sum::<f32>()
    };
    let main = 0.5 * (2.0 * moment(0, 1)).atan2(moment(0, 0) - moment(1, 1));
    let worst = |e: &Placed| {
        samples
            .iter()
            .map(|p| e.edge_distance(*p))
            .fold(0.0f32, f32::max)
    };
    let mut best: Option<(f32, Placed)> = None;
    for angle in [0.0, main] {
        let (sin, cos) = angle.sin_cos();
        let local: Vec<P2> = samples
            .iter()
            .map(|p| [p[0] * cos + p[1] * sin, -p[0] * sin + p[1] * cos])
            .collect();
        let (lo, hi) = bounds_of(&local);
        let size = [hi[0] - lo[0], hi[1] - lo[1]];
        if size[0].min(size[1]) <= 1e-3 {
            continue;
        }
        let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        let center = [mid[0] * cos - mid[1] * sin, mid[0] * sin + mid[1] * cos];
        let tolerance = (RECT_OF_POLYGON_SHARE * size[0].min(size[1])).max(RECT_OF_POLYGON_MM);
        let mut e = Placed::Ellipse {
            center,
            size,
            rotation: angle.to_degrees(),
        };
        // Round within the tolerance: a circle.
        if (size[0] - size[1]).abs() <= tolerance {
            let d = (size[0] + size[1]) / 2.0;
            e = Placed::Ellipse {
                center,
                size: [d, d],
                rotation: 0.0,
            };
        }
        let s = e.size();
        let e_area = PI * s[0] * s[1] / 4.0;
        let w = worst(&e);
        if w > tolerance || (area - e_area).abs() > 2.0 * RECT_OF_POLYGON_SHARE * e_area {
            continue;
        }
        if best.as_ref().is_some_and(|(b, _)| *b <= w) {
            continue;
        }
        best = Some((w, e));
    }
    best.map(|(_, e)| e)
}

/// How far `p` is from the segment from `a` to `b`.
fn off_segment(p: P2, a: P2, b: P2) -> f32 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let l2 = d[0] * d[0] + d[1] * d[1];
    let t = if l2 > 0.0 {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - a[0] - t * d[0]).hypot(p[1] - a[1] - t * d[1])
}

/// The smallest and largest coordinates of `points`.
fn bounds_of(points: &[P2]) -> (P2, P2) {
    points
        .iter()
        .fold(([f32::MAX; 2], [f32::MIN; 2]), |(lo, hi), p| {
            (
                [lo[0].min(p[0]), lo[1].min(p[1])],
                [hi[0].max(p[0]), hi[1].max(p[1])],
            )
        })
}

/// Rounds a shape's sizes (and corner radius) to [SIZE_STEP]: what was measured on an
/// image is no closer than that.
fn round_sizes(p: &mut Placed) {
    let round = |v: f32| (v / SIZE_STEP).round() * SIZE_STEP;
    let size = p.size().map(round);
    p.set_size(size);
    if let Placed::Rect { radius, .. } = p {
        *radius = round(*radius).min(size[0].min(size[1]) / 2.0);
    }
}

/// The step the sizes found are rounded to, in mm.
const SIZE_STEP: f32 = 0.1;

/// Gives every hole of `g` the average size (and corner radius) of `by`.
fn even_out(g: &mut [Placed], by: &[Placed]) {
    let n = by.len() as f32;
    {
        let mean = |i: usize| by.iter().map(|p| p.size()[i]).sum::<f32>() / n;
        let size = [mean(0), mean(1)];
        let radius = by.iter().map(radius_of).sum::<f32>() / n;
        for p in g.iter_mut() {
            p.set_size(size);
            if let Placed::Rect { radius: r, .. } = p {
                *r = radius;
            }
        }
    }
}

/// A region of pixels of one tone, joined side by side.
#[derive(Clone, Copy, Debug)]
struct Region {
    /// Of the panel's tone.
    fg: bool,
    /// Its pixels.
    n: usize,
    /// Its box, in pixels (left, top, right, bottom, inclusive).
    bbox: [usize; 4],
    /// It reaches the image's edge.
    border: bool,
}

impl Region {
    fn box_area(&self) -> usize {
        (self.bbox[2] - self.bbox[0] + 1) * (self.bbox[3] - self.bbox[1] + 1)
    }

    /// Whether its box lies within `b`.
    fn within(&self, b: [usize; 4]) -> bool {
        self.bbox[0] >= b[0] && self.bbox[1] >= b[1] && self.bbox[2] <= b[2] && self.bbox[3] <= b[3]
    }
}

/// Otsu's threshold of the image's tones (pixels at or below it are dark) and how well it
/// splits them: the part of their variance it explains, 0 to 1.
fn otsu(px: &[u8]) -> (u8, f32) {
    let mut hist = [0u64; 256];
    for &v in px {
        hist[v as usize] += 1;
    }
    let total = px.len() as f64;
    let sum: f64 = (0..256).map(|i| i as f64 * hist[i] as f64).sum();
    let mean = sum / total;
    let var: f64 = (0..256)
        .map(|i| hist[i] as f64 * (i as f64 - mean).powi(2))
        .sum::<f64>()
        / total;
    let (mut best, mut best_t) = (0.0, 0u8);
    let (mut w0, mut sum0) = (0.0, 0.0);
    for (t, &count) in hist.iter().enumerate() {
        w0 += count as f64;
        sum0 += t as f64 * count as f64;
        let w1 = total - w0;
        if w0 == 0.0 || w1 == 0.0 {
            continue;
        }
        let (m0, m1) = (sum0 / w0, (sum - sum0) / w1);
        let between = w0 * w1 * (m0 - m1).powi(2) / (total * total);
        if between > best {
            best = between;
            best_t = t as u8;
        }
    }
    let separability = if var > 0.0 { best / var } else { 0.0 };
    (best_t, separability as f32)
}

/// Labels the regions of both tones of `fg`, joined by their sides: each pixel's region
/// index, and the regions.
fn regions(
    fg: &[bool],
    w: usize,
    h: usize,
    mut step: impl FnMut(f32) -> Result<(), Problem>,
) -> Result<(Vec<u32>, Vec<Region>), Problem> {
    let mut label = vec![u32::MAX; w * h];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        // How far, by rows: often enough for the bar, rarely enough to cost nothing.
        if start % (w * 64) == 0 {
            step(start as f32 / (w * h) as f32)?;
        }
        if label[start] != u32::MAX {
            continue;
        }
        let id = out.len() as u32;
        let tone = fg[start];
        let mut r = Region {
            fg: tone,
            n: 0,
            bbox: [usize::MAX, usize::MAX, 0, 0],
            border: false,
        };
        label[start] = id;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            r.n += 1;
            r.bbox = [
                r.bbox[0].min(x),
                r.bbox[1].min(y),
                r.bbox[2].max(x),
                r.bbox[3].max(y),
            ];
            r.border |= x == 0 || y == 0 || x == w - 1 || y == h - 1;
            let mut visit = |j: usize| {
                if label[j] == u32::MAX && fg[j] == tone {
                    label[j] = id;
                    stack.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < w {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - w);
            }
            if y + 1 < h {
                visit(i + w);
            }
        }
        out.push(r);
    }
    Ok((label, out))
}

/// The corner radius of the region of box `b` for which `inside` holds, in pixels,
/// measured at its corners: stepping in from each corner of the box along its diagonal,
/// the gap before the region is `r (1 - 1/√2)` on each axis for a corner rounded by `r`;
/// then, more finely, from the pixels missing in each corner's square. How far the
/// straight edges lie inside the box (blur, a slight tilt) is taken off first, so it
/// isn't mistaken for rounding; the four corners are averaged.
fn corner_radius(b: [usize; 4], inside: impl Fn(usize, usize) -> bool) -> f32 {
    let (w, h) = (b[2] - b[0] + 1, b[3] - b[1] + 1);
    let reach = w.min(h) / 2;
    // From the box's edge to the region, going in from (x, y) by (dx, dy).
    let gap = |x: usize, y: usize, dx: isize, dy: isize| {
        (0..reach)
            .take_while(|&k| {
                let px = (x as isize + dx * k as isize) as usize;
                let py = (y as isize + dy * k as isize) as usize;
                !inside(px, py)
            })
            .count() as f32
    };
    // The straight edges' inset, in the middle of each side: the only part sure to be
    // straight, even when the corners take most of it.
    let (mx, my) = (b[0] + w / 2, b[1] + h / 2);
    let mut insets = [
        gap(mx, b[1], 0, 1),
        gap(mx, b[3], 0, -1),
        gap(b[0], my, 1, 0),
        gap(b[2], my, -1, 0),
    ];
    insets.sort_by(f32::total_cmp);
    let edge = (insets[1] + insets[2]) / 2.0;
    let corners = [
        gap(b[0], b[1], 1, 1),
        gap(b[2], b[1], -1, 1),
        gap(b[0], b[3], 1, -1),
        gap(b[2], b[3], -1, -1),
    ];
    let first = corners.iter().map(|g| (g - edge).max(0.0)).sum::<f32>()
        / 4.0
        / (1.0 - std::f32::consts::FRAC_1_SQRT_2);
    // Refined by area: a corner rounded by r leaves r² (1 - π/4) of its square out. The
    // square is somewhat larger than that first guess, and the edges' inset along its
    // two sides is taken off.
    let side = ((first * 1.3) as usize + 3).min(reach);
    let missing = |x0: usize, y0: usize, dx: isize, dy: isize| {
        let mut n = 0usize;
        for j in 0..side {
            for i in 0..side {
                let px = (x0 as isize + dx * i as isize) as usize;
                let py = (y0 as isize + dy * j as isize) as usize;
                n += !inside(px, py) as usize;
            }
        }
        let s = side as f32;
        (n as f32 - (2.0 * edge * s - edge * edge)).max(0.0)
    };
    let out = [
        missing(b[0], b[1], 1, 1),
        missing(b[2], b[1], -1, 1),
        missing(b[0], b[3], 1, -1),
        missing(b[2], b[3], -1, -1),
    ];
    let r = (out.iter().sum::<f32>() / 4.0 / (1.0 - PI / 4.0)).sqrt();
    r.min(w.min(h) as f32 / 2.0)
}

/// The ellipse or rounded rectangle that best covers the pixels of box `b` for which
/// `inside` holds, with its center, in pixels; `None` when neither covers them closely.
fn fit(b: [usize; 4], inside: impl Fn(usize, usize) -> bool) -> Option<Found> {
    let (w, h) = ((b[2] - b[0] + 1) as f32, (b[3] - b[1] + 1) as f32);
    let center = [b[0] as f32 + w / 2.0, b[1] as f32 + h / 2.0];
    let mut n = 0usize;
    for y in b[1]..=b[3] {
        for x in b[0]..=b[2] {
            n += inside(x, y) as usize;
        }
    }
    let radius = corner_radius(b, &inside);
    let (hw, hh) = (w / 2.0, h / 2.0);
    let in_ellipse = |dx: f32, dy: f32| (dx / hw).powi(2) + (dy / hh).powi(2) <= 1.0;
    let in_rect = |dx: f32, dy: f32| {
        let (qx, qy) = (dx - (hw - radius), dy - (hh - radius));
        qx <= 0.0 || qy <= 0.0 || qx * qx + qy * qy <= radius * radius
    };
    let (mut miss_ellipse, mut miss_rect) = (0usize, 0usize);
    for y in b[1]..=b[3] {
        for x in b[0]..=b[2] {
            let dx = (x as f32 + 0.5 - center[0]).abs();
            let dy = (y as f32 + 0.5 - center[1]).abs();
            let is = inside(x, y);
            miss_ellipse += (in_ellipse(dx, dy) != is) as usize;
            miss_rect += (in_rect(dx, dy) != is) as usize;
        }
    }
    // Pixels along the edge may fall either side.
    let tolerance = FIT_TOLERANCE * n as f32 + (w + h);
    let round = (w - h).abs() <= (0.03 * w.max(h)).max(1.5);
    let ellipse = Fit::Ellipse {
        size: if round { [(w + h) / 2.0; 2] } else { [w, h] },
    };
    let rect = Fit::Rect {
        size: [w, h],
        radius: if radius < 1.0 { 0.0 } else { radius },
    };
    let ok = |miss: usize| miss as f32 <= tolerance;
    // A square with fully rounded corners is a circle.
    if round && radius >= 0.4 * w.min(h) {
        return ok(miss_ellipse).then_some(Found {
            center,
            fit: ellipse,
            alt: None,
        });
    }
    // The closer fit first (the ellipse on a tie).
    let (best, other) = if miss_ellipse <= miss_rect {
        ((miss_ellipse, ellipse), (miss_rect, rect))
    } else {
        ((miss_rect, rect), (miss_ellipse, ellipse))
    };
    if !ok(best.0) {
        return None;
    }
    // Both cover it about as well: the user chooses.
    let close = (other.0 - best.0) as f32 <= AMBIGUOUS * tolerance;
    let alt = (ok(other.0) && close).then_some(other.1);
    Some(Found {
        center,
        fit: best.1,
        alt,
    })
}

/// How many pixels of the panel's tone follow (`x`, `y`) going right: the width of a
/// line there.
fn run_right(fg: &[bool], w: usize, x: usize, y: usize) -> usize {
    (x..w).take_while(|&x| fg[y * w + x]).count()
}

/// Grows a fit, and the other one it may have, by `d` pixels across (a line drawing's
/// line width).
fn grow(mut f: Found, d: f32) -> Found {
    let grown = |fit: &mut Fit| match fit {
        Fit::Ellipse { size } => *size = [size[0] + d, size[1] + d],
        Fit::Rect { size, radius } => {
            *size = [size[0] + d, size[1] + d];
            if *radius > 0.0 {
                *radius += d / 2.0;
            }
        }
    };
    grown(&mut f.fit);
    if let Some(alt) = &mut f.alt {
        grown(alt);
    }
    f
}

/// The outline of the pixels of box `b` for which `inside` holds (the first found,
/// going along the rows, and those joined to it side by side), along the pixels' edges,
/// clockwise on the image (y down) with the inside on the right: its corners only.
fn boundary(b: [usize; 4], inside: impl Fn(usize, usize) -> bool) -> Vec<[i64; 2]> {
    let is = |x: i64, y: i64| {
        x >= b[0] as i64
            && y >= b[1] as i64
            && x <= b[2] as i64
            && y <= b[3] as i64
            && inside(x as usize, y as usize)
    };
    let Some(start) = (b[1]..=b[3])
        .flat_map(|y| (b[0]..=b[2]).map(move |x| (x, y)))
        .find(|&(x, y)| inside(x, y))
        .map(|(x, y)| [x as i64, y as i64])
    else {
        return Vec::new();
    };
    // Right, down, left, up: turning right is the next one.
    const STEP: [[i64; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];
    // The pixels ahead of a corner, on the left and on the right, going each way.
    const AHEAD: [([i64; 2], [i64; 2]); 4] = [
        ([0, -1], [0, 0]),
        ([0, 0], [-1, 0]),
        ([-1, 0], [-1, -1]),
        ([-1, -1], [0, -1]),
    ];
    let limit = 4 * (b[2] - b[0] + 2) * (b[3] - b[1] + 2);
    let (mut at, mut dir) = (start, 0usize);
    let mut corners = Vec::new();
    for _ in 0..limit {
        let (left, right) = AHEAD[dir];
        let turn = if !is(at[0] + right[0], at[1] + right[1]) {
            (dir + 1) % 4
        } else if is(at[0] + left[0], at[1] + left[1]) {
            (dir + 3) % 4
        } else {
            dir
        };
        if turn != dir || corners.is_empty() {
            corners.push(at);
        }
        dir = turn;
        at = [at[0] + STEP[dir][0], at[1] + STEP[dir][1]];
        // The start is the top-left corner of the top-left pixel: the outline passes it
        // once.
        if at == start {
            break;
        }
    }
    corners
}

/// How far point `p` is from the line through `a` and `b`.
fn off_line(p: P2, a: P2, b: P2) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l = dx.hypot(dy);
    if l < 1e-6 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / l
}

/// The points of open line `pts` that keep it within `eps` of where it was (Douglas and
/// Peucker), its ends included.
fn simplify(pts: &[P2], eps: f32) -> Vec<P2> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let (a, b) = (pts[0], pts[pts.len() - 1]);
    let (i, d) = pts[1..pts.len() - 1]
        .iter()
        .enumerate()
        .map(|(i, p)| (i + 1, off_line(*p, a, b)))
        .fold((0, -1.0f32), |m, x| if x.1 > m.1 { x } else { m });
    if d <= eps {
        return vec![a, b];
    }
    let mut out = simplify(&pts[..=i], eps);
    out.pop();
    out.extend(simplify(&pts[i..], eps));
    out
}

/// Closed polygon `points` without the corners that lie within `eps` of the line
/// through their neighbors, the closest first: the start and the split of a trace are
/// kept by [simplify] wherever they fall, a pixel beside a corner as well.
fn pruned(mut points: Vec<P2>, eps: f32) -> Vec<P2> {
    while points.len() > 3 {
        let n = points.len();
        let closest = (0..n)
            .map(|j| {
                let (a, b) = (points[(j + n - 1) % n], points[(j + 1) % n]);
                (j, off_line(points[j], a, b))
            })
            .min_by(|x, y| x.1.total_cmp(&y.1));
        match closest {
            Some((j, d)) if d <= eps => {
                points.remove(j);
            }
            _ => break,
        }
    }
    points
}

/// Corners rounded by less than this, in pixels, are sharp: a pixel's steps, or a slight
/// blur.
const MIN_CORNER_RADIUS: f32 = 2.5;
/// Corners whose outline lies closer than this to the sharp point, in pixels, are sharp:
/// the steps of a blunt corner's sides leave such a gap.
const MIN_CORNER_GAP: f32 = 1.5;
/// Fewest points (a pixel apart) a piece of an outline needs to be fitted.
const MIN_PIECE: usize = 8;
/// Share of a piece's points, the farthest, that may lie farther from its fit than the
/// tolerance: specks of dust and a pixel's notches along the edge.
const FIT_OUTLIERS: f32 = 0.05;
/// Corners turning by less than this, in degrees, are sharp: their rounding, a pixel or
/// two from the sharp point for a large radius, can't be told from a scan's rough edge
/// or from sides fitted a pixel off.
const MIN_ROUND_TURN: f32 = 60.0;
/// Points in a row a fit may miss by more than the tolerance (see [strays]).
const MAX_STRAY: usize = 2 * MIN_PIECE;
/// Curves crossing at less than this angle, in degrees, are taken to touch: a line and an
/// arc that run on smoothly, fitted a pixel apart.
const GRAZING: f32 = 15.0;

/// A piece of a traced outline: a straight line or a circle's arc, oriented the way the
/// outline goes along it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Curve {
    /// A point of it, and its direction (a unit vector).
    Line { at: P2, dir: P2 },
    /// Its center and radius, and the way it goes round: 1 as angles grow (clockwise on
    /// the image, y down), -1 the other way.
    Arc { center: P2, radius: f32, way: f32 },
}

impl Curve {
    /// How far `p` is from its line or circle.
    fn off(&self, p: P2) -> f32 {
        match *self {
            Curve::Line { at, dir } => ((p[0] - at[0]) * dir[1] - (p[1] - at[1]) * dir[0]).abs(),
            Curve::Arc { center, radius, .. } => {
                ((p[0] - center[0]).hypot(p[1] - center[1]) - radius).abs()
            }
        }
    }

    /// The point of its line or circle nearest `p`.
    fn nearest(&self, p: P2) -> P2 {
        match *self {
            Curve::Line { at, dir } => {
                let t = (p[0] - at[0]) * dir[0] + (p[1] - at[1]) * dir[1];
                [at[0] + dir[0] * t, at[1] + dir[1] * t]
            }
            Curve::Arc { center, radius, .. } => {
                let d = [p[0] - center[0], p[1] - center[1]];
                let l = d[0].hypot(d[1]).max(1e-6);
                [center[0] + d[0] / l * radius, center[1] + d[1] / l * radius]
            }
        }
    }

    /// Its direction at its point `p`, the way the outline goes.
    fn tangent(&self, p: P2) -> P2 {
        match *self {
            Curve::Line { dir, .. } => dir,
            Curve::Arc { center, way, .. } => {
                let d = [p[0] - center[0], p[1] - center[1]];
                let l = d[0].hypot(d[1]).max(1e-6);
                [-d[1] / l * way, d[0] / l * way]
            }
        }
    }

    /// The point `s` pixels on from its point `p` along it (back, when negative).
    fn step(&self, p: P2, s: f32) -> P2 {
        match *self {
            Curve::Line { dir, .. } => [p[0] + dir[0] * s, p[1] + dir[1] * s],
            Curve::Arc {
                center,
                radius,
                way,
            } => {
                let (sin, cos) = (way * s / radius).sin_cos();
                let d = [p[0] - center[0], p[1] - center[1]];
                [
                    center[0] + d[0] * cos - d[1] * sin,
                    center[1] + d[0] * sin + d[1] * cos,
                ]
            }
        }
    }

    /// The same line or circle, oriented the way points `pts` go along it.
    fn oriented(self, pts: &[P2]) -> Self {
        match self {
            Curve::Line { at, dir } => {
                let (a, b) = (pts[0], pts[pts.len() - 1]);
                let s = if (b[0] - a[0]) * dir[0] + (b[1] - a[1]) * dir[1] < 0.0 {
                    -1.0
                } else {
                    1.0
                };
                Curve::Line {
                    at,
                    dir: [dir[0] * s, dir[1] * s],
                }
            }
            Curve::Arc { center, radius, .. } => {
                let turn: f32 = (pts.windows(2))
                    .map(|w| {
                        let (a, b) = (
                            [w[0][0] - center[0], w[0][1] - center[1]],
                            [w[1][0] - center[0], w[1][1] - center[1]],
                        );
                        a[0] * b[1] - a[1] * b[0]
                    })
                    .sum();
                Curve::Arc {
                    center,
                    radius,
                    way: if turn < 0.0 { -1.0 } else { 1.0 },
                }
            }
        }
    }
}

/// Solution of the 3 × 3 linear system `a x = b`; `None` when it has none, or many.
fn solve3(a: [[f64; 3]; 3], b: [f64; 3]) -> Option<[f64; 3]> {
    let det = |m: [[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det(a);
    if d.abs() < 1e-12 {
        return None;
    }
    let x = [0, 1, 2].map(|k| {
        let mut m = a;
        for (row, v) in m.iter_mut().zip(b) {
            row[k] = v;
        }
        det(m) / d
    });
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// The circle closest to `pts` (least squares of their distances to it): its center and
/// radius; `None` when they are too few, or in line.
fn fit_circle(pts: &[P2]) -> Option<(P2, f32)> {
    if pts.len() < 3 {
        return None;
    }
    let n = pts.len() as f64;
    let (mx, my) = pts.iter().fold((0.0, 0.0), |(x, y), p| {
        (x + p[0] as f64 / n, y + p[1] as f64 / n)
    });
    let local = |p: &P2| (p[0] as f64 - mx, p[1] as f64 - my);
    // First as x² + y² + d x + e y + f = 0 (Kåsa), then closer by the distances
    // themselves (Gauss and Newton).
    let (mut a, mut b) = ([[0.0; 3]; 3], [0.0; 3]);
    for p in pts {
        let (x, y) = local(p);
        let row = [x, y, 1.0];
        for i in 0..3 {
            for j in 0..3 {
                a[i][j] += row[i] * row[j];
            }
            b[i] -= row[i] * (x * x + y * y);
        }
    }
    let [d, e, _] = solve3(a, b)?;
    let (mut cx, mut cy) = (-d / 2.0, -e / 2.0);
    let mut r = pts
        .iter()
        .map(|p| {
            let (x, y) = local(p);
            (x - cx).hypot(y - cy)
        })
        .sum::<f64>()
        / n;
    for _ in 0..20 {
        let (mut jtj, mut jtf) = ([[0.0; 3]; 3], [0.0; 3]);
        for p in pts {
            let (x, y) = local(p);
            let l = (x - cx).hypot(y - cy);
            if l < 1e-9 {
                continue;
            }
            let j = [-(x - cx) / l, -(y - cy) / l, -1.0];
            let f = l - r;
            for i in 0..3 {
                for k in 0..3 {
                    jtj[i][k] += j[i] * j[k];
                }
                jtf[i] -= j[i] * f;
            }
        }
        let Some(s) = solve3(jtj, jtf) else { break };
        (cx, cy, r) = (cx + s[0], cy + s[1], r + s[2]);
        if s[0].abs() + s[1].abs() + s[2].abs() < 1e-6 {
            break;
        }
    }
    let center = [(cx + mx) as f32, (cy + my) as f32];
    (r > 0.0 && r < 1e6 && center.iter().all(|v| v.is_finite())).then_some((center, r as f32))
}

/// How far points `pts` lie from curve `c`: the distance all but the farthest
/// [FIT_OUTLIERS] of them are within.
fn spread(c: &Curve, pts: &[P2]) -> f32 {
    let mut off: Vec<f32> = pts.iter().map(|p| c.off(*p)).collect();
    let k = ((off.len() as f32 * (1.0 - FIT_OUTLIERS)) as usize).min(off.len() - 1);
    *off.select_nth_unstable_by(k, f32::total_cmp).1
}

/// Whether more than [MAX_STRAY] points of `pts` in a row lie farther than `tol` from
/// arc `c` (a bump it bends over); never for a line, which a mark on a straight side
/// would split.
fn strays(c: &Curve, pts: &[P2], tol: f32) -> bool {
    if matches!(c, Curve::Line { .. }) {
        return false;
    }
    let mut run = 0;
    for p in pts {
        run = if c.off(*p) > tol { run + 1 } else { 0 };
        if run > MAX_STRAY {
            return true;
        }
    }
    false
}

/// The line, or else the circle's arc, that the points `pts` of an outline (a pixel
/// apart) follow within `tol` pixels, oriented their way, and how closely (see
/// [spread]); fitted away from their ends (where a neighboring piece may begin), then
/// again to every point close to it. `None` when they are too few, or follow neither.
fn fit_piece(pts: &[P2], tol: f32) -> Option<(Curve, f32)> {
    fit_joined(pts, tol, [pts.len(); 2])
}

/// [fit_piece] for points `pts` that join pieces, the first and the last `ends` points
/// long: their ends are left out of the fit only by a quarter of those, so that a corner
/// at the end of a short piece isn't.
fn fit_joined(pts: &[P2], tol: f32, ends: [usize; 2]) -> Option<(Curve, f32)> {
    if pts.len() < MIN_PIECE {
        return None;
    }
    let trim = (pts.len() / 10)
        .clamp(1, 15)
        .min((pts.len() - MIN_PIECE) / 2);
    let core = &pts[trim.min(ends[0] / 4)..pts.len() - trim.min(ends[1] / 4)];
    let line = |p: &[P2]| fit_line(p).map(|(at, dir)| Curve::Line { at, dir });
    let arc = |p: &[P2]| {
        fit_circle(p).map(|(center, radius)| Curve::Arc {
            center,
            radius,
            way: 1.0,
        })
    };
    // The line, unless the arc follows them much more closely (a corner's curve, too
    // short to stray from its chord by more than the tolerance).
    // A fit the points stray from all along a stretch (a bump on the edge, not a speck)
    // is no fit: its spread counted as beyond the tolerance.
    let fits = [line(core), arc(core)].map(|c| {
        c.map(|c| {
            let s = spread(&c, core);
            (
                c,
                if strays(&c, core, tol) {
                    f32::INFINITY.max(s)
                } else {
                    s
                },
            )
        })
    });
    let pick = match fits {
        [Some(l), Some(a)] if l.1 <= tol && l.1 > 2.0 * a.1 + 0.5 => {
            Some((a, &arc as &dyn Fn(&[P2]) -> Option<Curve>))
        }
        [Some(l), _] if l.1 <= tol => Some((l, &line as &dyn Fn(&[P2]) -> Option<Curve>)),
        [_, Some(a)] if a.1 <= tol => Some((a, &arc as &dyn Fn(&[P2]) -> Option<Curve>)),
        _ => None,
    };
    let ((c, s), fitted) = pick?;
    // Close to it: within twice how far its middle strays, so that a rounded corner's
    // start is left out.
    let band = (2.0 * s).max(1.5).min(tol);
    let close: Vec<P2> = pts.iter().copied().filter(|p| c.off(*p) <= band).collect();
    let c = (close.len() >= MIN_PIECE)
        .then(|| fitted(&close))
        .flatten()
        .unwrap_or(c);
    // Fitted again, it must still follow them all along.
    if strays(&c, core, tol) {
        return None;
    }
    Some((c.oriented(pts), s))
}

/// The points of closed outline `ring` (its corners, joined by horizontal and vertical
/// runs) a pixel apart, and where each of its corners is among them.
fn dense(ring: &[P2]) -> (Vec<P2>, Vec<usize>) {
    let mut out = Vec::new();
    let mut at = Vec::with_capacity(ring.len());
    for (i, &a) in ring.iter().enumerate() {
        let b = ring[(i + 1) % ring.len()];
        at.push(out.len());
        let len = (b[0] - a[0]).abs().max((b[1] - a[1]).abs());
        let k = len.round().max(1.0) as usize;
        out.extend((0..k).map(|t| {
            let t = t as f32 / k as f32;
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        }));
    }
    (out, at)
}

/// The points of closed outline `d` from its point `i` to its point `j`, both
/// included, going on past its end.
fn span(d: &[P2], i: usize, j: usize) -> Vec<P2> {
    let n = d.len();
    (0..=(j + n - i) % n).map(|k| d[(i + k) % n]).collect()
}

/// A piece of an outline: from its point `from` to its point `to` (indices of a closed
/// outline; the next piece's `from`), and the curve it follows, when known.
#[derive(Clone, Copy, Debug)]
struct Piece {
    from: usize,
    to: usize,
    curve: Option<Curve>,
}

/// Closed outline `d` (a pixel apart) cut at its points `cuts` (in order), as lines and
/// arcs: a piece that follows neither is cut where it strays most from its chord, until
/// its parts do or are too short to tell; then neighbors that one line or arc follows are
/// joined, the closest fit first; then arcs of one circle get the same. Pieces still
/// unfitted have `None`.
fn pieces(d: &[P2], cuts: &[usize], tol: f32) -> Vec<Piece> {
    let n = d.len();
    let mut out = Vec::new();
    let mut todo: Vec<(usize, usize)> = (0..cuts.len())
        .rev()
        .map(|k| (cuts[k], cuts[(k + 1) % cuts.len()]))
        .collect();
    while let Some((i, j)) = todo.pop() {
        let pts = span(d, i, j);
        let curve = fit_piece(&pts, tol).map(|f| f.0);
        if curve.is_none() && pts.len() >= 2 * MIN_PIECE {
            let (a, b) = (pts[0], pts[pts.len() - 1]);
            let far = (1..pts.len() - 1)
                .max_by(|&x, &y| off_line(pts[x], a, b).total_cmp(&off_line(pts[y], a, b)))
                .filter(|&k| off_line(pts[k], a, b) > tol);
            if let Some(k) = far {
                let m = (i + k) % n;
                todo.push((m, j));
                todo.push((i, m));
                continue;
            }
        }
        out.push(Piece {
            from: i,
            to: j,
            curve,
        });
    }
    // Neighbors joined, while there are more than two pieces; each pair's fit kept, and
    // only those next to a join fitted again.
    let pair = |out: &[Piece], k: usize| {
        let (a, b) = (out[k], out[(k + 1) % out.len()]);
        let ends = [a, b].map(|p| (p.to + n - p.from) % n);
        fit_joined(&span(d, a.from, b.to), tol, ends)
    };
    let mut fits: Vec<Option<(Curve, f32)>> = (0..out.len()).map(|k| pair(&out, k)).collect();
    while out.len() > 2 {
        let m = out.len();
        let best = (0..m)
            .filter_map(|k| fits[k].map(|(c, s)| (k, c, s)))
            .min_by(|x, y| x.2.total_cmp(&y.2));
        let Some((k, c, _)) = best else { break };
        let next = (k + 1) % m;
        out[k] = Piece {
            from: out[k].from,
            to: out[next].to,
            curve: Some(c),
        };
        out.remove(next);
        fits.remove(next);
        let k = if next == 0 { k - 1 } else { k };
        let prev = (k + m - 2) % (m - 1);
        fits[k] = pair(&out, k);
        fits[prev] = pair(&out, prev);
    }
    // Arcs of one circle (a hole's two round sides) on the same one.
    for a in 0..out.len() {
        for b in a + 1..out.len() {
            let (
                Some(Curve::Arc {
                    center: c,
                    radius: r,
                    ..
                }),
                Some(Curve::Arc {
                    center: e,
                    radius: s,
                    ..
                }),
            ) = (out[a].curve, out[b].curve)
            else {
                continue;
            };
            let near = 2.0f32.max(0.01 * r.max(s));
            if (c[0] - e[0]).hypot(c[1] - e[1]) > near || (r - s).abs() > near {
                continue;
            }
            let (pa, pb) = (
                span(d, out[a].from, out[a].to),
                span(d, out[b].from, out[b].to),
            );
            let trimmed = |p: &[P2]| p[p.len() / 10..p.len() - p.len() / 10].to_vec();
            let both: Vec<P2> = [trimmed(&pa), trimmed(&pb)].concat();
            let Some((center, radius)) = fit_circle(&both) else {
                continue;
            };
            let shared = Curve::Arc {
                center,
                radius,
                way: 1.0,
            };
            if spread(&shared, &both) <= tol {
                out[a].curve = Some(shared.oriented(&pa));
                out[b].curve = Some(shared.oriented(&pb));
            }
        }
    }
    out
}

/// Where curves `a` and `b` meet nearest `v`; when they don't meet, or cross at less
/// than [GRAZING] (a line running into an arc that its fit leaves just short of touching
/// it), where they come closest.
fn joint(a: &Curve, b: &Curve, v: P2) -> P2 {
    let dist = |p: &P2| (p[0] - v[0]).hypot(p[1] - v[1]);
    let line_arc = |at: P2, dir: P2, c: P2, r: f32| {
        let t = (c[0] - at[0]) * dir[0] + (c[1] - at[1]) * dir[1];
        let foot = [at[0] + dir[0] * t, at[1] + dir[1] * t];
        let h = (c[0] - foot[0]).hypot(c[1] - foot[1]);
        if h >= r {
            return vec![foot];
        }
        let s = (r * r - h * h).sqrt();
        vec![
            [foot[0] + dir[0] * s, foot[1] + dir[1] * s],
            [foot[0] - dir[0] * s, foot[1] - dir[1] * s],
        ]
    };
    let found: Vec<P2> = match (*a, *b) {
        (Curve::Line { at: p, dir: d }, Curve::Line { at: q, dir: e }) => {
            meet((p, d), (q, e)).into_iter().collect()
        }
        (Curve::Line { at, dir }, Curve::Arc { center, radius, .. })
        | (Curve::Arc { center, radius, .. }, Curve::Line { at, dir }) => {
            line_arc(at, dir, center, radius)
        }
        (
            Curve::Arc {
                center: c,
                radius: r,
                ..
            },
            Curve::Arc {
                center: e,
                radius: s,
                ..
            },
        ) => {
            let (dx, dy) = (e[0] - c[0], e[1] - c[1]);
            let l = dx.hypot(dy);
            if l < 1e-6 || l > r + s || l < (r - s).abs() {
                Vec::new()
            } else {
                let x = (l * l + r * r - s * s) / (2.0 * l);
                let y = (r * r - x * x).max(0.0).sqrt();
                let (ux, uy) = (dx / l, dy / l);
                let m = [c[0] + ux * x, c[1] + uy * x];
                vec![
                    [m[0] - uy * y, m[1] + ux * y],
                    [m[0] + uy * y, m[1] - ux * y],
                ]
            }
        }
    };
    // Crossing at a slant, or about to touch: then where they come closest, about
    // where their crossings are.
    let between = |m: P2| {
        let (p, q) = (a.nearest(m), b.nearest(m));
        [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0]
    };
    let slant = |p: &P2| {
        let (u, w) = (a.tangent(*p), b.tangent(*p));
        (u[0] * w[0] + u[1] * w[1]).abs().clamp(0.0, 1.0).acos()
    };
    match found
        .iter()
        .copied()
        .min_by(|p, q| dist(p).total_cmp(&dist(q)))
    {
        Some(p) if slant(&p) >= GRAZING.to_radians() => p,
        Some(_) => {
            let n = found.len() as f32;
            between(
                found
                    .iter()
                    .fold([0.0; 2], |s, p| [s[0] + p[0] / n, s[1] + p[1] / n]),
            )
        }
        None => between(v),
    }
}

/// A part of a path: its start, and the control points of the cubic Bezier curve it
/// follows to the next part's start; none when it goes straight.
type Segment = (P2, Option<[P2; 2]>);

/// The arc of circle `curve` from its point `a` to its point `b`, the way it goes, as
/// Bezier curves turning by at most a quarter turn each; straight when `b` comes before
/// `a` (more than half a turn farther round than the outline it follows, from `from` to
/// `to`): the pieces' meetings crossed.
fn arc_segments(curve: &Curve, a: P2, b: P2, [from, to]: [P2; 2]) -> Vec<Segment> {
    let Curve::Arc {
        center: c,
        radius: r,
        way,
    } = *curve
    else {
        return vec![(a, None)];
    };
    let angle = |p: P2| (p[1] - c[1]).atan2(p[0] - c[0]);
    let a0 = angle(a);
    let sweep = ((angle(b) - a0) * way).rem_euclid(2.0 * PI);
    if sweep > ((angle(to) - angle(from)) * way).rem_euclid(2.0 * PI) + PI {
        return vec![(a, None)];
    }
    let m = ((sweep / (PI / 2.0) - 1e-3).ceil() as usize).max(1);
    let part = sweep / m as f32;
    let h = 4.0 / 3.0 * (part / 4.0).tan() * r;
    let at = |t: f32| [c[0] + r * t.cos(), c[1] + r * t.sin()];
    let tangent = |t: f32| [-t.sin() * way, t.cos() * way];
    (0..m)
        .map(|i| {
            let (t0, t1) = (a0 + way * part * i as f32, a0 + way * part * (i + 1) as f32);
            let p0 = if i == 0 { a } else { at(t0) };
            let p1 = if i + 1 == m { b } else { at(t1) };
            let (u, v) = (tangent(t0), tangent(t1));
            (
                p0,
                Some([
                    [p0[0] + u[0] * h, p0[1] + u[1] * h],
                    [p1[0] - v[0] * h, p1[1] - v[1] * h],
                ]),
            )
        })
        .collect()
}

/// A rounded corner: where its curve leaves the piece before it, where it meets the
/// piece after, and its handles from those two points.
type Rounding = (P2, P2, [P2; 2]);

/// The rounding of corner `p`, where curve `a` (`la` pixels long) meets curve `b` (`lb`
/// long), at point `k` of closed outline `d`, when the region for which `inside` holds
/// rounds it; `None` when it is sharp. Its radius is told by how far the outline lies
/// from the corner along the line halving it; it is kept only when the outline by the
/// corner follows that curve within `tol`, and more closely than the sharp corner (a
/// corner misplaced would be rounded by a gap that isn't there).
fn rounding(
    d: &[P2],
    k: usize,
    p: P2,
    (a, la): (&Curve, f32),
    (b, lb): (&Curve, f32),
    tol: f32,
    inside: &impl Fn(f32, f32) -> bool,
) -> Option<Rounding> {
    let (ta, tb) = (a.tangent(p), b.tangent(p));
    let turn = (ta[0] * tb[0] + ta[1] * tb[1]).clamp(-1.0, 1.0).acos();
    if turn < MIN_ROUND_TURN.to_radians() {
        return None;
    }
    let half = 0.5 * (PI - turn);
    let (bx, by) = (tb[0] - ta[0], tb[1] - ta[1]);
    let l = bx.hypot(by);
    if l < 1e-6 {
        return None;
    }
    let bisector = [bx / l, by / l];
    // Convex (a right turn, the inside on the right): the outline is met going in; a
    // notch's corner: going out.
    let convex = ta[0] * tb[1] - ta[1] * tb[0] > 0.0;
    let reach = 0.5 * la.min(lb);
    let gap = (1..)
        .map(|i| i as f32 * 0.25)
        .take_while(|&t| t <= reach)
        .find(|&t| inside(p[0] + bisector[0] * t, p[1] + bisector[1] * t) == convex)?
        - 0.125;
    // A circle of radius r touching both sides lies r (1 / sin(half) - 1) from the corner.
    let r = gap / (1.0 / half.sin() - 1.0);
    // A blunt corner's steps leave a gap of a pixel or so, which would be a large radius:
    // a gap that small is no rounding.
    if r < MIN_CORNER_RADIUS || gap < MIN_CORNER_GAP {
        return None;
    }
    // Where the curve meets the sides; short of half of either, so that two rounded
    // corners on a short side don't meet in one point.
    let along = (r / half.tan()).min(reach - 0.5);
    let r = along * half.tan();
    let (start, end) = (a.step(p, -along), b.step(p, along));
    // The outline between where the curve meets the sides (seen from its center).
    let c = [
        p[0] + bisector[0] * r / half.sin(),
        p[1] + bisector[1] * r / half.sin(),
    ];
    let cross = |x: P2, y: P2| (x[0] - c[0]) * (y[1] - c[1]) - (x[1] - c[1]) * (y[0] - c[0]);
    let side = cross(start, end).signum();
    let n = d.len();
    let w = ((1.5 * along) as usize + 3).min(n / 2);
    let (mut round, mut sharp, mut count) = (0.0, 0.0, 0usize);
    for i in 0..=2 * w {
        let q = d[(k + n + i - w) % n];
        if cross(start, q) * side < 0.0 || cross(q, end) * side < 0.0 {
            continue;
        }
        round += ((q[0] - c[0]).hypot(q[1] - c[1]) - r).abs();
        sharp += a.off(q).min(b.off(q));
        count += 1;
    }
    if count < 2 || round > sharp || round > tol * count as f32 {
        return None;
    }
    // Handles for a circle's arc turning by turn.
    let h = 4.0 / 3.0 * (turn / 4.0).tan() * r;
    let (hs, he) = (a.tangent(start), b.tangent(end));
    Some((
        start,
        end,
        [[hs[0] * h, hs[1] * h], [-he[0] * h, -he[1] * h]],
    ))
}

/// Closed outline `d` (a pixel apart) cut in `pieces`, as a path: its points (where the
/// pieces meet, or where a rounded corner's curve meets them) and their handles (see
/// [Traced::handles]). A short piece whose neighbors meet by it is left out (a rounded
/// corner's middle); one not fitted is straight. Each corner is where the curves of its
/// pieces meet, when the outline passes within `reach` of it near where they were cut
/// (else where they were cut); a corner the region for which `inside` holds rounds is
/// rounded (see [rounding]).
fn path(
    d: &[P2],
    pieces: &[Piece],
    tol: f32,
    reach: f32,
    inside: impl Fn(f32, f32) -> bool,
) -> (Vec<P2>, Vec<[P2; 2]>) {
    let n = d.len();
    let len = |p: &Piece| (p.to + n - p.from) % n;
    let dist = |p: P2, q: P2| (p[0] - q[0]).hypot(p[1] - q[1]);
    let mut pieces = pieces.to_vec();
    // Short pieces left out when their neighbors meet by them: a rounded corner's middle,
    // which the corner's rounding then follows.
    while pieces.len() > 3 {
        let m = pieces.len();
        let short = (0..m).find(|&k| {
            let (a, p, b) = (pieces[(k + m - 1) % m], pieces[k], pieces[(k + 1) % m]);
            let (Some(ca), Some(cb)) = (a.curve, b.curve) else {
                return false;
            };
            if len(&p) > 3 * MIN_PIECE {
                return false;
            }
            // Turning, from one neighbor to it and on to the other, the same way as
            // they do, and less.
            let (s, e) = (d[p.from], d[p.to]);
            let l = dist(s, e).max(1e-6);
            let tp = [(e[0] - s[0]) / l, (e[1] - s[1]) / l];
            let (ta, tb) = (ca.tangent(s), cb.tangent(e));
            let cross = |u: P2, v: P2| u[0] * v[1] - u[1] * v[0];
            let whole = cross(ta, tb);
            if cross(ta, tp) * whole <= 0.0 || cross(tp, tb) * whole <= 0.0 {
                return false;
            }
            // Meeting (not only coming close) by it.
            let mid = d[(p.from + len(&p) / 2) % n];
            let j = joint(&ca, &cb, mid);
            ca.off(j).max(cb.off(j)) <= tol && dist(j, mid) <= 0.5 * len(&p) as f32 + 2.0
        });
        let Some(k) = short else { break };
        let mid = (pieces[k].from + len(&pieces[k]) / 2) % n;
        pieces[(k + m - 1) % m].to = mid;
        pieces[(k + 1) % m].from = mid;
        pieces.remove(k);
    }
    // The others straight, from end to end.
    let curves: Vec<Curve> = (pieces.iter())
        .map(|p| {
            p.curve.unwrap_or_else(|| {
                let (a, b) = (d[p.from], d[p.to]);
                let l = dist(a, b).max(1e-6);
                Curve::Line {
                    at: a,
                    dir: [(b[0] - a[0]) / l, (b[1] - a[1]) / l],
                }
            })
        })
        .collect();
    let m = pieces.len();
    // Where the curves meet, when the outline passes within reach of it, about where
    // they were cut (a rounded corner's outline passes it by).
    let corners: Vec<P2> = (0..m)
        .map(|k| {
            let at = pieces[k].from;
            let p = joint(&curves[(k + m - 1) % m], &curves[k], d[at]);
            let w = ((2.0 * reach) as usize + MIN_PIECE).min(n / 2);
            let near = (0..=2 * w)
                .map(|i| dist(p, d[(at + n + i - w) % n]))
                .fold(f32::MAX, f32::min);
            if near <= reach { p } else { d[at] }
        })
        .collect();
    let roundings: Vec<Option<Rounding>> = (0..m)
        .map(|k| {
            let j = (k + m - 1) % m;
            rounding(
                d,
                pieces[k].from,
                corners[k],
                (&curves[j], len(&pieces[j]) as f32),
                (&curves[k], len(&pieces[k]) as f32),
                tol,
                &inside,
            )
        })
        .collect();
    let mut segments: Vec<Segment> = Vec::new();
    for k in 0..m {
        let next = (k + 1) % m;
        let start = roundings[k].map_or(corners[k], |r| r.1);
        let end = roundings[next].map_or(corners[next], |r| r.0);
        match curves[k] {
            Curve::Line { .. } => segments.push((start, None)),
            arc => {
                let ends = [d[pieces[k].from], d[pieces[k].to]];
                segments.extend(arc_segments(&arc, start, end, ends));
            }
        }
        if let Some((a, b, [ha, hb])) = roundings[next] {
            let controls = [[a[0] + ha[0], a[1] + ha[1]], [b[0] + hb[0], b[1] + hb[1]]];
            segments.push((a, Some(controls)));
        }
    }
    let s = segments.len();
    let points: Vec<P2> = segments.iter().map(|s| s.0).collect();
    let mut handles: Vec<[P2; 2]> = (0..s)
        .map(|i| {
            let p = segments[i].0;
            let from = |c: P2| [c[0] - p[0], c[1] - p[1]];
            let into = segments[(i + s - 1) % s].1.map_or([0.0; 2], |c| from(c[1]));
            let out = segments[i].1.map_or([0.0; 2], |c| from(c[0]));
            [into, out]
        })
        .collect();
    if handles.iter().flatten().all(|h| *h == [0.0; 2]) {
        handles.clear();
    }
    (points, handles)
}

/// The line closest to `pts` (least squares across it): its point at their mean and its
/// direction, a unit vector.
fn fit_line(pts: &[P2]) -> Option<(P2, P2)> {
    if pts.len() < 2 {
        return None;
    }
    let n = pts.len() as f64;
    let (mx, my) = pts.iter().fold((0.0, 0.0), |(x, y), p| {
        (x + p[0] as f64 / n, y + p[1] as f64 / n)
    });
    let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
    for p in pts {
        let (dx, dy) = (p[0] as f64 - mx, p[1] as f64 - my);
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
    }
    if sxx + syy < 1e-9 {
        return None;
    }
    let angle = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    Some((
        [mx as f32, my as f32],
        [angle.cos() as f32, angle.sin() as f32],
    ))
}

/// Where lines `a` and `b` (a point and a unit direction each) meet; `None` when they
/// are within 10° of parallel.
fn meet(a: (P2, P2), b: (P2, P2)) -> Option<P2> {
    let ((p, d), (q, e)) = (a, b);
    let cross = d[0] * e[1] - d[1] * e[0];
    if cross.abs() < 10f32.to_radians().sin() {
        return None;
    }
    let t = ((q[0] - p[0]) * e[1] - (q[1] - p[1]) * e[0]) / cross;
    Some([p[0] + d[0] * t, p[1] + d[1] * t])
}

/// The outline traced around the pixels of box `b` for which `inside` holds, as straight
/// lines and circle's arcs (a pixel's steps along a slant made straight), its corners
/// where they meet, rounded where the region rounds them; and the rounded rectangle of
/// its box. `None` when it has fewer than three points.
fn trace(
    b: [usize; 4],
    inside: impl Fn(usize, usize) -> bool,
    tolerance: Option<f32>,
) -> Option<Traced> {
    let ring: Vec<P2> = boundary(b, &inside)
        .into_iter()
        .map(|p| [p[0] as f32, p[1] as f32])
        .collect();
    if ring.len() < 3 {
        return None;
    }
    let (w, h) = ((b[2] - b[0] + 1) as f32, (b[3] - b[1] + 1) as f32);
    // A pixel's steps, and a scan's rough edge, stray from the line or arc they follow:
    // by `tolerance` (from a pixel, when it is less or no number, to a share of the size),
    // else by a share of the size.
    let eps = (TRACE_TOLERANCE * w.max(h)).max(1.0);
    let auto = (0.25 * eps).clamp(1.25, 3.0);
    let most = (MAX_TRACE_SHARE * w.max(h)).max(MIN_TRACE_TOLERANCE);
    let tol = tolerance.map_or(auto, |t| t.max(MIN_TRACE_TOLERANCE).min(most));
    // Start at the point farthest from the box's center: on a corner (partway round it
    // when it is rounded), as the start is kept.
    let mid = [b[0] as f32 + w / 2.0, b[1] as f32 + h / 2.0];
    let from_mid = |p: &P2| (p[0] - mid[0]).hypot(p[1] - mid[1]);
    let start = (0..ring.len())
        .max_by(|&i, &j| from_mid(&ring[i]).total_cmp(&from_mid(&ring[j])))
        .unwrap_or(0);
    let mut ring = ring;
    ring.rotate_left(start);
    // Split at the corner farthest from the first, so both halves are open lines.
    let far = (0..ring.len())
        .max_by(|&i, &j| {
            let d = |k: usize| (ring[k][0] - ring[0][0]).hypot(ring[k][1] - ring[0][1]);
            d(i).total_cmp(&d(j))
        })
        .unwrap_or(0);
    let mut closed = ring.clone();
    closed.push(ring[0]);
    let mut points = simplify(&closed[..=far], eps);
    points.pop();
    points.extend(simplify(&closed[far..], eps));
    points.pop();
    if points.len() < 3 {
        return None;
    }
    let points = pruned(points, eps);
    if points.len() < 3 {
        return None;
    }
    // Where each corner kept is among the outline's points a pixel apart.
    let (d, at) = dense(&ring);
    let mut cuts = Vec::with_capacity(points.len());
    let mut from = 0;
    for p in &points {
        let i = (from..ring.len()).find(|&i| ring[i] == *p)?;
        cuts.push(at[i]);
        from = i + 1;
    }
    let inside_box = |x: f32, y: f32| {
        x >= b[0] as f32
            && y >= b[1] as f32
            && x < (b[2] + 1) as f32
            && y < (b[3] + 1) as f32
            && inside(x as usize, y as usize)
    };
    let traced = |tol: f32| path(&d, &pieces(&d, &cuts, tol), tol, 3.0 * eps, inside_box);
    let (mut points, mut handles) = traced(tol);
    // Too few points within the tolerance given (lines and arcs joined round): by the
    // size's.
    if points.len() < 3 && tol != auto {
        (points, handles) = traced(auto);
    }
    if points.len() < 3 {
        return None;
    }
    let center = [b[0] as f32 + w / 2.0, b[1] as f32 + h / 2.0];
    let radius = corner_radius(b, &inside);
    Some(Traced {
        points,
        handles,
        center,
        rect: Fit::Rect {
            size: [w, h],
            radius: if radius < 1.0 { 0.0 } else { radius },
        },
    })
}

/// Grows a polygon traced, and its rectangle, by `d` pixels across (a line drawing's line
/// width), about its center.
fn grow_traced(mut t: Traced, d: f32) -> Traced {
    if d <= 0.0 {
        return t;
    }
    let Fit::Rect { size, .. } = t.rect else {
        return t;
    };
    let k = [(size[0] + d) / size[0], (size[1] + d) / size[1]];
    for p in &mut t.points {
        *p = [
            t.center[0] + (p[0] - t.center[0]) * k[0],
            t.center[1] + (p[1] - t.center[1]) * k[1],
        ];
    }
    for h in t.handles.iter_mut().flatten() {
        *h = [h[0] * k[0], h[1] * k[1]];
    }
    let mut f = Found {
        center: t.center,
        fit: t.rect,
        alt: None,
    };
    f = grow(f, d);
    t.rect = f.fit;
    t
}

/// Which pixels of `img` are of the panel's tone: the image split in two tones, the
/// background the tone of most of its edges; or, when no threshold splits it well, the
/// background the plain paper along its edges (see [on_paper]), whose tone then comes
/// with it. Fails when it has no two clear tones nor plain paper, or its edges aren't
/// plain background.
fn foreground(img: &GrayImage) -> Result<(Vec<bool>, Option<u8>), Problem> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let px = img.as_raw();
    let edge: Vec<usize> = (0..w)
        .flat_map(|x| [x, (h - 1) * w + x])
        .chain((1..h - 1).flat_map(|y| [y * w, y * w + w - 1]))
        .collect();
    let (t, separability) = otsu(px);
    if separability < MIN_SEPARABILITY {
        return on_paper(img, &edge);
    }
    // The background is the tone of most of the edges.
    let dark_edge = edge.iter().filter(|&&i| px[i] <= t).count();
    let bg_dark = dark_edge * 2 > edge.len();
    let agree = if bg_dark {
        dark_edge
    } else {
        edge.len() - dark_edge
    };
    if (agree as f32) < MIN_BORDER_AGREEMENT * edge.len() as f32 {
        return Err(Problem::Cropped);
    }
    Ok((px.iter().map(|&v| (v <= t) != bg_dark).collect(), None))
}

/// [foreground] for an image whose tones no threshold splits well, such as a panel printed
/// with artwork whose light tones run up to the paper's: the background is the tone of
/// its edges, when they are plain paper, and only what is of that tone (within
/// [PAPER_TOLERANCE]); then specks of it within the panel (see [SPECK_RADIUS]) are of the
/// panel. The mask, with the paper's tone. Fails when the edges aren't one flat tone.
fn on_paper(img: &GrayImage, edge: &[usize]) -> Result<(Vec<bool>, Option<u8>), Problem> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let px = img.as_raw();
    let median = |mut v: Vec<u8>| {
        let mid = v.len() / 2;
        *v.select_nth_unstable(mid).1
    };
    let paper = median(edge.iter().map(|&i| px[i]).collect());
    let spread = median(edge.iter().map(|&i| px[i].abs_diff(paper)).collect());
    if spread > MAX_PAPER_SPREAD {
        return Err(Problem::LowContrast);
    }
    let tolerance = PAPER_TOLERANCE.max(spread.saturating_mul(4));
    let background: Vec<bool> = px.iter().map(|&v| v.abs_diff(paper) <= tolerance).collect();
    // One flat tone: nothing on the paper.
    if background.iter().all(|&b| b) {
        return Err(Problem::LowContrast);
    }
    let agree = edge.iter().filter(|&&i| background[i]).count();
    if (agree as f32) < MIN_BORDER_AGREEMENT * edge.len() as f32 {
        return Err(Problem::Cropped);
    }
    let background = opened(&background, w, h, SPECK_RADIUS);
    Ok((background.iter().map(|&b| !b).collect(), Some(paper)))
}

/// The average tone of the panel's pixels (`fg`) within [EDGE_BAND] of region `id`
/// (`label`, of a `w` × `h` image `px`, its box `b`); the paper's tone `paper` when
/// there are none.
fn edge_tone(
    px: &[u8],
    fg: &[bool],
    label: &[u32],
    w: usize,
    b: [usize; 4],
    id: u32,
    paper: u8,
) -> f32 {
    let h = label.len() / w;
    let d = EDGE_BAND;
    let (x0, y0) = (b[0].saturating_sub(d), b[1].saturating_sub(d));
    let (x1, y1) = ((b[2] + d).min(w - 1), (b[3] + d).min(h - 1));
    let (mut sum, mut n) = (0u64, 0u64);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let i = y * w + x;
            if !fg[i] {
                continue;
            }
            let near = (y.saturating_sub(d)..=(y + d).min(h - 1)).any(|yy| {
                (x.saturating_sub(d)..=(x + d).min(w - 1)).any(|xx| label[yy * w + xx] == id)
            });
            if near {
                sum += px[i] as u64;
                n += 1;
            }
        }
    }
    if n == 0 {
        paper as f32
    } else {
        sum as f32 / n as f32
    }
}

/// The largest circle inside the pixels of box `b` for which `inside` holds, as a fit,
/// when the region's edge follows it along at least [CIRCLE_SUPPORT] of its way round and
/// the region is larger than it (a cut circle with a white area of the artwork beside it,
/// see [CIRCLE_SUPPORT]); `None` otherwise.
fn inscribed_circle(b: [usize; 4], inside: impl Fn(usize, usize) -> bool) -> Option<Found> {
    let (bw, bh) = (b[2] - b[0] + 1, b[3] - b[1] + 1);
    let at = |x: usize, y: usize| inside(b[0] + x, b[1] + y);
    // Distance to the nearest pixel outside, in chamfer steps (3 along, 4 across).
    let mut dist = vec![0u32; bw * bh];
    let mut n = 0usize;
    for y in 0..bh {
        for x in 0..bw {
            if !at(x, y) {
                continue;
            }
            n += 1;
            let get = |dx: i64, dy: i64, dist: &[u32]| {
                let (xx, yy) = (x as i64 + dx, y as i64 + dy);
                if xx < 0 || yy < 0 || xx >= bw as i64 || yy >= bh as i64 {
                    0
                } else {
                    dist[yy as usize * bw + xx as usize]
                }
            };
            let v = [(-1, 0, 3), (0, -1, 3), (-1, -1, 4), (1, -1, 4)]
                .iter()
                .map(|&(dx, dy, c)| get(dx, dy, &dist) + c)
                .min()
                .unwrap();
            dist[y * bw + x] = v;
        }
    }
    for y in (0..bh).rev() {
        for x in (0..bw).rev() {
            let i = y * bw + x;
            if dist[i] == 0 {
                continue;
            }
            let get = |dx: i64, dy: i64| {
                let (xx, yy) = (x as i64 + dx, y as i64 + dy);
                if xx < 0 || yy < 0 || xx >= bw as i64 || yy >= bh as i64 {
                    0
                } else {
                    dist[yy as usize * bw + xx as usize]
                }
            };
            let v = [(1, 0, 3), (0, 1, 3), (1, 1, 4), (-1, 1, 4)]
                .iter()
                .map(|&(dx, dy, c)| get(dx, dy) + c)
                .min()
                .unwrap();
            dist[i] = dist[i].min(v);
        }
    }
    let (best, &d) = dist.iter().enumerate().max_by_key(|(_, d)| **d)?;
    // The chamfer distance is rough: the radius is the nearest pixel outside's, from a
    // center moved, step by step, to where that is farthest.
    let reach = (d / 3 + 4) as i64;
    let nearest_out = |c: [i64; 2]| {
        let mut r2 = i64::MAX;
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let (x, y) = (c[0] + dx, c[1] + dy);
                let out = x < 0 || y < 0 || x >= bw as i64 || y >= bh as i64;
                if out || !at(x as usize, y as usize) {
                    r2 = r2.min(dx * dx + dy * dy);
                }
            }
        }
        r2
    };
    let mut c = [(best % bw) as i64, (best / bw) as i64];
    let mut r2 = nearest_out(c);
    for step in [4, 2, 1] {
        loop {
            let around = [
                [-1, 0],
                [1, 0],
                [0, -1],
                [0, 1],
                [-1, -1],
                [1, -1],
                [-1, 1],
                [1, 1],
            ];
            let next = (around.iter())
                .map(|d| [c[0] + d[0] * step, c[1] + d[1] * step])
                .map(|p| (nearest_out(p), p))
                .max_by_key(|(r2, _)| *r2)
                .filter(|(n, _)| *n > r2);
            let Some((n, p)) = next else { break };
            (r2, c) = (n, p);
        }
    }
    let c = [c[0] as f32 + 0.5, c[1] as f32 + 0.5];
    let r = (r2 as f32).sqrt() - 0.5;
    if r < 2.0 || (n as f32) < 1.05 * PI * r * r {
        return None;
    }
    // How much of the way round, just outside it, is outside the region.
    let steps = 360;
    let support = (0..steps)
        .filter(|k| {
            let a = *k as f32 / steps as f32 * 2.0 * PI;
            let (x, y) = (c[0] + (r + 3.0) * a.cos(), c[1] + (r + 3.0) * a.sin());
            x < 0.0 || y < 0.0 || x >= bw as f32 || y >= bh as f32 || !at(x as usize, y as usize)
        })
        .count();
    if (support as f32) < CIRCLE_SUPPORT * steps as f32 {
        return None;
    }
    Some(Found {
        center: [b[0] as f32 + c[0], b[1] as f32 + c[1]],
        fit: Fit::Ellipse {
            size: [2.0 * r + 1.0; 2],
        },
        alt: None,
    })
}

/// `mask`, `w` × `h`, opened: shrunk by `r` pixels, then grown back by as much (each
/// time over a square of side 2r + 1), so that what is narrower than that square goes
/// and the rest keeps its shape but for corners rounded by about `r`.
fn opened(mask: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    // One pass along rows or columns: each pixel set when all (`all`) or any of the
    // pixels within `r` of it along that line are.
    let pass = |m: &[bool], rows: bool, all: bool| -> Vec<bool> {
        let (n, len) = if rows { (h, w) } else { (w, h) };
        let at = |line: usize, i: usize| if rows { line * w + i } else { i * w + line };
        let mut out = vec![false; w * h];
        for line in 0..n {
            // How many pixels set from the line's start to each point (prefix sums).
            let mut sum = vec![0usize; len + 1];
            for i in 0..len {
                sum[i + 1] = sum[i] + m[at(line, i)] as usize;
            }
            for i in 0..len {
                let (a, b) = (i.saturating_sub(r), (i + r + 1).min(len));
                let set = sum[b] - sum[a];
                out[at(line, i)] = if all { set == b - a } else { set > 0 };
            }
        }
        out
    };
    let shrunk = pass(&pass(mask, true, true), false, true);
    pass(&pass(&shrunk, true, false), false, false)
}

/// The panel among the `regions` of a `w` × `h` image: the largest of its tone, its box
/// covering at least [MIN_PANEL_AREA] of the image.
fn panel_of(regions: &[Region], w: usize, h: usize) -> Result<&Region, Problem> {
    let min_panel = (MIN_PANEL_AREA * (w * h) as f32) as usize;
    regions
        .iter()
        .filter(|r| r.fg)
        .max_by_key(|r| r.n)
        .filter(|r| r.box_area() >= min_panel)
        .ok_or(Problem::NoPanel)
}

/// Largest width or height of the image the outer shape is found on (see [on_outer_shape]),
/// but for a long strip's: quick enough to run at a click, a pixel under 0.15 mm across
/// 300 mm.
const CENTER_SIDE: u32 = 2048;

/// The middle of the panel on `image` (a PNG or JPEG file), placed by `at`: the middle of the box
/// of the panel found as [detect_with] finds it (a drawing's outer line, a scan's
/// plate), wherever it lies in the image. Read from any image: a scan, or a
/// drawing as rendered.
pub fn panel_center(image: &[u8], at: &Placement) -> Result<P2, Problem> {
    on_outer_shape(image, at, |b, _, _| {
        // Pixel b[0] spans b[0] to b[0] + 1: the box's middle.
        [
            (b[0] + b[2] + 1) as f32 / 2.0,
            (b[1] + b[3] + 1) as f32 / 2.0,
        ]
    })
    .map(|(mid, place)| place(mid))
}

/// The edge of the outer shape on `image` (a PNG or JPEG file), placed by `at`, as found,
/// before any shape is fitted to it: the corners of its pixels' edges, in order round it,
/// clockwise on the image. Found as [panel_center] finds it, on the image reduced likewise.
/// A drawing's is the outer edge of its line, where [detect_with] gives the line's middle;
/// a line that doesn't close is [Problem::NoPanel].
pub fn outline_points(image: &[u8], at: &Placement) -> Result<Vec<P2>, Problem> {
    let (ring, place) =
        on_outer_shape(image, at, |b, own, closed| closed.then(|| boundary(b, own)))?;
    let ring = ring.ok_or(Problem::NoPanel)?;
    Ok(ring.iter().map(|p| place(p.map(|v| v as f32))).collect())
}

/// What `read` gives for the outer shape on `image`, from its box, which pixels are its
/// own and whether it is closed (solid, or lines closing in a panel's inside), on the image
/// reduced to [CENTER_SIDE]; and what places a point of that reduced image as `at` says.
fn on_outer_shape<T, R>(
    image: &[u8],
    at: &Placement,
    read: R,
) -> Result<(T, impl Fn(P2) -> P2 + use<T, R>), Problem>
where
    R: FnOnce([usize; 4], &dyn Fn(usize, usize) -> bool, bool) -> T,
{
    let decoded = image::load_from_memory(image).map_err(|_| Problem::Unreadable)?;
    let size_px = at.size_px.unwrap_or([decoded.width(), decoded.height()]);
    // A long strip is reduced less, to keep [MIN_SIDE] pixels across its short side.
    let (short, long) = (
        decoded.width().min(decoded.height()).max(1),
        decoded.width().max(decoded.height()),
    );
    let side = (MIN_SIDE as u64 * long as u64).div_ceil(short as u64);
    let side = side.clamp(CENTER_SIDE as u64, MAX_DETECT_SIDE as u64) as u32;
    let decoded = reduced_to(decoded, side);
    let (img, pad) = flatten(&decoded);
    drop(decoded);
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w.min(h) < MIN_SIDE {
        return Err(Problem::TooSmall);
    }
    // The placement's pixels may be the image's at another size.
    let k = [
        size_px[0] as f32 / (img.width() - 2 * pad).max(1) as f32,
        size_px[1] as f32 / (img.height() - 2 * pad).max(1) as f32,
    ];
    // A scale that isn't positive and finite reads as no resolution at all.
    let mm = [at.mm_per_px[0] * k[0], at.mm_per_px[1] * k[1]];
    if !mm.iter().all(|v| v.is_finite() && *v > 0.0) {
        return Err(Problem::LowResolution { px_per_mm: 0.0 });
    }
    let (fg, _) = foreground(&img)?;
    let (label, regions) = regions(&fg, w, h, |_| Ok(()))?;
    let outer = panel_of(&regions, w, h)?;
    let min_panel = (MIN_PANEL_AREA * (w * h) as f32) as usize;
    let closed = outer.n as f32 >= SOLID_FILL * outer.box_area() as f32
        || regions
            .iter()
            .any(|r| !r.fg && !r.border && r.within(outer.bbox) && r.box_area() >= min_panel);
    let own = |x: usize, y: usize| std::ptr::eq(&regions[label[y * w + x] as usize], outer);
    let found = read(outer.bbox, &own, closed);
    let (to_page, pad) = (at.to_page, pad as f32);
    let place = move |p: P2| to_page.apply([(p[0] - pad) * k[0], (p[1] - pad) * k[1]]);
    Ok((found, place))
}

/// The shapes on a grayscale image at `px_per_mm`, in pixels, outlines traced within
/// `tolerance`; fails with what makes it unfit (see the module's description). Says how far
/// it is in `progress` (from [READ_SHARE] to 1), and stops once it is canceled there.
fn detect_gray_with(
    img: &GrayImage,
    px_per_mm: f32,
    tolerance: Tolerance,
    progress: &Steps,
) -> Result<Detection, Problem> {
    let tolerance = tolerance.mm().map(|mm| mm * px_per_mm);
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w.min(h) < MIN_SIDE {
        return Err(Problem::TooSmall);
    }
    if px_per_mm < MIN_PX_PER_MM {
        return Err(Problem::LowResolution { px_per_mm });
    }
    let (fg, paper) = foreground(img)?;
    progress.set(Step::Regions, READ_SHARE);
    let (label, regions) = regions(&fg, w, h, |done| {
        check(progress, READ_SHARE + REGIONS_SHARE * done)
    })?;
    progress.set(Step::Fitting, READ_SHARE + REGIONS_SHARE);
    let min_panel = (MIN_PANEL_AREA * (w * h) as f32) as usize;
    let panel = panel_of(&regions, w, h)?;
    let solid = panel.n as f32 >= SOLID_FILL * panel.box_area() as f32;
    // Background regions the panel closes in: holes, and a drawing's inside.
    let mut closed: Vec<(usize, &Region)> = regions
        .iter()
        .enumerate()
        .filter(|(_, r)| !r.fg && !r.border && r.within(panel.bbox))
        .collect();
    // In a drawing, the panel's inside is the largest closed region.
    let inside = if solid {
        None
    } else {
        closed.sort_by_key(|(_, r)| std::cmp::Reverse(r.n));
        let first = closed.first().copied();
        Some(
            first
                .filter(|(_, r)| r.box_area() >= min_panel)
                .ok_or(Problem::NoPanel)?,
        )
    };
    let outside = |i: usize| {
        let r = &regions[label[i] as usize];
        !r.fg && r.border
    };
    let line_width = |r: &Region| {
        let (x, y) = (r.bbox[2] + 1, (r.bbox[1] + r.bbox[3]) / 2);
        if solid || x >= w {
            0.0
        } else {
            run_right(&fg, w, x, y) as f32
        }
    };
    let mut out = Detection::default();
    let outline_box = inside.map_or(panel.bbox, |(_, r)| r.bbox);
    let outline_in = |x: usize, y: usize| !outside(y * w + x);
    out.outline = fit(outline_box, outline_in);
    let outline_grown = inside.map_or(0.0, |(_, r)| line_width(r));
    if let Some(o) = &mut out.outline {
        *o = grow(*o, outline_grown);
    } else {
        out.outline_traced =
            trace(outline_box, outline_in, tolerance).map(|t| grow_traced(t, outline_grown));
    }
    let min_hole = (MIN_HOLE_MM * px_per_mm).max(4.0) as usize;
    let count = closed.len().max(1) as f32;
    for (done, (i, r)) in closed.into_iter().enumerate() {
        check(
            progress,
            READ_SHARE + REGIONS_SHARE + (1.0 - READ_SHARE - REGIONS_SHARE) * done as f32 / count,
        )?;
        if inside.is_some_and(|(j, _)| j == i) {
            continue;
        }
        let b = r.bbox;
        if (b[2] - b[0] + 1).max(b[3] - b[1] + 1) < min_hole || !r.within(outline_box) {
            continue;
        }
        let in_hole = |x: usize, y: usize| label[y * w + x] == i as u32;
        // On plain paper: a white area of the artwork, fading into light gray, is no hole;
        // a hole joined to one is the circle cut.
        if let Some(paper) = paper {
            let tone = edge_tone(img.as_raw(), &fg, &label, w, b, i as u32, paper);
            let contrast = (paper as f32 - tone).abs();
            let round = || {
                fit(b, in_hole).is_some_and(
                    |f| matches!(f.fit, Fit::Ellipse { size } if (size[0] - size[1]).abs() < 1.0),
                )
            };
            if contrast < ROUND_EDGE_CONTRAST || contrast < EDGE_CONTRAST && !round() {
                continue;
            }
            // Specks of the panel's tone within it (dust) are of it, as for a fit.
            let speck = min_hole * min_hole / 4;
            let filled = |x: usize, y: usize| {
                let l = label[y * w + x] as usize;
                l == i || (regions[l].fg && regions[l].n < speck && regions[l].within(b))
            };
            if let Some(mut c) = inscribed_circle(b, filled) {
                // A near-round ellipse, or a square with large rounded corners, fills its
                // circle too: its own fit is offered beside it when centered on it, as a
                // hole joined to a white area of the artwork is not.
                let own = fit(b, in_hole).map(|f| grow(f, line_width(r)));
                if let Some(f) = own {
                    let off = (f.center[0] - c.center[0]).hypot(f.center[1] - c.center[1]);
                    let round =
                        matches!(f.fit, Fit::Ellipse { size } if (size[0] - size[1]).abs() < 1.0);
                    if off <= 1.0 && !round {
                        c.alt = Some(f.fit);
                    }
                }
                out.holes.push(c);
                continue;
            }
        }
        match fit(b, in_hole) {
            Some(f) => out.holes.push(grow(f, line_width(r))),
            None => match trace(b, in_hole, tolerance) {
                Some(t) => out.traced.push(grow_traced(t, line_width(r))),
                None => out.unrecognized += 1,
            },
        }
    }
    Ok(out)
}

// For tests; here, after the code.

/// [detect_gray_with], without progress.
#[cfg(test)]
pub fn detect_gray(img: &GrayImage, px_per_mm: f32) -> Result<Detection, Problem> {
    detect_gray_with(img, px_per_mm, Tolerance::Auto, &Steps::new(&()))
}

/// A PNG of a dark plate with holes (see `sample::plate`), for other modules' tests.
#[cfg(any(test, feature = "test-support"))]
pub fn sample_plate_png() -> Vec<u8> {
    let mut png = Vec::new();
    sample::plate()
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    png
}

/// A PNG of [sample_plate_png]'s plate, `k` times as many pixels across.
#[cfg(any(test, feature = "test-support"))]
pub fn plate_png(k: f32) -> Vec<u8> {
    let mut png = Vec::new();
    sample::plate_at(k)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    png
}

#[cfg(any(test, feature = "test-support"))]
mod sample {
    use super::*;

    pub(super) const DARK: u8 = 20;
    pub(super) const LIGHT: u8 = 235;

    /// A light image of `w` × `h`, dark where `paint` says.
    pub(super) fn image(w: u32, h: u32, paint: impl Fn(f32, f32) -> bool) -> GrayImage {
        GrayImage::from_fn(w, h, |x, y| {
            let dark = paint(x as f32 + 0.5, y as f32 + 0.5);
            image::Luma([if dark { DARK } else { LIGHT }])
        })
    }

    pub(super) fn in_circle(x: f32, y: f32, c: P2, d: f32) -> bool {
        (x - c[0]).powi(2) + (y - c[1]).powi(2) <= (d / 2.0).powi(2)
    }

    pub(super) fn in_rect(x: f32, y: f32, b: [f32; 4]) -> bool {
        x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3]
    }

    /// A dark plate (500 × 300 px, from 50, 50) with round holes of 60, 60 and 20 px and
    /// an 80 × 40 px slot, on white.
    pub(super) fn plate() -> GrayImage {
        plate_at(1.0)
    }

    /// [plate], `k` times as many pixels across.
    pub(super) fn plate_at(k: f32) -> GrayImage {
        let side = |v: f32| (v * k).round() as u32;
        image(side(600.0), side(400.0), |x, y| {
            let (x, y) = (x / k, y / k);
            in_rect(x, y, [50.0, 50.0, 550.0, 350.0])
                && !in_circle(x, y, [150.0, 150.0], 60.0)
                && !in_circle(x, y, [300.0, 150.0], 60.0)
                && !in_circle(x, y, [450.0, 280.0], 20.0)
                && !in_rect(x, y, [160.0, 240.0, 240.0, 280.0])
        })
    }
}

#[cfg(test)]
mod evaluation;

#[cfg(test)]
mod tests {
    use super::sample::*;
    use super::*;

    fn png(img: &GrayImage) -> Vec<u8> {
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    /// The left, top, right and bottom of `ring`.
    fn bounds(ring: &[P2]) -> [f32; 4] {
        ring.iter()
            .fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, p| {
                [
                    b[0].min(p[0]),
                    b[1].min(p[1]),
                    b[2].max(p[0]),
                    b[3].max(p[1]),
                ]
            })
    }

    #[test]
    fn a_drawings_edge_is_its_lines_outer_edge_when_the_line_closes() {
        // A rectangle in 3 px lines, its top line broken by `gap` px.
        let drawing = |gap: f32| {
            png(&image(600, 400, |x, y| {
                in_rect(x, y, [50.0, 50.0, 550.0, 350.0])
                    && !in_rect(x, y, [53.0, 53.0, 547.0, 347.0])
                    && !(y < 60.0 && x > 300.0 && x < 300.0 + gap)
            }))
        };
        let at = Placement::image([0.25; 2]);
        let ring = outline_points(&drawing(0.0), &at).unwrap();
        assert_eq!(bounds(&ring), [12.5, 12.5, 137.5, 87.5]);
        // Broken, it closes nothing in: no outline, as for [detect_with]; its box still
        // has a middle.
        let broken = drawing(4.0);
        assert_eq!(outline_points(&broken, &at), Err(Problem::NoPanel));
        assert_eq!(panel_center(&broken, &at), Ok([75.0, 50.0]));
    }

    #[test]
    fn a_long_strip_is_large_enough_as_for_detection() {
        let strip = |h: u32| {
            png(&image(4096, h, |x, y| {
                in_rect(x, y, [100.0, 50.0, 3996.0, h as f32 - 50.0])
            }))
        };
        let at = Placement::image([0.25; 2]);
        let b = bounds(&outline_points(&strip(300), &at).unwrap());
        for (v, expected) in b.iter().zip([25.0, 12.5, 999.0, 62.5]) {
            assert!((v - expected).abs() < 0.5, "{b:?}");
        }
        let c = panel_center(&strip(300), &at).unwrap();
        assert!(
            (c[0] - 512.0).abs() < 0.5 && (c[1] - 37.5).abs() < 0.5,
            "{c:?}"
        );
        assert_eq!(outline_points(&strip(199), &at), Err(Problem::TooSmall));
    }

    #[test]
    fn only_polygons_with_as_many_corners_are_the_same_shape() {
        let square = |o: f32| Placed::Polygon {
            points: vec![[o, 0.0], [o + 10.0, 0.0], [o + 10.0, 10.0], [o, 10.0]],
            handles: vec![],
        };
        let triangle = Placed::Polygon {
            points: vec![[0.0, 0.0], [10.0, 0.0], [5.0, 10.0]],
            handles: vec![],
        };
        let rect = Placed::Rect {
            center: [5.0, 5.0],
            size: [10.0, 10.0],
            rotation: 0.0,
            radius: 0.0,
        };
        assert!(same_polygon(&square(0.0), &square(30.0)));
        assert!(!same_polygon(&square(0.0), &triangle));
        assert!(!same_polygon(&square(0.0), &rect));
    }

    #[test]
    fn a_curved_polygon_is_drawn_along_its_curves_and_measured_from_its_edge() {
        // A square whose right side bulges out: a curve from (10, 0) to (10, 10).
        let flat = [0.0, 0.0];
        let d = Placed::Polygon {
            points: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            handles: vec![
                [flat, flat],
                [flat, [5.0, 0.0]],
                [[5.0, 0.0], flat],
                [flat, flat],
            ],
        };
        let ring = d.outline();
        // Four corners, the curve in 15 more points, and the first again.
        assert_eq!(ring.len(), 4 + 15 + 1);
        let right = ring.iter().map(|p| p[0]).fold(f32::MIN, f32::max);
        assert!((right - 13.75).abs() < 0.01, "{right}");
        assert!(d.edge_distance([13.75, 5.0]) < 0.05);
        assert!((d.edge_distance([5.0, 5.0]) - 5.0).abs() < 1e-4);
        // Its bounds follow the curve: 13.75 wide, its middle right of the corners'.
        let size = d.dimensions_box();
        assert!(
            (size[0] - 13.75).abs() < 0.01 && (size[1] - 10.0).abs() < 1e-4,
            "{size:?}"
        );
        let c = d.center();
        assert!(
            (c[0] - 6.875).abs() < 0.01 && (c[1] - 5.0).abs() < 1e-4,
            "{c:?}"
        );
        // A corner given twice: a side of no length, as far as its point.
        let twice = Placed::Polygon {
            points: vec![[0.0, 0.0], [0.0, 0.0], [10.0, 0.0], [10.0, 10.0]],
            handles: Vec::new(),
        };
        assert!((twice.edge_distance([-3.0, -4.0]) - 5.0).abs() < 1e-4);
        // An ellipse's middle: as far as its nearer side.
        let e = Placed::Ellipse {
            center: [0.0, 0.0],
            size: [10.0, 6.0],
            rotation: 0.0,
        };
        assert_eq!(e.edge_distance([0.0, 0.0]), 3.0);
    }

    #[test]
    fn no_ellipse_follows_a_few_points_or_a_line() {
        assert!(ellipse_of(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]).is_none());
        let line: Vec<P2> = (0..8).map(|i| [i as f32, 0.0]).collect();
        assert!(ellipse_of(&line).is_none());
    }

    fn close(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn a_solid_plate_gives_its_outline_and_holes() {
        let found = detect_gray(&plate(), 4.0).unwrap();
        let o = found.outline.unwrap();
        assert!(close(o.center[0], 300.0, 1.0) && close(o.center[1], 200.0, 1.0));
        match o.fit {
            Fit::Rect { size, radius } => {
                assert!(close(size[0], 500.0, 2.0) && close(size[1], 300.0, 2.0));
                assert_eq!(radius, 0.0);
            }
            f => panic!("{f:?}"),
        }
        assert_eq!(found.holes.len(), 4);
        assert_eq!(found.unrecognized, 0);
        let circles: Vec<_> = (found.holes.iter())
            .filter_map(|h| match h.fit {
                Fit::Ellipse { size } if size[0] == size[1] => Some((h.center, size[0])),
                _ => None,
            })
            .collect();
        assert_eq!(circles.len(), 3);
        assert!(circles.iter().any(|(c, d)| close(c[0], 300.0, 1.0)
            && close(c[1], 150.0, 1.0)
            && close(*d, 60.0, 2.0)));
        assert!(found.holes.iter().any(|h| matches!(h.fit,
            Fit::Rect { size, .. } if close(size[0], 80.0, 2.0) && close(size[1], 40.0, 2.0))));
    }

    #[test]
    fn transparent_parts_are_background() {
        // The plate's holes and margin made transparent, over its own dark color: as
        // flat, it would be one dark sheet.
        let plate = plate();
        let rgba = image::RgbaImage::from_fn(plate.width(), plate.height(), |x, y| {
            let dark = plate.get_pixel(x, y).0[0] == DARK;
            image::Rgba([DARK, DARK, DARK, if dark { 255 } else { 0 }])
        });
        let (flat, pad) = flatten(&image::DynamicImage::ImageRgba8(rgba));
        let found = detect_gray(&flat, 4.0).unwrap();
        assert!(found.outline.is_some());
        assert_eq!(found.holes.len(), 4);

        // Cut out to the plate's edges: what lies around it is transparent too.
        let cut = image::RgbaImage::from_fn(500, 300, |x, y| {
            let dark = plate.get_pixel(x + 50, y + 50).0[0] == DARK;
            image::Rgba([DARK, DARK, DARK, if dark { 255 } else { 0 }])
        });
        let (flat, pad2) = flatten(&image::DynamicImage::ImageRgba8(cut));
        let found = detect_gray(&flat, 4.0).unwrap();
        let o = found.outline.unwrap();
        // The plate's center, in the cut image's pixels once the band is taken off.
        let c = [o.center[0] - pad2 as f32, o.center[1] - pad2 as f32];
        assert!(close(c[0], 250.0, 1.0) && close(c[1], 150.0, 1.0), "{c:?}");
        assert_eq!(found.holes.len(), 4);
        assert_eq!(pad, pad2);

        // Opaque through and through, with an alpha channel: read as it is.
        let opaque =
            image::DynamicImage::ImageLumaA8(image::ImageBuffer::from_fn(600, 400, |x, y| {
                image::LumaA([plate.get_pixel(x, y).0[0], 255])
            }));
        let (flat, pad) = flatten(&opaque);
        assert_eq!((pad, flat.width()), (0, 600));
    }

    #[test]
    fn a_light_plate_on_dark_is_read_the_same() {
        let mut img = plate();
        for p in img.pixels_mut() {
            p.0[0] = 255 - p.0[0];
        }
        let found = detect_gray(&img, 4.0).unwrap();
        assert!(found.outline.is_some());
        assert_eq!(found.holes.len(), 4);
    }

    #[test]
    fn a_line_drawing_gives_shapes_along_its_lines() {
        // Lines 3 px wide: a 500 × 300 rectangle and a circle of 80 px, along their middle.
        let line = |x: f32, y: f32| {
            let outer = in_rect(x, y, [48.5, 48.5, 551.5, 351.5])
                && !in_rect(x, y, [51.5, 51.5, 548.5, 348.5]);
            let circle =
                in_circle(x, y, [200.0, 200.0], 83.0) && !in_circle(x, y, [200.0, 200.0], 77.0);
            outer || circle
        };
        let found = detect_gray(&image(600, 400, line), 4.0).unwrap();
        match found.outline.unwrap().fit {
            Fit::Rect { size, .. } => {
                assert!(
                    close(size[0], 500.0, 3.0) && close(size[1], 300.0, 3.0),
                    "{size:?}"
                );
            }
            f => panic!("{f:?}"),
        }
        assert_eq!(found.holes.len(), 1);
        match found.holes[0].fit {
            Fit::Ellipse { size } => assert!(close(size[0], 80.0, 3.0), "{size:?}"),
            f => panic!("{f:?}"),
        }
    }

    #[test]
    fn text_and_dust_are_left_out() {
        // A ring-shaped "O" too small to be a hole, and a cross no shape fits: traced.
        let img = image(600, 400, |x, y| {
            let o = in_circle(x, y, [100.0, 100.0], 6.0) && !in_circle(x, y, [100.0, 100.0], 3.0);
            let cross = in_rect(x, y, [280.0, 180.0, 320.0, 190.0])
                || in_rect(x, y, [295.0, 160.0, 305.0, 220.0]);
            in_rect(x, y, [50.0, 50.0, 550.0, 350.0]) && !o && !cross
        });
        let found = detect_gray(&img, 4.0).unwrap();
        assert!(found.holes.is_empty());
        assert_eq!(found.unrecognized, 0);
        assert_eq!(found.traced.len(), 1);
        assert_eq!(found.traced[0].points.len(), 12, "{:?}", found.traced[0]);
    }

    #[test]
    fn a_shape_two_fits_suit_alike_offers_both() {
        // A hole between an ellipse and a rounded rectangle (|x/a|^2.3 + |y/b|^2.3 <= 1,
        // 60 × 68 px), a round one and a square-cornered slot.
        let img = image(600, 400, |x, y| {
            let between =
                ((x - 300.0).abs() / 30.0).powf(2.3) + ((y - 200.0).abs() / 34.0).powf(2.3) <= 1.0;
            let clear = in_circle(x, y, [150.0, 200.0], 40.0);
            let slot = in_rect(x, y, [400.0, 180.0, 480.0, 220.0]);
            in_rect(x, y, [50.0, 50.0, 550.0, 350.0]) && !between && !clear && !slot
        });
        let found = detect_gray(&img, 10.0).unwrap();
        assert_eq!(found.holes.len(), 3);
        let at = |x: f32| {
            found
                .holes
                .iter()
                .find(|h| close(h.center[0], x, 2.0))
                .unwrap()
        };
        let both = at(300.0);
        let fits = [Some(both.fit), both.alt];
        assert!(
            fits.iter().any(|f| matches!(f, Some(Fit::Ellipse { .. }))),
            "{both:?}"
        );
        assert!(
            fits.iter().any(|f| matches!(f, Some(Fit::Rect { .. }))),
            "{both:?}"
        );
        // A round circle and a sharp slot leave no doubt.
        assert_eq!(at(150.0).alt, None);
        assert_eq!(at(440.0).alt, None);
        assert!(found.outline.unwrap().alt.is_none());
    }

    #[test]
    fn shapes_are_drawn_along_their_edge() {
        let circle = Placed::Ellipse {
            center: [50.0, 20.0],
            size: [10.0, 10.0],
            rotation: 0.0,
        };
        let ring = circle.outline();
        assert!(ring.len() > 32);
        assert!(
            ring.iter()
                .all(|p| close((p[0] - 50.0).hypot(p[1] - 20.0), 5.0, 1e-3))
        );
        // A rectangle 20 × 10, turned a quarter: 10 wide and 20 high.
        let rect = Placed::Rect {
            center: [0.0, 0.0],
            size: [20.0, 10.0],
            rotation: 90.0,
            radius: 2.0,
        };
        let ring = rect.outline();
        let span = |i: usize| {
            let v = ring.iter().map(|p| p[i]);
            v.clone().fold(f32::MIN, f32::max) - v.fold(f32::MAX, f32::min)
        };
        assert!(close(span(0), 10.0, 1e-3) && close(span(1), 20.0, 1e-3));
        // Square corners: just the four.
        let sharp = Placed::Rect {
            center: [0.0, 0.0],
            size: [4.0, 2.0],
            rotation: 0.0,
            radius: 0.0,
        };
        assert_eq!(sharp.outline().len(), 4);
    }

    #[test]
    fn choices_are_resolved_as_picked() {
        let circle = |x: f32, d: f32| Placed::Ellipse {
            center: [x, 0.0],
            size: [d, d],
            rotation: 0.0,
        };
        let slot = |x: f32| Placed::Rect {
            center: [x, 0.0],
            size: [3.6, 3.8],
            rotation: 0.0,
            radius: 1.8,
        };
        let shapes = Shapes {
            outline: None,
            groups: vec![vec![circle(0.0, 3.7)], vec![circle(5.0, 10.0)]],
            unrecognized: 0,
            ignored: 0,
            choices: vec![
                Choice {
                    outline: false,
                    options: vec![slot(10.0), circle(10.0, 3.7)],
                },
                Choice {
                    outline: false,
                    options: vec![slot(20.0), circle(20.0, 3.7)],
                },
            ],
        };
        // A circle for the first, the closer fit (the slot) for the other.
        let r = shapes.resolve(&[Some(1)], &[]);
        assert!(r.choices.is_empty());
        let sizes: Vec<(usize, u8)> = r.groups.iter().map(|g| (g.len(), kind(&g[0]))).collect();
        assert_eq!(sizes, [(1, 0), (2, 0), (1, 2)]);
        // The first dismissed: left out, the other as picked.
        let r = shapes.resolve(&[None, Some(1)], &[]);
        let sizes: Vec<(usize, u8)> = r.groups.iter().map(|g| (g.len(), kind(&g[0]))).collect();
        assert_eq!(sizes, [(1, 0), (2, 0)]);
        // The outline dismissed: none.
        let outline = Shapes {
            choices: vec![Choice {
                outline: true,
                options: vec![slot(0.0)],
            }],
            ..Default::default()
        };
        assert_eq!(outline.resolve(&[None], &[]).outline, None);
        assert!(outline.resolve(&[Some(0)], &[]).outline.is_some());
    }

    #[test]
    fn a_shape_found_has_its_sizes_set() {
        let mut circle = Placed::Ellipse {
            center: [10.0, 10.0],
            size: [5.0, 5.0],
            rotation: 0.0,
        };
        assert_eq!(circle.dimensions(), vec![(Dim::Diameter, 5.0)]);
        circle.set_dimension(Dim::Diameter, 6.5);
        assert_eq!(circle.dimensions(), vec![(Dim::Diameter, 6.5)]);
        assert_eq!(circle.center(), [10.0, 10.0]);
        // Not 0, nor a width it doesn't have.
        circle.set_dimension(Dim::Diameter, 0.0);
        circle.set_dimension(Dim::Width, 9.0);
        assert_eq!(circle.dimensions(), vec![(Dim::Diameter, 6.5)]);

        let mut rect = Placed::Rect {
            center: [0.0; 2],
            size: [20.0, 10.0],
            rotation: 0.0,
            radius: 4.0,
        };
        rect.set_dimension(Dim::Width, 30.0);
        rect.set_dimension(Dim::Radius, 0.0);
        assert_eq!(
            rect.dimensions(),
            vec![(Dim::Width, 30.0), (Dim::Height, 10.0), (Dim::Radius, 0.0)]
        );
        // The radius at most half the shorter side, also when a side shrinks.
        rect.set_dimension(Dim::Radius, 8.0);
        assert_eq!(rect.dimensions()[2], (Dim::Radius, 5.0));
        rect.set_dimension(Dim::Height, 6.0);
        assert_eq!(rect.dimensions()[2], (Dim::Radius, 3.0));
    }

    #[test]
    fn sizes_found_are_rounded_to_a_tenth() {
        let mut rect = Placed::Rect {
            center: [10.123, 20.456],
            size: [24.13, 12.869],
            rotation: 0.0,
            radius: 6.47,
        };
        round_sizes(&mut rect);
        let Placed::Rect {
            size,
            radius,
            center,
            ..
        } = rect
        else {
            unreachable!()
        };
        assert!(close(size[0], 24.1, 1e-4) && close(size[1], 12.9, 1e-4));
        // At most half the shorter side, 6.45 once that is rounded.
        assert!(close(radius, 6.45, 1e-4), "{radius}");
        // Where it is stays as found.
        assert_eq!(center, [10.123, 20.456]);
        // A group typed keeps what was typed.
        let c = |d: f32| Placed::Ellipse {
            center: [0.0; 2],
            size: [d, d],
            rotation: 0.0,
        };
        let typed = group_typed(vec![(c(28.45), true), (c(28.6), false)]);
        assert_eq!(typed[0][1].size(), [28.45, 28.45]);
    }

    #[test]
    fn a_circle_is_picked_first_over_an_ellipse() {
        let ellipse = Placed::Ellipse {
            center: [0.0; 2],
            size: [7.2, 7.8],
            rotation: 0.0,
        };
        let circle = Placed::Ellipse {
            center: [0.0; 2],
            size: [7.5, 7.5],
            rotation: 0.0,
        };
        let slot = Placed::Rect {
            center: [0.0; 2],
            size: [7.2, 7.8],
            rotation: 0.0,
            radius: 3.6,
        };
        let choice = |options| Choice {
            outline: false,
            options,
        };
        assert_eq!(
            choice(vec![ellipse.clone(), circle.clone()]).default_pick(),
            1
        );
        assert_eq!(
            choice(vec![circle.clone(), ellipse.clone()]).default_pick(),
            0
        );
        // Not a circle against a rounded rectangle: the closer.
        assert_eq!(choice(vec![slot.clone(), circle]).default_pick(), 0);
        assert_eq!(choice(vec![ellipse, slot.clone()]).default_pick(), 0);
        // A rounded rectangle over a polygon.
        let polygon = Placed::Polygon {
            points: vec![[0.0, 0.0], [7.2, 0.0], [0.0, 7.8]],
            handles: Vec::new(),
        };
        assert_eq!(choice(vec![polygon, slot]).default_pick(), 1);
    }

    #[test]
    fn a_region_no_shape_fits_is_traced() {
        // A light panel with a dark triangle hole and an L-shaped one.
        let img = image(400, 300, |x, y| {
            let panel = (20.0..380.0).contains(&x) && (20.0..280.0).contains(&y);
            let triangle = x >= 60.0 && (60.0..=200.0).contains(&y) && (x - 60.0) <= (y - 60.0);
            let l = (220.0..340.0).contains(&x)
                && (60.0..200.0).contains(&y)
                && !((260.0..340.0).contains(&x) && (60.0..160.0).contains(&y));
            !panel || triangle || l
        });
        let found = detect_gray(&img, 4.0).unwrap();
        assert_eq!(found.unrecognized, 0, "{found:?}");
        assert_eq!(found.traced.len(), 2, "{found:?}");
        let mut corners: Vec<usize> = found.traced.iter().map(|t| t.points.len()).collect();
        corners.sort();
        assert_eq!(corners, vec![3, 6], "{found:?}");
        for t in &found.traced {
            assert!(
                matches!(t.rect, Fit::Rect { size, .. } if close(size[0], 120.0, 22.0)
                && close(size[1], 140.0, 2.0)),
                "{t:?}"
            );
        }
    }

    #[test]
    fn a_traced_outline_keeps_its_sides_straight_and_its_corners_round() {
        // A panel with a notch on top, its corners rounded: no rectangle fits it.
        let rounded = |x: f32, y: f32, b: [f32; 4], r: f32| {
            let cx = x.clamp(b[0] + r, b[2] - r);
            let cy = y.clamp(b[1] + r, b[3] - r);
            in_rect(x, y, b) && (x - cx).hypot(y - cy) <= r
        };
        let img = image(800, 600, |x, y| {
            rounded(x, y, [40.0, 40.0, 760.0, 560.0], 12.0)
                && !rounded(x, y, [200.0, 0.0, 600.0, 200.0], 6.0)
        });
        let found = detect_gray(&img, 4.0).unwrap();
        let t = found.outline_traced.expect("a traced outline");
        // Its rounded corners, each two points joined by a curve, and the notch's two
        // sharp ones at the top.
        assert_eq!(t.points.len(), 14, "{t:?}");
        assert_eq!(t.handles.len(), 14, "{t:?}");
        let n = t.points.len();
        for (i, a) in t.points.iter().enumerate() {
            let b = t.points[(i + 1) % n];
            let curved = t.handles[i][1] != [0.0; 2];
            assert_eq!(curved, t.handles[(i + 1) % n][0] != [0.0; 2], "{t:?}");
            if !curved {
                let (dx, dy) = ((b[0] - a[0]).abs(), (b[1] - a[1]).abs());
                assert!(dx.min(dy) <= 0.5, "side {i} not straight: {t:?}");
            }
        }
        // Where each curve meets the sides: as far from the corner as it is rounded.
        let points = [
            [52.0, 40.0],
            [200.0, 40.0],
            [200.0, 194.0],
            [206.0, 200.0],
            [594.0, 200.0],
            [600.0, 194.0],
            [600.0, 40.0],
            [748.0, 40.0],
            [760.0, 52.0],
            [760.0, 548.0],
            [748.0, 560.0],
            [52.0, 560.0],
            [40.0, 548.0],
            [40.0, 52.0],
        ];
        for c in points {
            assert!(
                t.points
                    .iter()
                    .any(|p| close(p[0], c[0], 2.0) && close(p[1], c[1], 2.0)),
                "no point at {c:?}: {t:?}"
            );
        }
    }

    /// The point at `t` of the curve of polygon `t` from its point `i` to the next.
    fn along_curve(t: &Traced, i: usize, s: f32) -> P2 {
        let n = t.points.len();
        let (a, b) = (t.points[i], t.points[(i + 1) % n]);
        let h = |j: usize, k: usize| t.handles.get(j).map_or([0.0; 2], |h| h[k]);
        let (out, into) = (h(i, 1), h((i + 1) % n, 0));
        let c = [
            a,
            [a[0] + out[0], a[1] + out[1]],
            [b[0] + into[0], b[1] + into[1]],
            b,
        ];
        let u = 1.0 - s;
        let w = [u * u * u, 3.0 * u * u * s, 3.0 * u * s * s, s * s * s];
        [0, 1].map(|k| (0..4).map(|j| w[j] * c[j][k]).sum())
    }

    /// Whether polygon `t` has a point within `tol` of `p`, and its index.
    fn point_at(t: &Traced, p: P2, tol: f32) -> Option<usize> {
        t.points
            .iter()
            .position(|q| close(q[0], p[0], tol) && close(q[1], p[1], tol))
    }

    #[test]
    fn a_traced_outline_is_as_close_to_its_edge_as_its_tolerance() {
        // A panel, its top left corner cut off, whose bottom edge waves (at 10 px/mm): 20 px
        // either way, 314 px long.
        let wave = |x: f32| 380.0 + 20.0 * (x / 50.0).sin();
        let img = image(800, 600, |x, y| {
            (40.0..760.0).contains(&x) && y >= 40.0 && x + y >= 300.0 && y < wave(x)
        });
        let traced = |tolerance| {
            let found = detect_gray_with(&img, 10.0, tolerance, &Steps::new(&())).unwrap();
            found.outline_traced.expect("a traced outline")
        };
        let mut counts = Vec::new();
        for (tolerance, px) in [
            (Tolerance::Coarse, 5.0),
            (Tolerance::Fine, 2.0),
            (Tolerance::Finest, 1.0),
            (Tolerance::Ultra, 1.0),
            (Tolerance::Mm(-1.0), 1.0),
        ] {
            let t = traced(tolerance);
            // Along the bottom (a wave, not lines and arcs), the path keeps about within its
            // tolerance of the edge (and its pixels' steps) on the whole, and nowhere
            // strays by much more than twice as much.
            let offs: Vec<f32> = (0..t.points.len())
                .flat_map(|i| (0..8).map(move |k| (i, k as f32 / 8.0)))
                .map(|(i, s)| along_curve(&t, i, s))
                .filter(|p| p[1] > 300.0 && (60.0..740.0).contains(&p[0]))
                .map(|p| (p[1] - wave(p[0])).abs())
                .collect();
            let mean = offs.iter().sum::<f32>() / offs.len() as f32;
            let max = offs.iter().copied().fold(0.0, f32::max);
            assert!(
                mean <= px + 1.0 && max <= 2.0 * px + 3.0,
                "{tolerance:?}: {mean} {max}: {t:?}"
            );
            counts.push(t.points.len());
        }
        // The finer, the more points.
        assert!(counts.windows(2).all(|w| w[0] <= w[1]), "{counts:?}");
        assert!(counts[0] < counts[2], "{counts:?}");
        // Far too large, or no number: still the panel's outline, of lines and arcs.
        for tolerance in [
            Tolerance::Mm(50.0),
            Tolerance::Mm(f32::INFINITY),
            Tolerance::Mm(f32::NAN),
        ] {
            assert!(traced(tolerance).points.len() >= 3);
        }
        // By default, as without a tolerance.
        let auto = detect_gray(&img, 10.0).unwrap().outline_traced.unwrap();
        assert_eq!(traced(Tolerance::Auto).points, auto.points);
        assert_eq!(Tolerance::Fine.mm(), Some(0.2));
        assert_eq!(
            Options::default()
                .with_tolerance(Tolerance::Mm(0.3))
                .tolerance,
            Tolerance::Mm(0.3)
        );
    }

    #[test]
    fn a_window_traced_is_its_straight_sides_and_one_circle() {
        // A hole joining a 300 × 500 px rectangle and a circle of 220 px on its center:
        // the circle's arcs meet the long sides at 400 ± 161.
        let (c, r) = ([400.0, 400.0], 220.0);
        let img = image(800, 800, |x, y| {
            let hole = in_rect(x, y, [250.0, 150.0, 550.0, 650.0]) || in_circle(x, y, c, 2.0 * r);
            in_rect(x, y, [40.0, 40.0, 760.0, 760.0]) && !hole
        });
        let found = detect_gray(&img, 4.0).unwrap();
        assert_eq!(found.traced.len(), 1, "{found:?}");
        let t = &found.traced[0];
        let dy = (r * r - 150.0f32 * 150.0).sqrt();
        // The rectangle's corners: sharp, no handles.
        for p in [
            [250.0, 150.0],
            [550.0, 150.0],
            [550.0, 650.0],
            [250.0, 650.0],
        ] {
            let i = point_at(t, p, 1.0).unwrap_or_else(|| panic!("no corner at {p:?}: {t:?}"));
            assert!(
                t.handles.is_empty() || t.handles[i] == [[0.0; 2]; 2],
                "{t:?}"
            );
        }
        // Where the sides meet the arcs: sharp too, a side's handle none and the arc's
        // along the circle.
        for p in [
            [550.0, 400.0 - dy],
            [550.0, 400.0 + dy],
            [250.0, 400.0 + dy],
            [250.0, 400.0 - dy],
        ] {
            let i = point_at(t, p, 1.0).unwrap_or_else(|| panic!("no join at {p:?}: {t:?}"));
            let [into, out] = t.handles[i];
            assert!((into == [0.0; 2]) != (out == [0.0; 2]), "{t:?}");
        }
        // Ten points: four corners, four joins, and each arc's middle (two quarters).
        assert_eq!(t.points.len(), 10, "{t:?}");
        // Every curve is of the one circle, both arcs on the same center.
        let n = t.points.len();
        for i in 0..n {
            if t.handles[i][1] == [0.0; 2] {
                continue;
            }
            for s in [0.0, 0.25, 0.5, 0.75] {
                let p = along_curve(t, i, s);
                let d = (p[0] - c[0]).hypot(p[1] - c[1]);
                assert!(close(d, r, 0.75), "{p:?} at {d} from the center: {t:?}");
            }
        }
    }

    #[test]
    fn a_circle_cut_by_a_chord_is_one_arc_with_sharp_corners() {
        // A plate: a circle of 330 px cut flat 200 px above its center.
        let (c, r) = ([400.0, 430.0], 330.0);
        let img = image(800, 800, |x, y| in_circle(x, y, c, 2.0 * r) && y >= 230.0);
        let found = detect_gray(&img, 4.0).unwrap();
        let t = found.outline_traced.expect("a traced outline");
        let dx = (r * r - 200.0f32 * 200.0).sqrt();
        let corners = [[400.0 - dx, 230.0], [400.0 + dx, 230.0]];
        for p in corners {
            let i = point_at(&t, p, 1.0).unwrap_or_else(|| panic!("no corner at {p:?}: {t:?}"));
            // The flat side's handle none: no rounding.
            assert!(t.handles[i].contains(&[0.0; 2]), "{t:?}");
        }
        // The arc turns by 255°: three Bezier curves, all on the circle.
        assert_eq!(t.points.len(), 4, "{t:?}");
        for i in 0..t.points.len() {
            if t.handles[i][1] == [0.0; 2] {
                continue;
            }
            for s in [0.0, 0.25, 0.5, 0.75] {
                let p = along_curve(&t, i, s);
                let d = (p[0] - c[0]).hypot(p[1] - c[1]);
                assert!(close(d, r, 0.75), "{p:?} at {d} from the center: {t:?}");
            }
        }
    }

    #[test]
    fn lines_and_arcs_are_fitted_and_meet() {
        // Points of a circle, then of a line.
        let arc: Vec<P2> = (0..40)
            .map(|i| {
                let a = i as f32 * 0.05;
                [10.0 + 50.0 * a.cos(), 20.0 + 50.0 * a.sin()]
            })
            .collect();
        let (center, radius) = fit_circle(&arc).unwrap();
        assert!(
            close(center[0], 10.0, 1e-2)
                && close(center[1], 20.0, 1e-2)
                && close(radius, 50.0, 1e-2)
        );
        let line: Vec<P2> = (0..20).map(|i| [i as f32, 5.0]).collect();
        assert!(fit_circle(&line).is_none());
        assert!(fit_circle(&line[..2]).is_none());
        assert!(fit_piece(&line[..4], 1.0).is_none());
        let Some((Curve::Arc { way, .. }, _)) = fit_piece(&arc, 1.0) else {
            panic!("not an arc");
        };
        assert_eq!(way, 1.0);
        let back: Vec<P2> = arc.iter().rev().copied().collect();
        assert!(matches!(fit_piece(&back, 1.0), Some((Curve::Arc { way, .. }, _)) if way == -1.0));
        assert!(
            matches!(fit_piece(&line, 1.0), Some((Curve::Line { dir, .. }, _)) if dir == [1.0, 0.0])
        );
        // A line and a circle crossing, touching, and missing each other.
        let flat = Curve::Line {
            at: [0.0, 0.0],
            dir: [1.0, 0.0],
        };
        let round = |y: f32, r: f32| Curve::Arc {
            center: [0.0, y],
            radius: r,
            way: 1.0,
        };
        let p = joint(&flat, &round(3.0, 5.0), [5.0, 0.0]);
        assert!(close(p[0], 4.0, 1e-4) && close(p[1], 0.0, 1e-4), "{p:?}");
        let p = joint(&flat, &round(5.0, 4.9), [1.0, 0.0]);
        assert!(close(p[0], 0.0, 1e-3) && close(p[1], 0.05, 1e-3), "{p:?}");
        let p = joint(&round(5.0, 5.0), &flat, [0.0, 0.0]);
        assert!(close(p[0], 0.0, 1e-3) && close(p[1], 0.0, 1e-3), "{p:?}");
        // Two circles crossing; apart; one line along another.
        let p = joint(&round(0.0, 5.0), &round(8.0, 5.0), [3.0, 4.0]);
        assert!(close(p[0], 3.0, 1e-3) && close(p[1], 4.0, 1e-3), "{p:?}");
        let p = joint(&round(0.0, 2.0), &round(8.0, 2.0), [0.0, 4.0]);
        assert!(close(p[0], 0.0, 1e-3) && close(p[1], 4.0, 1e-3), "{p:?}");
        let along = Curve::Line {
            at: [0.0, 1.0],
            dir: [1.0, 0.0],
        };
        let p = joint(&flat, &along, [2.0, 3.0]);
        assert!(close(p[0], 2.0, 1e-4) && close(p[1], 0.5, 1e-4), "{p:?}");
        // A whole quarter of a circle, drawn as one Bezier curve; a line as itself.
        let ends = [[10.0, 0.0], [0.0, 10.0]];
        let quarter = arc_segments(&round(0.0, 10.0), [10.0, 0.0], [0.0, 10.0], ends);
        assert_eq!(quarter.len(), 1);
        let line = arc_segments(&flat, [1.0, 0.0], [2.0, 0.0], ends);
        assert_eq!(line, vec![([1.0, 0.0], None)]);
        // Ends crossed (the end a little before the start): straight, not round the circle.
        let crossed = arc_segments(&round(0.0, 10.0), [0.0, 10.0], [0.1, 9.99], ends);
        assert_eq!(crossed, vec![([0.0, 10.0], None)]);
    }

    #[test]
    fn a_polygon_close_to_a_rounded_rectangle_is_one() {
        let rect = Placed::Rect {
            center: [40.0, 30.0],
            size: [30.0, 12.0],
            rotation: 20.0,
            radius: 3.0,
        };
        // Its outline as a polygon, corners cut in a few pieces.
        let found = rounded_rect_of(&rect.outline()).expect("a rounded rectangle");
        let Placed::Rect {
            center,
            size,
            rotation,
            radius,
        } = found
        else {
            panic!("{found:?}");
        };
        assert!(
            close(center[0], 40.0, 0.1) && close(center[1], 30.0, 0.1),
            "{found:?}"
        );
        assert!(
            close(size[0], 30.0, 0.15) && close(size[1], 12.0, 0.15),
            "{found:?}"
        );
        assert!(close(rotation, 20.0, 0.5), "{found:?}");
        assert!(close(radius, 3.0, 0.3), "{found:?}");
        // A plain rectangle, a quarter turn off.
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 20.0], [0.0, 20.0]];
        assert!(matches!(rounded_rect_of(&square),
            Some(Placed::Rect { size, radius, rotation, .. })
                if size == [10.0, 20.0] && radius == 0.0 && rotation == 0.0));
        // Not an L, a triangle or a circle.
        let l = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 5.0],
            [5.0, 5.0],
            [5.0, 10.0],
            [0.0, 10.0],
        ];
        assert_eq!(rounded_rect_of(&l), None);
        assert_eq!(
            rounded_rect_of(&[[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]]),
            None
        );
        let circle = Placed::Ellipse {
            center: [0.0; 2],
            size: [10.0, 10.0],
            rotation: 0.0,
        };
        // A circle is a square with fully rounded corners.
        assert!(
            matches!(rounded_rect_of(&circle.outline()), Some(Placed::Rect { radius, .. }) if radius >= 4.8),
            "{:?}",
            rounded_rect_of(&circle.outline())
        );
    }

    #[test]
    fn a_traced_polygon_keeps_its_corners() {
        let ring = boundary([0, 0, 3, 2], |x, y| !(x >= 2 && y == 0));
        // An L: six corners, clockwise from the top left.
        assert_eq!(ring, vec![[0, 0], [2, 0], [2, 1], [4, 1], [4, 3], [0, 3]]);
        let line: Vec<P2> = (0..=10).map(|i| [i as f32, (i % 2) as f32 * 0.5]).collect();
        assert_eq!(simplify(&line, 1.0), vec![[0.0, 0.0], [10.0, 0.0]]);
    }

    #[test]
    fn a_choice_moves_in_every_fit() {
        let mut choice = Choice {
            outline: false,
            options: vec![
                Placed::Rect {
                    center: [10.0, 5.0],
                    size: [3.6, 3.8],
                    rotation: 0.0,
                    radius: 1.8,
                },
                Placed::Ellipse {
                    center: [10.0, 5.0],
                    size: [3.7, 3.7],
                    rotation: 0.0,
                },
            ],
        };
        choice.translate([0.1, -10.0]);
        for p in &choice.options {
            assert_eq!(p.center(), [10.1, -5.0]);
        }
    }

    #[test]
    fn corner_radii_are_measured_at_the_corners() {
        // A 200 × 100 px rectangle with corners rounded by 15 px.
        let rounded = |x: f32, y: f32| {
            let (dx, dy) = ((x - 300.0).abs() - 85.0, (y - 200.0).abs() - 35.0);
            in_rect(x, y, [200.0, 150.0, 400.0, 250.0])
                && (dx <= 0.0 || dy <= 0.0 || dx * dx + dy * dy <= 15.0 * 15.0)
        };
        let img = image(600, 400, |x, y| {
            in_rect(x, y, [50.0, 50.0, 550.0, 350.0]) && !rounded(x, y)
        });
        let found = detect_gray(&img, 10.0).unwrap();
        match found.holes[0].fit {
            Fit::Rect { radius, .. } => assert!(close(radius, 15.0, 1.5), "{radius}"),
            f => panic!("{f:?}"),
        }
        // A square-cornered one turned half a degree: its box is larger than it, which
        // isn't rounding (the area it lacks would make it 20 px). Its corners, off the box's,
        // still read as slightly rounded: under 0.5 mm.
        let (sin, cos) = 0.5f32.to_radians().sin_cos();
        let tilted = |x: f32, y: f32| {
            let (dx, dy) = (x - 300.0, y - 200.0);
            let (u, v) = (dx * cos + dy * sin, -dx * sin + dy * cos);
            u.abs() <= 100.0 && v.abs() <= 50.0
        };
        let img = image(600, 400, |x, y| {
            in_rect(x, y, [50.0, 50.0, 550.0, 350.0]) && !tilted(x, y)
        });
        let found = detect_gray(&img, 10.0).unwrap();
        match found.holes[0].fit {
            Fit::Rect { radius, .. } => assert!(radius < 5.0, "{radius}"),
            f => panic!("{f:?}"),
        }
    }

    #[test]
    fn unfit_images_are_refused_before_detecting() {
        assert_eq!(
            detect_gray(&image(100, 100, |_, _| false), 4.0),
            Err(Problem::TooSmall)
        );
        assert_eq!(
            detect_gray(&plate(), 1.0),
            Err(Problem::LowResolution { px_per_mm: 1.0 })
        );
        // A soft gradient: no two tones.
        let gradient = GrayImage::from_fn(400, 300, |x, _| image::Luma([(x * 255 / 400) as u8]));
        assert_eq!(detect_gray(&gradient, 4.0), Err(Problem::LowContrast));
        // The plate runs off the image on the left and right.
        let cropped = image(600, 400, |x, y| in_rect(x, y, [0.0, 50.0, 600.0, 350.0]));
        assert_eq!(detect_gray(&cropped, 4.0), Err(Problem::Cropped));
        // Only a speck.
        let speck = image(600, 400, |x, y| in_circle(x, y, [300.0, 200.0], 10.0));
        assert_eq!(detect_gray(&speck, 4.0), Err(Problem::NoPanel));
    }

    /// A panel printed with artwork: tones from dark to near white across it, on white
    /// paper, with two round holes, a white speck against one of them and white specks
    /// elsewhere, a highlight white in its middle and fading into the artwork, and a white
    /// spot fused to the second hole along a wide stretch. No threshold splits it, but the
    /// paper is flat: it is read, the highlight no hole and the second hole a circle.
    #[test]
    fn a_panel_with_artwork_on_plain_paper_is_read() {
        let holes = [(150.0, 150.0, 40.0), (330.0, 150.0, 30.0)];
        let img = GrayImage::from_fn(500, 300, |x, y| {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            let on_panel = (50.0..450.0).contains(&x) && (50.0..250.0).contains(&y);
            let in_hole = holes.iter().any(|&(cx, cy, r)| (x - cx).hypot(y - cy) < r);
            // A speck 3 px across against the first hole's right edge, one apart.
            let speck = (x - 191.5).abs() < 1.5 && (y - 150.0).abs() < 1.5;
            let apart = (x - 400.0).abs() < 1.5 && (y - 100.0).abs() < 1.5;
            let fused = (x - 330.0).hypot(y - 186.0) < 10.0;
            if !on_panel || in_hole || speck || apart || fused {
                return image::Luma([255]);
            }
            // Dark at the left, near white (but not the paper's white) at the right.
            let art = 20.0 + 220.0 * (x - 50.0) / 400.0;
            // The highlight: white within 12 px of its middle, then fading over 15.
            let d = (x - 250.0).hypot(y - 90.0);
            let light = 255.0 - ((d - 12.0) / 15.0).clamp(0.0, 1.0) * (255.0 - art);
            image::Luma([art.max(light) as u8])
        });
        assert!(otsu(img.as_raw()).1 < MIN_SEPARABILITY);
        let found = detect_gray(&img, 4.0).unwrap();
        let o = found.outline.expect("the panel's outline");
        assert!(close(o.center[0], 250.0, 1.0) && close(o.center[1], 150.0, 1.0));
        assert_eq!(found.holes.len(), 2, "{:?}", found.holes);
        assert!(found.traced.is_empty());
        for (h, &(cx, cy, r)) in found.holes.iter().zip(&holes) {
            assert!(close(h.center[0], cx, 1.0) && close(h.center[1], cy, 1.0));
            match h.fit {
                Fit::Ellipse { size } => assert!(close(size[0], 2.0 * r, 2.0)),
                other => panic!("a circle, not {other:?}"),
            }
        }
        // The same panel, light on black paper (its tones turned over): read the same.
        let mut dark = img.clone();
        image::imageops::invert(&mut dark);
        let found = detect_gray(&dark, 4.0).unwrap();
        assert_eq!(found.holes.len(), 2, "{:?}", found.holes);
        for (h, &(cx, cy, _)) in found.holes.iter().zip(&holes) {
            assert!(close(h.center[0], cx, 1.0) && close(h.center[1], cy, 1.0));
        }
    }

    /// A round hole edged by a light line, in a panel printed with artwork on plain paper:
    /// a hole, though its edge is fainter than [EDGE_CONTRAST].
    #[test]
    fn a_round_hole_with_a_light_edge_on_plain_paper_is_found() {
        let img = GrayImage::from_fn(500, 300, |x, y| {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            let on_panel = (50.0..450.0).contains(&x) && (50.0..250.0).contains(&y);
            let d = (x - 200.0).hypot(y - 150.0);
            if !on_panel || d < 40.0 {
                return image::Luma([255]);
            }
            if d < 46.0 {
                return image::Luma([228]);
            }
            image::Luma([(20.0 + 200.0 * (x - 50.0) / 400.0) as u8])
        });
        assert!(otsu(img.as_raw()).1 < MIN_SEPARABILITY);
        let found = detect_gray(&img, 4.0).unwrap();
        assert_eq!(found.holes.len(), 1, "{:?}", found.holes);
        let h = &found.holes[0];
        assert!(close(h.center[0], 200.0, 1.0) && close(h.center[1], 150.0, 1.0));
        assert!(
            matches!(h.fit, Fit::Ellipse { size } if close(size[0], 80.0, 2.0)),
            "{h:?}"
        );
    }

    /// A near-round ellipse hole (106 × 100 px) in a panel printed with artwork, on plain
    /// paper: whatever comes first, the ellipse is among its choices.
    #[test]
    fn a_near_round_hole_on_plain_paper_keeps_its_ellipse() {
        let img = GrayImage::from_fn(500, 300, |x, y| {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            let on_panel = (50.0..450.0).contains(&x) && (50.0..250.0).contains(&y);
            let in_hole = ((x - 200.0) / 53.0).powi(2) + ((y - 150.0) / 50.0).powi(2) < 1.0;
            if !on_panel || in_hole {
                return image::Luma([255]);
            }
            image::Luma([(20.0 + 200.0 * (x - 50.0) / 400.0) as u8])
        });
        assert!(otsu(img.as_raw()).1 < MIN_SEPARABILITY);
        let found = detect_gray(&img, 4.0).unwrap();
        assert_eq!(found.holes.len(), 1, "{:?}", found.holes);
        let h = &found.holes[0];
        let ellipse = [Some(h.fit), h.alt].into_iter().flatten().any(|f| {
            matches!(f, Fit::Ellipse { size } if close(size[0], 106.0, 2.0) && close(size[1], 100.0, 2.0))
        });
        assert!(ellipse, "{h:?}");
    }

    #[test]
    fn an_image_of_one_flat_tone_or_unevenly_lit_paper_has_no_clear_tones() {
        let flat = GrayImage::from_pixel(300, 300, image::Luma([255]));
        assert_eq!(foreground(&flat), Err(Problem::LowContrast));
        // The paper darker at the left than at the right: not one flat tone.
        let uneven = GrayImage::from_fn(300, 300, |x, y| {
            let on = (100..200).contains(&x) && (100..200).contains(&y);
            image::Luma([if on { 40 } else { 120 + (x / 3) as u8 }])
        });
        assert!(otsu(uneven.as_raw()).1 < MIN_SEPARABILITY);
        assert_eq!(foreground(&uneven), Err(Problem::LowContrast));
    }

    #[test]
    fn opening_a_mask_drops_what_is_narrower_than_its_square() {
        let (w, h) = (20, 10);
        // A 3 px wide bar, and a 7 × 7 square.
        let mask: Vec<bool> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                (2..5).contains(&x) || ((10..17).contains(&x) && (1..8).contains(&y))
            })
            .collect();
        let open = opened(&mask, w, h, 2);
        assert!((0..h).all(|y| !open[y * w + 3]), "the bar goes");
        assert_eq!(
            open.iter().filter(|&&b| b).count(),
            49,
            "the square stays whole"
        );
    }

    /// Prints what is found on the image at `DETECT_IMAGE`, at `DETECT_PX_PER_MM` (8 by
    /// default), and how well its tones split: to try images while tuning.
    #[test]
    #[ignore]
    fn detect_preview() {
        let Ok(path) = std::env::var("DETECT_IMAGE") else {
            return;
        };
        let ppm: f32 = std::env::var("DETECT_PX_PER_MM")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(8.0);
        let img = image::open(&path).unwrap().to_luma8();
        println!("separability {:.3}", otsu(img.as_raw()).1);
        match detect_gray(&img, ppm) {
            Ok(d) => {
                let mm = |f: &Found| {
                    let s = match f.fit {
                        Fit::Ellipse { size } | Fit::Rect { size, .. } => size,
                    };
                    let kind = match f.fit {
                        Fit::Ellipse { .. } => "ellipse".to_owned(),
                        Fit::Rect { radius, .. } => format!("rect r={:.2}", radius / ppm),
                    };
                    format!(
                        "{kind} at ({:.2}, {:.2}) {:.2} x {:.2} mm",
                        f.center[0] / ppm,
                        f.center[1] / ppm,
                        s[0] / ppm,
                        s[1] / ppm
                    )
                };
                println!("outline: {:?}", d.outline.as_ref().map(mm));
                for h in &d.holes {
                    println!("hole: {}", mm(h));
                }
                println!("unrecognized: {}", d.unrecognized);
            }
            Err(p) => println!("{p:?}"),
        }
    }

    #[test]
    fn every_problem_says_what_to_do() {
        let problems = [
            Problem::NotImage,
            Problem::TooSmall,
            Problem::LowResolution { px_per_mm: 1.25 },
            Problem::LowContrast,
            Problem::Cropped,
            Problem::NoPanel,
            Problem::Unreadable,
        ];
        for p in problems {
            let text = p.to_string();
            assert!(text.len() > 20 && !text.contains('{'), "{p:?}: {text}");
        }
        assert!(
            Problem::LowResolution { px_per_mm: 1.25 }
                .to_string()
                .contains("1.2")
        );
        assert!(Problem::TooSmall.to_string().contains("200"));
    }

    #[test]
    fn ellipses_and_rounded_rectangles_are_told_from_circles() {
        let img = image(600, 400, |x, y| {
            let slot = |x: f32, y: f32| {
                // 120 × 60 px with corners of 15 px.
                let (dx, dy) = ((x - 200.0).abs() - 45.0, (y - 200.0).abs() - 15.0);
                dx <= 0.0 || dy <= 0.0 || dx * dx + dy * dy <= 225.0
            };
            let ellipse = ((x - 420.0) / 50.0).powi(2) + ((y - 200.0) / 25.0).powi(2) <= 1.0;
            in_rect(x, y, [50.0, 50.0, 550.0, 350.0])
                && !(in_rect(x, y, [140.0, 170.0, 260.0, 230.0]) && slot(x, y))
                && !ellipse
        });
        let found = detect_gray(&img, 4.0).unwrap();
        assert_eq!(found.holes.len(), 2, "{found:?}");
        assert!(found.holes.iter().any(|h| matches!(h.fit,
            Fit::Rect { size, radius } if close(size[0], 120.0, 2.0) && close(radius, 15.0, 3.0))));
        assert!(found.holes.iter().any(|h| matches!(h.fit,
            Fit::Ellipse { size } if close(size[0], 100.0, 2.0) && close(size[1], 50.0, 2.0))));
        // An ellipse groups apart from circles, and keeps its size on the page.
        let e = Placed::Ellipse {
            center: [0.0; 2],
            size: [10.0, 5.0],
            rotation: 0.0,
        };
        assert!(!e.is_circle());
        assert_eq!(group(vec![e.clone(), e]).len(), 1);
    }

    #[test]
    fn holes_read_from_a_drawing_keep_their_exact_sizes() {
        let circle = |x: f32, d: f32| Placed::Ellipse {
            center: [x, 0.0],
            size: [d, d],
            rotation: 0.0,
        };
        // Ø22 and Ø23 are alike for sizes measured on an image, not for exact ones.
        let groups = group_exact(vec![
            circle(0.0, 22.0),
            circle(30.0, 23.0),
            circle(60.0, 7.056),
        ]);
        let sizes: Vec<Vec<f32>> = (groups.iter())
            .map(|g| g.iter().map(|p| p.size()[0]).collect())
            .collect();
        assert_eq!(sizes, vec![vec![23.0], vec![22.0], vec![7.056]]);
        // The same size, within a hundredth: one group, each its own size.
        let groups = group_exact(vec![circle(0.0, 10.0), circle(30.0, 10.005)]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0][1].size()[0], 10.0);
        assert_eq!(group(vec![circle(0.0, 22.0), circle(30.0, 23.0)]).len(), 1);
    }

    #[test]
    fn polygons_read_from_a_drawing_are_grouped_when_they_are_the_same_shape() {
        let poly = |corners: &[[f32; 2]], at: [f32; 2], start: usize| {
            let mut points: Vec<P2> = (corners.iter())
                .map(|p| [p[0] + at[0], p[1] + at[1]])
                .collect();
            points.rotate_left(start);
            Placed::Polygon {
                points,
                handles: Vec::new(),
            }
        };
        let l = [
            [0.0, 0.0],
            [20.0, 0.0],
            [20.0, 10.0],
            [10.0, 10.0],
            [10.0, 20.0],
            [0.0, 20.0],
        ];
        // The same bounds, another shape.
        let thin = [
            [0.0, 0.0],
            [20.0, 0.0],
            [20.0, 5.0],
            [5.0, 5.0],
            [5.0, 20.0],
            [0.0, 20.0],
        ];
        // Mirrored: its corner on the other side.
        let mirrored = l.map(|[x, y]| [20.0 - x, y]);
        let groups = group_exact(vec![
            poly(&l, [0.0, 0.0], 0),
            poly(&thin, [30.0, 0.0], 0),
            // Moved, and drawn from another corner.
            poly(&l, [60.0, 40.0], 3),
            poly(&mirrored, [90.0, 0.0], 0),
            poly(&l, [120.0, 0.0], 0),
        ]);
        let counts: Vec<usize> = groups.iter().map(Vec::len).collect();
        assert_eq!(counts.iter().sum::<usize>(), 5);
        assert_eq!(counts.iter().filter(|&&n| n == 3).count(), 1, "{counts:?}");
        assert_eq!(groups.len(), 3, "{counts:?}");
        // Curved sides: the same only with the same handles.
        let curved = |at: f32, h: f32| Placed::Polygon {
            points: vec![[at, 0.0], [at + 10.0, 0.0], [at + 10.0, 10.0]],
            handles: vec![[[0.0, 0.0], [h, 0.0]], [[0.0; 2]; 2], [[0.0; 2]; 2]],
        };
        assert_eq!(
            group_exact(vec![curved(0.0, 2.0), curved(20.0, 2.0)]).len(),
            1
        );
        assert_eq!(
            group_exact(vec![curved(0.0, 2.0), curved(20.0, 3.0)]).len(),
            2
        );
        // Drawn the other way round: its corners in the reverse order, each one's
        // handles swapped.
        let reversed = |at: f32, h: f32| Placed::Polygon {
            points: vec![[at + 10.0, 10.0], [at + 10.0, 0.0], [at, 0.0]],
            handles: vec![[[0.0; 2]; 2], [[0.0; 2]; 2], [[h, 0.0], [0.0, 0.0]]],
        };
        assert_eq!(
            group_exact(vec![curved(0.0, 2.0), reversed(20.0, 2.0)]).len(),
            1
        );
        assert_eq!(
            group_exact(vec![curved(0.0, 2.0), reversed(20.0, 3.0)]).len(),
            2
        );
    }

    #[test]
    fn a_slot_drawn_from_its_short_side_is_the_same_hole() {
        let slot = |x: f32, size: [f32; 2], rotation: f32| Placed::Rect {
            center: [x, 0.0],
            size,
            rotation,
            radius: 0.0,
        };
        // 40 × 20 mm turned 60°, read as 20 × 40 turned -30°.
        let groups = group_exact(vec![
            slot(0.0, [40.0, 20.0], 0.0),
            slot(50.0, [20.0, 40.0], -30.0),
        ]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0][1].size(), [20.0, 40.0]);
    }

    #[test]
    fn holes_are_grouped_by_kind_and_size() {
        let c = |d: f32| Placed::Ellipse {
            center: [0.0; 2],
            size: [d, d],
            rotation: 0.0,
        };
        let r = Placed::Rect {
            center: [0.0; 2],
            size: [24.0, 13.0],
            rotation: 0.0,
            radius: 0.0,
        };
        // A size typed: its group takes it, not the average.
        let typed = group_typed(vec![(c(28.7), false), (c(28.4), true), (c(28.9), false)]);
        assert_eq!(typed.len(), 1);
        assert!(typed[0].iter().all(|p| p.size() == [28.4, 28.4]));
        let groups = group(vec![c(28.7), c(3.7), c(28.9), r, c(7.9), c(3.9), c(28.6)]);
        let sizes: Vec<(usize, f32)> = groups.iter().map(|g| (g.len(), g[0].size()[0])).collect();
        assert_eq!(sizes.len(), 4);
        assert_eq!(sizes[0].0, 3);
        // 28.733, rounded as the sizes found are.
        assert!(close(sizes[0].1, 28.7, 1e-4));
        assert!(groups[0].iter().all(|p| p.size() == groups[0][0].size()));
        assert_eq!(sizes[1], (1, 24.0));
        assert_eq!(sizes[2].0, 1);
        assert_eq!(sizes[3].0, 2);
    }
}
