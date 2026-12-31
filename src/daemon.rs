use crate::{Cli, session::Session};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

#[derive(clap::ValueEnum, Clone, Copy)]
pub enum Action {
    Start,
    Status,
    Stop,
    #[value(hide = true)]
    Serve,
}
pub fn run(cli: &Cli) -> Result<Value> {
    if let crate::Command::Daemon { action } = cli.command {
        #[cfg(unix)]
        {
            return unix::control(action);
        }
        #[cfg(not(unix))]
        {
            let _ = action;
            return Ok(json!({"running":false,"available":false}));
        }
    }
    #[cfg(unix)]
    if !cli.no_daemon && !cli.no_cache {
        match unix::dispatch() {
            Ok(response) => return response,
            Err(error) => eprintln!("renderer unavailable, using standalone mode: {error:#}"),
        }
    }
    Session::default().execute(cli, false)
}
#[cfg(unix)]
mod unix {
    use super::*;
    use anyhow::Context;
    use clap::Parser;
    use serde::{Deserialize, Serialize};
    use std::{
        env,
        fs::{self, File},
        io::{BufRead, BufReader, Read, Write},
        os::unix::{
            fs::{DirBuilderExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
        path::{Path, PathBuf},
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    const MAX: u64 = 32 * 1024 * 1024;
    const BUILD: &str = env!("QUADSWORTH_BUILD");
    #[derive(Serialize, Deserialize)]
    enum Request {
        Status,
        Stop,
        Job { args: Vec<String>, cwd: PathBuf },
    }
    #[derive(Serialize, Deserialize)]
    struct Reply {
        result: Option<Value>,
        error: Option<String>,
    }
    fn home() -> Result<PathBuf> {
        let uid = unsafe { libc::geteuid() };
        let exe = env::current_exe()?;
        let id = blake3::hash(exe.as_os_str().as_encoded_bytes()).to_hex();
        let path = if let Some(p) = env::var_os("QUADSWORTH_RUNTIME_DIR") {
            std::path::absolute(p)?
        } else {
            PathBuf::from(format!("/tmp/quadsworth-{uid}-{}", &id[..12]))
        };
        if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&path)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
        let m = path.symlink_metadata()?;
        ensure!(
            m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0,
            "renderer runtime directory must be private and owned by this user"
        );
        Ok(path)
    }
    fn send(stream: &mut UnixStream, value: &impl Serialize) -> Result<()> {
        let mut bytes = serde_json::to_vec(value)?;
        ensure!((bytes.len() as u64) < MAX, "renderer message too large");
        bytes.push(b'\n');
        stream.write_all(&bytes)?;
        Ok(())
    }
    fn read<T: serde::de::DeserializeOwned>(s: &UnixStream) -> Result<T> {
        let mut line = Vec::new();
        BufReader::new(s.take(MAX)).read_until(b'\n', &mut line)?;
        ensure!(line.last() == Some(&b'\n'), "incomplete renderer response");
        Ok(serde_json::from_slice(&line)?)
    }
    fn request(mut s: UnixStream, cmd: &Request) -> Result<Result<Value>> {
        send(&mut s, cmd)?;
        let reply: Reply = read(&s)?;
        if let Some(error) = reply.error {
            return Ok(Err(anyhow::anyhow!("{error}")));
        }
        Ok(Ok(reply.result.context("missing renderer result")?))
    }
    fn lock(dir: &Path, name: &str) -> Result<File> {
        let f = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(name))?;
        f.lock()?;
        Ok(f)
    }
    fn connect(path: &Path) -> Result<Option<(UnixStream, String)>> {
        let stream = match UnixStream::connect(path) {
            Ok(s) => s,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_read_timeout(Some(Duration::from_secs(600)))?;
        let version = read::<String>(&stream)?;
        Ok(Some((stream, version)))
    }
    fn isolate_descriptors() -> Result<()> {
        let entries = fs::read_dir("/dev/fd").or_else(|_| fs::read_dir("/proc/self/fd"))?;
        for entry in entries {
            let Some(fd) = entry?
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<libc::c_int>().ok())
            else {
                continue;
            };
            if fd <= libc::STDERR_FILENO {
                continue;
            }
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            if flags >= 0
                && flags & libc::FD_CLOEXEC == 0
                && unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        Ok(())
    }
    fn acquire(start: bool) -> Result<Option<UnixStream>> {
        let dir = home()?;
        let _guard = lock(&dir, "launch.lock")?;
        let path = dir.join("render.sock");
        if let Some((s, build)) = connect(&path)? {
            if !start || build == BUILD {
                return Ok(Some(s));
            }
            request(s, &Request::Stop)??;
        }
        if !start {
            return Ok(None);
        }
        isolate_descriptors()?;
        let mut proc = Command::new(env::current_exe()?)
            .args(["daemon", "serve"])
            .current_dir(&dir)
            .env("QUADSWORTH_RUNTIME_DIR", &dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        for _ in 0..200 {
            thread::sleep(Duration::from_millis(15));
            if let Some((s, build)) = connect(&path)?
                && build == BUILD
            {
                return Ok(Some(s));
            }
            if let Some(exit) = proc.try_wait()? {
                anyhow::bail!("renderer startup failed: {exit}");
            }
        }
        anyhow::bail!("renderer startup timed out")
    }
    pub fn control(action: Action) -> Result<Value> {
        if matches!(action, Action::Serve) {
            return serve();
        }
        let Some(stream) = acquire(matches!(action, Action::Start))? else {
            return Ok(json!({"running":false}));
        };
        request(
            stream,
            if matches!(action, Action::Stop) {
                &Request::Stop
            } else {
                &Request::Status
            },
        )?
    }
    pub fn dispatch() -> Result<Result<Value>> {
        let args = env::args_os()
            .map(|s| {
                s.into_string()
                    .map_err(|_| anyhow::anyhow!("non-UTF8 arguments"))
            })
            .collect::<Result<Vec<_>>>()?;
        let req = Request::Job {
            args,
            cwd: env::current_dir()?,
        };
        let stream = acquire(true)?.context("renderer unavailable")?;
        Ok(submit(stream, &req))
    }
    fn submit(stream: UnixStream, req: &Request) -> Result<Value> {
        request(stream, req)
            .context("renderer reply unavailable, check any outputs before retrying")?
    }
    struct Socket(PathBuf);
    impl Drop for Socket {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    fn serve() -> Result<Value> {
        let dir = home()?;
        let owner = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("owner.lock"))?;
        owner.try_lock()?;
        let path = dir.join("render.sock");
        if let Ok(m) = fs::symlink_metadata(&path) {
            use std::os::unix::fs::FileTypeExt;
            ensure!(m.file_type().is_socket(), "non-socket at renderer endpoint");
            fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        let socket = Socket(path.clone());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let idle = env::var("QUADSWORTH_IDLE_SECONDS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(900)
            .clamp(1, 86400);
        let mut session = Session::default();
        let mut last = Instant::now();
        loop {
            let mut stream = match listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if last.elapsed().as_secs() >= idle {
                        break;
                    }
                    use std::os::fd::AsRawFd;
                    let mut fd = libc::pollfd {
                        fd: listener.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    let timeout = Duration::from_secs(idle)
                        .saturating_sub(last.elapsed())
                        .as_millis() as i32;
                    if unsafe { libc::poll(&mut fd, 1, timeout) } < 0 {
                        let error = std::io::Error::last_os_error();
                        if error.kind() != std::io::ErrorKind::Interrupted {
                            return Err(error.into());
                        }
                    }
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            stream.set_nonblocking(false)?;
            stream.set_read_timeout(Some(Duration::from_secs(10)))?;
            stream.set_write_timeout(Some(Duration::from_secs(30)))?;
            if send(&mut stream, &BUILD).is_err() {
                continue;
            }
            let Ok(req) = read::<Request>(&stream) else {
                continue;
            };
            let stop = matches!(req, Request::Stop);
            let job = matches!(req, Request::Job { .. });
            let result = (|| match req {
                Request::Status => Ok(
                    json!({"running":true,"pid":std::process::id(),"build":BUILD,"idle_seconds":idle,"cache":session.stats()}),
                ),
                Request::Stop => Ok(json!({"running":false,"stopped_pid":std::process::id()})),
                Request::Job { args, cwd } => {
                    ensure!(cwd.is_absolute(), "relative job directory");
                    let mut cli = Cli::try_parse_from(args)?;
                    cli.rebase(&cwd)?;
                    session.execute(&cli, true)
                }
            })();
            let reply = match result {
                Ok(v) => Reply {
                    result: Some(v),
                    error: None,
                },
                Err(e) => Reply {
                    result: None,
                    error: Some(format!("{e:#}")),
                },
            };
            if stop {
                drop(listener);
                drop(socket);
                drop(owner);
                let _ = send(&mut stream, &reply);
                return Ok(Value::Null);
            }
            if job {
                last = Instant::now();
            }
            let _ = send(&mut stream, &reply);
        }
        Ok(Value::Null)
    }

    #[test]
    fn lost_reply_after_submission_is_a_job_error() {
        let (client, server) = UnixStream::pair().unwrap();
        let worker = thread::spawn(move || {
            let Request::Job { args, .. } = read::<Request>(&server).unwrap() else {
                panic!()
            };
            args
        });
        let job = Request::Job {
            args: vec!["review".into()],
            cwd: PathBuf::from("."),
        };
        let err = submit(client, &job).unwrap_err();
        assert!(err.to_string().contains("reply unavailable"));
        assert_eq!(worker.join().unwrap(), ["review"]);
    }
}
