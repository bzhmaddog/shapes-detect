//! Finds the outline and holes on an image and writes them as an SVG and a DXF.
//!
//! `cargo run --release --example vectorize <image> <dpi> <out-stem>`

use std::process::ExitCode;

use shapes_detect::{Placed, Placement, detect, to_dxf, to_svg};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [image, dpi, stem] = args.as_slice() else {
        eprintln!("usage: vectorize <image> <dpi> <out-stem>");
        return ExitCode::FAILURE;
    };
    match run(image, dpi, stem) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn run(image: &str, dpi: &str, stem: &str) -> Result<(), String> {
    let dpi: f32 = dpi.parse().map_err(|_| format!("not a number: {dpi}"))?;
    if !dpi.is_finite() || dpi <= 0.0 {
        return Err(format!("the dpi must be positive: {dpi}"));
    }
    let bytes = std::fs::read(image).map_err(|e| format!("{image}: {e}"))?;
    let shapes = detect(&bytes, &Placement::dpi(dpi)).map_err(|e| e.to_string())?;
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
