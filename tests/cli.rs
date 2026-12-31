use serde_json::Value;
use std::{fs, process::Command};

fn runner(dir: &std::path::Path) -> impl Fn(&str, bool) -> Value {
    fs::create_dir(dir).unwrap();
    move |line: &str, success: bool| {
        let output = Command::new(env!("CARGO_BIN_EXE_quadsworth"))
            .current_dir(dir)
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
    run("new a.qw", false);
    ok("mark a.qw pole front:512,512");
    let pole = ok("pick a.qw pole")["hit"]["point"][2].as_f64().unwrap();
    ok("stroke a.qw mask --at pole --radius 14 --amount 1");
    fs::write(
        dir.join("legacy.json"),
        r#"[{"brush":"grab","at":"pole","radius":20,"delta":"0,0,3"}]"#,
    )
    .unwrap();
    ok("apply a.qw legacy.json");
    let depth = || ok("pick a.qw pole")["hit"]["point"][2].as_f64().unwrap();
    assert_eq!(pole, depth());
    ok("clear a.qw");
    ok(r#"solve a.qw --support 22,22,22 {"at":"pole","z":53}"#);
    assert!((depth() - pole - 3.).abs() < 0.001);
    ok("undo a.qw");
    assert_eq!(pole, depth());
    ok("redo a.qw");
    assert!((depth() - pole - 3.).abs() < 0.001);
    ok("undo a.qw");
    ok("mark a.qw ridge front:512,582");
    run("redo a.qw", false);
    ok(
        "stroke a.qw crease --at ridge --via front:512,590 --to front:512,620 --radius 6 --amount 0.3",
    );
    assert_eq!(ok("density a.qw 256")["triangles"], 65024);
    assert_eq!(ok("undo a.qw")["triangles"], 16128);
    let state = fs::read(dir.join("a.qw")).unwrap();
    fs::write(dir.join("bad.json"),r#"[{"brush":"clay","at":"pole","amount":1,"radius":15},{"brush":"pinch","at":"missing","radius":9,"amount":0.2}]"#).unwrap();
    run("apply a.qw bad.json", false);
    run(
        "stroke a.qw grab --at point --radius -1 --delta 1,2,3",
        false,
    );
    run("pick a.qw front:0,0", false);
    assert_eq!(state, fs::read(dir.join("a.qw")).unwrap());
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
    let source = fs::read(dir.join("imported.qw")).unwrap();
    let mut jobs: Vec<_> = ["variant.qw", "a.qw"]
        .iter()
        .map(|project| {
            Command::new(env!("CARGO_BIN_EXE_quadsworth"))
                .current_dir(&dir)
                .args([
                    "sphere",
                    project,
                    "insert",
                    "--center",
                    "0,0,43",
                    "--radius",
                    "12",
                    "--segments",
                    "64",
                ])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for job in &mut jobs {
        assert!(job.wait().unwrap().success());
    }
    assert_eq!(source, fs::read(dir.join("imported.qw")).unwrap());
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
        {"translate":{"object":"insert","delta":[-2,0,0]}},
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
fn persistent_checkpoints() {
    let dir = std::env::temp_dir().join(format!("quadsworth-state-{}", std::process::id()));
    let run = runner(&dir);
    let info = |line: &str| run(&format!("{line} --cache-info"), true);
    let status = |line: &str| info(line)["cache"]["status"].clone();
    let root = dir.join(".quadsworth");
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
    assert_eq!(status("mark a.qw tip front:512,512"), "partial");
    let update = info(r#"solve a.qw --support 22,22,22 {"at":"tip","z":53}"#);
    assert_eq!(update["cache"]["restored"], 1);
    assert_eq!(update["cache"]["replayed"], 1);
    assert_eq!(status("undo a.qw"), "hit");
    assert_eq!(status("redo a.qw"), "hit");
    assert_eq!(status("density a.qw 128"), "miss");
    assert_eq!(info("inspect a.qw")["triangles"], 16128);
    assert_eq!(status("undo a.qw"), "hit");
    fs::create_dir(dir.join("sub")).unwrap();
    assert_eq!(status("fork a.qw sub/b.qw"), "hit");
    assert_eq!(status("inspect sub/b.qw"), "hit");
    assert_eq!(
        status("sphere sub/b.qw extra --center 1,2,3 --radius 8 --segments 16"),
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
    let mut log: Value = serde_json::from_slice(&fs::read(dir.join("a.qw")).unwrap()).unwrap();
    log["history"][1]["solve"]["constraints"][0]["z"] = 55.into();
    fs::write(dir.join("a.qw"), serde_json::to_vec(&log).unwrap()).unwrap();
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
    assert_eq!(fs::read_dir(&root).unwrap().count(), 258);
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
    ok("mark model.qw top xyz:0,0,50");
    ok("mark model.qw side xyz:19,0,46");
    let path = dir.join("model.qw");
    let original = fs::read(&path).unwrap();
    let solve = r#"solve model.qw --support 38,28,30 --mirror {"at":"top","z":51} {"at":"side","relative_to":"top","x":20,"z":-4}"#;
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
        r#"solve model.qw --support 28,28,28 --pin top {"at":"top","z":52}"#,
        false,
    );
    run(
        r#"solve model.qw --support 28,28,28 --mirror {"at":"top","x":1}"#,
        false,
    );
    run(
        r#"solve model.qw --support 5,5,5 {"at":"top","z":50} {"at":"top","z":52}"#,
        false,
    );
    run(
        r#"solve model.qw --support 5,5,5 {"at":"top","x":35}"#,
        false,
    );
    run(
        r#"solve model.qw --support 5,5,5 {"at":"top","zz":35}"#,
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
    let curve = "profile model.qw --along 1,0,0 --normal 0,0,1 --knot -20,46 --knot 0,48 --knot 20,46 --width 12 --depth 20 --blend 8";
    run(&format!("{curve} --tolerance 0.00001"), false);
    let trial = ok(&format!("{curve} --dry-run --tolerance 0.5"));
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
    ok("sphere model.qw other --center 0,0,60 --radius 5 --segments 32");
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
    let path = dir.join("a.qw");
    let gap = |v: Value, name: &str| v["clearances"][name]["after_mm"].as_f64().unwrap();
    let low = |v: Value, name: &str| v["objects"][name]["bounds_mm"][0][2].as_f64().unwrap();
    ok("new a.qw --segments 64 --radius 10");
    ok("sphere a.qw cover --center 0,0,11 --radius 2 --segments 32");
    ok("sphere a.qw cap --center 0,0,14 --radius 1 --segments 32");
    let state = fs::read(&path).unwrap();
    let place = "clearance a.qw seat --objects cover --against base --along 0,0,1 --gap 1.5 --fit";
    let trial = ok(&format!("{place} --dry-run"));
    assert!((gap(trial, "seat") - 1.5).abs() < 0.001);
    assert_eq!(state, fs::read(&path).unwrap());
    ok("clearance a.qw button --objects cap --against cover --along 0,0,1 --gap 0.5");
    ok(place);
    let start = ok("inspect a.qw");
    assert_eq!(start, ok("inspect a.qw --no-cache"));
    assert!((low(start.clone(), "cover") - 11.5).abs() < 0.001);
    assert!((low(start, "cap") - 16.).abs() < 0.001);
    fs::write(
        dir.join("up.json"),
        r#"[{"translate":{"object":"base","delta":[0,0,3]}}]"#,
    )
    .unwrap();
    ok("apply a.qw up.json");
    let raised = ok("inspect a.qw");
    assert!((low(raised.clone(), "cover") - 14.5).abs() < 0.001);
    assert!((low(raised.clone(), "cap") - 19.).abs() < 0.001);
    assert_eq!(raised, ok("inspect a.qw --no-cache"));
    let state = fs::read(&path).unwrap();
    run(&format!("{place} --limit 1"), false);
    run(
        "clearance a.qw bad --objects base --against cap --along 0,0,-1 --gap 0.3",
        false,
    );
    run(
        "clearance a.qw bad --objects base --against base --along 0,0,-1 --gap 1",
        false,
    );
    run(
        "clearance a.qw bad --objects cover --against base --along 0,0,1 --gap 1 --low 200,200,200",
        false,
    );
    run("release a.qw typo", false);
    assert_eq!(state, fs::read(&path).unwrap());
    ok("fork a.qw fork.qw");
    ok("release fork.qw seat");
    assert!((low(ok("inspect fork.qw"), "cover") - 9.).abs() < 0.001);
    ok("release a.qw seat");
    assert!((low(ok("inspect a.qw"), "cover") - 9.).abs() < 0.001);
    ok("undo a.qw");
    assert!((low(ok("inspect a.qw"), "cover") - 14.5).abs() < 0.001);
    ok("redo a.qw");
    ok("release a.qw button");
    assert!(ok("inspect a.qw").get("clearances").is_none());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn localized_clearance_and_smooth_join() {
    let dir = std::env::temp_dir().join(format!("quadsworth-union-{}", std::process::id()));
    let run = runner(&dir);
    let ok = |line: &str| run(line, true);
    ok("new part.qw --radius 5 --segments 32");
    ok("sphere part.qw lug --center 6,0,0 --radius 4 --segments 32");
    let join = "join part.qw shell base lug --cell 0.4 --blend 1.5";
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
    let set = "clearance part.qw pass --objects panel --against shell --along 0,0,1 --gap 1 --radius 3 --low -4,-4,0 --high 4,4,10";
    let v = ok(set);
    assert!(v["clearances"]["pass"]["after_mm"].as_f64().unwrap() >= 0.999);
    let count = v["clearances"]["pass"]["moved_vertices"].as_u64().unwrap();
    assert!(count > 0 && count < 1089);
    ok(&set.replace("--gap 1 ", "--gap 2 "));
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
