use super::*;
use crate::crossings;
use glam::DVec3;
use std::collections::BTreeSet;

pub(super) fn longer(before: &Value, after: &Value) -> bool {
    let length = before.as_f64().unwrap();
    after.as_f64().unwrap() > length + 0.001 + length * 1e-5
}
pub(super) fn worse_contact(before: &Value, after: &Value) -> bool {
    after["object_pairs"].as_u64() > before["object_pairs"].as_u64()
        || longer(&before["length_mm"], &after["length_mm"])
        || after["pair_lengths"]
            .as_object()
            .unwrap()
            .iter()
            .any(|(name, length)| {
                before["pair_lengths"]
                    .get(name)
                    .is_none_or(|old| longer(old, length))
            })
}
fn stretch([a, b, c]: [DVec3; 3], [p, q, r]: [DVec3; 3]) -> Option<[f64; 2]> {
    let u = b - a;
    let v = c - a;
    let x = q - p;
    let y = r - p;
    let unit = u.try_normalize()?;
    let h = unit.cross(v).length();
    if h <= 1e-12 {
        return None;
    }
    let first = x / u.length();
    let second = (y - first * unit.dot(v)) / h;
    let sum = first.length_squared() + second.length_squared();
    let product = first.cross(second).length();
    let hi = ((sum + (sum * sum - 4. * product * product).max(0.).sqrt()) * 0.5).sqrt();
    Some([if hi == 0. { 0. } else { product / hi }, hi])
}
impl Rig {
    pub(super) fn measure(
        &self,
        parts: &Objects,
        poses: &Poses,
        names: &BTreeSet<&str>,
        limit: usize,
    ) -> Result<Value> {
        let mut rest = BTreeMap::new();
        for &name in names {
            let (count, _, length) = crossings::Guard::new(&parts[name], 0.).self_hits();
            rest.insert(name, (count, length));
        }
        let contacts = |data: &Objects| {
            self.data
                .recipe
                .contacts
                .iter()
                .map(|c| {
                    let mut report =
                        crossings::crossings(data, &c.objects, &c.against, usize::MAX)?;
                    let pairs = report["pairs"].as_array_mut().context("crossing pairs")?;
                    let lengths = pairs
                        .iter()
                        .map(|p| {
                            (
                                json!([p["object"], p["against"]]).to_string(),
                                p["length_mm"].clone(),
                            )
                        })
                        .collect::<BTreeMap<_, _>>();
                    pairs.truncate(limit);
                    report["pair_lengths"] = json!(lengths);
                    Ok(report)
                })
                .collect::<Result<Vec<_>>>()
        };
        let mut results = BTreeMap::new();
        for (pose, rotations) in poses {
            let posed = self.deform(parts, rotations, None)?;
            let mut errors = Vec::new();
            let mut hits = Vec::new();
            let mut skipped = 0;
            let mut collapsed = 0;
            let mut compression = 0f64;
            let mut extension = 0f64;
            let mut worst = 0f64;
            let mut sum = 0.;
            let mut total = 0.;
            for &name in names {
                let m = &parts[name];
                let p = &posed[name];
                let (count, point, length) = crossings::Guard::new(p, 0.).self_hits();
                if count > 0 || rest[name].0 > 0 {
                    hits.push(json!({"object":name,"pairs":count,"length_mm":length,"sample_mm":point,"rest_pairs":rest[name].0,"rest_length_mm":rest[name].1}));
                }
                let mut peak = 0.;
                let mut finding = None;
                for (i, face) in m.f.iter().enumerate() {
                    let orig = face.map(|v| m.p[v as usize].as_dvec3());
                    let def = face.map(|v| p.p[v as usize].as_dvec3());
                    let Some([lo, hi]) = stretch(orig, def) else {
                        skipped += 1;
                        continue;
                    };
                    compression = compression.max(1. - lo);
                    extension = extension.max(hi - 1.);
                    if lo < 1e-5 {
                        collapsed += 1;
                    }
                    let strain = (hi - 1.).abs().max((1. - lo).abs());
                    let [a, b, c] = orig;
                    let area = (b - a).cross(c - a).length() * 0.5;
                    sum += area * strain * strain;
                    total += area;
                    if strain > peak {
                        peak = strain;
                        finding = Some((
                            i,
                            lo,
                            hi,
                            (a + b + c) / 3.,
                            a.distance(b).max(a.distance(c)).max(b.distance(c)),
                        ));
                    }
                }
                worst = worst.max(peak);
                if let Some((i, lo, hi, center, radius)) = finding
                    && peak > 1e-5
                {
                    errors.push((peak, name, i, lo, hi, center, radius));
                }
            }
            errors.sort_by(|a, b| b.0.total_cmp(&a.0));
            let findings=errors.into_iter().take(limit).map(|(strain,name,i,lo,hi,center,radius)|{
                let face=parts[name].f[i];
                let weights=face.map(|v|self.named(&self.fields[name][v as usize]));
                json!({"object":name,"triangle":i,"strain":strain,"principal_stretches":[lo,hi],"weights":weights,
                "selection":{"object":name,"center_mm":center,"radius_mm":radius}})
            }).collect::<Vec<_>>();
            ensure!(total > 0., "no measurable rest triangles");
            results.insert(pose,json!({"driven":self.driven(rotations),"max_compression":compression,"max_extension":extension,"probes":self.probes(parts,&posed),"attachments":self.attachments(parts,&posed,rotations)?,"peak_strain":worst,"rms_strain":(sum/total).sqrt(),"collapsed":collapsed,"degenerate_rest":skipped,"findings":findings,"self_intersections":hits,"contacts":contacts(&posed)?}));
        }
        Ok(
            json!({"poses":results,"rest_contacts":contacts(parts)?,"skinning":self.data.recipe.skinning,"scope":"Rest material slabs with centroid caps and projected section area. Open or unmatched sections yield null. Principal stretches on selected parts. Transverse self crossings and declared contact pairs only. No coplanar or containment checks."}),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn principal_lengths() {
        let base = [DVec3::ZERO, DVec3::X, DVec3::Y];
        assert_eq!(
            stretch(base, [DVec3::Y, DVec3::Y + DVec3::Z, DVec3::Y + DVec3::X]),
            Some([1., 1.])
        );
        assert_eq!(
            stretch(base, [DVec3::ZERO, 2. * DVec3::X, DVec3::Y * 0.5]),
            Some([0.5, 2.])
        );
        assert_eq!(stretch(base, [DVec3::ZERO; 3]), Some([0., 0.]));
    }
}
