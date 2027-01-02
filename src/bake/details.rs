use super::*;
use crate::{
    reference_camera::Camera,
    reference_raster,
    scene::{Edit, Project},
};
#[derive(clap::Args)]
pub struct Options {
    source: PathBuf,
    #[arg(long, value_delimiter = ',', required = true)]
    candidates: Vec<String>,
    #[arg(long, value_delimiter = ',', required = true)]
    onto: Vec<String>,
    #[arg(long, value_delimiter = ',')]
    protect: Vec<String>,
    #[arg(long)]
    max_mm: f32,
    #[arg(long)]
    gap_mm: f32,
    #[arg(long, default_value_t = 1024)]
    size: usize,
    #[arg(long, default_value_t = 0)]
    max_silhouette_px: usize,
    #[arg(long)]
    output: Option<PathBuf>,
    #[arg(long)]
    poses: Option<PathBuf>,
}
impl Options {
    pub fn run(&self, no_cache: bool) -> Result<()> {
        ensure!(
            self.max_mm > 0. && self.gap_mm > 0. && (64..=4096).contains(&self.size),
            "positive bounds and 64..4096 pixels required"
        );
        let (model, _) = Session::default().model(&self.source, &[], no_cache)?;
        let parts = &model.parts;
        let bends = self
            .poses
            .as_deref()
            .map(|p| retopo::poses::Suite::read(p, parts))
            .transpose()?;
        let selected = scene::selection(parts, &self.candidates)?;
        let receivers = scene::selection(parts, &self.onto)?;
        let mut fixed = BTreeSet::new();
        if !self.protect.is_empty() {
            fixed = scene::selection(parts, &self.protect)?;
        }
        let mut combined = Mesh::default();
        let mut names = vec![];
        for &r in &receivers {
            combined.append(&parts[r]);
            names.extend(std::iter::repeat_n(r, parts[r].f.len()));
        }
        let surface = Projector::new(&combined, "receivers")?;
        let mut proposed = BTreeMap::new();
        let mut findings = BTreeMap::new();
        for name in selected {
            let m = &parts[name];
            let [lo, hi] = m.bounds();
            let length = lo.distance(hi);
            let mut gap = 0.0f32;
            let mut reason = "transfer";
            if fixed.contains(name)
                || receivers.contains(name)
                || !m.marks.is_empty()
                || m.mask.iter().any(|&v| v > 0.)
            {
                reason = "protected";
            } else if bends
                .as_ref()
                .is_some_and(|b| m.p.iter().any(|p| b.eligible(name, *p)))
            {
                reason = "deformation";
            } else if length > self.max_mm {
                reason = "size";
            } else {
                let mut onto = BTreeSet::new();
                for &p in &m.p {
                    let h = surface.anchor(p.as_dvec3())?;
                    gap = gap.max(h.point.distance(p.as_dvec3()) as f32);
                    onto.insert(names[h.face]);
                }
                if gap > self.gap_mm {
                    reason = "gap";
                } else if onto.len() != 1 {
                    reason = "multiple supports";
                } else {
                    let support = *onto.first().unwrap();
                    if bends
                        .as_ref()
                        .is_some_and(|b| m.p.iter().any(|p| b.eligible(support, *p)))
                    {
                        reason = "deformation";
                    } else {
                        proposed.insert(name, support);
                    }
                }
            }
            findings.insert(name,json!({"decision":reason,"extent_mm":length,"gap_mm":if reason=="size"||reason=="protected"{None}else{Some(gap)},"silhouette_px":0}));
        }
        let [lo, hi] = parts.values().fold(
            [Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)],
            |[a, b], m| {
                let [l, h] = m.bounds();
                [a.min(l), b.max(h)]
            },
        );
        let n = self.size;
        let keys: Vec<_> = parts.keys().map(String::as_str).collect();
        let mut silhouettes = BTreeMap::<&str, usize>::new();
        for axes in [
            [Vec3::X, Vec3::Y, Vec3::Z],
            [Vec3::Z, Vec3::Y, -Vec3::X],
            [Vec3::X, Vec3::Z, -Vec3::Y],
        ] {
            let cam = Camera {
                axes,
                origin: Vec2::splat(n as f32 / 2.),
                center: (hi + lo) * 0.5,
                distance: None,
                scale: (hi - lo).max_element() / (n - 2) as f32,
            };
            let full = reference_raster::raster(parts, &cam, [0, 0, n, n], false)?;
            let reduced =
                reference_raster::selected(parts, &cam, [0, 0, n, n], false, false, |s| {
                    !proposed.contains_key(s)
                })?;
            for (a, b) in full.into_iter().zip(reduced) {
                if let (Some(hit), None) = (a, b) {
                    *silhouettes.entry(keys[hit.object as usize]).or_default() += 1;
                }
            }
        }
        let mut rules = BTreeMap::<_, Vec<_>>::new();
        proposed.retain(|name, _| {
            let v = silhouettes.get(name).copied().unwrap_or(0);
            let row = findings.get_mut(name).unwrap();
            row["silhouette_px"] = json!(v);
            if v > self.max_silhouette_px {
                row["decision"] = json!("silhouette");
                false
            } else {
                true
            }
        });
        for (name, base) in &proposed {
            rules.entry(base).or_default().push(name);
        }
        if let Some(path) = &self.output {
            ensure!(
                path.extension().is_some_and(|e| e == "qw") && !proposed.is_empty(),
                "need a .qw destination and eligible details"
            );
            let edits = parts
                .iter()
                .filter(|(k, _)| !proposed.contains_key(k.as_str()))
                .map(|(name, m)| Edit::Indexed(Box::new(retopo::Indexed::snapshot(name, m))))
                .collect();
            let project = Project {
                version: Project::VERSION,
                source: None,
                primitive: None,
                cursor: 1,
                history: vec![Edit::Group {
                    name: format!("transfer details {}", model.key),
                    edits,
                }],
            };
            crate::project::create(&project, path)?;
        }
        let rules: Vec<_> = rules
            .into_iter()
            .map(|(r, d)| json!({"objects":[r],"details":d,"cage_mm":self.gap_mm}))
            .collect();
        println!(
            "{}",
            json!({"source_revision":model.key.to_hex().to_string(),"output":self.output,"triangles_saved":proposed.keys().map(|k|parts[*k].f.len()).sum::<usize>(),"plan":{"rules":rules},"findings":findings,"poses_tested":0,"views":3})
        );
        Ok(())
    }
}
