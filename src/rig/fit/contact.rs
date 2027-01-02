use super::*;
use glam::DVec2;

pub(super) struct Patch {
    pub name: String,
    faces: Vec<[usize; 3]>,
}
impl Patch {
    pub fn new(s: &Selection, parts: &Objects) -> Result<Self> {
        let a = s.area(parts)?;
        let mesh = &parts[&a.object];
        let faces: Vec<_> = mesh
            .f
            .iter()
            .map(|f| f.map(|i| i as usize))
            .filter(|f| f.iter().all(|&i| a.weight(i, mesh.p[i]) > 0.))
            .collect();
        ensure!(
            !faces.is_empty(),
            "contact selection on {} contains no complete triangle",
            a.object
        );
        Ok(Self {
            name: a.object,
            faces,
        })
    }
    pub fn distinct(&self, other: &Self) -> Result<()> {
        if self.name == other.name {
            let ids: BTreeSet<_> = self.faces.iter().flatten().collect();
            ensure!(
                !other.faces.iter().flatten().any(|i| ids.contains(i)),
                "contact patches share vertices"
            );
        }
        Ok(())
    }
    fn projected(&self, points: &[DVec3], u: DVec3, v: DVec3) -> Vec<Face> {
        self.faces
            .iter()
            .filter_map(|&ids| {
                let xy = ids.map(|i| DVec2::new(points[i].dot(u), points[i].dot(v)));
                let det = (xy[1] - xy[0]).perp_dot(xy[2] - xy[0]);
                (det.abs() > 1e-12).then(|| Face {
                    ids,
                    xy,
                    det,
                    lo: xy[0].min(xy[1]).min(xy[2]),
                    hi: xy[0].max(xy[1]).max(xy[2]),
                })
            })
            .collect()
    }
}
struct Face {
    ids: [usize; 3],
    xy: [DVec2; 3],
    det: f64,
    lo: DVec2,
    hi: DVec2,
}
impl Face {
    fn bary(&self, p: DVec2) -> DVec3 {
        let [a, b, c] = self.xy;
        let s = (p - a).perp_dot(c - a) / self.det;
        let t = (b - a).perp_dot(p - a) / self.det;
        DVec3::new(1. - s - t, s, t)
    }
    fn overlap(&self, other: &Self, mut emit: impl FnMut(DVec3, DVec3)) {
        let bc = self.xy.map(|p| other.bary(p));
        for i in 0..3 {
            let j = (i + 1) % 3;
            let mut lo: f64 = 0.;
            let mut hi: f64 = 1.;
            for k in 0..3 {
                let a = bc[i][k];
                let b = bc[j][k];
                if a < -1e-10 && b < -1e-10 {
                    lo = 2.;
                    break;
                }
                if a < -1e-10 {
                    lo = lo.max(a / (a - b))
                }
                if b < -1e-10 {
                    hi = hi.min(a / (a - b))
                }
            }
            if lo > hi {
                continue;
            }
            for t in [lo, hi] {
                let mut weights = DVec3::ZERO;
                weights[i] = 1. - t;
                weights[j] = t;
                emit(weights, bc[i].lerp(bc[j], t));
            }
        }
    }
}
pub(super) struct Hit {
    pub gap: f64,
    pub a: [(usize, f64); 3],
    pub b: [(usize, f64); 3],
}
pub(super) fn gap(a: &Patch, b: &Patch, pa: &[DVec3], pb: &[DVec3], axis: DVec3) -> Option<Hit> {
    let (u, v) = axis.any_orthonormal_pair();
    let left = a.projected(pa, u, v);
    let mut right = b.projected(pb, u, v);
    right.sort_by(|x, y| x.lo.x.total_cmp(&y.lo.x));
    let mut best: Option<Hit> = None;
    for x in left {
        for y in &right {
            if y.lo.x > x.hi.x {
                break;
            }
            if x.lo.cmpgt(y.hi).any() || y.lo.y > x.hi.y {
                continue;
            }
            let mut sample = |wa: DVec3, wb: DVec3| {
                let mut gap = 0.;
                for i in 0..3 {
                    gap += axis.dot(pb[y.ids[i]] * wb[i] - pa[x.ids[i]] * wa[i]);
                }
                if best.as_ref().is_none_or(|h| gap < h.gap) {
                    best = Some(Hit {
                        gap,
                        a: std::array::from_fn(|i| (x.ids[i], wa[i])),
                        b: std::array::from_fn(|i| (y.ids[i], wb[i])),
                    });
                }
            };
            x.overlap(y, &mut sample);
            y.overlap(&x, |wb, wa| sample(wa, wb));
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crossing_edges_without_interior_vertices() {
        let patch = Patch {
            name: String::new(),
            faces: vec![[0, 1, 2]],
        };
        let a = [[-4., -1., 0.], [4., -1., 0.], [0., 1., 0.]].map(DVec3::from);
        let b = [[-1., -4., -1.], [1., -4., -1.], [0., 4., -1.]].map(DVec3::from);
        let hit = gap(&patch, &patch, &a, &b, DVec3::Z).unwrap();
        assert!((hit.gap + 1.).abs() < 1e-10);
        assert!(gap(&patch, &patch, &a, &b.map(|v| v + 9. * DVec3::X), DVec3::Z).is_none());
    }
}
