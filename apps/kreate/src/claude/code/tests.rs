//! Claude Code, played by this very program: started again by a small script
//! that stands where Claude Code would, it does what the words it is given say
//! ([`plays_claude_code`]).

use super::*;

/// Set where this program is started to play Claude Code: the folder it
/// leaves its traces in.
const PLAYS: &str = "KREATE_PLAYS_CLAUDE_CODE";

/// A folder with the script in it that starts the player.
struct Stage {
    folder: PathBuf,
}

impl Stage {
    fn new(name: &str) -> Self {
        let folder = format!("kreate-claude-code-{}-{name}", std::process::id());
        let folder = std::env::temp_dir().join(folder);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let stage = Self { folder };
        let player = std::env::current_exe().unwrap();
        let (player, folder) = (player.display(), stage.folder.display());
        let play = "--exact claude::code::tests::plays_claude_code --nocapture --test-threads=1";
        let help = "--input-format --include-partial-messages --replay-user-messages --settings";
        let script = if cfg!(windows) {
            format!(
                "@echo off\r\n\
                 if \"%~1\"==\"--help\" goto help\r\n\
                 if \"%~1\"==\"--thinking-display\" goto thoughts\r\n\
                 set {PLAYS}={folder}\r\n\
                 \"{player}\" {play}\r\n\
                 exit /b\r\n\
                 :help\r\n\
                 echo {help}\r\n\
                 exit /b 0\r\n\
                 :thoughts\r\n\
                 echo Allowed choices are summarized. 1>&2\r\n\
                 exit /b 1\r\n"
            )
        } else {
            format!(
                "#!/bin/sh\n\
                 case \"$1\" in\n\
                 --help) echo '{help}'; exit 0;;\n\
                 --thinking-display) echo 'Allowed choices are summarized.' >&2; exit 1;;\n\
                 esac\n\
                 {PLAYS}='{folder}' exec '{player}' {play}\n"
            )
        };
        std::fs::write(stage.tool(), script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(stage.tool(), mode).unwrap();
        }
        stage
    }

    fn tool(&self) -> PathBuf {
        let name = if cfg!(windows) {
            "claude.cmd"
        } else {
            "claude"
        };
        self.folder.join(name)
    }

    fn settings(&self) -> Settings {
        Settings {
            tool: self.tool(),
            connector: self.folder.join("kreate-mcp"),
            folder: None,
            model: None,
            effort: None,
            keys: Vec::new(),
        }
    }

    fn start(&self) -> Code {
        let patience = Patience {
            idle: Duration::from_secs(60),
            next: Duration::from_millis(600),
            stop: Duration::from_millis(600),
        };
        self.start_with(patience)
    }

    fn start_with(&self, patience: Patience) -> Code {
        Code::start_with(self.settings(), None, Arc::new(|| {}), patience)
    }

    /// Whether the player leaves this trace within a while.
    fn sees(&self, trace: &str, within: Duration) -> bool {
        let until = Instant::now() + within;
        while Instant::now() < until {
            if self.folder.join(trace).exists() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

const LONG: Duration = Duration::from_secs(30);

fn said(words: &str) -> Said {
    Said::new(words, &[])
}

/// What it says up to the first thing that is `like` this one.
fn until(code: &Code, like: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut heard = Vec::new();
    loop {
        let event = code.events().recv_timeout(LONG);
        heard.push(event.unwrap_or_else(|_| panic!("nothing more after {heard:?}")));
        if heard.last().is_some_and(&like) {
            return heard;
        }
    }
}

/// The rest of its answer.
fn answer(code: &Code) -> Vec<Event> {
    until(code, |event| matches!(event, Event::Done(_)))
}

/// The words in what it said.
fn words(heard: &[Event]) -> Vec<&str> {
    let words = heard.iter().filter_map(|event| match event {
        Event::TextPart(words) => Some(&**words),
        _ => None,
    });
    words.collect()
}

fn speaks(event: &Event) -> bool {
    matches!(event, Event::TextPart(_))
}

fn took(heard: &[Event]) -> (u64, u64, f64) {
    let usage = heard.iter().filter_map(|event| match event {
        Event::Usage {
            input,
            output,
            cost,
        } => Some((*input, *output, cost.unwrap_or(0.0))),
        _ => None,
    });
    let usage: Vec<_> = usage.collect();
    assert_eq!(usage.len(), 1, "told once: {heard:?}");
    usage[0]
}

#[test]
fn one_program_answers_message_after_message() {
    let stage = Stage::new("again");
    let code = stage.start();
    assert!(code.ask(&said("hello")));
    let first = answer(&code);
    assert_eq!(first[0], Event::Session("s-1".into()));
    assert_eq!(first.last(), Some(&Event::Done(None)));
    assert!(code.is(&stage.settings()));
    assert!(code.ask(&said("hello again")));
    let second = answer(&code);
    // It says who it is in its answers.
    assert_eq!(words(&first), words(&second));
    assert!(words(&first)[0].starts_with("Fine, by "));
    // What each took, and not what they have together.
    for heard in [first, second] {
        let (read, written, cost) = took(&heard);
        assert_eq!((read, written), (10, 5));
        assert!((cost - 0.01).abs() < 1e-9, "{cost}");
    }
    let other = Settings {
        model: Some("opus".into()),
        ..stage.settings()
    };
    assert!(
        !code.is(&other),
        "asked for another model it is another one"
    );
    assert!(!stage.sees("gone", Duration::ZERO));
    drop(code);
    assert!(stage.sees("gone", LONG), "let go, it goes by itself");
}

#[test]
fn what_is_said_meanwhile_goes_into_the_answer() {
    let stage = Stage::new("meanwhile");
    let code = stage.start();
    assert!(!code.add(&said("nobody asked yet")));
    assert!(code.ask(&said("wait for me")));
    until(&code, |event| matches!(event, Event::Tool { .. }));
    assert!(code.add(&said("taller")));
    let rest = answer(&code);
    assert_eq!(words(&rest), ["and taller"]);
    assert_eq!(took(&rest).0, 10, "one answer");
    assert_eq!(rest.last(), Some(&Event::Done(None)));
    assert_eq!(code.unheard(), None);
}

#[test]
fn what_is_said_at_the_last_words_is_answered_right_after() {
    let stage = Stage::new("late");
    let code = stage.start();
    assert!(code.ask(&said("too late")));
    until(&code, speaks);
    assert!(code.add(&said("and red")));
    let rest = answer(&code);
    // One end, after the second answer; what both took.
    assert!(words(&rest)[0].starts_with("Fine, by "), "{rest:?}");
    assert_eq!((took(&rest).0, took(&rest).1), (20, 10));
    assert_eq!(rest.last(), Some(&Event::Done(None)));

    // One that never comes back to it is not waited for forever, and the
    // words are not lost.
    assert!(code.ask(&said("lost words")));
    until(&code, speaks);
    assert!(code.add(&said("and blue")));
    assert_eq!(answer(&code).last(), Some(&Event::Done(None)));
    assert_eq!(code.unheard(), Some(said("and blue")));
}

#[test]
fn an_answer_is_stopped_and_the_program_stays() {
    let stage = Stage::new("stop");
    let code = stage.start();
    assert!(code.ask(&said("hang on")));
    let by = |heard: &[Event]| words(heard)[0].rsplit(' ').next().map(str::to_string);
    let first = by(&until(&code, speaks));
    code.stop();
    assert!(!code.add(&said("more")), "it is not to go on");
    let end = answer(&code);
    assert_eq!(end.last(), Some(&Event::Done(Some("stopped".into()))));
    assert!(words(&end).is_empty(), "nothing more of it: {end:?}");
    assert!(code.is(&stage.settings()));
    assert!(code.ask(&said("hello")));
    let next = answer(&code);
    assert_eq!(by(&next), first);
    assert_eq!(next.last(), Some(&Event::Done(None)));
}

#[test]
fn one_that_does_not_stop_is_ended() {
    let stage = Stage::new("deaf");
    let code = stage.start();
    assert!(code.ask(&said("deaf")));
    until(&code, speaks);
    code.stop();
    let end = answer(&code);
    assert_eq!(end.last(), Some(&Event::Done(Some("stopped".into()))));
    assert!(!code.is(&stage.settings()));
    assert!(!code.ask(&said("hello")), "nobody there");

    // With something said that it has not taken up it is ended right away: it
    // would begin to answer that.
    let code = stage.start();
    assert!(code.ask(&said("deaf")));
    until(&code, speaks);
    assert!(code.add(&said("and blue")));
    code.stop();
    assert_eq!(answer(&code), [Event::Done(Some("stopped".into()))]);
    assert_eq!(code.unheard(), Some(said("and blue")));
    // Ended for good, the player with the script that started it: a second or
    // two later it would have left a trace.
    assert!(!stage.sees("deaf", Duration::from_secs(4)));
}

#[test]
fn let_go_in_the_middle_of_an_answer_it_is_ended() {
    let stage = Stage::new("dropped");
    let code = stage.start();
    assert!(code.ask(&said("deaf")));
    until(&code, speaks);
    drop(code);
    assert!(!stage.sees("deaf", Duration::from_secs(4)));
}

#[test]
fn it_goes_when_nobody_says_anything_for_a_while() {
    let stage = Stage::new("idle");
    let code = stage.start_with(Patience {
        idle: Duration::from_millis(700),
        ..Patience::default()
    });
    assert!(code.ask(&said("hello")));
    assert_eq!(answer(&code).last(), Some(&Event::Done(None)));
    assert!(stage.sees("gone", LONG));
    assert!(!code.is(&stage.settings()));
    assert!(!code.ask(&said("hello")));
}

#[test]
fn one_that_ends_says_why() {
    let stage = Stage::new("dies");
    let code = stage.start();
    assert!(code.ask(&said("die")));
    let why = "Error: something it needs is not there".to_string();
    assert_eq!(answer(&code).last(), Some(&Event::Done(Some(why))));
    assert_eq!(code.unheard(), None, "asked again, it goes along once");
    let missing = Settings {
        tool: stage.folder.join("not-there"),
        ..stage.settings()
    };
    let code = Code::start(missing, None, Arc::new(|| {}));
    // It may have found out before it was asked.
    if code.ask(&said("hello")) {
        let end = answer(&code);
        let Some(Event::Done(Some(why))) = end.last() else {
            panic!("{end:?}");
        };
        assert!(why.starts_with("cannot start Claude Code"), "{why}");
    }
}

#[test]
fn it_is_started_with_what_its_version_knows() {
    let settings = Settings {
        tool: "claude".into(),
        connector: r"C:\Kreate\kreate-mcp.exe".into(),
        folder: None,
        model: Some("opus".into()),
        effort: Some("max".into()),
        keys: Vec::new(),
    };
    let memory = || Some("~/.claude/projects/K/memory/**".to_string());
    let all = arguments(&settings, Some("s-1"), memory(), &|_| true);
    let value = |all: &[String], option: &str| {
        let at = all.iter().position(|a| a == option);
        at.map(|at| all[at + 1].clone())
    };
    let config = value(&all, "--mcp-config").expect("a connector");
    let config: Value = serde_json::from_str(&config).unwrap();
    let kreate = &config["mcpServers"]["kreate"];
    assert_eq!(kreate["command"], r"C:\Kreate\kreate-mcp.exe");
    // Of several windows this one.
    let window = std::process::id().to_string();
    assert_eq!(kreate["env"]["KREATE_BRIDGE_PID"], window);
    assert_eq!(value(&all, "--resume").as_deref(), Some("s-1"));
    assert_eq!(value(&all, "--model").as_deref(), Some("opus"));
    assert_eq!(value(&all, "--effort").as_deref(), Some("max"));
    assert_eq!(value(&all, THOUGHTS).as_deref(), Some("summarized"));
    assert_eq!(
        value(&all, "--input-format").as_deref(),
        Some("stream-json")
    );
    let hooks = value(&all, "--settings").expect("settings");
    assert_eq!(hooks, r#"{"disableAllHooks":true}"#);
    let told = value(&all, "--append-system-prompt").expect("told of Kreate");
    assert!(told.contains(MEMORY_PROMPT));
    // npm's batch files take no argument of several lines.
    assert!(all.iter().all(|a| !a.contains(['\n', '\r'])));

    let bare = arguments(&settings, None, None, &|_| false);
    for option in ["--resume", "--effort", "--settings", THOUGHTS, ECHO] {
        assert!(!bare.iter().any(|a| a == option), "{option}");
    }
    let told = value(&bare, "--append-system-prompt").expect("told of Kreate");
    assert!(!told.contains(MEMORY_PROMPT));
    assert_eq!(value(&bare, "--tools").as_deref(), Some(""));
}

#[test]
fn every_message_has_a_number_of_its_own() {
    let ids: std::collections::HashSet<String> = (0..200).map(|_| new_id()).collect();
    assert_eq!(ids.len(), 200);
    for id in ids {
        let parts: Vec<usize> = id.split('-').map(str::len).collect();
        assert_eq!(parts, [8, 4, 4, 4, 12], "{id}");
        assert_eq!(&id[14..15], "4", "{id}");
    }
}

/// Not a test of anything: the other end of those above, where this program
/// is started to be it. Run with the rest it is over at once.
#[test]
fn plays_claude_code() {
    let Some(folder) = std::env::var_os(PLAYS).map(PathBuf::from) else {
        return;
    };
    let me = std::process::id();
    let say = |what: Value| println!("{what}");
    let speak = |words: String| {
        let delta = json!({ "type": "text_delta", "text": words });
        let event = json!({ "type": "content_block_delta", "delta": delta });
        say(json!({ "type": "stream_event", "event": event }));
    };
    let begin = |message: &Value| {
        // It says other things by the way, too.
        say(json!({ "type": "system", "subtype": "status", "session_id": "s-1" }));
        say(json!({ "type": "system", "subtype": "init", "session_id": "s-1" }));
        say(json!({ "type": "user", "isReplay": true, "uuid": message["uuid"] }));
    };
    let mut turns = 0;
    let mut end = |failed: bool| {
        turns += 1;
        say(json!({
            "type": "result",
            "subtype": if failed { "error_during_execution" } else { "success" },
            "is_error": failed,
            "session_id": "s-1",
            "total_cost_usd": 0.01 * f64::from(turns),
            "usage": { "input_tokens": 10, "output_tokens": 5 },
        }));
    };
    let mut lines = std::io::stdin().lines();
    let mut listen = || -> Option<Value> {
        let line = lines.next()?.ok()?;
        Some(serde_json::from_str(&line).expect("a line of JSON"))
    };
    let asked = |message: &Value| {
        let words = message["message"]["content"][0]["text"].as_str();
        words.unwrap_or("").to_string()
    };
    println!();
    let mut next = None;
    while let Some(message) = next.take().or_else(&mut listen) {
        if message["type"] != "user" {
            continue;
        }
        let words = asked(&message);
        begin(&message);
        if words.starts_with("wait") {
            let call = json!({ "type": "tool_use", "name": "mcp__kreate__undo", "input": {} });
            say(json!({ "type": "assistant", "message": { "content": [call] } }));
            let more = listen().expect("more");
            say(json!({ "type": "user", "isReplay": true, "uuid": more["uuid"] }));
            speak(format!("and {}", asked(&more)));
        } else if words.starts_with("too late") {
            speak("Done.".into());
            next = listen();
        } else if words.starts_with("lost") {
            speak("Done.".into());
            listen();
        } else if words.starts_with("hang") {
            speak(format!("Working, by {me}"));
            let stop = listen().expect("to be stopped");
            assert_eq!(stop["request"]["subtype"], "interrupt");
            say(json!({ "type": "control_response" }));
            speak("not to be heard".into());
            end(true);
            continue;
        } else if words.starts_with("deaf") {
            speak("What?".into());
            std::thread::sleep(Duration::from_secs(3));
            std::fs::write(folder.join("deaf"), "").unwrap();
        } else if words.starts_with("die") {
            eprintln!("Warning: this is not it\nError: something it needs is not there");
            std::process::exit(3);
        } else {
            speak(format!("Fine, by {me}"));
        }
        end(false);
    }
    std::fs::write(folder.join("gone"), "").unwrap();
}
