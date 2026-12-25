use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::*;

/// A settings folder of its own.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let name = format!("kreate-mcp-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bridges")).unwrap();
        Self(dir)
    }

    fn info(&self) -> PathBuf {
        self.0.join("bridge.json")
    }

    fn own(&self, pid: u64) -> PathBuf {
        self.0.join("bridges").join(format!("{pid}.json"))
    }

    fn write(&self, at: &Path, pid: u64, port: u16) {
        let token = format!("token of {pid}");
        let written = json!({ "pid": pid, "port": port, "token": token });
        std::fs::write(at, written.to_string()).unwrap();
    }

    /// The process that is reached, by its token.
    fn reached(&self, window: Option<u64>) -> Result<String, String> {
        reach(&self.info(), window).map(|(_, _, token)| token)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A program that answers every line with `answer`: its port, and what it
/// was told.
fn listens(answer: &'static str) -> (u16, Arc<Mutex<String>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let told = Arc::<Mutex<String>>::default();
    let heard = Arc::clone(&told);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut out = stream.try_clone().unwrap();
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                heard.lock().unwrap().push_str(&line);
                let _ = writeln!(out, "{answer}");
            }
        }
    });
    (port, told)
}

const KREATE: &str = r#"{"error":"wrong or missing token"}"#;

/// A port nobody is at.
fn nobodys() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.local_addr().unwrap().port()
}

/// What crashed ones left does not keep the assistant waiting, and is cleared
/// away.
#[test]
fn the_one_that_is_there_is_found_among_those_that_crashed() {
    let folder = Folder::new("crashed");
    assert!(folder.reached(None).unwrap_err().contains("not running"));
    folder.write(&folder.info(), 1, nobodys());
    for pid in 1..8 {
        folder.write(&folder.own(pid), pid, nobodys());
    }
    folder.write(&folder.own(9), 9, listens(KREATE).0);
    let begun = Instant::now();
    assert_eq!(folder.reached(None).unwrap(), "token of 9");
    // Two seconds each on Windows.
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(8), "{took:?}");
    while (1..8).any(|pid| folder.own(pid).exists()) || folder.info().exists() {
        assert!(begun.elapsed() < Duration::from_secs(20), "still there");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(folder.own(9).exists());
}

/// An assistant started in a window never works on another's document, not
/// even when its own has gone.
#[test]
fn a_window_asked_for_is_the_only_one_taken() {
    let folder = Folder::new("windows");
    let (first, last) = (listens(KREATE).0, listens(KREATE).0);
    folder.write(&folder.own(11), 11, first);
    folder.write(&folder.own(12), 12, last);
    folder.write(&folder.info(), 12, last);
    assert_eq!(folder.reached(None).unwrap(), "token of 12", "the last one");
    assert_eq!(folder.reached(Some(11)).unwrap(), "token of 11");
    assert_eq!(folder.reached(Some(12)).unwrap(), "token of 12");
    let why = folder.reached(Some(13)).unwrap_err();
    assert!(why.contains("closed") && why.contains("13"), "{why}");
    // One that could not write a file of its own is known by the other.
    std::fs::remove_file(folder.own(12)).unwrap();
    assert_eq!(folder.reached(Some(12)).unwrap(), "token of 12");
}

/// The port of one that is gone may be another program's by now: that is not
/// told the token, and is passed over.
#[test]
fn another_program_at_the_port_is_not_taken_for_kreate() {
    let folder = Folder::new("others");
    let (web, told) = listens("HTTP/1.1 400 Bad Request");
    folder.write(&folder.info(), 21, web);
    assert!(folder.reached(None).is_err());
    folder.write(&folder.own(22), 22, listens(KREATE).0);
    assert_eq!(folder.reached(None).unwrap(), "token of 22");
    let told = told.lock().unwrap().clone();
    assert!(
        told.contains("hello") && !told.contains("token of"),
        "{told}"
    );
    assert!(folder.info().exists(), "it may be a Kreate that is slow");
}
