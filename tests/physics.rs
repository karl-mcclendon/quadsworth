use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn settle_dry_run_replay_and_rejection() {
    let dir = std::env::temp_dir().join(format!("quadsworth-physics-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |line: &str, ok: bool| {
        let p = Command::new(env!("CARGO_BIN_EXE_quadsworth"))
            .current_dir(&dir)
            .args(line.split_whitespace())
            .output()
            .unwrap();
        assert_eq!(
            p.status.success(),
            ok,
            "{line}: {}",
            String::from_utf8_lossy(&p.stderr)
        );
        if ok {
            serde_json::from_slice::<Value>(&p.stdout).unwrap()
        } else {
            Value::Null
        }
    };
    let spec = json!({"points":[[-10,40,0],[10,40,0],[-10,40,20],[10,40,20]],"triangles":[[0,1,2],[2,1,3]],"pins":[0,1],"targets":[{"node":2,"to":[-10,29,16]}],"bindings":[{"objects":["base"],"radius":70}],"surface":{"name":"canopy"}});
    fs::write(dir.join("proxy.json"), spec.to_string()).unwrap();
    fs::write(dir.join("batch.json"), json!([{"settle":spec}]).to_string()).unwrap();
    let sim = run("simulate proxy.json --positions", true);
    assert_eq!(sim["hinges"], 1);
    assert_eq!(sim["positions_mm"][2], json!([-10., 29., 16.]));
    run("new a.qw --segments 16", true);
    let orig = fs::read(dir.join("a.qw/project.json")).unwrap();
    let dry = run("apply a.qw batch.json --grouped --dry-run", true);
    assert_eq!(
        dry["deformations"]["1"]["simulations"][0]["max_error_mm"],
        sim["max_error_mm"]
    );
    assert_eq!(fs::read(dir.join("a.qw/project.json")).unwrap(), orig);
    run("apply a.qw batch.json --grouped", true);
    run("export a.qw saved.glb", true);
    run("undo a.qw", true);
    assert!(run("inspect a.qw", true)["objects"]["canopy"].is_null());
    run("redo a.qw", true);
    run("export a.qw replay.glb --no-cache", true);
    assert_eq!(
        fs::read(dir.join("saved.glb")).unwrap(),
        fs::read(dir.join("replay.glb")).unwrap()
    );
    let after = fs::read(dir.join("a.qw/project.json")).unwrap();
    run("apply a.qw batch.json", false);
    assert_eq!(fs::read(dir.join("a.qw/project.json")).unwrap(), after);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sample_axial_proxy() {
    let dir = std::env::temp_dir().join(format!("quadsworth-rings-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |line: &str| {
        Command::new(env!("CARGO_BIN_EXE_quadsworth"))
            .current_dir(&dir)
            .args(line.split_whitespace())
            .output()
            .unwrap()
    };
    assert!(
        run("new ball.qw --segments 32 --radius 50")
            .status
            .success()
    );
    for (axis, start, end) in [("x", -25, 25), ("y", 25, -25), ("z", -25, 25)] {
        let p = run(&format!(
            "proxy ball.qw --objects base --axis {axis} --start {start} --end {end} --rings 5 --sides 12 --radius 35 --pin-rings 0,4"
        ));
        assert!(p.status.success(), "{}", String::from_utf8_lossy(&p.stderr));
        let spec: Value = serde_json::from_slice(&p.stdout).unwrap();
        assert_eq!(spec["points"].as_array().unwrap().len(), 60);
        assert_eq!(spec["triangles"].as_array().unwrap().len(), 96);
        assert_eq!(spec["pins"].as_array().unwrap().len(), 24);
        for point in spec["points"].as_array().unwrap() {
            let p: [f64; 3] = serde_json::from_value(point.clone()).unwrap();
            assert!((glam::DVec3::from(p).length() - 50.).abs() < 0.6);
        }
        fs::write(dir.join("rings.json"), p.stdout).unwrap();
        assert!(run("simulate rings.json").status.success());
    }
    assert!(!run("proxy ball.qw --objects base --axis x --start 0 --end 80 --rings 4 --sides 10 --radius 10").status.success());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sewn_preview_contacts_and_replay() {
    let dir = std::env::temp_dir().join(format!("quadsworth-pattern-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |line: &str, ok: bool| {
        let p = Command::new(env!("CARGO_BIN_EXE_quadsworth"))
            .current_dir(&dir)
            .args(line.split_whitespace())
            .output()
            .unwrap();
        assert_eq!(
            p.status.success(),
            ok,
            "{line} {}",
            String::from_utf8_lossy(&p.stderr)
        );
        if ok {
            serde_json::from_slice::<Value>(&p.stdout).unwrap()
        } else {
            Value::Null
        }
    };
    let mut p: Value = serde_json::from_str(include_str!("../examples/canopy.json")).unwrap();
    fs::write(dir.join("pattern.json"), p.to_string()).unwrap();
    run("new form.qw --segments 24", true);
    let original = fs::read(dir.join("form.qw/project.json")).unwrap();
    let result = run("tailor form.qw pattern.json --positions", true);
    assert_eq!(result["environment"]["surfaces"], 1);
    assert!(result["environment"]["contacts"].as_u64().unwrap() > 0);
    assert!(
        result["surface_contacts"]["max_penetration_mm"]
            .as_f64()
            .unwrap()
            < 0.001
    );
    assert_eq!(result["node_ids"]["west"][3], result["node_ids"]["east"][2]);
    assert_eq!(
        fs::read(dir.join("form.qw/project.json")).unwrap(),
        original
    );
    fs::write(dir.join("batch.json"), json!([{"tailor":p}]).to_string()).unwrap();
    run("apply form.qw batch.json", true);
    run("export form.qw a.glb", true);
    run("undo form.qw", true);
    assert!(run("inspect form.qw", true)["objects"]["canopy"].is_null());
    run("redo form.qw", true);
    run("export form.qw b.glb --no-cache", true);
    assert_eq!(
        fs::read(dir.join("a.glb")).unwrap(),
        fs::read(dir.join("b.glb")).unwrap()
    );
    p["name"] = json!("second");
    p["obstacles"][0]["objects"] = json!(["absent"]);
    let saved = fs::read(dir.join("form.qw/project.json")).unwrap();
    fs::write(dir.join("batch.json"), json!([{"tailor":p}]).to_string()).unwrap();
    run("apply form.qw batch.json", false);
    assert_eq!(fs::read(dir.join("form.qw/project.json")).unwrap(), saved);
    fs::remove_dir_all(dir).unwrap();
}
