mod model;
mod wire;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::Message;

#[derive(clap::Args, Clone)]
pub struct Options {
    #[arg(
        help = "Project.qw, model.glb, status, selection, capture, camera, region, regions, set or stop"
    )]
    target: PathBuf,
    #[arg(help = "New output file for capture/camera/region/regions, or JSON controls for set")]
    argument: Option<String>,
    #[arg(long)]
    layout: Option<PathBuf>,
    #[arg(long)]
    compare: Option<PathBuf>,
    #[arg(
        long,
        conflicts_with = "compare",
        help = "Open an editable variant in this project"
    )]
    variant: Option<String>,
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    #[arg(long, help = "Bind or select a viewer by its loopback port")]
    port: Option<u16>,
    #[arg(long)]
    no_open: bool,
}
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Bookmarks {
    regions: Vec<Value>,
    views: Vec<Value>,
}

struct Job {
    deadline: Instant,
    command: Value,
    reply: mpsc::Sender<Message>,
}
struct Live {
    scene: RwLock<model::Snapshot>,
    variant: Mutex<String>,
    state: Mutex<Value>,
    browsers: AtomicUsize,
    store: Mutex<Bookmarks>,
    path: Option<PathBuf>,
    commands: Mutex<mpsc::Receiver<Job>>,
    submit: mpsc::Sender<Job>,
    stop: AtomicBool,
    host: String,
    key: String,
}
fn directory() -> Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        let uid = unsafe { libc::geteuid() };
        let dir = std::env::temp_dir().join(format!("quadsworth-views-{uid}"));
        if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&dir)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
        let info = dir.symlink_metadata()?;
        ensure!(
            info.is_dir() && info.uid() == uid && info.mode() & 0o077 == 0,
            "viewer session directory must be private"
        );
        Ok(dir)
    }
    #[cfg(not(unix))]
    {
        let dir = std::env::temp_dir().join("quadsworth-views");
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }
}
fn session(port: Option<u16>) -> Result<(u16, String)> {
    let mut list = Vec::new();
    for entry in fs::read_dir(directory()?)? {
        let path = entry?.path();
        let Some(p) = path
            .file_name()
            .and_then(|s| s.to_str()?.parse::<u16>().ok())
        else {
            continue;
        };
        if port.is_some_and(|n| n != p) || path.is_symlink() {
            continue;
        }
        let Ok(mut f) = File::open(path) else {
            continue;
        };
        if !matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
            continue;
        }
        let mut key = String::new();
        f.read_to_string(&mut key)?;
        list.push((p, key));
    }
    ensure!(!list.is_empty(), "no live viewer found");
    ensure!(
        list.len() == 1,
        "choose --port from {:?}",
        list.iter().map(|v| v.0).collect::<Vec<_>>()
    );
    Ok(list.pop().unwrap())
}
fn write_new(path: &str, bytes: &[u8]) -> Result<()> {
    let mut f =
        File::create_new(path).with_context(|| format!("choose a new output path: {path}"))?;
    f.write_all(bytes)?;
    Ok(())
}
impl Options {
    fn control(&self, action: &str) -> Result<()> {
        use std::net::TcpStream;
        let arg = || {
            self.argument
                .as_deref()
                .context("expected output path or controls")
        };
        let cmd = match action {
            "set" => json!({"action":action,"value":serde_json::from_str::<Value>(arg()?)?}),
            "capture" => {
                crate::extension(Path::new(arg()?), "png")?;
                json!({"action":action})
            }
            _ => json!({"action":action}),
        };
        let (port, key) = session(self.port)?;
        let stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(20)))?;
        let (mut ws, _) = tungstenite::client(format!("ws://127.0.0.1:{port}/{key}/cli"), stream)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        ws.send(Message::text(cmd.to_string()))?;
        let msg = ws.read()?;
        if action == "capture"
            && let Message::Binary(data) = &msg
        {
            ensure!(data.starts_with(b"\x89PNG\r\n\x1a\n"), "expected PNG");
            write_new(arg()?, data)?;
            println!("{}", json!({"capture":arg()?,"bytes":data.len()}));
            return Ok(());
        }
        let v: Value = serde_json::from_str(msg.to_text()?)?;
        if let Some(error) = v["error"].as_str() {
            bail!("{error}")
        }
        let result = match action {
            "selection" => v["selection"].clone(),
            "region" | "regions" | "camera" => {
                let data = if action == "regions" {
                    ensure!(v.is_array(), "invalid viewer region list");
                    v
                } else if action == "region" {
                    let region = &v["selection"]["region"];
                    ensure!(!region.is_null(), "select a project surface first");
                    region.clone()
                } else {
                    let camera = &v["camera"];
                    ensure!(!camera.is_null(), "viewer camera unavailable");
                    let mut recipe: Value =
                        serde_json::from_str(include_str!("../../examples/lighting/studio.json"))?;
                    recipe["views"] = json!({"inspection":{"center_mm":camera["center_mm"],"direction":camera["direction"],"span_mm":camera["span_mm"],"up":camera["up"]}});
                    recipe
                };
                if let Some(p) = &self.argument {
                    write_new(p, &serde_json::to_vec_pretty(&data)?)?
                }
                data
            }
            _ => v,
        };
        println!("{result}");
        Ok(())
    }
    pub fn run(&self, no_cache: bool) -> Result<()> {
        if let Some(
            target @ ("status" | "selection" | "capture" | "set" | "region" | "regions" | "camera"
            | "stop"),
        ) = self.target.to_str()
        {
            return self.control(target);
        }
        ensure!(self.argument.is_none(), "use --compare for another model");
        for p in std::iter::once(&self.target).chain(self.compare.iter()) {
            ensure!(
                match p.extension().and_then(|s| s.to_str()) {
                    Some("qw") => crate::project::manifest(p).is_file(),
                    Some("glb") => p.is_file(),
                    _ => false,
                },
                "expected .qw project directory or .glb file: {}",
                p.display()
            );
        }
        if let Some(path) = &self.layout {
            ensure!(
                path.is_file() && self.target.extension().is_some_and(|s| s == "qw"),
                "layout needs a .qw project and a layout file"
            );
        }
        let path = if no_cache {
            None
        } else if self.target.extension().is_some_and(|s| s == "qw") {
            Some(self.target.join("bookmarks.json"))
        } else {
            let target = self.target.canonicalize()?;
            let id = blake3::hash(target.as_os_str().as_encoded_bytes());
            Some(directory()?.join(format!("{id}.json")))
        };
        let store = match &path {
            Some(p) if p.try_exists()? => serde_json::from_slice(&fs::read(p)?)
                .with_context(|| format!("invalid viewer bookmarks {}", p.display()))?,
            _ => Bookmarks::default(),
        };
        if let Some(name) = &self.variant {
            ensure!(
                model::variants(self)?.contains(name),
                "unknown project variant {name}"
            );
        }
        let server = tiny_http::Server::http(("127.0.0.1", self.port.unwrap_or(0)))
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let addr = server.server_addr().to_ip().unwrap();
        let port = addr.port();
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("{e}"))?;
        let key = blake3::hash(&random).to_hex()[..32].to_owned();
        let registry = directory()?.join(port.to_string());
        ensure!(!registry.is_symlink(), "invalid viewer registration");
        let mut lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&registry)?;
        lock.try_lock()?;
        lock.set_len(0)?;
        lock.write_all(key.as_bytes())?;
        let url = format!("http://{addr}/{key}/");
        let (submit, commands) = mpsc::channel();
        let live = Arc::new(Live {
            scene: Default::default(),
            variant: Mutex::new(self.variant.clone().unwrap_or_default()),
            state: Default::default(),
            browsers: AtomicUsize::new(0),
            path,
            store: Mutex::new(store),
            commands: Mutex::new(commands),
            submit,
            stop: AtomicBool::new(false),
            host: addr.to_string(),
            key,
        });
        let worker = live.clone();
        let opts = self.clone();
        thread::spawn(move || model::watch(opts, no_cache, worker));
        println!(
            "{}",
            json!({"url":url,"port":port,"pid":std::process::id()})
        );
        if !self.no_open {
            #[cfg(target_os = "macos")]
            let mut opener = Command::new("open");
            #[cfg(windows)]
            let mut opener = {
                let mut c = Command::new("rundll32");
                c.arg("url.dll,FileProtocolHandler");
                c
            };
            #[cfg(not(any(target_os = "macos", windows)))]
            let mut opener = Command::new("xdg-open");
            if let Err(e) = opener.arg(&url).spawn() {
                eprintln!("Cannot open browser ({e}). Open {url}")
            }
        }
        while !live.stop.load(Ordering::Relaxed) {
            if let Some(req) = server.recv_timeout(Duration::from_millis(200))? {
                let live = live.clone();
                thread::spawn(move || {
                    let _ = wire::handle(req, &live);
                });
            }
        }
        drop(lock);
        let _ = fs::remove_file(registry);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bookmarks_keep_regions_and_cameras() {
        let marks = json!([{"name":"panel","region":{"radius_mm":3},"camera":{"span_mm":40}}]);
        let saved: Bookmarks =
            serde_json::from_value(json!({"regions":marks,"views":[{"name":"side"}]})).unwrap();
        assert_eq!(
            json!(saved),
            json!({"regions":marks,"views":[{"name":"side"}]})
        );
    }
}
