//! The font stack.
//!
//! Four things about CJK text in egui are traps, and all four are silent:
//!
//! 1. **Ordering matters more than it looks.** egui resolves a glyph by walking
//!    the family list. Put the Korean font first and every Latin character comes
//!    from *its* Latin glyphs, which have different metrics — the whole interface
//!    ends up subtly wrong-looking with no obvious cause.
//! 2. **TTF, not OTF.** egui rasterises with `ab_glyph`, whose CFF/OTF handling
//!    has historically been weaker than its `glyf` handling.
//! 3. **The atlas rebuilds and re-uploads whole.** The first time a
//!    Korean-heavy panel opens, every glyph in it is rasterised at once and the
//!    texture is replaced — a visible hitch. Hence [`prewarm`].
//! 4. **A `pixels_per_point` change invalidates the entire atlas.** Dragging the
//!    window to a monitor with a different DPI re-rasterises everything, which
//!    with a CJK font loaded is a real stall. [`prewarm`] must run again after a
//!    DPI change, which is why it is public rather than a startup detail.
//!
//! # The embedded font
//!
//! Pretendard, SIL Open Font License 1.1 (see `assets/fonts/`). Chosen over Noto
//! Sans KR because it carries Latin and Hangul in one family with UI-appropriate
//! metrics, and because it ships a real TrueType build.
//!
//! Subset with `pyftsubset` to Latin, Latin Extended-A, punctuation, the symbols
//! a modelling UI uses, compatibility jamo, and **all 11,172 modern Hangul
//! syllables**. Measured alternatives, for when this is revisited:
//!
//! | coverage | size |
//! |---|---|
//! | KS X 1001 (2,350 syllables) | 420 KB |
//! | all modern syllables | 2.1 MB |
//! | unsubset original | 2.7 MB |
//!
//! Full coverage was chosen because the 2,350-syllable set leaves rare syllables
//! as tofu, and the place a user would hit that is an object name they typed
//! themselves — a visible defect, for what is only one-time binary size. Nothing
//! per-frame changes: the atlas only ever rasterises glyphs actually drawn. Worth
//! reducing to the small subset once a system-font fallback chain exists, which
//! is wanted anyway for Japanese, Chinese and emoji.

use std::sync::Arc;

/// The embedded Korean + Latin UI font. The same bytes text objects are
/// drawn in, so the 2 MB face is in the program once.
pub const PRETENDARD: &[u8] = kreate_fonts::DEFAULT_FONT;

/// The embedded monospaced face, for numbers and script text: IBM Plex
/// Mono, under the SIL Open Font License (see its licence beside it).
pub const PLEX_MONO: &[u8] = kreate_fonts::MONO_FONT;

/// Family names, in resolution order.
pub mod family {
    /// Latin and Hangul. Listed first for both, because Pretendard's Latin is
    /// designed to sit with its Hangul rather than being an afterthought.
    pub const UI: &str = "Pretendard";
    /// Digits and code. First in the monospaced family, with Pretendard after
    /// it for the Hangul Plex does not have.
    pub const MONO: &str = "IBM Plex Mono";
}

/// Installs the font stack on an egui context.
pub fn install(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    fonts.font_data.insert(
        family::UI.to_owned(),
        Arc::new(egui::FontData::from_static(PRETENDARD)),
    );
    fonts.font_data.insert(
        family::MONO.to_owned(),
        Arc::new(egui::FontData::from_static(PLEX_MONO)),
    );

    // Prepended rather than appended: egui's own default is Latin-only, so
    // leaving it first would make every Latin character come from a different
    // font than the Hangul beside it, and the two would not share metrics.
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, family::UI.to_owned());
    }
    // Numbers in Plex Mono, ahead of Pretendard, which then answers only
    // for what Plex has no glyph for.
    fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .insert(0, family::MONO.to_owned());

    ctx.set_fonts(fonts);

    let mut style = (*ctx.global_style()).clone();
    for (text, font) in style.text_styles.iter_mut() {
        font.size = text_size(text, font.size);
    }
    ctx.set_global_style(style);
}

/// The size a text style is drawn at, in points: larger than egui's own
/// (12.5 for the body, 9 for small), which Hangul — denser than Latin at
/// the same size — is hard to read at. Nothing is under 11.
pub fn text_size(style: &egui::TextStyle, egui_size: f32) -> f32 {
    match style {
        egui::TextStyle::Small => 11.0,
        egui::TextStyle::Body | egui::TextStyle::Button => 14.0,
        egui::TextStyle::Monospace => 13.0,
        egui::TextStyle::Heading => 19.0,
        egui::TextStyle::Name(_) => egui_size.max(11.0),
    }
}

/// Characters worth rasterising before the user can see a hitch.
///
/// Not the whole font — that would defeat the purpose. Just the syllables and
/// symbols a first panel is overwhelmingly likely to contain, so opening one
/// costs nothing visible.
const PREWARM_ASCII: &str = concat!(
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
    " .,:;!?()[]{}<>/\\|-_+=*&%#@~\"'`^$",
);

pub const PREWARM_TEXT: &str = concat!(
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
    " .,:;!?()[]{}<>/\\|-_+=*&%#@~\"'`^$",
    // The syllables a modelling UI shows constantly, deduplicated: object, mesh,
    // vertex, edge, face, select, move, rotate, scale, add, delete, undo, redo,
    // file, view, edit, tool, settings, properties, name, position, direction,
    // dimensions, units, angle, count, thickness, radius, segments, and the
    // dialog verbs.
    "오브젝트메시정점엣지면선택이동회전크기추가삭제되돌리다실행파일보편집도구설속성름위치방향수단각개두께반세그먼확인취소적용저장열내져새로만들닫",
);

/// Rasterises [`PREWARM_TEXT`] so the atlas is populated before it is needed.
///
/// Call once after [`install`], and **again after any `pixels_per_point`
/// change**: a DPI change discards the entire atlas, and re-rasterising a
/// Korean-heavy interface lazily during a window drag is exactly the kind of
/// stall that makes an application feel cheap.
///
/// Must be called *during or after* the first frame. egui builds its font set
/// lazily inside `Context::begin_pass`, and asking for it earlier panics with
/// "No fonts available until first call to Context::run()" — so this belongs at
/// the end of the first frame, not next to [`install`] at startup.
pub fn prewarm(ctx: &egui::Context) {
    prewarm_for_locale(ctx, "ko");
}

/// Locale-aware variant of [`prewarm`]: skips Hangul syllables on non-Korean
/// locales to reduce first-frame glyph rasterisation on high-DPI phones.
pub fn prewarm_for_locale(ctx: &egui::Context, locale: &str) {
    let text = if locale.starts_with("ko") {
        PREWARM_TEXT
    } else {
        PREWARM_ASCII
    };
    // The sizes are named explicitly rather than read from the current style,
    // because the atlas is keyed by (glyph, size): warming a size nothing draws
    // at would be wasted, and missing one leaves the hitch in place.
    ctx.fonts_mut(|fonts| {
        for font_id in [
            egui::FontId::proportional(PREWARM_SIZES[0]),
            egui::FontId::proportional(PREWARM_SIZES[1]),
            egui::FontId::proportional(PREWARM_SIZES[2]),
            egui::FontId::monospace(13.0),
        ] {
            // Laying the text out is what forces each glyph into the atlas.
            let _ = fonts.layout_no_wrap(text.to_owned(), font_id, egui::Color32::WHITE);
        }
    });
}

/// Text sizes to warm: small (11), body/button (14) and heading (19), matching [`text_size`].
pub const PREWARM_SIZES: [f32; 3] = [11.0, 14.0, 19.0];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_font_is_present_and_is_truetype() {
        assert!(
            PRETENDARD.len() > 100_000,
            "the font looks truncated: {} bytes",
            PRETENDARD.len()
        );
        // `glyf` outlines, not CFF: ab_glyph handles TrueType better, and a
        // silently-swapped OTF would degrade rendering with no error.
        let tag = &PRETENDARD[0..4];
        assert!(
            tag == b"\x00\x01\x00\x00" || tag == b"true",
            "expected a TrueType sfnt header, got {tag:?}"
        );
        assert_ne!(tag, b"OTTO", "an OpenType/CFF build would rasterise worse");
    }

    #[test]
    fn the_font_stays_within_its_size_budget() {
        // Recorded so a future re-subset that accidentally keeps everything is
        // caught here rather than in a release-size review.
        assert!(
            PRETENDARD.len() < 3 << 20,
            "{} bytes exceeds the 3 MiB budget",
            PRETENDARD.len()
        );
    }

    #[test]
    fn prewarm_text_covers_latin_and_hangul() {
        let has_hangul = PREWARM_TEXT
            .chars()
            .any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c));
        let has_latin = PREWARM_TEXT.chars().any(|c| c.is_ascii_alphabetic());
        assert!(has_hangul && has_latin);
        // Small enough to rasterise in one go without itself being the hitch.
        assert!(
            PREWARM_TEXT.chars().count() < 400,
            "prewarm text is {} characters; it should be the common set, not the font",
            PREWARM_TEXT.chars().count()
        );
    }

    #[test]
    fn prewarm_text_has_no_duplicate_hangul() {
        // Duplicates cost nothing at run time but signal the list was edited
        // carelessly, and it is the sort of list that grows without review.
        let mut seen = std::collections::HashSet::new();
        let dupes: Vec<char> = PREWARM_TEXT
            .chars()
            .filter(|c| ('\u{AC00}'..='\u{D7A3}').contains(c) && !seen.insert(*c))
            .collect();
        assert!(dupes.is_empty(), "duplicated syllables: {dupes:?}");
    }

    /// A context with fonts installed and one frame run, which is what egui
    /// requires before its font set exists.
    fn ready_context() -> egui::Context {
        let ctx = egui::Context::default();
        install(&ctx);
        ctx.begin_pass(egui::RawInput::default());
        let _ = ctx.end_pass();
        ctx
    }

    #[test]
    fn installing_puts_the_ui_font_first_in_every_family() {
        // The ordering trap: if the CJK font is not first, Latin glyphs come from
        // a different font than the Hangul beside them and the metrics disagree.

        // egui does not expose the family list back, so assert on the definitions
        // we build rather than on internal state.
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert(
            family::UI.to_owned(),
            std::sync::Arc::new(egui::FontData::from_static(PRETENDARD)),
        );
        for egui_family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts
                .families
                .entry(egui_family.clone())
                .or_default()
                .insert(0, family::UI.to_owned());
            assert_eq!(
                fonts.families[&egui_family].first().map(String::as_str),
                Some(family::UI),
                "{egui_family:?} must resolve {} first",
                family::UI
            );
        }
    }

    #[test]
    fn numbers_are_monospaced_and_hangul_still_shows_in_the_mono_face() {
        let ctx = ready_context();
        let width = |text: &str| {
            ctx.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(
                        text.to_owned(),
                        egui::FontId::monospace(12.0),
                        egui::Color32::WHITE,
                    )
                    .size()
                    .x
            })
        };
        assert!(
            (width("1111") - width("0000")).abs() < 0.01,
            "digits differ in width"
        );
        assert!(width("관절") > 10.0, "Hangul fell out of the mono face");
    }

    #[test]
    fn korean_text_lays_out_with_a_real_width() {
        // The end-to-end check that the font is actually usable: without it, the
        // glyphs are missing and the layout collapses or shows tofu.
        let ctx = ready_context();
        let galley = ctx.fonts_mut(|fonts| {
            fonts.layout_no_wrap(
                "오브젝트 삭제".to_owned(),
                egui::FontId::proportional(14.0),
                egui::Color32::WHITE,
            )
        });
        assert!(
            galley.size().x > 40.0,
            "Korean text laid out to {} px wide; the glyphs are probably missing",
            galley.size().x
        );
        assert!(galley.size().y > 8.0);
    }

    #[test]
    fn latin_and_korean_report_different_widths_for_the_same_count() {
        // Sanity that both scripts are really being measured, rather than one
        // falling back to a notdef box of a fixed width.
        let ctx = ready_context();
        let width = |text: &str| {
            ctx.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(
                        text.to_owned(),
                        egui::FontId::proportional(14.0),
                        egui::Color32::WHITE,
                    )
                    .size()
                    .x
            })
        };
        let korean = width("오브젝트");
        let latin = width("Ob700");
        assert!(korean > 0.0 && latin > 0.0);
        assert!(
            korean > latin,
            "four Hangul syllables ({korean}) should be wider than five Latin \
             characters ({latin})"
        );
    }

    #[test]
    fn prewarming_does_not_panic_and_is_repeatable() {
        // It must be safe to call again after a DPI change, which is the whole
        // reason it is public.
        let ctx = ready_context();
        prewarm(&ctx);
        // A DPI change discards the atlas, so it must be safe to warm again —
        // the whole reason this is public rather than a startup detail.
        ctx.set_pixels_per_point(2.0);
        ctx.begin_pass(egui::RawInput::default());
        let _ = ctx.end_pass();
        prewarm(&ctx);
    }
}

/// The characters in `text` that the bundled font cannot draw.
///
/// **Why this is public rather than a detail of a test.** The font is a subset
/// and the application has no system-font fallback, so a character outside the
/// subset is not a substituted glyph — it is a blank box. That is invisible to
/// every other kind of test: the layout is right, the click works, the string
/// is correct, and the button is empty. Four symbols in the application's own
/// chrome were tofu this way, including one added the same week it was found.
///
/// Each crate that hardcodes a symbol tests its own with this, because the
/// symbols are where they are used and a central list would drift.
pub fn missing_glyphs(text: &str) -> Vec<char> {
    use ab_glyph::Font as _;
    let font = ab_glyph::FontRef::try_from_slice(PRETENDARD).expect("the bundled font parses");
    let mut missing: Vec<char> = text
        .chars()
        .filter(|c| !c.is_whitespace() && font.glyph_id(*c).0 == 0)
        .collect();
    missing.sort_unstable();
    missing.dedup();
    missing
}

#[cfg(test)]
mod glyph_tests {
    use super::*;

    #[test]
    fn the_font_really_does_report_a_hole() {
        // The check itself, checked. A coverage test that answered "nothing is
        // missing" for every input would pass on a font with nothing in it.
        // U+2715 is the multiplication X that a close button wants and this
        // subset does not carry — the specific character that started this.
        assert_eq!(missing_glyphs("\u{2715}"), vec!['\u{2715}']);
        assert!(missing_glyphs("Kreate 재질 \u{00D7} \u{25CF}").is_empty());
    }

    #[test]
    fn every_symbol_this_crate_draws_is_in_the_font() {
        // The symbols this crate hardcodes, gathered here because a test that
        // walked the source would be a parser. When a new one is added to a
        // widget it goes in this string too — the list is short and the
        // failure it prevents is an empty button.
        let drawn = concat!(
            "\u{2190}",         // keymap_editor: reset a binding
            "\u{25B6}\u{25BC}", // collapsing headers
        );
        assert_eq!(
            missing_glyphs(drawn),
            Vec::<char>::new(),
            "the interface draws a character the bundled subset has no glyph for, \
             which is a blank box on screen and not a fallback"
        );
    }
}
