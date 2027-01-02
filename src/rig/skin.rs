use super::*;
use crate::mesh::Mesh;
use glam::{Mat3, Vec4};
#[derive(Clone, Copy, Default, Serialize, Deserialize, JsonSchema, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Method {
    #[default]
    Linear,
    DualQuaternion,
    Centers,
}

pub(super) fn centers(
    method: Method,
    parts: &Objects,
    fields: &BTreeMap<String, Vec<Row>>,
) -> BTreeMap<String, Vec<Vec3>> {
    if method != Method::Centers {
        return BTreeMap::new();
    }
    fields
        .iter()
        .map(|(name, rows)| (name.clone(), integrate(&parts[name], rows)))
        .collect()
}
fn integrate(mesh: &Mesh, rows: &[Row]) -> Vec<Vec3> {
    let mut pairs = BTreeMap::<(usize, usize), Vec<(Vec3, f32, f32, f32)>>::new();
    for face in &mesh.f {
        let [a, b, c] = face.map(|v| mesh.p[v as usize]);
        let area = (b - a).cross(c - a).length();
        let mut weights = BTreeMap::new();
        for &v in face {
            for &(j, w) in &rows[v as usize] {
                *weights.entry(j).or_insert(0.) += w / 3.;
            }
        }
        for (&i, &u) in &weights {
            for (&j, &v) in weights.range((i + 1)..) {
                pairs
                    .entry((i, j))
                    .or_default()
                    .push(((a + b + c) / 3., area * u * v, u, v));
            }
        }
    }
    rows.iter()
        .enumerate()
        .map(|(idx, row)| {
            let mut total = 0.;
            let mut sum = Vec3::ZERO;
            for &(i, x) in row {
                for &(j, y) in row {
                    if i >= j {
                        continue;
                    }
                    if let Some(samples) = pairs.get(&(i, j)) {
                        for &(p, area, u, v) in samples {
                            let ratio = (x * v - y * u) / 0.1;
                            let w = area * x * y * (-ratio * ratio).exp();
                            sum += p * w;
                            total += w;
                        }
                    }
                }
            }
            if total > 0. { sum / total } else { mesh.p[idx] }
        })
        .collect()
}
pub(super) struct Palette<'a> {
    pub(super) transforms: &'a [Affine3A],
    rotations: Vec<Quat>,
}
impl<'a> Palette<'a> {
    fn new(transforms: &'a [Affine3A]) -> Self {
        let rotations = transforms
            .iter()
            .map(|m| Quat::from_mat3a(&m.matrix3).normalize())
            .collect();
        Self {
            transforms,
            rotations,
        }
    }
    pub(super) fn blend(&self, row: &Row, method: Method, center: Vec3) -> Result<Affine3A> {
        if row.len() == 1 {
            return Ok(self.transforms[row[0].0]);
        }
        let mut linear = Mat3::ZERO;
        let mut translate = Vec3::ZERO;
        let mut real = Vec4::ZERO;
        let mut dual = Vec4::ZERO;
        let anchor = self.rotations[row[0].0];
        for &(j, w) in row {
            let m = self.transforms[j];
            let t = Vec3::from(m.translation);
            linear += Mat3::from(m.matrix3) * w;
            translate += t * w;
            if method != Method::Linear {
                let q = self.rotations[j];
                let signed = if q.dot(anchor) < 0. { -w } else { w };
                real += Vec4::from(q) * signed;
                dual += Vec4::from(Quat::from_xyzw(t.x, t.y, t.z, 0.) * q) * signed;
            }
        }
        if method == Method::Linear {
            return Ok(Affine3A::from_mat3_translation(linear, translate));
        }
        let length = real.length();
        ensure!(length > 1e-7, "singular quaternion blend");
        let q = Quat::from_vec4(real / length);
        if method == Method::Centers {
            translate += linear * center - q * center;
        } else {
            translate = (Quat::from_vec4(dual / length) * q.conjugate()).xyz();
        }
        Ok(Affine3A::from_rotation_translation(q, translate))
    }
}
impl Rig {
    pub(super) fn deform(
        &self,
        parts: &Objects,
        pose: &Pose,
        mut output: Option<&mut Vec<f32>>,
    ) -> Result<Objects> {
        let transforms = self.transforms(pose);
        let palette = Palette::new(&transforms);
        let mut posed = parts.clone();
        for (name, m) in &mut posed {
            let mut frames = Vec::new();
            for (i, (p, row)) in m.p.iter_mut().zip(&self.fields[name]).enumerate() {
                let center = self.centers.get(name).map_or(Vec3::ZERO, |c| c[i]);
                let frame = palette.blend(row, self.data.recipe.skinning, center)?;
                *p = frame.transform_point3(*p);
                if output.is_some() {
                    frames.push(frame)
                }
            }
            self.correct(pose, parts, name, m, &palette)?;
            ensure!(
                m.p.iter().all(|p| p.is_finite()),
                "nonfinite point in {name}"
            );
            if let Some(out) = output.as_deref_mut() {
                let orig = parts[name].normals();
                let normals = m.normals();
                for (i, frame) in frames.into_iter().enumerate() {
                    let mut basis = Mat3::from(frame.matrix3);
                    let from = (basis * orig[i]).normalize_or_zero();
                    if from.is_normalized() && normals[i].is_normalized() {
                        basis = Mat3::from_quat(Quat::from_rotation_arc(from, normals[i])) * basis;
                    }
                    out.extend(basis.to_cols_array());
                    out.extend(m.p[i].to_array());
                }
            }
        }
        Ok(posed)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn twist() {
        let t = [
            Affine3A::IDENTITY,
            Affine3A::from_rotation_translation(Quat::from_rotation_x(2.8), Vec3::X * 12.),
        ];
        let p = Palette::new(&t);
        let row = vec![(0, 0.5), (1, 0.5)];
        for m in [Method::Linear, Method::Centers, Method::DualQuaternion] {
            let v = p
                .blend(&row, m, Vec3::ZERO)
                .unwrap()
                .transform_point3(Vec3::Y);
            assert!((v.x - 6.).abs() < 1e-5);
            let r = (v - Vec3::X * 6.).length();
            if m == Method::Linear {
                assert!(r < 0.2)
            } else {
                assert!((r - 1.).abs() < 1e-5)
            }
        }
    }
}
