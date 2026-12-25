//! A question put to a service over the web, and its answer read as it is
//! written.

use std::cell::RefCell;
use std::io::{BufRead, Read};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::Ear;
use crate::claude::Event;

/// Why an answer did not come, or not whole.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Failed {
    /// The person stopped it.
    Stopped,
    /// Nobody answered, or the line went down.
    Down(String),
    /// The service is busy: the same question may well be answered in a
    /// while, after this long when it says so.
    Busy(String, Option<Duration>),
    /// It does not take what it was sent.
    Refused(String),
    /// The model will not answer this.
    Declined(String),
    Other(String),
}

/// The most of an answer that is read: past any there is.
const MOST: u64 = 64 * 1024 * 1024;

/// One question under way: who listens, and what of its answer was shown.
pub(crate) struct Wire<'a> {
    name: &'a str,
    ear: &'a Ear,
    say: &'a dyn Fn(Event),
    shown: RefCell<String>,
}

/// What comes back, a line at a time; none at its end.
type Lines<'a> = &'a mut dyn FnMut() -> Result<Option<String>, Failed>;
/// Takes a piece of the answer; true when it was the last.
type Take<'a> = &'a mut dyn FnMut(&Value) -> Result<bool, Failed>;

impl<'a> Wire<'a> {
    pub fn new(name: &'a str, ear: &'a Ear, say: &'a dyn Fn(Event)) -> Self {
        Self {
            name,
            ear,
            say,
            shown: RefCell::default(),
        }
    }

    /// What of the answer the person has seen.
    pub fn shown(&self) -> String {
        self.shown.borrow().clone()
    }

    /// Shows the next words of the answer.
    pub fn words(&self, words: &str) {
        if !words.is_empty() {
            self.shown.borrow_mut().push_str(words);
            (self.say)(Event::TextPart(words.to_string()));
        }
    }

    /// Shows more of what it is thinking.
    pub fn thought(&self, words: &str) {
        if !words.is_empty() {
            (self.say)(Event::Thinking(words.to_string()));
        }
    }

    /// Shows that it has begun to write a call of this tool.
    pub fn calling(&self, name: &str) {
        (self.say)(Event::Calling(name.to_string()));
    }

    /// Sets what comes next off from what was said before it.
    pub fn new_paragraph(&self) {
        let open = !self.shown.borrow().is_empty() && !self.shown.borrow().ends_with("\n\n");
        if open {
            self.words("\n\n");
        }
    }

    /// Puts a question, and hands the answer to `take` piece by piece;
    /// whether it came to its end.
    pub fn ask(
        &self,
        url: &str,
        headers: &[(&'static str, String)],
        question: &Value,
        take: Take,
    ) -> Result<bool, Failed> {
        let heard = send(url, headers, question);
        let next = || loop {
            if self.ear.stopped() {
                return Err(Failed::Stopped);
            }
            match heard.recv_timeout(Duration::from_millis(50)) {
                Ok(heard) => return Ok(heard),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(Heard::End(None)),
            }
        };
        let down = |why: String| Failed::Down(format!("{}: {why}", self.name));
        let (status, wait) = match next()? {
            Heard::Begun(status, wait) => (status, wait),
            Heard::End(Some(why)) => return Err(down(why)),
            Heard::End(None) | Heard::Line(_) => return Err(down("no answer came".into())),
        };
        let mut lines = || match next()? {
            Heard::Line(line) => Ok(Some(line)),
            Heard::End(None) => Ok(None),
            Heard::End(Some(why)) => Err(down(format!("the answer broke off: {why}"))),
            Heard::Begun(..) => Ok(Some(String::new())),
        };
        if !(200..300).contains(&status) {
            let mut said = String::new();
            while let Some(line) = lines()? {
                said.push_str(&line);
                if said.len() > 64 * 1024 {
                    break;
                }
            }
            return Err(refusal(self.name, status, &said, wait));
        }
        let whole = self.read(&mut lines, take)?;
        // Read to its last byte, the connection can carry the next question:
        // a step of a task comes seconds after the one before it.
        let until = Instant::now() + Duration::from_millis(250);
        while whole && Instant::now() < until {
            match heard.recv_timeout(Duration::from_millis(50)) {
                Ok(Heard::End(_)) | Err(RecvTimeoutError::Disconnected) => break,
                _ => {}
            }
        }
        Ok(whole)
    }

    /// Reads an answer: the data of server-sent events, a line of JSON each,
    /// or, from a server that does not write as it goes, one piece of JSON.
    pub fn read(&self, lines: Lines, take: Take) -> Result<bool, Failed> {
        let mut held = String::new();
        let mut events = false;
        while let Some(line) = lines()? {
            if self.ear.stopped() {
                return Err(Failed::Stopped);
            }
            let line = line.trim_end();
            let data = match line.strip_prefix("data:") {
                Some(data) => {
                    events = true;
                    data.trim()
                }
                // An event's name or number, a sign of life, or its end.
                None if events => {
                    if line.is_empty() {
                        held.clear();
                    }
                    continue;
                }
                None if [":", "event:", "id:", "retry:"]
                    .iter()
                    .any(|s| line.starts_with(s)) =>
                {
                    continue
                }
                None => line,
            };
            if data == "[DONE]" {
                return Ok(true);
            }
            held.push_str(data);
            held.push('\n');
            // Whole once it can be read; tried only where it may be: written
            // over many lines, one at the edge ends it.
            if !events && !data.starts_with(['{', '}', '[', ']']) {
                continue;
            }
            let Ok(piece) = serde_json::from_str::<Value>(&held) else {
                continue;
            };
            held.clear();
            let pieces = match piece {
                Value::Array(pieces) => pieces,
                piece => vec![piece],
            };
            for piece in &pieces {
                if let Some(failed) = complaint(self.name, piece) {
                    return Err(failed);
                }
                if take(piece)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

/// An error a service tells in the middle of its answer.
fn complaint(name: &str, piece: &Value) -> Option<Failed> {
    let error = piece.get("error").filter(|e| !e.is_null())?;
    let why = error.as_str().or_else(|| error["message"].as_str());
    let why = format!("{name}: {}", why.unwrap_or("it went wrong there"));
    let busy = ["type", "status", "code"].iter().any(|key| {
        let said = error[*key].as_str().unwrap_or("").to_lowercase();
        let words = [
            "overloaded",
            "api_error",
            "server_error",
            "rate_limit",
            "timeout",
        ];
        words.iter().any(|w| said.contains(w)) || ["unavailable", "internal"].contains(&&*said)
    });
    Some(match busy || error["code"].as_u64().is_some_and(passes) {
        true => Failed::Busy(why, None),
        false => Failed::Other(why),
    })
}

/// Whether a status is one that goes by: too many questions at once, or
/// something the matter at the service's end.
fn passes(status: u64) -> bool {
    matches!(status, 408 | 409 | 425 | 429 | 500..=599)
}

/// What a status other than success is taken for.
fn refusal(name: &str, status: u16, said: &str, wait: Option<Duration>) -> Failed {
    let why = error_text(name, status, said);
    let low = said.to_lowercase();
    // Out of money, not of breath: asking again changes nothing.
    let spent = ["insufficient_quota", "billing", "credit balance"];
    let spent = spent.iter().any(|w| low.contains(w));
    match status {
        400 | 413 | 415 | 422 => Failed::Refused(why),
        s if passes(s.into()) && !spent => Failed::Busy(why, wait.or_else(|| told_to_wait(said))),
        _ => Failed::Other(why),
    }
}

/// The wait Google tells in the body of its refusal: `"retryDelay": "7s"`.
fn told_to_wait(said: &str) -> Option<Duration> {
    let (_, rest) = said.split_once("\"retryDelay\"")?;
    let seconds: String = rest
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    Duration::try_from_secs_f64(seconds.parse().ok()?).ok()
}

/// What a service says is wrong, out of the JSON it says it in.
pub(super) fn error_text(name: &str, status: u16, said: &str) -> String {
    let told = serde_json::from_str::<Value>(said).ok().and_then(|value| {
        // Google's comes in a list when a stream was asked for.
        let value = value.get(0).cloned().unwrap_or(value);
        let error = &value["error"];
        let places = [
            &error["message"],
            error,
            &value["message"],
            &value["detail"],
        ];
        let told = places.iter().find_map(|v| v.as_str());
        told.map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
    });
    let told = told.unwrap_or_else(|| said.trim().chars().take(240).collect());
    match told.is_empty() {
        true => format!("{name}: HTTP {status}"),
        false => format!("{name} (HTTP {status}): {told}"),
    }
}

/// What the thread that asks hears.
enum Heard {
    /// The status, and how long the service asks to be left alone for.
    Begun(u16, Option<Duration>),
    Line(String),
    /// The end, and why it came before its time.
    End(Option<String>),
}

/// Sends the question from a thread of its own, so that an answer can be
/// stopped while the service says nothing: one that thinks can be silent for
/// minutes.
fn send(url: &str, headers: &[(&'static str, String)], question: &Value) -> Receiver<Heard> {
    let (tx, heard) = mpsc::channel();
    let (url, headers, body) = (url.to_string(), headers.to_vec(), question.to_string());
    std::thread::spawn(move || {
        let reply = match crate::http::post_for_stream(&url, &headers, body.as_bytes()) {
            Ok(reply) => reply,
            Err(why) => {
                let _ = tx.send(Heard::End(Some(why)));
                return;
            }
        };
        let wait = reply.retry_after.map(Duration::from_secs);
        let _ = tx.send(Heard::Begun(reply.status, wait));
        let mut reader = std::io::BufReader::new(reply.body.take(MOST));
        let mut line = Vec::new();
        loop {
            line.clear();
            let more = match reader.read_until(b'\n', &mut line) {
                Ok(0) => Heard::End(None),
                Ok(_) => Heard::Line(String::from_utf8_lossy(&line).into_owned()),
                Err(why) => Heard::End(Some(why.to_string())),
            };
            let end = matches!(more, Heard::End(_));
            if tx.send(more).is_err() || end {
                return;
            }
        }
    });
    heard
}
