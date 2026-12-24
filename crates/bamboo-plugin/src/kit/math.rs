//! 向量，和坐标上常用的几步运算。 / Vectors, and the usual steps on coordinates.
use super::{block::Direction, id::Dimension};
use crate::abi::{BlockPos, Location, Velocity};
use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

/// 三维向量，能和速度、位置互换。 / A 3D vector, convertible to and from velocities.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Vec3 {
    /// 东。 / East.
    pub x: f64,
    /// 上。 / Up.
    pub y: f64,
    /// 南。 / South.
    pub z: f64,
}
impl Vec3 {
    /// 零向量。 / The zero vector.
    pub const ZERO: Self = Self::new(0., 0., 0.);
    /// 竖直向上一格。 / One block up.
    pub const UP: Self = Self::new(0., 1., 0.);

    /// 三个分量。 / From three components.
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }
    /// 视线方向，角度和游戏里一样：`yaw` 0 朝南，`pitch` 正的朝下。
    /// The look direction for in-game angles: yaw 0 faces south, positive pitch looks down.
    pub fn looking(yaw: f32, pitch: f32) -> Self {
        let (yaw, pitch) = (f64::from(yaw).to_radians(), f64::from(pitch).to_radians());
        Self::new(
            -yaw.sin() * pitch.cos(),
            -pitch.sin(),
            yaw.cos() * pitch.cos(),
        )
    }
    /// 朝这个方向看的 `(yaw, pitch)`。 / The `(yaw, pitch)` that looks this way.
    pub fn angles(self) -> (f32, f32) {
        let flat = self.x.hypot(self.z);
        let yaw = if flat == 0. {
            0.
        } else {
            (-self.x).atan2(self.z)
        };
        let pitch = (-self.y).atan2(flat);
        (yaw.to_degrees() as f32, pitch.to_degrees() as f32)
    }
    /// 点积。 / Dot product.
    pub fn dot(self, other: Self) -> f64 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }
    /// 叉积。 / Cross product.
    pub fn cross(self, other: Self) -> Self {
        Self::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }
    /// 长度的平方，比远近时不用开方。 / Squared length, enough to compare distances.
    pub fn length_squared(self) -> f64 {
        self.dot(self)
    }
    /// 长度。 / Length.
    pub fn length(self) -> f64 {
        self.length_squared().sqrt()
    }
    /// 同方向、长度 1；零向量还是零向量。 / Scaled to length 1; zero stays zero.
    pub fn unit(self) -> Self {
        match self.length() {
            0. => self,
            length => self / length,
        }
    }
    /// 去掉竖直分量。 / Without the vertical component.
    pub fn flat(self) -> Self {
        Self { y: 0., ..self }
    }
    /// 绕竖直轴顺时针转这么多度，和 `yaw` 变大的方向一致。
    /// Turned about the vertical axis by this many degrees, the way yaw grows.
    pub fn turned(self, degrees: f64) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self::new(
            self.x * cos - self.z * sin,
            self.y,
            self.x * sin + self.z * cos,
        )
    }
}
macro_rules! op {
    ($($name:ident $f:ident $op:tt, $assign:ident $g:ident;)*) => {$(
        impl $name for Vec3 {
            type Output = Self;
            fn $f(self, o: Self) -> Self {
                Self::new(self.x $op o.x, self.y $op o.y, self.z $op o.z)
            }
        }
        impl $assign for Vec3 {
            fn $g(&mut self, o: Self) {
                *self = *self $op o;
            }
        }
    )*};
}
op!(Add add +, AddAssign add_assign; Sub sub -, SubAssign sub_assign;);
impl Mul<f64> for Vec3 {
    type Output = Self;
    fn mul(self, by: f64) -> Self {
        Self::new(self.x * by, self.y * by, self.z * by)
    }
}
impl Div<f64> for Vec3 {
    type Output = Self;
    fn div(self, by: f64) -> Self {
        Self::new(self.x / by, self.y / by, self.z / by)
    }
}
impl Neg for Vec3 {
    type Output = Self;
    fn neg(self) -> Self {
        self * -1.
    }
}
impl From<Velocity> for Vec3 {
    fn from(v: Velocity) -> Self {
        Self::new(v.x, v.y, v.z)
    }
}
impl From<Vec3> for Velocity {
    fn from(v: Vec3) -> Self {
        Self {
            x: v.x,
            y: v.y,
            z: v.z,
        }
    }
}
impl From<[f64; 3]> for Vec3 {
    fn from([x, y, z]: [f64; 3]) -> Self {
        Self::new(x, y, z)
    }
}

impl Dimension {
    /// 这个维度里的一个位置。 / A position in this dimension.
    pub fn at(self, x: f64, y: f64, z: f64) -> Location {
        Location {
            dimension: self.handle(),
            x,
            y,
            z,
        }
    }
}

/// 位置上的运算。 / Steps on positions.
pub trait LocationExt {
    /// 坐标部分。 / The coordinates.
    fn vec(self) -> Vec3;
    /// 挪一段。 / Moved by a vector.
    fn plus(self, by: impl Into<Vec3>) -> Location;
    /// 相隔多远；不在一个维度没有。 / How far apart, `None` across dimensions.
    fn distance(self, other: Location) -> Option<f64>;
    /// 所在的方块。 / The block it is in.
    fn block(self) -> BlockPos;
    /// 所在的区块。 / The chunk it is in.
    fn chunk(self) -> [i32; 2];
    /// 所在的维度。 / The dimension it is in.
    fn dim(self) -> Dimension;
}
impl LocationExt for Location {
    fn vec(self) -> Vec3 {
        Vec3::new(self.x, self.y, self.z)
    }
    fn plus(self, by: impl Into<Vec3>) -> Location {
        let to = self.vec() + by.into();
        Location {
            x: to.x,
            y: to.y,
            z: to.z,
            ..self
        }
    }
    fn distance(self, other: Location) -> Option<f64> {
        (self.dimension == other.dimension).then(|| (self.vec() - other.vec()).length())
    }
    fn block(self) -> BlockPos {
        BlockPos {
            x: self.x.floor() as i32,
            y: self.y.floor() as i32,
            z: self.z.floor() as i32,
        }
    }
    fn chunk(self) -> [i32; 2] {
        self.block().chunk()
    }
    fn dim(self) -> Dimension {
        Dimension::from_handle(self.dimension).unwrap_or_default()
    }
}

/// 方块坐标上的运算。 / Steps on block coordinates.
pub trait BlockPosExt {
    /// 朝这个方向挪几格。 / Moved this many blocks in a direction.
    fn toward(self, way: Direction, blocks: i32) -> BlockPos;
    /// 挪几格。 / Moved by a number of blocks.
    fn plus(self, x: i32, y: i32, z: i32) -> BlockPos;
    /// 底面正中，人站上去的位置。 / The middle of the bottom face, where one stands.
    fn feet(self, dim: Dimension) -> Location;
    /// 正中心。 / The very middle.
    fn center(self, dim: Dimension) -> Location;
    /// 所在的区块。 / The chunk it is in.
    fn chunk(self) -> [i32; 2];
}
impl BlockPosExt for BlockPos {
    fn toward(self, way: Direction, blocks: i32) -> BlockPos {
        let [x, y, z] = way.step();
        self.plus(x * blocks, y * blocks, z * blocks)
    }
    fn plus(self, x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos {
            x: self.x + x,
            y: self.y + y,
            z: self.z + z,
        }
    }
    fn feet(self, dim: Dimension) -> Location {
        dim.at(
            f64::from(self.x) + 0.5,
            f64::from(self.y),
            f64::from(self.z) + 0.5,
        )
    }
    fn center(self, dim: Dimension) -> Location {
        self.feet(dim).plus([0., 0.5, 0.])
    }
    fn chunk(self) -> [i32; 2] {
        [self.x >> 4, self.z >> 4]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angles_and_vectors_agree_with_the_game() {
        let near = |a: Vec3, b: [f64; 3]| assert!((a - b.into()).length() < 1e-6, "{a:?} {b:?}");
        near(Vec3::looking(0., 0.), [0., 0., 1.]);
        near(Vec3::looking(90., 0.), [-1., 0., 0.]);
        near(Vec3::looking(0., 90.), [0., -1., 0.]);
        near(Vec3::looking(0., 0.).turned(90.), [-1., 0., 0.]);
        for (yaw, pitch) in [(30., -40.), (-170., 5.), (120., 89.)] {
            let (y, p) = (Vec3::looking(yaw, pitch) * 7.).angles();
            assert!((y - yaw).abs() < 1e-3 && (p - pitch).abs() < 1e-3);
        }
        near(Vec3::ZERO.unit(), [0., 0., 0.]);
        near(Vec3::new(1., 0., 0.).cross(Vec3::UP), [0., 0., 1.]);
    }
    #[test]
    fn negative_coordinates_round_down() {
        let at = Dimension::Nether.at(-0.5, 64.9, -16.1);
        let block = at.block();
        assert_eq!([block.x, block.y, block.z], [-1, 64, -17]);
        assert_eq!((at.chunk(), at.dim()), ([-1, -2], Dimension::Nether));
        assert_eq!(block.toward(Direction::West, 2).x, -3);
        assert_eq!(at.distance(Dimension::End.at(0., 0., 0.)), None);
        assert_eq!(at.distance(at.plus([3., 0., 4.])), Some(5.));
    }
}
