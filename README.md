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
shapes-detect = { git = "https://github.com/bzhmaddog/shapes-detect", tag = "v0.1.0" }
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

`cargo run --release --example vectorize <image> <dpi> <out-stem>` does this and prints
the choices.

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
