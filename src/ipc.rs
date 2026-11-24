use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender},
    time::Duration,
};

pub const LIMIT: usize = 256 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(3);
pub struct Request {
    pub method: String,
    pub args: Value,
    pub reply: SyncSender<Result<Value, String>>,
}

unsafe extern "C" {
    fn getuid() -> u32;
}
fn dir() -> PathBuf {
    // Keep the original instance lock location so old builds cannot run alongside Murmur.
    PathBuf::from(format!("/tmp/panegrid-{}", unsafe { getuid() }))
}
fn secure_dir() -> io::Result<PathBuf> {
    let dir = dir();
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != unsafe { getuid() } || meta.mode() & 0o777 != 0o700 {
        return Err(io::Error::other(format!(
            "{} must be a private, user-owned directory",
            dir.display()
        )));
    }
    Ok(dir)
}

pub fn line(reader: &mut impl BufRead, out: &mut String) -> io::Result<usize> {
    out.clear();
    let n = reader.take((LIMIT + 1) as u64).read_line(out)?;
    if n > LIMIT {
        return Err(io::Error::other("JSON message exceeds 256 KiB"));
    }
    Ok(n)
}
fn send(writer: &mut impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, value)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

pub fn start() -> io::Result<Receiver<Request>> {
    let dir = secure_dir()?;
    let path = dir.join("control.sock");
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("instance.lock"))?;
    lock.try_lock()
        .map_err(|e| io::Error::other(format!("cannot start a second Murmur instance: {e}")))?;
    if path.exists() {
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    let (sender, receiver) = mpsc::sync_channel::<Request>(8);
    std::thread::spawn(move || {
        let _lock = lock;
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
            let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
            let result = (|| -> Result<Value, String> {
                let mut data = String::new();
                line(&mut BufReader::new(&stream), &mut data).map_err(|e| e.to_string())?;
                let r: Value = serde_json::from_str(&data).map_err(|e| e.to_string())?;
                let method = r["method"].as_str().ok_or("missing method")?.to_owned();
                let (reply, answer) = mpsc::sync_channel(1);
                sender
                    .try_send(Request {
                        method,
                        args: r["args"].clone(),
                        reply,
                    })
                    .map_err(|_| "manager busy")?;
                answer
                    .recv_timeout(Duration::from_secs(10))
                    .map_err(|_| "manager did not reply in time")?
            })();
            let _ = send(
                &mut stream,
                &match result {
                    Ok(v) => json!({"ok":v}),
                    Err(e) => json!({"error":e}),
                },
            );
        }
    });
    Ok(receiver)
}

pub fn call(method: &str, args: Value) -> Result<Value, String> {
    let path = secure_dir()
        .map_err(|e| e.to_string())?
        .join("control.sock");
    let mut stream = UnixStream::connect(path)
        .map_err(|e| format!("Murmur is not reachable; open Murmur.app first ({e})"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(12)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(|e| e.to_string())?;
    send(&mut stream, &json!({"method":method,"args":args})).map_err(|e| e.to_string())?;
    let mut data = String::new();
    line(&mut BufReader::new(stream), &mut data).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&data).map_err(|e| e.to_string())?;
    if let Some(e) = v["error"].as_str() {
        Err(e.into())
    } else {
        v.get("ok")
            .cloned()
            .ok_or_else(|| "invalid manager response".into())
    }
}
