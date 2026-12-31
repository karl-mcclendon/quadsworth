use std::{env, fs, path::Path};

fn fingerprint(path: &Path, hash: &mut blake3::Hasher) -> std::io::Result<()> {
    if path.is_dir() {
        let mut paths = fs::read_dir(path)?
            .map(|entry| entry.map(|e| e.path()))
            .collect::<Result<Vec<_>, _>>()?;
        paths.sort();
        for child in paths {
            fingerprint(&child, hash)?;
        }
    } else if path.is_file() {
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update(blake3::hash(&fs::read(path)?).as_bytes());
    }
    Ok(())
}

fn main() -> std::io::Result<()> {
    let mut hash = blake3::Hasher::new();
    for input in [
        "Cargo.toml",
        "Cargo.lock",
        "build.rs",
        "src",
        "examples/lighting/studio.json",
    ] {
        println!("cargo::rerun-if-changed={input}");
        fingerprint(Path::new(input), &mut hash)?;
    }
    for key in ["TARGET", "PROFILE", "OPT_LEVEL", "CARGO_ENCODED_RUSTFLAGS"] {
        hash.update(env::var(key).unwrap_or_default().as_bytes());
    }
    println!("cargo::rustc-env=QUADSWORTH_BUILD={}", hash.finalize());
    Ok(())
}
