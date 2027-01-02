use crate::{based, extension, parent, project, scene::Project};
use anyhow::{Result, ensure};
use std::{fs, path::Path};

pub fn migrate(input: &Path, output: &Path) -> Result<()> {
    extension(input, "qw")?;
    let standalone = input.is_file();
    let bytes = if standalone {
        fs::read(input)?
    } else {
        project::bytes(input)?
    };
    let mut data: serde_json::Value = serde_json::from_slice(&bytes)?;
    if standalone {
        ensure!(data["version"] == 3, "expected standalone version 3");
        data["version"] = serde_json::json!(4);
    }
    ensure!(data["version"] == 4, "expected project version 4");
    for edit in data["history"]
        .as_array_mut()
        .ok_or_else(|| anyhow::anyhow!("missing history"))?
    {
        if edit.get("group").is_some() {
            for step in edit["group"]["edits"]
                .as_array_mut()
                .ok_or_else(|| anyhow::anyhow!("missing edits"))?
            {
                upgrade_step(step)?;
            }
        } else {
            upgrade_step(edit)?;
        }
    }
    data["version"] = serde_json::json!(5);
    let mut old = Project::read(&serde_json::to_vec(&data)?)?;
    if let Some(source) = &old.source {
        old.source = Some(based(&parent(input).join(source), parent(output))?);
    }
    let dest = project::New::prepare(output)?;
    project::update(&old, &dest.stage)?;
    project::load(&dest.stage)?;
    dest.publish()
}

fn upgrade_step(step: &mut serde_json::Value) -> Result<()> {
    if let Some(prototype) = step
        .pointer_mut("/assembly/prototype")
        .and_then(|v| v.as_array_mut())
    {
        for item in prototype {
            upgrade_step(item)?;
        }
    }
    if let Some(t) = step.get("translate") {
        ensure!(
            step.as_object().is_some_and(|m| m.len() == 1)
                && t.as_object().is_some_and(|m| m.len() == 2),
            "invalid translation"
        );
        *step = serde_json::json!({"transform":{"objects":[t["object"]],"scale":[1.,1.,1.],"translate":t["delta"]}});
    }
    ensure!(
        !matches!(
            step.pointer("/stroke/brush").and_then(|s| s.as_str()),
            Some("inflate" | "crease")
        ),
        "retired geometry brush in history, replace it with a surface field before migration"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convert_prototype_translations_and_reject_retired_brushes() -> Result<()> {
        let mut assembly = serde_json::json!({"assembly":{"prototype":[{"translate":{"object":"cap","delta":[3,0,1]}}]}});
        upgrade_step(&mut assembly)?;
        let step = &assembly["assembly"]["prototype"][0];
        assert_eq!(step["transform"]["objects"], serde_json::json!(["cap"]));
        assert_eq!(step["transform"]["translate"], serde_json::json!([3, 0, 1]));
        serde_json::from_value::<crate::scene::Edit>(step.clone())?;
        for brush in ["inflate", "crease"] {
            assert!(upgrade_step(&mut serde_json::json!({"stroke":{"brush":brush}})).is_err());
        }
        Ok(())
    }

    #[test]
    fn standalone_project_is_only_converted_explicitly() -> Result<()> {
        let root = std::env::temp_dir().join(format!("qw-migrate-{}", getrandom::u64().unwrap()));
        fs::create_dir(&root)?;
        let input = root.join("original.qw");
        let out = root.join("other/converted.qw");
        fs::create_dir(root.join("other"))?;
        fs::write(root.join("source.glb"), b"linked")?;
        let data = br#"{"version":3,"source":"source.glb","cursor":0,"history":[{"density":16}]}"#;
        fs::write(&input, data)?;
        assert!(project::load(&input).is_err());
        migrate(&input, &out)?;
        assert_eq!(fs::read(&input)?, data);
        let project = project::load(&out)?;
        assert_eq!(project.cursor, 0);
        assert_eq!(project.history.len(), 1);
        assert_eq!(
            fs::read(parent(&out).join(project.source.unwrap()))?,
            b"linked"
        );
        assert!(!out.join("cache").exists());
        assert!(migrate(&input, &out).is_err());
        let invalid = root.join("invalid.qw");
        for bad in [
            r#"{"version":3,"cursor":1,"history":[]}"#,
            r#"{"version":2,"cursor":0,"history":[]}"#,
        ] {
            fs::write(&input, bad)?;
            assert!(migrate(&input, &invalid).is_err());
            assert!(!invalid.exists());
        }
        assert_eq!(fs::read_dir(&root)?.count(), 3);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
