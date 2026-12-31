use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn normalized(path: &Path) -> Result<PathBuf> {
    if path.try_exists()? {
        return Ok(path.canonicalize()?);
    }
    let dir = crate::parent(path);
    let base = if dir.try_exists()? {
        dir.canonicalize()?
    } else {
        normalized(dir)?
    };
    Ok(base.join(path.file_name().context("missing output filename")?))
}

pub fn same_file(a: &Path, b: &Path) -> Result<bool> {
    if a == b {
        return Ok(true);
    }
    if !a.try_exists()? || !b.try_exists()? {
        return Ok(normalized(a)? == normalized(b)?);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (a, b) = (fs::metadata(a)?, fs::metadata(b)?);
        Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
    }
    #[cfg(not(unix))]
    {
        Ok(a.canonicalize()? == b.canonicalize()?)
    }
}

#[derive(Default)]
pub struct Plan {
    pub inputs: Vec<PathBuf>,
    pub outputs: Vec<PathBuf>,
}
impl Plan {
    pub fn check(&self) -> Result<()> {
        for (i, out) in self.outputs.iter().enumerate() {
            ensure!(
                !out.is_symlink() && (!out.try_exists()? || out.is_file()),
                "expected a regular output file: {}",
                out.display()
            );
            for other in self.inputs.iter().chain(&self.outputs[..i]) {
                ensure!(
                    !same_file(out, other)?,
                    "output {} conflicts with {}",
                    out.display(),
                    other.display()
                );
            }
        }
        Ok(())
    }
}
pub fn outside(path: &Path, dir: Option<&Path>) -> Result<()> {
    if let Some(dir) = dir {
        ensure!(
            !normalized(path)?.starts_with(normalized(dir)?),
            "preview conflicts with artifact directory"
        );
    }
    Ok(())
}
