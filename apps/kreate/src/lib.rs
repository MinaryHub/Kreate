//! The parts of the application that are worth testing on their own.
//!
//! A library target beside the binary, so integration tests can drive the shell
//! — panels, the view model, the composite path — without a window. An
//! executable-only crate cannot be imported by a test, and the seam between the
//! interface and the viewport is precisely where a defect would otherwise be
//! invisible to everything except a human looking at the screen.

pub mod ai_api;
pub mod ai_keys;
pub mod android;
pub mod appcall;
pub mod assembly;
pub mod assets;
pub mod attach;
pub mod breadcrumbs;
pub mod bridge;
pub mod building;
pub mod chatlog;
pub mod claude;
pub mod configtable;
pub mod connect;
pub mod crashreport;
pub mod described;
pub mod desktop;
pub mod docfile;
pub mod dragpreview;
pub mod driven;
pub mod environment;
pub mod evaluate;
pub mod expr;
pub mod exr;
pub mod featureform;
pub mod featurepick;
pub mod feedback;
pub mod footage;
pub mod formats;
pub mod generate;
pub mod glyphs;
pub mod gpu_sync;
pub mod http;
pub mod korchestra;
pub mod lamps;
pub mod logs;
pub mod lux;
pub mod make_motion;
pub mod material_preview;
pub mod materials;
pub mod meshcheck;
pub mod modal;
pub mod mode;
pub mod motion;
pub mod movement;
pub mod nvidia;
pub mod objaverse;
pub mod ollama;
pub mod onion;
pub mod oplist;
pub mod overlaid;
pub mod pick;
pub mod pictures;
pub mod playback;
pub mod prefs;
pub mod proportions;
pub mod relight;
pub mod renders;
pub mod rigcheck;
pub mod scenelights;
pub mod sculptview;
pub mod sheets;
pub mod shelf;
pub mod shell;
pub mod silhouette;
pub mod sketchfab;
pub mod sketching;
pub mod snap;
pub mod sounds;
pub mod splash;
pub mod startup;
pub mod stills;
pub mod talk;
pub mod touch;
pub mod traced;
pub mod update;
pub mod uvmodal;
pub mod uvview;
pub mod version;
pub mod video;
pub mod walk;
pub mod wallpen;
pub mod youtube;

/// The recently run operator ids, for the crash report.
///
/// Re-exported at the crate root because the panic hook is the only consumer and
/// spelling out the module there adds nothing.
pub fn recent_operators() -> Vec<&'static str> {
    breadcrumbs::recent()
}
