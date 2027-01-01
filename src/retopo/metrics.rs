use super::{Rule, parallel};
use crate::{collider::Projector, crossings::Guard, mesh::Mesh, regions, scene::Objects};
use anyhow::Result;
use glam::{DVec3, Vec3};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Error {
    pub count: usize,
    sum: f64,
    area: f64,
    pub max: f64,
    pub point: Vec3,
    upper: f64,
    splits: usize,
    distribution: Vec<(f64, f64)>,
}
impl Error {
    fn estimate(&mut self, p: DVec3, surface: &Projector) -> Result<crate::collider::Projection> {
        let hit = surface.anchor(p)?;
        let d = p.distance(hit.point);
        self.count += 1;
        if d > self.max {
            self.max = d;
            self.point = p.as_vec3();
        }
        Ok(hit)
    }
    fn visit(
        &mut self,
        tri: [DVec3; 3],
        surface: &Projector,
        limit: Option<f64>,
        level: u8,
    ) -> Result<()> {
        let [a, b, c] = tri;
        let p = (a + b + c) / 3.;
        let hit = self.estimate(p, surface)?;
        let upper = tri
            .iter()
            .map(|&v| regions::nearest(hit.triangle, v).unwrap().0)
            .fold(0., f64::max)
            .sqrt();
        if limit.is_some_and(|t| self.max <= t && upper > t) && level < 16 && self.splits < 100000 {
            self.splits += 1;
            let i = (0..3)
                .max_by(|&i, &j| {
                    tri[i]
                        .distance_squared(tri[(i + 1) % 3])
                        .total_cmp(&tri[j].distance_squared(tri[(j + 1) % 3]))
                })
                .unwrap();
            let j = (i + 1) % 3;
            let mid = tri[i].midpoint(tri[j]);
            for k in [i, j] {
                let mut next = tri;
                next[k] = mid;
                self.visit(next, surface, limit, level + 1)?;
            }
        } else {
            let area = (b - a).cross(c - a).length() * 0.5;
            let d = p.distance(hit.point);
            self.area += area;
            self.sum += d * d * area;
            self.upper = self.upper.max(upper);
            self.distribution.push((d, area));
        }
        Ok(())
    }
    fn measure(&mut self, m: &Mesh, other: &Mesh, name: &str, limit: Option<f64>) -> Result<()> {
        if m.f == other.f && m.p == other.p {
            for f in &m.f {
                let [a, b, c] = f.map(|i| m.p[i as usize].as_dvec3());
                self.area += (b - a).cross(c - a).length() * 0.5;
            }
            self.distribution.push((0., self.area));
            return Ok(());
        }
        let surface = Projector::new(other, name)?;
        for p in &m.p {
            self.estimate(p.as_dvec3(), &surface)?;
        }
        for f in &m.f {
            self.visit(f.map(|i| m.p[i as usize].as_dvec3()), &surface, limit, 0)?;
        }
        Ok(())
    }
    fn merge(&mut self, mut rhs: Self) {
        self.count += rhs.count;
        self.area += rhs.area;
        self.sum += rhs.sum;
        self.upper = self.upper.max(rhs.upper);
        self.max = self.max.max(rhs.max);
        self.splits += rhs.splits;
        self.distribution.append(&mut rhs.distribution);
    }
    pub fn report(&mut self) -> Value {
        self.distribution
            .sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let percentile = |q: f64| {
            let mut a = 0.;
            for &(d, w) in &self.distribution {
                a += w;
                if a >= self.area * q {
                    return d;
                }
            }
            self.max
        };
        json!({"samples":self.count,"area_mm2":self.area,"rms_mm":(self.sum/self.area).sqrt(),"p95_mm":percentile(0.95),"p99_mm":percentile(0.99),"max_mm":self.max,"upper_mm":self.upper.max(self.max),"subdivisions":self.splits})
    }
}

pub(super) fn evaluate(
    src: &Objects,
    dst: &Objects,
    limit: Option<f64>,
    take: usize,
    grids: &[bool],
    rules: &[Rule],
) -> Result<Value> {
    let inputs: Vec<_> = src.iter().collect();
    let results = parallel(inputs.len(), |i| {
        let (name, m) = inputs[i];
        let t = &dst[name];
        let mut f = Error::default();
        let mut r = Error::default();
        f.measure(m, t, name, limit)?;
        r.measure(t, m, name, limit)?;
        let hits = Guard::new(t, 0.).self_hits();
        let original = if hits.0 > 0 {
            Guard::new(m, 0.).self_hits().0
        } else {
            0
        };
        Ok((f, r, hits, original))
    })?;
    let mut forward = Error::default();
    let mut reverse = Error::default();
    let mut findings = vec![];
    let mut collisions = vec![];
    let mut pairs = 0;
    let mut newly_affected = vec![];
    let mut regions = vec![];
    for (i, (mut f, mut r, (count, point, length), original)) in results.into_iter().enumerate() {
        let (name, m) = inputs[i];
        let t = &dst[name];
        let grid = grids[i]
            .then(|| crate::uv::flow::Grid::infer(t))
            .transpose()?;
        let suggest = |p: Vec3, radius: f64| {
            if let Some(g) = &grid {
                (
                    "replace_grid_for_object",
                    json!({"objects":[name],"grid":{"rows":g.rows+2,"sides":g.sides+1}}),
                )
            } else {
                (
                    "append",
                    json!({"objects":[name],"center_mm":p,"radius_mm":radius,"weight":8.}),
                )
            }
        };
        if count > 0 {
            pairs += count;
            if original == 0 {
                newly_affected.push(name);
            }
            let (action, rule) = suggest(point.unwrap().as_vec3(), f.max.max(r.max).max(0.1) * 2.);
            collisions.push((count,json!({"object":name,"pairs":count,"length_mm":length,"source_pairs":original,"point_mm":point,"action":action,"rule":rule})));
        }
        let worst = if f.max >= r.max { &f } else { &r };
        let d = worst.max;
        if d > 0. {
            let p = worst.point;
            let (action, rule) = suggest(p, (d * 5.).max(0.001));
            findings.push((d,json!({"object":name,"source_triangles":m.f.len(),"triangles":t.f.len(),"source_to_target":f.report(),"target_to_source":r.report(),"point_mm":p,"action":action,"rule":rule})));
        }
        forward.merge(f);
        reverse.merge(r);
    }
    for (i, rule) in rules.iter().enumerate() {
        if let (Some(center), Some(rad)) = (rule.center_mm, rule.radius_mm) {
            let mut stats = Error::default();
            for name in crate::scene::selection(src, &rule.objects)? {
                let a = &src[name];
                let b = &dst[name];
                let [lo, hi] = a.bounds();
                if center.clamp(lo, hi).distance(center) as f64 > rad {
                    continue;
                }
                let surface = Projector::new(b, name)?;
                for f in &a.f {
                    let t = f.map(|v| a.p[v as usize].as_dvec3());
                    if regions::nearest(t, center.as_dvec3()).is_some_and(|(d, _)| d <= rad * rad) {
                        stats.visit(t, &surface, None, 0)?;
                    }
                }
            }
            regions.push(
                json!({"rule_index":i,"source_to_target":(stats.area>0.).then(||stats.report())}),
            );
        }
    }
    let lower = forward.max.max(reverse.max);
    let upper = forward.upper.max(reverse.upper).max(lower);
    collisions.sort_by_key(|x| std::cmp::Reverse(x.0));
    findings.sort_by(|a, b| b.0.total_cmp(&a.0));
    let ranked = |v: Vec<(usize, Value)>| v.into_iter().take(take).map(|x| x.1).collect::<Vec<_>>();
    Ok(
        json!({"source_to_target":forward.report(),"target_to_source":reverse.report(),
        "symmetric_mm":{"lower":lower,"upper":upper,"bound_met":limit.is_none_or(|v|upper<=v),"status":match limit{None=>"measured",Some(t) if lower>t=>"exceeded",Some(t) if upper<=t=>"within",_=>"unresolved"}},
        "self_intersections":{"scope":"transverse non-adjacent triangle interiors within each object","pairs":pairs,"previously_clear_objects":newly_affected,"findings":ranked(collisions)},
        "regions":regions,"findings":findings.into_iter().take(take).map(|x|x.1).collect::<Vec<_>>()}),
    )
}
