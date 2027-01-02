use super::*;
use std::io::Cursor;
use tiny_http::{Header, Request, Response};
use tungstenite::{WebSocket, protocol::Role};

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name, value).unwrap()
}
fn get<'a>(req: &'a Request, name: &'static str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
}
fn send(req: Request, kind: &str, bytes: Arc<[u8]>, gzip: bool, host: &str) -> Result<()> {
    let mut headers = vec![
        header("Content-Type", kind),
        header("Cache-Control", "no-store"),
        header("X-Content-Type-Options", "nosniff"),
        header("Cross-Origin-Resource-Policy", "same-origin"),
        header("Referrer-Policy", "no-referrer"),
        header(
            "Content-Security-Policy",
            &format!(
                "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self' blob: ws://{host}; frame-ancestors 'none'; base-uri 'none'"
            ),
        ),
    ];
    if gzip {
        headers.push(header("Content-Encoding", "gzip"))
    }
    let size = bytes.len();
    req.respond(Response::new(
        200.into(),
        headers,
        Cursor::new(bytes),
        Some(size),
        None,
    ))?;
    Ok(())
}
fn control(live: &Live, cmd: Value) -> Result<Message> {
    let action = cmd["action"].as_str().context("missing command")?;
    if action == "stop" {
        return Ok(Message::text(r#"{"stopped":true}"#));
    }
    if action == "regions" {
        let store = live.store.lock().unwrap();
        return Ok(Message::text(serde_json::to_string(&store.regions)?));
    }
    let connected = live.browsers.load(Ordering::Acquire) > 0;
    if matches!(action, "capture" | "set") {
        ensure!(connected, "open the viewer in a browser first");
        let (reply, rx) = mpsc::channel();
        live.submit
            .send(Job {
                deadline: Instant::now() + Duration::from_secs(15),
                command: cmd,
                reply,
            })
            .map_err(|_| anyhow::anyhow!("viewer unavailable"))?;
        return rx
            .recv_timeout(Duration::from_secs(15))
            .context("no response from the open browser");
    }
    let mut state = live.state.lock().unwrap().clone();
    if !connected || !state.is_object() {
        state = json!({})
    }
    let scene = live.scene.read().unwrap();
    state["ready"] = json!(
        connected
            && !scene.building
            && scene.error.is_none()
            && state["ready"] == true
            && state["viewer_error"].is_null()
            && state["revision"].is_string()
            && state["revision"] == scene.manifest["revision"]
            && state["rendered_revision"] == state["revision"]
    );
    state["connected"] = json!(connected);
    state["building"] = json!(scene.building);
    state["load_error"] = json!(scene.error);
    state["available_revision"] = scene.manifest["revision"].clone();
    state["url"] = json!(format!("http://{}/{}/", live.host, live.key));
    Ok(Message::text(state.to_string()))
}
fn receive<S: Read + Write>(ws: &mut WebSocket<S>) -> Result<Message> {
    loop {
        match ws.read()? {
            m @ (Message::Text(_) | Message::Binary(_)) => return Ok(m),
            Message::Close(_) => bail!("closed"),
            _ => ws.flush()?,
        }
    }
}
fn socket(req: Request, live: &Live, cli: bool) -> Result<()> {
    let key = get(&req, "Sec-WebSocket-Key").context("missing websocket key")?;
    let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
    let response = Response::empty(101).with_header(header("Sec-WebSocket-Accept", &accept));
    let stream = req.upgrade("websocket", response);
    let mut ws = WebSocket::from_raw_socket(stream, Role::Server, None);
    if cli {
        let cmd: Value = serde_json::from_str(receive(&mut ws)?.to_text()?)?;
        let stop = cmd["action"] == "stop";
        let reply = control(live, cmd)
            .unwrap_or_else(|e| Message::text(json!({"error":format!("{e:#}")}).to_string()));
        ws.send(reply)?;
        if stop {
            live.stop.store(true, Ordering::Relaxed);
        }
        return Ok(());
    }
    live.browsers.fetch_add(1, Ordering::AcqRel);
    let result = browser(&mut ws, live);
    if live.browsers.fetch_sub(1, Ordering::AcqRel) == 1 {
        *live.state.lock().unwrap() = Value::Null;
    }
    result
}
fn browser<S: Read + Write>(ws: &mut WebSocket<S>, live: &Live) -> Result<()> {
    let mut first = true;
    loop {
        let m = receive(ws)?;
        ensure!(m.len() < 4_000_000, "state too large");
        let mut body: Value = serde_json::from_str(m.to_text()?)?;
        if let Some(name) = body["variant"].as_str() {
            let scene = live.scene.read().unwrap();
            if name.is_empty()
                || scene.manifest["variants"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|n| n == name))
            {
                *live.variant.lock().unwrap() = name.to_owned();
            }
        }
        if body["state"].is_object() {
            *live.state.lock().unwrap() = body["state"].take();
        }
        let mut reply = {
            let scene = live.scene.read().unwrap();
            json!({"revision":scene.manifest["revision"],"building":scene.building,"error":scene.error})
        };
        if first {
            reply["saved"] = serde_json::to_value(&*live.store.lock().unwrap())?;
            first = false;
        } else if body["save"].is_object() {
            let mut store = live.store.lock().unwrap();
            *store = serde_json::from_value(body["save"].take())?;
            if let Some(path) = &live.path
                && let Err(e) = crate::save(&*store, path)
            {
                reply["error"] = json!(e.to_string());
            }
        }
        let job = live
            .commands
            .lock()
            .unwrap()
            .try_iter()
            .find(|j| j.deadline > Instant::now());
        if let Some(j) = &job {
            reply["command"] = j.command.clone();
        }
        ws.send(Message::text(reply.to_string()))?;
        if let Some(j) = job {
            let _ = j.reply.send(receive(ws)?);
        }
    }
}
pub(super) fn handle(req: Request, live: &Live) -> Result<()> {
    let origin = format!("http://{}", live.host);
    let prefix = format!("/{}/", live.key);
    if req.method() != &tiny_http::Method::Get
        || get(&req, "Host") != Some(&live.host)
        || !req.url().starts_with(&prefix)
        || get(&req, "Origin").is_some_and(|v| v != origin)
    {
        return Ok(req.respond(Response::empty(403))?);
    }
    let path = req.url()[prefix.len()..]
        .split('?')
        .next()
        .unwrap_or("")
        .to_owned();
    let (kind, data): (&str, &[u8]) = match path.as_str() {
        "ws" | "cli"
            if get(&req, "Upgrade").is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
                && (path == "ws") == get(&req, "Origin").is_some() =>
        {
            return socket(req, live, path == "cli");
        }
        "" => ("text/html; charset=utf-8", include_bytes!("index.html")),
        "viewer.css" => ("text/css", include_bytes!("viewer.css")),
        "rig.js" => ("text/javascript", include_bytes!("rig.js")),
        "viewer.js" => ("text/javascript", include_bytes!("viewer.js")),
        "studio.js" => ("text/javascript", include_bytes!("studio.js")),
        "three.js" => ("text/javascript", include_bytes!("three.js.gz")),
        "license" => ("text/plain; charset=utf-8", include_bytes!("THREE-LICENSE")),
        "manifest" => {
            let data = serde_json::to_vec(&live.scene.read().unwrap().manifest)?;
            return send(req, "application/json", data.into(), false, &live.host);
        }
        id => {
            let blob = live.scene.read().unwrap().blobs.get(id).cloned();
            if let Some(bytes) = blob {
                return send(req, "model/gltf-binary", bytes, false, &live.host);
            }
            return Ok(req.respond(Response::empty(404))?);
        }
    };
    send(req, kind, data.into(), path == "three.js", &live.host)
}
