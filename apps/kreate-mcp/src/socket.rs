//! The running Kreate: the socket it opens at start-up, found by the port and
//! the token it writes into its settings folder.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::App;
use serde_json::{json, Value};

/// The running Kreate, reached through the port and token it wrote down.
pub struct Socket {
    stream: Option<Line>,
}

/// A connection that a Kreate has answered on, and the token it takes.
type Line = (BufReader<TcpStream>, TcpStream, String);

impl Default for Socket {
    fn default() -> Self {
        Self::new()
    }
}

impl Socket {
    pub fn new() -> Self {
        Self { stream: None }
    }

    /// Where Kreate writes its port and token: `bridge.json` in its settings
    /// folder, which is `%APPDATA%\Kreate` on Windows and
    /// `$XDG_CONFIG_HOME/kreate` or `~/.config/kreate` elsewhere — the same
    /// rule as the application's `prefs::config_dir`.
    pub fn info_path() -> Option<PathBuf> {
        let dir = if cfg!(windows) {
            std::env::var_os("APPDATA").map(|base| Path::new(&base).join("Kreate"))
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(|base| Path::new(&base).join("kreate"))
                .or_else(|| {
                    std::env::var_os("HOME").map(|home| Path::new(&home).join(".config/kreate"))
                })
        };
        dir.map(|d| d.join("bridge.json"))
    }

    fn connect(&mut self) -> Result<(), String> {
        let info = Self::info_path().ok_or("cannot find Kreate's settings folder")?;
        // Set for the assistants a window starts itself: they work on that
        // one, whichever was opened last.
        let window = std::env::var("KREATE_BRIDGE_PID").ok();
        let window = window.and_then(|pid| pid.trim().parse().ok());
        self.stream = Some(reach(&info, window)?);
        Ok(())
    }

    /// One request and its answer. The error says whether the request was
    /// written: once it was, Kreate may have carried it out.
    fn exchange(&mut self, method: &str, params: &Value) -> Result<Value, (Sent, String)> {
        let (reader, writer, token) = self
            .stream
            .as_mut()
            .ok_or((Sent::No, "not connected".to_string()))?;
        let request = json!({ "token": token, "method": method, "params": params });
        writeln!(writer, "{request}").map_err(|e| (Sent::No, e.to_string()))?;
        writer.flush().map_err(|e| (Sent::No, e.to_string()))?;
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => return Err((Sent::Yes, "Kreate closed the connection".into())),
            Ok(_) => {}
            Err(e) => return Err((Sent::Yes, e.to_string())),
        }
        serde_json::from_str(&line).map_err(|e| {
            (
                Sent::Yes,
                format!("Kreate answered something unreadable: {e}"),
            )
        })
    }

    /// Whether the far end has closed the connection: a Kreate that quit or
    /// restarted since the last call. Asked before writing, so a request is
    /// not sent into a connection nobody is reading.
    fn is_closed(&self) -> bool {
        let Some((_, stream, _)) = &self.stream else {
            return true;
        };
        if stream.set_nonblocking(true).is_err() {
            return true;
        }
        let mut probe = [0u8; 1];
        let closed = match stream.peek(&mut probe) {
            Ok(0) => true,
            Ok(_) => false,
            Err(e) => e.kind() != ErrorKind::WouldBlock,
        };
        let _ = stream.set_nonblocking(false);
        closed
    }
}

/// What a Kreate wrote down when it started.
struct Written {
    at: PathBuf,
    pid: u64,
    port: u16,
    token: String,
}

impl Written {
    fn read(at: PathBuf) -> Option<Self> {
        let info: Value = serde_json::from_str(&std::fs::read_to_string(&at).ok()?).ok()?;
        Some(Self {
            pid: info["pid"].as_u64().unwrap_or(0),
            port: info["port"].as_u64()?.try_into().ok()?,
            token: info["token"].as_str()?.to_string(),
            at,
        })
    }

    /// Everything written down: first `info`, by the one started last, then
    /// what each keeps for itself in `bridges`, the newest first.
    fn all(info: &Path) -> Vec<Self> {
        let each = std::fs::read_dir(info.with_file_name("bridges"));
        let mut each: Vec<_> = each
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .collect();
        each.sort_by_cached_key(|path| {
            let written = path.metadata().and_then(|m| m.modified()).ok();
            std::cmp::Reverse(written)
        });
        let paths = std::iter::once(info.to_path_buf()).chain(each);
        let mut all: Vec<Self> = Vec::new();
        for written in paths.filter_map(Self::read) {
            if all.iter().all(|other| other.port != written.port) {
                all.push(written);
            }
        }
        all
    }

    /// Goes there. One that is not a Kreate's any more hears no token: a port
    /// is given to another program once the one that had it has gone.
    fn knock(self) -> Option<Line> {
        let stream = match TcpStream::connect(("127.0.0.1", self.port)) {
            Ok(stream) => stream,
            Err(e) => {
                // Nobody is there: it crashed, or was ended. Left lying, what
                // it wrote is tried every time.
                let same = |now: &Self| now.port == self.port;
                if e.kind() == ErrorKind::ConnectionRefused
                    && Self::read(self.at.clone()).as_ref().is_some_and(same)
                {
                    let _ = std::fs::remove_file(&self.at);
                }
                return None;
            }
        };
        // Told no token it answers at once that there is none, whatever it is
        // busy with.
        stream.set_read_timeout(Some(HELLO)).ok()?;
        let mut writer = stream.try_clone().ok()?;
        writeln!(writer, "{}", json!({ "token": "", "method": "hello" })).ok()?;
        let mut reader = BufReader::new(stream);
        let mut line = Vec::new();
        (&mut reader).take(4096).read_until(b'\n', &mut line).ok()?;
        let answer: Value = serde_json::from_slice(&line).ok()?;
        let refused = answer["error"].as_str()?.contains("token");
        reader.get_ref().set_read_timeout(None).ok()?;
        refused.then_some((reader, writer, self.token))
    }
}

/// How long a Kreate has to say that it is one.
const HELLO: Duration = Duration::from_secs(5);

/// The Kreate to work with, from what was written at `info` and beside it:
/// `window`, by its process, and no other, or else the one started last of
/// those still there.
fn reach(info: &Path, window: Option<u64>) -> Result<Line, String> {
    let mut written = Written::all(info);
    if let Some(pid) = window {
        written.retain(|w| w.pid == pid);
    }
    // All of them at once: Windows takes two seconds to say that nobody is
    // at a port, and there is one for every time a Kreate crashed.
    let knock = |w: Written| std::thread::spawn(move || w.knock());
    let tries: Vec<_> = written.into_iter().map(knock).collect();
    let there = tries.into_iter().find_map(|t| t.join().ok().flatten());
    there.ok_or_else(|| match window {
        Some(pid) => format!(
            "The Kreate window this was to work on is closed (process {pid}, by KREATE_BRIDGE_PID)."
        ),
        None => "Kreate is not running, or was started before the connector existed. Start Kreate \
                 and try again."
            .into(),
    })
}

/// Whether a request was written before it failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sent {
    No,
    Yes,
}

/// The requests that change nothing, which are safe to send again.
fn reads_only(method: &str) -> bool {
    matches!(
        method,
        "scene"
            | "operators"
            | "context"
            | "overlaps"
            | "mesh"
            | "assets"
            | "sketch"
            | "drawing"
            | "sheet"
            | "measure"
            | "history"
            | "proportions"
            | "silhouette"
            | "analyze_mesh"
            | "rig_check"
            | "mhub_info"
    )
}

impl App for Socket {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        // Connected on first use and again whenever the connection broke:
        // Kreate may have been restarted, on a new port, since the last call.
        //
        // Tried again only where that cannot do a thing twice: when the
        // request never left, or when it only reads. A change that was sent
        // and not answered may have been made, and sending it again would
        // make it twice — two cubes, two undos.
        let mut answer = Err(String::new());
        for _ in 0..2 {
            if self.stream.is_some() && self.is_closed() {
                self.stream = None;
            }
            if self.stream.is_none() {
                self.connect()?;
            }
            match self.exchange(method, &params) {
                Ok(value) => {
                    answer = Ok(value);
                    break;
                }
                Err((sent, why)) => {
                    self.stream = None;
                    if sent == Sent::Yes && !reads_only(method) {
                        answer = Err(format!(
                            "{why}. The request had been sent and may have been carried out; \
                             look (get_scene, get_history) before trying it again"
                        ));
                        break;
                    }
                    answer = Err(why);
                }
            }
        }
        let answer = answer?;
        match (answer.get("ok"), answer.get("error")) {
            (Some(ok), _) => Ok(ok.clone()),
            (_, Some(err)) => Err(err
                .as_str()
                .unwrap_or("Kreate reported an error")
                .to_string()),
            _ => Err("Kreate's answer had neither a result nor an error".into()),
        }
    }
}

#[cfg(test)]
mod tests;
