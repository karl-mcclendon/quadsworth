use super::*;
use crate::{collider::Projector, mesh::Mesh};
use glam::{DVec2, DVec3, DVec4};

fn one() -> f64 {
    1.
}
#[derive(Serialize, Deserialize, JsonSchema, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Guide {
    points: Vec<[f64; 4]>,
    #[serde(default)]
    profile: Vec<[f64; 2]>,
    color: Option<[f64; 3]>,
    #[serde(default = "one")]
    opacity: f64,
    #[serde(default = "one")]
    aspect: f64,
}
fn rgb(c: [f64; 3]) -> bool {
    c.iter().all(|v| (0.0..=1.).contains(v))
}
fn smooth(t: f64) -> f64 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

fn spline<const N: usize>(a: &[[f64; N]], x: f64) -> [f64; N] {
    let i = a.partition_point(|r| r[0] <= x).clamp(1, a.len() - 1);
    let (b, c) = (a[i - 1], a[i]);
    let h = c[0] - b[0];
    let u = ((x - b[0]) / h).clamp(0., 1.);
    std::array::from_fn(|k| {
        let slope = |i: usize| (a[i + 1][k] - a[i][k]) / (a[i + 1][0] - a[i][0]);
        let tangent = |j: usize| {
            if j == 0 || j == a.len() - 1 {
                return slope(i - 1);
            }
            let (l, r) = (slope(j - 1), slope(j));
            if l * r <= 0. {
                0.
            } else {
                2. * l * r / (l + r)
            }
        };
        b[k] + (c[k] - b[k]) * smooth(u)
            + h * u * (1. - u) * ((1. - u) * tangent(i - 1) - u * tangent(i))
    })
}
struct Trace<'a> {
    guide: &'a Guide,
    nodes: Vec<DVec4>,
    lo: DVec2,
    hi: DVec2,
}
impl Guide {
    pub(super) fn seeds(&self, s: &Surface, mut seed: impl FnMut(f64, f64)) {
        for &[x, y, r, h] in &self.points {
            if h == 0. || r.min(r * self.aspect) > s.edge_mm {
                continue;
            }
            if s.bounds.is_some() {
                seed(x, y)
            } else {
                let [_, cx, _, rx, _, _] = spline(&s.sections, y);
                let sn = (x - cx) / rx;
                if sn.abs() < 1. {
                    seed(sn.asin(), y)
                }
            }
        }
    }
    fn trace(&self) -> Result<Trace<'_>> {
        ensure!(
            (1..=128).contains(&self.points.len())
                && self.aspect > 0.
                && self.points.iter().all(|p| p[2] > 0.)
                && self.color.is_none_or(rgb)
                && (0.0..=1.).contains(&self.opacity),
            "invalid guide"
        );
        let p = &self.profile;
        ensure!(
            p.is_empty()
                || ((2..=128).contains(&p.len())
                    && p[0] == [-1., 0.]
                    && p[p.len() - 1] == [1., 0.]
                    && p.windows(2).all(|s| s[0][0] < s[1][0])),
            "profile requires increasing coordinates and zero endpoints at -1 and 1"
        );
        let points = self
            .points
            .iter()
            .map(|&[x, y, r, h]| DVec4::new(x, y / self.aspect, r, h))
            .collect::<Vec<_>>();
        let mut nodes = vec![points[0]];
        for i in 0..points.len() - 1 {
            let (a, b) = (points[i], points[i + 1]);
            ensure!(
                a.truncate().truncate() != b.truncate().truncate(),
                "duplicate guide station"
            );
            let l = (b - points[i.saturating_sub(1)]) * 0.5;
            let r = (points[(i + 2).min(points.len() - 1)] - a) * 0.5;
            let n = if points.len() == 2 { 1 } else { 12 };
            for j in 1..=n {
                let t = j as f64 / n as f64;
                let mut v = a.lerp(b, smooth(t)) + t * (1. - t) * ((1. - t) * l - t * r);
                v.z = v.z.clamp(a.z.min(b.z), a.z.max(b.z));
                nodes.push(v);
            }
        }
        let mut lo = DVec2::splat(f64::INFINITY);
        let mut hi = -lo;
        for p in &nodes {
            lo = lo.min(p.truncate().truncate() - p.z);
            hi = hi.max(p.truncate().truncate() + p.z);
        }
        Ok(Trace {
            guide: self,
            nodes,
            lo,
            hi,
        })
    }
}
impl Trace<'_> {
    fn read(&self, p: DVec2) -> (f64, f64) {
        let g = self.guide;
        let p = DVec2::new(p.x, p.y / g.aspect);
        if p.cmplt(self.lo).any() || p.cmpgt(self.hi).any() {
            return (0., 0.);
        }
        let xy = |a: DVec4| a.truncate().truncate();
        let (d, value, side) = if self.nodes.len() == 1 {
            (p.distance_squared(xy(self.nodes[0])), self.nodes[0], 1.)
        } else {
            let project = |pair: &[DVec4]| {
                let v = xy(pair[1]) - xy(pair[0]);
                let w = p - xy(pair[0]);
                let t = (w.dot(v) / v.length_squared().max(1e-24)).clamp(0., 1.);
                let ds = (w - t * v).length_squared();
                (v, w, t, ds)
            };
            let d = self
                .nodes
                .windows(2)
                .map(|a| project(a).3)
                .fold(f64::INFINITY, f64::min);
            let span = d * 1.6 + 1e-14;
            let mut value = DVec4::ZERO;
            let mut side = 0.;
            let mut total = 0.;
            for pair in self.nodes.windows(2) {
                let (v, w, t, ds) = project(pair);
                if ds >= span {
                    continue;
                }
                let len = v.length();
                let k = (1. - ds / span).powi(2) * len;
                total += k;
                value += pair[0].lerp(pair[1], t) * k;
                side += k * (v.perp_dot(w) / (len * ds.sqrt()).max(1e-24)).clamp(-1., 1.);
            }
            (d, value / total, side / total)
        };
        let f = d.sqrt() / value.z;
        if f >= 1. {
            return (0., 0.);
        }
        let w = if g.profile.is_empty() {
            1. - smooth(f)
        } else {
            let pos = spline(&g.profile, f)[1];
            if side >= 1. {
                pos
            } else {
                pos + (1. - side) * 0.5 * (spline(&g.profile, -f)[1] - pos)
            }
        };
        (w * value.w, (w * g.opacity).clamp(0., 1.))
    }
}

pub(super) struct Field<'a> {
    s: &'a Surface,
    x: DVec3,
    y: DVec3,
    z: DVec3,
    traces: Vec<Trace<'a>>,
    parent: Option<(Projector, f64)>,
}
#[derive(Clone, Copy)]
pub(super) struct Point {
    pub p: DVec3,
    pub color: DVec3,
    pub back: DVec3,
}
impl Surface {
    pub(super) fn field(&self, parent: Option<&Mesh>) -> Result<Field<'_>> {
        let x = DVec3::from(self.x_axis).normalize();
        let y = DVec3::from(self.y_axis).normalize();
        let z = x.cross(y).normalize();
        ensure!(
            x.dot(y).abs() < 1e-5
                && rgb(self.color)
                && self.edge_mm > 0.
                && self.tolerance_mm > 0.
                && self.guides.len() <= 512,
            "invalid axes, color, spacing or guides"
        );
        if let Some([l, b, r, t]) = self.bounds {
            ensure!(
                l < r
                    && b < t
                    && self.sections.is_empty()
                    && self.thickness_mm.is_some_and(|d| d > 0.),
                "expected increasing bounds and positive thickness"
            );
        } else {
            ensure!(
                (2..=256).contains(&self.sections.len())
                    && self.on.is_none()
                    && self.thickness_mm.is_none()
                    && self.offset_mm == 0.
                    && self.sections.windows(2).all(|r| r[0][0] < r[1][0])
                    && self.sections.iter().all(|r| r[3..].iter().all(|v| *v > 0.)),
                "expected increasing sections with positive radii"
            );
        }
        let traces = self
            .guides
            .iter()
            .map(Guide::trace)
            .collect::<Result<_>>()?;
        let parent = if let Some(m) = parent {
            let height =
                m.p.iter()
                    .map(|p| (p.as_dvec3() - DVec3::from(self.origin)).dot(z))
                    .fold(f64::NEG_INFINITY, f64::max);
            Some((Projector::new(m, self.on.as_ref().unwrap())?, height + 1.))
        } else {
            None
        };
        Ok(Field {
            s: self,
            x,
            y,
            z,
            traces,
            parent,
        })
    }
}
impl Field<'_> {
    pub fn at(&self, u: f64, v: f64) -> Result<Point> {
        let s = self.s;
        let (x, mut z, weight, back) = if s.bounds.is_some() {
            (u, s.offset_mm, 1., s.offset_mm - s.thickness_mm.unwrap())
        } else {
            let [_, cx, cz, rx, rf, rb] = spline(&s.sections, v);
            let (sn, cs) = u.sin_cos();
            (
                cx + rx * sn,
                cz + cs * if cs > 0. { rf } else { rb },
                smooth(cs * 4.),
                cz - rb * cs.abs(),
            )
        };
        let mut base = DVec3::from(s.origin) + x * self.x + v * self.y;
        if let Some((projector, start)) = &self.parent {
            base = projector
                .ray(base + *start * self.z, -self.z)
                .with_context(|| format!("parent missed at [{u},{v}]"))?;
        }
        let mut color = DVec3::from(s.color);
        if weight > 1e-24 {
            for t in &self.traces {
                let (h, alpha) = t.read(DVec2::new(x, v));
                z += weight * h;
                if let Some(rgb) = t.guide.color {
                    color = color.lerp(rgb.into(), weight * alpha)
                }
            }
            ensure!(z > back, "surface crosses backing at [{x},{v}]");
        }
        Ok(Point {
            p: base + z * self.z,
            color,
            back: base + back * self.z,
        })
    }
}
