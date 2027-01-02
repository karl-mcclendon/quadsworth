use serde_json::{Value, json};
use std::{fs, process::Command};
#[test]
fn refreshes_assemblies_and_enforces_contacts_after_cache_restore() {
    let dir = std::env::temp_dir().join(format!("quadsworth-route-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let write = |file: &str, data: Value| fs::write(dir.join(file), data.to_string()).unwrap();
    let run = |args: &str, code: i32| {
        let result = Command::new(env!("CARGO_BIN_EXE_quadsworth"))
            .current_dir(&dir)
            .args(args.split_whitespace())
            .output()
            .unwrap();
        assert_eq!(
            result.status.code(),
            Some(code),
            "{args}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        if code == 1 {
            Value::String(String::from_utf8(result.stderr).unwrap())
        } else {
            serde_json::from_slice(&result.stdout).unwrap()
        }
    };
    let route = json!({"route":{"name":"rail","radius_mm":0.5,"offset_mm":1,"anchors":[{"point_mm":[-3,0,0],"outward":[0,0,1]},{"point_mm":[3,0,0],"outward":[0,0,1]}],"steps":8,"supports":["core"],"color":[1,1,1]}});
    let pin = json!({"assembly":{"name":"row","route":"rail","count":3,"prototype":[{"sphere":{"name":"pin","center":[0,0,0],"radius":0.3,"segments":8}}]}});
    let core = json!({"sphere":{"name":"core","center":[0,0,0],"radius":10,"segments":32}});
    let stop = json!({"sphere":{"name":"stop","center":[0,0,20],"radius":1,"segments":16}});
    let contacts = json!({"checks":[{"name":"limit","objects":["row_pin_*"],"against":["stop"],"mode":"separate","min_mm":3}]});
    write(
        "parts.json",
        json!([core,stop,pin,route,{"relations":contacts}]),
    );
    run("compose shape.qw parts.json --grouped", 0);
    let inspect = "inspect shape.qw";
    let a = run(inspect, 0);
    assert_eq!(a["dependencies"][0]["route"], "rail");
    assert_eq!(a["dependencies"][1]["outputs"].as_array().unwrap().len(), 3);
    write(
        "move.json",
        json!([{"transform":{"objects":["core"],"scale":[1,1,1],"translate":[0,0,2.5]}}]),
    );
    run("apply shape.qw move.json", 0);
    let b = run(inspect, 0);
    for name in ["core", "rail", "row_pin_0001"] {
        let z = |r: &Value| r["objects"][name]["bounds_mm"][1][2].as_f64().unwrap();
        assert!((z(&b) - z(&a) - 2.5).abs() < 0.001, "{name}");
    }
    assert_eq!(run("--no-cache inspect shape.qw", 0), b);
    let original = fs::read(dir.join("shape.qw/project.json")).unwrap();
    assert!(
        run("apply shape.qw move.json", 1)
            .as_str()
            .unwrap()
            .contains("contact constraint")
    );
    assert_eq!(
        fs::read(dir.join("shape.qw/project.json")).unwrap(),
        original
    );
    run("undo shape.qw", 0);
    assert_eq!(run(inspect, 0)["objects"], a["objects"]);
    run("redo shape.qw", 0);
    assert_eq!(run(inspect, 0), b);
    write(
        "bad.json",
        json!({"checks":[{"name":"bad","mode":"touch","objects":["row_pin_*"],"against":["stop"]}]}),
    );
    assert_eq!(
        run("contacts shape.qw --suite bad.json --fail-on-violation", 2)["passed"],
        false
    );
    let mut cycle = route;
    cycle["route"]["supports"] = json!(["rail"]);
    write("loop.json", json!([core, cycle]));
    assert!(
        run("compose loop.qw loop.json", 1)
            .as_str()
            .unwrap()
            .contains("cyclic")
    );
    assert!(!dir.join("loop.qw").exists());
    fs::remove_dir_all(dir).unwrap();
}
