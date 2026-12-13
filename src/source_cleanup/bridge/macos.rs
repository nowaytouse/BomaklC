//! macOS Native Messaging. Verified extension locations, one active workspace,
//! one browser connection. The relay never accepts a path or opens a TCP port.
use super::*;
use serde_json::json;
use std::{
    net::Shutdown,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    time::{Duration, Instant},
};

const HOST: &str = "local.bomaklc.review";
const MAX_INPUT: usize = 4096;
const MAX_OUTPUT: usize = 768 * 1024;
const CHUNK: usize = 192 * 1024;

fn socket(exe: &Path) -> Result<PathBuf> {
    let id = path_id(exe)?;
    let dir = std::env::temp_dir().canonicalize()?;
    let meta = dir.metadata()?;
    ensure!(
        meta.is_dir() && meta.mode() & 0o077 == 0,
        "Private user temporary folder unavailable"
    );
    Ok(dir.join(format!("bc-{}.sock", &id[..24])))
}

fn read_frame(reader: &mut impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut header = [0u8; 4];
    reader.read_exact(&mut header)?;
    let n = u32::from_ne_bytes(header) as usize;
    ensure!((1..=limit).contains(&n), "Invalid frame size");
    let mut bytes = vec![0; n];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}
fn write_frame(writer: &mut impl Write, bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() <= MAX_OUTPUT, "Oversized reply");
    writer.write_all(&(bytes.len() as u32).to_ne_bytes())?;
    writer.write_all(bytes)?;
    writer.flush()?;
    Ok(())
}

/// Browser-launched entry point. Stdout is reserved exclusively for framed replies.
pub fn relay(origin: &str) -> Result<()> {
    let id = origin
        .strip_prefix("chrome-extension://")
        .and_then(|s| s.strip_suffix('/'))
        .context("Missing caller")?;
    ensure!(
        id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b)),
        "Invalid caller"
    );
    let mut stream = UnixStream::connect(socket(&std::env::current_exe()?)?)?;
    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    write_frame(&mut stream, origin.as_bytes())?;
    let (mut input, mut output) = (std::io::stdin().lock(), std::io::stdout().lock());
    loop {
        let request = match read_frame(&mut input, MAX_INPUT) {
            Ok(bytes) => bytes,
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::UnexpectedEof) =>
            {
                return Ok(())
            }
            Err(e) => return Err(e),
        };
        write_frame(&mut stream, &request)?;
        write_frame(&mut output, &read_frame(&mut stream, MAX_OUTPUT)?)?;
    }
}

// Remove only the exact registration or socket we created. A preexisting
// matching registration (e.g. from another installation) is never removed.
struct OwnedPath {
    path: PathBuf,
    inode: u64,
    device: u64,
    bytes: Option<Vec<u8>>,
}
impl OwnedPath {
    fn new(path: PathBuf, bytes: Option<Vec<u8>>) -> Result<Self> {
        let meta = path.symlink_metadata()?;
        Ok(Self {
            path,
            inode: meta.ino(),
            device: meta.dev(),
            bytes,
        })
    }
}
impl Drop for OwnedPath {
    fn drop(&mut self) {
        if let Ok(meta) = self.path.symlink_metadata() {
            if meta.ino() == self.inode
                && meta.dev() == self.device
                && self.bytes.as_ref().is_none_or(|v| {
                    meta.len() == v.len() as u64 && fs::read(&self.path).as_ref().ok() == Some(v)
                })
            {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

fn extension_id(helper: &Path) -> Result<String> {
    ensure!(
        helper.join("manifest.json").is_file(),
        "Bundled helper unavailable"
    );
    path_id(helper)
}

fn path_id(path: &Path) -> Result<String> {
    let path = path.canonicalize()?;
    let digest = Sha256::digest(path.as_os_str().as_encoded_bytes());
    // Chromium maps each nibble of the first 128 bits to a..p.
    Ok(digest[..16]
        .iter()
        .flat_map(|b| [char::from(b'a' + (b >> 4)), char::from(b'a' + (b & 15))])
        .collect())
}

// Existing users loaded the repository folder before the extension was
// packaged. Trust that exact sibling only when its executable assets match.
fn project_origin(helper: &Path) -> Option<String> {
    let bundle = helper.canonicalize().ok()?;
    if !bundle.ends_with("BomaklC.app/Contents/Resources/browser-helper") {
        return None;
    }
    let peer = bundle.ancestors().nth(4)?.join("browser-helper");
    if !peer.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    for name in [
        "manifest.json",
        "open.js",
        "bindings.mjs",
        "bookmarks.mjs",
        "review.html",
        "review.css",
        "review.mjs",
    ] {
        let path = peer.join(name);
        let meta = path.symlink_metadata().ok()?;
        let expected = fs::read(bundle.join(name)).ok()?;
        if !meta.is_file()
            || meta.len() != expected.len() as u64
            || fs::read(path).ok()? != expected
        {
            return None;
        }
    }
    Some(format!("chrome-extension://{}/", extension_id(&peer).ok()?))
}

fn register(folder: &Path, exe: &Path, origins: &[String]) -> Result<Option<OwnedPath>> {
    ensure!(exe.is_absolute() && exe.is_file(), "Missing application");
    fs::create_dir_all(folder)?;
    ensure!(
        folder.symlink_metadata()?.is_dir(),
        "Registration folder is linked"
    );
    let path = folder.join(format!("{HOST}.json"));
    let bytes = serde_json::to_vec(
        &json!({"name":HOST,"description":"BomaklC local bookmark review","type":"stdio","path":exe,"allowed_origins":origins}),
    )?;
    match path.symlink_metadata() {
        Ok(m) => {
            ensure!(
                m.is_file() && m.len() == bytes.len() as u64 && fs::read(&path)? == bytes,
                "A different host is registered"
            );
            Ok(None)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            publish(&path, &bytes)?;
            Ok(Some(OwnedPath::new(path, Some(bytes))?))
        }
        Err(e) => Err(e.into()),
    }
}

pub(super) fn start(plan: Plan, installation: &str) -> Result<Link> {
    use crate::sync::collector::BookmarkCollector;
    let exe = std::env::current_exe()?.canonicalize()?;
    let helper = exe
        .parent()
        .and_then(Path::parent)
        .context("App bundle unavailable")?
        .join("Resources/browser-helper");
    let home = PathBuf::from(std::env::var_os("HOME").context("Missing home directory")?);
    // Brave on macOS explicitly overrides DIR_USER_NATIVE_MESSAGING to Google/Chrome.
    let name = if plan.native_browser == Some("Brave") {
        "Google Chrome"
    } else {
        installation
    };
    let root = BookmarkCollector::known_installations(&home)
        .into_iter()
        .find(|b| b.name == name)
        .context("Unsupported installation")?
        .root_path;
    let support = home.join("Library/Application Support");
    let mut current = support.clone();
    for part in root.strip_prefix(&support)?.iter() {
        current.push(part);
        match current.symlink_metadata() {
            Ok(meta) => ensure!(meta.is_dir(), "Unexpected linked browser folder"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
        }
    }
    listen(plan, &helper, &exe, &root.join("NativeMessagingHosts"))
}

struct Registration {
    _socket: OwnedPath,
    _host: Option<OwnedPath>,
    _lease: fs::File,
}

pub(in crate::source_cleanup) struct Session {
    registrations: Arc<Mutex<Option<Registration>>>,
    connection: Arc<Mutex<Option<UnixStream>>>,
    exchange: Arc<Mutex<Exchange>>,
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(mut s) = self.exchange.lock() {
            s.closed = true;
        }
        if let Ok(mut stream) = self.connection.lock() {
            if let Some(stream) = stream.take() {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
        if let Ok(mut paths) = self.registrations.lock() {
            paths.take();
        }
    }
}

pub(in crate::source_cleanup) fn listen(
    plan: Plan,
    helper: &Path,
    exe: &Path,
    folder: &Path,
) -> Result<Link> {
    let id = extension_id(helper)?;
    // Serialize listeners without probing (and consuming) another window's
    // one-shot accept. The advisory lease makes no changes to the bundle.
    let lease = fs::File::open(helper.join("manifest.json"))?;
    lease
        .try_lock()
        .context("Another connection is already active")?;
    let mut origins = vec![format!("chrome-extension://{id}/")];
    origins.extend(project_origin(helper));
    let path = socket(exe)?;
    let listener = match UnixListener::bind(&path) {
        Err(e)
            if e.kind() == std::io::ErrorKind::AddrInUse
                && path.symlink_metadata()?.file_type().is_socket()
                && matches!(UnixStream::connect(&path),Err(e) if e.kind()==std::io::ErrorKind::ConnectionRefused) =>
        {
            fs::remove_file(&path)?;
            UnixListener::bind(&path)?
        }
        other => other?,
    };
    let owned = OwnedPath::new(path, None)?;
    listener.set_nonblocking(true)?;
    let exchange = Arc::new(Mutex::new(Exchange::default()));
    let connection = Arc::new(Mutex::new(None));
    let registrations = Arc::new(Mutex::new(Some(Registration {
        _socket: owned,
        _host: register(folder, exe, &origins)?,
        _lease: lease,
    })));
    let session = Session {
        registrations: registrations.clone(),
        connection: connection.clone(),
        exchange: exchange.clone(),
    };
    let state = exchange.clone();
    std::thread::Builder::new()
        .name("bookmark-link".into())
        .spawn(move || {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(600) {
                if state.lock().map_or(true, |s| s.closed) {
                    return;
                }
                match listener.accept() {
                    Ok((mut client, _)) => {
                        if let Ok(mut stream) = connection.lock() {
                            *stream = client.try_clone().ok();
                        }
                        if let Err(_error) = serve(&mut client, &origins, plan, &state) {
                            #[cfg(test)]
                            eprintln!("Isolated bridge failure: {_error}");
                            let _ = write_frame(&mut client, br#"{"error":"rejected"}"#);
                        }
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(150))
                    }
                    Err(_) => break,
                }
            }
            if let Ok(mut paths) = registrations.lock() {
                paths.take();
            }
            if let Ok(mut s) = state.lock() {
                s.closed = true;
            }
            if let Ok(mut stream) = connection.lock() {
                stream.take();
            }
        })?;
    Ok(Link {
        exchange,
        _session: session,
    })
}

fn serve(
    client: &mut UnixStream,
    origins: &[String],
    plan: Plan,
    state: &Mutex<Exchange>,
) -> Result<()> {
    // Darwin inherits O_NONBLOCK from the listener; framed reads must wait
    // for the browser's first message instead of treating EAGAIN as EOF.
    client.set_nonblocking(false)?;
    client.set_read_timeout(Some(Duration::from_secs(10)))?;
    client.set_write_timeout(Some(Duration::from_secs(10)))?;
    let caller = read_frame(client, 128)?;
    ensure!(
        origins.iter().any(|origin| origin.as_bytes() == caller),
        "Wrong caller"
    );
    let read = |client: &mut UnixStream| -> Result<Value> {
        Ok(serde_json::from_slice(&read_frame(client, MAX_INPUT)?)?)
    };
    let send =
        |client: &mut UnixStream, value: Value| write_frame(client, &serde_json::to_vec(&value)?);
    let lock = || state.lock().map_err(|_| anyhow::anyhow!("Link closed"));
    let hello = read(client)?;
    if hello["op"] != "open"
        || hello["browser"].as_str() != plan.native_browser
        || hello["source"] != plan.source_sha256
    {
        return send(client, json!({"error":"profile"}));
    }
    let bytes = plan.bytes()?;
    // Native plans contain only ASCII metadata and opaque fingerprints.
    ensure!(bytes.is_ascii(), "Unexpected plan encoding");
    let digest = format!("{:x}", Sha256::digest(&bytes));
    send(
        client,
        json!({"size":bytes.len(),"digest":digest,"exportHash":plan.export_sha256}),
    )?;
    for chunk in bytes.chunks(CHUNK) {
        ensure!(read(client)?["op"] == "next", "Invalid transfer");
        send(client, json!({"chunk":std::str::from_utf8(chunk)?}))?;
    }
    drop(bytes);
    lock()?.paired = true;
    client.set_read_timeout(Some(Duration::from_secs(600)))?;
    let message = read(client)?;
    let ready = &message["value"];
    ensure!(
        message["op"] == "ready" && serde_json::to_vec(ready)?.len() <= 2048,
        "Expected approval"
    );
    validate_approval(
        ready,
        &digest,
        plan.removed.len(),
        plan.recovery_sha256.as_deref().context("No backup")?,
    )?;
    lock()?.ready = Some(ready.clone());
    send(client, json!({"waiting":true}))?;
    client.set_read_timeout(Some(Duration::from_secs(15)))?;
    let start = Instant::now();
    let confirmation = loop {
        ensure!(
            read(client)?["op"] == "poll"
                && start.elapsed() < Duration::from_secs(120)
                && ready["expires"]
                    .as_i64()
                    .is_some_and(|n| n > chrono::Utc::now().timestamp_millis()),
            "Expired approval"
        );
        let s = lock()?;
        ensure!(!s.closed, "Canceled");
        if let Some(v) = s.confirmation.clone() {
            break v;
        }
        drop(s);
        send(client, json!({"waiting":true}))?;
    };
    send(client, json!({"confirmation":confirmation}))?;
    client.set_read_timeout(Some(Duration::from_secs(3600)))?;
    let done = read(client)?;
    ensure!(done["op"] == "done", "Missing receipt");
    let receipt = done.get("value").context("Missing receipt")?.clone();
    validate_receipt(receipt.clone(), confirmation)?;
    lock()?.receipt = Some(receipt);
    send(client, json!({"complete":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    const ORIGIN: &str = "chrome-extension://abcdefghijklmnopabcdefghijklmnop/";
    fn sample(n: usize) -> Plan {
        Plan {
            native_browser: Some("Brave"),
            schema: "bomaklc-native-migrated-v1",
            source_sha256: "a".repeat(64),
            export_sha256: "b".repeat(64),
            app_commitment: Some("c".repeat(64)),
            recovery_sha256: Some("d".repeat(64)),
            removed: (0..n).map(|i| format!("{i:064x}")).collect(),
        }
    }
    fn request(client: &mut UnixStream, v: Value) -> Result<Value> {
        write_frame(client, &serde_json::to_vec(&v)?)?;
        Ok(serde_json::from_slice(&read_frame(client, MAX_OUTPUT)?)?)
    }
    #[test]
    fn bad_frames_wrong_profile_and_missing_receipt_fail_closed() -> Result<()> {
        assert!(read_frame(&mut 0u32.to_ne_bytes().as_slice(), MAX_INPUT).is_err());
        assert!(read_frame(&mut u32::MAX.to_ne_bytes().as_slice(), MAX_INPUT).is_err());
        assert!(validate_receipt(json!("bad"), json!({})).is_err());
        assert!(relay("chrome-extension://../../invalid/").is_err());
        let (mut a, mut b) = UnixStream::pair()?;
        write_frame(
            &mut a,
            b"chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/",
        )?;
        assert!(serve(&mut b, &[ORIGIN.into()], sample(1), &Mutex::default()).is_err());
        let (mut client, mut server) = UnixStream::pair()?;
        let worker = std::thread::spawn(move || {
            serve(&mut server, &[ORIGIN.into()], sample(1), &Mutex::default())
        });
        write_frame(&mut client, ORIGIN.as_bytes())?;
        assert_eq!(
            request(
                &mut client,
                json!({"op":"open","browser":"Brave","source":"wrong"})
            )?,
            json!({"error":"profile"})
        );
        worker.join().unwrap()?;
        Ok(())
    }

    #[test]
    fn large_direct_batch_has_bounded_chunks_and_rejects_early_confirmation() -> Result<()> {
        let (mut client, mut server) = UnixStream::pair()?;
        let plan = sample(24000);
        let bytes = plan.bytes()?;
        let state = Arc::new(Mutex::new(Exchange::default()));
        let shared = state.clone();
        let worker =
            std::thread::spawn(move || serve(&mut server, &[ORIGIN.into()], plan, &shared));
        write_frame(&mut client, ORIGIN.as_bytes())?;
        let response = request(
            &mut client,
            json!({"op":"open","browser":"Brave","source":"a".repeat(64)}),
        )?;
        assert_eq!(response["size"], bytes.len());
        for expected in bytes.chunks(CHUNK) {
            let answer = request(&mut client, json!({"op":"next"}))?;
            assert_eq!(answer["chunk"].as_str().unwrap().as_bytes(), expected);
        }
        write_frame(&mut client, br#"{"op":"poll"}"#)?;
        assert!(worker.join().unwrap().is_err());
        let state = state.lock().unwrap();
        assert!(state.ready.is_none() && state.confirmation.is_none());
        Ok(())
    }

    #[test]
    fn project_extension_requires_matching_assets_and_no_symlinks() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let bundled = tmp
            .path()
            .join("BomaklC.app/Contents/Resources/browser-helper");
        let peer = tmp.path().join("browser-helper");
        fs::create_dir_all(&bundled)?;
        fs::create_dir(&peer)?;
        for name in [
            "manifest.json",
            "open.js",
            "bindings.mjs",
            "bookmarks.mjs",
            "review.html",
            "review.css",
            "review.mjs",
        ] {
            fs::write(bundled.join(name), name)?;
            fs::write(peer.join(name), name)?;
        }
        assert_eq!(
            project_origin(&bundled),
            Some(format!("chrome-extension://{}/", extension_id(&peer)?))
        );
        fs::write(peer.join("review.mjs"), "review.bad")?;
        assert_eq!(project_origin(&bundled), None);
        fs::remove_file(peer.join("review.mjs"))?;
        std::os::unix::fs::symlink(bundled.join("review.mjs"), peer.join("review.mjs"))?;
        assert_eq!(project_origin(&bundled), None);
        Ok(())
    }

    #[test]
    fn temporary_registration_is_exclusive_and_preserves_replacements() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let folder = tmp.path().join("NativeMessagingHosts");
        let exe = std::env::current_exe()?;
        fs::write(tmp.path().join("manifest.json"), "{}")?;
        let path = folder.join(format!("{HOST}.json"));
        let first = listen(sample(2), tmp.path(), &exe, &folder)?;
        assert!(listen(sample(2), tmp.path(), &exe, &folder).is_err());
        let manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(
            manifest["allowed_origins"],
            json!([format!("chrome-extension://{}/", extension_id(tmp.path())?)])
        );
        fs::write(&path, b"other registration")?;
        drop(first);
        assert_eq!(fs::read(&path)?, b"other registration");
        assert!(register(&folder, &exe, &[ORIGIN.into()]).is_err());
        Ok(())
    }
}
