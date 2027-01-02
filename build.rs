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
    let root = Path::new("docs/agents");
    let mut topics = std::collections::BTreeSet::new();
    let mut generated = String::from("&[");
    for link in fs::read_to_string(root.join("index.md"))?.lines() {
        let topic = link
            .strip_prefix("- [")
            .and_then(|s| s.split_once(']'))
            .expect("topic link")
            .0;
        assert!(
            !topic.is_empty()
                && topic
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        );
        assert_eq!(link, format!("- [{topic}]({topic}.json)"));
        assert!(topics.insert(topic.to_owned()), "duplicate topic {topic}");
        let data = fs::read_to_string(root.join(format!("{topic}.json")))?;
        generated.push_str(&format!("({topic:?},{data:?}),"));
    }
    assert!(!topics.is_empty());
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "json") {
            assert!(
                topics.contains(path.file_stem().unwrap().to_str().unwrap()),
                "unindexed topic {path:?}"
            );
        }
    }
    generated.push(']');
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("topics.rs"),
        generated,
    )?;
    let mut hash = blake3::Hasher::new();
    for input in [
        "Cargo.toml",
        "Cargo.lock",
        "build.rs",
        "src",
        "docs/agents",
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
