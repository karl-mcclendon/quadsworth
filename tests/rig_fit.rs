use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn run(dir: &Path, args: &[&str], ok: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_quadsworth"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        ok,
        "{args:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(if ok { &result.stdout } else { &result.stderr }).unwrap()
}

#[test]
fn embedded_topics() {
    let dir = std::env::temp_dir();
    let topics = run(&dir, &["docs"], true);
    assert_eq!(topics["topics"], run(&dir, &["describe"], true)["topics"]);
    for topic in topics["topics"].as_array().unwrap() {
        let name = topic.as_str().unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("docs/agents/{name}.json"));
        let file: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(run(&dir, &["docs", name], true), file);
        if let Some(schema) = file["schema"].as_str() {
            assert!(run(&dir, &["describe", schema], true).is_object());
        }
    }
    run(&dir, &["docs", "../unknown"], false);
}

#[test]
fn fit_contact_and_pose_suite() {
    let dir = std::env::temp_dir().join(format!("qw-fit-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let cmd = |args: &[&str]| run(&dir, args, true);
    cmd(&["new", "part.qw", "--segments", "24", "--radius", "10"]);
    let model = cmd(&[
        "apply",
        "part.qw",
        r#"[{"sphere":{"name":"stop","segments":24,"center":[19,0,0],"radius":10}}]"#,
    ]);
    let rev = model["revision"].as_str().unwrap();
    let recipe = json!({
        "joints":[{"name":"fixed","position_mm":[-1,0,0]},{"name":"shaft","parent":"fixed","position_mm":[0,0,0]}],
        "bindings":[{"objects":["base"],"segments":[["fixed","shaft"]],"radius_mm":10,"iterations":0},{"objects":["stop"],"rigid":"fixed"}],
        "poses":{"Half":{"shaft":[45,0,0]},"Full":{"shaft":[90,0,0]},"Other":{"shaft":[-30,0,0]}},
        "contacts":[{"objects":["base"],"against":["stop"]}]
    });
    fs::write(dir.join("rig.json"), recipe.to_string()).unwrap();
    let region = json!({"object":"base","center_mm":[10,0,0],"radius_mm":11});
    let fixed = json!({"object":"base","center_mm":[-10,0,0],"radius_mm":4});
    let tip = json!({"object":"base","center_mm":[10,0,0],"radius_mm":1});
    let mut spec = json!({
        "joint":"shaft","axis":0,"range_deg":[0,90],"curve":"linear",
        "regions":[region,{"object":"base","center_mm":[0,0,-10],"radius_mm":4}],
        "protect":[fixed],"max_delta_mm":3,"max_fields":1,"max_strain_increase":1.0,"tolerance_mm":0.001,
        "targets":[{"pose":"Full","selection":tip,"goal":{"position_mm":[8.8,0,0]}},
                   {"pose":"Half","selection":tip,"goal":{"offset_mm":[-0.6,0,0]}},
                   {"pose":"Full","selection":fixed,"goal":{"offset_mm":[0,0,0]}}]});
    let fit = |s: &Value| {
        cmd(&[
            "rig",
            "part.qw",
            "--bind",
            "rig.json",
            "--fit",
            &s.to_string(),
        ])["fit"]
            .clone()
    };
    let out = fit(&spec);
    assert_eq!(out["accepted"], true, "{}", out["after"]);
    assert_eq!(out["selected"].as_array().unwrap().len(), 1);
    assert_eq!(out["selected"][0]["region"], 0);
    assert!(!dir.join("part.qw/rig.json").exists());
    let mut incompatible = spec.clone();
    incompatible["targets"][1]["goal"]["offset_mm"][0] = json!(0.6);
    let bad = fit(&incompatible);
    assert_eq!(bad["accepted"], false);
    assert!(bad["recipe"].is_null());
    assert!(bad["unmet"].as_u64().unwrap() > 0);
    let mut sweep = spec.clone();
    sweep["targets"][0]["pose"] = json!("0004");
    sweep["targets"][1]["pose"] = json!("0002");
    sweep["targets"][2]["pose"] = json!("0004");
    let measured = cmd(&[
        "rig",
        "part.qw",
        "--bind",
        "rig.json",
        "--fit",
        &sweep.to_string(),
        "--sweep",
        r#"{"from":"Rest","to":"Full","steps":4}"#,
    ]);
    assert_eq!(measured["fit"]["sweep"]["samples"], 5);
    assert_eq!(
        measured["fit"]["accepted"], true,
        "{}",
        measured["fit"]["failures"]
    );
    assert_eq!(
        measured["fit"]["additional_stored"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let denied = cmd(&[
        "rig",
        "part.qw",
        "--bind",
        "rig.json",
        "--fit",
        &sweep.to_string(),
        "--sweep",
        r#"{"from":"Rest","to":"Full","steps":4,"max_strain":0.001}"#,
    ]);
    assert_eq!(denied["fit"]["accepted"], false);
    assert_eq!(denied["fit"]["failures"][0], "sweep");
    assert!(denied["fit"]["sweep"]["failed_samples"].as_u64().unwrap() > 0);
    assert!(denied["fit"]["recipe"].is_null());
    let mut held = recipe.clone();
    held["attachments"] = json!([{"name":"anchor","joint":"fixed","selection":tip}]);
    let mut outside = spec.clone();
    outside["targets"] =
        json!([{"pose":"Test","selection":tip,"goal":{"offset_mm":[-0.0008,0,0]}}]);
    outside["tolerance_mm"] = json!(0.0001);
    let result = cmd(&[
        "rig",
        "part.qw",
        "--bind",
        &held.to_string(),
        "--fit",
        &outside.to_string(),
        "--suite",
        r#"{"Test":{"shaft":[0.09,0,0]}}"#,
    ]);
    assert_eq!(result["fit"]["unmet"], 0);
    assert!(
        result["fit"]["failures"][0]
            .as_str()
            .unwrap()
            .starts_with("stored: Full: anchor drift")
    );
    assert!(result["fit"]["recipe"].is_null());
    spec["targets"] = json!([]);
    spec["contacts"] = json!([{"poses":["Full"],"selection":{"object":"base","center_mm":[10,0,0],"radius_mm":6},
        "against":{"object":"stop","center_mm":[9,0,0],"radius_mm":6},"direction":[1,0,0],"min_mm":0.15,"max_mm":0.3}]);
    let solved = fit(&spec);
    assert!(solved["before"][0]["gap_mm"].as_f64().unwrap() < -0.9);
    assert_eq!(
        solved["accepted"], true,
        "{} {}",
        solved["after"], solved["failures"]
    );
    let gap = solved["after"][0]["gap_mm"].as_f64().unwrap();
    assert!((0.15..=0.3).contains(&gap));
    let mut blocked = spec.clone();
    blocked["max_delta_mm"] = json!(0.2);
    assert_eq!(fit(&blocked)["failures"][0], "penetration");
    blocked["contacts"][0]["direction"] = json!([0, 0, 0]);
    run(
        &dir,
        &[
            "rig",
            "part.qw",
            "--bind",
            "rig.json",
            "--fit",
            &blocked.to_string(),
        ],
        false,
    );
    blocked = spec.clone();
    blocked["regions"][0]["object"] = json!("stop");
    run(
        &dir,
        &[
            "rig",
            "part.qw",
            "--bind",
            "rig.json",
            "--fit",
            &blocked.to_string(),
        ],
        false,
    );
    let mut auto = spec.clone();
    auto.as_object_mut().unwrap().remove("regions");
    let mut undeclared = recipe.clone();
    undeclared.as_object_mut().unwrap().remove("contacts");
    let derived = cmd(&[
        "rig",
        "part.qw",
        "--bind",
        &undeclared.to_string(),
        "--fit",
        &auto.to_string(),
    ]);
    let result = &derived["fit"];
    assert_eq!(result["accepted"], true, "{result}");
    assert_eq!(result["selected"].as_array().unwrap().len(), 1);
    assert_eq!(
        result["additional_contact_checks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(result["recipe"]["contacts"], json!([]));
    let mut disjoint = auto.clone();
    disjoint["contacts"][0]["against"] =
        json!({"object":"stop","center_mm":[19,10,0],"radius_mm":5});
    assert_eq!(fit(&disjoint)["after"][0]["missing"], "projected_overlap");
    let mut protect = auto.clone();
    protect["protect"] = json!([region]);
    run(
        &dir,
        &[
            "rig",
            "part.qw",
            "--bind",
            "rig.json",
            "--fit",
            &protect.to_string(),
        ],
        false,
    );
    let saved = cmd(&[
        "rig",
        "part.qw",
        "--bind",
        &solved["recipe"].to_string(),
        "--if-revision",
        rev,
    ]);
    let replay = cmd(&["rig", "part.qw", "--fit", &spec.to_string()]);
    assert_eq!(replay["current_rig_revision"], saved["rig_revision"]);
    assert_eq!(replay["fit"]["before"][0]["gap_mm"], gap);
    assert_eq!(replay["fit"]["selected"], json!([]));
    assert_eq!(replay["saved"], false);
    fs::remove_dir_all(dir).unwrap();
}
