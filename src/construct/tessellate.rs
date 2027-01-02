use super::*;
use crate::mesh::Mesh;
use glam::DVec3;
use sample::Point;
use std::f64::consts::PI;

fn split(axis: &mut Vec<f64>, flags: &[bool]) {
    let mut result = Vec::with_capacity(axis.len() * 2);
    for (i, &v) in axis.iter().enumerate() {
        result.push(v);
        if i < flags.len() && flags[i] {
            result.push(v.midpoint(axis[i + 1]))
        }
    }
    *axis = result;
}
fn axis(start: f64, end: f64, n: usize) -> Vec<f64> {
    (0..=n)
        .map(|i| start + (end - start) * (i as f64 / n as f64))
        .collect()
}
impl Surface {
    pub(super) fn build(
        &self,
        parent: Option<&Mesh>,
        budget: usize,
    ) -> Result<(Mesh, serde_json::Value)> {
        let field = self.field(parent)?;
        let closed = self.bounds.is_none();
        let count = |d: f64| -> Result<usize> {
            let n = (d / self.edge_mm).ceil().max(1.) as usize;
            ensure!(n <= budget, "vertex budget exceeded");
            Ok(n)
        };
        let (mut u, mut v) = if let Some([l, b, r, t]) = self.bounds {
            (axis(l, r, count(r - l)?), axis(b, t, count(t - b)?))
        } else {
            let section = &self.sections;
            let r = section
                .iter()
                .flat_map(|s| s[3..].iter().copied())
                .fold(0., f64::max);
            let mut ys = vec![section[0][0]];
            for pair in section.windows(2) {
                let [a, b] = [pair[0][0], pair[1][0]];
                let n = count(b - a)?;
                ensure!(ys.len() + n <= budget, "section budget exceeded");
                ys.extend(axis(a, b, n).into_iter().skip(1));
            }
            (axis(-PI, PI, 4 * count(PI * r * 0.5)?.max(3)), ys)
        };
        let mut extra = Vec::new();
        for guide in &self.guides {
            guide.seeds(self, |x, y| extra.push([x, y]))
        }
        for (i, grid) in [&mut u, &mut v].into_iter().enumerate() {
            let (lo, hi) = (grid[0], grid[grid.len() - 1]);
            grid.extend(
                extra
                    .iter()
                    .map(|p| p[i])
                    .filter(|&x| x > lo && x < hi && hi - x > 1e-5),
            );
            grid.sort_by(f64::total_cmp);
            grid.dedup_by(|a, b| (*a - *b).abs() < 1e-5);
            ensure!(grid.len() >= 2, "surface span below sampling precision");
        }
        let mut pass = 0;
        loop {
            pass += 1;
            let (w, h) = (u.len() - usize::from(closed), v.len());
            let total = if closed { w * h + 2 } else { 2 * w * h };
            ensure!(
                total <= budget,
                "vertex budget exceeded, need at least {total}, available {budget}"
            );
            ensure!(pass <= 16, "surface subdivision did not converge");
            let mut grid = Vec::with_capacity(w * h);
            for &y in &v {
                for &x in &u[..w] {
                    grid.push(field.at(x, y)?)
                }
            }
            let mut xs = vec![false; u.len() - 1];
            let mut ys = vec![false; h - 1];
            let mut chord: f64 = 0.;
            let mut spacing: f64 = 0.;
            let mut test = |a: Point, b: Point, m: Point, flag: &mut bool| {
                let mut d = a.p.midpoint(b.p).distance(m.p);
                let mut len = a.p.distance(b.p);
                if !closed {
                    d = d.max(a.back.midpoint(b.back).distance(m.back));
                    len = len.max(a.back.distance(b.back));
                }
                chord = chord.max(d);
                spacing = spacing.max(len);
                if d > self.tolerance_mm || len > self.edge_mm * 1.00001 {
                    *flag = true
                }
            };
            for (j, &y) in v.iter().enumerate() {
                for (i, &x) in u[..w].iter().enumerate() {
                    let a = grid[j * w + i];
                    if i < xs.len() {
                        test(
                            a,
                            grid[j * w + (i + 1) % w],
                            field.at(x.midpoint(u[i + 1]), y)?,
                            &mut xs[i],
                        )
                    }
                    if j < ys.len() {
                        test(
                            a,
                            grid[(j + 1) * w + i],
                            field.at(x, y.midpoint(v[j + 1]))?,
                            &mut ys[j],
                        )
                    }
                }
            }
            if xs.contains(&true) || ys.contains(&true) {
                split(&mut u, &xs);
                split(&mut v, &ys);
                continue;
            }
            let mesh = self.mesh(&grid, w, h, closed)?;
            return Ok((
                mesh,
                json!({"vertices":total,"columns":w,"rings":h,"refinements":pass-1,"max_axis_edge_mm":spacing,"max_axis_midpoint_error_mm":chord,"guide_count":self.guides.len(),"sections":self.sections.len()}),
            ));
        }
    }
    fn mesh(&self, grid: &[Point], w: usize, h: usize, closed: bool) -> Result<Mesh> {
        let mut m = Mesh::default();
        for point in grid {
            m.p.push(point.p.as_vec3());
            m.colors.push(point.color.as_vec3())
        }
        let n = grid.len() as u32;
        let id = |i: usize, j: usize| (j * w + i % w) as u32;
        for j in 0..h - 1 {
            for i in 0..w - usize::from(!closed) {
                let [a, b, c, d] = [id(i, j), id(i + 1, j), id(i + 1, j + 1), id(i, j + 1)];
                let length = |x: u32, y: u32| m.p[x as usize].distance_squared(m.p[y as usize]);
                let pair = if length(a, c) < length(b, d) {
                    [[a, b, c], [a, c, d]]
                } else {
                    [[a, b, d], [b, c, d]]
                };
                m.f.extend(pair);
                if !closed {
                    m.f.extend(pair.map(|[a, b, c]| [a + n, c + n, b + n]))
                }
            }
        }
        if closed {
            for j in [0, h - 1] {
                let center = grid[j * w..j * w + w].iter().map(|v| v.p).sum::<DVec3>() / w as f64;
                let k = m.p.len() as u32;
                m.p.push(center.as_vec3());
                m.colors.push(DVec3::from(self.color).as_vec3());
                for i in 0..w {
                    let (a, b) = (id(i, j), id(i + 1, j));
                    m.f.push(if j == 0 { [k, b, a] } else { [k, a, b] });
                }
            }
        } else {
            for point in grid {
                m.p.push(point.back.as_vec3());
                m.colors.push(DVec3::from(self.color).as_vec3())
            }
            let rim = (0..w - 1)
                .map(|i| id(i, 0))
                .chain((0..h - 1).map(|j| id(w - 1, j)))
                .chain((1..w).rev().map(|i| id(i, h - 1)))
                .chain((1..h).rev().map(|j| id(0, j)))
                .collect::<Vec<_>>();
            for (i, &a) in rim.iter().enumerate() {
                let b = rim[(i + 1) % rim.len()];
                m.f.extend([[a, a + n, b], [b, a + n, b + n]]);
            }
        }
        m.mask.resize(m.p.len(), 0.);
        m.check()?;
        for f in &m.f {
            let [a, b, c] = f.map(|i| m.p[i as usize]);
            ensure!(
                (b - a).cross(c - a).length_squared() > 0.,
                "degenerate surface cell near {a}"
            );
        }
        Ok(m)
    }
}
