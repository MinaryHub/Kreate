//! The Claude panel: a conversation with Claude about the open document.
//!
//! Claude works on the document through the same connector an outside client
//! uses — every edit is an operator, every operator an undo step — so what this
//! editor draws is only the conversation: what was asked, what Claude said, and
//! a line for each tool it reached for.
//!
//! The crate cannot run a process, so the application owns the conversation
//! and the child behind it. What the panel owns is the text being typed; what
//! it hands back is a [`Command::ChatSend`], [`Command::ChatStop`] or
//! [`Command::ChatNew`] — and [`Command::ChatAttach`] and
//! [`Command::ChatDetach`] for what goes with the next message, which the
//! application holds too: it reads the files, and the clipboard.
//!
//! The box takes words at any time, also in the middle of an answer. Whether
//! the assistant can hear them then is the application's to know; what has to
//! wait is shown over the box until it goes.

use egui::Ui;

use crate::{Command, CommandQueue};

/// One entry in the conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatRole {
    /// What the user typed.
    User,
    /// What Claude said.
    Claude,
    /// A tool Claude used, and what it was given.
    Tool,
    /// Something went wrong: a tool failed, or Claude could not be reached.
    Error,
    /// A note that is neither: "stopped".
    Note,
    /// What one answer changed in the document, with a button that takes
    /// the whole of it back. The number is the answer's, for
    /// [`Command::ChatRevertTurn`].
    Turn(usize),
}

/// Who the panel talks to Claude as, for the line at its top.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ChatAccount {
    #[default]
    Checking,
    /// Signed in: the account's address, and a line about it (organisation,
    /// plan).
    SignedIn {
        email: String,
        detail: String,
    },
    SignedOut,
    /// Signing in: the page's address once the CLI has said it; or in a
    /// terminal the assistant's program was opened in, where there is no
    /// code to paste here.
    SigningIn {
        url: Option<String>,
        terminal: bool,
    },
    /// Claude Code cannot be used: why.
    Unavailable(String),
}

/// Something attached to the next message, as the panel shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatAttachment {
    pub name: String,
    /// After the name: "1200 × 800", "PDF, 1.2 MB".
    pub detail: String,
}

/// What an assistant is at, as far as it says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ChatDoing {
    /// What the conversation's last line says.
    #[default]
    Working,
    /// Thinking: what it has said of it so far.
    Thinking(String),
    /// Writing a call of this tool.
    Calling(String),
}

/// An answer being written, as the panel shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatWork {
    pub doing: ChatDoing,
    /// What was said meanwhile and goes when the answer has ended.
    pub waiting: Option<String>,
}

impl ChatWork {
    /// More of what the assistant is thinking.
    pub fn thinks(&mut self, words: &str) {
        let ChatDoing::Thinking(thought) = &mut self.doing else {
            self.doing = ChatDoing::Thinking(words.to_string());
            return;
        };
        thought.push_str(words);
        // One sentence of it is shown.
        if thought.len() > 8192 {
            let tail = thought.ceil_char_boundary(thought.len() - 2048);
            thought.drain(..tail);
        }
    }
}

/// The sentence a thought has come to: the one being written, once there is
/// something of it to read, and until then the one before.
fn latest_thought(thought: &str) -> String {
    let marks = ['*', '`', '#'];
    let plain: Vec<char> = thought.chars().filter(|c| !marks.contains(c)).collect();
    let (mut last, mut start) = (String::new(), 0);
    let words = |chars: &[char]| {
        let text: String = chars.iter().collect();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    for (i, c) in plain.iter().enumerate() {
        let stop = matches!(c, '.' | '?' | '!' | ':')
            && plain.get(i + 1).is_none_or(|next| next.is_whitespace());
        if stop || matches!(c, '\n' | '。') {
            let sentence = words(&plain[start..=i]);
            if !sentence.is_empty() {
                last = sentence;
            }
            start = i + 1;
        }
    }
    let begun = words(&plain[start..]);
    if last.is_empty() || begun.chars().count() >= 24 {
        begun
    } else {
        last
    }
}

/// The panel's translated strings.
pub struct ChatText {
    /// The button that picks files to attach, and what hovering it says.
    pub attach: String,
    pub attach_hint: String,
    /// The button that attaches the current 3D selection, and its tooltip.
    pub attach_selection: String,
    pub attach_selection_hint: String,
    /// What hovering an attachment's remove button says.
    pub remove: String,
    /// Shown in the empty input box, and while an answer is being written.
    pub placeholder: String,
    pub placeholder_working: String,
    /// Before what waits for the answer to end, and what hovering the button
    /// says that takes it back.
    pub waiting: String,
    pub take_back: String,
    /// Shown when nothing has been said yet.
    pub empty: String,
    pub send: String,
    pub stop: String,
    pub new_chat: String,
    /// The buttons that open the kept conversations and save this one.
    pub history: String,
    pub export: String,
    /// Shown while Claude is answering.
    pub working: String,
    pub checking: String,
    pub signed_out: String,
    pub sign_in: String,
    pub sign_out: String,
    /// Shown while the browser is open for signing in.
    pub signing_in: String,
    /// What signing in says when it happens in a terminal.
    pub signing_in_terminal: String,
    pub open_sign_in: String,
    pub code_hint: String,
    pub code_submit: String,
    pub cancel: String,
    /// The button under an answer's changes, and its hover.
    pub revert: String,
    pub revert_hint: String,
    /// The menu item that copies a message, or a block of code in one.
    pub copy: String,
    /// The row a run of tool calls folds under; `{count}` is how many.
    pub tools: String,
    /// The model list's entry for the assistant's own default, the box that
    /// takes another model's name, and what hovering the list says.
    pub model_default: String,
    pub model_other: String,
    pub model_hint: String,
    /// What the effort list is called, and what hovering it says.
    pub effort: String,
    pub effort_hint: String,
    /// Things to ask, offered while nothing has been said: a click puts one
    /// in the box, to send or to change first.
    pub suggestions: Vec<String>,
    /// The API keys: the button that shows them, what is said of each — held
    /// (`{tail}` its last characters) or not — the field, its buttons, the
    /// link to where one is made, and the note under them.
    pub keys: String,
    pub key_held: String,
    pub key_none: String,
    pub key_placeholder: String,
    pub key_save: String,
    pub key_forget: String,
    pub key_get: String,
    pub key_note: String,
    pub key_url_label: String,
    pub key_url_reset: String,
    pub key_invalid_hint: String,
}

/// An assistant's API key as the panel shows it: never the key itself.
pub struct ChatKey {
    /// Whose key: "Claude (Anthropic)".
    pub label: String,
    /// The held key's last characters, when one is held.
    pub held: Option<String>,
    /// Where one is made.
    pub console: String,
    /// Custom Base URL override saved for this service, if any.
    pub base_url: Option<String>,
    /// Default HTTPS API base URL shown as placeholder.
    pub default_base_url: String,
    /// Whether this service requires an API key directly (no CLI login).
    pub key_only: bool,
}

/// Which assistants the panel can talk to, and which it is talking to.
pub struct ChatProviders<'a> {
    pub names: &'a [&'a str],
    pub current: usize,
    /// The models the assistant can answer with; empty when there is no
    /// choice. An empty name is the assistant's own default.
    pub models: &'a [String],
    pub model: usize,
    /// Whether a model the list does not have can be typed: the assistants
    /// whose program takes any name (not Ollama, which has what it has).
    pub other: bool,
    /// How hard the assistant can be told to think, as the panel words
    /// them, its own default first; empty when its program gives no say.
    pub efforts: &'a [String],
    pub effort: usize,
    /// Whether there is an account to sign out of: not a model on this
    /// computer, nor an API key, which is forgotten under API keys.
    pub leaves: bool,
}

/// The panel itself. `input` is what is being typed; Enter sends it and
/// Shift+Enter starts a new line. `attachments` go with the next message;
/// `work` is the answer being written, if one is. Returns whether the input
/// box has the keyboard, which is when the application takes Ctrl+V for a
/// picture or files on the clipboard — egui pastes only text.
#[allow(clippy::too_many_arguments)]
pub fn chat(
    ui: &mut Ui,
    text: &ChatText,
    providers: &ChatProviders<'_>,
    keys: &[ChatKey],
    account: &ChatAccount,
    messages: &[ChatMessage],
    attachments: &[ChatAttachment],
    input: &mut String,
    code: &mut String,
    work: Option<&ChatWork>,
    queue: &mut CommandQueue,
) -> bool {
    let theme = crate::theme::from_ui(ui);
    let busy = work.is_some();
    let input_id = egui::Id::new("kreate-chat-input");
    let keys_open_id = ui.id().with("chat-keys-open");
    // Auto-open the API keys drawer once when switching to a key-only provider
    // (such as EXAONE) that has no key yet, while still letting the user close it.
    let auto_open_id = ui.id().with("chat-keys-auto-opened");
    let key_only_unavailable = matches!(account, ChatAccount::Unavailable(_))
        && keys.get(providers.current).is_some_and(|k| k.key_only);
    if key_only_unavailable {
        let already: Option<usize> = ui.data(|d| d.get_temp(auto_open_id)).flatten();
        if already != Some(providers.current) {
            ui.data_mut(|d| {
                d.insert_temp(keys_open_id, true);
                d.insert_temp(auto_open_id, Some(providers.current));
            });
        }
    } else {
        ui.data_mut(|d| d.remove::<Option<usize>>(auto_open_id));
    }
    // How long the answer in progress has been coming, for the line that
    // says it is: a spinner alone says nothing of a long think.
    let since_id = egui::Id::new("kreate-chat-busy-since");
    let now = ui.input(|i| i.time);
    let waited = if busy {
        let since: f64 = ui.data_mut(|d| *d.get_temp_mut_or(since_id, now));
        (now - since).max(0.0) as u64
    } else {
        ui.data_mut(|d| d.remove::<f64>(since_id));
        0
    };

    // On very short viewports (e.g. phone landscape with the soft keyboard
    // raised, ~120dp available), tuck away the provider toolbar and signed-in
    // status line while typing so the composer stays completely clear of the IME.
    let ultra_compact = ui.available_height() < 160.0;
    if !ultra_compact {
        // Which assistant, first: changing it starts a new conversation, so not
        // while one is answering or signing in.
        let settled = !busy && !matches!(account, ChatAccount::SigningIn { .. });
        let shown = |name: &str| match name {
            "" => text.model_default.clone(),
            name => name.to_string(),
        };
        let one_of = |names: &[String], at: usize| names.get(at).cloned().unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(settled, |ui| {
                let current = providers
                    .names
                    .get(providers.current)
                    .copied()
                    .unwrap_or("");
                let model = shown(&one_of(providers.models, providers.model));
                let effort = one_of(providers.efforts, providers.effort);
                let effort = format!("{}: {effort}", text.effort);
                let pickers = [
                    (current, 110.0),
                    (
                        &model,
                        if providers.models.is_empty() {
                            0.0
                        } else {
                            140.0
                        },
                    ),
                    (
                        &effort,
                        if providers.efforts.is_empty() {
                            0.0
                        } else {
                            124.0
                        },
                    ),
                ];
                let widths = picker_widths(ui, &pickers);
                egui::ComboBox::from_id_salt("chat-provider")
                    .width(widths[0])
                    // i18n-exempt: an assistant's name
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        crate::context_menu::style_menu_popup(ui, false);
                        for (index, name) in providers.names.iter().enumerate() {
                            // i18n-exempt: an assistant's name
                            if crate::context_menu::menu_choice_row(
                                ui,
                                name,
                                index == providers.current,
                                true,
                            )
                            .clicked()
                                && index != providers.current
                            {
                                queue.push(Command::ChatProvider { index });
                            }
                        }
                    });
                if !providers.models.is_empty() {
                    let other_id = ui.id().with("chat-model-other");
                    row_for(ui, widths[1]);
                    egui::ComboBox::from_id_salt("chat-model")
                        .width(widths[1])
                        // Open until a click outside: closing on any click, it
                        // closed on the click into the box for another name.
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        // i18n-exempt: a model's name
                        .selected_text(&model)
                        .show_ui(ui, |ui| {
                            crate::context_menu::style_menu_popup(ui, false);
                            for (index, name) in providers.models.iter().enumerate() {
                                // i18n-exempt: a model's name
                                if crate::context_menu::menu_choice_row(
                                    ui,
                                    &shown(name),
                                    index == providers.model,
                                    true,
                                )
                                .clicked()
                                {
                                    if index != providers.model {
                                        queue.push(Command::ChatModel { index });
                                    }
                                    ui.close();
                                }
                            }
                            if providers.other {
                                crate::context_menu::menu_separator(ui);
                                let mut typed: String =
                                    ui.data_mut(|d| d.get_temp(other_id)).unwrap_or_default();
                                let field = ui.add(
                                    egui::TextEdit::singleline(&mut typed)
                                        .hint_text(&text.model_other)
                                        .desired_width(160.0),
                                );
                                if field.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    && !typed.trim().is_empty()
                                {
                                    queue.push(Command::ChatModelName {
                                        name: typed.trim().to_string(),
                                    });
                                    typed.clear();
                                    ui.close();
                                }
                                ui.data_mut(|d| d.insert_temp(other_id, typed));
                            }
                        })
                        .response
                        .on_hover_text(&text.model_hint);
                }
                // How hard it thinks: beside the model, which it goes with.
                if !providers.efforts.is_empty() {
                    row_for(ui, widths[2]);
                    egui::ComboBox::from_id_salt("chat-effort")
                        .width(widths[2])
                        .selected_text(&effort)
                        .show_ui(ui, |ui| {
                            crate::context_menu::style_menu_popup(ui, false);
                            for (index, name) in providers.efforts.iter().enumerate() {
                                if crate::context_menu::menu_choice_row(
                                    ui,
                                    name.as_str(),
                                    index == providers.effort,
                                    true,
                                )
                                .clicked()
                                    && index != providers.effort
                                {
                                    queue.push(Command::ChatEffort { index });
                                }
                            }
                        })
                        .response
                        .on_hover_text(&text.effort_hint);
                }
            });
            // To the right when they fit beside the assistant, else on a row
            // of their own.
            let mut buttons = |ui: &mut Ui| {
                if ui
                    .add_enabled(
                        !messages.is_empty() && !busy,
                        egui::Button::new(&text.new_chat),
                    )
                    .clicked()
                {
                    queue.push(Command::ChatNew);
                }
                if ui
                    .add_enabled(
                        !messages.is_empty(),
                        egui::Button::new(&text.export).frame(false),
                    )
                    .clicked()
                {
                    queue.push(Command::ChatExport);
                }
                if ui
                    .add(egui::Button::new(&text.history).frame(false))
                    .clicked()
                {
                    queue.push(Command::ChatHistory);
                }
                let open: bool = ui.data(|d| d.get_temp(keys_open_id)).unwrap_or(false);
                if ui
                    .add(egui::Button::new(&text.keys).selected(open))
                    .clicked()
                {
                    ui.data_mut(|d| d.insert_temp(keys_open_id, !open));
                }
            };
            // As wide as their words, measured, not guessed: a fixed figure was
            // outgrown when API keys joined them, and the buttons were drawn over
            // the model's name.
            let pad = ui.spacing().button_padding.x * 2.0 + ui.spacing().item_spacing.x;
            let needed: f32 = [&text.new_chat, &text.export, &text.history, &text.keys]
                .iter()
                .map(|label| label_width(ui, label) + pad)
                .sum();
            // What is left of the row after the pickers: a wrapping row reports
            // its whole width as available.
            let room = ui.max_rect().max.x - ui.cursor().min.x;
            if room >= needed {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), buttons);
            } else {
                ui.end_row();
                buttons(ui);
            }
        });
    }
    if !ultra_compact || !matches!(account, ChatAccount::SignedIn { .. }) {
        draw_account(
            ui,
            &theme,
            text,
            account,
            providers.leaves,
            keys_open_id,
            code,
            queue,
        );
    }
    if ui
        .data(|d| d.get_temp::<bool>(keys_open_id))
        .unwrap_or(false)
    {
        let keys_max_h = (ui.available_height() * 0.55).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt(ui.id().with("chat-keys-scroll"))
            .min_scrolled_height(0.0)
            .max_height(keys_max_h)
            .show(ui, |ui| {
                draw_keys(ui, &theme, text, keys, queue);
            });
    }
    if !ultra_compact {
        ui.separator();
    }

    // Compact mobile sheets (e.g. phone with the soft keyboard raised) keep
    // the composer bounded so growing text never shakes or crowds out the sheet.
    let avail_h = ui.available_height();
    let very_compact = ultra_compact || avail_h < 180.0;
    let compact_composer = avail_h < 280.0;

    // The input along the bottom, laid out first so the conversation
    // takes exactly what is left above it.
    let focused = egui::Panel::bottom(ui.id().with("claude-chat-composer"))
        .frame(egui::Frame::NONE)
        .resizable(false)
        .show_separator_line(false)
        .show(ui, |ui| {
            // What was said and has yet to go.
            if let Some(waiting) = work.and_then(|w| w.waiting.as_deref()) {
                draw_waiting(ui, &theme, text, waiting, queue);
            }
            // What goes with the next message.
            if !attachments.is_empty() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for (index, a) in attachments.iter().enumerate() {
                        egui::Frame::new()
                            .fill(theme.accent_wash)
                            .corner_radius(10.0)
                            .inner_margin(egui::Margin::symmetric(8, 2))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    // i18n-exempt: a file's own name, and its size
                                    ui.label(egui::RichText::new(&a.name).color(theme.text));
                                    ui.label(
                                        egui::RichText::new(&a.detail)
                                            .small()
                                            .color(theme.text_faint),
                                    );
                                    // i18n-exempt: a close mark
                                    if ui.small_button("×").on_hover_text(&text.remove).clicked() {
                                        queue.push(Command::ChatDetach { index });
                                    }
                                });
                            });
                    }
                });
            }
            ui.add_space(if very_compact { 2.0 } else { 4.0 });
            let id = input_id;
            let mut focused = ui.memory(|m| m.has_focus(id));
            egui::Frame::new()
                .fill(theme.raised)
                .stroke(egui::Stroke::new(
                    1.0,
                    if focused {
                        theme.accent
                    } else {
                        theme.border_strong
                    },
                ))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(8, if very_compact { 4 } else { 6 }))
                .show(ui, |ui| {
                    let desired_rows = if very_compact {
                        1
                    } else if compact_composer {
                        2
                    } else {
                        3
                    };
                    let max_input_h = if very_compact {
                        36.0
                    } else if compact_composer {
                        68.0
                    } else {
                        140.0
                    };
                    let response = egui::ScrollArea::vertical()
                        .id_salt(ui.id().with("claude-chat-input-scroll"))
                        .min_scrolled_height(0.0)
                        .max_height(max_input_h)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(input)
                                    .id(id)
                                    .frame(egui::Frame::NONE)
                                    .margin(egui::Margin::ZERO)
                                    .desired_rows(desired_rows)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(if busy {
                                        &text.placeholder_working
                                    } else {
                                        &text.placeholder
                                    })
                                    // Enter sends; Shift+Enter is the new line.
                                    .return_key(egui::KeyboardShortcut::new(
                                        egui::Modifiers::SHIFT,
                                        egui::Key::Enter,
                                    )),
                            )
                        })
                        .inner;
                    focused = response.has_focus();
                    // Up in an empty box brings back what was last said, to send
                    // again or to change — as a shell's history does.
                    if response.has_focus()
                        && input.is_empty()
                        && ui.input(|i| i.key_pressed(egui::Key::ArrowUp))
                    {
                        if let Some(last) = messages.iter().rev().find(|m| m.role == ChatRole::User)
                        {
                            *input = last.text.clone();
                        }
                    }
                    let entered = response.has_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
                    // Something attached is worth sending without a word, unless the
                    // selected assistant is unavailable (e.g. missing an API key).
                    let something = (!input.trim().is_empty() || !attachments.is_empty())
                        && !matches!(account, ChatAccount::Unavailable(_));
                    ui.horizontal(|ui| {
                        if ui
                            .add(egui::Button::new(&text.attach).frame(false))
                            .on_hover_text(&text.attach_hint)
                            .clicked()
                        {
                            queue.push(Command::ChatAttach);
                        }
                        if !text.attach_selection.is_empty()
                            && ui
                                .add(egui::Button::new(&text.attach_selection).frame(false))
                                .on_hover_text(&text.attach_selection_hint)
                                .clicked()
                        {
                            queue.push(Command::ChatAttachSelection);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // Send stays where it is while there is a Stop:
                            // neither is ever under a hand that meant the other.
                            let room = ui.available_width() - ui.spacing().item_spacing.x;
                            let wide = if busy { room / 2.0 } else { room };
                            let least = egui::vec2(wide.clamp(0.0, 64.0), 0.0);
                            let (ink, fill) = if something {
                                (theme.base, theme.accent)
                            } else {
                                (theme.text_faint, theme.sunken)
                            };
                            let label = egui::RichText::new(&text.send).color(ink);
                            let send = egui::Button::new(label).fill(fill).min_size(least);
                            let clicked = ui.add_enabled(something, send).clicked();
                            if busy {
                                let stop = egui::Button::new(&text.stop).min_size(least);
                                if ui.add(stop).clicked() {
                                    queue.push(Command::ChatStop);
                                }
                            }
                            if (clicked || entered) && something {
                                queue.push(Command::ChatSend {
                                    text: std::mem::take(input).trim().to_string(),
                                });
                                response.request_focus();
                            }
                        });
                    });
                });
            ui.add_space(2.0);
            focused
        })
        .inner;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .min_scrolled_height(0.0)
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.add_space(4.0);
            if messages.is_empty() {
                if let Some(ask) = draw_empty(ui, &theme, text) {
                    *input = ask;
                    ui.memory_mut(|m| m.request_focus(input_id));
                }
            }
            let mut index = 0;
            while index < messages.len() {
                // A run of tool lines folds into one row: what Claude did is
                // worth a glance, not a page.
                if messages[index].role == ChatRole::Tool {
                    let end = messages[index..]
                        .iter()
                        .position(|m| m.role != ChatRole::Tool)
                        .map_or(messages.len(), |n| index + n);
                    draw_tools(ui, &theme, text, index, &messages[index..end]);
                    index = end;
                    continue;
                }
                draw_message(ui, &theme, text, &messages[index], queue);
                index += 1;
            }
            if let Some(work) = work {
                ui.add_space(8.0);
                draw_work(ui, &theme, text, work, messages.last(), waited);
                // The clock moves while nothing else does.
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(500));
            }
            ui.add_space(6.0);
        });

    focused
}

/// How wide a button's words are.
fn label_width(ui: &Ui, words: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    ui.fonts_mut(|f| f.layout_no_wrap(words.to_string(), font, egui::Color32::WHITE))
        .size()
        .x
}

/// How wide the pickers of the top row are, each given by its words and the
/// width it likes to have (none: it is not there): that, or as wide as what
/// it says where the row has no room for all of them so.
fn picker_widths(ui: &Ui, pickers: &[(&str, f32); 3]) -> [f32; 3] {
    let spacing = ui.spacing();
    let around = spacing.icon_spacing + spacing.icon_width + 2.0 * spacing.button_padding.x;
    let gap = spacing.item_spacing.x;
    let least = pickers.map(|(words, likes)| match likes > 0.0 {
        true => label_width(ui, words) + around,
        false => 0.0,
    });
    let mut widths = least;
    for (width, (_, likes)) in widths.iter_mut().zip(pickers) {
        *width = width.max(*likes);
    }
    let there = widths.iter().filter(|width| **width > 0.0).count();
    let row = widths.iter().sum::<f32>() + gap * there.saturating_sub(1) as f32;
    match row <= ui.max_rect().width() {
        true => widths,
        false => least,
    }
}

/// Goes to the next row when there is no room in this one for a picker of
/// this width. A wrapping row takes one wherever it begins, past the panel's
/// edge, and then everything under it is laid out as wide and cut off there.
fn row_for(ui: &mut Ui, width: f32) {
    let row = ui.max_rect();
    let at = ui.cursor().min.x;
    if at > row.min.x && at + width > row.max.x {
        ui.end_row();
    }
}

/// Under the conversation while an answer is being written: how long it has
/// been, the tool being called or waited on, and what the assistant thinks.
fn draw_work(
    ui: &mut Ui,
    theme: &crate::Theme,
    text: &ChatText,
    work: &ChatWork,
    last: Option<&ChatMessage>,
    waited: u64,
) {
    let tool = match &work.doing {
        ChatDoing::Working => last
            .filter(|m| m.role == ChatRole::Tool)
            .and_then(|m| m.text.split(':').next())
            .unwrap_or(""),
        ChatDoing::Thinking(_) => "",
        ChatDoing::Calling(tool) => tool,
    };
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(egui::RichText::new(&text.working).color(theme.text_dim));
        let mut said = if waited >= 60 {
            format!("{}:{:02}", waited / 60, waited % 60)
        } else {
            format!("{waited} s")
        };
        if !tool.trim().is_empty() {
            said = format!("{said} · {}", tool.trim());
        }
        // i18n-exempt: a time and a tool's name
        ui.label(egui::RichText::new(said).small().color(theme.text_faint));
    });
    if let ChatDoing::Thinking(thought) = &work.doing {
        let thought = egui::RichText::new(latest_thought(thought))
            .small()
            .italics()
            .color(theme.text_faint);
        // i18n-exempt: the assistant's own words
        ui.add(egui::Label::new(thought).truncate());
    }
}

/// Over the box: what was said in the middle of an answer and goes when it
/// has ended, with a button that puts it back in the box.
fn draw_waiting(
    ui: &mut Ui,
    theme: &crate::Theme,
    text: &ChatText,
    waiting: &str,
    queue: &mut CommandQueue,
) {
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(theme.sunken)
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // i18n-exempt: a close mark
                    let back = ui.small_button("×").on_hover_text(&text.take_back);
                    if back.clicked() {
                        queue.push(Command::ChatTakeBack);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(&text.waiting).color(theme.text_faint));
                        let words = waiting.split_whitespace().collect::<Vec<_>>().join(" ");
                        // i18n-exempt: the user's own words
                        let words = egui::RichText::new(words).color(theme.text_dim);
                        ui.add(egui::Label::new(words).truncate());
                    });
                });
            });
        });
}

/// What the panel says before anything has been said, and a few things to
/// ask: the one clicked, to go in the box.
fn draw_empty(ui: &mut Ui, theme: &crate::Theme, text: &ChatText) -> Option<String> {
    let mut picked = None;
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.set_max_width(320.0_f32.min(ui.available_width()));
        egui::Frame::new()
            .fill(theme.sunken)
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(&text.empty).color(theme.text_dim)).wrap(),
                );
            });
        ui.add_space(8.0);
        for ask in &text.suggestions {
            let button = egui::Button::new(egui::RichText::new(ask).small().color(theme.text_dim))
                .wrap()
                .min_size(egui::vec2(ui.available_width(), 0.0));
            if ui.add(button).clicked() {
                picked = Some(ask.clone());
            }
            ui.add_space(2.0);
        }
    });
    picked
}

/// A run of tool lines, folded under one row that counts them.
fn draw_tools(
    ui: &mut Ui,
    theme: &crate::Theme,
    text: &ChatText,
    first: usize,
    tools: &[ChatMessage],
) {
    let title = text.tools.replace("{count}", &tools.len().to_string());
    ui.add_space(2.0);
    egui::CollapsingHeader::new(egui::RichText::new(title).small().color(theme.text_faint))
        .id_salt(("chat-tools", first))
        .default_open(false)
        .show(ui, |ui| {
            for tool in tools {
                // i18n-exempt: a tool's name and its input are API text
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&tool.text)
                            .monospace()
                            .small()
                            .color(theme.text_faint),
                    )
                    .wrap(),
                );
            }
        });
}

/// The account line, and signing in when there is no account.
#[allow(clippy::too_many_arguments)]
fn draw_account(
    ui: &mut Ui,
    theme: &crate::Theme,
    text: &ChatText,
    account: &ChatAccount,
    leaves: bool,
    keys_open_id: egui::Id,
    code: &mut String,
    queue: &mut CommandQueue,
) {
    match account {
        ChatAccount::Checking => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(egui::RichText::new(&text.checking).color(theme.text_dim));
            });
        }
        ChatAccount::SignedIn { email, detail } => {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // A model on this computer has no account to leave, nor
                    // has an API key.
                    if leaves
                        && detail != "(local)"
                        && ui
                            .add(
                                egui::Button::new(egui::RichText::new(&text.sign_out).small())
                                    .frame(false),
                            )
                            .clicked()
                    {
                        queue.push(Command::ChatSignOut);
                    }
                    // What is left of the row, cut short rather than
                    // running under the button.
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        // i18n-exempt: an account's address and its organisation
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(email).small().color(theme.text_dim),
                            )
                            .truncate(),
                        )
                        .on_hover_text(detail);
                        if !detail.is_empty() {
                            // i18n-exempt: the organisation and plan, as Claude names them
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(detail).small().color(theme.text_faint),
                                )
                                .truncate(),
                            );
                        }
                    });
                });
            });
        }
        ChatAccount::SignedOut => {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&text.signed_out).color(theme.text_dim));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(&text.sign_in).clicked() {
                        queue.push(Command::ChatSignIn);
                    }
                    let open: bool = ui.data(|d| d.get_temp(keys_open_id)).unwrap_or(false);
                    if !open && ui.add(egui::Button::new(&text.keys)).clicked() {
                        ui.data_mut(|d| d.insert_temp(keys_open_id, true));
                    }
                });
            });
        }
        ChatAccount::SigningIn { url, terminal } => {
            let said = if *terminal {
                &text.signing_in_terminal
            } else {
                &text.signing_in
            };
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add(egui::Label::new(egui::RichText::new(said).color(theme.text_dim)).wrap());
            });
            if *terminal {
                if ui.button(&text.cancel).clicked() {
                    queue.push(Command::ChatSignInCancel);
                }
                return;
            }
            if let Some(url) = url {
                ui.hyperlink_to(&text.open_sign_in, url);
            }
            ui.horizontal(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(code)
                        .hint_text(&text.code_hint)
                        .desired_width((ui.available_width() - 150.0).max(80.0)),
                );
                let entered =
                    response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui
                    .add_enabled(
                        !code.trim().is_empty(),
                        egui::Button::new(&text.code_submit),
                    )
                    .clicked()
                    || entered)
                    && !code.trim().is_empty()
                {
                    queue.push(Command::ChatSignInCode {
                        code: std::mem::take(code).trim().to_string(),
                    });
                }
                if ui.button(&text.cancel).clicked() {
                    queue.push(Command::ChatSignInCancel);
                }
            });
        }
        ChatAccount::Unavailable(why) => {
            ui.horizontal_wrapped(|ui| {
                // i18n-exempt: the CLI's own explanation
                ui.add(egui::Label::new(egui::RichText::new(why).color(theme.accent)).wrap());
                let open: bool = ui.data(|d| d.get_temp(keys_open_id)).unwrap_or(false);
                if !open && ui.add(egui::Button::new(&text.keys)).clicked() {
                    ui.data_mut(|d| d.insert_temp(keys_open_id, true));
                }
            });
        }
    }
}

fn draw_message(
    ui: &mut Ui,
    theme: &crate::Theme,
    text: &ChatText,
    message: &ChatMessage,
    queue: &mut CommandQueue,
) {
    match message.role {
        ChatRole::Turn(turn) => {
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(&message.text)
                        .small()
                        .color(theme.text_dim),
                );
                if ui
                    .small_button(&text.revert)
                    .on_hover_text(&text.revert_hint)
                    .clicked()
                {
                    queue.push(Command::ChatRevertTurn { turn });
                }
            });
        }
        ChatRole::User => {
            ui.add_space(10.0);
            // The user's words to the right, in a bubble no wider than most
            // of the panel, as chats are read.
            let most = (ui.available_width() * 0.85).max(80.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                let response = egui::Frame::new()
                    .fill(theme.accent_wash)
                    .corner_radius(egui::CornerRadius {
                        nw: 10,
                        ne: 10,
                        sw: 10,
                        se: 3,
                    })
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.set_max_width(most - 20.0);
                        // i18n-exempt: the user's own words
                        ui.add(
                            egui::Label::new(egui::RichText::new(&message.text).color(theme.text))
                                .wrap(),
                        );
                    })
                    .response;
                copy_menu(&response, text, &message.text);
            });
            ui.add_space(4.0);
        }
        ChatRole::Claude => {
            ui.add_space(4.0);
            let response = ui
                .scope(|ui| crate::markdown::show(ui, theme, &message.text, &text.copy))
                .response;
            copy_menu(&response, text, &message.text);
        }
        ChatRole::Tool => {
            draw_tools(ui, theme, text, usize::MAX, std::slice::from_ref(message));
        }
        ChatRole::Error => {
            ui.add_space(4.0);
            egui::Frame::new()
                .stroke(egui::Stroke::new(1.0, theme.accent))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(egui::RichText::new(&message.text).color(theme.accent))
                            .wrap(),
                    );
                });
        }
        ChatRole::Note => {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&message.text)
                        .italics()
                        .color(theme.text_faint),
                )
                .wrap(),
            );
        }
    }
}

/// Right-click on a message: copy it.
fn copy_menu(response: &egui::Response, text: &ChatText, message: &str) {
    response.context_menu(|ui| {
        crate::context_menu::style_menu_popup(ui, false);
        if crate::context_menu::menu_row(ui, &text.copy, "", true, true).clicked() {
            ui.ctx().copy_text(message.to_string());
            ui.close();
        }
    });
}

/// Labels for the reusable API keys editor shown in both the Chat panel and Preferences.
pub struct ApiKeysText<'a> {
    pub key_held: &'a str,
    pub key_none: &'a str,
    pub key_placeholder: &'a str,
    pub key_save: &'a str,
    pub key_forget: &'a str,
    pub key_get: &'a str,
    pub key_note: &'a str,
    pub key_url_label: &'a str,
    pub key_url_reset: &'a str,
    pub key_invalid_hint: &'a str,
}

/// Renders one row per AI service with its saved status, console link,
/// password-masked key input, Save, Forget, and optional custom Base URL editor.
pub fn api_keys_editor(
    ui: &mut Ui,
    text: &ApiKeysText<'_>,
    keys: &[ChatKey],
    queue: &mut CommandQueue,
) {
    let theme = crate::theme::from_ui(ui);
    for (service, key) in keys.iter().enumerate() {
        let url_open_id = ui.id().with(("chat-url-open", service));
        let mut url_open: bool = ui
            .data(|d| d.get_temp(url_open_id))
            .unwrap_or(key.base_url.is_some());
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(&key.label).strong());
            let said = match &key.held {
                Some(tail) => text.key_held.replace("{tail}", tail),
                None => text.key_none.to_string(),
            };
            let colour = if key.held.is_some() {
                theme.accent
            } else {
                theme.text_dim
            };
            ui.label(egui::RichText::new(said).color(colour));
            ui.hyperlink_to(text.key_get, &key.console);
            if !key.default_base_url.is_empty() {
                let btn = egui::Button::new(egui::RichText::new(text.key_url_label).small().color(
                    if key.base_url.is_some() {
                        theme.accent
                    } else {
                        theme.text_dim
                    },
                ))
                .frame(false)
                .selected(url_open);
                if ui.add(btn).clicked() {
                    url_open = !url_open;
                    ui.data_mut(|d| d.insert_temp(url_open_id, url_open));
                }
            }
        });
        let typed_id = ui.id().with(("chat-key", service));
        let invalid_id = ui.id().with(("chat-key-invalid", service));
        let mut typed: String = ui.data_mut(|d| d.get_temp(typed_id)).unwrap_or_default();
        let mut invalid: bool = ui.data(|d| d.get_temp(invalid_id)).unwrap_or(false);
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 120.0).clamp(120.0, 260.0);
            let field = ui.add(
                egui::TextEdit::singleline(&mut typed)
                    .password(true)
                    .hint_text(text.key_placeholder)
                    .desired_width(width),
            );
            if field.changed() {
                invalid = false;
            }
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let trimmed = typed.trim();
            let save = ui
                .add_enabled(!trimmed.is_empty(), egui::Button::new(text.key_save))
                .clicked();
            if (save || entered) && !trimmed.is_empty() {
                if trimmed.len() >= 16 && trimmed.chars().all(|c| c.is_ascii_graphic()) {
                    queue.push(Command::ChatApiKey {
                        service,
                        key: trimmed.to_string(),
                    });
                    typed.clear();
                    invalid = false;
                } else {
                    // Keep what the user typed so they can fix a typo instead of re-pasting.
                    invalid = true;
                }
            }
            if key.held.is_some() && ui.button(text.key_forget).clicked() {
                queue.push(Command::ChatApiKey {
                    service,
                    key: String::new(),
                });
                invalid = false;
            }
        });
        if invalid {
            ui.label(
                egui::RichText::new(text.key_invalid_hint)
                    .small()
                    .color(theme.accent),
            );
        }
        // Kept only while it is being typed, never past the save.
        ui.data_mut(|d| {
            d.insert_temp(typed_id, typed);
            d.insert_temp(invalid_id, invalid);
        });

        if url_open && !key.default_base_url.is_empty() {
            let url_id = ui.id().with(("chat-url", service));
            let url_synced_id = ui.id().with(("chat-url-synced", service));
            let synced: Option<String> = ui.data(|d| d.get_temp(url_synced_id)).flatten();
            let mut url_text: String = if synced != key.base_url {
                let init = key.base_url.clone().unwrap_or_default();
                ui.data_mut(|d| {
                    d.insert_temp(url_synced_id, key.base_url.clone());
                    d.insert_temp(url_id, init.clone());
                });
                init
            } else {
                ui.data_mut(|d| d.get_temp(url_id))
                    .unwrap_or_else(|| key.base_url.clone().unwrap_or_default())
            };
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 130.0).clamp(120.0, 280.0);
                let field = ui.add(
                    egui::TextEdit::singleline(&mut url_text)
                        .hint_text(&key.default_base_url)
                        .desired_width(width),
                );
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let trimmed = url_text.trim();
                let changed =
                    Some(trimmed) != key.base_url.as_deref().or(Some("")) && !trimmed.is_empty();
                let save = ui
                    .add_enabled(changed, egui::Button::new(text.key_save))
                    .clicked();
                if (save || entered) && !trimmed.is_empty() {
                    queue.push(Command::ChatBaseUrl {
                        service,
                        url: trimmed.to_string(),
                    });
                }
                if key.base_url.is_some() && ui.button(text.key_url_reset).clicked() {
                    url_text.clear();
                    queue.push(Command::ChatBaseUrl {
                        service,
                        url: String::new(),
                    });
                }
            });
            ui.data_mut(|d| d.insert_temp(url_id, url_text));
        }

        ui.add_space(4.0);
    }
    ui.label(
        egui::RichText::new(text.key_note)
            .small()
            .color(theme.text_dim),
    );
}

/// The API keys, one row each: whether one is held, a field to give one —
/// hidden as it is typed — and the buttons to keep it or forget it.
fn draw_keys(
    ui: &mut Ui,
    _theme: &crate::Theme,
    text: &ChatText,
    keys: &[ChatKey],
    queue: &mut CommandQueue,
) {
    let labels = ApiKeysText {
        key_held: &text.key_held,
        key_none: &text.key_none,
        key_placeholder: &text.key_placeholder,
        key_save: &text.key_save,
        key_forget: &text.key_forget,
        key_get: &text.key_get,
        key_note: &text.key_note,
        key_url_label: &text.key_url_label,
        key_url_reset: &text.key_url_reset,
        key_invalid_hint: &text.key_invalid_hint,
    };
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        api_keys_editor(ui, &labels, keys, queue);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_text() -> ChatText {
        ChatText {
            empty: "empty".into(),
            placeholder: "ask".into(),
            placeholder_working: "say more".into(),
            waiting: "Next:".into(),
            take_back: "Take back".into(),
            send: "Send".into(),
            stop: "Stop".into(),
            new_chat: "New".into(),
            export: "Export".into(),
            history: "History".into(),
            working: "Working".into(),
            checking: "Checking".into(),
            signed_out: "Signed out".into(),
            sign_in: "Sign in".into(),
            signing_in: "Signing in".into(),
            signing_in_terminal: "Terminal".into(),
            open_sign_in: "Open".into(),
            code_hint: "Code".into(),
            code_submit: "Submit".into(),
            cancel: "Cancel".into(),
            sign_out: "Sign out".into(),
            attach: "Attach".into(),
            attach_hint: "Attach".into(),
            attach_selection: "@Selection".into(),
            attach_selection_hint: "Selection".into(),
            remove: "Remove".into(),
            copy: "Copy".into(),
            tools: "{count} steps".into(),
            suggestions: Vec::new(),
            revert: "Undo".into(),
            revert_hint: "Undo".into(),
            model_default: "Default".into(),
            model_other: "Other".into(),
            model_hint: "Model".into(),
            effort: "Effort".into(),
            effort_hint: "Effort".into(),
            keys: "API keys".into(),
            key_held: "Saved (…{tail})".into(),
            key_none: "None".into(),
            key_placeholder: "Paste an API key".into(),
            key_save: "Save".into(),
            key_forget: "Forget".into(),
            key_get: "Get a key".into(),
            key_note: "Stored locally.".into(),
            key_url_label: "Endpoint".into(),
            key_url_reset: "Reset".into(),
            key_invalid_hint: "API keys must be at least 16 characters with no spaces.".into(),
        }
    }

    #[test]
    fn api_keys_button_toggles_drawer_with_shared_id_and_auto_opens_for_key_only() {
        let ctx = egui::Context::default();
        let text = sample_text();
        let providers = ChatProviders {
            names: &["Claude", "EXAONE"],
            current: 1,
            models: &["".into(), "k-exaone_v2.5".into()],
            model: 0,
            efforts: &["Default".into(), "Low".into()],
            effort: 0,
            leaves: false,
            other: true,
        };
        let keys = vec![
            ChatKey {
                label: "Claude (Anthropic)".into(),
                held: None,
                console: "https://console.anthropic.com".into(),
                base_url: None,
                default_base_url: "https://api.anthropic.com".into(),
                key_only: false,
            },
            ChatKey {
                label: "EXAONE (LG AI Research)".into(),
                held: None,
                console: "https://docs.exaone.ai".into(),
                base_url: None,
                default_base_url: "https://api.exaone.ai/v1".into(),
                key_only: true,
            },
        ];
        let mut input = String::new();
        let mut code = String::new();
        let mut queue = CommandQueue::default();

        // First frame: key-only provider in Unavailable state auto-opens the API keys drawer once.
        let mut captured_id = None;
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            captured_id = Some(ui.id().with("chat-keys-open"));
            let _ = chat(
                ui,
                &text,
                &providers,
                &keys,
                &ChatAccount::Unavailable("Need EXAONE key".into()),
                &[],
                &[],
                &mut input,
                &mut code,
                None,
                &mut queue,
            );
        });
        let open_id = captured_id.expect("id captured");
        assert!(!out.shapes.is_empty());
        assert!(ctx.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false)));

        // Manually closing the drawer must persist across subsequent frames.
        ctx.data_mut(|d| d.insert_temp(open_id, false));
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = chat(
                ui,
                &text,
                &providers,
                &keys,
                &ChatAccount::Unavailable("Need EXAONE key".into()),
                &[],
                &[],
                &mut input,
                &mut code,
                None,
                &mut queue,
            );
        });
        assert!(!ctx.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false)));
    }

    /// A panel of its own, which keeps what is typed from frame to frame.
    #[derive(Default)]
    struct Panel {
        ctx: egui::Context,
        input: String,
        work: Option<ChatWork>,
        /// 320 points if none is given.
        width: Option<f32>,
        queue: CommandQueue,
        clock: f64,
    }

    impl Panel {
        /// A frame of it with `events`: the words on it, and where each
        /// stands.
        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
            let size = egui::vec2(self.width.unwrap_or(320.0), 480.0);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            self.clock += 0.1;
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(self.clock),
                events,
                ..Default::default()
            };
            let (text, mut code) = (sample_text(), String::new());
            let providers = ChatProviders {
                names: &["Claude"],
                current: 0,
                models: &["claude-opus-5-5".into()],
                model: 0,
                efforts: &["Extra high".into()],
                effort: 0,
                leaves: false,
                other: false,
            };
            let account = ChatAccount::SignedIn {
                email: "someone".into(),
                detail: String::new(),
            };
            let said = [ChatMessage {
                role: ChatRole::User,
                text: "a cup".into(),
            }];
            let out = self.ctx.clone().run_ui(raw, |ui| {
                chat(
                    ui,
                    &text,
                    &providers,
                    &[],
                    &account,
                    &said,
                    &[],
                    &mut self.input,
                    &mut code,
                    self.work.as_ref(),
                    &mut self.queue,
                );
            });
            let mut words = Vec::new();
            for shape in &out.shapes {
                if let egui::Shape::Text(t) = &shape.shape {
                    words.push((t.galley.text().to_string(), t.visual_bounding_rect()));
                }
            }
            words
        }

        /// Clicks what says `word`, once the panel has found its size.
        fn click(&mut self, word: &str) {
            for _ in 0..3 {
                self.frame(Vec::new());
            }
            let words = self.frame(Vec::new());
            let there = words.iter().find(|(said, _)| said == word);
            let pos = there
                .unwrap_or_else(|| panic!("no {word}: {words:?}"))
                .1
                .center();
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
        }

        fn commands(&mut self) -> Vec<Command> {
            self.queue.drain().into_iter().collect()
        }
    }

    /// However narrow the panel is, what stands in it stands inside: the
    /// pickers go under each other, and nothing else is as wide as they were
    /// beside each other.
    #[test]
    fn a_narrow_panel_cuts_nothing_off() {
        for width in [230.0, 280.0, 320.0, 360.0, 400.0, 520.0, 800.0] {
            let mut panel = Panel {
                work: Some(ChatWork::default()),
                width: Some(width),
                ..Default::default()
            };
            for _ in 0..3 {
                panel.frame(Vec::new());
            }
            let words = panel.frame(Vec::new());
            for word in [
                "Claude",
                "claude-opus-5-5",
                "Effort: Extra high",
                "Send",
                "Stop",
            ] {
                assert!(
                    words.iter().any(|w| w.0 == word),
                    "{width}: no {word}: {words:?}"
                );
            }
            for (word, at) in words.iter().filter(|(word, _)| !word.is_empty()) {
                assert!(at.max.x <= width, "{width}: {word:?} ends at {}", at.max.x);
            }
            let top = |word: &str| words.iter().find(|w| w.0 == word).unwrap().1.min.y;
            let beside = (top("Claude") - top("Effort: Extra high")).abs() < 4.0;
            assert!(beside || width < 500.0, "{width}: there is room: {words:?}");
        }
    }

    /// While an answer is being written the box still takes words and sends
    /// them, with the button and with Enter, and Stop is there beside it.
    #[test]
    fn more_can_be_said_while_it_answers() {
        let mut panel = Panel::default();
        let says = |words: &[(String, egui::Rect)], word: &str| words.iter().any(|w| w.0 == word);
        let at_rest = panel.frame(Vec::new());
        assert!(says(&at_rest, "ask") && !says(&at_rest, "Stop"));
        let send = |words: &[(String, egui::Rect)]| words.iter().find(|w| w.0 == "Send").unwrap().1;

        panel.work = Some(ChatWork::default());
        let working = panel.frame(Vec::new());
        assert!(says(&working, "say more") && says(&working, "Stop"));
        assert_eq!(send(&working), send(&at_rest), "it has not moved");
        panel.click("Send");
        assert!(panel.commands().is_empty(), "nothing to say yet");

        panel.input = "in red".into();
        panel.click("Send");
        let sent = panel.commands();
        assert!(matches!(&sent[..], [Command::ChatSend { text }] if text == "in red"));
        assert!(panel.input.is_empty());

        // The box has the keyboard after that.
        panel.input = "and bigger".into();
        panel.frame(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let sent = panel.commands();
        assert!(matches!(&sent[..], [Command::ChatSend { text }] if text == "and bigger"));

        panel.click("Stop");
        assert!(matches!(&panel.commands()[..], [Command::ChatStop]));
    }

    /// What has to wait stands over the box, on one line however long it is,
    /// and can be had back.
    #[test]
    fn what_waits_is_shown_and_can_be_taken_back() {
        let mut panel = Panel {
            work: Some(ChatWork {
                doing: ChatDoing::Calling("run_script".into()),
                waiting: Some("then a saucer\nunder it, ".repeat(9)),
            }),
            ..Default::default()
        };
        let words = panel.frame(Vec::new());
        let waiting = words
            .iter()
            .find(|w| w.0.starts_with("then a saucer under it,"));
        let waiting = waiting.unwrap_or_else(|| panic!("{words:?}"));
        assert!(
            waiting.1.height() < 24.0 && waiting.1.max.x < 320.0,
            "{waiting:?}"
        );
        assert!(
            words.iter().any(|w| w.0.ends_with(" s · run_script")),
            "{words:?}"
        );
        panel.click("×");
        let sent = panel.commands();
        assert!(matches!(&sent[..], [Command::ChatTakeBack]), "{sent:?}");
    }

    #[test]
    fn a_thought_is_told_by_its_latest_sentence() {
        let mut work = ChatWork::default();
        work.thinks("**Planning the cup**\n\nIt is 8.5 cm high. ");
        let thought = |work: &ChatWork| match &work.doing {
            ChatDoing::Thinking(thought) => latest_thought(thought),
            other => panic!("{other:?}"),
        };
        assert_eq!(thought(&work), "It is 8.5 cm high.");
        work.thinks("So a");
        assert_eq!(
            thought(&work),
            "It is 8.5 cm high.",
            "two words say nothing"
        );
        work.thinks(" lathe of six points will do");
        assert_eq!(thought(&work), "So a lathe of six points will do");
        assert_eq!(latest_thought("Hm"), "Hm");
        assert_eq!(latest_thought("**Planning the cup**"), "Planning the cup");
        assert_eq!(latest_thought(""), "");
        // A long one is kept by its end, wherever a letter begins there.
        for _ in 0..2000 {
            work.thinks("손잡이를 ");
        }
        work.thinks("붙인다. 끝.");
        let ChatDoing::Thinking(kept) = &work.doing else {
            unreachable!()
        };
        assert!(kept.len() <= 8192, "{}", kept.len());
        assert_eq!(thought(&work), "끝.");
    }
}
