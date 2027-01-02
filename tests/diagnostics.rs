use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn ranked_diagnostics_on_folded_and_flat_panels() {
    let dir = std::env::temp_dir().join(format!("quadsworth-diagnose-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |line: &str, ok: bool| {
        let out = Command::new(env!("CARGO_BIN_EXE_quadsworth"))
            .current_dir(&dir)
            .args(line.split_whitespace())
            .output()
            .unwrap();
        assert_eq!(
            out.status.success(),
            ok,
            "{line}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        if ok {
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        } else {
            Value::Null
        }
    };
    let mut recipe = vec![
        json!({"transform":{"objects":["base"],"scale":[1,1,1],"translate":[0.31,0.17,0.62]}}),
    ];
    for (name, sign, subdivide) in [("trough", 1, 0), ("ridge", -1, 0), ("sheet", 0, 2)] {
        let flat: Vec<_> = (-1..=1)
            .flat_map(|y| (-1..=1).map(move |x| [x * 10_i32, y * 10]))
            .collect();
        let placed: Vec<_> = flat.iter().map(|&[x, y]| [x, y, sign * x.abs()]).collect();
        let mut triangles = vec![];
        for i in [0, 1, 3, 4] {
            triangles.extend([[i, i + 1, i + 3], [i + 3, i + 1, i + 4]]);
        }
        recipe.push(json!({"tailor":{"name":name,"subdivide":subdivide,
          "panels":[{"name":"fabric","flat":flat,"placed":placed,"triangles":triangles,"pins":[0,1,2,3,4,5,6,7,8]}]}}));
    }
    let placed: Vec<_> = (-1..=1)
        .flat_map(|y| (-2..=2).map(move |x: i32| [x * 10, y * 10, x.max(0).pow(2)]))
        .collect();
    let flat: Vec<_> = placed.iter().map(|p| [p[0], p[1]]).collect();
    let mut triangles = vec![];
    for i in [0, 1, 2, 3, 5, 6, 7, 8] {
        triangles.extend([[i, i + 1, i + 5], [i + 5, i + 1, i + 6]]);
    }
    let pins: Vec<_> = (0..placed.len()).collect();
    recipe.push(json!({"tailor":{"name":"ramp","panels":[{"name":"ramp","flat":flat,"placed":placed,"triangles":triangles,"pins":pins}]}}));
    fs::write(dir.join("fold.json"), serde_json::to_vec(&recipe).unwrap()).unwrap();
    run("new a.qw --radius 7 --segments 24", true);
    run("apply a.qw fold.json --grouped", true);
    let curved = run(
        "diagnose a.qw --objects ramp,sheet --curvature-jump 0.005",
        true,
    );
    let local = &curved["diagnostics"];
    assert_eq!(
        local["curvature_jump_per_mm"]["ranked"][0]["object"],
        "ramp"
    );
    assert_eq!(local["dihedral_deg"]["regions"], 0);
    assert_eq!(local["pinch_deg"]["regions"], 0);
    let original = fs::read(dir.join("a.qw/project.json")).unwrap();
    let line = "diagnose a.qw --objects trough,ridge,sheet --against base --max-gap 8 --radius 16 --limit 1";
    let result = run(line, true);
    let d = &result["diagnostics"];
    assert_eq!(d["pinch_deg"]["ranked"][0]["object"], "trough", "{d}");
    assert_eq!(d["pinch_deg"]["regions"], 1);
    assert_eq!(d["dihedral_deg"]["regions"], 2);
    assert_eq!(d["surface_strain"]["regions"], 2);
    assert_eq!(d["surface_strain"]["ranked"][0]["panel"], "fabric");
    assert!(
        (d["surface_strain"]["ranked"][0]["value"].as_f64().unwrap() - 0.414214).abs() < 0.00001
    );
    assert_eq!(d["panel_edges_checked"], 48);
    assert_eq!(d["skipped_topology"], json!([]));
    assert_eq!(d["support_gap_mm"]["ranked"][0]["against"], "base");
    assert!(d["crossings"]["length_mm"].as_f64().unwrap() > 0.);
    assert_eq!(run(&format!("{line} --no-cache"), true)["diagnostics"], *d);
    let clip = run(&format!("{line} --low=-1,-1,-1 --high=1,1,1"), true);
    assert_eq!(clip["diagnostics"]["crossings"]["triangle_pairs"], 0);
    assert_eq!(clip["diagnostics"]["support_gap_mm"]["samples"], 0);
    assert_eq!(clip["diagnostics"]["pinch_deg"]["samples"], 1);
    for args in [
        "--radius 0",
        "--angle NaN",
        "--curvature-jump=-1",
        "--max-gap 6",
        "--max-strain=-1",
        "--against base",
        "--low=0,0,0",
        "--high=0,0,0 --low=1,1,1",
    ] {
        run(&format!("diagnose a.qw {args}"), false);
    }
    assert_eq!(fs::read(dir.join("a.qw/project.json")).unwrap(), original);
    fs::remove_dir_all(dir).unwrap();
}
