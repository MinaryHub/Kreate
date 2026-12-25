//! A conversation Kreate runs itself.
//!
//! Claude Code and the other assistants' programs hold the conversation and
//! call Kreate's tools on their own. With an API key, or a model on this
//! computer, there is only a service behind an address. So here Kreate keeps
//! the conversation, tells the model of the connector's tools, runs those it
//! asks for and gives back what came of them, round after round until it
//! answers in words. How a service writes all that down is its [`Service`]'s
//! business; what is the same for every one of them is here.
//!
//! # While it works
//!
//! The person can stop an answer at any moment, and say more in the middle of
//! one: it goes along with what the tools gave ([`Ear`]), so that a long task
//! is steered without being begun again.

use std::cell::Cell;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::attach::Said;
use crate::claude::Event;

mod hands;
mod history;
#[cfg(test)]
pub(crate) mod tests;
mod wire;

pub(crate) use hands::Tool;
use hands::{greet, Connector, Given, Hands};
pub(crate) use history::PICTURES;
pub(crate) use wire::{Failed, Wire};

/// How long is waited before a service that was busy is asked again.
const WAITS: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(12),
];
/// The longest it may ask for: past it the person hears of it instead.
const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// What a call that the person stopped before it ran is answered with: every
/// call must be, or the service refuses the conversation from then on.
const STOPPED_CALL: &str = "not run: the person stopped the answer";
/// What an answer that was stopped ends with, for the model to know why.
const STOPPED: &str = "[The person stopped this answer here.]";

/// What reaches an answer while it is being written: that it is to stop, and
/// what else the person says.
#[derive(Default)]
pub struct Ear {
    stopped: AtomicBool,
    said: Mutex<Waiting>,
}

#[derive(Default)]
struct Waiting {
    said: Option<Said>,
    /// The answer is over: what is said now belongs to the next one.
    over: bool,
}

impl Ear {
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    pub(crate) fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Something more from the person, taken up at the next step; handed back
    /// when the answer is already over.
    pub fn say(&self, more: Said) -> Result<(), Said> {
        let mut waiting = lock(&self.said);
        if waiting.over {
            return Err(more);
        }
        waiting.said = Some(match waiting.said.take() {
            Some(before) => before.and(more),
            None => more,
        });
        Ok(())
    }

    /// What was said since the last time. With nothing left `to_do` and
    /// nothing said, the answer is over from here on.
    fn heard(&self, to_do: bool) -> Option<Said> {
        let mut waiting = lock(&self.said);
        waiting.over |= !to_do && waiting.said.is_none();
        waiting.said.take()
    }

    /// Ends the answer, and gives what was said and not taken up.
    pub fn close(&self) -> Option<Said> {
        let mut waiting = lock(&self.said);
        waiting.over = true;
        waiting.said.take()
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A tool the model asks for. Its input is an error when it did not come
/// whole: what to tell the model then.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Call {
    pub id: String,
    pub name: String,
    pub input: Result<Value, String>,
}

impl Call {
    /// What to tell a model whose call was cut off at the length limit.
    pub const CUT_OFF: &'static str =
        "not run: the call was cut off at the length limit; send it again in smaller parts";

    /// A call whose arguments came as a string of JSON, as most write them.
    pub fn written(id: String, name: String, arguments: &str, cut_off: bool) -> Self {
        let input = match arguments.trim() {
            "" if !cut_off => Ok(json!({})),
            text => serde_json::from_str(text).map_err(|e| match cut_off {
                true => Self::CUT_OFF.to_string(),
                false => format!("not run: its arguments are not JSON ({e}); send the call again"),
            }),
        };
        Self { id, name, input }
    }
}

/// A call, and what came of it.
pub(crate) struct Done {
    pub call: Call,
    pub words: String,
    /// Its pictures: PNG, as base64.
    pub pictures: Vec<String>,
    pub failed: bool,
}

/// One answer of the model.
#[derive(Default)]
pub(crate) struct Answer {
    /// What it adds to the conversation, as the service wants it back.
    pub messages: Vec<Value>,
    pub calls: Vec<Call>,
    /// The tokens it read and wrote.
    pub read: u64,
    pub written: u64,
}

/// A service a conversation is held with: how it writes things down.
pub(crate) trait Service {
    /// Its name, as the person knows it.
    fn name(&self) -> &str;
    /// What tells this model from others, for what is learned of it.
    fn id(&self) -> String;
    /// The person's words as a message of the conversation.
    fn asked(&self, said: &Said) -> Value;
    /// Asks for the answer to `talk` and reads it as it comes. Without
    /// `tools` it can only be words.
    fn answer(&self, talk: &[Value], tools: bool, wire: &Wire) -> Result<Answer, Failed>;
    /// What came of the calls, and what the person said meanwhile.
    fn results(&self, done: &[Done], said: Option<&Said>) -> Vec<Value>;
    /// Words of the assistant's own, as a message.
    fn spoken(&self, words: &str) -> Value;

    /// Whether a conversation that begins with this message is one it can go
    /// on with: the same assistant may be asked in another way than before.
    fn reads(&self, _first: &Value) -> bool {
        true
    }

    /// Whether the model can look at a picture a tool gives.
    fn sees(&self) -> bool {
        true
    }
    /// How long a conversation may grow, and to what a longer one is
    /// shortened, in characters.
    fn room(&self) -> (usize, usize) {
        (160_000, 80_000)
    }
    /// The most of one tool's answer it is handed, in characters.
    fn result_room(&self) -> usize {
        24_000
    }
    /// After so many rounds of calls it is to answer with what it has.
    fn rounds(&self) -> usize {
        50
    }
    /// How often the same call may come in a row before it is taken to have
    /// lost its way.
    fn patience(&self) -> usize {
        usize::MAX
    }
}

/// Models found not to take a tool's picture, so that they are not sent the
/// next one either.
static BLIND: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Starts the connector, makes the service of what it says and of its tools,
/// and answers `said`; ends with [`Event::Done`].
pub(crate) fn hold(
    connector: &Path,
    service: impl FnOnce(String, &[Tool]) -> Box<dyn Service>,
    talk: &Mutex<Vec<Value>>,
    said: &Said,
    ear: &Ear,
    say: &dyn Fn(Event),
) {
    let begun = Connector::start(connector).and_then(|mut hands| {
        let (told, tools) = greet(&mut hands, ear)?;
        Ok((hands, service(told, &tools)))
    });
    match begun {
        Ok((mut hands, service)) => turn(&*service, &mut hands, talk, said, ear, say),
        Err(why) => say(Event::Done(Some(why))),
    }
}

/// Answers one thing the person said, telling what happens on `say` and
/// ending with [`Event::Done`]. `talk` is the conversation so far, and grows.
fn turn(
    service: &dyn Service,
    hands: &mut dyn Hands,
    talk: &Mutex<Vec<Value>>,
    said: &Said,
    ear: &Ear,
    say: &dyn Fn(Event),
) {
    {
        let mut talk = lock(talk);
        if talk.first().is_some_and(|first| !service.reads(first)) {
            talk.clear();
        }
    }
    let end = converse(service, hands, talk, said, ear, say).err();
    // A question that was never answered, the line down or the key refused, is
    // asked again by the person; kept, it went along twice.
    if end.as_deref().is_some_and(|why| why != "stopped") {
        let mut talk = lock(talk);
        if talk.last().is_some_and(history::is_question) {
            talk.pop();
        }
    }
    say(Event::Done(end));
}

fn converse(
    service: &dyn Service,
    hands: &mut dyn Hands,
    talk: &Mutex<Vec<Value>>,
    said: &Said,
    ear: &Ear,
    say: &dyn Fn(Event),
) -> Result<(), String> {
    let shown = Cell::new(false);
    let say = |event: Event| {
        let by_the_way = matches!(
            event,
            Event::Usage { .. } | Event::Thinking(_) | Event::Calling(_)
        );
        shown.set(shown.get() || !by_the_way);
        say(event);
    };
    lock(talk).push(service.asked(said));
    let (mut input, mut output) = (0, 0);
    let (mut round, mut same) = (0, 0);
    let mut last_call = None;
    loop {
        let tools = round < service.rounds() && same < service.patience();
        let answer = answered(service, talk, tools, ear, &say)?;
        input += answer.read;
        output += answer.written;
        if input + output > 0 {
            say(Event::Usage {
                input,
                output,
                cost: None,
            });
        }
        lock(talk).extend(answer.messages);
        let mut done = Vec::new();
        for call in answer.calls {
            let this = (call.name.clone(), call.input.clone());
            same = match last_call.as_ref() == Some(&this) {
                true => same + 1,
                false => 1,
            };
            last_call = Some(this);
            done.push(run(service, hands, call, ear, &say));
        }
        let more = ear.heard(!done.is_empty());
        if done.is_empty() && more.is_none() {
            return match shown.get() {
                true => Ok(()),
                false => Err(format!("{} gave no answer; ask again", service.name())),
            };
        }
        if more.is_some() {
            (round, same) = (0, 0);
        }
        let results = service.results(&done, more.as_ref());
        lock(talk).extend(results);
        if ear.stopped() {
            return Err("stopped".into());
        }
        round += 1;
    }
}

/// The next answer, asked for again when the service was busy or the line
/// went down before a word of it was shown.
fn answered(
    service: &dyn Service,
    talk: &Mutex<Vec<Value>>,
    tools: bool,
    ear: &Ear,
    say: &dyn Fn(Event),
) -> Result<Answer, String> {
    let mut waits = WAITS.iter();
    let mut without_pictures = false;
    loop {
        let so_far = {
            let mut talk = lock(talk);
            let (most, kept) = service.room();
            history::shorten(&mut talk, most, kept);
            talk.clone()
        };
        let wire = Wire::new(service.name(), ear, say);
        let failed = match service.answer(&so_far, tools, &wire) {
            Ok(answer) => {
                if without_pictures {
                    let mut blind = lock(&BLIND);
                    blind.get_or_insert_with(HashSet::new).insert(service.id());
                }
                return Ok(answer);
            }
            Err(_) if ear.stopped() => Failed::Stopped,
            Err(Failed::Down(why)) => Failed::Busy(why, None),
            Err(failed) => failed,
        };
        let shown = wire.shown();
        match failed {
            Failed::Stopped => {
                // Kept with what had been said, for "no, the other one" to
                // mean something to the model.
                let words = format!("{shown}\n\n{STOPPED}");
                lock(talk).push(service.spoken(words.trim()));
                return Err("stopped".into());
            }
            Failed::Busy(why, asked) if shown.is_empty() => {
                let Some(mine) = waits.next() else {
                    return Err(why);
                };
                let wait = asked.unwrap_or(*mine);
                if wait > LONGEST_WAIT {
                    return Err(format!("{why} (try again in {} s)", wait.as_secs()));
                }
                rest(wait, ear);
            }
            // Asked again without the pictures the tools gave: they may be
            // what it does not take.
            Failed::Refused(_) if history::forget_pictures(&mut lock(talk)) => {
                without_pictures = true;
            }
            Failed::Declined(why) => {
                // What it will not answer it would find again at every step.
                let mut talk = lock(talk);
                if let Some(asked) = talk.iter().rposition(history::is_question) {
                    talk.truncate(asked);
                }
                return Err(why);
            }
            Failed::Down(why)
            | Failed::Busy(why, _)
            | Failed::Refused(why)
            | Failed::Other(why) => return Err(why),
        }
    }
}

fn rest(time: Duration, ear: &Ear) {
    let until = Instant::now() + time;
    while Instant::now() < until && !ear.stopped() {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Runs one call.
fn run(
    service: &dyn Service,
    hands: &mut dyn Hands,
    call: Call,
    ear: &Ear,
    say: &dyn Fn(Event),
) -> Done {
    let given = match &call.input {
        _ if ear.stopped() => Given::failed(STOPPED_CALL),
        Err(why) => Given::failed(why),
        Ok(input) => {
            say(Event::Tool {
                name: call.name.clone(),
                detail: crate::claude::tool_detail(&call.name, input),
            });
            let mut given = hands.use_tool(&call.name, input, ear);
            given.words = shortened(given.words, service.result_room());
            if given.failed {
                say(Event::ToolError(given.words.clone()));
            }
            given
        }
    };
    let Given {
        mut words,
        mut pictures,
        failed,
    } = given;
    let blind = || {
        lock(&BLIND)
            .as_ref()
            .is_some_and(|b| b.contains(&service.id()))
    };
    if !pictures.is_empty() && (!service.sees() || blind()) {
        words.push_str("\n[It gave a picture too, which this model cannot look at.]");
        pictures.clear();
    }
    Done {
        call,
        words,
        pictures,
        failed,
    }
}

/// `text` cut to `most` characters, saying that it was.
fn shortened(text: String, most: usize) -> String {
    match text.char_indices().nth(most) {
        None => text,
        Some((end, _)) => format!(
            "{}\n[... cut off here: it was {} characters. Ask for less at once.]",
            &text[..end],
            text.chars().count()
        ),
    }
}
