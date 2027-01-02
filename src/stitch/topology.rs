use super::*;

type Adjacent = [Option<(u32, bool)>; 3];

impl Builder {
    pub(super) fn finish(&mut self, op: &Stitch) -> Result<(usize, f64)> {
        let count = self.positions.len();
        let mut edges = Vec::with_capacity(self.faces.len() * 3);
        let mut fan = vec![(0, 0usize); count];
        for (i, f) in self.faces.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (f[k], f[(k + 1) % 3]);
                let at = &mut fan[a as usize];
                at.0 = i;
                at.1 += 1;
                edges.push((a.min(b), a.max(b), (3 * i + k) as u32, a < b));
            }
        }
        edges.sort_unstable();
        let mut adjacent = vec![[None; 3]; self.faces.len()];
        let mut links = vec![Vec::new(); count];
        let mut boundary = 0;
        for group in edges.chunk_by(|a, b| a.0 == b.0 && a.1 == b.1) {
            let (a, b, i, forward) = group[0];
            let p = self.positions[a as usize];
            let q = self.positions[b as usize];
            match group.len() {
                1 => {
                    ensure!(!op.closed, "unmatched boundary {p} to {q}");
                    self.weights[a as usize] = 0.;
                    self.weights[b as usize] = 0.;
                    boundary += 1;
                }
                2 => {
                    let (_, _, j, other) = group[1];
                    for (u, v) in [(i, j), (j, i)] {
                        adjacent[u as usize / 3][u as usize % 3] = Some((v / 3, forward == other));
                    }
                }
                _ => anyhow::bail!("nonmanifold seam {p} to {q}"),
            }
            links[a as usize].push(b as usize);
            links[b as usize].push(a as usize);
        }
        drop(edges);
        let flip = self.orient(&adjacent, &fan)?;
        drop(adjacent);
        let fixed = std::mem::take(&mut self.positions);
        let mut current = fixed.clone();
        let mut next = vec![DVec3::ZERO; count];
        for _ in 0..op.iterations {
            for (i, ns) in links.iter().enumerate() {
                let mean = ns.iter().map(|&j| current[j]).sum::<DVec3>() / ns.len() as f64;
                next[i] = current[i].lerp(mean, op.strength * self.weights[i]);
            }
            for &face in &self.faces {
                ensure!(
                    crate::mesh::regular_motion(
                        face.map(|i| current[i as usize]),
                        face.map(|i| next[i as usize])
                    ),
                    "face collapses during fairing at {}",
                    current[face[0] as usize]
                );
            }
            std::mem::swap(&mut current, &mut next)
        }
        let shift = current
            .iter()
            .zip(&fixed)
            .map(|(p, &q)| p.distance(q))
            .fold(0., f64::max);
        let origin = current[0].as_vec3().as_dvec3();
        let mut volume = 0.;
        for (&face, &reversed) in self.faces.iter().zip(&flip) {
            let [a, b, c] = face.map(|i| current[i as usize].as_vec3().as_dvec3());
            let normal = (b - a).cross(c - a);
            ensure!(normal.length_squared() > 1e-22, "collapsed face at {a}");
            ensure!(
                crate::mesh::regular_motion(face.map(|i| current[i as usize]), [a, b, c]),
                "face collapses at mesh precision at {a}"
            );
            volume += (a - origin).dot(normal) * if reversed { -1. } else { 1. };
        }
        if boundary == 0 {
            ensure!(
                volume.is_finite() && volume != 0.,
                "zero or invalid enclosed volume"
            );
        }
        for &[first, caps, end] in &self.panels {
            if flip[first] ^ (boundary == 0 && volume < 0.) {
                for pair in self.faces[first..caps].as_chunks_mut::<2>().0 {
                    pair.swap(0, 1);
                    for f in pair {
                        f.swap(1, 2);
                    }
                }
                for f in &mut self.faces[caps..end] {
                    f.reverse()
                }
            }
        }
        self.positions = current;
        Ok((boundary, shift))
    }

    fn orient(&self, links: &[Adjacent], fan: &[(usize, usize)]) -> Result<Vec<bool>> {
        let mut flip = vec![None; self.faces.len()];
        flip[0] = Some(false);
        let mut pending = vec![0];
        while let Some(i) = pending.pop() {
            for &(next, reverse) in links[i].iter().flatten() {
                let sign = flip[i].unwrap() ^ reverse;
                let n = next as usize;
                if let Some(known) = flip[n] {
                    ensure!(
                        known == sign,
                        "nonorientable patch at {}",
                        self.positions[self.faces[n][0] as usize]
                    );
                } else {
                    flip[n] = Some(sign);
                    pending.push(n);
                }
            }
        }
        ensure!(
            flip.iter().all(Option::is_some),
            "disconnected patch network"
        );
        let mut seen = vec![usize::MAX; self.faces.len()];
        for (v, &(first, size)) in fan.iter().enumerate() {
            pending.push(first);
            let mut visited = 0;
            while let Some(i) = pending.pop() {
                if seen[i] == v {
                    continue;
                }
                seen[i] = v;
                visited += 1;
                let at = self.faces[i]
                    .iter()
                    .position(|&id| id as usize == v)
                    .context("invalid face adjacency")?;
                for k in [at, (at + 2) % 3] {
                    if let Some((next, _)) = links[i][k] {
                        pending.push(next as usize);
                    }
                }
            }
            ensure!(
                visited == size,
                "nonmanifold vertex at {}",
                self.positions[v]
            );
        }
        Ok(flip.into_iter().flatten().collect())
    }
}
