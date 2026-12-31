use super::*;

fn solve(guides: Value, simulation: Value) -> Result<Value> {
    let spec: Groom = serde_json::from_value(json!({
        "name":"trim","detail":"game","simulation":simulation,
        "regions":[{"name":"bundle","color":[0.2,0.4,0.6],"guides":guides}]
    }))?;
    spec.preview(&Objects::new(), true)
}

fn beam(n: usize) -> Value {
    let path: Vec<_> = (0..=n)
        .map(|i| [100. * i as f64 / n as f64, 0., 0., 1., 1.])
        .collect();
    json!({"name":"beam","path":path,"outward":[0,0,1]})
}

#[test]
fn cantilever_matches_small_deflection_and_preserves_length() -> Result<()> {
    for n in [8, 16, 32] {
        let r = solve(json!([beam(n)]), json!({"stiffness":0.2}))?;
        let g = &r["guides"][0];
        let expected = 100_f64.powi(4) / (8. * 200_f64.powi(3));
        let drop = -g["tip_delta_mm"][1].as_f64().unwrap();
        assert!((drop - expected).abs() < 0.02 * expected, "{n}: {drop}");
        assert_eq!(g["settling"]["converged"], true);
        assert!(g["max_length_error_mm"].as_f64().unwrap() < 1e-6);
    }
    Ok(())
}

#[test]
fn unloaded_curve_retains_its_rest_shape() -> Result<()> {
    let g = json!({"name":"arch","outward":[0,0,1],"path":[[10,0,0,1,1],[20,14,0,1,1],[32,17,0,1,1],[40,5,0,1,1]]});
    let r = solve(json!([g]), json!({"acceleration":[0,0,0]}))?;
    assert!(r["max_move_mm"].as_f64().unwrap() < 1e-8);
    Ok(())
}

#[test]
fn fixture_holds_while_free_end_bends() -> Result<()> {
    let mut g = beam(8);
    g["pins"] = json!([1, 4]);
    g["stiffness"] = json!(0.05);
    let sim = json!({"stiffness":0.8});
    let r = solve(json!([g]), sim.clone())?;
    let p = &r["guides"][0]["positions"];
    assert_eq!(p[4], json!([50.0, 0.0, 0.0]));
    assert!(p[8][1].as_f64().unwrap() < -1.);
    assert!(r["max_length_error_mm"].as_f64().unwrap() < 1e-6);
    for pins in [json!([0]), json!([1, 1]), json!([9])] {
        g["pins"] = pins;
        assert!(solve(json!([g]), sim.clone()).is_err());
    }
    Ok(())
}

#[test]
fn curved_fixture_preserves_both_anchors() -> Result<()> {
    let g = json!({"name":"arch","outward":[0,0,1],"pins":[2],"path":[[0,0,0,1,1],[10,10,0,1,1],[20,0,0,1,1],[35,-4,0,1,1]]});
    let r = solve(json!([g]), json!({"stiffness":0.015}))?;
    let p = &r["guides"][0]["positions"];
    assert_eq!(p[0], json!([0., 0., 0.]));
    assert_eq!(p[2], json!([20., 0., 0.]));
    assert!(p[3][1].as_f64().unwrap() < -4.);
    assert!(r["max_length_error_mm"].as_f64().unwrap() < 1e-5);
    Ok(())
}

#[test]
fn tapered_parallel_strips_separate_even_at_equal_root_spacing() -> Result<()> {
    let guides: Vec<_> = [0, 1]
        .iter()
        .map(|&y| {
            json!({"name":format!("strip{y}"),"outward":[0,0,1],
        "path":[[0,y,0,2,1],[30,y,0,2,2]]})
        })
        .collect();
    let r = solve(json!(guides), json!({"acceleration":[0,0,0]}))?;
    let a = &r["guides"][0];
    let b = &r["guides"][1];
    assert!(
        b["positions"][1][1].as_f64().unwrap() - a["positions"][1][1].as_f64().unwrap() > 3.999
    );
    assert!(r["max_length_error_mm"].as_f64().unwrap() < 1e-5);
    assert!(a["settling"]["max_overlap_mm"].as_f64().unwrap() < 1e-5);
    Ok(())
}

#[test]
fn crossing_spans_make_contact_between_controls() -> Result<()> {
    let g = json!([
        {"name":"east","outward":[0,0,1],"path":[[-30,0,0,1,2],[30,0,0,1,2]]},
        {"name":"north","outward":[0,0,1],"path":[[0,-30,0.5,1,2],[0,30,0.5,1,2]]}
    ]);
    let r = solve(g, json!({"acceleration":[0,0,0]}))?;
    assert!(r["guides"][0]["tip_delta_mm"][2].as_f64().unwrap() < -1.);
    assert!(r["guides"][1]["tip_delta_mm"][2].as_f64().unwrap() > 1.);
    assert!(
        r["guides"][0]["settling"]["max_overlap_mm"]
            .as_f64()
            .unwrap()
            < 1e-5
    );
    Ok(())
}

#[test]
fn pinned_intersection_is_not_reported_as_settled() -> Result<()> {
    let guides = json!([
        {"name":"fixed","outward":[0,0,1],"pins":[1],"path":[[-20,0,0,1,2],[20,0,0,1,2]]},
        {"name":"other","outward":[0,0,1],"pins":[1],"path":[[0,-20,0,1,2],[0,20,0,1,2]]}
    ]);
    let r = solve(guides, json!({}))?;
    let stats = &r["guides"][0]["settling"];
    assert_eq!(stats["converged"], false);
    assert!(stats["max_overlap_mm"].as_f64().unwrap() > 1.);
    Ok(())
}

#[test]
fn midpoint_detects_a_support_between_free_controls() -> Result<()> {
    let panel = Mesh {
        p: vec![
            Vec3::new(-4., -4., 0.),
            Vec3::new(4., -4., 0.),
            Vec3::new(4., 4., 0.),
            Vec3::new(-4., 4., 0.),
        ],
        f: vec![[0, 1, 2], [2, 3, 0]],
        ..Mesh::default()
    };
    let objects = Objects::from([("shelf".into(), panel)]);
    let spec: Groom = serde_json::from_value(json!({
        "name":"trim","detail":"game",
        "simulation":{"stiffness":0.05,"acceleration":[0,0,-9810],"obstacles":[{"objects":["shelf"],"proxy_smoothing":null}]},
        "regions":[{"name":"bundle","color":[0.2,0.4,0.6],"guides":[
            {"name":"reed","outward":[0,1,0],"path":[[-30,0,1,1,1],[-10,0,1,1,1],[10,0,1,1,1]]}
        ]}]
    }))?;
    let r = spec.preview(&objects, true)?;
    let g = &r["guides"][0];
    let z = |i: usize| g["positions"][i][2].as_f64().unwrap();
    assert!((z(1) + z(2)) * 0.5 >= 0.9999);
    assert!(g["settling"]["midpoint_penetration_mm"].as_f64().unwrap() < 1e-5);
    assert_eq!(g["contact"]["contacts"], 0);
    Ok(())
}
