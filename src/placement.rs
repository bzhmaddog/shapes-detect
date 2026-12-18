//! Where an image lies: how its pixels map to the place the shapes are wanted in.

/// A 2D point or vector, usually in mm.
pub type P2 = [f32; 2];

/// 2D affine transform: `x' = a*x + c*y + e`, `y' = b*x + d*y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Affine {
    pub const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    /// Scales x by `sx` and y by `sy`.
    pub fn scale(sx: f32, sy: f32) -> Self {
        Self {
            a: sx,
            d: sy,
            ..Self::IDENTITY
        }
    }

    /// Maps a point.
    pub fn apply(&self, p: P2) -> P2 {
        [
            self.a * p[0] + self.c * p[1] + self.e,
            self.b * p[0] + self.d * p[1] + self.f,
        ]
    }
}

/// Where the image lies: how its pixels map to the place the shapes are wanted in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// The size, in pixels, its pixels are counted in: `None` for the file's own. (An
    /// image may be shown at another pixel size than its own.)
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
    pub fn image(mm_per_px: [f32; 2]) -> Self {
        Self {
            size_px: None,
            mm_per_px,
            to_page: Affine::scale(mm_per_px[0], mm_per_px[1]),
            rotation_deg: 0.0,
        }
    }

    /// The same at a resolution in dots per inch.
    pub fn dpi(dpi: f32) -> Self {
        Self::image([25.4 / dpi; 2])
    }
}
