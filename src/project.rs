use crate::{extension, parent, scene::Project};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn manifest(path: &Path) -> PathBuf {
    path.join("project.json")
}

pub fn bytes(path: &Path) -> Result<Vec<u8>> {
    extension(path, "qw")?;
    ensure!(
        path.is_dir(),
        "expected a .qw project directory at {}. Use 'quadsworth migrate' for standalone version 3 files",
        path.display()
    );
    let file = manifest(path);
    ensure!(
        file.symlink_metadata()
            .with_context(|| file.display().to_string())?
            .is_file(),
        "expected a regular project manifest at {}",
        file.display()
    );
    fs::read(&file).with_context(|| file.display().to_string())
}

pub fn load(path: &Path) -> Result<Project> {
    Project::read(&bytes(path)?)
}

pub fn update(project: &Project, path: &Path) -> Result<()> {
    crate::write_atomic(&manifest(path), &serde_json::to_vec(project)?)
}

pub struct New<'a> {
    pub stage: PathBuf,
    dest: &'a Path,
}

impl<'a> New<'a> {
    pub fn prepare(dest: &'a Path) -> Result<Self> {
        extension(dest, "qw")?;
        ensure!(
            !dest.try_exists()? && !dest.is_symlink(),
            "project already exists: {}",
            dest.display()
        );
        let id = getrandom::u64().map_err(|e| anyhow::anyhow!("{e}"))?;
        let stage = parent(dest).join(format!(".creating-{id:016x}.qw"));
        fs::create_dir(&stage).with_context(|| dest.display().to_string())?;
        Ok(Self { stage, dest })
    }

    pub fn publish(self) -> Result<()> {
        ensure!(
            !self.dest.try_exists()? && !self.dest.is_symlink(),
            "project already exists: {}",
            self.dest.display()
        );
        fs::rename(&self.stage, self.dest)?;
        Ok(())
    }

    pub fn finish(self, project: &Project) -> Result<()> {
        update(project, &self.stage)?;
        self.publish()
    }
}

impl Drop for New<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.stage);
    }
}

pub fn create(project: &Project, path: &Path) -> Result<()> {
    New::prepare(path)?.finish(project)
}

pub fn lock(path: &Path) -> Result<fs::File> {
    extension(path, "qw")?;
    ensure!(
        path.is_dir(),
        "expected a .qw project directory at {}",
        path.display()
    );
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let guard = options.open(path.join(".write.lock"))?;
    ensure!(guard.metadata()?.is_file(), "expected regular lock file");
    guard.lock()?;
    Ok(guard)
}

pub fn revision(data: &[u8], project: &Project, path: &Path) -> Result<String> {
    let source = project.source.as_ref().map(|p| parent(path).join(p));
    Ok(
        crate::session::revision(crate::session::file_key(data, &[])?, source.as_deref())?
            .to_hex()
            .to_string(),
    )
}
