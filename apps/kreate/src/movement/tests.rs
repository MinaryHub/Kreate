use super::*;
use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;

/// A folder of this test's own, gone when it is over.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let name = format!("kreate-movement-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How a line behaves.
#[derive(Clone, Copy, PartialEq)]
enum Line {
    /// It breaks after so many bytes, and then goes on where asked.
    Breaks(usize),
    /// The same, and it always begins at the beginning.
    Forgets(usize),
}

/// Serves `files` by their paths; where it is, and how often it was asked.
fn serve(files: Vec<(&'static str, Vec<u8>)>, line: Line) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
            let path = head.split(' ').nth(1).unwrap_or_default();
            // None of these is told who asks.
            assert!(!head.contains("authorization:"), "{head}");
            // What it is sent is read, or it would hear of a broken line.
            let more = head.split("content-length:").nth(1);
            let more = more.and_then(|n| n.lines().next()?.trim().parse().ok());
            let _ = std::io::copy(&mut (&stream).take(more.unwrap_or(0)), &mut std::io::sink());
            // As the places these are kept at do.
            if let Some(there) = path.strip_prefix("/elsewhere") {
                let head = "HTTP/1.1 302 Found\r\ncontent-length: 0\r\nconnection: close";
                let _ = write!(stream, "{head}\r\nlocation: {there}\r\n\r\n");
                continue;
            }
            let Some((_, bytes)) = files.iter().find(|(name, _)| path.starts_with(name)) else {
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n");
                continue;
            };
            let first = count.fetch_add(1, Ordering::SeqCst) == 0;
            let range = head.split("range: bytes=").nth(1);
            let from = range.and_then(|r| r.split('-').next()?.parse::<usize>().ok());
            let (Line::Breaks(most) | Line::Forgets(most)) = line;
            let (status, from) = match (from, line) {
                (Some(from), Line::Breaks(_)) => ("206 Partial Content", from),
                _ => ("200 OK", 0),
            };
            let rest = &bytes[from..];
            let head = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                rest.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let sent = if first {
                most.min(rest.len())
            } else {
                rest.len()
            };
            let _ = stream.write_all(&rest[..sent]);
        }
    });
    (at, asked)
}

fn piece(at: &str, name: &'static str, bytes: &[u8], inside: Option<&'static str>) -> kit::Piece {
    let sum = ring::digest::digest(&ring::digest::SHA256, bytes);
    let sum: String = sum.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    let ending = if inside.is_some() { ".zip" } else { "" };
    kit::Piece {
        name,
        url: format!("{at}/{name}{ending}").leak(),
        bytes: bytes.len() as u64,
        sha256: sum.leak(),
        inside,
    }
}

fn many(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 31 % 251) as u8).collect()
}

#[test]
fn a_broken_line_is_taken_up_again_where_it_broke() {
    for line in [Line::Breaks(700_000), Line::Forgets(700_000)] {
        let folder = Folder::new("resume");
        let bytes = many(2_000_000);
        let (at, asked) = serve(vec![("/big", bytes.clone())], line);
        let part = folder.0.join("big.part");
        let mut heard = Vec::new();
        let url = format!("{at}/elsewhere/big");
        let mut fetch = || {
            crate::http::fetch_large(&url, &part, 2_000_000, &mut |n| {
                heard.push(n);
                true
            })
        };
        assert!(fetch().is_err());
        fetch().unwrap();
        // It is all there, and is not asked for again.
        fetch().unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        assert_eq!(std::fs::read(&part).unwrap(), bytes);
        assert_eq!(heard.last(), Some(&2_000_000));
        // Taken up, not begun again, by one that knows how to.
        let fell = heard.windows(2).any(|w| w[1] < w[0]);
        assert_eq!(fell, matches!(line, Line::Forgets(_)));
    }
}

#[test]
fn what_is_longer_than_it_should_be_or_not_there_is_refused() {
    let folder = Folder::new("wrong");
    let (at, _) = serve(vec![("/big", many(5000))], Line::Breaks(9999));
    let part = folder.0.join("big.part");
    let fetch = |name: &str, size| {
        crate::http::fetch_large(&format!("{at}/{name}"), &part, size, &mut |_| true).unwrap_err()
    };
    assert!(fetch("big", 4000).contains("longer"));
    assert!(fetch("small", 4000).contains("404"));
}

fn a_zip(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file(name, zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(bytes).unwrap();
    zip.finish().unwrap().into_inner()
}

#[test]
fn what_is_fetched_is_there_when_it_is_right() {
    let folder = Folder::new("install");
    let (table, library) = (many(300_000), a_zip("a-1/lib/x.dll", b"the library"));
    let files = vec![("/table", table.clone()), ("/x.dll.zip", library.clone())];
    let (at, asked) = serve(files, Line::Breaks(1000));
    let pieces = [
        piece(&at, "table", &table, None),
        piece(&at, "x.dll", &library, Some("lib/x.dll")),
    ];
    let said = Mutex::new(Vec::new());
    let say = |s| said.lock().unwrap().push(s);
    let never = AtomicBool::new(false);
    install(&folder.0, &pieces, &say, &never).unwrap();
    assert_eq!(std::fs::read(folder.0.join("table")).unwrap(), table);
    assert_eq!(
        std::fs::read(folder.0.join("x.dll")).unwrap(),
        b"the library"
    );
    assert_eq!(folder.names(), [NOTICE, LOCK, "table", "x.dll"]);
    let said = said.into_inner().unwrap();
    assert!(said.iter().any(|s| s.starts_with("motion-fetching|")));
    // Nothing is fetched twice.
    let times = asked.load(Ordering::SeqCst);
    install(&folder.0, &pieces, &|_| {}, &never).unwrap();
    assert_eq!(asked.load(Ordering::SeqCst), times);
}

#[test]
fn what_is_not_what_it_should_be_is_thrown_away() {
    let folder = Folder::new("sum");
    let (at, _) = serve(vec![("/table", many(5000))], Line::Breaks(9999));
    let mut wrong = piece(&at, "table", &many(5000), None);
    wrong.sha256 = "00";
    let never = AtomicBool::new(false);
    let why = install(&folder.0, &[wrong], &|_| {}, &never).unwrap_err();
    assert!(why.contains("not the file it should be"), "{why}");
    assert_eq!(folder.names(), [LOCK]);
}

#[test]
fn a_stopped_fetch_keeps_what_it_has() {
    let folder = Folder::new("stop");
    let bytes = many(900_000);
    let (at, _) = serve(vec![("/table", bytes.clone())], Line::Breaks(9_999_999));
    let pieces = [piece(&at, "table", &bytes, None)];
    let stop = AtomicBool::new(false);
    let say = |_| stop.store(true, Ordering::Relaxed);
    assert_eq!(
        install(&folder.0, &pieces, &say, &stop).unwrap_err(),
        "stopped"
    );
    assert_eq!(folder.names(), [LOCK, "table.part"]);
}

#[test]
fn two_windows_do_not_fetch_at_once() {
    let folder = Folder::new("lock");
    let lock = std::fs::File::create(folder.0.join(LOCK)).unwrap();
    lock.lock().unwrap();
    let never = AtomicBool::new(false);
    let pieces = [piece("http://127.0.0.1:9", "table", b"", None)];
    let why = install(&folder.0, &pieces, &|_| {}, &never).unwrap_err();
    assert!(why.contains("another window"), "{why}");
}

#[test]
fn only_what_was_fetched_is_taken_away() {
    let folder = Folder::new("remove");
    for name in [
        kit::NETWORK,
        "model_data_Mark.npz.part",
        NOTICE,
        LOCK,
        "mine.txt",
    ] {
        std::fs::write(folder.0.join(name), "x").unwrap();
    }
    remove(&folder.0).unwrap();
    if kit::runs_here() {
        assert_eq!(folder.names(), ["mine.txt"]);
        std::fs::remove_file(folder.0.join("mine.txt")).unwrap();
        remove(&folder.0).unwrap();
        assert!(!folder.0.exists());
    }
}

#[test]
fn words_are_looked_at_before_they_are_sent() {
    assert_eq!(sentences("A person waves. \n They sit down."), 2);
    assert_eq!(sentences(" . ."), 0);
    let say = |words: &str| from_words(words, 4.0, 1, &|_| panic!("it was sent")).unwrap_err();
    assert!(say("  ").contains("what the body does"));
    assert!(say(&"A jump. ".repeat(7)).contains("6 sentences"));
}

#[test]
fn the_movement_is_found_in_what_the_space_made() {
    let file = |name: &str| serde_json::json!({ "path": format!("/tmp/{name}"), "url": "x" });
    let answer = serde_json::json!([
        file("a.mp4"),
        "<iframe>",
        file("b.bvh"),
        file("c.npz"),
        "4 s"
    ]);
    assert_eq!(movement_in(&answer).unwrap()["path"], "/tmp/b.bvh");
    for none in [serde_json::json!([file("a.mp4")]), serde_json::Value::Null] {
        assert!(movement_in(&none).is_err());
    }
}

/// As the Space answered on 28 December 2026, but for the length of it.
#[test]
fn the_space_is_asked_and_its_movement_fetched() {
    let folder = Folder::new("space");
    let bvh = b"HIERARCHY\nROOT Root\n".to_vec();
    let (files, _) = serve(vec![("/", bvh.clone())], Line::Breaks(9999));
    let file = |name: &str| serde_json::json!({ "path": format!("/tmp/{name}"), "url": null });
    let done = serde_json::json!({
        "msg": "process_completed",
        "success": true,
        "output": { "data": [file("a.mp4"), "<iframe>", file("b.bvh"), file("c.npz"), "4 s"] },
    });
    let said = format!(
        "data: {{\"msg\":\"estimation\",\"rank\":2}}\n\n\
         data: {{\"msg\":\"process_starts\"}}\n\ndata: {done}\n\n\
         data: {{\"msg\":\"close_stream\"}}\n\n"
    );
    let config = r#"{"dependencies":[{"id":3,"api_name":"other"},{"id":0,"api_name":"generate"}]}"#;
    let answers = vec![
        ("/config", config.as_bytes().to_vec()),
        ("/gradio_api/queue/join", br#"{"event_id":"1"}"#.to_vec()),
        (
            "/gradio_api/queue/data?session_hash=test",
            said.into_bytes(),
        ),
        ("/gradio_api/file=/tmp/b.bvh", bvh.clone()),
    ];
    let (at, _) = serve(answers, Line::Breaks(9999));
    let space = generate::Space::new(at.leak(), "test".into());
    let path = folder.0.join("a.bvh");
    let heard = Mutex::new(Vec::new());
    let say = |s| heard.lock().unwrap().push(s);
    ask(&space, serde_json::json!(["A person waves."]), &path, &say).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bvh);
    assert_eq!(heard.into_inner().unwrap(), ["asset-gen-queue|2"]);
    // One that is nowhere of that name.
    let space = generate::Space::new(files.leak(), "test".into());
    assert!(ask(&space, serde_json::json!([]), &path, &say_nothing).is_err());
}

fn say_nothing(_: String) {}

#[test]
fn what_is_given_up_is_not_heard_of_again() {
    let (tx, woken) = mpsc::channel();
    let tx = Mutex::new(tx);
    let mut maker = Maker::new(move || {
        let _ = tx.lock().unwrap().send(());
    });
    let made = Made::Body("a.bvh".into());
    let given = made.clone();
    maker.begin(move |say, _| {
        say("motion-moving".into());
        Ok(given)
    });
    assert!(maker.busy());
    let mut events = Vec::new();
    while maker.busy() {
        woken.recv_timeout(Duration::from_secs(20)).unwrap();
        events.extend(maker.poll());
    }
    let progress = Event::Progress("motion-moving".into());
    assert_eq!(events, [progress, Event::Done(Ok(made))]);

    // One that is stopped is told so, and what it still says goes nowhere.
    let (told, tells) = mpsc::channel();
    maker.begin(move |_, stop| {
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(5));
        }
        told.send(()).unwrap();
        Err("stopped".into())
    });
    maker.stop();
    tells.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(!maker.busy() && maker.poll().is_empty());

    // And one that falls over is not waited for for ever.
    maker.begin(|_, _| panic!("on purpose"));
    let start = Instant::now();
    let mut events = Vec::new();
    while events.is_empty() && start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(5));
        events = maker.poll();
    }
    assert!(matches!(&events[..], [Event::Done(Err(_))]), "{events:?}");
}

#[test]
fn an_assistant_asks_again_for_what_takes_long() {
    let order = |params| order_of(&params);
    let words = order(serde_json::json!({ "prompt": "A person jumps.", "seconds": 3 })).unwrap();
    assert_eq!(
        words,
        Order::Words {
            words: "A person jumps.".into(),
            seconds: 3.0,
            seed: 42
        }
    );
    assert!(order(serde_json::json!({})).is_err());
    assert!(order(serde_json::json!({ "prompt": "a", "voice": "b.wav" })).is_err());

    let (go, wait) = mpsc::channel::<()>();
    let short = Duration::from_millis(50);
    let first = answer(&words, short, move |_, say| {
        say("asset-gen-queue|3".into());
        wait.recv().unwrap();
        Ok(Made::Body("jump.bvh".into()))
    });
    let first = first.unwrap();
    assert!(first["path"].is_null() && first["next"].as_str().unwrap().contains("again"));
    go.send(()).unwrap();
    // The same, not begun a second time.
    let long = Duration::from_secs(20);
    let second = answer(&words, long, |_, _| panic!("begun again")).unwrap();
    assert_eq!(second["path"], "jump.bvh");
    // It was given, and the next one is made anew; what goes wrong is said.
    let third = answer(&words, long, |_, _| Err("no luck".into()));
    assert_eq!(third.unwrap_err(), "no luck");
    let fourth = answer(&words, long, |_, _| panic!("on purpose"));
    assert!(fourth.unwrap_err().contains("unexpectedly"));
}
