use crate::{
    mesh::Mesh,
    surface,
    uv::flow::{Flow, Grid},
};
use anyhow::{Result, ensure};
use serde::Deserialize;

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Resolution {
    rows: usize,
    sides: usize,
}

impl Resolution {
    pub fn rebuild(&self, m: &Mesh) -> Result<Mesh> {
        let grid = Grid::infer(m)?;
        ensure!(
            grid.caps || grid.looped && grid.wrapped,
            "structured reduction requires a closed sweep"
        );
        ensure!(
            self.sides >= 3 && self.rows >= if grid.looped { 3 } else { 2 },
            "invalid grid resolution"
        );
        ensure!(
            m.marks.is_empty() && m.mask.iter().all(|&x| x == 0.),
            "grid conflicts with landmarks or mask"
        );
        Flow::new(m, None)?;
        let n = grid.rows;
        let k = grid.sides;
        let sides = self.sides.min(k);
        let mut rows = if grid.looped {
            vec![0, n]
        } else {
            vec![0, n - 1]
        };
        while rows.len() - usize::from(grid.looped) < self.rows.min(n) {
            let mut best = (-1., 0);
            for pair in rows.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                for i in a + 1..b {
                    let mut error = 0f32;
                    for j in 0..k {
                        let p = m.p[a * k + j];
                        let edge = m.p[(b % n) * k + j] - p;
                        let delta = m.p[i * k + j] - p;
                        let t = (delta.dot(edge) / edge.length_squared().max(1e-24)).clamp(0., 1.);
                        error = error.max((delta - t * edge).length_squared());
                    }
                    if error > best.0 {
                        best = (error, i);
                    }
                }
            }
            rows.push(best.1);
            rows.sort_unstable();
        }
        if grid.looped {
            rows.pop();
        }
        let mut positions = vec![];
        let mut colors = vec![];
        for row in rows {
            for j in 0..sides {
                let index = j * k / sides;
                let t = (j * k % sides) as f32 / sides as f32;
                let a = row * k + index;
                let b = row * k + (index + 1) % k;
                positions.push(m.p[a].lerp(m.p[b], t));
                colors.push(m.colors[a].lerp(m.colors[b], t));
            }
        }
        let f = m.f[0];
        let first = f.iter().position(|&v| v == 0).unwrap();
        let reverse = f[(first + 1) % 3] != 1;
        let mut out = surface::finish(
            positions,
            sides,
            true,
            grid.looped,
            grid.caps,
            reverse,
            m.colors[0],
        )?;
        if grid.caps {
            colors.extend_from_slice(&m.colors[n * k..]);
            let tail = out.p.len() - 2;
            out.p[tail..].copy_from_slice(&m.p[n * k..]);
        }
        out.colors = colors;
        Flow::new(&out, None)?;
        Ok(out)
    }
}
