# shape-detect Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Move Artwork Creator's shape detection, unchanged, into the `shape-detect` crate,
add SVG and DXF output, and have the app use the crate.

**Architecture:** `artwork-creator-app/src/template/detect.rs` and
`detect/evaluation.rs` move line for line into the crate; only their seams with the app
change (`Layer` → `Placement`, the app's `Progress` → a trait, `tr!` → `Display`).
Two new modules write SVG and DXF. The app keeps a thin adapter that re-exports the crate.

**Tech Stack:** Rust 2024, `image` 0.25 (png, jpeg), `dxf` 0.6; dev: `serde_json` 1,
`usvg` 0.49.

**Spec:** `docs/superpowers/specs/2026-12-18-shape-detect-design.md` (this repository).

## Global Constraints

- **Extraction, not rewrite:** moved code changes only at the seams listed in each task.
  No renaming, reformatting beyond `cargo fmt`, reordering or "improving" moved code.
- **No commits, pushes or tags.** The workspace rule: the user commits. Each task ends
  with its checks passing and its changes left unstaged; the user reviews and commits.
- Branches: `shape-detect` on a new branch `extract-detection` from `main`; the app on
  `shape-detect-crate` from an up-to-date `main` (`git pull --ff-only` first; check
  `git status` is clean before starting).
- Edition 2024; `license = "MIT"`; the repository's `LICENSE` file is not touched.
- U.S. English in code, comments and docs. Doc style: the app's (short declarative `///`
  lines saying what a thing is).
- Nothing in the crate refers to the workspace, the app or its paths.
- Never read `.env` or `.envrc` files.

## Review Focus

- **Writers given an empty `Shapes`** (no outline, no holes): a valid SVG and DXF, no
  NaN or infinite `viewBox`, no panic. Tests in Tasks 3 and 4.
- **Writers given `Shapes` with choices left**: the default picks are written, not
  dropped. Tests in Tasks 3 and 4.
- **Rotated shapes** (a `Placement` with `rotation_deg` = 30): the SVG's `rotate(30 …)`
  and the DXF's geometry turn the same way once DXF's y is flipped. Tests in Tasks 3 and 4.
- **A fully rounded slot** (rect radius = half its height): the DXF polyline has no
  zero-length segments or duplicate vertices. Test in Task 4.
- **A traced polygon with sharp and rounded corners mixed** (some handles `[0, 0]`):
  straight sides stay straight lines in both formats. Tests in Tasks 3 and 4.

---

### Task 1: The crate, with the detection moved and decoupled

**Files:**
- Create: `Cargo.toml`, `src/lib.rs`, `src/placement.rs`, `src/progress.rs`
- Create (moved): `src/detect.rs` from `artwork-creator-app/src/template/detect.rs`

**Interfaces:**
- Produces (used by Tasks 2–5):
  - `pub type P2 = [f32; 2];`
  - `pub struct Affine { pub a, b, c, d, e, f: f32 }` with `IDENTITY`,
    `fn scale(sx: f32, sy: f32) -> Self`, `fn apply(&self, p: P2) -> P2`
    (same formula as the app's `document::Affine::apply`). Derives `Clone, Copy, Debug,
    PartialEq`.
  - `pub struct Placement { pub size_px: Option<[u32; 2]>, pub mm_per_px: [f32; 2],
    pub to_page: Affine, pub rotation_deg: f32 }` with
    `fn image(mm_per_px: [f32; 2]) -> Self` (`size_px: None`,
    `to_page: Affine::scale(mm_per_px[0], mm_per_px[1])`, rotation 0) and
    `fn dpi(dpi: f32) -> Self` (`image([25.4 / dpi; 2])`).
  - `pub enum Step { Reading, Regions, Fitting }` (`Clone, Copy, Debug, PartialEq, Eq`);
    `pub trait Progress { fn set(&self, step: Step, fraction: f32); fn is_canceled(&self) -> bool; }`;
    `impl Progress for ()` (does nothing, never canceled); `detect` is `detect_with(…, &())`.
  - `pub fn detect(image: &[u8], at: &Placement) -> Result<Shapes, Problem>`
  - `pub fn detect_with(image: &[u8], at: &Placement, progress: &dyn Progress) -> Result<Shapes, Problem>`
  - `pub fn panel_center(image: &[u8], at: &Placement) -> Result<P2, Problem>`
  - `pub fn reads_as_image(file_name: &str) -> bool` (extension in `IMAGE_EXTENSIONS`,
    case-insensitive)
  - Re-exported from `detect`, unchanged: `Placed`, `Shapes`, `Choice`, `Dim`,
    `Problem`, `group`, `group_exact`, `group_typed`, `rounded_rect_of`, `ellipse_of`,
    `MIN_HOLE_MM`, `MAX_DETECT_SIDE`, `IMAGE_EXTENSIONS`; now public too: `MIN_SIDE`,
    `MIN_PX_PER_MM`, and `Placed::size` (the app's tests use it).
  - `impl std::fmt::Display for Problem` and `impl std::error::Error for Problem`.
  - Feature `test-support`: `pub fn sample_plate_png() -> Vec<u8>` and
    `pub fn plate_png(k: f32) -> Vec<u8>` (the tests' `plate()` / `plate_at(k)` as PNG).

- [ ] **Step 1: Branch and scaffold.** In `shape-detect`: `git switch -c extract-detection`.
  `Cargo.toml`: `name = "shape-detect"`, `version = "0.1.0"`, `edition = "2024"`,
  `license = "MIT"`, `description`, `repository = "https://github.com/bzhmaddog/shapes-detect"`;
  `[dependencies] image = { version = "0.25", default-features = false, features = ["png", "jpeg"] }`;
  `[features] test-support = []`. Copy the app's `profile.dev` `opt-level = 1` (detection
  is slow unoptimized).

- [ ] **Step 2: Move the file.** `cp artwork-creator-app/src/template/detect.rs src/detect.rs`
  (the app's copy stays until Task 5). Record the app commit it came from
  (`git -C ../artwork-creator-app rev-parse --short HEAD`) for the user's commit message.

- [ ] **Step 3: Cut the seams, nothing else.** In `src/detect.rs`:
  - `use crate::document::{Layer, P2}` → `use crate::{Affine, P2, Placement}`; drop
    `use crate::i18n::tr` and `pub use crate::export::Progress`; use `crate::progress`.
  - `detect_layer_with(layer, progress)` becomes `pub fn detect_with(image, at, progress)`:
    `layer.data` → `image`; `layer.size_px` → `at.size_px.unwrap_or(` the decoded file's
    width and height, read before `reduced` `)`; `layer.transform.scale[i].abs()` →
    `at.mm_per_px[i]`; `layer.affine()` → `at.to_page`; `layer.transform.rotation_deg` →
    `at.rotation_deg`; `progress.set(tr!("DETECT_STEP_…"), f)` → `progress.set(Step::…, f)`.
    The `reads_as_image(layer)` check at its top goes (the app's adapter keeps it).
  - `panel_center(layer)` the same way. Its `layer.broken` filter goes to the adapter.
  - `check(progress, fraction)`: keeps the current step itself. Wrap the `&dyn Progress`
    in a private struct holding a `Cell<Step>`.
  - The private grayscale functions `detect_with(img, px_per_mm, progress)` and the
    test-only `detect(img, px_per_mm)` are renamed `detect_gray_with` and
    `detect_gray`, with every call site in the file.
  - `can_detect`, `reads_as_image(layer)` and `Problem::text` are deleted from the
    crate (they move to the app's adapter in Task 5).
  - `Problem` gets `Display`: one English sentence per variant, giving `MIN_SIDE`,
    `MIN_PX_PER_MM` and the `px_per_mm` found where the app's text does.
  - `sample_plate_png` moves to `#[cfg(any(test, feature = "test-support"))]` along with
    a `plate_png(k)`. The `plate`/`plate_at` helpers they need come out of
    `mod tests` into a `#[cfg(any(test, feature = "test-support"))] mod sample`,
    unchanged.
  - `mod evaluation;` is left out until Task 2.

- [ ] **Step 4: Tests that built a `Layer`.** The 6 tests that build a `Layer` move to the app
  in Task 5, unchanged: `a_near_round_ellipse_may_be_a_circle`,
  `a_large_image_is_reduced_first_and_gives_the_same_shapes`,
  `detection_says_how_far_it_is_and_stops_when_canceled`,
  `shapes_are_placed_where_the_reference_lies_on_the_page`,
  `png_jpeg_and_pdf_references_are_read_and_svg_dxf_as_drawings`,
  `the_panel_is_centered_by_its_box_wherever_it_lies_in_the_image`, and their helper
  `reference`. Delete them here, keeping a list of their names for Task 5. All the other
  tests stay as they are.

- [ ] **Step 5: Write the crate's own tests of the new seams** in `src/lib.rs`'s tests:

```rust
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

#[test]
fn progress_goes_through_the_steps_and_stops_when_canceled() {
    // A Progress recording (Step, fraction) in a RefCell<Vec<_>>, canceled on demand.
    // Expect: first (Reading, 0.0); steps in order Reading, Regions, Fitting; last
    // fraction > 0.9; canceled → Err(Problem::Canceled).
}

#[test]
fn not_an_image_is_refused() {
    assert_eq!(detect(b"not a png", &Placement::image([0.25; 2])), Err(Problem::NotImage));
    assert_eq!(panel_center(b"not a png", &Placement::image([0.25; 2])), Err(Problem::Unreadable));
}

#[test]
fn image_files_are_known_by_extension() {
    assert!(reads_as_image("a.PNG") && reads_as_image("b.jpeg") && reads_as_image("c.jpg"));
    assert!(!reads_as_image("d.dxf") && !reads_as_image("e.svg") && !reads_as_image("f.pdf"));
}
```

- [ ] **Step 6: Run.** `cargo test --features test-support`: all pass.
  `cargo clippy --all-targets --all-features -- -D warnings` and `cargo fmt --check`: clean.

- [ ] **Step 7: Check it is a move.** Diff the moved file against the app's:
  `diff ../artwork-creator-app/src/template/detect.rs src/detect.rs`. Every hunk is one of
  the seams in Step 3 or a deleted test from Step 4. Report the hunk count to the reviewer.

- [ ] **Step 8: Checkpoint.** Changes left unstaged for the user.

### Task 2: The evaluation, its sheets, the Makefile, CI and docs

**Files:**
- Create (moved): `src/detect/evaluation.rs` from the app's; `tests/fixtures/detect/*` (all
  33 files, `baseline.json` included)
- Create: `Makefile`, `.github/workflows/test.yml`, `CLAUDE.md`
- Modify: `src/detect.rs` (`#[cfg(test)] mod evaluation;` back in), `Cargo.toml`
  (`[dev-dependencies] serde_json = "1"`), `README.md`

**Interfaces:**
- Consumes: `detect`, `Placement`, `Affine` (Task 1).
- Produces: `make check` and `make evaluate` (with `BASELINE=update` and `DETAILS=1`),
  used by Tasks 3–5.

- [ ] **Step 1: Record the app's results first.** In the app, before anything is removed:
  `make evaluate-detection DETAILS=1 > /tmp/claude-1000/s/709643974272/scratchpad/app-report.txt`. This is the reference
  output.

- [ ] **Step 2: Move.** Copy `evaluation.rs` and the fixtures. In `evaluate`, replace the
  `Layer` (its `center = image_mm / 2`, `scale = image_mm / size`) with
  `Placement::image([image_mm[0] / w, image_mm[1] / h])` and `detect_layer(&layer)` with
  `detect(&png, &placement)`. Nothing else changes.

- [ ] **Step 3: Makefile.** `check`: `cargo fmt --check`, `cargo clippy --all-targets
  --all-features -- -D warnings`, `cargo test --all-features`. `evaluate`: the app's
  `evaluate-detection` recipe, with `--bin $(APP)` → `--lib` and the test paths
  `detect::evaluation::…`. Keep `BASELINE`, `DETAILS`, `TEST_NOISE` as in the app.
  A comment block at the top listing the targets, as the app's has.

- [ ] **Step 4: Run.** `make evaluate DETAILS=1 > /tmp/claude-1000/s/709643974272/scratchpad/crate-report.txt`, then
  `diff app-report.txt crate-report.txt`. Expected: no difference. If any number differs,
  the `Placement` in the evaluation isn't the layer's mapping: build `to_page` exactly as
  the app's `Transform::to_affine(size_px)` does for a centered, unrotated layer (read it
  in `artwork-creator-app/src/document/mod.rs`) and run again. Do not touch
  `baseline.json`.

- [ ] **Step 5: CI.** `.github/workflows/test.yml`, as the app's: on push to `main`, pull
  requests and `workflow_dispatch`; `contents: read`; concurrency cancel; the same pinned
  `dtolnay/rust-toolchain` and `Swatinem/rust-cache` SHAs; jobs: fmt; clippy + tests on
  ubuntu and windows (`--all-features`); `make evaluate` on ubuntu.

- [ ] **Step 6: Docs.** `CLAUDE.md`: what the crate is; `make check` before finishing;
  `make evaluate` after a detection change and `BASELINE=update` only when it improves;
  releases are tags `vX.Y.Z` matching `Cargo.toml`; who depends on it (Artwork Creator by
  git tag); U.S. English; no commits or tags unless asked. No work-in-progress status.
  `README.md`: one paragraph of what it does, and the test sheets (from the app's
  `docs/testing.md` "Shape detection" section, adapted).

- [ ] **Step 7: Run.** `make check` and `make evaluate`: pass.

- [ ] **Step 8: Checkpoint.** Unstaged for the user.

### Task 3: SVG writer

**Files:**
- Create: `src/svg.rs`
- Modify: `src/lib.rs` (`pub use svg::to_svg`), `Cargo.toml` (dev: `usvg = { version =
  "0.49", default-features = false }`)

**Interfaces:**
- Consumes: `Shapes`, `Placed`, `Choice::default_pick`, `Placed::outline` (Task 1).
- Produces: `pub fn to_svg(shapes: &Shapes) -> String`; and, shared with Task 4,
  `pub(crate) fn written(shapes: &Shapes) -> (Option<Placed>, Vec<Placed>)` in
  `src/lib.rs`: the outline and holes, choices replaced by their default picks
  (`shapes.resolve(&[], &[])`).

- [ ] **Step 1: Write the failing tests** (in `src/svg.rs`, parsing the output with
  `usvg::Tree::from_str` and also checking the text):

```rust
#[test] fn the_plate_is_an_outline_group_and_a_holes_group()
// detect(sample_plate_png, image(0.25)) → to_svg; parses; contains id="outline" and
// id="holes"; the holes group has 4 elements: 3 <circle> and 1 <rect>; width="…mm".
#[test] fn sizes_are_in_mm()
// One Placed::Rect { center: [50, 30], size: [40, 20], radius: 5, rotation: 0 } as outline:
// contains x="30" y="20" width="40" height="20" rx="5"; width/height attributes end in "mm"
// and the viewBox covers [30, 20] to [70, 40] (with the margin).
#[test] fn an_empty_result_is_a_valid_empty_svg()
// Shapes::default() → parses; viewBox has no "NaN" or "inf".
#[test] fn choices_left_are_written_as_their_default_pick()
// Shapes with only a Choice { outline: true, options: [Ellipse 10×11, circle 10.5] }:
// the output has the circle (default_pick picks it), r="5.25".
#[test] fn rotated_shapes_are_turned_clockwise()
// Rect with rotation 30, center [50, 30]: has transform="rotate(30 50 30)".
#[test] fn sharp_corners_stay_straight_lines()
// Polygon of 4 points, handles [[0,0],[0,0]] for 2 corners and [[-2,0],[0,2]]-style for
// the other 2: the path data has "L" for the sharp sides and "C" for the rounded ones.
```

- [ ] **Step 2: Run** `cargo test svg`: fail (no `to_svg`).

- [ ] **Step 3: Implement `to_svg`.** Root `<svg xmlns width="{w}mm" height="{h}mm"
  viewBox="{x} {y} {w} {h}">` over the bounds of every shape's `outline()` points plus a
  1 mm margin; a 1 × 1 viewBox at 0 0 when there are no shapes. `<g id="outline">`,
  `<g id="holes">` with `fill="none" stroke="black" stroke-width="0.1"`. Circles
  `<circle cx cy r>`; ellipses `<ellipse cx cy rx ry>`; rects `<rect x y width height
  rx ry>` (`rx = ry = radius`); `transform="rotate(deg cx cy)"` when rotation ≠ 0.
  Polygons are `<path d>`: `M p0`, then for each side `L` when both handles are zero,
  else `C p_i+out_i p_next+in_next p_next` (`handles[i] = [in, out]`, relative to the
  corner, as in `Placed::outline`), then `Z`. Numbers printed with up to 4 decimals,
  trailing zeros dropped.

- [ ] **Step 4: Run** `cargo test svg`, then `make check`: pass.

- [ ] **Step 5: Checkpoint.** Unstaged.

### Task 4: DXF writer and the README example

**Files:**
- Create: `src/dxf.rs`, `examples/vectorize.rs`
- Modify: `src/lib.rs` (`pub use dxf::to_dxf`), `Cargo.toml` (`dxf = "0.6"`),
  `README.md`

**Interfaces:**
- Consumes: `written` (Task 3), `Placed` (Task 1).
- Produces: `pub fn to_dxf(shapes: &Shapes) -> Vec<u8>` (ASCII DXF).

- [ ] **Step 1: Write the failing tests** (read back with `dxf::Drawing::load(&mut &bytes[..])`):

```rust
#[test] fn the_plate_is_on_outline_and_holes_layers()
// detect(plate, image(0.25)) → to_dxf → load: version ≥ R2000, $INSUNITS millimeters;
// 1 entity on layer "OUTLINE", 4 on "HOLES": 3 CIRCLE + 1 LWPOLYLINE.
#[test] fn y_is_flipped()
// A circle at [10, 20] d 4 → CIRCLE center (10, -20), radius 2.
#[test] fn a_rounded_rect_is_a_closed_polyline_with_quarter_arcs()
// Rect center [0,0] 40×20 radius 5: closed LWPOLYLINE, 8 vertices, 4 bulges of
// tan(22.5°) ≈ 0.414214 (±1e-5), the others 0.
#[test] fn a_fully_rounded_slot_has_no_duplicate_vertices()
// Rect 40×10 radius 5: 4 vertices, every consecutive pair ≥ 1e-4 mm apart, bulges ±1.
#[test] fn an_ellipse_keeps_its_axes_and_rotation()
// Ellipse 20×10 rotation 30 at [0,0]: ELLIPSE, major axis length 10 at -30° (after the
// flip), minor/major ratio 0.5.
#[test] fn bezier_corners_are_flattened_within_0_01_mm()
// A polygon with one rounded corner: every polyline vertex on the curve's span is within
// 0.01 mm of the true Bézier (sampled finely), and the sharp sides are single segments.
#[test] fn an_empty_result_is_a_valid_drawing()
// Shapes::default() → loads; no entities.
#[test] fn choices_left_are_written_as_their_default_pick()
// As in the SVG test: one CIRCLE, radius 5.25.
```

- [ ] **Step 2: Run** `cargo test dxf`: fail.

- [ ] **Step 3: Implement `to_dxf`.** `AcadVersion::R2000`, `$INSUNITS` = millimeters,
  layers `OUTLINE` and `HOLES`; every y negated. A circle → `CIRCLE`. An ellipse →
  `ELLIPSE`, with its major axis the longer of its sizes turned by `-rotation` and
  `minor_axis_ratio` = short / long, from 0 to 2π. A rect → a closed `LWPOLYLINE`, with its
  corners turned about its center; with a radius, a vertex at each arc's start (bulge
  tan(π/8), with the sign giving the arc's direction after the flip) and end, skipping
  vertices closer than 1e-4 mm to the previous one. A polygon → a closed `LWPOLYLINE`;
  each Bézier side is split until the curve's control points lie within 0.01 mm of their
  chord (flatness test), with straight sides as one segment.

- [ ] **Step 4: Run** `cargo test dxf`, then `make check`: pass.

- [ ] **Step 5: The example.** `examples/vectorize.rs`: `vectorize <image> <dpi> <out-stem>`
  calls `detect` with `Placement::dpi`, prints each choice (outline or hole, its options and
  default), and writes `<out-stem>.svg` and `<out-stem>.dxf`. README: a "Use" section with
  a short code sample (`detect`, `resolve`, `to_svg`, `to_dxf`) and the dependency line
  `shape-detect = { git = "https://github.com/bzhmaddog/shapes-detect", tag = "v0.1.0" }`.

- [ ] **Step 6: Run it.** `cargo run --release --example vectorize
  tests/fixtures/detect/detect_panel_generic.png <dpi> /tmp/claude-1000/s/709643974272/scratchpad/panel`, with the DPI
  given in `detect_panel_expected_values.json`. Both files are written,
  and the SVG's width and height match the panel's size in the JSON within 1 mm. Tell the
  user the paths so they can open them in Inkscape and a DXF viewer.

- [ ] **Step 7: Checkpoint.** Unstaged. The crate is complete: the user can commit, push
  `main` and tag `v0.1.0` when they choose.

### Task 5: Artwork Creator on the crate

**Files (all in `artwork-creator-app`):**
- Modify: `Cargo.toml`, `src/template/detect.rs` (becomes the adapter), `src/app/template_edit.rs`
  (the two `problem.text()` call sites, an import), `Makefile`, `.githooks/pre-commit`
  (comment), `docs/testing.md`, `.gitignore` (`.cargo/config.toml` if not already ignored)
- Delete: `src/template/detect/evaluation.rs`, `tests/fixtures/detect/`
- Check with `rg -n "evaluate-detection|fixtures/detect|template::detect::evaluation"` across
  the repository (docs, CLAUDE.md, scripts, workflows) and update each hit.

**Interfaces:**
- Consumes: the crate's API (Task 1), feature `test-support`.
- Produces: `crate::template::detect` with the same public names the app uses today:
  `pub use shape_detect::{Choice, Dim, Placed, Problem, Shapes, group, group_exact,
  group_typed, rounded_rect_of, ellipse_of, MIN_HOLE_MM, MAX_DETECT_SIDE, IMAGE_EXTENSIONS}`,
  `pub use crate::export::Progress`, and its own `can_detect(&Layer)`,
  `reads_as_image(&Layer)`, `detect_layer(&Layer)`, `detect_layer_with(&Layer, &Progress)`,
  `panel_center(&Layer)`, `pub trait ProblemText { fn text(self) -> String; }`
  implemented for `Problem`, and `#[cfg(test)] pub(crate) fn sample_plate_png()`.

- [ ] **Step 1: Branch.** `git status` clean; `git switch main && git pull --ff-only &&
  git switch -c shape-detect-crate`.

- [ ] **Step 2: Depend on the local crate for now.** `[dependencies] shape-detect = { path =
  "../shape-detect" }` and `[dev-dependencies] shape-detect = { path = "../shape-detect",
  features = ["test-support"] }`. Tell the user this is temporary: Task 6 switches to the
  tag before the branch can be merged.

- [ ] **Step 3: The adapter.** Rewrite `src/template/detect.rs` to the produced interface:
  - `can_detect` and `reads_as_image(layer)` exactly as today (the crate's
    `IMAGE_EXTENSIONS`).
  - `detect_layer_with`: refuse with `NotImage` unless `reads_as_image` (as today), then
    `shape_detect::detect_with(data, &placement(layer), progress)`, where
    `placement(layer)` = `Placement { size_px: Some(layer.size_px), mm_per_px:
    layer.transform.scale.map(f32::abs), to_page: (the layer's affine, field by field),
    rotation_deg: layer.transform.rotation_deg }`.
  - `panel_center`: `Unreadable` when `layer.broken` or no data, as today; then the crate's.
  - `impl shape_detect::Progress for crate::export::Progress`: `set` calls the inherent
    `set` with `tr!("DETECT_STEP_READING" | "DETECT_STEP_REGIONS" | "DETECT_STEP_FITTING")`;
    `is_canceled` the inherent one.
  - `ProblemText::text`: today's `Problem::text` body, with `MIN_SIDE`/`MIN_PX_PER_MM` from
    the crate.
  - `sample_plate_png` → `shape_detect::sample_plate_png()`.
  - `mod tests`: the 6 tests and `reference` from Task 1 Step 4, unchanged except that
    `plate_at(8.0)`'s PNG comes from `shape_detect::plate_png(8.0)` and the near-round
    ellipse test builds its image with `image::GrayImage::from_fn`. The small helpers
    they call (`close`, `in_rect`, `in_circle`) are copied into the module as they are.
  - Module doc: what the adapter does; the algorithm's description points to the crate.

- [ ] **Step 4: Call sites.** `cargo build`; add `use crate::template::detect::ProblemText;`
  where `problem.text()` no longer resolves (`src/app/template_edit.rs`). No other change
  outside the adapter should be needed: if one is, stop and report it.

- [ ] **Step 5: Remove what moved.** Delete `evaluation.rs` and `tests/fixtures/detect/`;
  remove `evaluate-detection` from the Makefile (target, help comment, `.PHONY`); the
  pre-commit comment no longer mentions detection; `docs/testing.md`'s "Shape detection"
  section becomes two lines pointing to the shape-detect repository and its
  `make evaluate`. Do not touch `tour/detect_panel_generic.png`.

- [ ] **Step 6: Run.** `make test`: pass. Then `make pre-commit`'s checks (fmt, clippy
  Linux and Windows, coverage): pass. Then run the app (`cargo run`), open the template
  editor with `tour/detect_panel_generic.png` as reference, **Detect shapes**: same shapes
  and choices as on `main` (run `main` first and note them). If the app can't be driven
  here, ask the user to check this one by hand.

- [ ] **Step 7: Checkpoint.** Unstaged.

### Task 6: The app on the released crate (after the user tags `v0.1.0`)

**Files:** `artwork-creator-app/Cargo.toml`, `Cargo.lock`, `Makefile`, `.gitignore`,
`docs/building.md` (or wherever the app documents local setup: grep for `sdk-local`).

**Interfaces:**
- Consumes: the tag `v0.1.0` on `https://github.com/bzhmaddog/shapes-detect`.

- [ ] **Step 1: Wait for the tag.** `git ls-remote --tags https://github.com/bzhmaddog/shapes-detect v0.1.0`
  shows it. Until then, stop here.

- [ ] **Step 2: Depend on the tag** in both `[dependencies]` and `[dev-dependencies]`:
  `{ git = "https://github.com/bzhmaddog/shapes-detect", tag = "v0.1.0" }` (dev with
  `features = ["test-support"]`). `cargo update -p shape-detect`.

- [ ] **Step 3: `make detect-local` / `make detect-github`.** As the plugins' `sdk-local`,
  but the override is a patch, which needs nothing fetched:
  `DETECT_PATH ?= ../shape-detect`; `detect-local` writes `.cargo/config.toml` with
  `[patch."https://github.com/bzhmaddog/shapes-detect"]` /
  `shape-detect = { path = "<absolute DETECT_PATH>" }` and runs `cargo metadata`;
  `detect-github` removes the file. If `.cargo/config.toml` already exists with other
  content, refuse rather than overwrite. Help comments at the Makefile's top; a line in the
  app's docs next to where the build is described.

- [ ] **Step 4: Run.** `make detect-github && make test`: pass (built from GitHub). `make
  detect-local && cargo build`: builds from the clone. `make detect-github` again.

- [ ] **Step 5: Checkpoint.** Unstaged. The user commits and opens the pull request.
