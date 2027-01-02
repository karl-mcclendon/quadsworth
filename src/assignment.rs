use super::{Layer, Mesh, Objects, Streams, matches};
use crate::{regions, uv};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::Deserialize;
use std::{collections::BTreeMap, path::PathBuf};

#[derive(schemars::JsonSchema, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Region {
    pub pin: Option<PathBuf>,
    #[schemars(with = "Option<[f32; 3]>")]
    pub center_mm: Option<Vec3>,
    #[schemars(with = "Option<[f32; 3]>")]
    pub radii_mm: Option<Vec3>,
    #[schemars(with = "Option<[f32; 3]>")]
    color_min: Option<Vec3>,
    #[schemars(with = "Option<[f32; 3]>")]
    color_max: Option<Vec3>,
    mask_min: Option<f32>,
    #[serde(skip)]
    pub anchor: Option<regions::Region>,
}
impl Region {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.pin.is_none() || self.center_mm.is_none(),
            "choose either a pin or center_mm"
        );
        if self.pin.is_none() {
            ensure!(
                self.center_mm.is_some() == self.radii_mm.is_some(),
                "center_mm and radii_mm must be supplied together"
            );
        }
        ensure!(
            self.pin.is_some()
                || self.center_mm.is_some()
                || self.mask_min.is_some()
                || self.color_min.is_some()
                || self.color_max.is_some(),
            "empty material region"
        );
        ensure!(
            self.center_mm.is_none_or(Vec3::is_finite)
                && self
                    .radii_mm
                    .is_none_or(|r| r.is_finite() && r.min_element() > 0.),
            "invalid material region dimensions"
        );
        let lo = self.color_min.unwrap_or(Vec3::ZERO);
        let hi = self.color_max.unwrap_or(Vec3::ONE);
        ensure!(
            lo.min_element() >= 0.
                && hi.max_element() <= 1.
                && lo.cmple(hi).all()
                && self.mask_min.is_none_or(|m| (0. ..=1.).contains(&m)),
            "invalid region color or mask bounds"
        );
        Ok(())
    }
    fn hit(&self, volume: Option<(Vec3, Vec3)>, mesh: &Mesh, tri: [u32; 3]) -> bool {
        let [i, j, k] = tri.map(|v| v as usize);
        let mean = |p: &[Vec3]| (p[i] + p[j] + p[k]) / 3.;
        if let Some((center, radii)) = volume
            && ((mean(&mesh.p) - center) / radii).length_squared() > 1.
        {
            return false;
        }
        if let Some(lo) = self.mask_min
            && (mesh.mask.is_empty() || (mesh.mask[i] + mesh.mask[j] + mesh.mask[k]) / 3. < lo)
        {
            return false;
        }
        let color = mean(&mesh.colors);
        self.color_min.is_none_or(|v| color.cmpge(v).all())
            && self.color_max.is_none_or(|v| color.cmple(v).all())
    }
}

pub(super) struct Part<'a> {
    pub layer: &'a Layer,
    pub faces: Option<Vec<usize>>,
}
pub(super) struct Plan<'a> {
    pub batches: Vec<Part<'a>>,
    pub missing: usize,
}
pub(super) fn plan<'a>(parts: &Objects, name: &str, layers: &'a [Layer]) -> Result<Plan<'a>> {
    let m = &parts[name];
    let mut batches = vec![];
    let mut remaining = None::<Vec<usize>>;
    let mut missing = m.f.len();
    for layer in layers {
        if missing == 0 {
            break;
        }
        if !layer.include.iter().any(|p| matches(name, p)) {
            continue;
        }
        let Some(r) = &layer.region else {
            batches.push(Part {
                layer,
                faces: remaining.take(),
            });
            missing = 0;
            break;
        };
        let volume = if let Some(a) = &r.anchor {
            if a.object != name {
                continue;
            }
            let resolved = regions::resolve(parts, a)?;
            Some((
                resolved.center,
                r.radii_mm.unwrap_or(Vec3::splat(resolved.radius_mm)),
            ))
        } else {
            r.center_mm.zip(r.radii_mm)
        };
        let indices = remaining.take().unwrap_or_else(|| (0..m.f.len()).collect());
        let (chosen, rest): (Vec<_>, Vec<_>) =
            indices.into_iter().partition(|&i| r.hit(volume, m, m.f[i]));
        missing = rest.len();
        remaining = Some(rest);
        if !chosen.is_empty() {
            batches.push(Part {
                layer,
                faces: (chosen.len() != m.f.len()).then_some(chosen),
            });
        }
    }
    Ok(Plan { batches, missing })
}

fn compact(mesh: &Mesh, faces: &[usize]) -> (Mesh, Vec<usize>) {
    let mut indices = vec![u32::MAX; mesh.p.len()];
    let mut source = vec![];
    let mut out = Mesh::default();
    for &id in faces {
        out.f.push(mesh.f[id].map(|old| {
            let i = old as usize;
            if indices[i] == u32::MAX {
                indices[i] = source.len() as u32;
                source.push(i);
                out.p.push(mesh.p[i]);
                out.colors.push(mesh.colors[i]);
                if !mesh.mask.is_empty() {
                    out.mask.push(mesh.mask[i]);
                }
            }
            indices[i]
        }));
    }
    (out, source)
}

pub(super) fn subset(mapped: &mut uv::Mapped, faces: &[usize]) {
    let (mesh, source) = compact(&mapped.mesh, faces);
    mapped.mesh = mesh;
    mapped.uv = source.iter().map(|&i| mapped.uv[i]).collect();
    mapped.normals = source.iter().map(|&i| mapped.normals[i]).collect();
    mapped.tangents = source.iter().map(|&i| mapped.tangents[i]).collect();
}
pub(super) fn constant(
    out: &mut Mesh,
    streams: &mut BTreeMap<String, Streams>,
    key: &str,
    m: &Mesh,
    faces: Option<&[usize]>,
) {
    let s = streams.entry(key.to_owned()).or_default();
    let normals = m.shading_normals();
    if let Some(ids) = faces {
        let (mesh, source) = compact(m, ids);
        out.append(&mesh);
        s.normals.extend(source.into_iter().map(|i| normals[i]));
    } else {
        out.append(m);
        s.normals.extend(normals);
    }
}

pub(super) fn panel(
    project: &crate::scene::Project,
    name: &str,
    m: &Mesh,
    mode: uv::Mode,
) -> Result<Option<crate::settle::pattern::PanelUv>> {
    if mode != uv::Mode::Panel {
        return Ok(None);
    }
    let pattern = project.history[..project.cursor]
        .iter()
        .flat_map(crate::scene::Edit::steps)
        .rev()
        .find_map(|op| match op {
            crate::scene::Edit::Tailor(p) if p.name == name => Some(p),
            _ => None,
        })
        .with_context(|| format!("no active flat pattern for {name}"))?;
    Ok(Some(
        pattern
            .panel_uv(m)
            .with_context(|| format!("panel mapping {name}"))?,
    ))
}
