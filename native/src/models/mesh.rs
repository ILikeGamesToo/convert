// SPDX-License-Identifier: GPL-2.0-or-later

//! Shared triangle-mesh representation and transform helpers for the 3D model
//! formats. Every reader produces this mesh in Y-up coordinates, and every
//! writer consumes it.

pub(crate) type Vec3 = [f32; 3];
/// A 4x4 transform stored column-major: `m[column][row]`.
pub(crate) type Mat4 = [[f32; 4]; 4];

#[derive(Clone, Debug, Default)]
pub(crate) struct Mesh {
    pub positions: Vec<Vec3>,
    /// Empty, or one normal per position.
    pub normals: Vec<Vec3>,
    /// Empty, or one RGBA colour per position.
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<[u32; 3]>,
}

impl Mesh {
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    /// Appends `other` transformed by `transform`, keeping normals and colours
    /// only while every part has them.
    pub fn append(&mut self, other: &Mesh, transform: &Mat4) {
        if other.positions.is_empty() {
            return;
        }
        let base = self.positions.len() as u32;
        let self_has_normals =
            !self.positions.is_empty() && self.normals.len() == self.positions.len();
        let other_has_normals = other.normals.len() == other.positions.len();
        let self_has_colors =
            !self.positions.is_empty() && self.colors.len() == self.positions.len();
        let other_has_colors = other.colors.len() == other.positions.len();

        let new_normals = if self.positions.is_empty() {
            other_has_normals.then(|| {
                other
                    .normals
                    .iter()
                    .map(|normal| transform_normal(transform, *normal))
                    .collect::<Vec<_>>()
            })
        } else if self_has_normals && other_has_normals {
            Some(
                other
                    .normals
                    .iter()
                    .map(|normal| transform_normal(transform, *normal))
                    .collect::<Vec<_>>(),
            )
        } else {
            None
        };
        let new_colors = if self.positions.is_empty() {
            other_has_colors.then(|| other.colors.clone())
        } else if self_has_colors && other_has_colors {
            Some(other.colors.clone())
        } else {
            None
        };

        self.positions.extend(
            other
                .positions
                .iter()
                .map(|position| transform_point(transform, *position)),
        );
        match new_normals {
            Some(normals) => self.normals.extend(normals),
            None => self.normals.clear(),
        }
        match new_colors {
            Some(colors) => self.colors.extend(colors),
            None => self.colors.clear(),
        }
        self.indices.extend(
            other
                .indices
                .iter()
                .map(|[a, b, c]| [a + base, b + base, c + base]),
        );
    }

    pub fn transform(&mut self, transform: &Mat4) {
        for position in &mut self.positions {
            *position = transform_point(transform, *position);
        }
        if self.normals.len() == self.positions.len() {
            for normal in &mut self.normals {
                *normal = transform_normal(transform, *normal);
            }
        }
    }

    /// Computes smooth vertex normals when the source did not carry any.
    pub fn ensure_normals(&mut self) {
        if self.normals.len() == self.positions.len() {
            return;
        }
        let mut normals = vec![[0.0_f32; 3]; self.positions.len()];
        for &[a, b, c] in &self.indices {
            let (Some(pa), Some(pb), Some(pc)) = (
                self.positions.get(a as usize),
                self.positions.get(b as usize),
                self.positions.get(c as usize),
            ) else {
                continue;
            };
            let normal = cross(sub(*pb, *pa), sub(*pc, *pa));
            for index in [a, b, c] {
                let slot = &mut normals[index as usize];
                slot[0] += normal[0];
                slot[1] += normal[1];
                slot[2] += normal[2];
            }
        }
        for normal in &mut normals {
            *normal = normalize(*normal).unwrap_or([0.0, 0.0, 1.0]);
        }
        self.normals = normals;
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let first = *self.positions.first()?;
        let mut min = first;
        let mut max = first;
        for position in &self.positions[1..] {
            for axis in 0..3 {
                min[axis] = min[axis].min(position[axis]);
                max[axis] = max[axis].max(position[axis]);
            }
        }
        Some((min, max))
    }
}

pub(crate) fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(crate) fn normalize(v: Vec3) -> Option<Vec3> {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if length <= f32::EPSILON || !length.is_finite() {
        return None;
    }
    Some([v[0] / length, v[1] / length, v[2] / length])
}

pub(crate) fn face_normal(a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    normalize(cross(sub(b, a), sub(c, a))).unwrap_or([0.0, 0.0, 1.0])
}

pub(crate) fn identity() -> Mat4 {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

pub(crate) fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [[0.0_f32; 4]; 4];
    for (column, out_column) in out.iter_mut().enumerate() {
        for (row, value) in out_column.iter_mut().enumerate() {
            *value = (0..4).map(|k| a[k][row] * b[column][k]).sum();
        }
    }
    out
}

pub(crate) fn translation(t: Vec3) -> Mat4 {
    let mut m = identity();
    m[3][0] = t[0];
    m[3][1] = t[1];
    m[3][2] = t[2];
    m
}

pub(crate) fn scaling(s: Vec3) -> Mat4 {
    let mut m = identity();
    m[0][0] = s[0];
    m[1][1] = s[1];
    m[2][2] = s[2];
    m
}

fn sin_cos_degrees(degrees: f32) -> (f32, f32) {
    let (mut sin, mut cos) = degrees.to_radians().sin_cos();
    if sin.abs() < 1e-6 {
        sin = 0.0;
    } else if (sin.abs() - 1.0).abs() < 1e-6 {
        sin = sin.signum();
    }
    if cos.abs() < 1e-6 {
        cos = 0.0;
    } else if (cos.abs() - 1.0).abs() < 1e-6 {
        cos = cos.signum();
    }
    (sin, cos)
}

pub(crate) fn rotation_x(degrees: f32) -> Mat4 {
    let (sin, cos) = sin_cos_degrees(degrees);
    let mut m = identity();
    m[1][1] = cos;
    m[1][2] = sin;
    m[2][1] = -sin;
    m[2][2] = cos;
    m
}

pub(crate) fn rotation_y(degrees: f32) -> Mat4 {
    let (sin, cos) = sin_cos_degrees(degrees);
    let mut m = identity();
    m[0][0] = cos;
    m[0][2] = -sin;
    m[2][0] = sin;
    m[2][2] = cos;
    m
}

pub(crate) fn rotation_z(degrees: f32) -> Mat4 {
    let (sin, cos) = sin_cos_degrees(degrees);
    let mut m = identity();
    m[0][0] = cos;
    m[0][1] = sin;
    m[1][0] = -sin;
    m[1][1] = cos;
    m
}

pub(crate) fn rotation_axis(axis: Vec3, degrees: f32) -> Mat4 {
    let Some(axis) = normalize(axis) else {
        return identity();
    };
    let (sin, cos) = degrees.to_radians().sin_cos();
    let one_minus_cos = 1.0 - cos;
    let [x, y, z] = axis;
    let rows = [
        [
            cos + x * x * one_minus_cos,
            x * y * one_minus_cos - z * sin,
            x * z * one_minus_cos + y * sin,
        ],
        [
            y * x * one_minus_cos + z * sin,
            cos + y * y * one_minus_cos,
            y * z * one_minus_cos - x * sin,
        ],
        [
            z * x * one_minus_cos - y * sin,
            z * y * one_minus_cos + x * sin,
            cos + z * z * one_minus_cos,
        ],
    ];
    let mut m = identity();
    for (column, out_column) in m.iter_mut().enumerate().take(3) {
        for (row, value) in out_column.iter_mut().enumerate().take(3) {
            *value = rows[row][column];
        }
    }
    m
}

pub(crate) fn euler_xyz(degrees: Vec3) -> Mat4 {
    mul(
        &mul(&rotation_x(degrees[0]), &rotation_y(degrees[1])),
        &rotation_z(degrees[2]),
    )
}

pub(crate) fn euler_order(degrees: Vec3, order: i32) -> Mat4 {
    let [x, y, z] = degrees;
    let rx = rotation_x(x);
    let ry = rotation_y(y);
    let rz = rotation_z(z);
    match order {
        1 => mul(&mul(&rx, &rz), &ry),
        2 => mul(&mul(&ry, &rz), &rx),
        3 => mul(&mul(&ry, &rx), &rz),
        4 => mul(&mul(&rz, &rx), &ry),
        5 => mul(&mul(&rz, &ry), &rx),
        _ => mul(&mul(&rx, &ry), &rz),
    }
}

/// Parses the 12-number 3MF transform, which is row-vector convention.
pub(crate) fn from_3mf_transform(values: &[f32]) -> Mat4 {
    if values.len() < 12 {
        return identity();
    }
    [
        [values[0], values[1], values[2], 0.0],
        [values[3], values[4], values[5], 0.0],
        [values[6], values[7], values[8], 0.0],
        [values[9], values[10], values[11], 1.0],
    ]
}

/// Parses the 16-number COLLADA matrix, which is row-major with column
/// vectors.
pub(crate) fn from_collada_matrix(values: &[f32]) -> Mat4 {
    if values.len() < 16 {
        return identity();
    }
    [
        [values[0], values[4], values[8], values[12]],
        [values[1], values[5], values[9], values[13]],
        [values[2], values[6], values[10], values[14]],
        [values[3], values[7], values[11], values[15]],
    ]
}

pub(crate) fn transform_point(m: &Mat4, p: Vec3) -> Vec3 {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

pub(crate) fn transform_normal(m: &Mat4, n: Vec3) -> Vec3 {
    // The normal matrix is the cofactor matrix divided by the determinant.
    let a = [
        [m[0][0], m[1][0], m[2][0]],
        [m[0][1], m[1][1], m[2][1]],
        [m[0][2], m[1][2], m[2][2]],
    ];
    let cofactor = [
        [
            a[1][1] * a[2][2] - a[1][2] * a[2][1],
            a[1][2] * a[2][0] - a[1][0] * a[2][2],
            a[1][0] * a[2][1] - a[1][1] * a[2][0],
        ],
        [
            a[0][2] * a[2][1] - a[0][1] * a[2][2],
            a[0][0] * a[2][2] - a[0][2] * a[2][0],
            a[0][1] * a[2][0] - a[0][0] * a[2][1],
        ],
        [
            a[0][1] * a[1][2] - a[0][2] * a[1][1],
            a[0][2] * a[1][0] - a[0][0] * a[1][2],
            a[0][0] * a[1][1] - a[0][1] * a[1][0],
        ],
    ];
    let determinant =
        a[0][0] * cofactor[0][0] + a[0][1] * cofactor[0][1] + a[0][2] * cofactor[0][2];
    let transformed = if determinant.abs() > 1e-12 {
        [
            (cofactor[0][0] * n[0] + cofactor[0][1] * n[1] + cofactor[0][2] * n[2]) / determinant,
            (cofactor[1][0] * n[0] + cofactor[1][1] * n[1] + cofactor[1][2] * n[2]) / determinant,
            (cofactor[2][0] * n[0] + cofactor[2][1] * n[1] + cofactor[2][2] * n[2]) / determinant,
        ]
    } else {
        [
            a[0][0] * n[0] + a[0][1] * n[1] + a[0][2] * n[2],
            a[1][0] * n[0] + a[1][1] * n[1] + a[1][2] * n[2],
            a[2][0] * n[0] + a[2][1] * n[1] + a[2][2] * n[2],
        ]
    };
    normalize(transformed).unwrap_or(n)
}

/// STL and 3MF are Z-up; the internal mesh is Y-up.
pub(crate) fn z_up_to_y_up() -> Mat4 {
    rotation_x(-90.0)
}

/// The inverse of [`z_up_to_y_up`], for STL output.
pub(crate) fn y_up_to_z_up() -> Mat4 {
    rotation_x(90.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn z_up_rotation_maps_axes() {
        let p = transform_point(&z_up_to_y_up(), [1.0, 2.0, 3.0]);
        assert!((p[0] - 1.0).abs() < 1e-6);
        assert!((p[1] - 3.0).abs() < 1e-6);
        assert!((p[2] + 2.0).abs() < 1e-6);
        let back = transform_point(&y_up_to_z_up(), p);
        assert!((back[0] - 1.0).abs() < 1e-6);
        assert!((back[1] - 2.0).abs() < 1e-6);
        assert!((back[2] - 3.0).abs() < 1e-6);
    }

    #[test]
    fn transform_normal_handles_non_uniform_scale() {
        let m = scaling([2.0, 1.0, 1.0]);
        let n = transform_normal(&m, [1.0, 1.0, 0.0]);
        let expected = 1.0 / 5.0_f32.sqrt();
        assert!((n[0] - expected).abs() < 1e-6);
        assert!((n[1] - 2.0 * expected).abs() < 1e-6);
        assert!(n[2].abs() < 1e-6);
    }
}
