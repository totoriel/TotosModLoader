//! Unity's small values: vectors, colors, rotations and rectangles.

use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

/// Unity's `Vector2`: a point or a direction in 2D.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    /// Left to right.
    pub x: f32,
    /// Down to up.
    pub y: f32,
}

/// Unity's `Vector3`: a point or a direction in 3D (the game uses x and y; z orders
/// what's in front).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    /// Left to right.
    pub x: f32,
    /// Down to up.
    pub y: f32,
    /// Front to back.
    pub z: f32,
}

/// Unity's `Vector4`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec4 {
    #[allow(missing_docs)]
    pub x: f32,
    #[allow(missing_docs)]
    pub y: f32,
    #[allow(missing_docs)]
    pub z: f32,
    #[allow(missing_docs)]
    pub w: f32,
}

/// Unity's `Color`: red, green, blue and opacity, from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    /// Red, 0 to 1.
    pub r: f32,
    /// Green, 0 to 1.
    pub g: f32,
    /// Blue, 0 to 1.
    pub b: f32,
    /// Opacity: 0 is invisible, 1 solid.
    pub a: f32,
}

/// Unity's `Quaternion`: a rotation. Make one with [`rotation`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    #[allow(missing_docs)]
    pub x: f32,
    #[allow(missing_docs)]
    pub y: f32,
    #[allow(missing_docs)]
    pub z: f32,
    #[allow(missing_docs)]
    pub w: f32,
}

/// Unity's `Rect`: a rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// Its left edge.
    pub x: f32,
    /// Its bottom edge.
    pub y: f32,
    #[allow(missing_docs)]
    pub width: f32,
    #[allow(missing_docs)]
    pub height: f32,
}

/// A `Vec2`.
pub fn vec2(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

/// A `Vec3`.
pub fn vec3(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

/// A `Vec4`.
pub fn vec4(x: f32, y: f32, z: f32, w: f32) -> Vec4 {
    Vec4::new(x, y, z, w)
}

/// A color: red, green, blue and opacity, from 0 to 1.
pub fn color(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color::new(r, g, b, a)
}

/// A rectangle.
pub fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::new(x, y, width, height)
}

/// A rotation by angles in degrees around each axis (like Unity's `Quaternion.Euler`):
/// `rotation(0.0, 0.0, 90.0)` turns a quarter of a circle.
pub fn rotation(x: f32, y: f32, z: f32) -> Quat {
    // Unity applies z, then x, then y.
    let (sx, cx) = (x.to_radians() / 2.0).sin_cos();
    let (sy, cy) = (y.to_radians() / 2.0).sin_cos();
    let (sz, cz) = (z.to_radians() / 2.0).sin_cos();
    Quat {
        x: cy * sx * cz + sy * cx * sz,
        y: sy * cx * cz - cy * sx * sz,
        z: cy * cx * sz - sy * sx * cz,
        w: cy * cx * cz + sy * sx * sz,
    }
}

impl Vec2 {
    /// (0, 0).
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };
    /// (1, 1).
    pub const ONE: Self = Self { x: 1.0, y: 1.0 };

    #[allow(missing_docs)]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// Its length.
    pub fn length(self) -> f32 {
        self.x.hypot(self.y)
    }

    /// The same direction, with length 1 (or zero for zero).
    pub fn normalized(self) -> Self {
        let length = self.length();
        if length > 0.0 {
            self / length
        } else {
            Self::ZERO
        }
    }

    /// How far it is from another point.
    pub fn distance(self, other: Self) -> f32 {
        (self - other).length()
    }
}

impl Vec3 {
    /// (0, 0, 0).
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    /// (1, 1, 1).
    pub const ONE: Self = Self {
        x: 1.0,
        y: 1.0,
        z: 1.0,
    };

    #[allow(missing_docs)]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    /// Its length.
    pub fn length(self) -> f32 {
        (self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }

    /// The same direction, with length 1 (or zero for zero).
    pub fn normalized(self) -> Self {
        let length = self.length();
        if length > 0.0 {
            self / length
        } else {
            Self::ZERO
        }
    }

    /// How far it is from another point.
    pub fn distance(self, other: Self) -> f32 {
        (self - other).length()
    }
}

impl Vec4 {
    #[allow(missing_docs)]
    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self { x, y, z, w }
    }
}

impl Color {
    /// Solid white.
    pub const WHITE: Self = Self::new(1.0, 1.0, 1.0, 1.0);
    /// Solid black.
    pub const BLACK: Self = Self::new(0.0, 0.0, 0.0, 1.0);
    /// Invisible.
    pub const CLEAR: Self = Self::new(0.0, 0.0, 0.0, 0.0);
    /// Solid red.
    pub const RED: Self = Self::new(1.0, 0.0, 0.0, 1.0);
    /// Solid green.
    pub const GREEN: Self = Self::new(0.0, 1.0, 0.0, 1.0);
    /// Solid blue.
    pub const BLUE: Self = Self::new(0.0, 0.0, 1.0, 1.0);

    #[allow(missing_docs)]
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// A color from a hex code: `Color::hex("#ff8800")` or with opacity `"#ff880080"`.
    pub fn hex(code: &str) -> Option<Self> {
        let digits = code.trim_start_matches('#');
        let byte = |i: usize| {
            digits
                .get(i..i + 2)
                .and_then(|d| u8::from_str_radix(d, 16).ok())
                .map(|b| f32::from(b) / 255.0)
        };
        match digits.len() {
            6 => Some(Self::new(byte(0)?, byte(2)?, byte(4)?, 1.0)),
            8 => Some(Self::new(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
            _ => None,
        }
    }
}

impl Default for Color {
    fn default() -> Self {
        Self::WHITE
    }
}

impl Quat {
    /// No rotation.
    pub const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };
}

impl Default for Quat {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Rect {
    #[allow(missing_docs)]
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Whether a point is inside it.
    pub fn contains(self, point: Vec2) -> bool {
        point.x >= self.x
            && point.x < self.x + self.width
            && point.y >= self.y
            && point.y < self.y + self.height
    }
}

macro_rules! vector_ops {
    ($t:ident { $($f:ident),+ }) => {
        impl Add for $t {
            type Output = Self;
            fn add(self, o: Self) -> Self { Self { $($f: self.$f + o.$f),+ } }
        }
        impl Sub for $t {
            type Output = Self;
            fn sub(self, o: Self) -> Self { Self { $($f: self.$f - o.$f),+ } }
        }
        impl Mul<f32> for $t {
            type Output = Self;
            fn mul(self, k: f32) -> Self { Self { $($f: self.$f * k),+ } }
        }
        impl Div<f32> for $t {
            type Output = Self;
            fn div(self, k: f32) -> Self { Self { $($f: self.$f / k),+ } }
        }
        impl Neg for $t {
            type Output = Self;
            fn neg(self) -> Self { Self { $($f: -self.$f),+ } }
        }
        impl AddAssign for $t {
            fn add_assign(&mut self, o: Self) { $(self.$f += o.$f;)+ }
        }
        impl SubAssign for $t {
            fn sub_assign(&mut self, o: Self) { $(self.$f -= o.$f;)+ }
        }
    };
}
vector_ops!(Vec2 { x, y });
vector_ops!(Vec3 { x, y, z });
vector_ops!(Vec4 { x, y, z, w });
