//! Finds the outline and holes on an image and writes them as an SVG and a DXF.
//!
//! `cargo run --release --example vectorize <image> <dpi> <out-stem> [tolerance]`, the
//! tolerance of traced outlines `coarse`, `fine`, `finest`, `ultra` or in mm (by default
//! by each outline's size).

use std::process::ExitCode;

use shapes_detect::{Options, Placed, Placement, Tolerance, detect_with, to_dxf, to_svg};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (image, dpi, stem, tolerance) = match args.as_slice() {
        [image, dpi, stem] => (image, dpi, stem, None),
        [image, dpi, stem, tolerance] => (image, dpi, stem, Some(tolerance.as_str())),
        _ => {
            eprintln!("usage: vectorize <image> <dpi> <out-stem> [coarse|fine|finest|ultra|<mm>]");
            return ExitCode::FAILURE;
        }
    };
    match run(image, dpi, stem, tolerance) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// The tolerance named `s` (a preset, or mm); [Tolerance::Auto] when none.
fn tolerance(s: Option<&str>) -> Result<Tolerance, String> {
    Ok(match s {
        None => Tolerance::Auto,
        Some("coarse") => Tolerance::Coarse,
        Some("fine") => Tolerance::Fine,
        Some("finest") => Tolerance::Finest,
        Some("ultra") => Tolerance::Ultra,
        Some(mm) => match mm.parse::<f32>() {
            Ok(mm) if mm.is_finite() && mm > 0.0 => Tolerance::Mm(mm),
            _ => return Err(format!("not a tolerance: {mm}")),
        },
    })
}

fn run(image: &str, dpi: &str, stem: &str, tol: Option<&str>) -> Result<(), String> {
    let dpi: f32 = dpi.parse().map_err(|_| format!("not a number: {dpi}"))?;
    if !dpi.is_finite() || dpi <= 0.0 {
        return Err(format!("the dpi must be positive: {dpi}"));
    }
    let bytes = std::fs::read(image).map_err(|e| format!("{image}: {e}"))?;
    let options = Options::default().with_tolerance(tolerance(tol)?);
    let shapes =
        detect_with(&bytes, &Placement::dpi(dpi), &options, &()).map_err(|e| e.to_string())?;
    for choice in &shapes.choices {
        let what = if choice.outline { "outline" } else { "hole" };
        let options: Vec<String> = choice.options.iter().map(describe).collect();
        println!(
            "{what}: {} (default: {})",
            options.join(" or "),
            describe(&choice.options[choice.default_pick()])
        );
    }
    println!(
        "{} shapes found, {} regions unrecognized",
        shapes.outline.iter().count() + shapes.groups.iter().map(Vec::len).sum::<usize>(),
        shapes.unrecognized
    );
    std::fs::write(format!("{stem}.svg"), to_svg(&shapes)).map_err(|e| e.to_string())?;
    std::fs::write(format!("{stem}.dxf"), to_dxf(&shapes)).map_err(|e| e.to_string())?;
    println!("wrote {stem}.svg and {stem}.dxf");
    Ok(())
}

fn describe(shape: &Placed) -> String {
    let size = shape.size();
    let kind = match shape {
        Placed::Ellipse { .. } if shape.is_circle() => "circle",
        Placed::Ellipse { .. } => "ellipse",
        Placed::Rect { .. } => "rectangle",
        Placed::Polygon { .. } => "polygon",
    };
    format!("{kind} {:.1} x {:.1} mm", size[0], size[1])
}
