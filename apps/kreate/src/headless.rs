//! The program without its window: a script run, a file written in another
//! format, a picture or an animation rendered — for a build machine, a render
//! machine, or an assistant working from a terminal.

use super::*;
use kreate::renders::{self, Order, Outcome, Progress, Watch, What};
use kreate::stills::{self, Go, Look, Picture, Stills};
use kreate_scene::render::OutputFormat;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) const USAGE: &str = "\
usage: kreate [scene] [what to do, without a window]

  scene             a .kreate file, or a model it imports (.glb, .fbx, .step, ...)
  --script FILE     run a script, as the console would
  --save FILE       write the scene: .kreate, or a format it exports (.glb, .obj, .step, ...)
  --render FILE     render through the scene's camera: a picture (.png or .exr),
                    or the animation as a video (.mp4)

with --render:
  --camera NAME     through this camera
  --size WxH        in pixels, instead of the scene's own size
  --samples N       paths a pixel, instead of the scene's own number
  --bounces N       how many times a path bounces
  --frame N         at this frame
  --frames A-B      these frames: each to a file of its own (picture_0001.png),
                    or all in one video
  --no-denoise      leave the grain in

a voice made into a face's movement, once what that needs is installed
(Object, Animation, Make Motion in the window):
  --voice FILE      what is said: .wav, .mp3, .flac, .ogg, .m4a or .mp4
  --save FILE       the table, .csv, which anim.face_motion puts on a face
  --speaker NAME    whose way of speaking: Claire, James or Mark
  --mood NAME       joy, anger, sadness, fear, ... instead of what is heard
  --mood-strength N how much of it, 0 to 1
  --no-blinks       leave the eyes open

  --version         which version this is
  --help            this";

/// Has what is printed come out in the console the program was started from.
/// Windows gives a program with a window none, and what it says is lost
/// unless it asks for its parent's; what was sent to a file or a pipe still
/// goes there.
pub(super) fn speak_up() {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn AttachConsole(process: u32) -> i32;
            fn GetFileType(handle: *mut c_void) -> u32;
            fn GetStdHandle(stream: u32) -> *mut c_void;
            fn SetStdHandle(stream: u32, handle: *mut c_void) -> i32;
        }
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        const FILE_TYPE_UNKNOWN: u32 = 0;
        // `STD_OUTPUT_HANDLE` and `STD_ERROR_HANDLE`.
        const STREAMS: [u32; 2] = [-11_i32 as u32, -12_i32 as u32];
        // SAFETY: these take numbers and handles, and no memory of this
        // program's; a handle that is none is told to be of an unknown type.
        // That there is no console to be had, or one already, is an answer.
        unsafe {
            let before = STREAMS.map(|stream| GetStdHandle(stream));
            AttachConsole(ATTACH_PARENT_PROCESS);
            // The console takes the place of what was there, the file of a
            // `> file` with it.
            for (stream, handle) in STREAMS.into_iter().zip(before) {
                if GetFileType(handle) != FILE_TYPE_UNKNOWN {
                    SetStdHandle(stream, handle);
                }
            }
        }
    }
}

/// Whether a command line is for a run without the window. `--headless` says
/// so, and so does anything that only such a run does: a window opened by
/// `kreate a.kreate --render a.png` would do nothing of the kind.
pub(super) fn asked(args: &[String]) -> bool {
    args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--headless" | "--script" | "--save" | "--render" | "--voice"
        )
    })
}

/// What a command line asks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Orders {
    scene: Option<PathBuf>,
    script: Option<PathBuf>,
    save: Option<PathBuf>,
    render: Option<PathBuf>,
    camera: Option<String>,
    size: Option<(u32, u32)>,
    samples: Option<u32>,
    bounces: Option<u32>,
    frames: Option<(i32, i32)>,
    raw: bool,
    voice: Option<PathBuf>,
    /// How it is to be made into a face.
    speech: kreate_voice::Wish,
}

impl Orders {
    pub(super) fn read(args: &[String]) -> Result<Self, String> {
        let mut orders = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next()
                    .cloned()
                    .ok_or_else(|| format!("{arg} wants something after it"))
            };
            fn number<T: std::str::FromStr>(name: &str, text: &str) -> Result<T, String> {
                text.trim()
                    .parse()
                    .map_err(|_| format!("{name} wants a number, not {text:?}"))
            }
            match arg.as_str() {
                "--headless" => {}
                "--lang" => drop(value()?),
                "--script" | "-s" => orders.script = Some(value()?.into()),
                "--save" | "-o" => orders.save = Some(value()?.into()),
                "--render" | "-r" => orders.render = Some(value()?.into()),
                "--camera" => orders.camera = Some(value()?),
                "--size" => {
                    let text = value()?;
                    let (w, h) = text
                        .split_once(['x', 'X'])
                        .ok_or_else(|| format!("--size wants 1920x1080, not {text:?}"))?;
                    orders.size = Some((number(arg, w)?, number(arg, h)?));
                }
                "--samples" => orders.samples = Some(number(arg, &value()?)?),
                "--bounces" => orders.bounces = Some(number(arg, &value()?)?),
                "--frame" => {
                    let frame = number(arg, &value()?)?;
                    orders.frames = Some((frame, frame));
                }
                "--frames" => {
                    let text = value()?;
                    // The dash after the first digit: a frame may be negative.
                    let at = text
                        .char_indices()
                        .skip(1)
                        .find(|(_, c)| *c == '-')
                        .map(|(i, _)| i)
                        .ok_or_else(|| format!("--frames wants 1-250, not {text:?}"))?;
                    let (first, last) = (number(arg, &text[..at])?, number(arg, &text[at + 1..])?);
                    if last < first {
                        return Err(format!("--frames: {last} comes before {first}"));
                    }
                    orders.frames = Some((first, last));
                }
                "--no-denoise" => orders.raw = true,
                "--voice" => orders.voice = Some(value()?.into()),
                "--speaker" => orders.speech.speaker = value()?,
                "--mood" => orders.speech.mood = value()?,
                "--mood-strength" => orders.speech.much = number(arg, &value()?)?,
                "--no-blinks" => orders.speech.blinks = false,
                other if !other.starts_with('-') => orders.scene = Some(other.into()),
                other => return Err(format!("unknown headless argument: {other}")),
            }
        }
        if orders.voice.is_some() {
            let kind = orders.save.as_ref().and_then(|path| path.extension());
            if !kind.is_some_and(|e| e.eq_ignore_ascii_case("csv")) {
                return Err("--voice wants a --save with a .csv file".into());
            }
            if orders.scene.is_some() || orders.script.is_some() || orders.render.is_some() {
                return Err("--voice goes with a --save alone".into());
            }
        }
        if orders.script.is_none() && orders.save.is_none() && orders.render.is_none() {
            return Err("nothing to do: give it a --script, a --save or a --render".into());
        }
        Ok(orders)
    }
}

/// Does what the command line asks, and says how it went; the program's exit
/// code.
pub(super) fn run(args: &[String]) -> i32 {
    let orders = match Orders::read(args) {
        Ok(orders) => orders,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return 2;
        }
    };
    match carry_out(&orders) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn carry_out(orders: &Orders) -> Result<(), String> {
    if let (Some(voice), Some(table)) = (&orders.voice, &orders.save) {
        return hear(voice, &orders.speech, table);
    }
    let (doc, file) = match &orders.scene {
        Some(path) => open(path)?,
        // What a new document in the window has: a sky to set, and nothing
        // else.
        None => {
            let mut doc = Document::new();
            kreate::startup::starting_scene(&mut doc);
            (doc, None)
        }
    };
    let mut registry = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut registry);
    let mut app = App::empty(doc, "en-US", registry);
    // Kept as the window keeps it: a save goes back out with where the scene
    // is looked at from, and with what a newer build put in the file.
    if let Some(file) = file {
        app.camera = file.view().unwrap_or(app.camera);
        app.file = file;
    }
    let looked_from = kreate::docfile::view_record(&app.camera);
    let failed = match &orders.script {
        Some(path) => run_script(&mut app, path)?,
        None => 0,
    };
    // One the script did not choose is not said: the scene opens framed.
    if kreate::docfile::view_record(&app.camera) != looked_from {
        app.file.set_view(&app.camera);
    }
    if let Some(path) = &orders.save {
        let lacks = save(&mut app, path)?;
        println!("saved {}", path.display());
        if let Some(lacks) = lacks {
            println!("note: {lacks}");
        }
    }
    if let Some(path) = &orders.render {
        render(&mut app, orders, path)?;
    }
    match failed {
        0 => Ok(()),
        n => Err(format!("{n} line(s) of the script did not run")),
    }
}

/// A voice into a face's movement, saying how far it is a percent at a time.
/// `kreate::movement` runs this and reads that.
fn hear(voice: &Path, wish: &kreate_voice::Wish, table: &Path) -> Result<(), String> {
    use std::io::Write;
    let mut said = 0;
    kreate::movement::hear(voice, wish, table, &mut |done| {
        let now = (done * 100.0) as u32;
        if now > said {
            said = now;
            // Who asked may be gone, and then nobody wants the rest.
            let mut out = std::io::stdout();
            if writeln!(out, "{now}%").and_then(|()| out.flush()).is_err() {
                std::process::exit(1);
            }
        }
    })?;
    println!("saved {}", table.display());
    Ok(())
}

/// A document, or what another program wrote, as File ▸ Open takes them.
fn open(path: &Path) -> Result<(Document, Option<DocumentFile>), String> {
    let why = |e: String| format!("cannot open {}: {e}", path.display());
    let kind = path.extension().unwrap_or_default().to_string_lossy();
    if kreate_io::scene_file::SCENE_FORMATS.contains(&kind.to_ascii_lowercase().as_str()) {
        let (doc, notes) = kreate_io::scene_file::read_scene_file(path).map_err(why)?;
        for note in &notes {
            tracing::info!(?note, "import note");
        }
        return Ok((doc, None));
    }
    let (doc, file) = DocumentFile::open(path).map_err(|e| why(e.to_string()))?;
    for problem in file.problems() {
        eprintln!("{problem}");
    }
    Ok((doc, Some(file)))
}

/// Runs a script; how many of its lines did not run.
fn run_script(app: &mut App, path: &Path) -> Result<usize, String> {
    let source = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let lines = app.run_script_reporting(&source);
    let mut failed = 0;
    for line in &lines {
        match &line.result {
            Ok(said) if line.printed => println!("{said}"),
            Ok(said) if said != "finished" => println!("line {}: {said} - {}", line.at, line.text),
            Ok(_) => {}
            Err(e) => {
                eprintln!("line {}: error: {e} - {}", line.at, line.text);
                failed += 1;
            }
        }
    }
    println!("{} line(s) run", lines.len() - failed);
    Ok(failed)
}

/// Saves the scene, or exports it by what `path` ends in: then with what that
/// file could not hold, if anything.
fn save(app: &mut App, path: &Path) -> Result<Option<String>, String> {
    let own = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("kreate"));
    if !own {
        app.evaluate_scene();
        let metres = app.doc.design.length_unit.metres();
        let made = app.make_export(path, false, metres)?;
        let lacks = made.lacks();
        app.write_export(path, Ok(made))?;
        return Ok(lacks);
    }
    kreate::korchestra::ensure_entity_uids(&mut app.doc);
    app.file
        .save(path, &app.doc)
        .map(|()| None)
        .map_err(|e| format!("cannot save {}: {e}", path.display()))
}

fn render(app: &mut App, orders: &Orders, path: &Path) -> Result<(), String> {
    let mut settings = app.doc.render.clone();
    settings.output = path.display().to_string();
    settings.format = OutputFormat::ALL
        .into_iter()
        .find(|f| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(f.extension()))
        })
        .ok_or("--render wants a .png, an .exr or an .mp4 file")?;
    if let Some((width, height)) = orders.size {
        (settings.width, settings.height) = (width.max(16), height.max(16));
    }
    settings.samples = orders.samples.unwrap_or(settings.samples).max(1);
    settings.bounces = orders.bounces.unwrap_or(settings.bounces);
    settings.denoise &= !orders.raw;
    // A video is of the whole animation, unless it is told of what.
    let whole = (app.doc.playback.start, app.doc.playback.end);
    let what = match orders.frames.or(settings.video().then_some(whole)) {
        Some((first, last)) if first < last || settings.video() => What::Frames(first, last),
        one => {
            if let Some((frame, _)) = one {
                app.set_frame(f64::from(frame));
                app.run_drivers();
            }
            What::Still(path.to_path_buf())
        }
    };
    let camera = match &orders.camera {
        Some(name) => Some(
            stills::camera_of(&app.doc, Some(name))
                .ok_or_else(|| format!("no camera called {name:?}"))?,
        ),
        None if stills::camera_of(&app.doc, None).is_none() => {
            return Err("the scene has no camera; add one with object.add_camera".into());
        }
        None => None,
    };
    let prefs = kreate::prefs::viewport_path()
        .map(|p| kreate::prefs::load_viewport_prefs(&p))
        .unwrap_or_default();
    let order = Order {
        doc: app.doc.clone(),
        what,
        settings,
        look: Look {
            view: prefs.view_transform,
            studio: scenelights::Studio::Room(prefs.room),
            ..Look::default()
        },
        camera,
        looking_from: app.camera,
        aside: Vec::new(),
        folder: PathBuf::from("."),
        limit: None,
        partial: false,
        passes: false,
        evaluator: Default::default(),
        shapes: Default::default(),
    };
    let started = Instant::now();
    let mut stills = Stills::new()?;
    println!(
        "{}, ready in {:.1} s",
        stills.gpu.info.describe(),
        started.elapsed().as_secs_f32()
    );
    let mut terminal = Terminal {
        told: std::io::stderr().is_terminal().then(Instant::now),
    };
    let ended = renders::carry_out(&mut stills, order, None, &mut terminal);
    println!("done in {:.1} s", started.elapsed().as_secs_f32());
    match ended.outcome {
        Outcome::Done => Ok(()),
        Outcome::Stopped => Err("the render was stopped".into()),
        Outcome::Failed(why) => Err(why),
    }
}

/// Whoever reads what the program says.
struct Terminal {
    /// When they last heard how far it is; never where it goes to a file.
    told: Option<Instant>,
}

impl Terminal {
    /// Says how far it is on a line that the next one is written over.
    fn say(&mut self, progress: &str) {
        eprint!("\r{progress:<40}\r");
        self.told = Some(Instant::now());
    }
}

impl Watch for Terminal {
    fn going(&mut self, progress: &Progress, _: Option<&wgpu::Texture>) -> Go {
        if self.told.is_some_and(|at| at.elapsed().as_secs() >= 1) {
            let left = progress
                .left
                .map(|left| format!(", {:.0} s left", left.as_secs_f32().ceil()))
                .unwrap_or_default();
            self.say(&format!("{:.0} %{left}", progress.share() * 100.0));
        }
        // Nobody waits for the device but this.
        Go::On(Duration::from_millis(250))
    }

    fn took(&mut self, number: Option<i32>, picture: &Picture) {
        if self.told.is_some() {
            self.say("");
        }
        let took = picture.took;
        let name = number.map_or("picture".to_string(), |n| format!("frame {n}"));
        println!(
            "{name}: {}x{}, {} samples in {:.2} s (scene {:.2}, shader {:.2}, denoising {:.2}, \
             reading {:.2})",
            picture.width,
            picture.height,
            picture.samples,
            took.samples.as_secs_f32(),
            took.scene.as_secs_f32(),
            took.shader.as_secs_f32(),
            took.denoise.as_secs_f32(),
            took.read.as_secs_f32(),
        );
    }

    fn wrote(&mut self, path: &Path) {
        println!("wrote {}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Orders, String> {
        let args: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        Orders::read(&args)
    }

    #[test]
    fn a_command_line_says_what_to_render() {
        let orders = read(
            "--headless a.kreate --render out.png --size 1280x720 --samples 64 --frames -5-12 \
             --camera Front --no-denoise",
        )
        .unwrap();
        assert_eq!(orders.scene.as_deref(), Some(Path::new("a.kreate")));
        assert_eq!(orders.render.as_deref(), Some(Path::new("out.png")));
        assert_eq!(orders.size, Some((1280, 720)));
        assert_eq!(orders.samples, Some(64));
        assert_eq!(orders.frames, Some((-5, 12)));
        assert_eq!(orders.camera.as_deref(), Some("Front"));
        assert!(orders.raw);
        assert_eq!(
            read("--script a.txt --frame 7").unwrap().frames,
            Some((7, 7))
        );
    }

    #[test]
    fn a_model_of_another_program_is_opened_too() {
        let path = std::env::temp_dir().join(format!("kreate-test-{}.OBJ", std::process::id()));
        std::fs::write(&path, "o Leaf\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        let read = open(&path);
        std::fs::remove_file(&path).unwrap();
        let (doc, _) = read.unwrap();
        assert!(doc.objects().any(|(_, o)| o.name == "Leaf"));
        // Gone, or not one: said with its name.
        let why = open(&path).err().unwrap();
        assert!(why.contains("cannot open") && why.contains("OBJ"), "{why}");
    }

    /// What the window keeps of a file it opens and saves, a run without one
    /// keeps too.
    #[test]
    fn a_saved_scene_keeps_what_its_file_had() {
        use kreate_io::container::{read, write, Manifest, UnknownEntry};
        let at = |name: &str| {
            std::env::temp_dir().join(format!("kreate-test-{}-{name}", std::process::id()))
        };
        let (from, to) = (at("from.kreate"), at("to.kreate"));
        let mut manifest = Manifest::default();
        let view = Camera {
            distance: 12.5,
            ..Default::default()
        };
        let view = kreate::docfile::view_record(&view);
        manifest.extra.insert("view".into(), view.clone());
        let newer = UnknownEntry {
            name: "newer/thing.bin".into(),
            bytes: vec![1, 2, 3],
        };
        let entries = std::slice::from_ref(&newer);
        let bytes = write(&Document::new(), &manifest, entries).unwrap();
        std::fs::write(&from, bytes).unwrap();
        let ended = carry_out(&Orders {
            scene: Some(from.clone()),
            save: Some(to.clone()),
            ..Default::default()
        });
        let saved = std::fs::File::open(&to).map(|file| read(file).unwrap());
        for path in [&from, &to] {
            let _ = std::fs::remove_file(path);
        }
        ended.unwrap();
        let saved = saved.unwrap();
        assert_eq!(saved.manifest.extra.get("view"), Some(&view));
        assert!(saved.unknown.contains(&newer));
    }

    #[test]
    fn a_render_asks_for_no_window() {
        let asks = |line: &str| {
            let args: Vec<String> = line.split_whitespace().map(str::to_string).collect();
            asked(&args)
        };
        assert!(asks("--headless a.kreate --render a.png"));
        assert!(asks("a.kreate --render a.png --size 640x360"));
        assert!(asks("--script a.txt --save b.glb"));
        assert!(asks("--voice a.wav --save a.csv"));
        assert!(!asks("a.kreate"));
        assert!(!asks("a.kreate --lang ko"));
        assert!(!asks(""));
    }

    #[test]
    fn a_wrong_command_line_says_what_is_wrong() {
        for (line, why) in [
            ("--headless a.kreate", "nothing to do"),
            ("--render", "wants something after it"),
            ("--render a.png --size big", "1920x1080"),
            ("--render a.png --samples many", "wants a number"),
            ("--render a.png --frames 9-3", "comes before"),
            ("--render a.png --fast", "unknown"),
            ("--voice a.wav", "--save with a .csv"),
            ("--voice a.wav --save a.glb", "--save with a .csv"),
            ("--voice a.wav --save a.csv --script b.txt", "alone"),
            (
                "--voice a.wav --save a.csv --mood-strength much",
                "a number",
            ),
        ] {
            let said = read(line).unwrap_err();
            assert!(said.contains(why), "{line}: {said}");
        }
    }
}
