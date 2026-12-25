//! F3: find a command by typing its name.
//!
//! Blender's menu search. Every entry of every menu the current mode offers,
//! found by any part of its name, its menu path or its operator id, with its
//! shortcut beside it — which is how a shortcut gets learnt — and run with
//! Enter. The palette does not know what the entries do; the application hands
//! it a list and runs whichever one comes back, through the same path the menu
//! entry would have taken.
//!
//! # Matching
//!
//! Every word typed has to appear, in order of its letters, somewhere in the
//! entry. A word found whole beats one found scattered, and one at the start
//! of a word beats one in the middle, so "ext" finds Extrude before it finds
//! Next. The operator id is searched too, so a Korean interface still answers
//! to the English name a tutorial uses.

use egui::Key;

/// One searchable command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteItem {
    /// What the application calls it back by: the entry's variant id.
    pub key: String,
    pub title: String,
    /// Where it lives: "Mesh / Edge".
    pub path: String,
    /// One sentence, shown for the highlighted entry.
    pub detail: String,
    pub shortcut: String,
    /// Matched but not shown: the operator id, English names.
    pub keywords: String,
    /// Greyed and not runnable, the way the menu entry is.
    pub enabled: bool,
}

/// The palette's strings.
pub struct PaletteText {
    pub placeholder: String,
    pub nothing: String,
}

/// What the palette remembers.
#[derive(Clone, Debug, Default)]
pub struct PaletteState {
    pub open: bool,
    query: String,
    selected: usize,
    /// Focus the field on the frame after opening, once.
    focus: bool,
    /// Keys of the entries run from here, most recent first. Shown first when
    /// nothing is typed, which is Blender's arrangement: what you searched for
    /// last is what you are likeliest to search for again.
    pub recent: Vec<String>,
}

impl PaletteState {
    pub fn open(&mut self) {
        self.open = true;
        self.query.clear();
        self.selected = 0;
        self.focus = true;
    }

    /// Opens with something already typed — for a script, a test, or a
    /// button that means "search for this".
    pub fn open_with(&mut self, query: &str) {
        self.open();
        self.query = query.to_string();
    }

    fn remember(&mut self, key: &str) {
        self.recent.retain(|k| k != key);
        self.recent.insert(0, key.to_string());
        self.recent.truncate(10);
    }
}

/// How well one typed word matches `hay`, or `None` if it does not.
fn word_score(word: &str, hay: &str) -> Option<i32> {
    if let Some(at) = hay.find(word) {
        let starts_word = at == 0
            || hay[..at]
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_alphanumeric());
        return Some(100 - (at as i32).min(50) + if starts_word { 40 } else { 0 });
    }
    // Scattered: every letter, in order.
    let mut letters = hay.chars();
    word.chars().all(|c| letters.any(|h| h == c)).then_some(10)
}

/// Contiguous substring score only (no scattered fallback), used for
/// keyboard-layout typo recovery where scattered single-key hits would be noisy.
fn contiguous_score(word: &str, hay: &str) -> Option<i32> {
    let at = hay.find(word)?;
    let starts_word = at == 0
        || hay[..at]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_alphanumeric());
    Some(90 - (at as i32).min(50) + if starts_word { 35 } else { 0 })
}

/// How well `query` matches an entry, or `None` if some word is missing.
///
/// Words found in the title count double: "delete" should find Delete before
/// it finds an entry whose description mentions deleting. Also matches Korean
/// initial consonants (`ㄷㅊ` -> `돌출`) and 2-beolsik IME mismatches
/// (`ㄷㅌㅅ경ㄷ` -> `extrude`, `ehfcnf` -> `돌출`).
pub fn score(query: &str, item: &PaletteItem) -> Option<i32> {
    let normalized;
    let query = if kreate_i18n::is_normalized(query) {
        query
    } else {
        normalized = kreate_i18n::normalize(query);
        &normalized
    };
    let title = item.title.to_lowercase();
    let rest = format!("{} {}", item.path, item.keywords).to_lowercase();
    let mut total = 0;
    for word in query.to_lowercase().split_whitespace() {
        let mut best = word_score(word, &title)
            .map(|s| s * 2)
            .max(word_score(word, &rest));

        if best.is_none() && kreate_i18n::is_choseong_only(word) {
            let title_cho = kreate_i18n::choseong(&title);
            let rest_cho = kreate_i18n::choseong(&rest);
            best = word_score(word, &title_cho)
                .map(|s| s * 2)
                .max(word_score(word, &rest_cho));
        }

        if best.is_none() && word.chars().count() >= 2 {
            let word_keys = kreate_i18n::to_2beolsik_keys(word);
            if word_keys.len() >= 2 {
                let title_keys = kreate_i18n::to_2beolsik_keys(&title);
                let rest_keys = kreate_i18n::to_2beolsik_keys(&rest);
                best = contiguous_score(&word_keys, &title_keys)
                    .map(|s| s * 2)
                    .max(contiguous_score(&word_keys, &rest_keys));
            }
        }

        total += best?;
    }
    Some(total)
}

/// The entries to show, best first.
pub fn ranked(items: &[PaletteItem], query: &str, recent: &[String]) -> Vec<usize> {
    if query.trim().is_empty() {
        // Recent first, then the menus' own order, with disabled rows below enabled ones.
        let mut out: Vec<usize> = recent
            .iter()
            .filter_map(|k| items.iter().position(|i| &i.key == k))
            .collect();
        for i in 0..items.len() {
            if !out.contains(&i) {
                out.push(i);
            }
        }
        out.sort_by_key(|&i| !items[i].enabled);
        return out;
    }
    let mut scored: Vec<(bool, i32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| score(query, item).map(|s| (item.enabled, s, i)))
        .collect();
    // Enabled first, then best score; ties keep the menus' order, which is stable and learnable.
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    scored.into_iter().map(|(_, _, i)| i).collect()
}

/// Draws the palette if it is open. Returns the entry to run.
pub fn command_palette(
    ctx: &egui::Context,
    state: &mut PaletteState,
    items: &[PaletteItem],
    text: &PaletteText,
) -> Option<usize> {
    if !state.open {
        return None;
    }
    let order = ranked(items, &state.query, &state.recent);
    if state.selected >= order.len() {
        state.selected = order.len().saturating_sub(1);
    }
    let (up, down, page_up, page_down, enter, escape, pointer_moved) = ctx.input(|i| {
        (
            i.key_pressed(Key::ArrowUp),
            i.key_pressed(Key::ArrowDown),
            i.key_pressed(Key::PageUp),
            i.key_pressed(Key::PageDown),
            i.key_pressed(Key::Enter),
            i.key_pressed(Key::Escape),
            i.pointer.delta().length_sq() > 0.0,
        )
    });
    let nav_moved = up || down || page_up || page_down;
    if !order.is_empty() {
        if up {
            state.selected = if state.selected == 0 {
                order.len() - 1
            } else {
                state.selected - 1
            };
        }
        if down {
            state.selected = (state.selected + 1) % order.len();
        }
        if page_up {
            state.selected = state.selected.saturating_sub(8);
        }
        if page_down {
            state.selected = (state.selected + 8).min(order.len() - 1);
        }
    }

    let mut chosen = None;
    let screen = ctx.content_rect();
    let width = (screen.width() - 32.0).clamp(240.0, 560.0);
    let top_y = (screen.min.y + 60.0).min(screen.min.y + (screen.height() * 0.12).max(16.0));
    let list_max_height = (screen.max.y - top_y - 118.0).clamp(120.0, 360.0);
    let area = egui::Area::new(egui::Id::new("command-palette"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(screen.center().x - width / 2.0, top_y))
        .show(ctx, |ui| {
            let theme = crate::theme::from_ui(ui);
            ui.set_max_height((screen.max.y - top_y - 12.0).max(220.0));
            egui::Frame::popup(ui.style())
                .corner_radius(egui::CornerRadius::same(10))
                .stroke(egui::Stroke::new(1.0, theme.border_strong))
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(width);
                    // Search bar row: vector magnifier icon, input field, clear button, result count pill.
                    ui.horizontal(|ui| {
                        let (icon_rect, _) =
                            ui.allocate_exact_size(egui::vec2(18.0, 24.0), egui::Sense::hover());
                        let c = icon_rect.center() + egui::vec2(-1.5, -1.5);
                        let stroke = egui::Stroke::new(1.6, theme.text_dim);
                        ui.painter().circle_stroke(c, 5.2, stroke);
                        ui.painter().line_segment(
                            [c + egui::vec2(3.7, 3.7), c + egui::vec2(7.0, 7.0)],
                            stroke,
                        );

                        let count_w = 34.0;
                        let clear_w = if state.query.is_empty() { 0.0 } else { 22.0 };
                        let input_w = (ui.available_width() - count_w - clear_w - 10.0).max(80.0);
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut state.query)
                                .hint_text(&text.placeholder)
                                .desired_width(input_w),
                        );
                        if state.focus {
                            field.request_focus();
                            state.focus = false;
                        }
                        if field.changed() {
                            if !kreate_i18n::is_normalized(&state.query) {
                                state.query = kreate_i18n::normalize(&state.query);
                            }
                            state.selected = 0;
                        }
                        if !state.query.is_empty() {
                            let (x_rect, x_resp) = ui
                                .allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                            if x_resp.hovered() {
                                ui.painter().rect_filled(x_rect, 4.0, theme.border);
                            }
                            let xc = x_rect.center();
                            let r = 3.6;
                            let xs = egui::Stroke::new(
                                1.5,
                                if x_resp.hovered() {
                                    theme.text
                                } else {
                                    theme.text_dim
                                },
                            );
                            ui.painter()
                                .line_segment([xc + egui::vec2(-r, -r), xc + egui::vec2(r, r)], xs);
                            ui.painter()
                                .line_segment([xc + egui::vec2(-r, r), xc + egui::vec2(r, -r)], xs);
                            if x_resp.clicked() {
                                state.query.clear();
                                state.selected = 0;
                                state.focus = true;
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            egui::Frame::new()
                                .fill(theme.sunken)
                                .stroke(egui::Stroke::new(1.0, theme.border))
                                .corner_radius(4)
                                .inner_margin(egui::Margin::symmetric(6, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(order.len().to_string())
                                            .monospace()
                                            .small()
                                            .color(theme.text_dim),
                                    );
                                });
                        });
                    });

                    crate::context_menu::menu_separator(ui);
                    if order.is_empty() {
                        ui.add_space(6.0);
                        ui.vertical_centered(|ui| {
                            ui.weak(&text.nothing);
                        });
                        ui.add_space(6.0);
                        return;
                    }
                    let row_height = 30.0;
                    let mut scroll = egui::ScrollArea::vertical()
                        .max_height(list_max_height)
                        .auto_shrink([false, true]);
                    if nav_moved {
                        let target_y = state.selected as f32 * (row_height + 2.0);
                        scroll = scroll
                            .vertical_scroll_offset((target_y - list_max_height * 0.45).max(0.0));
                    }
                    // The room for the list was made at the top of the window.
                    // Asking for it here again would send the list back up
                    // there, over the field.
                    scroll.show_rows(ui, row_height, order.len(), |ui, row_range| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for row in row_range {
                            let index = order[row];
                            let item = &items[index];
                            let highlighted = row == state.selected;
                            let sense = if item.enabled {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            };
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), row_height),
                                sense,
                            );
                            // Only move keyboard highlight via hover when the pointer actually
                            // moved, so a stationary cursor never hijacks ArrowUp/ArrowDown.
                            if response.hovered() && pointer_moved && !nav_moved {
                                state.selected = row;
                            }
                            if ui.is_rect_visible(rect) {
                                let p = ui.painter();
                                let active = highlighted
                                    || (item.enabled && pointer_moved && response.hovered());
                                if active {
                                    p.rect_filled(rect, 5.0, theme.accent_wash);
                                    let bar = egui::Rect::from_min_max(
                                        egui::pos2(rect.left() + 1.5, rect.top() + 5.0),
                                        egui::pos2(rect.left() + 4.0, rect.bottom() - 5.0),
                                    );
                                    p.rect_filled(bar, 1.5, theme.accent);
                                }

                                // Right-aligned monospace shortcut keycap badge.
                                let mut right_edge = rect.right() - 8.0;
                                if !item.shortcut.is_empty() {
                                    let s_col = if !item.enabled {
                                        theme.text_dim.gamma_multiply(0.45)
                                    } else if active {
                                        theme.text
                                    } else {
                                        theme.text_dim
                                    };
                                    let sg = p.layout_no_wrap(
                                        item.shortcut.clone(),
                                        egui::FontId::monospace(10.5),
                                        s_col,
                                    );
                                    let bw = sg.size().x + 10.0;
                                    let bh = (sg.size().y + 4.0).clamp(16.0, 22.0);
                                    let brect = egui::Rect::from_min_size(
                                        egui::pos2(right_edge - bw, rect.center().y - bh * 0.5),
                                        egui::vec2(bw, bh),
                                    );
                                    p.rect(
                                        brect,
                                        4.0,
                                        if active { theme.raised } else { theme.sunken },
                                        egui::Stroke::new(
                                            1.0,
                                            if active {
                                                theme.accent.gamma_multiply(0.45)
                                            } else {
                                                theme.border
                                            },
                                        ),
                                        egui::StrokeKind::Inside,
                                    );
                                    p.galley(
                                        egui::pos2(
                                            brect.left() + 5.0,
                                            brect.center().y - sg.size().y * 0.5,
                                        ),
                                        sg,
                                        s_col,
                                    );
                                    right_edge = brect.left() - 8.0;
                                }

                                // Left: command title (bright) + optional category path pill (dim).
                                let left = rect.left() + 10.0;
                                let clip = egui::Rect::from_min_max(
                                    egui::pos2(left, rect.top()),
                                    egui::pos2(right_edge.max(left + 20.0), rect.bottom()),
                                );
                                let cp = p.with_clip_rect(clip);
                                let title_col = if item.enabled {
                                    theme.text
                                } else {
                                    theme.text_dim.gamma_multiply(0.55)
                                };
                                let tg = cp.layout_no_wrap(
                                    item.title.clone(),
                                    egui::FontId::proportional(13.0),
                                    title_col,
                                );
                                let tx = left;
                                cp.galley(
                                    egui::pos2(tx, rect.center().y - tg.size().y * 0.5),
                                    tg.clone(),
                                    title_col,
                                );
                                if !item.path.is_empty() {
                                    let px = tx + tg.size().x + 8.0;
                                    if px + 24.0 < right_edge {
                                        let pg = cp.layout_no_wrap(
                                            item.path.clone(),
                                            egui::FontId::proportional(11.0),
                                            theme.text_dim,
                                        );
                                        let pill = egui::Rect::from_min_size(
                                            egui::pos2(px, rect.center().y - 9.0),
                                            egui::vec2(pg.size().x + 10.0, 18.0),
                                        );
                                        cp.rect_filled(pill, 4.0, theme.sunken.gamma_multiply(0.9));
                                        cp.galley(
                                            egui::pos2(
                                                pill.left() + 5.0,
                                                pill.center().y - pg.size().y * 0.5,
                                            ),
                                            pg,
                                            theme.text_dim,
                                        );
                                    }
                                }
                            }
                            if response.clicked() && item.enabled {
                                chosen = Some(index);
                            }
                        }
                    });
                    if let Some(item) = order.get(state.selected).map(|i| &items[*i]) {
                        if !item.detail.is_empty() {
                            crate::context_menu::menu_separator(ui);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&item.detail)
                                        .small()
                                        .color(theme.text_dim),
                                )
                                .wrap(),
                            );
                        }
                    }
                    // Subtle keyboard navigation footer bar.
                    crate::context_menu::menu_separator(ui);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let draw_key = |ui: &mut egui::Ui, key: &str| {
                            egui::Frame::new()
                                .fill(theme.sunken)
                                .stroke(egui::Stroke::new(1.0, theme.border))
                                .corner_radius(3)
                                .inner_margin(egui::Margin::symmetric(5, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(key)
                                            .monospace()
                                            .size(10.0)
                                            .color(theme.text_dim),
                                    );
                                });
                        };
                        draw_key(ui, "Up/Down");
                        draw_key(ui, "PgUp/PgDn");
                        draw_key(ui, "Enter");
                        draw_key(ui, "Esc");
                    });
                });
        });

    if enter {
        if let Some(item) = order.get(state.selected).map(|i| &items[*i]) {
            if item.enabled {
                chosen = order.get(state.selected).copied();
            }
        }
    }
    let clicked_outside = ctx.input(|i| i.pointer.any_pressed())
        && ctx
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|p| !area.response.rect.contains(p));
    if escape || clicked_outside || chosen.is_some() {
        state.open = false;
    }
    if let Some(index) = chosen {
        state.remember(&items[index].key);
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(key: &str, title: &str, path: &str, keywords: &str) -> PaletteItem {
        PaletteItem {
            key: key.into(),
            title: title.into(),
            path: path.into(),
            detail: String::new(),
            shortcut: String::new(),
            keywords: keywords.into(),
            enabled: true,
        }
    }

    fn items() -> Vec<PaletteItem> {
        vec![
            item("next", "Next Frame", "View", "view.next"),
            item("extrude", "Extrude", "Face", "mesh.extrude_region"),
            item("delete", "Delete", "Object", "object.delete"),
            item("bevel", "Bevel", "Edge", "mesh.bevel"),
            item("cube", "Cube", "Add / Mesh", "object.add_primitive"),
        ]
    }

    #[test]
    fn a_word_at_the_start_of_a_name_beats_one_inside_it() {
        let list = items();
        let order = ranked(&list, "ext", &[]);
        assert_eq!(list[order[0]].key, "extrude", "{order:?}");
        assert!(
            order.iter().any(|i| list[*i].key == "next"),
            "Next was dropped, not ranked"
        );
    }

    #[test]
    fn every_word_has_to_be_there() {
        let list = items();
        let order = ranked(&list, "add cube", &[]);
        assert_eq!(order.len(), 1);
        assert_eq!(list[order[0]].key, "cube");
        assert!(ranked(&list, "add sphere", &[]).is_empty());
    }

    #[test]
    fn the_operator_id_is_searched_too() {
        // A Korean interface still answers to the English name a tutorial
        // uses, because the id is in the keywords.
        let mut list = items();
        list[1].title = "돌출".into();
        let order = ranked(&list, "extrude", &[]);
        assert_eq!(list[order[0]].key, "extrude");
    }

    #[test]
    fn scattered_letters_still_find_something_but_rank_last() {
        let list = items();
        let order = ranked(&list, "bvl", &[]);
        assert_eq!(list[order[0]].key, "bevel");
        assert!(score("bvl", &list[3]) < score("bev", &list[3]));
    }

    #[test]
    fn nothing_typed_lists_recent_first_then_the_menus_order() {
        let list = items();
        let order = ranked(&list, "", &["bevel".into(), "cube".into()]);
        let keys: Vec<&str> = order.iter().map(|i| list[*i].key.as_str()).collect();
        assert_eq!(keys, vec!["bevel", "cube", "next", "extrude", "delete"]);
    }

    #[test]
    fn remembering_moves_to_the_front_without_duplicates() {
        let mut state = PaletteState::default();
        for key in ["a", "b", "a"] {
            state.remember(key);
        }
        assert_eq!(state.recent, vec!["a".to_string(), "b".to_string()]);
        for i in 0..20 {
            state.remember(&i.to_string());
        }
        assert_eq!(state.recent.len(), 10, "the list grows without bound");
    }

    #[test]
    fn korean_choseong_and_ime_mismatch_find_the_command() {
        let mut list = items();
        list[1].title = "돌출".into();
        list[3].title = "베벨".into();

        // Choseong search: ㄷㅊ -> 돌출
        let order = ranked(&list, "ㄷㅊ", &[]);
        assert_eq!(list[order[0]].key, "extrude");

        // Korean IME left on while typing "extrude" (ㄷㅌㅅ경ㄷ)
        let order = ranked(&list, "ㄷㅌㅅ경ㄷ", &[]);
        assert_eq!(list[order[0]].key, "extrude");

        // English mode left on while typing "돌출" (ehfcnf)
        let order = ranked(&list, "ehfcnf", &[]);
        assert_eq!(list[order[0]].key, "extrude");
    }

    #[test]
    fn palette_expands_again_after_empty_search() {
        let ctx = egui::Context::default();
        let list: Vec<PaletteItem> = (0..10)
            .map(|i| item(&format!("op{i}"), &format!("Command {i}"), "Object", ""))
            .collect();
        let text = PaletteText {
            placeholder: "Search".into(),
            nothing: "Nothing matches".into(),
        };
        let mut state = PaletteState::default();
        state.open_with("zzzz");
        let run_pass = |state: &mut PaletteState| {
            for _ in 0..2 {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1024.0, 720.0),
                    )),
                    ..Default::default()
                };
                let _ = ctx.run_ui(raw, |ui| {
                    let _ = command_palette(ui.ctx(), state, &list, &text);
                });
            }
            ctx.memory(|m| m.area_rect(egui::Id::new("command-palette")))
                .expect("palette area rect")
        };

        let empty_rect = run_pass(&mut state);
        assert!(empty_rect.height() < 160.0, "empty rect was {empty_rect:?}");

        state.open();
        let full_rect = run_pass(&mut state);
        assert!(
            full_rect.height() > 180.0,
            "restored palette stayed crushed at {full_rect:?}"
        );
    }

    #[test]
    fn the_list_starts_below_the_field() {
        let ctx = egui::Context::default();
        let list: Vec<PaletteItem> = (0..10)
            .map(|i| item(&format!("op{i}"), &format!("Command {i}"), "Object", ""))
            .collect();
        let text = PaletteText {
            placeholder: "Search".into(),
            nothing: "Nothing matches".into(),
        };
        let mut state = PaletteState::default();
        state.open_with("command");
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1024.0, 720.0),
                )),
                ..Default::default()
            };
            shapes = ctx
                .run_ui(raw, |ui| {
                    let _ = command_palette(ui.ctx(), &mut state, &list, &text);
                })
                .shapes;
        }
        let place = |wanted: &str| {
            shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == wanted => {
                        Some(t.galley.rect.translate(t.pos.to_vec2()))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{wanted} was not drawn"))
        };
        let (field, first) = (place("command"), place("Command 0"));
        assert!(
            first.top() >= field.bottom() + 4.0,
            "the first row, {first:?}, lies over the field, {field:?}"
        );
    }
}
