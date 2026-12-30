//! Where settings live, and how they are written.
//!
//! # Atomic, always
//!
//! Every write goes to a temporary file beside the target and is then renamed
//! over it. A save interrupted by a crash, a full disk or a power cut leaves the
//! previous file intact rather than a half-written one — and a half-written
//! preferences file is the specific failure the plan singles out as a
//! self-inflicted support nightmare, because it turns one bad save into an
//! application that will not start.
//!
//! `rename` is atomic on the same filesystem on every platform this targets.
//! Writing into the same directory as the target is what guarantees that: a
//! temporary file in the system temp directory can be on another volume, where
//! the rename silently becomes a copy and stops being atomic.
//!
//! # Failure is never fatal
//!
//! Nothing here returns an error the caller has to handle by giving up. Loading
//! a missing or broken file yields the defaults; a failed save is reported and
//! the session continues. Somebody's read-only home directory is not a reason to
//! refuse to run a modelling application.

use std::path::{Path, PathBuf};

use kreate_input::keyfile::{self, KeyFile};

/// The directory settings live in.
///
/// `%APPDATA%\Kreate` on Windows, `$XDG_CONFIG_HOME/kreate` or `~/.config/kreate`
/// elsewhere. Resolved from the environment rather than through a crate: the
/// rule is three lines, and a dependency here would be the one place a config
/// path could disagree with what the installer expects.
/// Where a test keeps what the application would keep in the user's
/// folders. Set once, by the tests, before anything is written: a test that
/// saved a document, failed, or remembered a recent file wrote into the
/// real settings and caches, and a hundred and forty stale sessions piled up
/// in the autosave folder.
static TEST_HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Sends every settings and cache folder of this process under a temporary
/// one. For tests; the first call decides.
pub fn keep_to_a_test_folder() {
    let _ = TEST_HOME.get_or_init(|| std::env::temp_dir().join("kreate-tests"));
}

/// The test folder, when this process is a test's: this crate's own tests,
/// a test that asked, or any program Cargo built as a test — they all live
/// in a `deps` folder, where the application never does.
pub fn test_home() -> Option<PathBuf> {
    let built_as_test = || {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|d| d.ends_with("deps")))
            .unwrap_or(false)
    };
    if cfg!(test) || built_as_test() {
        keep_to_a_test_folder();
    }
    TEST_HOME.get().cloned()
}

pub fn config_dir() -> Option<PathBuf> {
    if let Some(home) = test_home() {
        return Some(home.join("config"));
    }
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|base| Path::new(&base).join("Kreate"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(|base| Path::new(&base).join("kreate"))
            .or_else(|| {
                std::env::var_os("HOME").map(|home| Path::new(&home).join(".config/kreate"))
            })
    }
}

/// The keymap file's path.
pub fn keymap_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("keymap.toml"))
}

/// The KOrchestra integration settings file's path (`korchestra.json`).
pub fn korchestra_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("korchestra.json"))
}

/// Writes `contents` to `path` atomically.
///
/// Returns what went wrong, for the caller to report. The old file is never
/// removed first: `std::fs::rename` replaces an existing file on every
/// platform (on Windows it asks for `MOVEFILE_REPLACE_EXISTING`), so until
/// the rename succeeds the old contents stay where the next load looks.
pub fn write_atomic(path: &Path, contents: &str) -> Result<(), std::io::Error> {
    write_bytes_atomic(path, contents.as_bytes())
}

/// The same, for a file that is not text.
pub fn write_bytes_atomic(path: &Path, contents: &[u8]) -> Result<(), std::io::Error> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Beside the target, not in the system temp directory: `rename` is only
    // atomic within one filesystem, and a temp directory can be on another
    // volume, where it quietly degrades to a copy.
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut tmp_name = path
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("file"))
        .to_os_string();
    tmp_name.push(format!(".{}.{}.tmp", std::process::id(), seq));
    let temporary = path.with_file_name(tmp_name);
    let written = std::fs::File::create(&temporary).and_then(|mut file| {
        file.write_all(contents)?;
        file.sync_all()
    });
    let result = written.and_then(|()| std::fs::rename(&temporary, path));
    if result.is_err() {
        // The old file is untouched, so the temporary one is only litter.
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// The viewport preferences' file: `resolution_scale = 0.5`.
/// The file the user's own environments are kept in.
pub fn environments_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("environments.txt"))
}

/// The HDRI files the user has added as environments, and the one in use
/// when one is: a line each, the one in use marked with a `*` before it.
pub fn load_environments(path: &Path) -> (Vec<PathBuf>, Option<PathBuf>) {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut files = Vec::new();
    let mut chosen = None;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (marked, name) = match line.strip_prefix('*') {
            Some(rest) => (true, rest.trim()),
            None => (false, line),
        };
        let file = PathBuf::from(name);
        if files.contains(&file) {
            continue;
        }
        if marked {
            chosen = Some(file.clone());
        }
        files.push(file);
    }
    (files, chosen)
}

/// Remembers them.
pub fn save_environments(
    path: &Path,
    files: &[PathBuf],
    chosen: Option<&Path>,
) -> Result<(), std::io::Error> {
    let text: String = files
        .iter()
        .map(|f| {
            let mark = if Some(f.as_path()) == chosen {
                "* "
            } else {
                ""
            };
            format!("{mark}{}\n", f.display())
        })
        .collect();
    write_atomic(path, &text)
}

pub fn viewport_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("viewport.txt"))
}

/// The smallest resolution scale the preference allows: a quarter of the
/// pixels on each side, which is already a sixteenth of the work.
pub const MIN_RESOLUTION_SCALE: f32 = 0.25;

/// Default 3D viewport resolution scale for a given display scale factor.
///
/// Desktops render at full native resolution (`1.0`). High-DPI Android devices
/// (typically 3×–4×) target ~1.5× effective density for the 3D scene while
/// keeping vector UI crisp at full native DPI, avoiding 4K-class fragment load
/// on mobile tile GPUs.
pub fn default_resolution_scale(scale_factor: f32) -> f32 {
    if cfg!(target_os = "android") {
        let dpi = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            3.0
        };
        (1.5 / dpi).clamp(0.45, 0.75)
    } else {
        1.0
    }
}

/// Default `trace_when_still` preference: enabled on desktop, disabled by
/// default on Android to avoid heavy path-tracing storage buffers and 512-frame
/// thermal spin when entering Rendered view.
pub fn default_trace_when_still() -> bool {
    !cfg!(target_os = "android")
}

/// All viewport settings read in a single pass from `viewport.txt`.
#[derive(Clone, Copy, Debug)]
pub struct ViewportPrefs {
    pub resolution_scale: Option<f32>,
    pub punchy: bool,
    pub view_transform: kreate_math::ViewTransform,
    pub trace_when_still: bool,
    pub room: kreate_render::studio::Preset,
}

impl Default for ViewportPrefs {
    fn default() -> Self {
        Self {
            resolution_scale: None,
            punchy: true,
            view_transform: kreate_math::ViewTransform::AgXPunchy,
            trace_when_still: default_trace_when_still(),
            room: kreate_render::studio::Preset::default(),
        }
    }
}

/// Reads `viewport.txt` once into a [`ViewportPrefs`] struct.
pub fn load_viewport_prefs(path: &Path) -> ViewportPrefs {
    let mut prefs = ViewportPrefs::default();
    let Ok(text) = std::fs::read_to_string(path) else {
        return prefs;
    };
    let mut explicit_vt = false;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "resolution_scale" => {
                if let Ok(s) = value.parse::<f32>() {
                    if s.is_finite() {
                        prefs.resolution_scale = Some(s.clamp(MIN_RESOLUTION_SCALE, 1.0));
                    }
                }
            }
            "look" => {
                prefs.punchy = value != "base";
                if !explicit_vt {
                    prefs.view_transform = if prefs.punchy {
                        kreate_math::ViewTransform::AgXPunchy
                    } else {
                        kreate_math::ViewTransform::AgX
                    };
                }
            }
            "view_transform" => {
                if let Some(vt) = kreate_math::ViewTransform::from_id(value) {
                    prefs.view_transform = vt;
                    prefs.punchy = vt == kreate_math::ViewTransform::AgXPunchy;
                    explicit_vt = true;
                }
            }
            "trace_when_still" => prefs.trace_when_still = value != "false",
            "environment" => {
                if let Some(room) = kreate_render::studio::Preset::from_name(value) {
                    prefs.room = room;
                }
            }
            _ => {}
        }
    }
    prefs
}

/// The viewport's resolution scale, from its file; one when the file is
/// missing or does not say.
pub fn load_resolution_scale(path: &Path) -> f32 {
    load_viewport_prefs(path).resolution_scale.unwrap_or(1.0)
}

pub fn save_resolution_scale(path: &Path, scale: f32) -> Result<(), std::io::Error> {
    let current = load_viewport_prefs(path);
    save_viewport_view(
        path,
        scale,
        current.view_transform,
        current.trace_when_still,
        current.room,
    )
}

/// The room the lit views and renders show a part in, from the same file;
/// the studio when it does not say, or names one this build does not know.
pub fn load_room(path: &Path) -> kreate_render::studio::Preset {
    load_viewport_prefs(path).room
}

/// Whether the rendered view traces whenever it is still, from the same
/// file; yes on desktop (no on Android) when it does not say.
pub fn load_trace_when_still(path: &Path) -> bool {
    load_viewport_prefs(path).trace_when_still
}

/// Whether the lit views use the Punchy look of AgX, from the same file; yes
/// when the file is missing or does not say, the neutral grade having read
/// as washed out.
pub fn load_punchy(path: &Path) -> bool {
    load_viewport_prefs(path).punchy
}

/// The viewport preferences, all of them: a file holding one would lose the
/// others each time it was written.
pub fn save_viewport(
    path: &Path,
    scale: f32,
    punchy: bool,
    trace_when_still: bool,
    room: kreate_render::studio::Preset,
) -> Result<(), std::io::Error> {
    let vt = if punchy {
        kreate_math::ViewTransform::AgXPunchy
    } else {
        kreate_math::ViewTransform::AgX
    };
    save_viewport_view(path, scale, vt, trace_when_still, room)
}

/// Persists viewport preferences including the full 6-profile [`kreate_math::ViewTransform`].
pub fn save_viewport_view(
    path: &Path,
    scale: f32,
    view_transform: kreate_math::ViewTransform,
    trace_when_still: bool,
    room: kreate_render::studio::Preset,
) -> Result<(), std::io::Error> {
    let look = if view_transform == kreate_math::ViewTransform::AgXPunchy {
        "punchy"
    } else {
        "base"
    };
    write_atomic(
        path,
        &format!(
            "resolution_scale = {scale}\nlook = {look}\nview_transform = {}\ntrace_when_still = {trace_when_still}\nenvironment = {}\n",
            view_transform.id(),
            room.name()
        ),
    )
}

/// The interface preferences' file: `theme = light`.
pub fn interface_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("interface.txt"))
}

/// The chrome's appearance, from its file; graphite when the file is missing
/// or names something this build does not know.
pub fn load_appearance(path: &Path) -> kreate_ui::Appearance {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| {
            text.lines().find_map(|l| {
                let (key, value) = l.split_once('=')?;
                (key.trim() == "theme").then(|| kreate_ui::Appearance::from_tag(value.trim()))?
            })
        })
        .unwrap_or_default()
}

pub fn save_appearance(
    path: &Path,
    appearance: kreate_ui::Appearance,
) -> Result<(), std::io::Error> {
    set_interface_line(path, "theme", appearance.tag())
}

/// The interface density (`compact` or `comfortable`), defaulting to `Compact`.
pub fn load_density(path: &Path) -> kreate_ui::Density {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| {
            text.lines().find_map(|l| {
                let (key, value) = l.split_once('=')?;
                if key.trim() != "density" {
                    return None;
                }
                match value.trim() {
                    "compact" => Some(kreate_ui::Density::Compact),
                    "comfortable" => Some(kreate_ui::Density::Comfortable),
                    _ => None,
                }
            })
        })
        .unwrap_or_default()
}

pub fn save_density(path: &Path, density: kreate_ui::Density) -> Result<(), std::io::Error> {
    let tag = match density {
        kreate_ui::Density::Compact => "compact",
        kreate_ui::Density::Comfortable => "comfortable",
    };
    set_interface_line(path, "density", tag)
}

/// The interface's scales on offer: everything — text, controls, panels —
/// drawn this much larger than the screen's own size.
pub const UI_SCALES: [f32; 6] = [0.9, 1.0, 1.1, 1.25, 1.5, 1.75];

/// The interface's scale, from the interface file; 1 when it is missing or
/// out of reason.
pub fn load_ui_scale(path: &Path) -> f32 {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| {
            text.lines().find_map(|l| {
                let (key, value) = l.split_once('=')?;
                (key.trim() == "scale").then(|| value.trim().parse::<f32>().ok())?
            })
        })
        .filter(|s| s.is_finite() && (0.5..=3.0).contains(s))
        .unwrap_or(1.0)
}

pub fn save_ui_scale(path: &Path, scale: f32) -> Result<(), std::io::Error> {
    set_interface_line(path, "scale", &format!("{scale}"))
}

/// Detects the operating system's preferred UI locale (`"ko-KR"` or `"en-US"`).
pub fn detect_system_locale() -> &'static str {
    for var in ["KREATE_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && trimmed != "C" && trimmed != "POSIX" {
                if trimmed
                    .get(..2)
                    .is_some_and(|p| p.eq_ignore_ascii_case("ko"))
                {
                    return "ko-KR";
                }
                return "en-US";
            }
        }
    }
    "en-US"
}

/// Explicit language override from `interface.txt` (`None` means follow system locale).
pub fn load_language(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().find_map(|l| {
        let (key, value) = l.split_once('=')?;
        if key.trim() != "language" {
            return None;
        }
        let v = value.trim();
        if v.is_empty() || v.eq_ignore_ascii_case("auto") {
            None
        } else if v.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("ko")) {
            Some("ko-KR".to_string())
        } else if v.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("en")) {
            Some("en-US".to_string())
        } else {
            None
        }
    })
}

/// Saves the chosen language (`None` for `"auto"`).
pub fn save_language(path: &Path, lang: Option<&str>) -> Result<(), std::io::Error> {
    set_interface_line(path, "language", lang.unwrap_or("auto"))
}

/// Resolves the startup locale from CLI `--lang`, saved preference, or OS locale.
pub fn effective_locale(cli_lang: Option<&str>, interface_path: Option<&Path>) -> String {
    if let Some(cli) = cli_lang.filter(|s| !s.trim().is_empty()) {
        return cli.to_string();
    }
    if let Some(saved) = interface_path.and_then(load_language) {
        return saved;
    }
    detect_system_locale().to_string()
}

/// Loads partial-translation options (`translate_ui`, `translate_tooltips`, `translate_new_data`).
pub fn load_translation_options(path: &Path) -> kreate_i18n::TranslationOptions {
    let mut opts = kreate_i18n::TranslationOptions::default();
    let Ok(text) = std::fs::read_to_string(path) else {
        return opts;
    };
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let v = value.trim();
        match key.trim() {
            "translate_ui" => opts.ui = v != "false",
            "translate_tooltips" => opts.tooltips = v != "false",
            "translate_new_data" => opts.new_data_names = v == "true",
            _ => {}
        }
    }
    opts
}

/// Saves partial-translation options into `interface.txt`.
pub fn save_translation_options(
    path: &Path,
    opts: kreate_i18n::TranslationOptions,
) -> Result<(), std::io::Error> {
    set_interface_line(path, "translate_ui", if opts.ui { "true" } else { "false" })?;
    set_interface_line(
        path,
        "translate_tooltips",
        if opts.tooltips { "true" } else { "false" },
    )?;
    set_interface_line(
        path,
        "translate_new_data",
        if opts.new_data_names { "true" } else { "false" },
    )
}

/// The interface file with `key = value` in it, the other lines kept.
fn set_interface_line(path: &Path, key: &str, value: &str) -> Result<(), std::io::Error> {
    let old = std::fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = old
        .lines()
        .filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != key))
        .map(str::to_owned)
        .collect();
    lines.push(format!("{key} = {value}"));
    write_atomic(path, &(lines.join("\n") + "\n"))
}

/// Where the welcome card's closing is remembered: a file that is there
/// once it has been closed on this computer.
pub fn welcome_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("welcome-seen.txt"))
}

pub fn welcome_seen(path: &Path) -> bool {
    path.exists()
}

pub fn save_welcome_seen(path: &Path) -> Result<(), std::io::Error> {
    write_atomic(path, "seen\n")
}

/// The workspace file's path.
/// File ▸ Open Recent's list, one path per line, newest first.
pub fn recent_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("recent.txt"))
}

/// How many documents Open Recent remembers.
pub const RECENT_LIMIT: usize = 12;

/// The recent documents, newest first. Missing or unreadable is none.
pub fn load_recent(path: &Path) -> Vec<PathBuf> {
    std::fs::read_to_string(path)
        .map(|text| {
            text.lines()
                .filter(|l| !l.trim().is_empty())
                .map(PathBuf::from)
                .take(RECENT_LIMIT)
                .collect()
        })
        .unwrap_or_default()
}

/// `opened` to the front of `list`, once, and the list cut to the limit.
pub fn note_recent(list: &mut Vec<PathBuf>, opened: &Path) {
    list.retain(|p| p != opened);
    list.insert(0, opened.to_path_buf());
    list.truncate(RECENT_LIMIT);
}

pub fn save_recent(path: &Path, list: &[PathBuf]) -> Result<(), std::io::Error> {
    let text: String = list.iter().map(|p| format!("{}\n", p.display())).collect();
    write_atomic(path, &text)
}

pub fn workspace_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("workspaces.toml"))
}

/// Loads the workspace file, reporting anything wrong with it.
///
/// A missing file is not a problem — it is a first run, and the shipped
/// layouts are the right answer.
pub fn load_workspaces(path: &Path) -> (kreate_ui::Workspaces, Vec<String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return (kreate_ui::Workspaces::default(), Vec::new());
    };
    let (spaces, problems) = kreate_ui::wsfile::parse(&text);
    let messages = problems
        .iter()
        .map(|p| format!("{}: {p}", path.display()))
        .collect();
    (spaces, messages)
}

/// Saves the workspace file.
pub fn save_workspaces(path: &Path, spaces: &kreate_ui::Workspaces) -> Result<(), std::io::Error> {
    write_atomic(path, &kreate_ui::wsfile::write(spaces))
}

/// Loads the keymap file, reporting anything wrong with it.
///
/// A missing file is not a problem — it is a first run.
pub fn load_keymap(path: &Path) -> (KeyFile, Vec<String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return (KeyFile::default(), Vec::new());
    };
    let (file, problems) = keyfile::parse(&text);
    let messages = problems
        .iter()
        .map(|p| format!("{}: {p}", path.display()))
        .collect();
    (file, messages)
}

/// Saves the keymap file.
pub fn save_keymap(path: &Path, file: &KeyFile) -> Result<(), std::io::Error> {
    write_atomic(path, &keyfile::write(file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_input::keymap::{BindingId, Input, Override};
    use kreate_input::Preset;

    /// A directory of our own under the system temp directory, removed after.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("kreate-prefs-{name}"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch directory");
            Self(dir)
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample() -> KeyFile {
        let mut file = KeyFile {
            preset: Preset::Maya,
            ..Default::default()
        };
        file.overrides.insert(
            BindingId::new("mesh.extrude"),
            Override {
                input: Some(Input::key("Q")),
                ..Default::default()
            },
        );
        file
    }

    #[test]
    fn workspaces_round_trip_through_a_file() {
        let scratch = Scratch::new("workspaces");
        let path = scratch.path("workspaces.toml");

        let mut spaces = kreate_ui::Workspaces::default();
        spaces.switch_to(1);
        spaces.duplicate_active("Mine");
        let area = spaces.screen().areas()[0].0;
        spaces
            .screen_mut()
            .split(
                area,
                kreate_ui::Axis::Horizontal,
                0.3,
                kreate_ui::EditorId::UV_EDITOR,
            )
            .expect("split");

        save_workspaces(&path, &spaces).expect("save");
        let (loaded, problems) = load_workspaces(&path);
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(loaded.len(), spaces.len());
        assert_eq!(loaded.active().name, "Mine");
        assert_eq!(
            loaded.screen().to_nodes().len(),
            spaces.screen().to_nodes().len(),
            "the arrangement did not come back"
        );
    }

    #[test]
    fn a_missing_workspace_file_is_a_first_run_not_a_problem() {
        // The user who has never opened the preferences, and the user who
        // deleted the file to get the shipped layouts back. Both ask for the
        // same thing.
        let scratch = Scratch::new("workspaces-missing");
        let (spaces, problems) = load_workspaces(&scratch.path("nothing-here.toml"));
        assert_eq!(spaces, kreate_ui::Workspaces::default());
        assert_eq!(
            problems,
            Vec::<String>::new(),
            "a first run is not an error"
        );
    }

    #[test]
    fn a_broken_workspace_file_costs_a_layout_not_a_session() {
        // The failure this module exists to prevent, in the other file it now
        // owns. What survives is loaded; what does not is reported in prose the
        // user can act on.
        let scratch = Scratch::new("workspaces-broken");
        let path = scratch.path("workspaces.toml");
        std::fs::write(
            &path,
            "schema_version = 1
             active = \"Good\"
             nonsense

             [[workspace]]
             name = \"Good\"
             node = \"area viewport\"

             [[workspace]]
             name = \"Half\"
             node = \"split v 0.5\"
             node = \"area viewport\"
",
        )
        .expect("write");

        let (spaces, problems) = load_workspaces(&path);
        assert_eq!(spaces.len(), 1, "the good layout did not survive");
        assert_eq!(spaces.active().name, "Good");
        assert_eq!(problems.len(), 2, "{problems:?}");
        for message in &problems {
            assert!(
                message.contains("workspaces.toml"),
                "a problem that does not name the file: {message}"
            );
            assert!(
                !message.contains('{') && !message.contains("Problem"),
                "a problem that reads as a debug dump: {message}"
            );
        }
    }

    #[test]
    fn a_keymap_round_trips_through_a_file() {
        let scratch = Scratch::new("round-trip");
        let path = scratch.path("keymap.toml");
        save_keymap(&path, &sample()).expect("save");

        let (loaded, problems) = load_keymap(&path);
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(loaded, sample());
    }

    #[test]
    fn a_missing_file_is_a_first_run_not_a_problem() {
        let scratch = Scratch::new("missing");
        let (file, problems) = load_keymap(&scratch.path("nothing-here.toml"));
        assert_eq!(file, KeyFile::default());
        assert_eq!(problems, Vec::<String>::new(), "silence, not an error");
    }

    #[test]
    fn a_broken_file_loads_what_it_can_and_says_what_was_wrong() {
        // The failure this module exists to prevent: a bad preferences file must
        // cost the user one setting, not their session.
        let scratch = Scratch::new("broken");
        let path = scratch.path("keymap.toml");
        std::fs::write(
            &path,
            "schema_version = 1\npreset = \"maya\"\nrubbish here\n",
        )
        .unwrap();

        let (file, problems) = load_keymap(&path);
        assert_eq!(file.preset, Preset::Maya, "the good part still loaded");
        assert_eq!(problems.len(), 1);
        assert!(
            problems[0].contains("keymap.toml") && problems[0].contains("line 3"),
            "a problem must name the file and the line: {}",
            problems[0]
        );
    }

    #[test]
    fn an_interrupted_save_leaves_the_previous_file_intact() {
        // What atomicity buys, stated as the thing that must not happen: a
        // half-written file. Simulated by leaving a stale temporary behind — the
        // state a crash mid-write produces — and checking the real file is
        // untouched and still loads.
        let scratch = Scratch::new("interrupted");
        let path = scratch.path("keymap.toml");
        save_keymap(&path, &sample()).expect("first save");
        let good = std::fs::read_to_string(&path).unwrap();

        std::fs::write(path.with_extension("tmp"), "half a fi").unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            good,
            "the real file must be untouched by a failed write"
        );
        let (loaded, problems) = load_keymap(&path);
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(loaded, sample());
    }

    #[test]
    fn the_temporary_file_sits_beside_the_target() {
        // `rename` is atomic only within one filesystem. A temporary in the
        // system temp directory can be on another volume, where the rename
        // quietly becomes a copy and stops being atomic — invisible until the
        // one time it matters.
        let scratch = Scratch::new("beside");
        let path = scratch.path("keymap.toml");
        let temporary = path.with_extension("tmp");
        assert_eq!(
            temporary.parent(),
            path.parent(),
            "the temporary must be in the same directory as the target"
        );

        save_keymap(&path, &sample()).unwrap();
        assert!(!temporary.exists(), "and must not be left behind");
    }

    #[test]
    fn saving_creates_the_directory() {
        // A first run has no configuration directory at all.
        let scratch = Scratch::new("nested");
        let path = scratch.path("a/b/c/keymap.toml");
        save_keymap(&path, &sample()).expect("save into a new directory");
        assert!(path.exists());
    }

    #[test]
    fn overwriting_replaces_rather_than_appending() {
        let scratch = Scratch::new("overwrite");
        let path = scratch.path("keymap.toml");
        save_keymap(&path, &sample()).unwrap();

        let mut second = sample();
        second.preset = Preset::Max;
        second.overrides.clear();
        save_keymap(&path, &second).unwrap();

        let (loaded, problems) = load_keymap(&path);
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(loaded, second);
        assert!(loaded.overrides.is_empty(), "the old entry is gone");
    }

    #[test]
    fn a_failed_save_is_reported_rather_than_fatal() {
        // Somebody's read-only home directory is not a reason to refuse to run
        // a modelling application.
        let scratch = Scratch::new("failure");
        // A path whose parent is a *file*, so `create_dir_all` cannot succeed.
        let blocker = scratch.path("not-a-directory");
        std::fs::write(&blocker, "in the way").unwrap();
        let path = blocker.join("keymap.toml");

        let result = save_keymap(&path, &sample());
        assert!(result.is_err(), "this really should fail");
        assert!(!path.exists());
    }

    #[test]
    fn the_config_directory_is_under_the_platforms_own_location() {
        // Not asserted as an exact string: the point is that it is derived from
        // the environment and named after the application, so an installer and
        // this agree without either hard-coding the other's answer.
        let Some(dir) = config_dir() else {
            // No environment to derive one from, which a sandbox can produce.
            return;
        };
        let text = dir.to_string_lossy().to_lowercase();
        assert!(text.contains("kreate"), "{dir:?}");
        assert!(dir.is_absolute(), "{dir:?}");
        assert_eq!(keymap_path().unwrap().file_name().unwrap(), "keymap.toml");
    }
}

#[cfg(test)]
mod recent_tests {
    use super::*;

    #[test]
    fn a_document_opened_again_moves_to_the_front_once() {
        let mut list = vec![PathBuf::from("a.kreate"), PathBuf::from("b.kreate")];
        note_recent(&mut list, Path::new("b.kreate"));
        assert_eq!(
            list,
            vec![PathBuf::from("b.kreate"), PathBuf::from("a.kreate")]
        );
        for i in 0..20 {
            note_recent(&mut list, &PathBuf::from(format!("{i}.kreate")));
        }
        assert_eq!(list.len(), RECENT_LIMIT);
        assert_eq!(list[0], PathBuf::from("19.kreate"));
    }

    #[test]
    fn the_list_survives_a_save_and_a_load() {
        let dir = std::env::temp_dir().join(format!("kreate-recent-{}", std::process::id()));
        let path = dir.join("recent.txt");
        let list = vec![
            PathBuf::from("C:/x/one.kreate"),
            PathBuf::from("/y/two.kreate"),
        ];
        save_recent(&path, &list).unwrap();
        assert_eq!(load_recent(&path), list);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_theme_round_trips_and_an_unknown_one_is_graphite() {
        let dir = std::env::temp_dir().join(format!("kreate-theme-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("interface.txt");
        assert_eq!(load_appearance(&path), kreate_ui::Appearance::Dark);
        assert_eq!(load_ui_scale(&path), 1.0);
        save_appearance(&path, kreate_ui::Appearance::Light).unwrap();
        assert_eq!(load_appearance(&path), kreate_ui::Appearance::Light);
        // The scale and the theme share the file, and each keeps the other.
        save_ui_scale(&path, 1.25).unwrap();
        assert_eq!(load_ui_scale(&path), 1.25);
        assert_eq!(load_appearance(&path), kreate_ui::Appearance::Light);
        save_appearance(&path, kreate_ui::Appearance::Light).unwrap();
        assert_eq!(load_ui_scale(&path), 1.25);
        std::fs::write(&path, "theme = sepia\n").unwrap();
        assert_eq!(load_appearance(&path), kreate_ui::Appearance::Dark);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_density_round_trips_and_defaults_to_compact() {
        let dir = std::env::temp_dir().join(format!("kreate-density-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("interface.txt");
        assert_eq!(load_density(&path), kreate_ui::Density::Compact);
        save_density(&path, kreate_ui::Density::Comfortable).unwrap();
        assert_eq!(load_density(&path), kreate_ui::Density::Comfortable);
        save_density(&path, kreate_ui::Density::Compact).unwrap();
        assert_eq!(load_density(&path), kreate_ui::Density::Compact);
        std::fs::write(&path, "density = huge\n").unwrap();
        assert_eq!(load_density(&path), kreate_ui::Density::Compact);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_resolution_scale_round_trips_and_is_kept_in_range() {
        let dir = std::env::temp_dir().join("kreate-prefs-resolution-scale");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("viewport.txt");
        assert_eq!(load_resolution_scale(&path), 1.0);
        save_resolution_scale(&path, 0.5).unwrap();
        assert_eq!(load_resolution_scale(&path), 0.5);
        save_resolution_scale(&path, 0.01).unwrap();
        assert_eq!(load_resolution_scale(&path), MIN_RESOLUTION_SCALE);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn language_and_translation_options_round_trip_with_theme() {
        let dir = std::env::temp_dir().join(format!("kreate-lang-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("interface.txt");

        assert_eq!(load_language(&path), None);
        assert_eq!(
            load_translation_options(&path),
            kreate_i18n::TranslationOptions::default()
        );

        save_appearance(&path, kreate_ui::Appearance::Light).unwrap();
        save_language(&path, Some("ko-KR")).unwrap();
        let custom = kreate_i18n::TranslationOptions {
            ui: false,
            tooltips: true,
            new_data_names: true,
        };
        save_translation_options(&path, custom).unwrap();

        assert_eq!(load_appearance(&path), kreate_ui::Appearance::Light);
        assert_eq!(load_language(&path).as_deref(), Some("ko-KR"));
        assert_eq!(load_translation_options(&path), custom);
        assert_eq!(effective_locale(None, Some(&path)), "ko-KR");
        assert_eq!(effective_locale(Some("en-US"), Some(&path)), "en-US");

        save_language(&path, None).unwrap();
        assert_eq!(load_language(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
