//! Movement that is made and not recorded: a body's out of words, a face's
//! out of a voice.
//!
//! *Words* go to a public Hugging Face Space that runs NVIDIA's Kimodo, asked
//! as [`crate::generate`] asks the others; what comes back is a motion
//! capture file. *A voice* stays on this computer: [`kreate_voice`] hears it,
//! with a network of NVIDIA's that is no part of Kreate and is fetched once,
//! by those who want it, when they have said yes to its licence.
//!
//! Either way what is made is a file, and what puts it on a person is the
//! operator that puts any such file there: `anim.motion`, `anim.face_motion`.

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use kreate_voice::{kit, Wish};

use crate::generate;

/// The Space that turns words into a body's movement.
const KIMODO: &str = "https://hugging-apps-kimodo-soma-ardyrep-motion.hf.space";

/// How many sentences it takes, and how long it makes the movement of one.
pub const SENTENCES: usize = 6;
pub const LONGEST: f64 = 10.0;

/// The sound files a voice may be in.
pub const SOUNDS: [&str; 7] = ["wav", "mp3", "flac", "ogg", "oga", "m4a", "mp4"];

/// What is to be made.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// A body's movement: a sentence for each thing it does, the seconds each
    /// takes, and which of the many ways of doing it.
    Words {
        words: String,
        seconds: f64,
        seed: u32,
    },
    /// The face of who says what is in a sound file.
    Voice { sound: PathBuf, wish: Wish },
    /// What a voice needs, from where it is given away.
    Install,
}

/// What has been.
#[derive(Clone, Debug, PartialEq)]
pub enum Made {
    /// A `.bvh`, for `anim.motion`.
    Body(PathBuf),
    /// A `.csv`, for `anim.face_motion`.
    Face(PathBuf),
    Installed,
}

/// Carries out `order`. How it goes is said to `progress` as catalog keys, a
/// number after `|` where one goes, as [`generate::make`] says it; `stop` ends
/// it, where it can be ended.
pub fn make(order: &Order, progress: &dyn Fn(String), stop: &AtomicBool) -> Result<Made, String> {
    match order {
        Order::Words {
            words,
            seconds,
            seed,
        } => from_words(words, *seconds, *seed, progress).map(Made::Body),
        Order::Voice { sound, wish } => from_voice(sound, wish, progress, stop).map(Made::Face),
        Order::Install => {
            let dir = kit_folder().ok_or("no folder for it")?;
            install(&dir, &kit::pieces(), progress, stop).map(|()| Made::Installed)
        }
    }
}

/// Where a movement made of `words` is put, without its ending.
fn place(words: &str) -> Result<(PathBuf, u128), String> {
    let dir = generate::folder().ok_or("no cache folder")?.join("motion");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    Ok((
        dir.join(format!("{}-{stamp}", generate::slug(words))),
        stamp,
    ))
}

// --- words -------------------------------------------------------------------

/// How many things words say: the Space makes a movement of each sentence.
pub fn sentences(words: &str) -> usize {
    let words = words.replace('\n', " ");
    words.split('.').filter(|s| !s.trim().is_empty()).count()
}

fn from_words(
    words: &str,
    seconds: f64,
    seed: u32,
    progress: &dyn Fn(String),
) -> Result<PathBuf, String> {
    let words = words.trim();
    match sentences(words) {
        0 => return Err("say what the body does".into()),
        n if n > SENTENCES => return Err(format!("{SENTENCES} sentences at most, not {n}")),
        _ => {}
    }
    if !seconds.is_finite() {
        return Err("how many seconds is no number".into());
    }
    let (base, stamp) = place(words)?;
    let space = generate::Space::new(KIMODO, format!("kreate{stamp}"));
    let path = base.with_extension("bvh");
    progress("motion-moving".into());
    // Its own defaults for the rest: how many steps it thinks in, how closely
    // it keeps to the words, and feet that do not slide.
    let inputs = serde_json::json!([words, seconds.clamp(1.0, LONGEST), seed, 100, 2.0, true]);
    ask(&space, inputs, &path, progress)?;
    Ok(path)
}

fn ask(
    space: &generate::Space,
    inputs: serde_json::Value,
    path: &Path,
    progress: &dyn Fn(String),
) -> Result<(), String> {
    let answer = space.run("generate", inputs, progress)?;
    space.download(movement_in(&answer)?, path)
}

/// The motion capture file among what the Space made: a film, a page, that,
/// an array and a line of text.
fn movement_in(answer: &serde_json::Value) -> Result<&serde_json::Value, String> {
    let is_one = |file: &&serde_json::Value| {
        let path = file["path"].as_str().unwrap_or_default();
        path.to_ascii_lowercase().ends_with(".bvh")
    };
    let mut files = answer.as_array().into_iter().flatten();
    files
        .find(is_one)
        .ok_or_else(|| "the Space made no movement".into())
}

// --- a voice -----------------------------------------------------------------

/// Where what a voice needs is, or is to be: beside the autosaves, and like
/// them of this computer alone. `KREATE_VOICE_KIT` says another place.
pub fn kit_folder() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("KREATE_VOICE_KIT").filter(|dir| !dir.is_empty()) {
        return Some(dir.into());
    }
    Some(crate::update::update_root()?.parent()?.join("voice"))
}

/// Whether a voice can be made into a face now.
pub fn installed() -> bool {
    kit_folder().is_some_and(|dir| kit::is_whole(&dir))
}

/// How much there still is to fetch, in megabytes.
pub fn to_fetch() -> u64 {
    let missing = kit_folder().map(|dir| kit::missing(&dir));
    let bytes: u64 = missing.iter().flatten().map(|piece| piece.bytes).sum();
    bytes.div_ceil(1_000_000)
}

/// Heard in a process of its own: a program let go of when it is done, with
/// the gigabytes it took, and one whose fall, in a library that is not
/// Kreate's, is not Kreate's.
fn from_voice(
    sound: &Path,
    wish: &Wish,
    progress: &dyn Fn(String),
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    if !installed() {
        return Err("what a voice needs is not installed yet".into());
    }
    if !sound.is_file() {
        return Err(format!("there is no file {}", sound.display()));
    }
    let (base, _) = place(&sound.file_stem().unwrap_or_default().to_string_lossy())?;
    let path = base.with_extension("csv");
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    progress("motion-listening|0".into());
    let mut command = crate::claude::quiet_command(program);
    command
        .arg("--voice")
        .arg(sound)
        .args(["--speaker", &wish.speaker])
        .args(["--mood", &wish.mood])
        .args(["--mood-strength", &wish.much.to_string()])
        .arg("--save")
        .arg(&path);
    if !wish.blinks {
        command.arg("--no-blinks");
    }
    watch(command, progress, stop)?;
    if path.is_file() {
        Ok(path)
    } else {
        Err("nothing came of it".into())
    }
}

/// Runs a program that says how far it is in lines of `42%`, until it is done
/// or told to stop.
fn watch(
    mut command: std::process::Command,
    progress: &dyn Fn(String),
    stop: &AtomicBool,
) -> Result<(), String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start: {e}"))?;
    let (tx, said) = mpsc::channel();
    if let Some(out) = child.stdout.take() {
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    }
    let wrong = child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = err.read_to_end(&mut text);
            String::from_utf8_lossy(&text).into_owned()
        })
    });
    loop {
        match said.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => {
                if let Some(n) = line.trim().strip_suffix('%') {
                    progress(format!("motion-listening|{n}"));
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            // It has nothing more to say: it is ending.
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("stopped".into());
        }
    }
    let ended = child.wait().map_err(|e| e.to_string())?;
    let wrong = wrong.and_then(|t| t.join().ok()).unwrap_or_default();
    if ended.success() {
        return Ok(());
    }
    match wrong.lines().rfind(|line| !line.trim().is_empty()) {
        Some(line) => Err(line.trim().to_string()),
        None => Err(format!("it ended unexpectedly ({ended})")),
    }
}

/// What the process above does: the voice in `sound` into the table `out`.
pub fn hear(
    sound: &Path,
    wish: &Wish,
    out: &Path,
    progress: &mut dyn FnMut(f64),
) -> Result<(), String> {
    let kit = kit_folder().ok_or("no folder for what a voice needs")?;
    if !kit::is_whole(&kit) {
        return Err(format!(
            "what a voice needs is not installed: Object, Animation, Make Motion in Kreate's \
             window installs it ({} MB)",
            to_fetch()
        ));
    }
    let face = kreate_voice::face_of(sound, &kit, wish, progress)?;
    let table = kreate_io::motion::write_face_motion(&kreate_io::motion::FaceMotion {
        names: face.names,
        seconds: face.seconds,
        values: face.values,
    });
    std::fs::write(out, table).map_err(|e| format!("cannot write {}: {e}", out.display()))
}

// --- what a voice needs ------------------------------------------------------

/// How often a line that breaks is taken up again before it is given up.
const TRIES: usize = 6;

/// Fetches the `pieces` that are not in `dir` yet. Each is there by its name
/// only once it is known to be the right one; what was fetched of one stays
/// for the next time.
fn install(
    dir: &Path,
    pieces: &[kit::Piece],
    progress: &dyn Fn(String),
    stop: &AtomicBool,
) -> Result<(), String> {
    if pieces.is_empty() {
        return Err("a voice cannot be made into a face on this kind of computer".into());
    }
    let failed = |e: std::io::Error| format!("cannot write in {}: {e}", dir.display());
    std::fs::create_dir_all(dir).map_err(failed)?;
    // Two windows are not to write into one file.
    let lock = std::fs::File::create(dir.join(LOCK)).map_err(failed)?;
    if let Err(std::fs::TryLockError::WouldBlock) = lock.try_lock() {
        return Err("another window of Kreate is fetching it".into());
    }
    let missing: Vec<&kit::Piece> = pieces
        .iter()
        .filter(|piece| !dir.join(piece.name).is_file())
        .collect();
    let all: u64 = missing.iter().map(|piece| piece.bytes).sum();
    let mut before = 0;
    for piece in missing {
        let part = dir.join(format!("{}.part", piece.name));
        let mut told = Instant::now() - Duration::from_secs(1);
        let mut heard = |there: u64| {
            if told.elapsed() > Duration::from_millis(200) {
                told = Instant::now();
                let mb = |bytes: u64| bytes.div_ceil(1_000_000);
                progress(format!(
                    "motion-fetching|{} / {}",
                    mb(before + there),
                    mb(all)
                ));
            }
            !stop.load(Ordering::Relaxed)
        };
        let mut tries = 0;
        while let Err(why) = crate::http::fetch_large(piece.url, &part, piece.bytes, &mut heard) {
            tries += 1;
            if stop.load(Ordering::Relaxed) || tries == TRIES {
                return Err(why);
            }
            std::thread::sleep(Duration::from_millis(500 << tries.min(4)));
        }
        progress("motion-checking".into());
        if sum(&part).map_err(failed)? != piece.sha256 {
            let _ = std::fs::remove_file(&part);
            return Err(format!(
                "{} is not the file it should be; it was thrown away",
                piece.name
            ));
        }
        let to = dir.join(piece.name);
        if piece.inside.is_some() {
            let new = dir.join(format!("{}.new", piece.name));
            kit::unpack(piece, &part, &new)?;
            std::fs::rename(&new, &to).map_err(failed)?;
            let _ = std::fs::remove_file(&part);
        } else {
            std::fs::rename(&part, &to).map_err(failed)?;
        }
        before += piece.bytes;
    }
    std::fs::write(dir.join(NOTICE), kit::NOTICE).map_err(failed)
}

const LOCK: &str = "installing";
const NOTICE: &str = "NOTICE.txt";

/// Takes away what [`install`] put in `dir`, and nothing else that is there.
pub fn remove(dir: &Path) -> Result<(), String> {
    let mut wrong = None;
    let mut away = |name: &str| match std::fs::remove_file(dir.join(name)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            wrong.get_or_insert(format!("cannot delete {name}: {e}"));
        }
        _ => {}
    };
    for piece in kit::pieces() {
        away(piece.name);
        away(&format!("{}.part", piece.name));
        away(&format!("{}.new", piece.name));
    }
    away(NOTICE);
    away(LOCK);
    // Unless something of somebody else's is in it.
    let _ = std::fs::remove_dir(dir);
    wrong.map_or(Ok(()), Err)
}

/// A file's SHA-256, as it is written.
fn sum(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut sum = ring::digest::Context::new(&ring::digest::SHA256);
    let mut piece = vec![0; 1024 * 1024];
    loop {
        let n = file.read(&mut piece)?;
        if n == 0 {
            break;
        }
        sum.update(&piece[..n]);
    }
    let sum = sum.finish();
    Ok(sum.as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

// --- for the window ----------------------------------------------------------

/// What comes of a [`Maker`]'s work.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// How it goes: a catalog key, a number after `|` where one goes.
    Progress(String),
    Done(Result<Made, String>),
}

/// Makes one thing at a time, on a thread of its own.
pub struct Maker {
    wake: Arc<dyn Fn() + Send + Sync>,
    going: Option<(Receiver<Event>, Arc<AtomicBool>)>,
}

impl Maker {
    /// `wake` is called when there is something for [`Maker::poll`].
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            wake: Arc::new(wake),
            going: None,
        }
    }

    pub fn busy(&self) -> bool {
        self.going.is_some()
    }

    /// Begins `order`; what was being made is given up.
    pub fn start(&mut self, order: Order) {
        self.begin(move |progress, stop| make(&order, progress, stop));
    }

    fn begin(
        &mut self,
        work: impl FnOnce(&dyn Fn(String), &AtomicBool) -> Result<Made, String> + Send + 'static,
    ) {
        self.stop();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        self.going = Some((rx, Arc::clone(&stop)));
        let wake = Arc::clone(&self.wake);
        std::thread::spawn(move || {
            let say = |event| {
                let _ = tx.send(event);
                wake();
            };
            let made = work(&|said| say(Event::Progress(said)), &stop);
            say(Event::Done(made));
        });
    }

    /// Gives up what is being made: nothing more is heard of it.
    pub fn stop(&mut self) {
        if let Some((_, stop)) = self.going.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    /// What has come since it was last asked.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        while let Some((rx, _)) = &self.going {
            match rx.try_recv() {
                Ok(event) => {
                    let done = matches!(event, Event::Done(_));
                    events.push(event);
                    if done {
                        self.going = None;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.going = None;
                    events.push(Event::Done(Err("it ended unexpectedly".into())));
                }
            }
        }
        events
    }
}

impl Drop for Maker {
    fn drop(&mut self) {
        self.stop();
    }
}

// --- for an assistant --------------------------------------------------------

/// How long an assistant is kept waiting: its line is given up after two
/// minutes, and a long voice takes longer.
const PATIENCE: Duration = Duration::from_secs(100);

/// One thing being made for an assistant.
#[derive(Default)]
struct Job {
    state: Mutex<(String, Option<Result<Made, String>>)>,
    done: Condvar,
}

/// What an assistant asks for, in its own words: `prompt`, `seconds` and
/// `seed`, or `voice`, `speaker` and `mood`. Asked again for the same while it
/// is being made, it waits for that.
pub fn asked(params: &serde_json::Value) -> Result<serde_json::Value, String> {
    let order = order_of(params)?;
    answer(&order, PATIENCE, |order, progress| {
        make(order, progress, &AtomicBool::new(false))
    })
}

fn order_of(params: &serde_json::Value) -> Result<Order, String> {
    let text = |key: &str| params[key].as_str().unwrap_or_default().trim().to_string();
    let (words, voice) = (text("prompt"), text("voice"));
    match (words.is_empty(), voice.is_empty()) {
        (false, true) => Ok(Order::Words {
            words,
            seconds: params["seconds"].as_f64().unwrap_or(5.0),
            seed: params["seed"]
                .as_u64()
                .map_or(42, |n| (n % 1_000_000) as u32),
        }),
        (true, false) => {
            if !installed() {
                return Err(format!(
                    "making a face speak needs NVIDIA's Audio2Face-3D, which is not installed. \
                     Only the user can say yes to its licence: ask them to open Object, \
                     Animation, Make Motion and press Install ({} MB to fetch)",
                    to_fetch()
                ));
            }
            let mut wish = Wish {
                mood: text("mood"),
                ..Wish::default()
            };
            if !text("speaker").is_empty() {
                wish.speaker = text("speaker");
            }
            Ok(Order::Voice {
                sound: voice.into(),
                wish,
            })
        }
        _ => Err("either `prompt`, what a body does, or `voice`, a sound file of speech".into()),
    }
}

fn answer(
    order: &Order,
    patience: Duration,
    work: impl FnOnce(&Order, &dyn Fn(String)) -> Result<Made, String> + Send + 'static,
) -> Result<serde_json::Value, String> {
    static JOBS: OnceLock<Mutex<HashMap<String, Arc<Job>>>> = OnceLock::new();
    let jobs = JOBS.get_or_init(Mutex::default);
    let key = format!("{order:?}");
    let gone = |_| "it ended unexpectedly".to_string();
    let job = {
        let mut jobs = jobs.lock().map_err(|_| "it ended unexpectedly")?;
        match jobs.get(&key) {
            Some(job) => Arc::clone(job),
            None => {
                let job = Arc::new(Job::default());
                jobs.insert(key.clone(), Arc::clone(&job));
                let (order, theirs) = (order.clone(), Arc::clone(&job));
                std::thread::spawn(move || {
                    let say = |said| {
                        if let Ok(mut state) = theirs.state.lock() {
                            state.0 = said;
                        }
                    };
                    let work = std::panic::AssertUnwindSafe(|| work(&order, &say));
                    let made = std::panic::catch_unwind(work)
                        .unwrap_or_else(|_| Err("it ended unexpectedly".into()));
                    if let Ok(mut state) = theirs.state.lock() {
                        state.1 = Some(made);
                    }
                    theirs.done.notify_all();
                });
                job
            }
        }
    };
    let state = job.state.lock().map_err(|_| "it ended unexpectedly")?;
    let waited = job
        .done
        .wait_timeout_while(state, patience, |state| state.1.is_none());
    let (state, _) = waited.map_err(|_| "it ended unexpectedly")?;
    let Some(made) = state.1.clone() else {
        let far = state.0.split_once('|').map_or("", |(_, n)| n);
        return Ok(serde_json::json!({
            "state": "still being made",
            "far": far,
            "next": "ask again with the same arguments: it goes on meanwhile",
        }));
    };
    drop(state);
    jobs.lock().map_err(gone)?.remove(&key);
    match made? {
        Made::Body(path) => Ok(serde_json::json!({
            "path": path.display().to_string(),
            "next": "kreate.ops.anim.motion(path=..., start=1) with a person or a skeleton active",
        })),
        Made::Face(path) => Ok(serde_json::json!({
            "path": path.display().to_string(),
            "next": "kreate.ops.anim.face_motion(path=..., start=1) with a person, or a mesh with ARKit shape keys, active",
        })),
        Made::Installed => Ok(serde_json::Value::Null),
    }
}
