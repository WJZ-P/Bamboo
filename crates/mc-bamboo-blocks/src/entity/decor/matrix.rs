//! 16 个数的矩阵变换的分解：官方 `new Transformation(Matrix4fc)` 取平移、旋转和缩放时走
//! `MatrixUtil.svdDecompose`（`AᵀA` 做 5 轮雅可比特征值迭代得右旋转，再用三次吉文斯 QR
//! 得左旋转和缩放）。JOML 没开 FMA，乘加都是先乘后加；这里按官方的运算顺序一步步算，
//! 结果和官方逐位一致（`Math.hypot` 换平台可能差末位，转成单精度后几乎碰不到）。
//!
//!矩阵按 JOML 的命名存：`mCR` 是第 C 列第 R 行。
//!
//! Decomposing a 16-number matrix transformation: vanilla
//! `new Transformation(Matrix4fc)` goes through `MatrixUtil.svdDecompose` (five
//! Jacobi eigenvalue sweeps of `AᵀA` give the right rotation, three Givens QR steps
//! give the left rotation and the scale). JOML runs without FMA, so every
//! multiply-add multiplies first; this follows vanilla's operation order step by
//! step. Fields use JOML's naming: `mCR` is column C, row R.

use super::Transformation;

/// 官方 `MatrixUtil.svdDecompose` 和 `qrGivensQuat` 里的 `1.0E-6f` 门槛。
const EPSILON: f32 = 1.0e-6;

/// JOML 的 `Matrix3f`。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Mat3 {
    m00: f32,
    m01: f32,
    m02: f32,
    m10: f32,
    m11: f32,
    m12: f32,
    m20: f32,
    m21: f32,
    m22: f32,
}

impl Mat3 {
    /// `Matrix3f.mul(right)`：`this * right`，每项是 `m0r·r.mc0 + (m1r·r.mc1 + m2r·r.mc2)`。
    ///
    /// `Matrix3f.mul(right)`: `this * right`.
    fn mul(self, r: Self) -> Self {
        let a = self;
        Self {
            m00: a.m00 * r.m00 + (a.m10 * r.m01 + a.m20 * r.m02),
            m01: a.m01 * r.m00 + (a.m11 * r.m01 + a.m21 * r.m02),
            m02: a.m02 * r.m00 + (a.m12 * r.m01 + a.m22 * r.m02),
            m10: a.m00 * r.m10 + (a.m10 * r.m11 + a.m20 * r.m12),
            m11: a.m01 * r.m10 + (a.m11 * r.m11 + a.m21 * r.m12),
            m12: a.m02 * r.m10 + (a.m12 * r.m11 + a.m22 * r.m12),
            m20: a.m00 * r.m20 + (a.m10 * r.m21 + a.m20 * r.m22),
            m21: a.m01 * r.m20 + (a.m11 * r.m21 + a.m21 * r.m22),
            m22: a.m02 * r.m20 + (a.m12 * r.m21 + a.m22 * r.m22),
        }
    }

    fn transpose(self) -> Self {
        Self {
            m00: self.m00,
            m01: self.m10,
            m02: self.m20,
            m10: self.m01,
            m11: self.m11,
            m12: self.m21,
            m20: self.m02,
            m21: self.m12,
            m22: self.m22,
        }
    }

    /// `Matrix3f.rotate(Quaternionfc)`：先把四元数展开成旋转矩阵，再右乘（加法从左到右）。
    ///
    /// `Matrix3f.rotate(Quaternionfc)`: expand the quaternion, then multiply on the
    /// right, adding left to right.
    fn rotate(self, q: Quat) -> Self {
        let (w2, x2, y2, z2) = (q.w * q.w, q.x * q.x, q.y * q.y, q.z * q.z);
        let zw = q.z * q.w;
        let dzw = zw + zw;
        let xy = q.x * q.y;
        let dxy = xy + xy;
        let xz = q.x * q.z;
        let dxz = xz + xz;
        let yw = q.y * q.w;
        let dyw = yw + yw;
        let yz = q.y * q.z;
        let dyz = yz + yz;
        let xw = q.x * q.w;
        let dxw = xw + xw;
        let r00 = w2 + x2 - z2 - y2;
        let r01 = dxy + dzw;
        let r02 = dxz - dyw;
        let r10 = dxy - dzw;
        let r11 = y2 - z2 + w2 - x2;
        let r12 = dyz + dxw;
        let r20 = dyw + dxz;
        let r21 = dyz - dxw;
        let r22 = z2 - y2 - x2 + w2;
        let a = self;
        Self {
            m00: a.m00 * r00 + a.m10 * r01 + a.m20 * r02,
            m01: a.m01 * r00 + a.m11 * r01 + a.m21 * r02,
            m02: a.m02 * r00 + a.m12 * r01 + a.m22 * r02,
            m10: a.m00 * r10 + a.m10 * r11 + a.m20 * r12,
            m11: a.m01 * r10 + a.m11 * r11 + a.m21 * r12,
            m12: a.m02 * r10 + a.m12 * r11 + a.m22 * r12,
            m20: a.m00 * r20 + a.m10 * r21 + a.m20 * r22,
            m21: a.m01 * r20 + a.m11 * r21 + a.m21 * r22,
            m22: a.m02 * r20 + a.m12 * r21 + a.m22 * r22,
        }
    }
}

/// JOML 的 `Quaternionf`（`x y z w`）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Quat {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}

impl Quat {
    const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };

    /// `Quaternionf.mul(q)`：`this * q`。
    fn mul(self, q: Self) -> Self {
        let Self { x, y, z, w } = self;
        Self {
            x: w * q.x + (x * q.w + (y * q.z + -z * q.y)),
            y: w * q.y + (-x * q.z + (y * q.w + z * q.x)),
            z: w * q.z + (x * q.y + (-y * q.x + z * q.w)),
            w: w * q.w + (-x * q.x + (-y * q.y + -z * q.z)),
        }
    }

    fn normalize(self) -> Self {
        let [x, y, z, w] = super::normalize_quaternion([self.x, self.y, self.z, self.w]);
        Self { x, y, z, w }
    }

    fn conjugate(self) -> Self {
        Self {
            x: -self.x,
            y: -self.y,
            z: -self.z,
            w: self.w,
        }
    }

    fn array(self) -> [f32; 4] {
        [self.x, self.y, self.z, self.w]
    }
}

/// 官方 `GivensParameters`：半角的正弦和余弦。
#[derive(Debug, Clone, Copy)]
struct Givens {
    sin_half: f32,
    cos_half: f32,
}

impl Givens {
    /// `GivensParameters.fromUnnormalized`：`invsqrt = 1 / (float) sqrt(double)`。
    fn from_unnormalized(sin_half: f32, cos_half: f32) -> Self {
        let w = 1.0 / (f64::from(sin_half * sin_half + cos_half * cos_half).sqrt() as f32);
        Self {
            sin_half: w * sin_half,
            cos_half: w * cos_half,
        }
    }

    /// `GivensParameters.fromPositiveAngle`。
    fn from_positive_angle(angle: f32) -> Self {
        let half = angle / 2.0;
        let sin = mc_bamboo_core::jmath::sin(f64::from(half)) as f32;
        Self {
            sin_half: sin,
            cos_half: super::cos_from_sin(sin, half),
        }
    }

    fn inverse(self) -> Self {
        Self {
            sin_half: -self.sin_half,
            cos_half: self.cos_half,
        }
    }

    fn cos(self) -> f32 {
        self.cos_half * self.cos_half - self.sin_half * self.sin_half
    }

    fn sin(self) -> f32 {
        2.0 * self.sin_half * self.cos_half
    }

    fn quat_x(self) -> Quat {
        Quat {
            x: self.sin_half,
            y: 0.0,
            z: 0.0,
            w: self.cos_half,
        }
    }

    fn quat_y(self) -> Quat {
        Quat {
            x: 0.0,
            y: self.sin_half,
            z: 0.0,
            w: self.cos_half,
        }
    }

    fn quat_z(self) -> Quat {
        Quat {
            x: 0.0,
            y: 0.0,
            z: self.sin_half,
            w: self.cos_half,
        }
    }

    fn mat_x(self) -> Mat3 {
        let (cos, sin) = (self.cos(), self.sin());
        Mat3 {
            m00: 1.0,
            m01: 0.0,
            m02: 0.0,
            m10: 0.0,
            m11: cos,
            m12: sin,
            m20: 0.0,
            m21: -sin,
            m22: cos,
        }
    }

    fn mat_y(self) -> Mat3 {
        let (cos, sin) = (self.cos(), self.sin());
        Mat3 {
            m00: cos,
            m01: 0.0,
            m02: -sin,
            m10: 0.0,
            m11: 1.0,
            m12: 0.0,
            m20: sin,
            m21: 0.0,
            m22: cos,
        }
    }

    fn mat_z(self) -> Mat3 {
        let (cos, sin) = (self.cos(), self.sin());
        Mat3 {
            m00: cos,
            m01: sin,
            m02: 0.0,
            m10: -sin,
            m11: cos,
            m12: 0.0,
            m20: 0.0,
            m21: 0.0,
            m22: 1.0,
        }
    }
}

/// `MatrixUtil.G`：`3 + 2·√2`。
fn g() -> f32 {
    3.0 + 2.0 * (f64::from(2.0_f32).sqrt() as f32)
}

/// `MatrixUtil.approxGivensQuat`：`G·sh² < ch²` 才用近似值，否则（含 `NaN`）取 π/4。
fn approx_givens(a11: f32, a12: f32, a22: f32) -> Givens {
    let ch = 2.0 * (a11 - a22);
    let sh = a12;
    if g() * sh * sh < ch * ch {
        Givens::from_unnormalized(sh, ch)
    } else {
        // `0.7853982f` 就是单精度的 π/4。
        Givens::from_positive_angle(std::f32::consts::FRAC_PI_4)
    }
}

/// `MatrixUtil.qrGivensQuat`。
fn qr_givens(a1: f32, a2: f32) -> Givens {
    let p = f64::from(a1).hypot(f64::from(a2)) as f32;
    let mut sh = if p > EPSILON { a2 } else { 0.0 };
    // JOML `Math.max(a, b)`：`a > b ? a : b`。
    let mut ch = a1.abs() + if p > EPSILON { p } else { EPSILON };
    if a1 < 0.0 {
        std::mem::swap(&mut sh, &mut ch);
    }
    Givens::from_unnormalized(sh, ch)
}

/// `MatrixUtil.similarityTransform`：`B ← Mᵀ · (B · M)`。
fn similarity(b: Mat3, m: Mat3) -> Mat3 {
    m.transpose().mul(b.mul(m))
}

/// `MatrixUtil.stepJacobi`：依次消掉 (0,1)、(0,2)、(1,2) 三对非对角项。
fn step_jacobi(b: &mut Mat3, q: &mut Quat) {
    if b.m01 * b.m01 + b.m10 * b.m10 > EPSILON {
        let givens = approx_givens(b.m00, 0.5 * (b.m01 + b.m10), b.m11);
        *q = q.mul(givens.quat_z());
        *b = similarity(*b, givens.mat_z());
    }
    if b.m02 * b.m02 + b.m20 * b.m20 > EPSILON {
        let givens = approx_givens(b.m00, 0.5 * (b.m02 + b.m20), b.m22).inverse();
        *q = q.mul(givens.quat_y());
        *b = similarity(*b, givens.mat_y());
    }
    if b.m12 * b.m12 + b.m21 * b.m21 > EPSILON {
        let givens = approx_givens(b.m11, 0.5 * (b.m12 + b.m21), b.m22);
        *q = q.mul(givens.quat_x());
        *b = similarity(*b, givens.mat_x());
    }
}

/// `MatrixUtil.svdDecompose(Matrix3f, …)`：返回 `(左旋转, 缩放, 右旋转)`。
fn svd(a: Mat3) -> (Quat, [f32; 3], Quat) {
    // `eigenvalueJacobi(AᵀA, 5, right)`，最后归一化。
    let mut b = a.transpose().mul(a);
    let mut right = Quat::IDENTITY;
    for _ in 0..5 {
        step_jacobi(&mut b, &mut right);
    }
    let right = right.normalize();
    // `(double) m < 1.0E-6`：`NaN` 不算小。
    let small_first = f64::from(b.m00) < 1.0e-6;
    let small_second = f64::from(b.m11) < 1.0e-6;
    let m = a.rotate(right);

    let givens = if small_first {
        qr_givens(m.m11, -m.m10)
    } else {
        qr_givens(m.m00, m.m01)
    };
    let mut left = Quat::IDENTITY.mul(givens.quat_z());
    let m1 = givens.mat_z().transpose().mul(m);

    let givens = if small_first {
        qr_givens(m1.m22, -m1.m20)
    } else {
        qr_givens(m1.m00, m1.m02)
    }
    .inverse();
    left = left.mul(givens.quat_y());
    let m2 = givens.mat_y().transpose().mul(m1);

    let givens = if small_second {
        qr_givens(m2.m22, -m2.m21)
    } else {
        qr_givens(m2.m11, m2.m12)
    };
    left = left.mul(givens.quat_x());
    let m3 = givens.mat_x().transpose().mul(m2);

    (left, [m3.m00, m3.m11, m3.m22], right.conjugate())
}

/// `new Transformation(matrix)` 再取四项：`ExtraCodecs.MATRIX4F` 按行读 16 个数
/// （第 `i` 个是第 `i >> 2` 行第 `i & 3` 列），左上 3×3 和平移都先乘 `1 / m33`。
///
/// `new Transformation(matrix)` decomposed: `ExtraCodecs.MATRIX4F` reads the 16
/// numbers row by row; the upper-left 3×3 and the translation are both scaled by
/// `1 / m33` first.
pub(crate) fn decompose(values: [f32; 16]) -> Transformation {
    let at = |row: usize, column: usize| values[row * 4 + column];
    let w = 1.0 / at(3, 3);
    let a = Mat3 {
        m00: at(0, 0) * w,
        m01: at(1, 0) * w,
        m02: at(2, 0) * w,
        m10: at(0, 1) * w,
        m11: at(1, 1) * w,
        m12: at(2, 1) * w,
        m20: at(0, 2) * w,
        m21: at(1, 2) * w,
        m22: at(2, 2) * w,
    };
    let (left, scale, right) = svd(a);
    Transformation {
        translation: [at(0, 3) * w, at(1, 3) * w, at(2, 3) * w],
        left_rotation: left.array(),
        scale,
        right_rotation: right.array(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_major(rows: [[f32; 4]; 4]) -> [f32; 16] {
        let mut out = [0.0; 16];
        for (r, row) in rows.iter().enumerate() {
            out[r * 4..r * 4 + 4].copy_from_slice(row);
        }
        out
    }

    #[test]
    fn identity_decomposes_to_identity() {
        let t = decompose(row_major([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]));
        assert_eq!(t, Transformation::IDENTITY);
    }

    #[test]
    fn scale_and_translation_come_out_with_the_homogeneous_weight() {
        let t = decompose(row_major([
            [4.0, 0.0, 0.0, 2.0],
            [0.0, 6.0, 0.0, 4.0],
            [0.0, 0.0, 8.0, 6.0],
            [0.0, 0.0, 0.0, 2.0],
        ]));
        assert_eq!(t.translation, [1.0, 2.0, 3.0]);
        assert_eq!(t.scale, [2.0, 3.0, 4.0]);
        assert_eq!(t.left_rotation, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(t.right_rotation, [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_rotation_about_y_recomposes() {
        // 绕 y 轴转 90°：分解出来的左右旋转合起来还是这一转，缩放是 1。
        let t = decompose(row_major([
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]));
        for value in t.scale {
            assert!((value.abs() - 1.0).abs() < 1e-5, "{t:?}");
        }
        let left = Quat {
            x: t.left_rotation[0],
            y: t.left_rotation[1],
            z: t.left_rotation[2],
            w: t.left_rotation[3],
        };
        let right = Quat {
            x: t.right_rotation[0],
            y: t.right_rotation[1],
            z: t.right_rotation[2],
            w: t.right_rotation[3],
        };
        let identity = Mat3 {
            m00: 1.0,
            m01: 0.0,
            m02: 0.0,
            m10: 0.0,
            m11: 1.0,
            m12: 0.0,
            m20: 0.0,
            m21: 0.0,
            m22: 1.0,
        };
        let scale = Mat3 {
            m00: t.scale[0],
            m11: t.scale[1],
            m22: t.scale[2],
            ..identity
        };
        let product = identity.rotate(left).mul(scale).rotate(right);
        assert!((product.m20 - 1.0).abs() < 1e-5, "{product:?}");
        assert!((product.m02 + 1.0).abs() < 1e-5, "{product:?}");
        assert!((product.m11 - 1.0).abs() < 1e-5, "{product:?}");
    }
}
