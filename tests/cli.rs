use serde_json::Value;
use std::{fs, process::Command};

fn runner(dir: &std::path::Path) -> impl Fn(&str, bool) -> Value {
    fs::create_dir(dir).unwrap();
    move |line: &str, success: bool| {
        let output = Command::new(env!("CARGO_BIN_EXE_quadsworth"))
            .current_dir(dir)
            .arg("--no-daemon")
            .args(line.split_whitespace())
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            success,
            "{line}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if success {
            serde_json::from_slice::<Value>(&output.stdout).unwrap()
        } else {
            Value::Null
        }
    }
}

#[test]
fn non_destructive_sculpt() {
    let dir = std::env::temp_dir().join(format!("quadsworth-test-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    let base = ok("new a.qw --segments 128");
    assert_eq!(base["triangles"], 16128);
    let mut project: Value =
        serde_json::from_slice(&fs::read(dir.join("a.qw/project.json")).unwrap()).unwrap();
    assert_eq!(project["version"], 5);
    assert!(project.get("marks").is_none() && project.get("frame").is_none());
    project["version"] = 2.into();
    fs::create_dir(dir.join("obsolete.qw")).unwrap();
    fs::write(dir.join("obsolete.qw/project.json"), project.to_string()).unwrap();
    run("inspect obsolete.qw", false);
    run("new a.qw", false);
    ok(r#"apply a.qw [{"mark":{"name":"pole","at":"front:512,512"}}]"#);
    let pole = ok("pick a.qw pole")["hit"]["point"][2].as_f64().unwrap();
    ok(r#"apply a.qw [{"stroke":{"brush":"mask","at":"pole","radius":14,"amount":1}}]"#);
    fs::write(
        dir.join("retired.json"),
        r#"[{"brush":"grab","at":"pole","radius":20,"delta":"0,0,3"}]"#,
    )
    .unwrap();
    run("apply a.qw retired.json", false);
    for record in [
        r#"{"brush":"smooth","at":"pole","radius":20,"amount":0.5}"#,
        r#"{"stroke":{"brush":"grab","at":"pole","radius":20,"amount":1}}"#,
        r#"{"stroke":{"brush":"smooth","at":"pole","radius":20,"amount":0.5,"delta":null}}"#,
    ] {
        fs::write(dir.join("retired.json"), format!("[{record}]")).unwrap();
        run("apply a.qw retired.json", false);
    }
    fs::write(
        dir.join("smooth.json"),
        r#"[{"stroke":{"brush":"smooth","at":"pole","radius":20,"amount":0.3}}]"#,
    )
    .unwrap();
    ok("apply a.qw smooth.json");
    let depth = || ok("pick a.qw pole")["hit"]["point"][2].as_f64().unwrap();
    assert_eq!(pole, depth());
    ok(r#"apply a.qw [{"clear":{}}]"#);
    ok(r#"apply a.qw [{"solve":{"support":[22,22,22],"constraints":[{"at":"pole","z":53}]}}]"#);
    assert!((depth() - pole - 3.).abs() < 0.001);
    ok("undo a.qw");
    assert_eq!(pole, depth());
    ok("redo a.qw");
    assert!((depth() - pole - 3.).abs() < 0.001);
    ok("undo a.qw");
    ok(r#"apply a.qw [{"mark":{"name":"ridge","at":"front:512,582"}}]"#);
    run("redo a.qw", false);
    ok(
        r#"apply a.qw [{"stroke":{"brush":"smooth","at":"ridge","via":["front:512,590"],"to":"front:512,620","radius":6,"amount":0.3}}]"#,
    );
    assert_eq!(ok(r#"apply a.qw [{"density":256}]"#)["triangles"], 65024);
    assert_eq!(ok("undo a.qw")["triangles"], 16128);
    let state = fs::read(dir.join("a.qw/project.json")).unwrap();
    fs::write(dir.join("bad.json"),r#"[{"stroke":{"brush":"smooth","at":"pole","amount":1,"radius":15}},{"stroke":{"brush":"smooth","at":"missing","radius":9,"amount":0.2}}]"#).unwrap();
    run("apply a.qw bad.json", false);
    run(
        r#"apply a.qw [{"stroke":{"brush":"grab","at":"point","radius":-1,"delta":[1,2,3]}}]"#,
        false,
    );
    run("pick a.qw front:0,0", false);
    assert_eq!(state, fs::read(dir.join("a.qw/project.json")).unwrap());
    ok("export a.qw a.glb");
    let data = fs::read(dir.join("a.glb")).unwrap();
    assert_eq!(&data[0..4], b"glTF");
    let u32_at = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap()) as usize;
    assert_eq!(u32_at(8), data.len());
    let header: Value = serde_json::from_slice(&data[20..20 + u32_at(12)]).unwrap();
    assert_eq!(header["accessors"][2]["count"], 16128 * 3);
    ok("new imported.qw --from a.glb");
    assert_eq!(ok("inspect imported.qw")["triangles"], 16128);
    run("export imported.qw a.glb", false);
    ok("fork imported.qw variant.qw");
    let source = fs::read(dir.join("imported.qw/project.json")).unwrap();
    let mut jobs: Vec<_> = ["variant.qw", "a.qw"]
        .iter()
        .map(|project| {
            Command::new(env!("CARGO_BIN_EXE_quadsworth"))
                .current_dir(&dir)
                .args([
                    "apply",
                    project,
                    r#"[{"sphere":{"name":"insert","center":[0,0,43],"radius":12,"segments":64}}]"#,
                ])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for job in &mut jobs {
        assert!(job.wait().unwrap().success());
    }
    assert_eq!(
        source,
        fs::read(dir.join("imported.qw/project.json")).unwrap()
    );
    assert!(ok("inspect imported.qw")["objects"]["insert"].is_null());
    assert_eq!(
        ok("pick variant.qw front:512,512 front:521,503 --object insert")["hits"]
            .as_object()
            .unwrap()
            .len(),
        2
    );
    fs::write(dir.join("slot.json"),r#"[{"fit":{"object":"base","target":"insert","outline":[[-5,-5],[-5,5],[5,5],[5,-5]],"profile":[[0,0],[1,1]],"blend":4}}]"#).unwrap();
    let before = ok("inspect variant.qw");
    let cut = ok("apply variant.qw slot.json");
    assert_ne!(cut["triangles"], before["triangles"]);
    assert_eq!(ok("undo variant.qw")["triangles"], before["triangles"]);
    assert_eq!(ok("redo variant.qw")["triangles"], cut["triangles"]);
    assert_eq!(
        ok("pick variant.qw front:512,512")["hit"]["object"],
        "insert"
    );
    fs::write(dir.join("finish.json"),r#"[
        {"paint":{"object":"insert","center":[0,0,55],"stops":[[0,[0.9,0.4,0.0]],[5,[0.2,0.1,0.0]]],"band":[2,4],"striation":[12,0.4,42]}},
        {"transform":{"objects":["insert"],"scale":[1,1,1],"translate":[-2,0,0]}},
        {"mirror":{"object":"insert","name":"copy"}}
    ]"#).unwrap();
    ok("apply variant.qw finish.json");
    ok("export variant.qw isolated.glb --only copy");
    ok("new isolated.qw --from isolated.glb");
    assert_eq!(ok("inspect isolated.qw")["triangles"], 3968);
    ok("undo variant.qw 3");
    ok("export variant.qw assembled.glb");
    ok("new roundtrip.qw --from assembled.glb");
    assert_eq!(
        ok("inspect roundtrip.qw")["objects"]
            .as_object()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(ok("inspect a.qw")["triangles"], 16128 + 3968);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn project_directories_own_their_checkpoints() {
    let dir = std::env::temp_dir().join(format!("quadsworth-project-{}", std::process::id()));
    let run = runner(&dir);
    run("new broken.qw --segments 3", false);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    run("new a.qw --segments 32", true);
    let cache = dir.join("a.qw/cache");
    let entries = || {
        fs::read_dir(&cache)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "qwc"))
            .collect::<Vec<_>>()
    };
    let first = entries().pop().unwrap();
    run("fork a.qw b.qw", true);
    assert!(
        dir.join("b.qw/cache")
            .join(first.file_name().unwrap())
            .is_file()
    );
    run(r#"apply a.qw [{"density":64}]"#, true);
    let old = entries().into_iter().find(|p| p != &first).unwrap();
    run("undo a.qw", true);
    assert!(old.exists());
    run(r#"apply a.qw [{"density":16}]"#, true);
    assert!(!old.exists());
    fs::File::options()
        .write(true)
        .open(&first)
        .unwrap()
        .set_len(128 * 1024 * 1024)
        .unwrap();
    run("inspect a.qw --no-cache", true);
    assert!(first.exists());
    let info = run("inspect a.qw --cache-info", true);
    assert_eq!(info["cache"]["status"], "hit");
    assert_eq!(info["cache"]["usage"]["pruned"], 1);
    assert_eq!(info["cache"]["usage"]["checkpoints"], 1);
    assert_eq!(
        info["cache"]["usage"]["bytes"],
        entries()[0].metadata().unwrap().len()
    );
    assert!(!first.exists());
    fs::remove_dir_all(&cache).unwrap();
    assert_eq!(
        run("inspect b.qw --cache-info", true)["cache"]["status"],
        "hit"
    );
    assert_eq!(
        run("inspect a.qw --cache-info", true)["cache"]["status"],
        "miss"
    );
    fs::rename(dir.join("a.qw"), dir.join("moved.qw")).unwrap();
    assert_eq!(
        run("inspect moved.qw --cache-info", true)["cache"]["status"],
        "hit"
    );
    assert_eq!(
        run("inspect moved.qw", true),
        run("inspect moved.qw --no-cache", true)
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn persistent_checkpoints() {
    let dir = std::env::temp_dir().join(format!("quadsworth-state-{}", std::process::id()));
    let run = runner(&dir);
    let info = |line: &str| run(&format!("{line} --cache-info"), true);
    let status = |line: &str| info(line)["cache"]["status"].clone();
    let root = dir.join("a.qw/cache");
    assert_eq!(status("new a.qw --segments 64 --no-cache"), "disabled");
    assert!(!root.exists());
    assert_eq!(status("inspect a.qw"), "miss");
    assert_eq!(status("inspect a.qw"), "hit");
    assert_eq!(
        run("inspect a.qw", true),
        run("inspect a.qw --no-cache", true)
    );
    let checkpoint = fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|ext| ext == "qwc"))
        .unwrap();
    let mut bytes = fs::read(&checkpoint).unwrap();
    bytes[50] ^= 1;
    fs::write(&checkpoint, &bytes).unwrap();
    assert_eq!(status("inspect a.qw --no-cache"), "disabled");
    assert_eq!(fs::read(&checkpoint).unwrap(), bytes);
    assert_eq!(status("inspect a.qw"), "miss");
    assert_eq!(status("inspect a.qw"), "hit");
    assert_eq!(
        status(r#"apply a.qw [{"mark":{"name":"tip","at":"front:512,512"}}]"#),
        "partial"
    );
    let update = info(
        r#"apply a.qw [{"solve":{"support":[22,22,22],"constraints":[{"at":"tip","z":53}]}}]"#,
    );
    assert_eq!(update["cache"]["restored"], 1);
    assert_eq!(update["cache"]["replayed"], 1);
    assert_eq!(status("undo a.qw"), "hit");
    assert_eq!(status("redo a.qw"), "hit");
    assert_eq!(status(r#"apply a.qw [{"density":128}]"#), "miss");
    assert_eq!(info("inspect a.qw")["triangles"], 16128);
    assert_eq!(status("undo a.qw"), "hit");
    fs::create_dir(dir.join("sub")).unwrap();
    assert_eq!(status("fork a.qw sub/b.qw"), "hit");
    assert_eq!(status("inspect sub/b.qw"), "hit");
    assert_eq!(
        status(
            r#"apply sub/b.qw [{"sphere":{"name":"extra","segments":16,"center":[1,2,3],"radius":8}}]"#
        ),
        "partial"
    );
    assert_eq!(
        info("inspect a.qw")["objects"].as_object().unwrap().len(),
        1
    );
    info("export sub/b.qw subset.glb --only extra");
    info("export sub/b.qw warm.glb");
    info("export sub/b.qw replay.glb --no-cache");
    assert_eq!(
        fs::read(dir.join("warm.glb")).unwrap(),
        fs::read(dir.join("replay.glb")).unwrap()
    );
    let mut log: Value =
        serde_json::from_slice(&fs::read(dir.join("a.qw/project.json")).unwrap()).unwrap();
    log["history"][1]["solve"]["constraints"][0]["z"] = 55.into();
    fs::write(
        dir.join("a.qw/project.json"),
        serde_json::to_vec(&log).unwrap(),
    )
    .unwrap();
    assert_eq!(status("inspect a.qw"), "partial");
    assert_eq!(
        run("inspect a.qw", true),
        run("inspect a.qw --no-cache", true)
    );
    let keep = root.join("unrelated.qwc");
    fs::write(&keep, b"keep").unwrap();
    for i in 0..260 {
        fs::write(root.join(format!("{i:064x}.qwc")), b"stale").unwrap();
    }
    assert_eq!(status("new other.qw --segments 16"), "miss");
    assert_eq!(status("inspect other.qw"), "hit");
    assert!(!dir.join(".quadsworth").exists());
    assert!(dir.join("other.qw/cache").is_dir());
    assert!(fs::read_dir(&root).unwrap().count() > 260);
    assert_eq!(status("inspect a.qw"), "hit");
    assert!(fs::read_dir(&root).unwrap().count() <= 6);
    assert_eq!(fs::read(keep).unwrap(), b"keep");
    fs::remove_dir_all(&root).unwrap();
    fs::write(&root, b"occupied").unwrap();
    assert_eq!(info("inspect a.qw")["cache"]["stored"], false);
    assert_eq!(fs::read(&root).unwrap(), b"occupied");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn linked_source_is_authoritative() {
    let dir = std::env::temp_dir().join(format!("quadsworth-source-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    ok("new a.qw --segments 32 --radius 125");
    ok("new b.qw --segments 32 --radius 375");
    ok("export a.qw src.glb");
    let path = dir.join("src.glb");
    let len = path.metadata().unwrap().len();
    ok("new model.qw --from src.glb");
    let before = ok("inspect model.qw --cache-info");
    assert_eq!(before["cache"]["status"], "hit");
    ok("export b.qw src.glb");
    assert_eq!(path.metadata().unwrap().len(), len);
    let after = ok("inspect model.qw --cache-info");
    assert_eq!(after["cache"]["status"], "miss");
    assert_ne!(before["frame"], after["frame"]);
    fs::remove_file(path).unwrap();
    run("inspect model.qw", false);
    fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn relational_modeling() {
    let dir = std::env::temp_dir().join(format!("quadsworth-geometry-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    ok("new model.qw --segments 128");
    ok(r#"apply model.qw [{"mark":{"name":"top","at":"xyz:0,0,50"}}]"#);
    ok(r#"apply model.qw [{"mark":{"name":"side","at":"xyz:19,0,46"}}]"#);
    let path = dir.join("model.qw/project.json");
    let original = fs::read(&path).unwrap();
    let solve = r#"apply model.qw [{"solve":{"support":[38,28,30],"mirror":true,"constraints":[{"at":"top","z":51},{"at":"side","relative_to":"top","x":20,"z":-4}]}}]"#;
    let preview = ok(&format!("{solve} --dry-run --cache-info"));
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["cache"]["stored"], false);
    assert!(
        preview["deformations"]["3"]["max_error_mm"]
            .as_f64()
            .unwrap()
            < 0.0001
    );
    assert!(
        preview["deformations"]["3"]["changed_vertices"]
            .as_u64()
            .unwrap()
            > 2
    );
    assert_eq!(original, fs::read(&path).unwrap());
    run(
        r#"apply model.qw [{"solve":{"support":[28,28,28],"pins":["top"],"constraints":[{"at":"top","z":52}]}}]"#,
        false,
    );
    run(
        r#"apply model.qw [{"solve":{"support":[28,28,28],"mirror":true,"constraints":[{"at":"top","x":1}]}}]"#,
        false,
    );
    run(
        r#"apply model.qw [{"solve":{"support":[5,5,5],"constraints":[{"at":"top","z":50},{"at":"top","z":52}]}}]"#,
        false,
    );
    run(
        r#"apply model.qw [{"solve":{"support":[5,5,5],"constraints":[{"at":"top","x":35}]}}]"#,
        false,
    );
    run(
        r#"apply model.qw [{"solve":{"support":[5,5,5],"constraints":[{"at":"top","zz":35}]}}]"#,
        false,
    );
    assert_eq!(original, fs::read(&path).unwrap());
    ok(solve);
    let delta = ok("measure model.qw top side")["measurement"].clone();
    assert_eq!(delta["from_mm"][2], 51.0);
    assert_eq!(delta["delta_mm"][0], 20.0);
    assert_eq!(delta["delta_mm"][2], -4.0);
    let opposite = ok("pick model.qw xyz:-20,0,47")["hit"]["point"].clone();
    assert!((opposite[0].as_f64().unwrap() + 20.).abs() < 0.001);
    assert!((opposite[2].as_f64().unwrap() - 47.).abs() < 0.001);
    ok("undo model.qw");
    let section = "section model.qw --along 1,0,0 --normal 0,0,1 --start -60 --end 60 --samples 5";
    let before = ok(section)["section_mm"].clone();
    assert_eq!(before[0][1], Value::Null);
    assert_eq!(before[2][1], 50.);
    fs::write(dir.join("curve.json"),r#"[{"profile":{"section":{"along":[1,0,0],"normal":[0,0,1]},"knots":[[-20,46],[0,48],[20,46]],"width":12,"depth":20,"blend":8}}]"#).unwrap();
    let curve = r#"apply model.qw [{"profile":{"section":{"along":[1,0,0],"normal":[0,0,1]},"knots":[[-20,46],[0,48],[20,46]],"width":12,"depth":20,"blend":8}}]"#;
    run(
        &curve.replace(r#""width":12"#, r#""width":12,"tolerance":0.00001"#),
        false,
    );
    let trial = ok(&format!(
        "{} --dry-run",
        curve.replace(r#""width":12"#, r#""width":12,"tolerance":0.5"#)
    ));
    let recipe = ok("apply model.qw curve.json --dry-run");
    assert_eq!(trial["deformations"], recipe["deformations"]);
    assert!(trial["deformations"]["3"]["max_error_mm"].as_f64().unwrap() < 0.5);
    assert_eq!(ok(section)["section_mm"], before);
    ok("apply model.qw curve.json");
    let after = ok(section)["section_mm"].clone();
    assert_eq!(after[2][1], 48.);
    assert_eq!(ok("pick model.qw xyz:0,0,-50")["hit"]["point"][2], -50.);
    ok("undo model.qw");
    assert_eq!(ok(section)["section_mm"], before);
    ok("redo model.qw");
    assert_eq!(ok(&format!("{section} --no-cache"))["section_mm"], after);
    run(
        "section model.qw --along 1,0,0 --normal 1,0,0 --start 0 --end 1",
        false,
    );
    ok(
        r#"apply model.qw [{"sphere":{"name":"other","segments":32,"center":[0,0,60],"radius":5}}]"#,
    );
    let distance = ok("measure model.qw top xyz:0,0,55 --to-object other");
    assert!((distance["measurement"]["distance_mm"].as_f64().unwrap() - 7.).abs() < 0.001);
    fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn constructed_assembly() {
    let dir = std::env::temp_dir().join(format!("quadsworth-assembly-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    let make = |name: &str, body: &str| fs::write(dir.join(name), body).unwrap();
    make(
        "body.json",
        r#"[
        {"loft":{"name":"case_main","rows":[[[2,1,0],[0,1,2],[-2,1,0],[0,1,-2]],[[2,-1,0],[0,-1,2],[-2,-1,0],[0,-1,-2]]],"steps":3,"around":8,"closed":true,"caps":true,"color":[0.2,0.4,0.6]}},
        {"frame":{"center":[0,0,0],"span":12}}
    ]"#,
    );
    make(
        "handle.json",
        r#"[
        {"frame":null},
        {"sweep":{"name":"case_handle","path":[[0,3,0,0.1,0.1],[2,3,0,0.1,0.12],[2,6,0,0.1,0.12],[0,6,0,0.1,0.1]],"steps":6,"segments":16,"closed":true,"up":[0,0,1],"color":[0.5,0.18,0.12]}},
        {"transform":{"objects":["case_handle"],"scale":[1,1,1],"translate":[-1,-2,0]}},
        {"tint":{"object":"case_main","multiply":[1,0.8,0.4]}}
    ]"#,
    );
    ok("compose part.qw --grouped body.json handle.json");
    let inspect = ok("inspect part.qw");
    assert_eq!(inspect["edits"], 2);
    assert_ne!(inspect["frame"]["span"], 12.0);
    assert_eq!(inspect["groups"]["2"]["steps"], 4);
    let audit = ok("audit part.qw --only case_*");
    assert_eq!(audit["audit"]["checked"], 2);
    assert_eq!(audit["audit"]["findings"], serde_json::json!({}));
    make("samples.json", "[[0,0,-8],[12,0,0],[0,0,8]]");
    let projection = ok("project part.qw --along 0,0,1 --points samples.json --only case_main");
    assert_eq!(projection["samples"][0]["offset_mm"], 10.0);
    assert!(projection["samples"][1].is_null());
    assert_eq!(projection["samples"][2]["offset_mm"], -6.0);
    run("audit part.qw --only typo*", false);
    ok("undo part.qw");
    let first = ok("inspect part.qw");
    assert_eq!(first["frame"]["span"], 12.0);
    assert_eq!(first["objects"].as_object().unwrap().len(), 1);
    ok("redo part.qw");
    assert_eq!(inspect, ok("inspect part.qw --no-cache"));
    make(
        "steel.json",
        r#"[{"name":"Steel","include":["case_*"],"roughness":0.31,"metallic":0.9}]"#,
    );
    ok("export part.qw packed.glb --layout steel.json");
    let glb = gltf::Gltf::open(dir.join("packed.glb")).unwrap();
    assert_eq!(glb.meshes().count(), 1);
    assert_eq!(glb.meshes().next().unwrap().name(), Some("Steel"));
    assert_eq!(
        glb.materials()
            .next()
            .unwrap()
            .pbr_metallic_roughness()
            .metallic_factor(),
        0.9
    );
    assert_eq!(
        ok("new baked.qw --from packed.glb")["triangles"],
        inspect["triangles"]
    );
    make(
        "bad.json",
        r#"[{"name":"Metal","include":["case_main"],"roughness":0.8}]"#,
    );
    run("export part.qw failed.glb --layout bad.json", false);
    assert!(!dir.join("failed.glb").exists());
    make(
        "bad.json",
        r#"[{"loft":{"name":"bad","rows":[[[1,2,3]],[]],"steps":1,"around":3,"color":[0,0,0]}}]"#,
    );
    run("apply part.qw bad.json", false);
    assert_eq!(inspect, ok("inspect part.qw"));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn persistent_clearance() {
    let dir = std::env::temp_dir().join(format!("quadsworth-clearance-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    let path = dir.join("a.qw/project.json");
    let gap = |v: Value, name: &str| v["clearances"][name]["after_mm"].as_f64().unwrap();
    let low = |v: Value, name: &str| v["objects"][name]["bounds_mm"][0][2].as_f64().unwrap();
    ok("new a.qw --segments 64 --radius 10");
    ok(r#"apply a.qw [{"sphere":{"name":"cover","segments":32,"center":[0,0,11],"radius":2}}]"#);
    ok(r#"apply a.qw [{"sphere":{"name":"cap","segments":32,"center":[0,0,14],"radius":1}}]"#);
    let state = fs::read(&path).unwrap();
    let place = r#"apply a.qw [{"clearance":{"name":"seat","objects":["cover"],"against":["base"],"along":[0,0,1],"gap":1.5,"fit":true}}]"#;
    let trial = ok(&format!("{place} --dry-run"));
    assert!((gap(trial, "seat") - 1.5).abs() < 0.001);
    assert_eq!(state, fs::read(&path).unwrap());
    ok(
        r#"apply a.qw [{"clearance":{"name":"button","objects":["cap"],"against":["cover"],"along":[0,0,1],"gap":0.5}}]"#,
    );
    ok(place);
    let start = ok("inspect a.qw");
    assert_eq!(start, ok("inspect a.qw --no-cache"));
    assert!((low(start.clone(), "cover") - 11.5).abs() < 0.001);
    assert!((low(start, "cap") - 16.).abs() < 0.001);
    fs::write(
        dir.join("up.json"),
        r#"[{"transform":{"objects":["base"],"scale":[1,1,1],"translate":[0,0,3]}}]"#,
    )
    .unwrap();
    ok("apply a.qw up.json");
    let raised = ok("inspect a.qw");
    assert!((low(raised.clone(), "cover") - 14.5).abs() < 0.001);
    assert!((low(raised.clone(), "cap") - 19.).abs() < 0.001);
    assert_eq!(raised, ok("inspect a.qw --no-cache"));
    let state = fs::read(&path).unwrap();
    run(
        &place.replace(r#""fit":true"#, r#""fit":true,"limit":1"#),
        false,
    );
    run(
        r#"apply a.qw [{"clearance":{"name":"bad","objects":["base"],"against":["cap"],"along":[0,0,-1],"gap":0.3}}]"#,
        false,
    );
    run(
        r#"apply a.qw [{"clearance":{"name":"bad","objects":["base"],"against":["base"],"along":[0,0,-1],"gap":1}}]"#,
        false,
    );
    run(
        r#"apply a.qw [{"clearance":{"name":"bad","objects":["cover"],"against":["base"],"along":[0,0,1],"gap":1,"low":[200,200,200]}}]"#,
        false,
    );
    run(r#"apply a.qw [{"release":{"name":"typo"}}]"#, false);
    assert_eq!(state, fs::read(&path).unwrap());
    ok("fork a.qw fork.qw");
    ok(r#"apply fork.qw [{"release":{"name":"seat"}}]"#);
    assert!((low(ok("inspect fork.qw"), "cover") - 9.).abs() < 0.001);
    ok(r#"apply a.qw [{"release":{"name":"seat"}}]"#);
    assert!((low(ok("inspect a.qw"), "cover") - 9.).abs() < 0.001);
    ok("undo a.qw");
    assert!((low(ok("inspect a.qw"), "cover") - 14.5).abs() < 0.001);
    ok("redo a.qw");
    ok(r#"apply a.qw [{"release":{"name":"button"}}]"#);
    assert!(ok("inspect a.qw").get("clearances").is_none());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn localized_clearance_and_smooth_join() {
    let dir = std::env::temp_dir().join(format!("quadsworth-union-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    ok("new part.qw --radius 5 --segments 32");
    ok(r#"apply part.qw [{"sphere":{"name":"lug","segments":32,"center":[6,0,0],"radius":4}}]"#);
    let join = r#"apply part.qw [{"join":{"name":"shell","objects":["base","lug"],"cell":0.4,"blend":1.5}}]"#;
    ok(&format!("{join} --dry-run"));
    assert_eq!(ok("audit part.qw")["audit"]["checked"], 2);
    ok(join);
    let audit = ok("audit part.qw");
    assert_eq!(audit["audit"]["checked"], 1);
    assert_eq!(audit["audit"]["findings"], serde_json::json!({}));
    ok("export part.qw a.glb");
    ok("undo part.qw");
    ok("redo part.qw");
    ok("export part.qw b.glb --no-cache");
    assert_eq!(
        fs::read(dir.join("a.glb")).unwrap(),
        fs::read(dir.join("b.glb")).unwrap()
    );
    fs::write(dir.join("plate.json"),r#"[{"loft":{"name":"panel","steps":32,"around":32,"color":[0,1,0],"rows":[[[-12,8,5],[12,8,5]],[[-12,-8,5],[12,-8,5]]]}}]"#).unwrap();
    ok("apply part.qw plate.json");
    let set = r#"apply part.qw [{"clearance":{"name":"pass","objects":["panel"],"against":["shell"],"along":[0,0,1],"gap":1,"radius":3,"low":[-4,-4,0],"high":[4,4,10]}}]"#;
    let v = ok(set);
    assert!(v["clearances"]["pass"]["after_mm"].as_f64().unwrap() >= 0.999);
    let count = v["clearances"]["pass"]["moved_vertices"].as_u64().unwrap();
    assert!(count > 0 && count < 1089);
    ok(&set.replace(r#""gap":1,"#, r#""gap":2,"#));
    let info = ok("inspect part.qw");
    assert!(info["clearances"]["pass"]["after_mm"].as_f64().unwrap() >= 1.999);
    assert_eq!(info["objects"]["panel"]["bounds_mm"][0][2], 5.);
    ok("export part.qw live.glb");
    ok("export part.qw replay.glb --no-cache");
    assert_eq!(
        fs::read(dir.join("live.glb")).unwrap(),
        fs::read(dir.join("replay.glb")).unwrap()
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn compare_registered_views_without_changing_geometry() {
    let dir = std::env::temp_dir().join(format!("quadsworth-refs-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    let mut pixels = vec![0; 100 * 100];
    for y in 0..100 {
        for x in 0..100 {
            if (x as f32 - 49.5).hypot(y as f32 - 49.5) < 20. {
                pixels[y * 100 + x] = 255;
            }
        }
    }
    let mut image = vec![];
    let mut encoder = png::Encoder::new(&mut image, 100, 100);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    fs::write(dir.join("ref.png"), &image).unwrap();
    ok("new ball.qw --radius 20");
    ok(r#"apply ball.qw [{"mark":{"name":"tip","at":"xyz:0,0,20"}}]"#);
    let before = fs::read(dir.join("ball.qw/project.json")).unwrap();
    ok("reference add set.qref first ref.png --origin 55,50 --scale 1");
    run("reference add set.qref first ref.png", false);
    ok("reference mark set.qref first tip 50,50");
    let initial =
        ok("compare ball.qw set.qref first --overlay overlay.png --heatmap diff.png --rows 10");
    fs::write(
        dir.join("baseline.json"),
        serde_json::to_vec(&initial).unwrap(),
    )
    .unwrap();
    let again = ok("compare ball.qw set.qref first --baseline baseline.json --columns 10 --runs");
    assert_eq!(again["comparison"]["mismatch_delta_px"], 0);
    assert_eq!(
        again["comparison"]["columns"][5]["reference"],
        serde_json::json!([30, 69])
    );
    assert_eq!(
        again["comparison"]["columns"][5]["reference_runs"],
        serde_json::json!([[30, 69]])
    );
    let c = &initial["comparison"];
    assert!(c["silhouette_iou"].as_f64().unwrap() < 0.8);
    assert_eq!(c["errors"][0]["object"], "base");
    assert!(c["errors"][0]["delta_mm"][0].as_f64().unwrap() < 0.);
    assert_eq!(c["rows"][5]["model"], serde_json::json!([35, 74]));
    assert!((c["marks"]["tip"]["error_px"].as_f64().unwrap() - 5.).abs() < 0.001);
    fs::write(
        dir.join("pairs.json"),
        "[[[-20,0,0],[30,50]],[[20,0,0],[70,50]]]",
    )
    .unwrap();
    ok("reference fit set.qref first pairs.json");
    run(
        "compare ball.qw set.qref first --baseline baseline.json",
        false,
    );
    ok("reference add set.qref second ref.png --view back --mask ref.png --ignore 0,0,50,100");
    let all = ok("compare ball.qw set.qref *");
    assert!(
        all["comparison"]["first"]["silhouette_iou"]
            .as_f64()
            .unwrap()
            > 0.99
    );
    assert_eq!(all["comparison"]["second"]["ignored_px"], 5000);
    fs::write(dir.join("side.png"), &image).unwrap();
    ok("reference add set.qref side side.png --view back");
    for flags in [
        "--overlay ref.png",
        "--overlay side.png",
        "--preview ref.png --heatmap fresh.png",
        "--preview side.png",
        "--overlay fresh.png --heatmap ./fresh.png",
    ] {
        run(&format!("compare ball.qw set.qref first {flags}"), false);
    }
    assert!(!dir.join("fresh.png").exists());
    assert_eq!(fs::read(dir.join("side.png")).unwrap(), image);
    let ordered = ok("compare ball.qw set.qref first --only base,*");
    fs::write(dir.join("ordered.json"), ordered.to_string()).unwrap();
    assert_eq!(
        ok("compare ball.qw set.qref first --only *,base,base --baseline ordered.json")["comparison"]
            ["mismatch_delta_px"],
        0
    );
    run("compare ball.qw set.qref first --region 99,99,2,2", false);
    run("compare ball.qw set.qref second --region 0,0,40,40", false);
    assert_eq!(fs::read(dir.join("ref.png")).unwrap(), image);
    fs::write(dir.join("ref.png"), "changed").unwrap();
    run("compare ball.qw set.qref first", false);
    assert_eq!(fs::read(dir.join("ball.qw/project.json")).unwrap(), before);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn internal_features_distinguish_edits_with_identical_outlines() {
    let dir = std::env::temp_dir().join(format!("quadsworth-detail-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    let mut pixels = vec![255u8; 10000];
    pixels[5100..5300].fill(0);
    let mut image = vec![];
    let mut encoder = png::Encoder::new(&mut image, 100, 100);
    encoder.set_color(png::ColorType::Grayscale);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    fs::write(dir.join("ref.png"), image).unwrap();
    fs::write(dir.join("bands.json"),r#"[
        {"loft":{"name":"tile","steps":8,"around":8,"color":[0.8,0.8,0.8],"rows":[[[-35,35,0],[35,35,0]],[[-35,-35,0],[35,-35,0]]]}},
        {"sweep":{"name":"wire","color":[0.01,0.01,0.01],"path":[[-20,0,1,1,1],[20,0,1,1,1]],"segments":32,"steps":4,"up":[0,0,1]}}
    ]"#).unwrap();
    fs::write(dir.join("tracks.json"),r#"{
        "band":{"mode":"center","radius":5,"objects":["wire"],"points":[[39,52],[61,52]]},
        "groove":{"mode":"valley","width":1,"radius":4,"objects":["tile"],"points":[[39,52],[61,52]]},
        "relief":{"mode":"ridge","radius":5,"width":0.75,"objects":["wire"],"points":[[39,52],[61,52]]},
        "stripe":{"mode":"dark","radius":5,"width":2.5,"snap":2,"points":[[39,51],[61,51]]}
    }"#).unwrap();
    ok("compose part.qw bands.json");
    ok("reference add views.qref front ref.png");
    let outline = ok("compare part.qw views.qref front");
    let command = "features part.qw views.qref front tracks.json --samples";
    let before = ok(command);
    let tracks = &before["features"]["tracks"];
    assert_eq!(tracks["groove"]["matched"], 0);
    assert_eq!(tracks["groove"]["loss_px"], 4.);
    assert_eq!(tracks["band"]["matched"], 9);
    assert_eq!(tracks["relief"]["loss_px"], 2.);
    assert_eq!(tracks["stripe"]["missing"], 0);
    assert!(tracks["band"]["worst"]["delta_mm"][1].as_f64().unwrap() < -1.8);
    fs::write(
        dir.join("before.json"),
        serde_json::to_vec(&before).unwrap(),
    )
    .unwrap();
    fs::write(
        dir.join("move.json"),
        r#"[{"transform":{"objects":["wire"],"scale":[1,1,1],"translate":[0,-2,0]}}]"#,
    )
    .unwrap();
    ok("apply part.qw move.json");
    let after = ok(&format!("{command} --baseline before.json"));
    assert_eq!(
        outline["comparison"]["silhouette_iou"],
        ok("compare part.qw views.qref front")["comparison"]["silhouette_iou"]
    );
    assert!(
        after["features"]["tracks"]["band"]["loss_px"]
            .as_f64()
            .unwrap()
            < 0.2
    );
    assert!(
        after["features"]["summary"]["loss_delta_px"]
            .as_f64()
            .unwrap()
            < -0.7
    );
    assert_eq!(
        ok("layers part.qw views.qref front --objects wire --against tile --far")["layers"]["violations"],
        0
    );
    assert_eq!(
        ok("crossings part.qw --objects wire --against tile")["crossings"]["object_pairs"],
        0
    );
    fs::write(
        dir.join("tracks.json"),
        r#"{"other":{"points":[[10,10],[20,20]],"mode":"dark","radius":3}}"#,
    )
    .unwrap();
    run(&format!("{command} --baseline before.json"), false);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn textured_layout_roundtrip() {
    let d = std::env::temp_dir().join(format!("qw-surface-{}", std::process::id()));
    let run = runner(&d);
    let ok = |line: &str| run(line, true);
    let original = ok("new a.qw --segments 32");
    let recipe = serde_json::json!({"tile_mm":[12,12],"size":32,"seed":17,"finish":{"sheen":0.2,"anisotropy":0.3},"layers":[{"pattern":"noise","period_mm":2,"height_mm":0.07,"color":0.1,"specular":0.5}]});
    let layout = serde_json::json!([{"name":"Metal","include":["*"],"roughness":0.8,"surface":"plate.json"}]);
    fs::write(d.join("layout.json"), layout.to_string()).unwrap();
    fs::write(d.join("plate.json"), recipe.to_string()).unwrap();
    let export = "export a.qw a.glb --layout layout.json";
    let report = ok(export);
    assert_eq!(report["textures"], 4);
    assert_eq!(report["surfaces"]["Metal"]["singular_triangles"], 0);
    let bytes = fs::read(d.join("a.glb")).unwrap();
    ok(export);
    assert_eq!(bytes, fs::read(d.join("a.glb")).unwrap());
    let end = 20 + u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&bytes[20..end]).unwrap();
    let attrs = &doc["meshes"][0]["primitives"][0]["attributes"];
    for name in ["TEXCOORD_0", "TANGENT"] {
        let idx = attrs[name].as_u64().unwrap() as usize;
        assert_eq!(doc["accessors"][idx]["count"], doc["accessors"][0]["count"]);
    }
    assert_eq!(doc["extensionsUsed"].as_array().unwrap().len(), 3);
    for image in doc["images"].as_array().unwrap() {
        let view = &doc["bufferViews"][image["bufferView"].as_u64().unwrap() as usize];
        let offset = end + 8 + view["byteOffset"].as_u64().unwrap() as usize;
        assert_eq!(offset % 4, 0);
        assert_eq!(&bytes[offset..offset + 8], b"\x89PNG\r\n\x1a\n");
    }
    let imported = ok("new imported.qw --from a.glb");
    assert_eq!(original["triangles"], imported["triangles"]);
    ok("retopo a.qw game.qw --target 240");
    let detail = serde_json::json!({"rules":[{"objects":["base"],"fiber":{"secondary":0.3,"shift_deg":4.0,"backlight":0.5},"micro":{"axis":[0,1,0],"period_mm":1.0,"contrast":0.2,"slope":0.12}}]});
    fs::write(d.join("finish.json"), detail.to_string()).unwrap();
    ok("bake a.qw game.qw maps --layout layout.json --size 128 --focus base --plan finish.json");
    let bindings: Value =
        serde_json::from_slice(&fs::read(d.join("maps/bindings.json")).unwrap()).unwrap();
    assert_eq!(bindings["parts"]["base"]["material"], "Metal");
    let baked = fs::read(d.join("maps/model.glb")).unwrap();
    let end = 20 + u32::from_le_bytes(baked[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&baked[20..end]).unwrap();
    let attrs = &doc["meshes"][0]["primitives"][0]["attributes"];
    for key in ["_QW_DETAIL", "_QW_AXIS"] {
        assert_eq!(
            doc["accessors"][attrs[key].as_u64().unwrap() as usize]["count"],
            doc["accessors"][0]["count"]
        );
    }
    assert_eq!(
        doc["materials"][0]["extras"]["quadsworth_directional"]["micro"]["period_mm"],
        1.
    );
    let ext = &doc["materials"][0]["extensions"]["KHR_materials_anisotropy"];
    assert_eq!(ext["anisotropyTexture"]["index"], 3);
    assert_eq!(doc["textures"].as_array().unwrap().len(), 5);
    let extensions = &doc["materials"][0]["extensions"];
    assert_eq!(
        extensions["KHR_materials_specular"]["specularTexture"]["index"],
        4
    );
    assert_eq!(
        extensions["KHR_materials_sheen"]["sheenColorTexture"]["index"],
        4
    );
    assert_eq!(
        extensions["KHR_materials_sheen"]["sheenRoughnessTexture"]["index"],
        2
    );
    assert!(d.join("maps/focus.png").is_file());
    let mut broken = recipe;
    broken["layers"][0]["period_mm"] = 0.into();
    fs::write(d.join("plate.json"), broken.to_string()).unwrap();
    run(export, false);
    assert_eq!(bytes, fs::read(d.join("a.glb")).unwrap());
    fs::remove_dir_all(&d).unwrap();
}
#[test]
fn guard_appearance_inputs_before_gpu_allocation() {
    let dir = std::env::temp_dir().join(format!("qw-limits-{}", std::process::id()));
    let run = runner(&dir);
    run("new a.qw --segments 24", true);
    for line in [
        "render a.qw a.png --pbr",
        "render a.qw a.png --clay",
        "render a.qw a.png --size 0",
        "render a.qw a.png --shadow-size 511",
        "render a.qw a.png --light 1,1,1",
        "diagnose a.qw --appearance --view sheet",
        "diagnose a.qw --appearance --size 128 --probe 128,0",
        "diagnose a.qw --appearance --passes .",
        "diagnose a.qw --appearance --objects base",
        "diagnose a.qw --lighting missing.json",
    ] {
        run(line, false);
    }
    assert!(!dir.join("a.png").exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn inspect_material_and_shadow_controls() {
    let dir = std::env::temp_dir().join(format!("qw-optics-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    let scene = serde_json::json!([
 {"sphere":{"name":"receiver","center":[0,0,0],"radius":28,"segments":64,"color":[0.3,0.41,0.49]}},
 {"sphere":{"name":"caster","center":[-4,19,32],"radius":9,"segments":48,"color":[0.84,0.43,0.1]}},
 {"frame":{"center":[0,0,0],"span":80}}]);
    fs::write(dir.join("scene.json"), scene.to_string()).unwrap();
    let layout = serde_json::json!([{"name":"fabric","include":["receiver"],"surface":"fiber.json","roughness":0.6},{"name":"metal","include":["caster"],"roughness":0.35,"metallic":0.96}]);
    fs::write(dir.join("layout.json"), layout.to_string()).unwrap();
    fs::write(dir.join("fiber.json"),serde_json::json!({"size":32,"tile_mm":[4,4],"layers":[{"pattern":"plain","period_mm":0.5,"height_mm":0.01,"color":0.04}]}).to_string()).unwrap();
    ok("compose a.qw scene.json");
    let render = ok("render a.qw a.png --size 129 --shadow-size 512 --layout layout.json");
    assert_eq!(render["pbr"]["textures"], 3);
    let png = fs::read(dir.join("a.png")).unwrap();
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 387);
    let inspect = "diagnose a.qw --appearance --size 256 --shadow-size 512 --layout layout.json --probe 128,128";
    let result = ok(&format!("{inspect} --passes channels"));
    let a = &result["appearance"];
    assert_eq!(a["probe"]["object"], "receiver");
    assert_eq!(a["probe"]["material"], "fabric");
    assert!((a["probe"]["world_mm"][2].as_f64().unwrap() - 28.).abs() < 0.2);
    assert!(a["shadow"]["attenuation"]["peak"].as_f64().unwrap() > 0.1);
    assert!(a["motion"]["matched_px"].as_u64().unwrap() > 1000);
    for file in [
        "beauty",
        "normal",
        "unshadowed",
        "shadow",
        "albedo",
        "shifted",
    ] {
        assert!(dir.join(format!("channels/{file}.png")).is_file());
    }
    let off = ok(&format!("{inspect} --shadow-mode off"));
    assert_eq!(off["appearance"]["shadow"]["attenuation"]["peak"], 0.);
    assert_eq!(off["appearance"]["variation"]["shadow_delta"], 0.);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn preflight_export_aliases_and_texture_preview() {
    let dir = std::env::temp_dir().join(format!("qw-safe-export-{}", std::process::id()));
    let run = runner(&dir);
    run("new src.qw --segments 16", true);
    run("export src.qw src.glb", true);
    run("new model.qw --from src.glb", true);
    run(
        r#"apply model.qw [{"sphere":{"name":"extra","segments":16,"center":[0,0,35],"radius":2}}]"#,
        true,
    );
    let source = fs::read(dir.join("src.glb")).unwrap();
    let project = fs::read(dir.join("model.qw/project.json")).unwrap();
    #[cfg(unix)]
    {
        fs::hard_link(dir.join("src.glb"), dir.join("alias.glb")).unwrap();
        std::os::unix::fs::symlink("model.qw", dir.join("linked.glb")).unwrap();
        run("export model.qw alias.glb", false);
        run("export model.qw linked.glb", false);
    }
    fs::write(
        dir.join("layout.json"),
        r#"[{"name":"paint","include":["*"],"surface":"tile.json","roughness":0.5}]"#,
    )
    .unwrap();
    fs::write(
        dir.join("tile.json"),
        r#"{"size":16,"tile_mm":[3,3],"maps":{"base_color":"map.png"}}"#,
    )
    .unwrap();
    let mut map = vec![];
    let encoder = png::Encoder::new(&mut map, 1, 1);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[128]).unwrap();
    writer.finish().unwrap();
    fs::write(dir.join("map.png"), &map).unwrap();
    run(
        "export model.qw fresh.glb --layout layout.json --preview map.png",
        false,
    );
    assert!(!dir.join("fresh.glb").exists());
    assert_eq!(fs::read(dir.join("map.png")).unwrap(), map);
    assert_eq!(fs::read(dir.join("src.glb")).unwrap(), source);
    assert_eq!(
        fs::read(dir.join("model.qw/project.json")).unwrap(),
        project
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn clearance_frame_is_shared_by_measure_and_pick() {
    let dir = std::env::temp_dir().join(format!("qw-measure-{}", std::process::id()));
    let run = runner(&dir);
    run("new a.qw --radius 10 --segments 32", true);
    run(
        r#"apply a.qw [{"sphere":{"name":"cover","segments":32,"radius":5,"center":[0,0,0]}}]"#,
        true,
    );
    run(
        r#"apply a.qw [{"clearance":{"name":"seat","objects":["cover"],"against":["base"],"along":[1,0,0],"gap":20}}]"#,
        true,
    );
    for mode in ["", "--no-cache"] {
        let hit = run(
            &format!("pick a.qw front:853,512 --object cover {mode}"),
            true,
        );
        assert_eq!(hit["hit"]["object"], "cover");
        let m = run(
            &format!("measure a.qw front:853,512 xyz:35,0,5 --object cover {mode}"),
            true,
        );
        assert_eq!(m["measurement"]["distance_mm"], 0.0);
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn audit_and_export_validate_surfaces_and_exclude_self_contacts() {
    let dir = std::env::temp_dir().join(format!("qw-surface-check-{}", std::process::id()));
    let run = runner(&dir);
    run("new a.qw --segments 32 --radius 10", true);
    let layout = dir.join("layout.json");
    let tile = dir.join("tile.json");
    fs::write(&layout,r#"[{"name":"shell","include":["base"],"surface":"tile.json","roughness":0.5,"against":["*"]}]"#).unwrap();
    fs::write(dir.join("bad.png"), b"broken").unwrap();
    let audit = "material-audit a.qw --layout layout.json --fail-on-issues";
    let export = "export a.qw a.glb --layout layout.json";
    for invalid in [
        r#""finish":{"roughness":2}"#,
        r#""layers":[{"pattern":"noise","period_mm":0}]"#,
        r#""maps":{"base_color":"bad.png"}"#,
        r#""wear":{"ao":1,"ao_self":false}"#,
    ] {
        fs::write(&tile, format!(r#"{{"size":16,"tile_mm":[5,5],{invalid}}}"#)).unwrap();
        run(audit, false);
        run(export, false);
        assert!(!dir.join("a.glb").exists());
    }
    fs::write(
        &tile,
        r#"{"size":16,"tile_mm":[5,5],"wear":{"contact_dirt":0.5}}"#,
    )
    .unwrap();
    run(audit, true);
    let report = run(export, true);
    assert_eq!(
        report["surfaces"]["shell"]["wear"]["base"]["contact_vertices"],
        0
    );
    run(
        r#"apply a.qw [{"sphere":{"name":"far","segments":32,"center":[0,0,40],"radius":5}}]"#,
        true,
    );
    fs::write(
        &tile,
        r#"{"size":16,"tile_mm":[5,5],"wear":{"contact_dirt":0.5,"ao":1,"ao_self":false}}"#,
    )
    .unwrap();
    for pattern in ["*", "far"] {
        let layers = serde_json::json!([{"name":"shell","include":["base"],"surface":"tile.json","roughness":0.5,"against":[pattern]},{"name":"other","include":["far"],"roughness":0.5}]);
        fs::write(&layout, layers.to_string()).unwrap();
        let report = run(export, true);
        let wear = &report["surfaces"]["shell"]["wear"]["base"];
        assert_eq!(wear["contact_vertices"], 0);
        assert_eq!(wear["ao_max"], 0.);
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn guided_tassel_replays_and_exports_at_three_resolutions() {
    let dir = std::env::temp_dir().join(format!("quadsworth-tassel-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    let g = serde_json::json!({
        "name":"trim","seed":31,"simulation":{"steps":24,"stiffness":0.008},
        "regions":[{"name":"fringe","surface":"base","color":[0.2,0.5,0.6],
            "guides":[{"name":"outer","outward":[0,0,1],"path":[[11,0,0,1,0.4],[17,0,0,1.8,0.6],[24,0,0,0.2,0.1]],
                "twist_deg":15,"children":2,"fibers":4,"flyaway_mm":0.9}]}]
    });
    let write = |file: &str, value: &Value| fs::write(dir.join(file), value.to_string()).unwrap();
    ok("new a.qw --radius 10 --segments 32");
    let project = || fs::read(dir.join("a.qw/project.json")).unwrap();
    let original = project();
    write("guide.json", &g);
    let preview = ok("groom a.qw guide.json --positions");
    let guide = &preview["guides"][0];
    assert_eq!(preview["objects"], 7);
    assert!((guide["root_snap_mm"].as_f64().unwrap() - 1.).abs() < 1e-4);
    assert!((guide["positions"][0][0].as_f64().unwrap() - 10.).abs() < 1e-4);
    assert!(guide["positions"][2][1].as_f64().unwrap() < -0.1);
    assert!(guide["max_length_error_mm"].as_f64().unwrap() < 0.05);
    assert_eq!(ok("groom a.qw guide.json --detail stylized")["objects"], 3);
    assert_eq!(ok("groom a.qw guide.json --detail game")["objects"], 1);
    assert_eq!(original, project());
    let mut bad = g.clone();
    bad["regions"][0]["guides"][0]["normals"] = serde_json::json!([[1, 0, 0]]);
    write("bad.json", &serde_json::json!([{"groom":bad}]));
    run("apply a.qw bad.json", false);
    assert_eq!(original, project());
    write("recipe.json", &serde_json::json!([{"groom":g}]));
    ok("apply a.qw recipe.json --grouped");
    let saved = project();
    run("apply a.qw recipe.json", false);
    assert_eq!(
        ok("audit a.qw --only trim_*")["audit"]["findings"],
        serde_json::json!({})
    );
    assert_eq!(project(), saved);
    let triangles = |d: &str| {
        ok(&format!(
            "export a.qw {d}.glb --groom-detail {d} --only trim_*"
        ))["triangles"]
            .as_u64()
            .unwrap()
    };
    let game = triangles("game");
    let medium = triangles("stylized");
    let full = triangles("studio");
    assert!(game < medium && medium < full);
    assert_eq!(full, preview["triangles"]);
    assert_eq!(project(), saved);
    ok("undo a.qw");
    ok("redo a.qw");
    ok("--no-cache export a.qw replay.glb --only trim_*");
    let contents = |file: &str| fs::read(dir.join(file)).unwrap();
    assert_eq!(contents("studio.glb"), contents("replay.glb"));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn surface_layers_and_tracked_visibility() {
    use serde_json::json;
    let dir = std::env::temp_dir().join(format!("quadsworth-cover-{}", std::process::id()));
    let run = runner(&dir);
    let save = |file: &str, v: &Value| fs::write(dir.join(file), v.to_string()).unwrap();
    run("new shell.qw --segments 64", true);
    run(
        "region shell.qw anchor.json --object base --at 0,0,50 --radius 4",
        true,
    );
    let region: Value =
        serde_json::from_slice(&fs::read(dir.join("anchor.json")).unwrap()).unwrap();
    let mut edits = json!([
        {"conform":{"name":"plate","surface":"base","rows":[[[-12,-10,60],[12,-10,60]],[[-12,10,60],[12,10,60]]],
            "along":[0,0,-1],"around":16,"steps":16,"offset_mm":2,"thickness_mm":1.5,"taper_mm":5,"edge_offset_mm":1,"color":[0.2,0.1,0.1]}},
        {"distribute":{"name":"fin","surface":"plate","paths":[[[-6,-7,55,0.25,1,0.5],[-6,7,55,0.25,1,0.5]],[[0,-7,55,0.25,1,0.5],[0,7,55,0.25,1,0.5]],[[6,-7,55,0.25,1,0.5],[6,7,55,0.25,1,0.5]]],"density":[1,3],"count":5,"segments":16,"steps":3,"exclude":[{"center_mm":[0,-7,51.5],"radius_mm":1}],"colors":[[0.4,0.2,0.3]]}}
    ]);
    save("patch.json", &edits);
    run("apply shell.qw patch.json --grouped", true);
    let audit = run("audit shell.qw", true);
    assert_eq!(audit["audit"]["checked"], 6);
    assert_eq!(audit["audit"]["findings"], json!({}));
    run("audit shell.qw --only fin1", false);
    let mut suite = json!({"checks":[{"name":"seal","region":region,"under":["base"],"cover":["plate"],"spacing_mm":1,"min_gap_mm":1.5,"direction":[0,0,1],"up":[0,1,0],"tilt_deg":15}]});
    save("test.json", &suite);
    let cmd = "coverage shell.qw --suite test.json";
    let result = run(cmd, true);
    assert_eq!(result["passed"], true, "{result}");
    assert_eq!(
        result["checks"]["seal"]["views"].as_array().unwrap().len(),
        5
    );
    save("baseline.json", &result);
    run("undo shell.qw", true);
    run(cmd, false);
    run("redo shell.qw", true);
    assert_eq!(run(cmd, true), result);
    save(
        "move.json",
        &json!([{"transform":{"objects":["plate"],"scale":[1,1,1],"translate":[16,0,0]}}]),
    );
    run("apply shell.qw move.json", true);
    let compare = format!("{cmd} --baseline baseline.json");
    let changed = run(&compare, true);
    assert_eq!(changed["passed"], false);
    let view = &changed["checks"]["seal"]["views"][0];
    assert!(view["missing_cover"].as_u64().unwrap() > 0);
    assert_eq!(view["new_violations"], view["violations"]);
    run(&format!("{compare} --fail-on-regression"), false);
    suite["checks"][0]["spacing_mm"] = json!(2);
    save("test.json", &suite);
    run(&compare, false);
    suite["checks"][0]["rect_mm"] = json!([80, 80, 82, 82]);
    suite["checks"][0]["max_violations"] = json!(1000);
    save("test.json", &suite);
    let absent = run(cmd, true);
    assert_eq!(absent["passed"], false);
    assert_eq!(absent["checks"]["seal"]["views"][0]["missing_source"], 4);
    edits[0]["conform"]["name"] = json!("broken");
    edits[0]["conform"]["along"] = json!([0, 0, 1]);
    save("miss.json", &json!([edits[0]]));
    run("apply shell.qw miss.json", false);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn independent_retopology() {
    let dir = std::env::temp_dir().join(format!("retopo-test-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    ok("new high.qw --segments 32");
    ok(r#"apply high.qw [{"mark":{"name":"pole","at":"front:512,512"}}]"#);
    let pole = ok("pick high.qw pole")["hit"]["point"].clone();
    ok(r#"apply high.qw [{"stroke":{"brush":"mask","at":"pole","radius":12,"amount":1}}]"#);
    let original = fs::read(dir.join("high.qw/project.json")).unwrap();
    let dry = ok("retopo high.qw --target 200 --dry-run --lock-allocation");
    fs::write(dir.join("locked.json"), dry["locked_plan"].to_string()).unwrap();
    let locked = ok("retopo high.qw --target 400 --dry-run --plan locked.json");
    assert_eq!(dry["findings"], locked["findings"]);
    assert_eq!(dry["triangles"], 200);
    assert_eq!(dry["after"]["boundary_edges"], 0);
    assert!(dry["edge_flips"].as_u64().unwrap() > 0);
    assert!(dry["projected_moves"].as_u64().unwrap() > 0);
    assert!(dry["source_to_target"]["max_mm"].as_f64().unwrap() > 0.);
    let revision = dry["source_revision"].as_str().unwrap();
    run("retopo high.qw high.qw --target 200", false);
    run("retopo high.qw test.qw --target 200 --revision bad", false);
    run(
        "retopo high.qw test.qw --target 200 --max-error-mm 0",
        false,
    );
    assert!(!dir.join("test.qw").exists());
    let out = ok(&format!(
        "retopo high.qw low.qw --target 200 --revision {revision}"
    ));
    assert_eq!(dry["findings"], out["findings"]);
    let rule = &dry["findings"][0]["rule"];
    fs::write(
        dir.join("rules.json"),
        serde_json::json!({"rules":[rule]}).to_string(),
    )
    .unwrap();
    ok("retopo high.qw --dry-run --target 200 --plan rules.json");
    fs::write(
        dir.join("rules.json"),
        r#"{"rules":[{"objects":["*"],"protect":true}]}"#,
    )
    .unwrap();
    let protected = ok("retopo high.qw --dry-run --target 200 --plan rules.json");
    assert_eq!(protected["budget_met"], false);
    assert_eq!(protected["triangles"], dry["source_triangles"]);
    assert_eq!(
        original,
        fs::read(dir.join("high.qw/project.json")).unwrap()
    );
    fs::remove_dir_all(dir.join("high.qw")).unwrap();
    assert_eq!(ok("pick low.qw pole --no-cache")["hit"]["point"], pole);
    ok(r#"apply low.qw [{"clear":{}}]"#);
    ok("undo low.qw");
    ok("redo low.qw");
    assert_eq!(ok("audit low.qw --no-cache")["triangles"], 200);
    ok("export low.qw low.glb");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn rebuild_sweep_with_contact_goals() {
    let dir = std::env::temp_dir().join(format!("retopo-sweep-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    fs::write(dir.join("scene.json"),r#"[
        {"sweep":{"name":"bar","path":[[0,0,0,1,1],[10,0,0,1,1],[14,10,0,1,1]],"up":[0,0,1],"color":[1,0,0],"segments":16,"steps":6}},
        {"sphere":{"name":"bead","radius":4,"center":[30,0,0],"segments":32}},
        {"sphere":{"name":"cap","radius":3,"center":[41,0,0],"segments":24}}
    ]"#).unwrap();
    ok("compose high.qw scene.json");
    fs::write(dir.join("plan.json"),r#"{"rules":[{"objects":["bar"],"grid":{"rows":6,"sides":6}},{"objects":["be*"],"min_triangles":100}]}"#).unwrap();
    fs::write(dir.join("contacts.json"),r#"{"checks":[{"name":"spacing","mode":"touch","objects":["bead"],"against":["cap"],"max_mm":1}]}"#).unwrap();
    let out = ok("retopo high.qw low.qw --target 300 --plan plan.json --contacts contacts.json");
    assert_eq!(out["grid_objects"], 1);
    let refreshed = ok("refine high.qw low.qw bound.qw --objects bar --rebind");
    let grid = refreshed["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["object"] == "bar")
        .unwrap();
    assert_eq!(grid["action"], "replace_grid_for_object");
    assert_eq!(out["triangles"], 300);
    assert_eq!(out["contact_passes"][0]["failed_pairs"], 1);
    run(
        "retopo high.qw rejected.qw --target 300 --plan plan.json --contacts contacts.json --strict",
        false,
    );
    assert!(!dir.join("rejected.qw").exists());
    assert!(out["transferred_normals"].as_u64().unwrap() > 0);
    let info = ok("inspect low.qw");
    assert_eq!(info["objects"]["bar"]["triangles"], 72);
    assert!(info["objects"]["bead"]["triangles"].as_u64().unwrap() >= 100);
    ok("export low.qw a.glb");
    ok("export low.qw b.glb --no-cache");
    assert_eq!(
        fs::read(dir.join("a.glb")).unwrap(),
        fs::read(dir.join("b.glb")).unwrap()
    );
    for invalid in [
        r#"{"objects":["missing"],"protect":true}"#,
        r#"{"objects":["bead"],"weight":0}"#,
        r#"{"objects":["cap"],"protect":true,"center_mm":[0,0,0],"radius_mm":1}"#,
        r#"{"objects":["bar"],"grid":{"rows":4,"sides":2}}"#,
        r#"{"objects":["bar"],"protect":true,"unknown":1}"#,
    ] {
        fs::write(dir.join("bad.json"), format!(r#"{{"rules":[{invalid}]}}"#)).unwrap();
        run("retopo high.qw test.qw --target 200 --plan bad.json", false);
        assert!(!dir.join("test.qw").exists());
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn retopo_surface_edit_and_replay() {
    let dir = std::env::temp_dir().join(format!("qw-retopo-surface-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    ok("new hi.qw --segments 32");
    let view = r#"[{"name":"detail","camera":{"center_mm":[0,0,0],"span_mm":120,"direction":[0,0,1]},"size":128,"objects":["base"],"weight":4,"max_silhouette_px":8}]"#;
    fs::write(dir.join("views.json"), view).unwrap();
    let report =
        ok("retopo hi.qw low.qw --target 240 --views views.json --max-error-mm 8 --strict");
    assert!(report["symmetric_mm"]["upper"].as_f64().unwrap() <= 8.);
    assert!(report["source_to_target"]["p95_mm"].as_f64().unwrap() > 0.);
    assert_eq!(report["appearance"]["passed"], true);
    assert_eq!(report["self_intersections"]["pairs"], 0);
    assert_eq!(report["correspondence"]["reversible_steps"], 360);
    let file = |name: &str| fs::read(dir.join(name)).unwrap();
    let low = file("low.qw/project.json");
    let data: Value = serde_json::from_slice(&low).unwrap();
    let indexed = &data["history"][0]["group"]["edits"][0]["indexed"];
    assert_eq!(indexed["surface"]["anchors"].as_array().unwrap().len(), 122);
    let restored = ok("refine hi.qw low.qw more.qw --objects base --restore 60");
    assert_eq!(restored["triangles_added"], 120);
    let initial_size = file("more.qw/project.json").len();
    assert_eq!(ok("undo more.qw")["triangles"], 240);
    assert_eq!(file("more.qw/project.json").len(), initial_size);
    assert_eq!(ok("redo more.qw --no-cache")["triangles"], 360);
    let added =
        ok("refine hi.qw low.qw patch.qw --objects base --center 0,0,50 --radius-mm 36 --add 20");
    assert_eq!(added["triangles_added"], 20);
    assert!(added["correspondence"]["reused"].as_u64().unwrap() > 0);
    run(
        "refine hi.qw patch.qw reject.qw --restore 1 --objects base",
        false,
    );
    let patch: Value = serde_json::from_slice(&file("patch.qw/project.json")).unwrap();
    let added_mesh = &patch["history"][1]["group"]["edits"][0]["replace"];
    let old = indexed["positions"].as_array().unwrap();
    assert_eq!(
        &added_mesh["positions"].as_array().unwrap()[..old.len()],
        old
    );
    assert_eq!(low, file("low.qw/project.json"));
    let rebind = ok("refine hi.qw low.qw reb.qw --rebind --objects base --colors");
    assert_eq!(rebind["correspondence"]["reused"], 122);
    assert_eq!(rebind["triangles_added"], 0);
    fs::write(dir.join("views.json"), view.replace("px\":8", "px\":0")).unwrap();
    run("retopo hi.qw bad.qw --target 32 --views views.json", false);
    assert!(!dir.join("bad.qw").exists());
    ok(r#"apply hi.qw [{"mark":{"name":"mark","at":"front:512,512"}}]"#);
    run(
        "refine hi.qw low.qw stale.qw --objects base --rebind",
        false,
    );
    assert!(!dir.join("stale.qw").exists());
    let refresh = ok(&format!(
        "refine hi.qw low.qw fresh.qw --objects base --rebind --from-revision {}",
        report["source_revision"].as_str().unwrap()
    ));
    assert_eq!(refresh["correspondence"]["reused"], 0);
    let fresh: Value = serde_json::from_slice(&file("fresh.qw/project.json")).unwrap();
    assert_eq!(
        fresh["history"][1]["group"]["edits"][0]["replace"]["positions"],
        indexed["positions"]
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn deformation_refinement_preserves_rest_and_gates_output() {
    let dir = std::env::temp_dir().join(format!("qw-bend-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    let suite = serde_json::json!([{
        "name":"fold","objects":["base"],"pivot_mm":[0,0,0],"direction":[1,0,0],
        "axis":[0,0,1],"angles_deg":[35,70],"half_width_mm":45,"radius_mm":65
    }]);
    let write =
        |v: &Value| fs::write(dir.join("test.json"), serde_json::to_vec(v).unwrap()).unwrap();
    write(&suite);
    ok("new src.qw --segments 32");
    ok("retopo src.qw target.qw --target 240");
    let file = |path: &str| fs::read(dir.join(path)).unwrap();
    let base = file("target.qw/project.json");
    let before = ok("poses target.qw --suite test.json --strict");
    let result = ok("refine src.qw target.qw refined.qw --add 36 --poses test.json");
    assert_eq!(before["checks"], result["deformation"]["before"]["checks"]);
    assert_eq!(before["revision"], result["target_revision"]);
    assert_eq!(result["poses_tested"], 2);
    assert_eq!(result["triangles_added"], 36);
    let measured = ok(
        "poses refined.qw --suite test.json --strict --no-cache --snapshot fold --angle-deg 70 --output fold.qw",
    );
    for (i, check) in measured["checks"].as_array().unwrap().iter().enumerate() {
        assert_eq!(check, &result["deformation"]["after"]["checks"][i]);
        assert!(
            check["rms_mm"].as_f64().unwrap()
                < before["checks"][i]["rms_mm"].as_f64().unwrap() * 0.9
        );
    }
    assert_eq!(ok("audit fold.qw --no-cache")["triangles"], 276);
    let data: Value = serde_json::from_slice(&file("refined.qw/project.json")).unwrap();
    let original = &data["history"][0]["group"]["edits"][0]["indexed"];
    let output = &data["history"][1]["group"]["edits"][0]["replace"];
    for field in ["positions", "colors", "shading_normals"] {
        let old = original[field].as_array().unwrap();
        assert_eq!(&output[field].as_array().unwrap()[..old.len()], old);
    }
    assert_eq!(ok("undo refined.qw")["triangles"], 240);
    assert_eq!(ok("redo refined.qw --no-cache")["triangles"], 276);
    let mut bad = suite.clone();
    bad[0]["max_rms_mm"] = serde_json::json!(0);
    write(&bad);
    run(
        "refine src.qw target.qw rejected.qw --poses test.json --add 36",
        false,
    );
    run(
        "poses target.qw --suite test.json --strict --snapshot fold --angle-deg 35 --output rejected.qw",
        false,
    );
    assert!(!dir.join("rejected.qw").exists());
    assert_eq!(base, file("target.qw/project.json"));
    for (key, value) in [
        ("axis", serde_json::json!([0, 0, 0])),
        ("lateral_falloff_mm", serde_json::json!([40, 30])),
        ("angles_deg", serde_json::json!([60, 60])),
        ("radius_mm", serde_json::json!(0)),
        ("pivot_mm", serde_json::json!([500, 500, 500])),
        ("objects", serde_json::json!(["unknown"])),
        ("max_compressed_fraction", serde_json::json!(1.5)),
    ] {
        let mut bad = suite.clone();
        bad[0][key] = value;
        write(&bad);
        run("poses target.qw --suite test.json", false);
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn native_retopology_and_bake() {
    let dir = std::env::temp_dir().join(format!("quadsworth-variants-{}", std::process::id()));
    let run = runner(&dir);
    run("new high.qw --segments 32 --radius 10", true);
    let high = fs::read(dir.join("high.qw/project.json")).unwrap();
    let variant = "high.qw/variants/240.qw";
    run("retopo high.qw --target 240 --dry-run", true);
    assert!(!dir.join("high.qw/variants").exists());
    assert_eq!(run("retopo high.qw --target 240", true)["output"], variant);
    run("retopo high.qw --target 240", false);
    let low = fs::read(dir.join(variant).join("project.json")).unwrap();
    let result = run("bake high.qw high.qw/variants/240.qw --size 128", true);
    assert_eq!(result["triangles"], 240);
    let bake = dir.join(variant).join("bake");
    assert!(bake.join("bindings.json").is_file() && bake.join("atlas.json").is_file());
    assert!(!bake.join("model.glb").exists());
    assert_eq!(high, fs::read(dir.join("high.qw/project.json")).unwrap());
    assert_eq!(
        low,
        fs::read(dir.join(variant).join("project.json")).unwrap()
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn independent_atlas_and_detail_transfer() {
    let dir = std::env::temp_dir().join(format!("quadsworth-bake-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    ok("new high.qw --segments 32 --radius 10");
    ok(
        r#"apply high.qw [{"sphere":{"name":"stud","segments":16,"center":[5.6,5.6,5.6],"radius":1}}]"#,
    );
    let high = fs::read(dir.join("high.qw/project.json")).unwrap();
    let d = ok(
        "details high.qw --candidates stud --onto base --gap-mm 2 --max-mm 4 --output reduced.qw",
    );
    assert_eq!(d["plan"]["rules"][0]["details"][0], "stud");
    fs::write(dir.join("plan.json"), d["plan"].to_string()).unwrap();
    let denied =
        ok("details high.qw --candidates stud --onto base --gap-mm 2 --max-mm 4 --protect stud");
    assert_eq!(denied["triangles_saved"], 0);
    ok("retopo reduced.qw low.qw --target 240");
    let low = fs::read(dir.join("low.qw/project.json")).unwrap();
    let cmd = "bake high.qw low.qw result --size 128 --plan plan.json";
    let bake = ok(cmd);
    assert_eq!(bake["triangles"], 240);
    assert!(bake["summary"]["detail_pixels"].as_u64().unwrap() > 0);
    let glb = fs::read(dir.join("result/model.glb")).unwrap();
    let asset = gltf::Gltf::from_slice(&glb).unwrap();
    let primitive = asset.meshes().next().unwrap().primitives().next().unwrap();
    assert!(primitive.get(&gltf::Semantic::Tangents).is_some());
    assert_eq!(asset.textures().len(), 3);
    let atlas = fs::read(dir.join("result/atlas.json")).unwrap();
    assert_eq!(ok(cmd)["summary"]["reused"], 1);
    assert_eq!(fs::read(dir.join("result/model.glb")).unwrap(), glb);
    assert_eq!(
        ok("bake high.qw low.qw result --size 128")["summary"]["reused"],
        0
    );
    let read_report = || {
        serde_json::from_slice::<Value>(&fs::read(dir.join("result/report.json")).unwrap()).unwrap()
    };
    let automatic = read_report();
    assert_eq!(automatic["discovery"]["inferred"][0]["source"], "stud");
    assert!(
        automatic["objects"][0]["contributions"]["stud"]
            .as_f64()
            .unwrap()
            > 0.
    );
    assert!(automatic["objects"][0]["subrays"].as_u64().unwrap() > 0);
    assert!(automatic["appearance"]["samples"].as_u64().unwrap() > 0);
    assert_eq!(automatic["source_coverage"]["visible_without_texels"], 0);
    fs::write(dir.join("discard.json"), r#"{"discard":["stud"]}"#).unwrap();
    ok("bake high.qw low.qw result --size 128 --baseline result --plan discard.json");
    let excluded = read_report();
    assert_eq!(excluded["source_coverage"]["visible_without_texels"], 1);
    assert_eq!(excluded["source_coverage"]["objects"][0]["source"], "stud");
    assert_eq!(excluded["summary"]["detail_pixels"], 0);
    assert_eq!(
        excluded["appearance"]["baseline"],
        automatic["appearance"]["error"]
    );
    run(
        "bake high.qw low.qw result --size 256 --repack --baseline result",
        false,
    );
    assert_eq!(fs::read(dir.join("result/atlas.json")).unwrap(), atlas);
    run("bake high.qw low.qw result --size 256", false);
    assert_eq!(fs::read(dir.join("result/atlas.json")).unwrap(), atlas);
    ok("bake reduced.qw low.qw result --size 256 --repack");
    let report: Value =
        serde_json::from_slice(&fs::read(dir.join("result/report.json")).unwrap()).unwrap();
    assert_eq!(report["objects"][0]["bound"], true);
    fs::write(dir.join("result/private"), "keep").unwrap();
    run("bake high.qw low.qw result --size 128 --repack", false);
    assert_eq!(fs::read(dir.join("result/private")).unwrap(), b"keep");
    assert_eq!(fs::read(dir.join("high.qw/project.json")).unwrap(), high);
    assert_eq!(fs::read(dir.join("low.qw/project.json")).unwrap(), low);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn grouped_bake_invalidation() {
    let dir = std::env::temp_dir().join(format!("quadsworth-projection-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    ok("new high.qw --radius 10 --segments 16");
    ok(r#"apply high.qw [{"sphere":{"name":"side","segments":16,"center":[19,0,0],"radius":10}}]"#);
    ok("retopo high.qw target.qw --target 240");
    let cmd = "bake high.qw target.qw atlas --plan rules.json --size 128";
    let write = |v: &str| fs::write(dir.join("rules.json"), v).unwrap();
    write(r#"{"rules":[{"objects":["side"],"sources":["base","side"]}]}"#);
    assert_eq!(ok(cmd)["summary"]["reused"], 0);
    write(r#"{"rules":[{"objects":["side"],"sources":["base","side"],"normal_strength":0.5}]}"#);
    assert_eq!(ok(cmd)["summary"]["reused"], 1);
    write(
        r#"{"rules":[{"objects":["side"],"density":2,"center_mm":[19,0,9],"radius_mm":6,"seam":true}]}"#,
    );
    run(cmd, false);
    ok(&format!("{cmd} --repack"));
    let old = fs::read(dir.join("atlas/model.glb")).unwrap();
    write(r#"{"rules":[{"objects":["side"],"cage_mm":0.0001}]}"#);
    run(&format!("{cmd} --repack --strict"), false);
    assert_eq!(fs::read(dir.join("atlas/model.glb")).unwrap(), old);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn fixed_budget_bake_repair() {
    let dir = std::env::temp_dir().join(format!("quadsworth-bake-repair-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    ok("new source.qw --segments 32 --radius 12");
    ok("retopo source.qw low.qw --target 240");
    let low = fs::read(dir.join("low.qw/project.json")).unwrap();
    let src = fs::read(dir.join("source.qw/project.json")).unwrap();
    let cmd = "bake-repair source.qw low.qw maps --size 128 --target 240 --preserve-silhouette --max-normal-error-deg 15";
    let out = ok(&format!("{cmd} --write-target improved.qw"));
    assert_eq!(out["triangles"], 240);
    let read = || {
        serde_json::from_slice::<Value>(&fs::read(dir.join("maps/report.json")).unwrap()).unwrap()
    };
    let r = read();
    assert_eq!(r["mip_checks"].as_array().unwrap().len(), 3);
    assert!(r["summary"]["seam_pairs"].as_u64().unwrap() > 0);
    assert_eq!(r["geometry"]["budget"], 240);
    assert_eq!(r["summary"]["uncovered_faces"], 0);
    assert_eq!(ok("audit improved.qw")["triangles"], 240);
    let old = fs::read(dir.join("maps/model.glb")).unwrap();
    let again = ok(cmd);
    assert_eq!(again["summary"]["reused"], 1);
    let verified = ok("bake-repair source.qw improved.qw alternate --size 128 --attempts 0");
    assert_eq!(verified["target_revision"], out["target_revision"]);
    assert_eq!(fs::read(dir.join("maps/model.glb")).unwrap(), old);
    run(
        "bake-repair source.qw low.qw maps --size 128 --target 200",
        false,
    );
    run(&format!("{cmd} --write-target improved.qw"), false);
    assert_eq!(fs::read(dir.join("maps/model.glb")).unwrap(), old);
    assert_eq!(fs::read(dir.join("source.qw/project.json")).unwrap(), src);
    assert_eq!(fs::read(dir.join("low.qw/project.json")).unwrap(), low);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn cleanup_replay_and_projection() {
    let dir = std::env::temp_dir().join(format!("qw-cleanup-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    ok("new hi.qw --segments 32 --radius 12");
    ok("retopo hi.qw low.qw --target 240");
    let before = ok("cleanup hi.qw low.qw --objects base");
    let plan = serde_json::json!({"target_revision":before["target_revision"],"source_revision":before["source_revision"],"edits":[{"object":"base","finish":{"crease_deg":25,"area_weight":0.4},"relax":{"region":{"center_mm":[0,0,12],"radius_mm":9},"strength":0.4,"iterations":2,"max_move_mm":1.5,"offset_mm":0}}]});
    fs::write(dir.join("cleanup.json"), plan.to_string()).unwrap();
    run(
        "cleanup hi.qw low.qw reject.qw --plan cleanup.json --target 238",
        false,
    );
    assert!(!dir.join("reject.qw").exists());
    let after = ok("cleanup hi.qw low.qw game.qw --plan cleanup.json --target 240");
    assert_eq!(after["objects"][0]["geometry_changed"], true);
    run("cleanup hi.qw game.qw --plan cleanup.json", false);
    let inspect = "cleanup hi.qw game.qw --objects base --no-cache";
    let checked = ok(inspect);
    assert_eq!(checked["history"][0], after["plan"]);
    assert_eq!(checked["objects"][0]["after"], after["objects"][0]["after"]);
    ok("undo game.qw");
    assert_eq!(
        ok(inspect)["objects"][0]["after"],
        before["objects"][0]["after"]
    );
    ok("redo game.qw");
    assert_eq!(
        ok(inspect)["objects"][0]["after"],
        checked["objects"][0]["after"]
    );
    let cmd = "bake hi.qw game.qw atlas --size 128 --plan bake.json";
    let change = |value: f32| {
        fs::write(dir.join("bake.json"),serde_json::json!({"rules":[{"objects":["base"],"face_blend":value,"detail_angle_deg":70}]}).to_string()).unwrap()
    };
    change(0.5);
    ok(cmd);
    assert_eq!(ok(cmd)["summary"]["reused"], 1);
    change(0.9);
    assert_eq!(ok(cmd)["summary"]["reused"], 0);
    change(-1.);
    run(cmd, false);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn shape_recipe_reports_tradeoffs_and_replays() {
    let dir = std::env::temp_dir().join(format!("quadsworth-shape-{}", std::process::id()));
    let run = runner(&dir);
    let ops: Vec<Value> = serde_json::from_str(include_str!("../examples/shape.json")).unwrap();
    fs::write(
        dir.join("start.json"),
        serde_json::to_vec(&ops[..1]).unwrap(),
    )
    .unwrap();
    fs::write(
        dir.join("finish.json"),
        serde_json::to_vec(&ops[1..]).unwrap(),
    )
    .unwrap();
    run("compose part.qw start.json", true);
    let start = run("inspect part.qw --no-cache", true);
    let result = run("apply part.qw finish.json --dry-run", true);
    assert_eq!(start, run("inspect part.qw --no-cache", true));
    let stats = result["deformations"].as_object().unwrap();
    assert_eq!(stats.len(), 2);
    for entry in stats.values() {
        let step = &entry["shape_reports"][0];
        assert!(step["after"]["loss"].as_f64().unwrap() < step["before"]["loss"].as_f64().unwrap());
    }
    run("apply part.qw finish.json", true);
    run("export part.qw part.glb", true);
    run("undo part.qw 1", true);
    run("redo part.qw 1", true);
    run("export part.qw replay.glb --no-cache", true);
    assert_eq!(
        fs::read(dir.join("part.glb")).unwrap(),
        fs::read(dir.join("replay.glb")).unwrap()
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn native_rig() {
    let dir = std::env::temp_dir().join(format!("quadsworth-rig-{}", std::process::id()));
    let run = runner(&dir);
    run("new part.qw --segments 16 --radius 10", true);
    let points = run("rig part.qw --points", true);
    let rev = points["revision"].as_str().unwrap();
    let n = points["points"]["base"].as_array().unwrap().len();
    let mut recipe = serde_json::json!({
        "joints":[{"name":"root","position_mm":[-10,0,0]},
                  {"name":"mid","parent":"root","position_mm":[0,0,0],"limits_deg":[[-90,-90,-90],[90,90,90]]},
                  {"name":"end","parent":"mid","position_mm":[10,0,0]}],
        "bindings":[{"objects":["base"],"segments":[["root","mid"],["mid","end"]],"radius_mm":3,"iterations":2}],
        "corrections":[{"selection":{"object":"base","center_mm":[10,0,0],"radius_mm":6},"target":{"mid":1},"strength":1}],
        "poses":{"Bend":{"mid":[0,0,45]}}
    });
    let input = dir.join("recipe.json");
    let file = dir.join("part.qw/rig.json");
    let bind = format!("rig part.qw --bind recipe.json --if-revision {rev}");
    fs::write(&input, recipe.to_string()).unwrap();
    run("rig part.qw --bind recipe.json", false);
    let dry = run(&format!("{bind} --dry-run --evaluate"), true);
    assert!(!file.exists());
    assert_eq!(dry["max_influences"], 2);
    assert!(
        dry["evaluation"]["poses"]["Bend"]["rms_strain"]
            .as_f64()
            .unwrap()
            > 0.
    );
    let saved = run(&bind, true);
    let hash = saved["rig_revision"].as_str().unwrap();
    assert_eq!(saved["rig_revision"], dry["rig_revision"]);
    let result = run("rig part.qw --evaluate --weights", true);
    assert_eq!(result["evaluation"], dry["evaluation"]);
    let weights = &result["weights"]["base"];
    assert_eq!(weights.as_array().unwrap().len(), n);
    for w in weights.as_array().unwrap() {
        let sum: f64 = w
            .as_object()
            .unwrap()
            .values()
            .map(|v| v.as_f64().unwrap())
            .sum();
        assert!((sum - 1.).abs() < 1e-5);
    }
    run(&bind, false);
    run(&format!("{bind} --expect-rig {rev}"), false);
    run(r#"rig part.qw --suite {"Bad":{"mid":[0,0,120]}}"#, false);
    let replace = format!("{bind} --expect-rig {hash}");
    recipe["bindings"][0] = serde_json::json!({"objects":["base"],"weights":weights});
    recipe["corrections"] = serde_json::json!([]);
    fs::write(&input, recipe.to_string()).unwrap();
    run(&format!("{bind} --dry-run"), true);
    recipe["bindings"][0]["weights"][0] = serde_json::json!({"mid":-1,"root":2});
    fs::write(&input, recipe.to_string()).unwrap();
    run(&replace, false);
    assert_eq!(run("rig part.qw", true)["rig_revision"], hash);
    recipe["bindings"][0] = serde_json::json!({"objects":["base"],"rigid":"mid"});
    fs::write(&input, recipe.to_string()).unwrap();
    let rigid = run(&format!("{replace} --evaluate"), true);
    assert!(
        rigid["evaluation"]["poses"]["Bend"]["rms_strain"]
            .as_f64()
            .unwrap()
            < 1e-5
    );
    run(
        r#"apply part.qw [{"transform":{"objects":["base"],"scale":[1,1,1],"translate":[0,0,3]}}]"#,
        true,
    );
    run("rig part.qw", false);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn rig_sweep_and_repair() {
    let dir = std::env::temp_dir().join(format!("quadsworth-rig-sweep-{}", std::process::id()));
    let run = runner(&dir);
    run("new part.qw --segments 24 --radius 10", true);
    run(
        r#"apply part.qw [{"sphere":{"name":"cover","segments":24,"center":[1,0,0],"radius":11}}]"#,
        true,
    );
    let path = dir.join("plan.json");
    let mut plan = serde_json::json!({
      "joints":[{"name":"root","position_mm":[-10,0,0]},{"name":"pivot","parent":"root","position_mm":[0,0,0]},{"name":"cap","parent":"pivot","position_mm":[10,0,0]}],
      "bindings":[{"objects":["base"],"segments":[["root","pivot"],["pivot","cap"]],"radius_mm":4,"iterations":1},
        {"objects":["cover"],"transfer":{"sources":["base"],"max_distance_mm":1.5,"min_normal_dot":0.1,"iterations":18,"own":{"cap":1},"own_fraction":0.25}}],
      "poses":{"Bend":{"pivot":[0,0,90]}},
      "drivers":[{"joint":"pivot","axis":2,"range_deg":[0,90],"curve":"ease_out_delta","rotate_deg":{"cap":[0,0,20]},
        "fields":[{"selection":{"object":"base","center_mm":[0,0,10],"radius_mm":6},"delta_mm":[0,1,0],"relax_iterations":2,"strength":0.6}]}],
      "probes":[{"name":"band","object":"base","axis":[1,0,0],"center_mm":[0,0,0],"half_length_mm":4}],
      "attachments":[{"name":"lock","joint":"root","selection":{"object":"cover","center_mm":[12,0,0],"radius_mm":5}}]
    });
    fs::write(&path, plan.to_string()).unwrap();
    let bind = "rig part.qw --bind plan.json --dry-run";
    let report = run(
        &format!(
            r#"{bind} --sweep {{"from":"Rest","to":"Bend","steps":4,"max_drift_mm":1}} --compare-methods --weights"#
        ),
        true,
    );
    assert!(report["transfers"]["cover"]["inpainted"].as_u64().unwrap() > 0);
    assert_eq!(report["alternatives"].as_array().unwrap().len(), 2);
    assert_eq!(report["evaluation"]["sweep"]["samples"], 5);
    assert_eq!(
        report["evaluation"]["sweep"]["intervals"]["drift_mm:lock"][0],
        serde_json::json!([1, 4])
    );
    let poses = &report["evaluation"]["poses"];
    assert_eq!(poses["0002"]["driven"]["cap"][2], 7.5);
    assert_eq!(poses["0004"]["driven"]["cap"][2], 0.0);
    let probe = &poses["0000"]["probes"]["band"];
    assert!(probe["rest_volume_mm3"].as_f64().unwrap() > 2000.);
    assert!(probe["volume_change"].as_f64().unwrap().abs() < 1e-5);
    assert!(probe["area_mm2"].as_f64().unwrap() > 290.);
    assert!(
        poses["0004"]["probes"]["band"]["volume_change"]
            .as_f64()
            .unwrap()
            .abs()
            > 0.01
    );
    assert_ne!(
        report["alternatives"][0]["poses"]["0004"]["peak_strain"],
        poses["0004"]["peak_strain"]
    );
    let opt = run(
        &format!(
            r#"{bind} --optimize {{"rounds":1,"max_strain_increase":0.05,"pivots":[{{"joint":"pivot","step_mm":[2,0,0]}}],"weights":[{{"selection":{{"object":"base","center_mm":[0,0,10],"radius_mm":5}},"joints":["root","pivot"],"strength":0.2}}],"protect":[{{"object":"base","center_mm":[0,0,10],"radius_mm":30}}]}}"#
        ),
        true,
    );
    assert_eq!(opt["optimization"]["trials"].as_array().unwrap().len(), 4);
    assert_eq!(opt["optimization"]["improved"], false);
    assert!(!dir.join("part.qw/rig.json").exists());
    plan["bindings"][1]["transfer"]["max_distance_mm"] = 0.001.into();
    plan["bindings"][1]["transfer"]["iterations"] = 0.into();
    fs::write(path, plan.to_string()).unwrap();
    run(bind, false);
    fs::remove_dir_all(&dir).unwrap();
}
