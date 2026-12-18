# shape-detect: the shape detection of Artwork Creator as a library

## Why

Artwork Creator's template editor finds a panel's outline and holes on a reference image
(**Detect shapes**, `artwork-creator-app/src/template/detect.rs`). Another project, a new app
of its own repository, needs the same thing: an image in, vector files (SVG, DXF) out, with
the shapes that can be read more than one way listed so that the user can choose. The
detection moves to its own repository, `bzhmaddog/shapes-detect`, a Rust crate that both apps
depend on, so that one detection is improved and measured in one place.

## Goals

- **An extraction, not a rewrite.** The existing code (`detect.rs`, `evaluation.rs`,
  their tests) moves as it is. It changes only where it touches the app: `Layer`,
  `Progress`, `tr!`, `P2`, and the visibility of items the app uses. The algorithm, its
  constants and its tests stay line for line. The SVG and DXF writers are the only new
  code.
- A Rust crate `shape-detect` with no GUI and no translations: image bytes and a scale in,
  the shapes found (or why none can be) out, in mm.
- The shapes read two ways reported as choices (the options and a default pick), and the
  shapes with the user's picks made (the existing `Shapes::resolve`).
- SVG and DXF of the shapes, in mm, with true circles, ellipses and rounded corners.
- Artwork Creator using the crate, behaving exactly as it does today.
- The test sheets and `make evaluate-detection` moved with the detection, so the crate's
  own CI holds it to the recorded results.

## Non-goals

- The new app (its window, how the user picks): designed later, on what the crate returns.
- Every combination of picks as whole readings: with 5 uncertain shapes that is 32. Choices
  stay per shape.
- Alternatives written into the SVG or DXF: files hold one reading.
- Bindings for other languages, a command-line tool, publishing on crates.io.
- Changing how detection works or what it finds, or reorganizing, renaming or tidying
  the moved code.

## Anti-goals

- Artwork Creator detecting differently after the move: any change in the results on the
  test sheets (`baseline.json`) means the move is wrong.
- The crate knowing about Artwork Creator: no `Layer`, no document types, no `tr!`.

## Constraints

- Rust, edition 2024, as the app. Dependencies: `image` (PNG and JPEG only, as the app's
  detection reads), `dxf` (0.6, the version the app already uses) for the DXF writer;
  `serde`/`serde_json` only as dev-dependencies for the evaluation.
- License: MIT (the user's decision), for the moved code and the test sheets. `Cargo.toml`
  says `license = "MIT"`; the repository's `LICENSE` stays as the user created it.
- The repository is public: Artwork Creator's builds and CI fetch it by git tag.
- Releases are tags `vX.Y.Z` matching `Cargo.toml`'s version. Artwork Creator depends on
  `shape-detect = { git = "https://github.com/bzhmaddog/shapes-detect", tag = "vX.Y.Z" }`.
- U.S. English in code, comments and docs. No commits, pushes or tags without the user
  asking (the workspace's rule).
- The repository is cloned in the workspace folder for now
  (`artwork-creator-workspace/shape-detect/`), to be moved out by the user later: nothing
  in it may refer to the workspace or to the app's paths.

## Approaches

Where the library lives:

- **A crate in the app's repository** (next to `plugin-sdk`), released by tags of that
  repository. One pull request for a detection fix and the app change using it; but the
  other project would depend on the app's repository.
- **A repository of the library and the new app together.** Considered, dropped: the user
  wants the new app separate.
- **A repository of its own** (chosen by the user): a clean home for a library two apps
  use. A detection fix for Artwork Creator goes through a release of the crate; a local
  override covers working on both at once.

## Design

### The crate's API

What moves as is, made public where the app or the new app uses it: `Placed`, `Shapes`,
`Choice` (with `default_pick`, `translate`), `Dim`, `Placed`'s methods
(`center`, `dimensions`, `set_dimension`, `dimensions_box`, `outline`,
`edge_distance`, `is_circle`, `is_polygon`, `translate`), `Shapes::resolve`,
`group`, `group_exact`, `group_typed`, `rounded_rect_of`, `ellipse_of`,
`MIN_HOLE_MM`, `MAX_DETECT_SIDE`, `IMAGE_EXTENSIONS`. The app's DXF/SVG import
(`template/import.rs`) uses the grouping and fitting functions on imported paths, so they
stay public. `P2` is the crate's own `type P2 = [f32; 2]`, the same as the app's.

New, replacing what took a `Layer`:

```rust
/// Where the image lies: how its pixels map to the place the shapes are wanted in.
pub struct Placement {
    /// The size, in pixels, its pixels are counted in: `None` for the file's own. (The
    /// app's layer may show a file at another pixel size than its own: `layer.size_px`.)
    pub size_px: Option<[u32; 2]>,
    /// Size of one of those pixels, in mm, positive (two values: it may be stretched).
    pub mm_per_px: [f32; 2],
    /// Those pixels (x right, y down, from the top-left corner) to the destination, in mm.
    pub to_page: Affine,
    /// Clockwise rotation of the image on the page, in degrees: the shapes' rotation.
    pub rotation_deg: f32,
}
impl Placement {
    /// The image's own frame: origin at its top-left corner, in mm, unrotated.
    pub fn image(mm_per_px: [f32; 2]) -> Self;
    /// The same at a resolution in dots per inch.
    pub fn dpi(dpi: f32) -> Self;
}

pub fn detect(image: &[u8], at: &Placement) -> Result<Shapes, Problem>;
pub fn detect_with(image: &[u8], at: &Placement, progress: &dyn Progress)
    -> Result<Shapes, Problem>;
pub fn panel_center(image: &[u8], at: &Placement) -> Result<P2, Problem>;
pub fn reads_as_image(file_name: &str) -> bool; // by extension, IMAGE_EXTENSIONS
```

`image` is the encoded file (PNG or JPEG). `Affine` is a small 2×3 affine type of the
crate (`a b c d e f`, as the app's `document::Affine`, with `apply`). The body of
today's `detect_layer_with` becomes `detect_with`, with `layer.size_px`, the layer's
scale, `layer.affine()` and its rotation replaced by the placement; `panel_center`
likewise. With `size_px` the crate computes the same ratio `k` as today, so the app passes
`layer.size_px`, the layer's scale (absolute), `layer.affine()` and its rotation as they are.

Progress and canceling:

```rust
pub enum Step { Reading, Regions, Fitting }
pub trait Progress {
    fn set(&self, step: Step, fraction: f32);
    fn is_canceled(&self) -> bool;
}
```

`()` implements it as "no progress, never canceled". `check` keeps the current step and
sets the fraction, as today.

`Problem` stays the same enum. Its user text (`Problem::text`, translated) stays in the
app; the crate gives it `Display` in plain English (naming the numbers: `MIN_SIDE`,
`MIN_PX_PER_MM`, the resolution found) and `std::error::Error`. `MIN_SIDE` and
`MIN_PX_PER_MM` become public, for the app's messages.

`Fit`, `Found`, `Detection`, `Traced` (pixels, before placing) stay private.

### SVG and DXF

```rust
pub fn to_svg(shapes: &Shapes) -> String;
pub fn to_dxf(shapes: &Shapes) -> Vec<u8>;
```

They write the outline and the holes of `shapes` (its `groups`); its `choices`, if any
are left, with their default pick (callers wanting the user's picks call `resolve`
first). Coordinates are those of the shapes, in mm, y down as on the page.

- **SVG**: `width`/`height` in mm and a `viewBox` of the shapes' bounds; a group
  `id="outline"` and a group `id="holes"`; circles and ellipses as `<circle>`/
  `<ellipse>`, rounded rectangles as `<rect rx ry>`, rotated by a `transform`; polygons
  as a `<path>`, its rounded corners as cubic Béziers from the handles. Stroked, not
  filled (hairline black), no styles from outside.
- **DXF**: R2000 or later, units mm (`$INSUNITS` = 4), y flipped (DXF's y goes up), layers
  `OUTLINE` and `HOLES`; circles as `CIRCLE`, ellipses as `ELLIPSE`, rounded
  rectangles as a closed `LWPOLYLINE` with bulges (exact arcs), polygons as a closed
  `LWPOLYLINE`, Bézier corners flattened to within 0.01 mm (laser and CNC software
  read polylines everywhere; splines not always).

### The repository

```
Cargo.toml   src/lib.rs (API, placing)  src/detect.rs … (the algorithm, split as fits)
src/svg.rs   src/dxf.rs
tests/fixtures/detect/   (the sheets, expected values, baseline.json: moved from the app)
Makefile     check (fmt, clippy -D warnings, test), evaluate (the evaluation, BASELINE=update)
.github/workflows/test.yml   make check and the no-worse evaluation, on pushes and PRs
README.md    what it does, an example (image + DPI → SVG/DXF, listing choices)
CLAUDE.md    the repository's lasting rules (checks, releases by tag, U.S. English)
```

The evaluation (`detect/evaluation.rs`) builds a `Placement` where it built a `Layer`,
and runs as today: a report (`DETECT_REPORT`), and `detection_is_no_worse` against
`baseline.json`. The unit tests move with the code; those that built a `Layer` use a
`Placement`.

### Artwork Creator

On a branch of the app's repository:

- `Cargo.toml` depends on `shape-detect` by git tag. `make detect-local` /
  `make detect-github` add or remove a `paths` override in the git-ignored
  `.cargo/config.toml`, as the plugins' `sdk-local` does, to build against the clone
  while both change.
- `template/detect.rs` shrinks to the adapter: `can_detect`, `reads_as_image` (layer
  checks: broken, loaded, PDF images), `detect_layer(_with)` and `panel_center` building
  the `Placement` from the layer (with `k`), `Problem`'s translated text, `Progress`
  implementing the crate's trait (a `Step` to its `DETECT_STEP_*` text), and
  `pub use shape_detect::{…}` so the rest of the app's imports stay as they are.
- The test sheets, `evaluation.rs` and `make evaluate-detection` leave the app; the
  pre-commit hook's evaluation step goes with them. `docs/testing.md` points to the
  crate.
- The app's tests that use detection (`edit.rs`, `reference.rs`, `app/tests.rs`,
  `sample_plate_png`) keep working, through the adapter.

### Order

1. The crate: move the code, decouple it, its tests and the evaluation passing with
   `baseline.json` unchanged.
2. SVG and DXF writers, with tests (SVG read back with `usvg`, DXF with `dxf`, both as
   dev-dependencies).
3. The app on the crate, through `make detect-local`: `make test` and the app's
   behavior unchanged. Then, once the user has pushed the crate and its `v0.1.0` tag, the
   app's dependency on that tag.

## Acceptance

- In the crate: `make check` passes; the evaluation reports the same results as the app's
  `baseline.json` today.
- In the app: `make test` and `make pre-commit`'s checks pass; detection on the sample
  reference (`tour/detect_panel_generic.png`) finds what it found before.
- An example in the README turns a test sheet into an SVG and a DXF that open in Inkscape
  and in a DXF viewer at the right size.

## Calls made in writing this up

- The crate reduces large images itself, as today; `Placement::size_px` keeps today's
  ratio `k` computed the same way, so the app's numbers can't drift.
- The crate keeps track of the current `Step` itself (the trait has no getter); the app's
  `Progress` implements the trait.
- The private grayscale-image functions `detect` and `detect_with` (used by the tests) are
  renamed so they don't clash with the public ones. The app's adapter keeps its
  layer-based `reads_as_image` under its own name and doesn't re-export the crate's.

## Left to the builder

- Whether `detect.rs` is split at all: keeping it one file is the default; a split only
  if it is a plain cut (whole items moved, nothing rewritten).
- The exact `Display` wording of `Problem`.
- Small helpers the writers need (bounds, flattening).
