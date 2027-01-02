use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

struct Sandbox(PathBuf);
impl Sandbox {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("qw-agent-{}", getrandom::u64().unwrap()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn cmd(&self, args: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_quadsworth"));
        command
            .current_dir(&self.0)
            .arg("--no-daemon")
            .args(args.split_whitespace());
        command
    }
    fn run(&self, args: &str, input: Value, code: i32) -> Value {
        let mut child = self
            .cmd(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if !input.is_null() {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.to_string().as_bytes())
                .unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{args}: {} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(if code == 1 { &out.stderr } else { &out.stdout }).unwrap()
    }
    fn ok(&self, args: &str) -> Value {
        self.run(args, Value::Null, 0)
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
#[test]
fn serialized_writers_and_stale_requests() {
    let d = Sandbox::new();
    let initial = d.ok("new test.qw --segments 16");
    let rev = initial["revision"].as_str().unwrap();
    let mut children = vec![];
    for i in 0..4 {
        let f = format!("s{i}.json");
        fs::write(
            d.0.join(&f),
            json!([{"sphere":{"name":format!("s{i}"),"center":[i,0,0],"radius":1,"segments":96}}])
                .to_string(),
        )
        .unwrap();
        children.push(
            d.cmd(&format!("apply test.qw {f}"))
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
    }
    for c in children {
        assert!(c.wait_with_output().unwrap().status.success());
    }
    let report = d.ok("inspect test.qw --no-cache");
    assert_eq!(report["edits"], 4);
    assert_eq!(report["objects"].as_object().unwrap().len(), 5);
    assert_eq!(
        d.run(&format!("undo test.qw --if-revision {rev}"), Value::Null, 1)["error"],
        "revision_conflict"
    );
    assert_eq!(report, d.ok("inspect test.qw"));
}
#[test]
fn checked_preview_commit_and_replay() {
    let d = Sandbox::new();
    let v = d.ok("new p.qw --segments 48 --radius 10");
    let selection = json!({"object":"base","center_mm":[0,0,10],"radius_mm":5});
    let q = d.run("query p.qw -", json!({"selection":selection}), 0);
    let region = &q["query"]["selection"];
    let measure =
        json!({"depth_error_mm":{"objects":["base"],"points_mm":[[0,0,10.5]],"direction":[0,0,1]}});
    let g = json!({"name":"max","measure":measure,"max":0.08,"hard":true});
    let recipe = json!([{"field":{"selection":region,"max_shift_mm":0.2,"grid":{"u":[1,0,0],"v":[0,1,0],"samples":[[0.1,0.1],[0.1,0.1]]}}},{"search":{"selection":region,"goals":[{"name":"depth","measure":measure,"max":0.001}],"max_shift_mm":0.4,"candidates":9,"require_improvement":true}},{"require":g}]);
    let cmd = format!(
        "apply p.qw - --if-revision {}",
        v["revision"].as_str().unwrap()
    );
    let preview = d.run(&format!("{cmd} --dry-run"), recipe.clone(), 0);
    assert_eq!(v["revision"], d.ok("inspect p.qw")["revision"]);
    let saved = d.run(&cmd, recipe, 0);
    assert_eq!(preview["candidate_revision"], saved["revision"]);
    assert_eq!(preview["deformations"], saved["deformations"]);
    assert_eq!(saved["requirements"]["passed"], true);
    let bad = json!([{"transform":{"objects":["base"],"scale":[1,1,1],"translate":[0,0,-1]}}]);
    assert_eq!(
        d.run("apply p.qw -", bad, 1)["error"],
        "constraint_violation"
    );
    assert_eq!(d.ok("verify p.qw --no-cache")["passed"], true);
    d.ok("undo p.qw 3");
    d.ok("redo p.qw 3");
    assert_eq!(
        saved["revision"],
        d.ok("inspect p.qw --no-cache")["revision"]
    );
}
#[test]
fn discovery_matches_the_edit_and_measurement_protocols() {
    use std::collections::BTreeSet;
    let d = Sandbox::new();
    let catalog = d.ok("describe");
    let index = &catalog["capabilities"];
    assert_eq!(*index, d.ok("docs capabilities"));
    let edits: BTreeSet<_> = index["edits_by_intent"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|items| items.as_array().unwrap())
        .map(|op| op.as_str().unwrap())
        .collect();
    assert_eq!(
        edits,
        catalog["edits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect()
    );
    let topics = catalog["topics"].as_array().unwrap();
    for topic in index["topics"].as_object().unwrap().values() {
        assert!(topics.contains(topic), "{topic}");
    }
    let mut metrics = BTreeSet::new();
    for entry in index["measurements"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|a| a.as_array().unwrap())
    {
        if let Some(cmd) = entry.get("command") {
            assert!(
                catalog["commands"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["name"] == *cmd),
                "{cmd}"
            );
        }
        if let Some(topic) = entry.get("topic") {
            assert!(topics.contains(topic), "{topic}");
        }
        if let Some(schema) = entry.get("schema") {
            assert!(
                catalog["schemas"].as_array().unwrap().contains(schema),
                "{schema}"
            );
        }
        if let Some(metric) = entry["metric"].as_str() {
            metrics.insert(metric);
        }
    }
    let plan = d.ok("describe verify");
    let variants = plan["$defs"]["Metric"]["oneOf"].as_array().unwrap();
    for variant in variants {
        let name = variant["required"][0].as_str().unwrap();
        assert!(metrics.remove(name), "unindexed metric {name}");
        let schema = d.ok(&format!("describe --metric {name}"));
        assert_eq!(schema["properties"], plan["$defs"]["Goal"]["properties"]);
        assert_eq!(schema["$defs"]["Metric"]["oneOf"], json!([variant]));
    }
    assert!(metrics.is_empty(), "unknown metrics {metrics:?}");
    assert_eq!(
        d.ok("describe --metric triangles")["$defs"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        d.run("describe --metric unknown", Value::Null, 1)["message"],
        "unknown metric unknown"
    );
}

#[test]
fn describes_and_locates_errors() {
    let d = Sandbox::new();
    let ops = d.ok("describe");
    for op in ops["edits"].as_array().unwrap() {
        let schema = d.ok(&format!("describe {}", op.as_str().unwrap()));
        assert_eq!(schema["oneOf"][0]["required"][0], *op);
        if op == "group" || op == "assembly" {
            if op == "group" {
                let nested = &schema["oneOf"][0]["properties"]["group"]["properties"]["edits"];
                assert_eq!(nested["items"]["$ref"], "#/$defs/Edit");
                let children = schema["$defs"]["Edit"]["oneOf"].as_array().unwrap();
                assert!(children.iter().all(|item| item["required"][0] != "group"));
                assert_eq!(children.len() + 1, ops["edits"].as_array().unwrap().len());
            }
            let proto = &schema["$defs"]["Assembly"]["properties"]["prototype"];
            let variants = proto["items"]["oneOf"].as_array().unwrap();
            assert!(variants.iter().any(|item| item["required"][0] == "sphere"));
            assert!(
                variants
                    .iter()
                    .all(|item| item["required"][0] != "assembly")
            );
        }
    }
    let issue = d.run(
        "compose p.qw -",
        json!([{"sphere":{"center":[1,"bad",3]}}]),
        1,
    );
    assert!(issue["path"].as_str().unwrap().contains("center"));
    assert!(!d.0.join("p.qw").exists());
}
#[test]
fn explicit_reprojection() {
    let d = Sandbox::new();
    d.ok("new p.qw --segments 32");
    let r = d.run(
        "query p.qw -",
        json!({"selection":{"object":"base","center_mm":[0,0,50],"radius_mm":8}}),
        0,
    );
    let q = &r["query"];
    d.ok(r#"apply p.qw [{"density":48}]"#);
    let mut query = json!({"selection":q["selection"]});
    d.run("query p.qw -", query.clone(), 1);
    query["reproject"] = json!({"from_mm":q["center_mm"],"normal":q["normal"],"max_distance_mm":0.2,"min_normal_dot":0.9});
    assert_eq!(
        d.run("query p.qw -", query.clone(), 0)["query"]["reprojection"]["topology_changed"],
        true
    );
    query["reproject"]["normal"] = json!([0, 0, -1]);
    d.run("query p.qw -", query, 1);
}

#[test]
fn parametric_inputs_and_project_verification() {
    let d = Sandbox::new();
    let curve = json!({"parametric":{"name":"coil","color":[0.2,0.6,0.1],"parameters":{"radius":4},"shape":{"curve":{"samples":48,"segments":10,"up":[0,0,1],"xyz":[{"mul":["radius",{"cos":{"mul":["u","tau",2]}}]},{"mul":["radius",{"sin":{"mul":["u","tau",2]}}]},{"mul":[6,"u"]}],"radii":[0.3,0.2]}}}});
    let sheet = json!({"parametric":{"name":"sheet","color":[0.4,0.2,0.6],"shape":{"surface":{"samples":[5,8],"xyz":["u","v",{"add":[10,{"mul":["u","v"]}]}]}}}});
    d.run("compose p.qw -", json!([curve, sheet]), 0);
    let r = d.ok("inspect p.qw");
    assert_eq!(r["objects"]["sheet"]["vertices"], 40);
    assert_eq!(r["objects"]["coil"]["vertices"], 482);
    let plan = d.0.join("p.qw/verify.json");
    fs::write(&plan, r#"{"closed":true}"#).unwrap();
    assert_eq!(
        d.run("verify p.qw", Value::Null, 2)["failures"],
        json!(["topology"])
    );
    fs::write(
        plan,
        r#"{"checks":[{"name":"budget","measure":{"triangles":{"objects":["*"]}},"max":1500}]}"#,
    )
    .unwrap();
    assert_eq!(d.ok("verify p.qw")["passed"], true);
}
#[test]
fn join_after_unmark_and_guarded_creation() {
    let d = Sandbox::new();
    let mark = json!({"mark":{"name":"tip","object":"base","at":"xyz:0,0,5"}});
    let lug = json!({"sphere":{"name":"lug","center":[6,0,0],"radius":4,"segments":24}});
    let join = json!({"join":{"objects":["base","lug"],"name":"shell","cell":0.4,"blend":1.5}});
    d.ok("new p.qw --radius 5 --segments 24");
    d.run("apply p.qw -", json!([mark, lug.clone()]), 0);
    d.run("apply p.qw -", json!([join.clone()]), 1);
    d.run(
        "apply p.qw -",
        json!([{"unmark":{"object":"base","name":"tip"}},join]),
        0,
    );
    let bad = json!({"require":{"name":"budget","measure":{"triangles":{"objects":["*"]}},"max":10,"hard":true}});
    assert_eq!(
        d.run("compose oversize.qw -", json!([lug, bad]), 1)["error"],
        "constraint_violation"
    );
    assert!(!d.0.join("oversize.qw").exists());
}

fn sheet(name: &str, left: f64, right: f64) -> Value {
    let rows: Vec<Vec<_>> = (-2..=2)
        .map(|y| {
            (-10..=10)
                .map(|x| json!([x, y, left + (right - left) * f64::from(x + 10) / 20.]))
                .collect()
        })
        .collect();
    json!({"loft":{"name":name,"rows":rows,"steps":1,"around":1,"flip":true,"color":[1,1,1]}})
}
fn turned(path: &[(f64, f64)]) -> Value {
    let rows: Vec<Vec<_>> = path
        .iter()
        .map(|&(r, z)| {
            (0..64)
                .map(|i| {
                    let (s, c) = (std::f64::consts::TAU * f64::from(i) / 64.).sin_cos();
                    [r * c, r * s, z]
                })
                .collect()
        })
        .collect();
    json!({"loft":{"name":"part","rows":rows,"steps":1,"around":1,"closed":true,"caps":true,"flip":true,"color":[1,1,1]}})
}
fn check_model(d: &Sandbox, checks: Value, code: i32) -> Value {
    fs::write(
        d.0.join("checks.json"),
        json!({"checks":checks}).to_string(),
    )
    .unwrap();
    d.run(
        "verify p.qw --details --no-cache --suite checks.json",
        Value::Null,
        code,
    )["results"]
        .clone()
}
#[test]
fn transverse_crossings_and_isolated_walls() {
    let d = Sandbox::new();
    let bad = json!({"indexed":{"name":"panel","positions":[[-3,-3,0],[3,-3,0],[0,3,0],[-1,0,-1],[1,0,-1],[0,0,1]],"triangles":[[0,1,2],[3,4,5]],"shading_normals":vec![[0,0,1];6],"colors":vec![[1,1,1];6],"mask":vec![0;6],"marks":{}}});
    d.run("compose p.qw -", json!([bad]), 0);
    let v = check_model(
        &d,
        json!([{"name":"intact","measure":{"self_intersections":{"objects":["*"]}},"max":0}]),
        2,
    );
    assert_eq!(v["self_intersections"]["pairs"], 1);
    assert_eq!(v["goals"]["checks"][0]["value"], 1.);
    for key in ["selection", "against"] {
        let area = &v["self_intersections"]["findings"][0][key];
        let q = d.run("query p.qw -", json!({"selection":area}), 0);
        assert_eq!(q["query"]["vertices"], 3);
    }
    let d = Sandbox::new();
    let path: Vec<_> = (1..=40)
        .map(|i| (i as f64 / 4., 0.))
        .chain((1..=40).rev().map(|i| (i as f64 / 4., -2.)))
        .collect();
    let initial = d.run("compose p.qw -", json!([turned(&path)]), 0);
    let cmd = format!(
        "apply p.qw - --if-revision {}",
        initial["revision"].as_str().unwrap()
    );
    let relief = |depth: f64| json!([{"relief":{"object":"part","direction":[0,0,1],"guides":[{"points":[[0,0,0,4,-depth]]}]}}]);
    d.run(&format!("{cmd} --dry-run"), relief(1.), 0);
    assert!(
        d.run(&cmd, relief(3.), 1)["message"]
            .as_str()
            .unwrap()
            .contains("self-intersection")
    );
    assert_eq!(initial["revision"], d.ok("inspect p.qw")["revision"]);
    let sel = json!({"connected":{"object":"part","center_mm":[0,0,0],"radius_mm":4}});
    let q = d.run("query p.qw -", json!({"selection":sel}), 0);
    assert_eq!(q["query"]["bounds_mm"][0][2], 0.);
    d.run(&cmd,json!([{"field":{"selection":q["query"]["selection"],"direction":[0,0,1],"max_shift_mm":0.4,"grid":{"u":[1,0,0],"v":[0,1,0],"samples":[[0.4,0.4],[0.4,0.4]]}}}]),0);
    let back = d.ok("section p.qw --along 1,0,0 --normal 0,0,-1 --start=-4 --end=4");
    let gap = json!({"surface":{"object":"part","layer":0},"against":{"object":"part","layer":1},"path":{"points_mm":[[-3,0,0],[3,0,0]],"samples":25},"direction":[0,0,1],"quantity":"height_mm","min":1.999,"max":2.401});
    check_model(
        &d,
        json!([{"name":"two_sides","measure":{"curve_error":gap},"max":0}]),
        0,
    );
    assert!(
        back["section_mm"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| (p[1].as_f64().unwrap() - 2.).abs() < 1e-5)
    );
    let front = d.ok("section p.qw --along 1,0,0 --normal 0,0,1 --start=-4 --end=4");
    assert!((front["section_mm"][16][1].as_f64().unwrap() - 0.4).abs() < 1e-5);
    d.ok("verify p.qw");
}
#[test]
fn section_measures_hidden_material_and_profile() {
    for r in [3., 6.] {
        let d = Sandbox::new();
        d.run(
            "compose p.qw -",
            json!([turned(&[
                (3., -6.),
                (r, -5.),
                (r, -2.),
                (3., -1.),
                (3., 0.),
                (10., 0.),
                (10., -10.)
            ])]),
            0,
        );
        let s = d.ok("section p.qw --along 1,0,0 --normal 0,0,1 --start=-9 --end=9");
        let c = &s["section"]["contours"];
        assert_eq!(c.as_array().unwrap().len(), 1);
        assert_eq!(c[0]["closed"], true);
        let plane = json!({"object":"part","along":[1,0,0],"normal":[0,0,1]});
        let goal = |name: &str, stat: Value, v: f64| json!({"name":name,"measure":{"section":{"plane":plane,"stat":stat}},"min":v-0.001,"max":v+0.001});
        let v = check_model(
            &d,
            json!([
                goal(
                    "return",
                    json!({"undercut_mm":{"axis_mm":0,"mouth_mm":-0.5,"inside_mm":-3}}),
                    r - 3.
                ),
                goal(
                    "depth",
                    json!({"cavity_depth_mm":{"at_mm":0,"rim_mm":0}}),
                    6.
                ),
                goal("wall", json!({"wall_mm":{"at_mm":0,"index":0}}), 4.),
                goal(
                    "profile",
                    json!({"deviation_mm":{"contour":0,"points_mm":c[0]["points_mm"],"closed":true,"spacing_mm":0.25}}),
                    0.
                )
            ]),
            0,
        );
        assert_eq!(v["goals"]["passed"], true);
    }
}
#[test]
fn continuous_gap_fit_replay_and_missing_samples() {
    let d = Sandbox::new();
    let v = d.run(
        "compose p.qw -",
        json!([sheet("base", 0., 0.), sheet("seal", 0.02, 2.02)]),
        0,
    );
    let catalog = d.ok("describe");
    let gap = catalog["capabilities"]["measurements"]["layer_order_and_separation"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["quantity"] == "height_mm")
        .unwrap();
    let metric = gap["metric"].as_str().unwrap();
    let c = json!({"surface":{"object":"seal"},"against":{"object":"base"},"path":{"points_mm":[[-10,0,0],[10,0,0]],"samples":101},"direction":[0,0,1],"quantity":gap["quantity"],"min":0.,"max":0.05});
    let goal = json!({"name":"seam","measure":{(metric):c},"max":0,"hard":true});
    let check = check_model(&d, json!([goal]), 2);
    let evidence = &check["goals"]["checks"][0]["evidence"];
    for key in gap["evidence"].as_array().unwrap() {
        assert!(evidence.get(key.as_str().unwrap()).is_some(), "{key}");
    }
    assert_eq!(evidence["failed"], 99);
    for key in ["selection", "against"] {
        let query = d.run("query p.qw -", json!({"selection":evidence[key]}), 0);
        assert!(query["query"]["vertices"].as_u64().unwrap() >= 3);
    }
    assert_eq!(evidence["longest_break_samples"], 99);
    let mut missing = goal.clone();
    missing["measure"]["curve_error"]["path"]["points_mm"][1][0] = json!(11);
    let result = check_model(&d, json!([missing]), 2);
    assert_eq!(result["goals"]["checks"][0]["evidence"]["missing"], 5);
    let recipe = json!([{"fit_curves":{"selection":{"object":"seal","center_mm":[0,0,0],"radius_mm":30},"constraints":[c],"max_shift_mm":3.,"passes":32,"require_limits":true}},{"require":goal}]);
    let cmd = format!(
        "apply p.qw - --if-revision {}",
        v["revision"].as_str().unwrap()
    );
    let preview = d.run(&format!("{cmd} --dry-run"), recipe.clone(), 0);
    let saved = d.run(&cmd, recipe, 0);
    assert_eq!(preview["candidate_revision"], saved["revision"]);
    assert_eq!(saved["requirements"]["passed"], true);
    d.ok("undo p.qw 2");
    d.ok("redo p.qw 2");
    let mut held = goal;
    held["name"] = json!("held");
    held["measure"]["curve_error"]["path"]["samples"] = json!(201);
    check_model(&d, json!([held]), 0);
}

#[test]
fn capture_protect_and_remeasure_attachment() {
    let d = Sandbox::new();
    d.ok("new p.qw --radius 10 --segments 64");
    let ring: Vec<_> = (0..64)
        .map(|i| {
            let (s, c) = (std::f64::consts::TAU * f64::from(i) / 64.).sin_cos();
            let r = 50f64.sqrt();
            [c * r, r, s * r]
        })
        .collect();
    let capture = |n: usize, r: f32| {
        d.run("query p.qw -",json!({"capture":{"object":"base","path":{"points_mm":ring,"closed":true,"samples":n},"max_distance_mm":0.01,"radius_mm":r}}),0)["query"]["selection"].clone()
    };
    let protection = capture(32, 1.7);
    let witness = capture(128, 0.5);
    let goals = json!([{"name":"attachment","measure":{"drift_mm":witness["band"]},"max":0.0001},{"name":"tilt","measure":{"normal_drift_deg":witness["band"]},"max":0.01}]);
    let mut solve = json!({"solve":{"object":"base","support":[20,20,20],"constraints":[{"at":"xyz:0,10,0","y":14}]}});
    d.run("apply p.qw -", json!([solve]), 0);
    assert_eq!(check_model(&d, goals.clone(), 2)["goals"]["failed"], 2);
    d.ok("undo p.qw 1");
    solve["solve"]["protect"] = json!([protection]);
    d.run("apply p.qw -", json!([solve]), 0);
    check_model(&d, goals, 0);
    d.run("apply p.qw -", json!([{"density":48}]), 1);
    d.ok("undo p.qw 1");
    d.run("apply p.qw -", json!([{"density":48}]), 0);
    d.run("query p.qw -", json!({"selection":witness}), 1);
}

#[test]
fn fit_signed_transition_and_terminal_slope() {
    for sign in [1., -1.] {
        let d = Sandbox::new();
        d.run("compose p.qw -", json!([sheet("panel", 0., 0.)]), 0);
        let curve = |quantity: &str, min: Value, max: Value| json!({"path":{"points_mm":[[0,0,0],[4,0,0]],"samples":5},"direction":[0,0,1],"surface":{"object":"panel"},"quantity":quantity,"min":min,"max":max});
        let heights = [2., 1., 0.3, 0., 0.].map(|v| sign * v);
        let height = curve(
            "height_mm",
            json!(heights.map(|v| v - 0.01)),
            json!(heights.map(|v| v + 0.01)),
        );
        let slope = curve("end_slope", json!(-0.001), json!(0.001));
        let k = curve(
            "signed_curvature_per_mm",
            json!(if sign > 0. { 0.1 } else { -0.5 }),
            json!(if sign > 0. { 0.5 } else { -0.1 }),
        );
        let mut op = json!({"fit_curves":{"selection":{"connected":{"object":"panel","center_mm":[0,0,0],"radius_mm":7}},"constraints":[height,slope,k],"max_shift_mm":0.1,"passes":64}});
        let preview = d.run("apply p.qw - --dry-run", json!([op]), 0);
        assert_eq!(preview["unmet"].as_array().unwrap().len(), 1);
        op["fit_curves"]["max_shift_mm"] = json!(3);
        op["fit_curves"]["require_limits"] = json!(true);
        d.run("apply p.qw -", json!([op]), 0);
        let checks: Vec<_> = [height, slope, k]
            .into_iter()
            .enumerate()
            .map(|(i, c)| json!({"name":i.to_string(),"measure":{"curve_error":c},"max":0}))
            .collect();
        check_model(&d, json!(checks), 0);
    }
}

#[test]
fn connected_barrier_stops_propagation() {
    let d = Sandbox::new();
    d.run("compose p.qw -", json!([sheet("strip", 0., 0.)]), 0);
    let boundary = json!({"object":"strip","center_mm":[0,0,0],"radius_mm":2.1});
    let q=d.run("query p.qw -",json!({"selection":{"connected":{"object":"strip","center_mm":[-6,0,0],"radius_mm":20},"boundaries":[boundary]}}),0);
    assert!(q["query"]["bounds_mm"][1][0].as_f64().unwrap() < 0.);
    assert_eq!(
        d.run(
            "query p.qw -",
            json!({"selection":q["query"]["selection"]}),
            0
        )["query"],
        q["query"]
    );
}

#[test]
fn whole_region_guard_and_signed_curvature() {
    let mut signs = vec![];
    for height in [-1., 1.] {
        let d = Sandbox::new();
        d.run("compose p.qw -", json!([sheet("panel", 0., 0.)]), 0);
        let sel = json!({"connected":{"object":"panel","center_mm":[0,0,0],"radius_mm":2.5}});
        let band = d.run(
            "query p.qw -",
            json!({"selection":sel,"capture_vertices":true}),
            0,
        )["query"]["band"]
            .clone();
        let drift = json!({"name":"region","measure":{"drift_mm":band},"max":0.1,"hard":true});
        let edit = json!({"relief":{"object":"panel","selection":sel,"direction":[0,0,1],"guides":[{"points":[[0,0,0,2,height]]}]}});
        assert_eq!(
            d.run("apply p.qw -", json!([edit,{"require":drift}]), 1)["error"],
            "constraint_violation"
        );
        d.run("apply p.qw -", json!([edit]), 0);
        let check = json!({"name":"curvature","measure":{"curvature":{"selection":sel,"stat":"signed_peak_curvature"}},"max":100});
        let result = check_model(&d, json!([check]), 0);
        signs.push(result["goals"]["checks"][0]["value"].as_f64().unwrap());
    }
    assert!(signs[0] * signs[1] < 0.);
}

#[test]
fn search_and_fit_use_curve_residuals() {
    let d = Sandbox::new();
    d.run("compose p.qw -", json!([sheet("panel", 0., 0.)]), 0);
    let sel = json!({"connected":{"object":"panel","center_mm":[0,0,0],"radius_mm":8}});
    let mut constraint = json!({"surface":{"object":"panel","selection":sel},"path":{"points_mm":[[-1,0,0],[1,0,0]],"samples":3},"direction":[0,0,1],"quantity":"height_mm","min":0.19,"max":0.21});
    let goal = json!({"name":"height","measure":{"curve_error":constraint},"max":0});
    let search = json!({"search":{"selection":sel,"goals":[goal],"directions":[[0,0,1]],"candidates":5,"max_shift_mm":0.2,"require_improvement":true}});
    d.run("apply p.qw -", json!([search]), 0);
    check_model(&d, json!([goal]), 0);
    constraint["quantity"] = json!("signed_curvature_per_mm");
    constraint["min"] = json!(-0.2);
    constraint["max"] = json!(-0.1);
    let fit = json!({"fit_curves":{"selection":sel,"constraints":[constraint],"passes":32,"require_limits":true,"max_shift_mm":0.5}});
    d.run("apply p.qw -", json!([fit]), 0);
    check_model(
        &d,
        json!([{"name":"transition","measure":{"curve_error":constraint},"max":0}]),
        0,
    );
}

#[test]
fn clearance_and_ambiguity_in_a_rotated_section() {
    let d = Sandbox::new();
    let part = turned(&[
        (3., -6.),
        (6., -5.),
        (6., -2.),
        (3., -1.),
        (3., 0.),
        (10., 0.),
        (10., -10.),
    ]);
    d.run("compose p.qw -", json!([part]), 0);
    let plane = json!({"object":"part","along":[0,0,1],"normal":[1,0,0]});
    let mut check = json!({"name":"inside","measure":{"section":{"plane":plane,"stat":{"clearance_mm":{"at_mm":-3,"index":0}}}},"min":11.99,"max":12.01});
    check_model(&d, json!([check]), 0);
    check["measure"]["section"]["stat"]["clearance_mm"]["at_mm"] = json!(0.);
    assert_eq!(
        check_model(&d, json!([check]), 2)["goals"]["unmeasured"],
        true
    );
}

fn plate(name: &str, z: f32) -> Value {
    json!({"name":name,"color":[0.3,0.5,0.7],"bounds":[-6,-4,6,4],"offset_mm":z,"thickness_mm":1.5,"edge_mm":1.0,"tolerance_mm":0.04})
}

#[test]
fn constructive_dependencies_rebuild_in_order_with_undo() {
    let d = Sandbox::new();
    let mut strip = plate("strip", 3.);
    strip["on"] = json!("panel");
    strip["bounds"] = json!([-4, -2, 4, 2]);
    let mut panel = plate("panel", 0.);
    let create = json!([{"construct":{"name":"rack","surfaces":[strip,panel]}}]);
    d.run("compose p.qw -", create, 0);
    let inspect = || d.ok("inspect p.qw");
    let before = inspect();
    assert_eq!(before["objects"]["strip"]["bounds_mm"][1][2], 3.);
    panel["guides"] = json!([{"points":[[-2,0,1.7,1],[2,0,1.7,1]]}]);
    let change = json!([{"revise":{"graph":"rack","surfaces":[panel]}}]);
    let preview = d.run("apply p.qw - --dry-run", change.clone(), 0);
    assert_eq!(inspect(), before);
    let saved = d.run("apply p.qw -", change, 0);
    assert_eq!(preview["candidate_revision"], saved["revision"]);
    let after = inspect();
    assert_eq!(after["objects"]["strip"]["bounds_mm"][1][2], 4.);
    assert!(
        after["objects"]["panel"]["vertices"].as_u64()
            > before["objects"]["panel"]["vertices"].as_u64()
    );
    assert_eq!(after, d.ok("inspect p.qw --no-cache"));
    d.ok("undo p.qw 1");
    assert_eq!(inspect()["objects"], before["objects"]);
    d.ok("redo p.qw 1");
    assert_eq!(inspect(), after);
    let bad = json!([{"revise":{"graph":"rack","surfaces":[{"on":"strip","name":"panel","color":[0,0,0],"bounds":[0,0,1,1],"thickness_mm":1,"edge_mm":1,"tolerance_mm":0.1}]}}]);
    d.run("apply p.qw -", bad, 1);
    assert_eq!(inspect(), after);
}

#[test]
fn constructive_joint_solves_and_failure_is_atomic() {
    let d = Sandbox::new();
    let mut gap = json!({"name":"gap","surface":"upper","against":"lower","path":[[-2,0,5],[2,0,5]],"reference_path":[[-2,0,0],[2,0,0]],"direction":[0,0,1],"samples":3,"target":5.35,"tolerance":0.02,"support_mm":3,"capture_mm":0.2,"max_shift_mm":1});
    let shift = json!({"name":"shift","surface":"upper","path":[[0,0,5]],"direction":[1,0,0],"samples":1,"target":0.12,"tolerance":0.01,"support_mm":3,"capture_mm":0.1,"max_shift_mm":1});
    let mut tangent = gap.clone();
    tangent["name"] = json!("tangent");
    tangent["target"] = json!(0);
    tangent["order"] = json!(1);
    let mut bend = tangent.clone();
    bend["order"] = json!(2);
    bend["name"] = json!("bend");
    let op = json!([{"construct":{"name":"plates","surfaces":[plate("upper",5.),plate("lower",0.)],"constraints":[gap,shift,tangent,bend]}}]);
    let result = d.run("compose p.qw -", op, 0);
    let reports = result["deformations"]["1"]["shape_reports"]
        .as_array()
        .unwrap();
    assert_eq!(reports.len(), 9);
    assert!(reports.iter().all(|r| r["limits_met"] == true));
    let before = d.ok("inspect p.qw");
    for (name, z) in [("upper", 5.1), ("lower", 0.1)] {
        let b = &before["objects"][name]["bounds_mm"];
        if name == "upper" {
            assert!(b[1][2].as_f64().unwrap() > z)
        } else {
            assert!(b[0][2].as_f64().unwrap() < -1.5 && b[1][2].as_f64().unwrap() < z)
        }
    }
    let mut impossible = gap.clone();
    impossible["name"] = json!("contradiction");
    impossible["target"] = json!(4);
    d.run(
        "apply p.qw -",
        json!([{"revise":{"graph":"plates","constraints":[gap,impossible]}}]),
        1,
    );
    gap["path"] = json!([[20, 0, 5], [30, 0, 5]]);
    d.run(
        "apply p.qw -",
        json!([{"revise":{"graph":"plates","constraints":[gap]}}]),
        1,
    );
    assert_eq!(before, d.ok("inspect p.qw"));
}

#[test]
fn constructive_tapered_column_budget_and_curvature() {
    let d = Sandbox::new();
    let mut op = json!([{"construct":{"name":"housing","surfaces":[{"name":"column","color":[0,0.4,0.8],"sections":[[-7,0,0,3,3,3],[0,1,0,5,4,4],[8,1,0,2,1,1]],"edge_mm":2,"tolerance_mm":0.015,"guides":[{"points":[[1,0,2,1]]}]}]}}]);
    let result = d.run("compose p.qw -", op.clone(), 0);
    let t = &result["deformations"]["1"]["shape_reports"][0]["topology"];
    assert!(t["refinements"].as_u64().unwrap() > 0);
    assert!(t["max_axis_midpoint_error_mm"].as_f64().unwrap() <= 0.015);
    assert_eq!(
        d.run("verify p.qw --suite -", json!({"closed":true}), 0)["passed"],
        true
    );
    op[0]["construct"]["vertex_budget"] = json!(80);
    d.run("compose q.qw -", op, 1);
    assert!(!d.0.join("q.qw").exists());
}

#[test]
fn constructive_transverse_fit_against_fixed_stock() {
    let d = Sandbox::new();
    let mut stock = plate("stock", 0.);
    stock["guides"] = json!([{"points":[[0.45,0.45,0.15,0.24]]}]);
    let create = json!([{"construct":{"name":"first","surfaces":[stock]}}]);
    d.run("compose p.qw -", create, 0);
    let before = d.ok("inspect p.qw");
    assert!(
        before["objects"]["stock"]["bounds_mm"][1][2]
            .as_f64()
            .unwrap()
            > 0.2
    );
    let rule = json!({"name":"offset_slope","surface":"shroud","against":"stock","path":[[-2,-2,4],[-2,2,4]],"reference_path":[[-2,-2,0],[-2,2,0]],"across_mm":[1,0,0],"order":1,"direction":[0,0,1],"samples":3,"target":0.1,"tolerance":0.01,"support_mm":2,"capture_mm":0.25,"max_shift_mm":1});
    let edit = json!([{"construct":{"name":"shield","surfaces":[plate("shroud",4.)],"constraints":[rule]}}]);
    let saved = d.run("apply p.qw -", edit, 0);
    let results = saved["deformations"]["2"]["shape_reports"]
        .as_array()
        .unwrap();
    assert_eq!(results.len(), 4);
    for row in &results[1..] {
        assert!(row["before"].as_f64().unwrap().abs() < 0.001);
        assert!((row["after"].as_f64().unwrap() - 0.1).abs() < 0.01);
    }
    assert_eq!(
        before["objects"]["stock"],
        d.ok("inspect p.qw --no-cache")["objects"]["stock"]
    );
}

fn sleeve() -> Value {
    json!({"stitch":{"name":"bushing","color":[0.5,0.2,0.1],"weld_mm":0.01,"closed":true,
    "patches":[
      {"name":"left","rows":[[[0,0,0],[1,0,0],[1,1,0]],[[0,0,2],[1,0,2],[1,1,2]]],
       "start":[0.5,0.5,0],"end":[0.5,0.5,2]},
      {"name":"right","rows":[[[0.001,0,0],[0,1,0],[1,1,0]],[[0,0,2],[0,1,2],[1,1,2]]],
       "start":[0.5,0.5,0],"end":[0.5,0.5,2]}
    ]}})
}

#[test]
fn stitched_caps_remap_and_replay() {
    let d = Sandbox::new();
    let built = d.run("compose p.qw -", json!([sleeve()]), 0);
    let r = &built["deformations"]["1"]["shape_reports"][0];
    assert_eq!(r["welded_samples"], 6);
    assert_eq!(r["boundary_edges"], 0);
    assert_eq!(r["vertices"], 10);
    assert_eq!(r["triangles"], 16);
    assert_eq!(r["max_gap_mm"], 0.001);
    let cmd = format!(
        "apply p.qw - --if-revision {}",
        built["revision"].as_str().unwrap()
    );
    let edit = json!([{"remap":{"objects":["bushing"],"axis":[0,0,3],"origin_mm":[0,0,1],"stations_mm":[[0,0],[1,3]],"max_shift_mm":2}}]);
    let preview = d.run(&format!("{cmd} --dry-run"), edit.clone(), 0);
    let saved = d.run(&cmd, edit, 0);
    assert_eq!(saved["revision"], preview["candidate_revision"]);
    let result = d.ok("inspect p.qw --no-cache");
    assert_eq!(
        result["objects"]["bushing"]["bounds_mm"],
        json!([[0., 0., 0.], [1., 1., 4.]])
    );
    assert_eq!(d.ok("verify p.qw --no-cache")["passed"], true);
    d.ok("undo p.qw");
    assert_eq!(
        d.ok("inspect p.qw")["objects"]["bushing"]["bounds_mm"][1][2],
        2.
    );
    d.ok("redo p.qw");
    assert_eq!(result, d.ok("inspect p.qw --no-cache"));
}

#[test]
fn curved_panels_share_reversed_boundaries_and_unequal_stations() {
    let d = Sandbox::new();
    let recipe = json!([{"stitch":{
        "name":"awning","color":[0.2,0.4,0.6],"weld_mm":0.001,"edge_mm":1.2,"closed":false,"vertex_budget":200,
        "curves":{"a":[[0,0,0],[2,0,0]],"b":[[2,3,0],[0,3,0]],
            "c":[[2,0,0],[5,0,0]],"d":[[2,3,0],[5,3,0]],
            "left":[[0,0,0],[0,1,0.4],[0,3,0]],
            "ridge":[[2,3,0],[2,1.5,1],[2,0,0]],"right":[[5,3,0],[5,0,0]]},
        "patches":[{"name":"a","sides":["a","b","left","ridge"]},{"name":"b","sides":["d","c","ridge","right"]}]
    }}]);
    let result = d.run("compose p.qw -", recipe.clone(), 0);
    let r = &result["deformations"]["1"]["shape_reports"][0];
    let seam = r["welded_samples"].as_u64().unwrap();
    assert!(seam >= 5);
    assert_eq!(r["vertices"], 6 * seam);
    assert_eq!(r["boundary_edges"], 2 * (5 + seam - 1));
    assert_eq!(
        d.ok("inspect p.qw")["objects"]["awning"]["bounds_mm"][1][2],
        1.
    );
    for (path, value) in [
        ("/curves/a/0", json!([9, 0, 0])),
        ("/patches/0/sides/2", json!("absent")),
        ("/vertex_budget", json!(10)),
        ("/edge_mm", json!(0.0001)),
        ("/curves/b/1", json!([2, 3, 0])),
    ] {
        let mut bad = recipe.clone();
        *bad[0]["stitch"]
            .pointer_mut(path)
            .unwrap_or_else(|| panic!("{path}")) = value;
        d.run("compose bad.qw -", bad, 1);
        assert!(!d.0.join("bad.qw").exists());
    }
}

#[test]
fn bad_seams_and_invalid_station_maps_are_atomic() {
    let d = Sandbox::new();
    d.run("compose p.qw -", json!([sleeve()]), 0);
    let before = d.ok("inspect p.qw");
    for op in [
        json!({"objects":["bushing"],"axis":[0,0,0],"stations_mm":[[0,0],[1,1]],"max_shift_mm":5}),
        json!({"objects":["bushing"],"axis":[0,0,1],"stations_mm":[[0,2],[1,1]],"max_shift_mm":5}),
        json!({"objects":["bushing"],"axis":[0,0,1],"stations_mm":[[0,0],[1,2]],"max_shift_mm":0.2}),
        json!({"objects":["bushing","missing"],"axis":[0,0,1],"stations_mm":[[0,0],[1,2]],"max_shift_mm":5}),
    ] {
        d.run("apply p.qw -", json!([{"remap":op}]), 1);
        assert_eq!(before, d.ok("inspect p.qw"));
    }
    for (path, value) in [
        ("/weld_mm", json!(0.0001)),
        ("/weld_mm", json!(1.1)),
        ("/patches/1/name", json!("left")),
        ("/patches/0/rows/1", json!([[0, 0, 0]])),
        (
            "/patches/0/rows/0/1",
            json!({"point":[1,0,0],"weight":1.01}),
        ),
    ] {
        let mut bad = sleeve();
        *bad["stitch"].pointer_mut(path).unwrap() = value;
        d.run("compose bad.qw -", json!([bad]), 1);
        assert!(!d.0.join("bad.qw").exists());
    }
}

#[test]
fn weighted_surface_keeps_the_open_perimeter_fixed() {
    let d = Sandbox::new();
    let mut op = json!({"stitch":{"name":"canopy","color":[0.7,0.4,0.1],"closed":false,"iterations":1,"strength":1.0,"weld_mm":0.01,
        "patches":[{"name":"roof","rows":[
           [[0,0,0],[1,0,0],[2,0,0]],
           [[0,1,0],{"point":[1,1,1],"weight":0.5,"color":[0,1,0]},[2,1,0]],
           [[0,2,0],[1,2,0],[2,2,0]]]}]}});
    let result = d.run("compose shade.qw -", json!([op]), 0);
    assert_eq!(
        result["deformations"]["1"]["shape_reports"][0]["max_fairing_mm"],
        0.5
    );
    assert_eq!(
        d.ok("inspect shade.qw")["objects"]["canopy"]["bounds_mm"],
        json!([[0., 0., 0.], [2., 2., 0.5]])
    );
    op["stitch"]["patches"][0]["rows"][1][1]["weight"] = json!(0.);
    d.run("compose fixed.qw -", json!([op]), 0);
    assert_eq!(
        d.ok("inspect fixed.qw")["objects"]["canopy"]["bounds_mm"][1][2],
        1.
    );
}

#[test]
fn repeated_writes_preserve_resolved_patch_inputs() {
    let d = Sandbox::new();
    let mut op = sleeve();
    op["stitch"]["patches"][0]["rows"][0][0] =
        json!({"point":[0,0,0],"weight":3.520646965588181e-33});
    d.run("compose p.qw -", json!([op]), 0);
    let step = || {
        let buf = fs::read(d.0.join("p.qw/project.json")).unwrap();
        let doc: Value = serde_json::from_slice(&buf).unwrap();
        doc["history"][0].clone()
    };
    let initial = step();
    assert_eq!(
        initial["stitch"]["patches"][0]["rows"][0][0]["weight"],
        3.520646965588181e-33
    );
    d.run(
        "apply p.qw -",
        json!([{"mirror":{"object":"bushing","name":"mate"}}]),
        0,
    );
    assert_eq!(step(), initial);
    d.ok("undo p.qw");
    assert_eq!(step(), initial);
}
