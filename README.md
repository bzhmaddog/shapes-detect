# shapes-detect

[![Test](https://github.com/bzhmaddog/shapes-detect/actions/workflows/test.yml/badge.svg)](https://github.com/bzhmaddog/shapes-detect/actions/workflows/test.yml)
[![Quality Gate Status](https://sonarcloud.io/api/project_badges/measure?project=bzhmaddog_shapes-detect&metric=alert_status)](https://sonarcloud.io/summary/new_code?id=bzhmaddog_shapes-detect)
[![Coverage](https://sonarcloud.io/api/project_badges/measure?project=bzhmaddog_shapes-detect&metric=coverage)](https://sonarcloud.io/summary/new_code?id=bzhmaddog_shapes-detect)
[![Reliability Rating](https://sonarcloud.io/api/project_badges/measure?project=bzhmaddog_shapes-detect&metric=reliability_rating)](https://sonarcloud.io/summary/new_code?id=bzhmaddog_shapes-detect)
[![Security Rating](https://sonarcloud.io/api/project_badges/measure?project=bzhmaddog_shapes-detect&metric=security_rating)](https://sonarcloud.io/summary/new_code?id=bzhmaddog_shapes-detect)
[![Maintainability Rating](https://sonarcloud.io/api/project_badges/measure?project=bzhmaddog_shapes-detect&metric=sqale_rating)](https://sonarcloud.io/summary/new_code?id=bzhmaddog_shapes-detect)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Finds a panel's outline and holes on an image (a scan, photo or drawing) and returns them
as shapes (rectangles, rounded rectangles, circles, ellipses, polygons) in mm.

## Use

```toml
shapes-detect = { git = "https://github.com/bzhmaddog/shapes-detect", tag = "v0.2.1" }
```

```rust
use shapes_detect::{Placement, detect, to_dxf, to_svg};

let image = std::fs::read("panel.png")?;
// The image's pixels at 300 dpi, shapes in mm from its top-left corner.
let shapes = detect(&image, &Placement::dpi(300.0))?;
// Some shapes fit two ways about as well; `choices` lists them. Take each default pick
// (or the user's) to get the final shapes.
let shapes = shapes.resolve(&[], &[]);
std::fs::write("panel.svg", to_svg(&shapes))?;
std::fs::write("panel.dxf", to_dxf(&shapes))?;
```

Outlines that are neither circles, ellipses nor rounded rectangles are traced as
polygons of straight lines and circle's arcs. How closely they follow the image is
`Tolerance`: by default by each outline's size, else in mm, the same for a large
outline and a small hole (`Coarse` 0.5 mm, `Fine` 0.2, `Finest` 0.1, `Ultra` 0.05, or
`Mm(x)`); the finer, the more points.

```rust
use shapes_detect::{Options, Placement, Tolerance, detect_with};

let options = Options::default().with_tolerance(Tolerance::Fine);
// `&()`: no progress reported.
let shapes = detect_with(&image, &Placement::dpi(300.0), &options, &())?;
```

`outline_points` gives the outer shape's edge as found on the image, before any shape is
fitted to it: a list of points, to measure or fit something else on. On a line drawing,
that is the outer edge of the line, where `detect` gives its middle.

`cargo run --release --example vectorize <image> <dpi> <out-stem> [tolerance]` does this
and prints the choices; the tolerance is `coarse`, `fine`, `finest`, `ultra` or in mm.

## Testing

Detection is measured on test sheets: panel images whose outline and holes are known, in
[`tests/fixtures/detect`](tests/fixtures/detect), each with a JSON file of what is on it.
`make evaluate` prints, for each sheet, how every shape expected was found (its kind, the
fit picked to start with, and its errors of size and place in mm), then compares the
results with those recorded in `baseline.json`. It prints a summary: a row per sheet (how
many shapes were found right, offered but not picked first, of the wrong kind or missing,
and the largest errors), then the shapes to look at; `DETAILS=1` lists every shape of every
sheet instead. The check fails when a result is worse than recorded (by more than 0.05 mm,
a worse status, more shapes found that nothing expected matches), and also when one is
better, so that each improvement shows in a change to the baseline. After a change that
improves detection, record the results with `make evaluate BASELINE=update`. `make check`
runs the same check with the other tests.

## License

MIT, see [LICENSE](LICENSE).
