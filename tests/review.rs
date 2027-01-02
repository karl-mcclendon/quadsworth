#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Stdio},
};

struct Workspace(PathBuf);
impl Workspace {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("qw-{tag}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn command(&self, line: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_quadsworth"));
        cmd.current_dir(&self.0)
            .env("QUADSWORTH_RUNTIME_DIR", self.0.join("run"))
            .env("QUADSWORTH_IDLE_SECONDS", "60")
            .args(line.split_whitespace());
        cmd
    }
    fn call(&self, line: &str, code: i32) -> Value {
        let output = self.command(line).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{line}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if code == 1 {
            Value::Null
        } else {
            serde_json::from_slice(&output.stdout).unwrap()
        }
    }
    fn ok(&self, line: &str) -> Value {
        self.call(line, 0)
    }
    fn write(&self, path: &str, data: &Value) {
        fs::write(self.0.join(path), data.to_string()).unwrap();
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = self.command("daemon stop").output();
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn unavailable_daemon_fails_before_rendering() {
    let dir = Workspace::new("runtime");
    dir.ok("new a.qw --segments 16");
    fs::write(dir.0.join("run"), b"occupied").unwrap();
    dir.call("render a.qw frame.png", 1);
    assert!(!dir.0.join("frame.png").exists());
}

#[test]
fn daemon_releases_inherited_descriptors() {
    use std::{
        io::Read,
        os::{
            fd::AsRawFd,
            unix::{net::UnixStream, process::CommandExt},
        },
    };
    let dir = Workspace::new("inherit");
    let (mut reader, writer) = UnixStream::pair().unwrap();
    reader
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    let fd = writer.as_raw_fd();
    let mut command = dir.command("daemon start");
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(fd, libc::F_DUPFD, 10) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    drop(writer);
    assert_eq!(reader.read(&mut [0]).unwrap(), 0);
    assert_eq!(dir.ok("daemon status")["running"], true);
}

#[test]
fn concurrent_launch_and_shutdown() {
    let dir = Workspace::new("startup");
    assert_eq!(dir.ok("daemon status")["running"], false);
    let clients: Vec<_> = (0..4)
        .map(|_| {
            dir.command("daemon start")
                .env("QUADSWORTH_IDLE_SECONDS", "5")
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let pids: Vec<_> = clients
        .into_iter()
        .map(|client| {
            let response = client.wait_with_output().unwrap();
            assert!(response.status.success());
            serde_json::from_slice::<Value>(&response.stdout).unwrap()["pid"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert!(pids.iter().all(|&pid| pid == pids[0]));
    assert_eq!(dir.ok("daemon stop")["stopped_pid"], pids[0]);
    assert_eq!(dir.ok("daemon status")["running"], false);
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn review_across_edits() {
    let dir = Workspace::new("review");
    dir.ok("new a.qw --segments 48");
    dir.ok("region a.qw front.json --object base --at 0,0,50 --radius 6");
    assert_eq!(dir.ok("daemon status")["running"], false);
    let mut suite = json!({"version":1,"shadow_size":256,"size":96,"regions":{"front":"front.json"},
        "checks":[{"name":"sample","region":"front","track":true,"view":"front","span_mm":18}],
        "rules":[{"metric":"coverage.surface_px","min":10},{"metric":"motion.compensated_rms","max_increase":0.005}]});
    dir.write("suite.json", &suite);
    let cmd = "review a.qw --suite suite.json";
    let base = dir.ok(cmd);
    assert_eq!(base["session"]["daemon"], true);
    assert_eq!(base["passed"], true);
    assert_eq!(base["renders"]["sample"]["shadow_size"], 256);
    assert_eq!(base["renders"]["sample"]["cache"]["scene_hit"], false);
    dir.write("baseline.json", &base);
    let compare = format!("{cmd} --baseline baseline.json --fail-on-regression");
    let warm = dir.ok(&format!("{compare} --out channels"));
    assert!(dir.0.join("channels/sample/beauty.png").is_file());
    assert_eq!(base["session"]["pid"], warm["session"]["pid"]);
    assert_eq!(warm["session"]["model_hit"], true);
    let stats = &warm["renders"]["sample"]["cache"];
    assert_eq!(stats["frame_hits"], 2);
    assert_eq!(stats["shadow_draws"], 0);
    assert_eq!(stats["batch_uploads"], 0);
    dir.call(&format!("{compare} --shadow-mode raw"), 1);
    suite["checks"][0]["span_mm"] = json!(20);
    dir.write("suite.json", &suite);
    dir.call(&compare, 1);
    suite["checks"][0]["span_mm"] = json!(18);
    suite["rules"][0]["min"] = json!(100000);
    dir.write("suite.json", &suite);
    assert_eq!(dir.call(&compare, 2)["passed"], false);
    dir.ok(r#"apply a.qw [{"mark":{"name":"tip","at":"front:512,512"}}]"#);
    dir.ok(r#"apply a.qw [{"solve":{"support":[22,22,22],"constraints":[{"at":"tip","z":53}]}}]"#);
    let edited = dir.ok(cmd);
    assert_eq!(edited["session"]["model_hit"], false);
    assert_eq!(edited["renders"]["sample"]["cache"]["frame_hits"], 0);
    assert_ne!(
        edited["checks"]["sample"]["region"]["center"],
        base["checks"]["sample"]["region"]["center"]
    );
    suite.as_object_mut().unwrap().remove("shadow_size");
    dir.write("suite.json", &suite);
    assert_eq!(dir.ok(cmd)["renders"]["sample"]["shadow_size"], 2048);
    let plain = "render a.qw plain.png --view front";
    let first = dir.ok(plain);
    assert_eq!(first["pbr"]["channel"], "beauty");
    assert_eq!(first["pbr"]["shadow_size"], 8192);
    assert_eq!(first["pbr"]["shadow_mode"], "corrected");
    assert_eq!(first["pbr"]["cache"]["frame_hits"], 0);
    assert_eq!(dir.ok(plain)["pbr"]["cache"]["frame_hits"], 1);
    dir.ok(&format!("{plain} --preview sheet.png"));
    assert!(dir.0.join("sheet.png").is_file());
    dir.call(&format!("{plain} --preview ./plain.png"), 1);
    let image = fs::read(dir.0.join("plain.png")).unwrap();
    dir.ok(&format!("--no-daemon {plain}"));
    assert_eq!(image, fs::read(dir.0.join("plain.png")).unwrap());
    assert_eq!(
        dir.ok(&format!("{plain} --span 75"))["pbr"]["cache"]["frame_hits"],
        0
    );
    dir.ok(r#"apply a.qw [{"density":64}]"#);
    dir.call(cmd, 1);
    dir.ok("daemon stop");
    let standalone = dir.ok("--no-daemon render a.qw b.png --size 96 --shadow-size 256");
    assert_eq!(standalone["session"]["daemon"], false);
    assert_eq!(dir.ok("daemon status")["running"], false);
}

#[test]
fn audit_and_export_a_pinned_finish() {
    let dir = Workspace::new("region-layout");
    let model = dir.ok("new object.qw --segments 48");
    dir.ok("region object.qw cap.json --object base --at 0,0,50 --radius 12");
    dir.write("grain.json",&json!({"tile_mm":[4,4],"size":32,"layers":[{"pattern":"grain","period_mm":0.5,"roughness":0.06}]}));
    let mut layers = json!([
        {"name":"cap","include":["base"],"roughness":0.43,"surface":"grain.json","region":{"pin":"cap.json"}},
        {"name":"surface","include":["base"],"roughness":0.64,"surface":"grain.json"}
    ]);
    dir.write("layout.json", &layers);
    let audit = "material-audit object.qw --layout layout.json --fail-on-issues";
    let first = dir.ok(audit);
    assert_eq!(first["materials"]["textured_triangles"], model["triangles"]);
    assert_eq!(first["materials"]["split_objects"], 1);
    let file = dir.ok("export object.qw object.glb --layout layout.json");
    assert_eq!(
        file["surfaces"]["cap"]["triangles"],
        first["materials"]["material_triangles"]["cap"]
    );
    assert_eq!(file["recipes"], 1);
    assert_eq!(file["meshes"], 2);
    dir.ok(r#"apply object.qw [{"mark":{"name":"front","at":"front:512,512"}}]"#);
    dir.ok(r#"apply object.qw [{"solve":{"support":[20,20,20],"constraints":[{"at":"front","z":53}]}}]"#);
    let after = dir.ok(audit);
    dir.ok("undo object.qw");
    assert_eq!(dir.ok(audit)["materials"], first["materials"]);
    dir.ok("redo object.qw");
    assert_eq!(
        dir.ok(&format!("{audit} --no-cache"))["materials"],
        after["materials"]
    );
    layers[1]["include"] = json!(["*"]);
    dir.write("layout.json", &layers);
    let failed = dir.call(audit, 2);
    assert!(failed["materials"]["catch_all_triangles"].as_u64().unwrap() > 0);
    assert_eq!(failed["materials"]["passed"], false);
    layers.as_array_mut().unwrap().pop();
    dir.write("layout.json", &layers);
    assert!(
        dir.call(audit, 2)["materials"]["unassigned_triangles"]
            .as_u64()
            .unwrap()
            > 0
    );
}

#[test]
fn isolated_relief_review_tracks_depth_and_visibility() {
    let dir = Workspace::new("relief-review");
    dir.write(
        "dial.json",
        &json!([{"sphere":{"name":"dial","segments":128,"radius":30,"center":[0,0,0]}}]),
    );
    dir.ok("compose dial.qw dial.json");
    dir.ok("render dial.qw dial.png --view front --size 128 --shadow-size 256");
    dir.ok("reference add ref.qref front dial.png --origin 64,64 --scale 0.5625");
    let mut suite = json!({"version":1,"only":["dial"],"size":96,"shadow_size":256,
        "isolate":{"target":"dial","center_mm":[0,0,29],"span_mm":36,"direction":[0,0,1]},
        "landmarks":{"face":{"book":"ref.qref","view":"front","objects":["dial"],"radius_px":1,
            "points":{"groove":[54,64],"rim":[74,64]},
            "relations":{"step":{"from":"groove","to":"rim","min_mm":2,"max_mm":5,"same_object":true}}}}});
    dir.write("suite.json", &suite);
    let cmd = "review dial.qw --suite suite.json --shadow-mode off --fail-on-regression";
    let before = dir.call(cmd, 2);
    assert_eq!(
        before["landmarks"]["face"]["relations"]["step"]["passed"],
        false
    );
    dir.write("before.json", &before);
    dir.write("sculpt.json",&json!([{"relief":{"object":"dial","direction":[0,0,1],
        "guides":[{"points":[[-5.625,0,29,5,-2]]},{"points":[[5.625,-6,29,4,2],[5.625,6,29,4,2]]}]}}]));
    dir.ok("apply dial.qw sculpt.json");
    let after = dir.ok(&format!("{cmd} --baseline before.json --out passes"));
    let detail = &after["landmarks"]["face"];
    assert_eq!(detail["passed"], true);
    assert!(
        detail["relations"]["step"]["error_change_mm"]
            .as_f64()
            .unwrap()
            < -1.
    );
    assert_eq!(detail["missing_points"], 0);
    assert_eq!(after["checks"].as_object().unwrap().len(), 3);
    let png = fs::read(dir.0.join("passes/isolated-clay.png")).unwrap();
    let decoder = png::Decoder::new(std::io::Cursor::new(png));
    assert_eq!(decoder.read_info().unwrap().info().size(), (288, 96));
    dir.write("region.json", &detail["points"]["rim"]["region"]);
    dir.write("tracking.json",&json!({"version":1,"size":96,"shadow_size":256,
        "regions":{"rim":"region.json"},"checks":[{"name":"sample","region":"rim","view":"front","track":true,"span_mm":5}]}));
    dir.ok("review dial.qw --suite tracking.json");
    suite["isolate"]["center_mm"] = json!([500, 500, 500]);
    dir.write("suite.json", &suite);
    let hidden = dir.call(cmd, 2);
    assert_eq!(
        hidden["checks"]["direct"]["appearance"]["coverage"]["target_px"],
        0
    );
    suite["isolate"]["center_mm"] = json!([0, 0, 29]);
    suite["landmarks"]["face"]["points"]["groove"] = json!([4, 4]);
    dir.write("suite.json", &suite);
    let missing = dir.call(cmd, 2);
    assert_eq!(missing["landmarks"]["face"]["missing_points"], 1);
    dir.call(&format!("{cmd} --baseline before.json"), 1);
    suite["isolate"]["direction"] = json!([0, 0, 0]);
    dir.write("suite.json", &suite);
    dir.call(cmd, 1);
}
