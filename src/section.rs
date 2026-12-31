use crate::{
    fit::profile,
    mesh::{Mesh, parse_vec},
};
use anyhow::{Result, ensure};
use clap::Args;
use glam::Vec3;
use serde::{Deserialize, Serialize};

#[derive(Clone, Args, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[group(id = "SectionArgs")]
pub struct Section {
    #[arg(long)]
    pub object: Option<String>,
    #[arg(long,value_parser=parse_vec,allow_hyphen_values=true,default_value="0,0,0")]
    #[serde(default)]
    origin: Vec3,
    #[arg(long,value_parser=parse_vec,allow_hyphen_values=true)]
    along: Vec3,
    #[arg(long,value_parser=parse_vec,allow_hyphen_values=true)]
    normal: Vec3,
}

#[derive(Clone, Args, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[group(id = "ProfileArgs")]
pub struct Profile {
    #[command(flatten)]
    pub section: Section,
    #[arg(long="knot", required=true, value_parser=parse_knot, allow_hyphen_values=true, value_name="DISTANCE,HEIGHT")]
    knots: Vec<(f32, f32)>,
    #[arg(long, help = "Lateral half-width of the deformation in mm")]
    width: f32,
    #[arg(long, help = "Depth of influence from the sampled surface in mm")]
    depth: f32,
    #[arg(long, help = "Fade distance past each end of the curve in mm")]
    blend: f32,
    #[arg(
        long,
        help = "Reject if any resulting knot misses its target by more than this many mm"
    )]
    tolerance: Option<f32>,
}

fn parse_knot(text: &str) -> Result<(f32, f32)> {
    let (x, y) = text
        .split_once(',')
        .ok_or_else(|| anyhow::anyhow!("expected distance,height"))?;
    Ok((x.parse()?, y.parse()?))
}

fn fade(t: f32) -> f32 {
    let x = 1. - t.abs().min(1.);
    x * x * (3. - 2. * x)
}

impl Section {
    fn coordinates(&self, mesh: &Mesh) -> Result<Vec<Vec3>> {
        let u = self.along.normalize_or_zero();
        let n = self.normal.normalize_or_zero();
        ensure!(
            self.origin.is_finite()
                && u.is_normalized()
                && n.is_normalized()
                && u.dot(n).abs() < 1e-5,
            "section requires perpendicular, nonzero along and normal vectors"
        );
        let v = n.cross(u);
        Ok(mesh
            .p
            .iter()
            .map(|p| {
                let r = *p - self.origin;
                Vec3::new(r.dot(u), r.dot(v), r.dot(n))
            })
            .collect())
    }

    pub fn sample(
        &self,
        mesh: &Mesh,
        start: f32,
        end: f32,
        count: usize,
    ) -> Result<Vec<(f32, Option<f32>)>> {
        let local = self.coordinates(mesh)?;
        heights(mesh, &local, start, end, count)
    }
}

fn heights(
    mesh: &Mesh,
    local: &[Vec3],
    start: f32,
    end: f32,
    count: usize,
) -> Result<Vec<(f32, Option<f32>)>> {
    ensure!(
        (2..=4096).contains(&count) && end > start && (end - start).is_finite(),
        "expected increasing range and 2 to 4096 samples"
    );
    let step = (end - start) / (count - 1) as f32;
    ensure!(step > 0., "section range too small");
    let mut samples: Vec<_> = (0..count)
        .map(|i| (start + step * i as f32, None::<f32>))
        .collect();
    samples.last_mut().unwrap().0 = end;
    trace(mesh, local, &mut samples);
    Ok(samples)
}

fn trace(mesh: &Mesh, local: &[Vec3], samples: &mut [(f32, Option<f32>)]) {
    let start = samples[0].0;
    let end = samples.last().unwrap().0;
    for f in &mesh.f {
        let [a, b, c] = f.map(|i| local[i as usize]);
        let min = a.min(b).min(c);
        let max = a.max(b).max(c);
        if min.y > 0. || max.y < 0. || min.x > end || max.x < start {
            continue;
        }
        let ab = (b - a).truncate();
        let ac = (c - a).truncate();
        let det = ab.perp_dot(ac);
        if det.abs() < 1e-12 {
            continue;
        }
        let first = samples.partition_point(|(x, _)| *x < min.x);
        let stop = samples.partition_point(|(x, _)| *x <= max.x);
        for (s, h) in &mut samples[first..stop] {
            let d = glam::Vec2::new(*s - a.x, -a.y);
            let y = d.perp_dot(ac) / det;
            let z = ab.perp_dot(d) / det;
            if y.min(z).min(1. - y - z) < -1e-5 {
                continue;
            }
            let value = a.z + y * (b.z - a.z) + z * (c.z - a.z);
            if h.is_none_or(|prev| value > prev) {
                *h = Some(value);
            }
        }
    }
}

impl Profile {
    pub fn run(&self, mesh: &mut Mesh) -> Result<crate::mesh::Deformation> {
        ensure!(
            self.tolerance.is_none_or(|v| v.is_finite() && v >= 0.),
            "invalid profile tolerance"
        );
        ensure!(
            [self.width, self.depth, self.blend]
                .iter()
                .all(|d| d.is_finite() && *d > 0.),
            "width, depth and blend must be positive"
        );
        ensure!(
            (2..=256).contains(&self.knots.len())
                && self
                    .knots
                    .iter()
                    .all(|(x, y)| x.is_finite() && y.is_finite())
                && self.knots.windows(2).all(|w| w[0].0 < w[1].0),
            "expected 2 to 256 ordered profile knots"
        );
        let start = self.knots[0].0;
        let end = self.knots.last().unwrap().0;
        let local = self.section.coordinates(mesh)?;
        let samples = heights(mesh, &local, start, end, 513)?;
        let mut surface = Vec::new();
        for (s, h) in samples {
            surface.push(h.ok_or_else(|| anyhow::anyhow!("section misses surface at {s} mm"))?);
        }
        let mut points = mesh.p.clone();
        let n = self.section.normal.normalize();
        let mut reached = false;
        for (i, p) in local.iter().enumerate() {
            let s = p.x.clamp(start, end);
            let w = fade(p.y / self.width) * fade((p.x - s) / self.blend) * (1. - mesh.mask[i]);
            if w == 0. {
                continue;
            }
            let t = (s - start) / (end - start) * (surface.len() - 1) as f32;
            let j = (t as usize).min(surface.len() - 2);
            let h = surface[j] + (surface[j + 1] - surface[j]) * (t - j as f32);
            let weight = w * fade((p.z - h) / self.depth);
            if weight == 0. {
                continue;
            }
            reached = true;
            points[i] += n * (weight * (profile(&self.knots, s) - h));
        }
        ensure!(reached, "no unmasked vertices inside profile");
        let mut stats = mesh.deform(points)?;
        let mut check: Vec<_> = self.knots.iter().map(|&(x, _)| (x, None)).collect();
        trace(mesh, &self.section.coordinates(mesh)?, &mut check);
        for ((s, actual), (_, target)) in check.into_iter().zip(&self.knots) {
            let actual =
                actual.ok_or_else(|| anyhow::anyhow!("result misses section at {s} mm"))?;
            let error = (actual - target).abs();
            ensure!(
                self.tolerance.is_none_or(|t| error <= t),
                "profile error at {s} mm is {error} mm, above tolerance"
            );
            stats.max_error_mm = stats.max_error_mm.max(error as f64);
        }
        Ok(stats)
    }
}
