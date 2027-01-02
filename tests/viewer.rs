use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, client::IntoClientRequest};

struct Viewer(Child, PathBuf);
impl Drop for Viewer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = fs::remove_dir_all(&self.1);
    }
}
fn request(host: &str, path: &str) -> (u16, Vec<u8>) {
    let mut s = TcpStream::connect(host).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.0\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut reader = BufReader::new(s);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let status = line.split_whitespace().nth(1).unwrap().parse().unwrap();
    loop {
        line.clear();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
    }
    let mut body = vec![];
    reader.read_to_end(&mut body).unwrap();
    (status, body)
}

#[test]
fn live_inspection_preserves_the_last_valid_revision() {
    let dir = std::env::temp_dir().join(format!("quadsworth-view-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let command = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_quadsworth"));
        c.current_dir(&dir).arg("--no-daemon").args(args);
        c
    };
    let run = |args: &[&str]| {
        let r = command(args).output().unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        serde_json::from_slice::<Value>(&r.stdout).unwrap()
    };
    let base = run(&["new", "orb.qw", "--segments", "16"]);
    run(&["export", "orb.qw", "orb.glb"]);
    let mut viewer = Viewer(
        command(&["view", "orb.qw", "--no-open", "--compare", "orb.glb"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
        dir.clone(),
    );
    let mut line = String::new();
    BufReader::new(viewer.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let info: Value = serde_json::from_str(&line).unwrap();
    let url = info["url"].as_str().unwrap();
    let port = info["port"].to_string();
    let host = format!("127.0.0.1:{port}");
    let prefix = url.strip_prefix(&format!("http://{host}")).unwrap();
    assert_eq!(request(&host, "/manifest").0, 403);
    let get = |path: &str| {
        let (code, body) = request(&host, &format!("{prefix}{path}"));
        assert_eq!(code, 200);
        body
    };
    let page = String::from_utf8(get("")).unwrap();
    assert!(page.contains(r#"<option value="8192" selected>8K</option>"#));
    assert_eq!(get("studio.js"), include_bytes!("../src/viewer/studio.js"));
    assert!(get("three.js").starts_with(&[31, 139]));
    let wait = |predicate: &dyn Fn(&Value) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = run(&["view", "status", "--port", &port]);
            if predicate(&status) {
                break status;
            }
            assert!(Instant::now() < deadline, "{status}");
            thread::sleep(Duration::from_millis(100));
        }
    };
    let status = wait(&|s| s["available_revision"].is_string());
    let manifest: Value = serde_json::from_slice(&get("manifest")).unwrap();
    let chunk = &manifest["models"][0]["chunks"][0];
    let part = &chunk["ranges"][0];
    assert_eq!(part["count"], base["triangles"]);
    let glb = get(chunk["id"].as_str().unwrap());
    gltf::Gltf::from_slice(&glb).unwrap();
    assert_eq!(
        get(manifest["models"][1]["chunks"][0]["id"].as_str().unwrap()),
        fs::read(dir.join("orb.glb")).unwrap()
    );

    let mut req = format!("ws://{host}{prefix}ws")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("Origin", format!("http://{host}").parse().unwrap());
    let stream = TcpStream::connect(&host).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let (mut ws, _) = tungstenite::client(req, stream).unwrap();
    let region = json!({"object":part["name"],"topology":part["topology"],"anchor":{"triangle":0,"barycentric":[0.2,0.5,0.3]},"radius_mm":3});
    let state = json!({"state":{"selection":{"region":region},"ready":true,"revision":manifest["revision"]}});
    ws.send(Message::text(state.to_string())).unwrap();
    let packet: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(packet["revision"], manifest["revision"]);
    assert_eq!(run(&["view", "status", "--port", &port])["ready"], false);
    let mut confirmed = state;
    confirmed["state"]["rendered_revision"] = manifest["revision"].clone();
    ws.send(Message::text(confirmed.to_string())).unwrap();
    ws.read().unwrap();
    assert_eq!(run(&["view", "status", "--port", &port])["ready"], true);
    assert_eq!(run(&["view", "regions", "--port", &port]), json!([]));
    assert_eq!(
        run(&["view", "region", "surface.json", "--port", &port]),
        region
    );
    assert!(
        !command(&["view", "pin", "--port", &port])
            .output()
            .unwrap()
            .status
            .success()
    );
    let marks = json!([{"name":part["name"],"region":region,"camera":{"span_mm":30}}]);
    ws.send(Message::text(
        json!({"state":confirmed["state"],"save":{"regions":marks,"views":[]}}).to_string(),
    ))
    .unwrap();
    ws.read().unwrap();
    assert_eq!(
        run(&["view", "regions", "marks.json", "--port", &port]),
        marks
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(dir.join("marks.json")).unwrap()).unwrap(),
        marks
    );
    assert!(
        !command(&["view", "regions", "marks.json", "--port", &port])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(dir.join("orb.qw/bookmarks.json").is_file());
    let path = dir.join("orb.qw/project.json");
    let original = fs::read(&path).unwrap();
    fs::write(&path, b"{").unwrap();
    let error = wait(&|s| s["load_error"].is_string());
    assert_eq!(error["available_revision"], status["available_revision"]);
    assert_eq!(error["ready"], false);
    assert_eq!(get(chunk["id"].as_str().unwrap()), glb);
    fs::write(&path, &original).unwrap();
    run(&[
        "apply",
        "orb.qw",
        r#"[{"sphere":{"name":"orbiter","center":[10,0,0],"radius":2,"segments":128}}]"#,
    ]);
    let changed = wait(&|s| {
        s["load_error"].is_null() && s["available_revision"] != status["available_revision"]
    });
    assert_eq!(changed["ready"], false);
    assert_eq!(run(&["view", "stop", "--port", &port])["stopped"], true);
    assert!(viewer.0.wait().unwrap().success());
}

#[test]
fn visible_groom_can_depend_on_a_hidden_surface() {
    let dir = std::env::temp_dir().join(format!("quadsworth-view-groom-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let command = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_quadsworth"));
        c.current_dir(&dir).arg("--no-daemon").args(args);
        c
    };
    let edits = json!([
        {"sphere":{"name":"support","center":[0,0,0],"radius":5,"segments":16}},
        {"groom":{"name":"tuft","detail":"game","regions":[{"name":"border","surface":"support","color":[0.4,0.2,0.8],"guides":[{"name":"one","outward":[0,0,1],"path":[[0,6,0,1,0.1],[0,12,0,1,0.1],[0,18,0,0.3,0.1]]}]}]}}
    ]);
    fs::write(dir.join("edits.json"), edits.to_string()).unwrap();
    assert!(
        command(&["compose", "test.qw", "edits.json"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let mut viewer = Viewer(
        command(&["view", "test.qw", "--no-open", "--only", "tuft_*"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
        dir.clone(),
    );
    let mut line = String::new();
    BufReader::new(viewer.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let info: Value = serde_json::from_str(&line).unwrap();
    let host = format!("127.0.0.1:{}", info["port"]);
    let prefix = info["url"]
        .as_str()
        .unwrap()
        .strip_prefix(&format!("http://{host}"))
        .unwrap();
    let get = |path: &str| -> Value {
        let (code, data) = request(&host, &format!("{prefix}{path}"));
        assert_eq!(code, 200);
        serde_json::from_slice(&data).unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(8);
    let model = loop {
        let manifest = get("manifest");
        if manifest["models"].is_array() {
            break manifest["models"][0].clone();
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(model["chunks"].as_array().unwrap().len(), 1);
    let ranges = model["chunks"][0]["ranges"].as_array().unwrap();
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0]["name"], "tuft_border_one");
}
