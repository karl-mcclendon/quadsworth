use crate::{
    mesh::{Frame, Mesh},
    scene::{Edit, Objects, Project},
};
use anyhow::{Context, Result, ensure};
use blake3::{Hash, Hasher};
use bytemuck::Pod;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const BUDGET: u64 = 128 * 1024 * 1024;

pub struct Cache {
    root: PathBuf,
    keep: Vec<Hash>,
    restored: Option<usize>,
    stored: bool,
    usage: Option<Usage>,
}

impl Cache {
    pub fn new(dir: &Path) -> Self {
        Self {
            root: dir.join("cache"),
            keep: Vec::new(),
            restored: None,
            stored: false,
            usage: None,
        }
    }

    pub fn restore(
        &mut self,
        project: &Project,
        source: Option<&[u8]>,
        max_cursor: usize,
    ) -> Option<Objects> {
        let mut hasher = Hasher::new();
        let base = (
            env!("QUADSWORTH_BUILD"),
            project.version,
            &project.primitive,
            source.map(|s| *blake3::hash(s).as_bytes()),
        );
        serde_json::to_writer(&mut hasher, &base).ok()?;
        let mut keys = vec![hasher.finalize()];
        let cursor = project.cursor;
        let mut first = 0;
        for (i, edit) in project.history.iter().take(cursor + 1).enumerate() {
            if i < cursor
                && edit
                    .steps()
                    .iter()
                    .any(|e| matches!(e, Edit::Density(_) | Edit::Revise(_)))
            {
                first = i + 1;
            }
            serde_json::to_writer(&mut hasher, edit).ok()?;
            keys.push(hasher.finalize());
        }
        self.keep = [
            Some(cursor),
            cursor.checked_sub(1),
            Some(cursor + 1),
            cursor.checked_sub(2),
        ]
        .into_iter()
        .flatten()
        .filter_map(|i| keys.get(i).copied())
        .collect();
        if !self.root.symlink_metadata().ok()?.is_dir() {
            return None;
        }
        for index in (first..=max_cursor).rev() {
            let key = &keys[index];
            let path = self.root.join(filename(key));
            if let Ok(parts) = read(&path, key) {
                self.restored = Some(index);
                return Some(parts);
            }
        }
        None
    }

    pub fn start(&self) -> usize {
        self.restored.unwrap_or(0)
    }

    pub fn checkpoint(&mut self, parts: &Objects, edits: usize) {
        if self.restored != Some(edits) {
            self.stored = self.store(parts).is_ok();
        }
        self.usage = prune(&self.root, &self.keep).ok();
    }

    pub fn fork(&self, project: &Path) -> Result<()> {
        let name = filename(self.keep.first().context("missing cache key")?);
        let src = self.root.join(&name);
        ensure!(self.root.symlink_metadata()?.is_dir() && src.symlink_metadata()?.is_file());
        let dest = Self::new(project);
        dest.prepare()?;
        let path = dest.root.join(name);
        if let Err(e) = fs::copy(src, &path) {
            let _ = fs::remove_file(path);
            return Err(e.into());
        }
        Ok(())
    }

    fn prepare(&self) -> Result<()> {
        let root = &self.root;
        if let Err(e) = fs::create_dir(root)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
        ensure!(root.symlink_metadata()?.is_dir());
        if let Ok(mut ignore) = File::create_new(root.join(".gitignore")) {
            ignore.write_all(b"*\n")?;
        }
        Ok(())
    }

    fn store(&self, parts: &Objects) -> Result<()> {
        let root = &self.root;
        let key = self.keep.first().context("missing cache key")?;
        let payload: usize = parts
            .values()
            .map(|m| {
                size_of_val(m.p.as_slice())
                    + size_of_val(m.f.as_slice())
                    + size_of_val(m.colors.as_slice())
                    + size_of_val(m.mask.as_slice())
            })
            .sum();
        ensure!((payload as u64) < BUDGET);
        self.prepare()?;
        let path = root.join(filename(key));
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = File::create_new(&tmp)?;
        let result = write(&mut file, key, parts).and_then(|_| {
            drop(file);
            Ok(fs::rename(&tmp, &path)?)
        });
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    pub fn report(&self, edits: usize) -> Value {
        let status = match self.restored {
            Some(i) if i == edits => "hit",
            Some(_) => "partial",
            None => "miss",
        };
        json!({"status":status, "restored":self.restored, "replayed":edits - self.start(), "stored":self.stored,"budget_bytes":BUDGET,"usage":self.usage})
    }
}

fn filename(key: &Hash) -> String {
    format!("{}.qwc", key.to_hex())
}

#[derive(Serialize)]
struct Usage {
    bytes: u64,
    checkpoints: usize,
    pruned: usize,
}

fn prune(root: &Path, keep: &[Hash]) -> Result<Usage> {
    ensure!(root.symlink_metadata()?.is_dir());
    let mut remaining = BUDGET;
    let mut retained = Vec::new();
    for key in keep {
        let path = root.join(filename(key));
        if let Ok(meta) = path.symlink_metadata()
            && meta.is_file()
            && meta.len() <= remaining
        {
            remaining -= meta.len();
            retained.push(path);
        }
    }
    let mut pruned = 0;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_some_and(|s| s == "qwc")
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| Hash::from_hex(s).is_ok())
            && entry.file_type().is_ok_and(|ty| ty.is_file())
            && !retained.contains(&path)
        {
            fs::remove_file(path)?;
            pruned += 1;
        }
    }
    Ok(Usage {
        bytes: BUDGET - remaining,
        checkpoints: retained.len(),
        pruned,
    })
}

#[derive(Serialize, Deserialize)]
struct Header {
    name: String,
    vertices: usize,
    triangles: usize,
    marks: BTreeMap<String, u32>,
    frame: Frame,
    sphere: Option<(Vec3, f32)>,
}

fn write(file: &mut File, key: &Hash, parts: &Objects) -> Result<()> {
    let mut hash = Hasher::new();
    hash.update(key.as_bytes());
    let mut remaining = BUDGET - 32;
    for (name, mesh) in parts {
        let header = serde_json::to_vec(&Header {
            name: name.clone(),
            vertices: mesh.p.len(),
            triangles: mesh.f.len(),
            marks: mesh.marks.clone(),
            frame: mesh.frame.context("missing frame")?,
            sphere: mesh.sphere,
        })?;
        for chunk in [
            &(header.len() as u64).to_le_bytes()[..],
            &header,
            bytemuck::cast_slice(&mesh.p),
            bytemuck::cast_slice(&mesh.f),
            bytemuck::cast_slice(&mesh.mask),
            bytemuck::cast_slice(&mesh.colors),
        ] {
            ensure!(chunk.len() as u64 <= remaining);
            remaining -= chunk.len() as u64;
            hash.update(chunk);
            file.write_all(chunk)?;
        }
    }
    file.write_all(hash.finalize().as_bytes())?;
    Ok(())
}

fn take<'a>(data: &mut &'a [u8], len: usize) -> Result<&'a [u8]> {
    let (chunk, rest) = data.split_at_checked(len).context("truncated checkpoint")?;
    *data = rest;
    Ok(chunk)
}

fn array<T: Pod + Default>(data: &mut &[u8], len: usize) -> Result<Vec<T>> {
    let bytes = take(
        data,
        len.checked_mul(size_of::<T>()).context("array too large")?,
    )?;
    let mut values = vec![T::default(); len];
    bytemuck::cast_slice_mut(&mut values).copy_from_slice(bytes);
    Ok(values)
}

fn read(path: &Path, key: &Hash) -> Result<Objects> {
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file() && (33..=BUDGET).contains(&meta.len()));
    let file = File::open(path)?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    (&file).take(meta.len()).read_to_end(&mut bytes)?;
    ensure!(bytes.len() == meta.len() as usize);
    let (mut data, checksum) = bytes.split_at(bytes.len() - 32);
    ensure!(
        Hasher::new()
            .update(key.as_bytes())
            .update(data)
            .finalize()
            .as_bytes()
            == checksum
    );
    let mut parts = Objects::new();
    while !data.is_empty() {
        let len = u64::from_le_bytes(take(&mut data, 8)?.try_into()?);
        let h: Header = serde_json::from_slice(take(&mut data, len.try_into()?)?)?;
        let mesh = Mesh {
            p: array(&mut data, h.vertices)?,
            f: array(&mut data, h.triangles)?,
            mask: array(&mut data, h.vertices)?,
            colors: array(&mut data, h.vertices)?,
            marks: h.marks,
            frame: Some(h.frame),
            sphere: h.sphere,
            shading: None,
            finish: None,
        };
        mesh.check()?;
        ensure!(h.frame.center.is_finite() && h.frame.span.is_finite() && h.frame.span > 0.);
        ensure!(
            mesh.sphere
                .is_none_or(|(p, r)| p.is_finite() && r.is_finite() && r > 0.)
        );
        ensure!(mesh.mask.iter().all(|x| (0.0..=1.0).contains(x)));
        ensure!(
            mesh.f
                .iter()
                .flatten()
                .chain(mesh.marks.values())
                .all(|&i| (i as usize) < h.vertices)
        );
        ensure!(parts.insert(h.name, mesh).is_none());
    }
    Ok(parts)
}
