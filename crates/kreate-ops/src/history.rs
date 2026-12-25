//! The undo stack and operator history.
//!
//! # Restore and re-run, not invert
//!
//! Undo restores the recorded pre-state. Redo *re-runs the operator* with the
//! same parameters rather than replaying a stored post-state. That is possible
//! only because [`Operator::execute`] reads nothing but its parameters, and it
//! buys three things:
//!
//! - no operator has to implement a provably correct inverse,
//! - the adjust-last-operation panel is the same code path with edited
//!   parameters, so it needs no separate mechanism,
//! - a redo cannot drift out of step with the operator's current behaviour.
//!
//! The cost is that an operator must be fast enough to re-run. That is a much
//! weaker requirement than being incrementally updatable, and it removes an
//! entire class of incremental-update bugs.
//!
//! # A history entry is a script line
//!
//! Each entry holds `(op_id, params)`, which is exactly what a script call needs.
//! "Copy as script" from the history is therefore free rather than a feature, and
//! so is macro recording.

use kreate_scene::{DocMut, Document, UndoPayload};

use crate::operator::{Context, OpError, OpResult, OperatorInfo, OperatorRegistry};
use crate::property::{PropertyDesc, PropertyMap, PropertyValue};

/// An interactive operator in progress: an uncommitted transaction.
///
/// Held by the application for as long as the user is dragging. Deliberately not
/// inside [`History`]: the history is a record of what happened, and a gesture
/// that has not been confirmed has not happened yet. Keeping it outside also
/// makes the "no history entry until `Finished`" rule structural rather than
/// something every path has to remember.
pub struct ModalSession {
    op_id: String,
    label: String,
    /// The document before the operator ran at all.
    before: UndoPayload,
    /// Pre-gesture `BMesh` edit sessions for topology modal operators, avoiding
    /// repeated `MeshData -> BMesh` + `corner_edges` rebuilds on every drag frame.
    sessions_before: Option<crate::EditSessions>,
    /// The last parameters that were applied successfully.
    params: PropertyMap,
    /// What the last successful apply recorded, which becomes the history
    /// entry's payload on commit.
    payload: UndoPayload,
    /// What that alone keeps alive. See `HistoryEntry::held`.
    held: usize,
    /// Hidden parameters at their defaults. See `HistoryEntry::quiet`.
    quiet: Vec<&'static str>,
    /// See `HistoryEntry::schema`.
    schema: &'static [PropertyDesc],
    /// Whether the document holds `params` now: not when the latest value was
    /// declined or failed, which leaves the document at the original.
    applied: bool,
}

impl ModalSession {
    pub fn op_id(&self) -> &str {
        &self.op_id
    }

    /// The parameters as last applied. What the header shows the user.
    pub fn params(&self) -> &PropertyMap {
        &self.params
    }
}

/// One recorded operation.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub op_id: String,
    pub params: PropertyMap,
    /// Human-readable label for the history panel.
    pub label: String,
    /// What to restore in order to undo this.
    payload: UndoPayload,
    /// What the payload alone keeps alive, in bytes, worked out when the entry
    /// was put on the stack and once more when the next one was.
    held: usize,
    /// Hidden parameters that were at their defaults, left out of the script
    /// line.
    ///
    /// The record keeps every parameter — replay must not depend on today's
    /// defaults — but a script line that said `autokey=False, key_frame=0.0`
    /// after every move would be noise about a feature that was off. An
    /// auto-keyed move still says so, because then the values are not the
    /// defaults.
    quiet: Vec<&'static str>,
    /// What the line of a script left to be as it was, for an operator that
    /// lets it: see [`crate::Operator::KEEPS`].
    kept: Vec<&'static str>,
    /// The operator's parameters, for a choice to be written by its name.
    schema: &'static [PropertyDesc],
    /// See [`HistoryEntry::serial`].
    serial: u64,
}

/// The number of the fewest digits that is `x` in single precision, for one
/// that has no more than that.
fn readable(x: f64) -> f64 {
    let single = x as f32;
    if f64::from(single) != x {
        return x;
    }
    single.to_string().parse().unwrap_or(x)
}

/// `x` to a millionth, a small one to six digits: without what is left of the
/// arithmetic it came by, 1.36 and not 1.3599999999999999, nor 0.449999988.
fn rounded(x: f64) -> f64 {
    let short = match x.abs() < 0.1 {
        true => format!("{x:.5e}"),
        false => format!("{x:.6}"),
    };
    short.parse().unwrap_or(x)
}

/// A value to be read, what was kept in single precision without the digits
/// that came of it: 0.004, and not 0.004000000189989805.
pub fn in_short(value: &PropertyValue) -> PropertyValue {
    match value {
        PropertyValue::Float(x) => PropertyValue::Float(readable(*x)),
        PropertyValue::Vec3(v) => PropertyValue::Vec3(v.map(readable)),
        PropertyValue::Floats(v) => {
            PropertyValue::Floats(v.iter().copied().map(readable).collect())
        }
        other => other.clone(),
    }
}

/// The hidden parameters of `info` that `full` leaves at their defaults.
fn quiet_names(info: &OperatorInfo, full: &PropertyMap) -> Vec<&'static str> {
    let defaults = info.defaults();
    info.schema
        .iter()
        .filter(|d| d.hidden && full.get(d.name) == defaults.get(d.name))
        .map(|d| d.name)
        .collect()
}

impl HistoryEntry {
    /// Which step this is. No other of its history has the number, and it
    /// keeps it when it is undone and done again; altered, it is another step.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// The script line that reproduces this operation.
    pub fn to_script_call(&self) -> String {
        if self.quiet.is_empty() {
            return self.params.to_script_call_named(&self.op_id, self.schema);
        }
        let mut shown = PropertyMap::new();
        for (name, value) in self.params.iter().filter(|(n, _)| !self.quiet.contains(n)) {
            shown.set(name, value.clone());
        }
        shown.to_script_call_named(&self.op_id, self.schema)
    }

    /// The script line for a person to read: any text value longer than
    /// `max` bytes cut short and its length said, and a number that was kept
    /// in single precision without the digits that came of it: 0.1, and not
    /// 0.10000000149011612.
    ///
    /// What the console and the status bar show. A paste carries the whole of
    /// what was pasted — an imported model is megabytes of it — and laying
    /// that out as text every frame stopped the application and filled the
    /// font atlas until every label was garbled. The line itself, for
    /// replaying, is [`HistoryEntry::to_script_call`], whole.
    pub fn to_script_preview(&self, max: usize) -> String {
        let hidden = |name: &str, _: &PropertyValue| self.quiet.contains(&name);
        self.shown(max, usize::MAX, readable, hidden)
    }

    /// The preview for an assistant, that reads it to know what was done:
    /// without what the operator does anyway, what a line had left as it was,
    /// and most of a long list. `info` is the operator's own.
    pub fn to_script_brief(&self, info: Option<&OperatorInfo>, max: usize) -> String {
        /// So many numbers of a list still say something.
        const NUMBERS: usize = 48;
        let plain = info.filter(|i| !i.keeps).map(OperatorInfo::defaults);
        let plain = plain.unwrap_or_default();
        self.shown(max, NUMBERS, rounded, |name, value| {
            self.quiet.contains(&name)
                || self.kept.contains(&name)
                || plain.get(name) == Some(value)
        })
    }

    /// Its line, with texts past `max` bytes and lists past `most` numbers
    /// cut, numbers as `number` puts them, and less what `leave_out` says.
    fn shown(
        &self,
        max: usize,
        most: usize,
        number: fn(f64) -> f64,
        leave_out: impl Fn(&str, &PropertyValue) -> bool,
    ) -> String {
        let mut shown = PropertyMap::new();
        for (name, value) in self.params.iter().filter(|(n, v)| !leave_out(n, v)) {
            let value = match value {
                // By bytes, which is free to ask: counting the characters of
                // megabytes every frame is the cost this is here to avoid.
                PropertyValue::Text(t) if t.len() > max => {
                    let head: String = t.chars().take(max).collect();
                    PropertyValue::Text(format!("{head}… ({} bytes)", t.len()))
                }
                PropertyValue::Float(x) => PropertyValue::Float(number(*x)),
                PropertyValue::Vec3(v) => PropertyValue::Vec3(v.map(number)),
                PropertyValue::Floats(v) if v.len() > most => {
                    let first: Vec<f64> = v[..6].iter().copied().map(number).collect();
                    PropertyValue::Text(format!("{first:?}… ({} numbers)", v.len()))
                }
                PropertyValue::Ints(v) if v.len() > most => {
                    PropertyValue::Text(format!("{:?}… ({} numbers)", &v[..6], v.len()))
                }
                other => other.clone(),
            };
            shown.set(name, value);
        }
        shown.to_script_call_named(&self.op_id, self.schema)
    }

    /// What is given back when it is forgotten, about.
    pub fn bytes(&self) -> usize {
        self.held + self.op_id.len() + self.label.len()
    }
}

/// The undo stack.
///
/// Entries above `cursor` are undone-but-redoable. Dispatching a new operation
/// discards them, which is the conventional and expected behaviour.
pub struct History {
    entries: Vec<HistoryEntry>,
    /// Number of entries currently applied to the document.
    cursor: usize,
    budget_bytes: usize,
    /// Entries dropped by the budget, for reporting rather than silence.
    evicted: usize,
    /// How often an entry was added or altered, ever. See [`History::state`].
    written: u64,
}

/// Where a history stood: see [`History::state`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryState {
    /// Steps taken since the document was opened, the forgotten ones too.
    steps: usize,
    written: u64,
}

impl HistoryState {
    /// Whether it has steps that `other` had not taken yet.
    pub fn is_past(&self, other: HistoryState) -> bool {
        self.steps > other.steps
    }
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

impl History {
    /// Default memory budget.
    ///
    /// A budget exists at all because "millions of elements" plus snapshot undo
    /// is how a process quietly reaches 16 GB and starts swapping. Eviction from
    /// the *oldest* end keeps recent undo depth, which is what users actually
    /// reach for.
    pub const DEFAULT_BUDGET: usize = 2 << 30;

    pub fn new() -> Self {
        let default_budget = if cfg!(target_os = "android") {
            64 << 20
        } else {
            Self::DEFAULT_BUDGET
        };
        let budget_bytes = std::env::var("KREATE_UNDO_BUDGET_MB")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&mb| mb > 0)
            .map(|mb| mb.saturating_mul(1024 * 1024))
            .unwrap_or(default_budget);
        Self {
            entries: Vec::new(),
            cursor: 0,
            budget_bytes,
            evicted: 0,
            written: 0,
        }
    }

    pub fn with_budget(budget_bytes: usize) -> Self {
        Self {
            budget_bytes,
            ..Self::new()
        }
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor < self.entries.len()
    }

    /// Entries in chronological order. Those at or past [`History::cursor`] are
    /// undone.
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Where it stands now. The same answer later means that whatever was done
    /// in between is undone again: no step was added, altered or taken back.
    pub fn state(&self) -> HistoryState {
        HistoryState {
            steps: self.cursor + self.evicted,
            written: self.written,
        }
    }

    /// Whether the steps back to `then` are still there to be undone.
    pub fn reaches(&self, then: HistoryState) -> bool {
        self.evicted <= then.steps
    }

    /// The steps taken since it stood at `then`, but for forgotten ones.
    pub fn since(&self, then: HistoryState) -> &[HistoryEntry] {
        let first = then.steps.saturating_sub(self.evicted).min(self.cursor);
        &self.entries[first..self.cursor]
    }

    /// Undoes what was done since it stood at `then`, and says whether it is
    /// there again: a budget run through on the way has forgotten the steps
    /// back.
    ///
    /// Counted from the first step ever, and not by [`History::cursor`], which
    /// moves down when an old entry is forgotten: a batch that was to be undone
    /// whole then kept its first steps.
    pub fn undo_to(&mut self, doc: &mut Document, then: HistoryState) -> bool {
        while self.cursor + self.evicted > then.steps && self.undo(doc) {}
        self.cursor + self.evicted == then.steps
    }

    /// How many entries the memory budget has discarded.
    pub fn evicted(&self) -> usize {
        self.evicted
    }

    /// What the whole stack keeps alive beside the document, about.
    pub fn bytes(&self) -> usize {
        self.entries.iter().map(HistoryEntry::bytes).sum()
    }

    /// The most recent applied entry, for the adjust-last-operation panel.
    pub fn last(&self) -> Option<&HistoryEntry> {
        self.cursor.checked_sub(1).and_then(|i| self.entries.get(i))
    }

    /// Takes the undone steps off, that nobody is to do again.
    pub fn take_redo_tail(&mut self) -> Vec<HistoryEntry> {
        if self.cursor < self.entries.len() {
            self.entries.split_off(self.cursor)
        } else {
            Vec::new()
        }
    }

    /// Goes on with the steps of `later`, a history of its own that was begun
    /// where this one stands: for one who has the document as they left it.
    pub fn go_on_with(&mut self, later: History) {
        // The oldest are forgotten first, and all of these are older.
        if later.evicted > 0 {
            self.evicted += self.cursor + later.evicted;
            self.entries.clear();
            self.cursor = 0;
        }
        for step in later.entries.into_iter().take(later.cursor) {
            self.push(step);
        }
    }

    /// Moves over `steps` entries, back if it is negative, without undoing or
    /// running any: for one who has the document as it is there.
    pub fn skip(&mut self, steps: isize) {
        let at = self.cursor.saturating_add_signed(steps);
        self.cursor = at.min(self.entries.len());
    }

    /// Notes of the step just made what its line had left as it was.
    pub(crate) fn left_as_it_was(&mut self, kept: Vec<&'static str>) {
        if let Some(last) = self.entries.last_mut() {
            last.kept = kept;
        }
    }

    /// Dispatches an operator and records it if it finished.
    ///
    /// The single entry point for anything that changes the document. `Running`,
    /// `Cancelled` and `PassThrough` record nothing: a modal operator owns an
    /// uncommitted transaction until it confirms, and a cancelled one must leave
    /// no trace in the history.
    pub fn dispatch(
        &mut self,
        registry: &OperatorRegistry,
        doc: &mut Document,
        ctx: &Context,
        op_id: &str,
        params: &PropertyMap,
    ) -> Result<OpResult, OpError> {
        self.dispatch_in_session(registry, doc, None, ctx, op_id, params)
    }

    /// The same, with an edit session the operator may work in.
    ///
    /// Separate rather than a parameter on `dispatch`, because most callers —
    /// scripts, tests, anything outside edit mode — have no session and should
    /// not have to say so.
    pub fn dispatch_in_session(
        &mut self,
        registry: &OperatorRegistry,
        doc: &mut Document,
        sessions: Option<&mut crate::EditSessions>,
        ctx: &Context,
        op_id: &str,
        params: &PropertyMap,
    ) -> Result<OpResult, OpError> {
        let info = registry
            .get(op_id)
            .ok_or_else(|| OpError::UnknownOperator(op_id.to_string()))?;
        let label = info.label.to_string();
        // Start from the defaults so a partial map still yields a complete,
        // reproducible record — the history must not depend on today's defaults
        // to be replayable tomorrow.
        let mut full = info.defaults();
        full.overlay(params);

        let began = std::time::Instant::now();
        let mut edit = DocMut::with_sessions(doc, sessions);
        // An operator that panics is a bug, and it is turned into an error
        // here rather than let end the application: what it wrote is turned
        // back below with any other failure's, and a script or the connector
        // that ran it hears why. The panic hook has written its report.
        let result = execute_guarded(registry, op_id, &full, &mut edit, ctx);
        let payload = edit.finish();
        // Every operator into the log, with how long it took and how it
        // went; a slow one said as such — what a frozen window is traced by.
        let took = began.elapsed();
        let how = match &result {
            Ok(r) => format!("{r:?}"),
            Err(e) => format!("error: {e}"),
        };
        if took.as_secs_f64() >= 1.0 {
            tracing::warn!("slow operator {op_id}: {:.1} s, {how}", took.as_secs_f64());
        } else {
            tracing::info!("operator {op_id}: {} ms, {how}", took.as_millis());
        }

        // A finished operator that broke a mesh is turned back and reported,
        // not let into the document — nor allowed to end the application,
        // which is what an assertion here did to anyone running a build with
        // the checks in.
        let result = match (result, mesh_problems(doc, &payload, op_id)) {
            (Ok(OpResult::Finished), Some(problem)) => {
                tracing::error!("{problem}");
                Err(OpError::Failed(problem))
            }
            (result, _) => result,
        };

        match result {
            Ok(OpResult::Finished) => {
                let quiet = quiet_names(info, &full);
                self.push(HistoryEntry {
                    op_id: op_id.to_string(),
                    params: full,
                    label,
                    held: payload.bytes_beside(doc),
                    payload,
                    quiet,
                    kept: Vec::new(),
                    schema: info.schema,
                    serial: 0,
                });
                Ok(OpResult::Finished)
            }
            // Anything else did not happen, so the document goes back to what it
            // was — here, once, rather than in every operator.
            //
            // This is not tidiness. An operator that decides there is nothing to
            // do has usually already run its conversion: an edit-mode operator
            // round-trips the mesh through `BMesh` before it can tell, and that
            // rebuilds every array. Left in place, a "nothing to do" outcome
            // hands the renderer a mesh it has never seen — a full re-upload of
            // geometry that did not change — and does it with no history entry
            // to undo. Restoring puts the original arrays back, so the caches
            // that key on array identity see nothing happened, because nothing
            // did.
            other => {
                payload.restore(doc);
                other
            }
        }
    }

    // --- interactive operators ----------------------------------------------

    /// Starts an interactive operator, holding an **uncommitted** transaction.
    ///
    /// Nothing reaches the undo stack until [`History::commit_modal`], and
    /// [`History::cancel_modal`] writes nothing at all. That is §1.7's rule and
    /// it is what makes a cancelled drag leave no trace — including no entry
    /// that a later undo would walk into.
    ///
    /// `None` when the operator declined to run: an empty selection, a
    /// single-point scale. The caller must not start a drag in that case, and
    /// getting this wrong is the specific bug where the interactive session
    /// silently retunes whatever entry happened to be at the top of the history
    /// instead of its own.
    pub fn begin_modal(
        &mut self,
        registry: &OperatorRegistry,
        doc: &mut Document,
        sessions: Option<&mut crate::EditSessions>,
        ctx: &Context,
        op_id: &str,
        params: &PropertyMap,
    ) -> Result<Option<ModalSession>, OpError> {
        let info = registry
            .get(op_id)
            .ok_or_else(|| OpError::UnknownOperator(op_id.to_string()))?;
        let label = info.label.to_string();

        // The state to come back to, taken before the operator runs. A whole
        // document, which is microseconds and a handful of pointer bumps because
        // every array is behind an `Arc` — the same property that makes snapshot
        // undo affordable at all.
        let before = UndoPayload::Snapshot(Box::new(doc.clone()));
        let sessions_before = if !matches!(
            op_id,
            "mesh.translate" | "mesh.rotate" | "mesh.scale" | "uv.transform"
        ) {
            sessions.as_deref().filter(|s| !s.is_empty()).cloned()
        } else {
            None
        };

        let mut full = info.defaults();
        full.overlay(params);
        let mut edit = DocMut::with_sessions(doc, sessions);
        let result = execute_guarded(registry, op_id, &full, &mut edit, ctx);
        let payload = edit.finish();

        let result = match (result, mesh_problems(doc, &payload, op_id)) {
            (Ok(OpResult::Finished), Some(problem)) => {
                tracing::error!("{problem}");
                Err(OpError::Failed(problem))
            }
            (result, _) => result,
        };

        match result {
            Ok(OpResult::Finished) => Ok(Some(ModalSession {
                op_id: op_id.to_string(),
                label,
                before,
                sessions_before,
                quiet: quiet_names(info, &full),
                schema: info.schema,
                params: full,
                held: payload.bytes_beside(doc),
                payload,
                applied: true,
            })),
            Ok(_) => {
                // Back to where it was, then say so. Same reasoning as
                // `dispatch`: the operator may already have rebuilt every array
                // deciding it had nothing to do.
                payload.restore(doc);
                Ok(None)
            }
            Err(e) => {
                payload.restore(doc);
                Err(e)
            }
        }
    }

    /// Re-runs the interactive operator with new parameters.
    ///
    /// **Restore, then apply from the original.** Never incremental. §2.2 makes
    /// this a rule rather than an implementation choice, and it buys three
    /// things: a long drag accumulates no floating point drift, a cancel is a
    /// single restore, and the operator needs no incremental update path — which
    /// is an entire class of bug that then does not exist.
    ///
    /// It also means the mouse and the keyboard reach the same code. A drag that
    /// ends with a final set of parameters is indistinguishable from someone
    /// having typed those parameters, which is what makes the adjust panel,
    /// scripting and macro replay work without any of them knowing a mouse was
    /// involved.
    pub fn update_modal(
        &mut self,
        registry: &OperatorRegistry,
        doc: &mut Document,
        mut sessions: Option<&mut crate::EditSessions>,
        ctx: &Context,
        modal: &mut ModalSession,
        params: &PropertyMap,
    ) -> Result<(), OpError> {
        modal.before.restore(doc);
        modal.applied = false;
        if let (Some(live), Some(saved)) = (sessions.as_deref_mut(), &modal.sessions_before) {
            for mesh_id in saved.meshes() {
                let stale = live
                    .get(mesh_id)
                    .is_none_or(|cur| !cur.matches(doc, mesh_id));
                if stale {
                    if let (Some(cur), Some(orig)) = (live.get_mut(mesh_id), saved.get(mesh_id)) {
                        *cur = orig.clone();
                    }
                }
            }
        }

        let info = registry
            .get(&modal.op_id)
            .ok_or_else(|| OpError::UnknownOperator(modal.op_id.clone()))?;
        let mut full = info.defaults();
        full.overlay(params);

        let mut edit = DocMut::with_sessions(doc, sessions);
        let result = execute_guarded(registry, &modal.op_id, &full, &mut edit, ctx);
        let payload = edit.finish();

        let result = match (result, mesh_problems(doc, &payload, &modal.op_id)) {
            (Ok(OpResult::Finished), Some(problem)) => {
                tracing::error!("{problem}");
                Err(OpError::Failed(problem))
            }
            (result, _) => result,
        };

        match result {
            Ok(OpResult::Finished) => {
                modal.quiet = quiet_names(info, &full);
                modal.params = full;
                modal.held = payload.bytes_beside(doc);
                modal.payload = payload;
                modal.applied = true;
                Ok(())
            }
            Ok(_) => {
                // The operator declined *this* value — a scale dragged back
                // through 1.0, say. The document is left at the original, the
                // session keeps the last value that worked, and the drag carries
                // on. Ending it here would abort a gesture because the pointer
                // passed through a degenerate position.
                payload.restore(doc);
                Ok(())
            }
            Err(e) => {
                payload.restore(doc);
                Err(e)
            }
        }
    }

    /// Commits the interactive operator as one history entry.
    ///
    /// One entry for the whole gesture, carrying the final parameters. A drag
    /// across two hundred frames has to undo in one step, and has to read in the
    /// history as the single thing the user did.
    ///
    /// No entry when the gesture ended on a value the operator turned down:
    /// the document is at the original then, and an entry holding the last
    /// value that worked would undo to nothing and redo into an edit the user
    /// never kept.
    pub fn commit_modal(&mut self, modal: ModalSession) {
        if !modal.applied {
            return;
        }
        self.push(HistoryEntry {
            op_id: modal.op_id,
            params: modal.params,
            label: modal.label,
            held: modal.held,
            payload: modal.payload,
            quiet: modal.quiet,
            kept: Vec::new(),
            schema: modal.schema,
            serial: 0,
        });
    }

    /// Abandons the interactive operator, restoring the document.
    ///
    /// Takes no `&mut self`: there is nothing in the history to unwind, because
    /// nothing was ever put there. A cancelled drag is not an undo step.
    pub fn cancel_modal(modal: ModalSession, doc: &mut Document) {
        modal.before.restore(doc);
    }

    /// Undoes the most recent applied entry.
    pub fn undo(&mut self, doc: &mut Document) -> bool {
        let Some(index) = self.cursor.checked_sub(1) else {
            return false;
        };
        let Some(entry) = self.entries.get(index) else {
            return false;
        };
        entry.payload.restore(doc);
        self.cursor = index;
        if let Some(problem) = mesh_problems(doc, &entry.payload, "<undo>") {
            tracing::error!("{problem}");
        }
        true
    }

    /// Redoes the next entry by re-running its operator.
    ///
    /// Correct because the document has been restored to exactly the state the
    /// operator originally saw, and the operator reads nothing but its
    /// parameters.
    pub fn redo(
        &mut self,
        registry: &OperatorRegistry,
        doc: &mut Document,
        ctx: &Context,
    ) -> Result<bool, OpError> {
        let Some(entry) = self.entries.get(self.cursor) else {
            return Ok(false);
        };
        let (op_id, params) = (entry.op_id.clone(), entry.params.clone());

        let mut edit = DocMut::new(doc);
        let result = execute_guarded(registry, &op_id, &params, &mut edit, ctx);
        let payload = edit.finish();
        // A re-run that failed or declined is turned back, as `dispatch` does:
        // what it wrote before stopping must not stay in the document with no
        // entry to undo it by.
        match result {
            Ok(OpResult::Finished) => {}
            Ok(_) => {
                payload.restore(doc);
                return Ok(false);
            }
            Err(e) => {
                payload.restore(doc);
                return Err(e);
            }
        }

        // The re-run may record a different payload than the first run did — for
        // instance if the mesh has since been compacted — so the stored one is
        // replaced rather than trusted.
        let entry = &mut self.entries[self.cursor];
        entry.held = payload.bytes_beside(doc);
        entry.payload = payload;
        self.cursor += 1;
        Ok(true)
    }

    /// Re-runs the last operation with new parameters.
    ///
    /// The adjust-last-operation panel. Restore, then run again: the same path
    /// redo takes, which is why editing a parameter after the fact needs no
    /// operator-specific support.
    pub fn adjust_last(
        &mut self,
        registry: &OperatorRegistry,
        doc: &mut Document,
        ctx: &Context,
        params: &PropertyMap,
    ) -> Result<bool, OpError> {
        let Some(index) = self.cursor.checked_sub(1) else {
            return Ok(false);
        };
        let op_id = self.entries[index].op_id.clone();

        self.entries[index].payload.restore(doc);

        let mut full = registry
            .get(&op_id)
            .ok_or_else(|| OpError::UnknownOperator(op_id.clone()))?
            .defaults();
        full.overlay(params);

        let mut edit = DocMut::new(doc);
        let result = execute_guarded(registry, &op_id, &full, &mut edit, ctx);
        let payload = edit.finish();

        match result {
            Ok(OpResult::Finished) => {
                self.written += 1;
                let entry = &mut self.entries[index];
                entry.serial = self.written;
                entry.params = full;
                entry.held = payload.bytes_beside(doc);
                entry.payload = payload;
                Ok(true)
            }
            other => {
                // What the failed or declined run wrote is turned back, so the
                // document is at the pre-operation state; the entry no longer
                // describes anything applied, so the cursor moves with it
                // rather than claiming an applied entry that is not.
                payload.restore(doc);
                self.cursor = index;
                other.map(|_| false)
            }
        }
    }

    /// A script that reproduces the applied history, one call per line.
    ///
    /// Macro recording, with no separate machinery.
    pub fn to_script(&self) -> String {
        self.entries[..self.cursor]
            .iter()
            .map(HistoryEntry::to_script_call)
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.cursor = 0;
        self.written += 1;
    }

    /// Puts what was just done on top of the stack.
    fn push(&mut self, mut entry: HistoryEntry) {
        // A redo branch that is no longer reachable.
        self.entries.truncate(self.cursor);
        // The one below was sized beside the document as its operator left it.
        // Not everything that writes a document is an operator - a played
        // animation, a selection click - and what it keeps alive is what this
        // one's own snapshot no longer has.
        if let (Some(below), Some(now)) = (self.entries.last_mut(), entry.payload.snapshot()) {
            below.held = below.payload.bytes_beside(now);
        }
        self.written += 1;
        entry.serial = self.written;
        self.entries.push(entry);
        self.cursor = self.entries.len();
        self.enforce_budget();
    }

    /// Drops the oldest entries until the budget is met.
    ///
    /// The most recent entry is always kept, however large: a budget that could
    /// discard the operation the user just performed would make undo
    /// untrustworthy, which is worse than exceeding a soft limit.
    fn enforce_budget(&mut self) {
        let mut bytes = self.bytes();
        let mut forgotten = 0;
        while bytes > self.budget_bytes && self.entries.len() - forgotten > 1 {
            bytes -= self.entries[forgotten].bytes();
            forgotten += 1;
        }
        self.entries.drain(..forgotten);
        self.cursor = self.cursor.saturating_sub(forgotten);
        self.evicted += forgotten;
    }
}

/// Runs an operator with a panic turned into an error.
///
/// An operator that panics is a bug, and it is turned into an error here
/// rather than let end the application: the caller turns back what it wrote
/// with any other failure's. The panic hook has written its report.
fn execute_guarded(
    registry: &OperatorRegistry,
    op_id: &str,
    params: &PropertyMap,
    edit: &mut DocMut,
    ctx: &Context,
) -> Result<OpResult, OpError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        registry.execute(op_id, params, edit, ctx)
    }))
    .unwrap_or_else(|panic| {
        let why = panic
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic".into());
        tracing::error!("operator {op_id} panicked: {why}");
        Err(OpError::Failed(format!(
            "{op_id} hit an internal error and was undone ({why}); nothing was changed"
        )))
    })
}

/// Whether what left `before` behind may have written the mesh `id`.
#[cfg(debug_assertions)]
fn may_have_written(before: &UndoPayload, doc: &Document, id: kreate_scene::MeshId) -> bool {
    match before {
        UndoPayload::Snapshot(was) => match (was.mesh_arc(id), doc.mesh_arc(id)) {
            (Some(was), Some(now)) => !std::sync::Arc::ptr_eq(was, now),
            _ => true,
        },
        UndoPayload::PositionDelta { mesh, .. } => *mesh == id,
        UndoPayload::ImageTileDelta { .. } | UndoPayload::Nothing => false,
        UndoPayload::Multi(parts) => parts.iter().any(|part| may_have_written(part, doc, id)),
    }
}

/// Validates every mesh an operator wrote, in debug builds only.
///
/// The single highest-return line in the project. A mesh kernel does not fail
/// loudly: an operator leaves a subtly invalid mesh, three operators later
/// something crashes or the file is silently wrong, and the trail back to the
/// cause is gone. Checking at the dispatcher means the report names the
/// operator that did it, at the moment it did it.
///
/// Compiled out of release builds: the check is O(V + E + F) with a duplicate
/// scan, which is nothing beside an operator but is not free on a 10 M-vertex
/// mesh at interactive rates. Those `before` shows to be as they were are
/// passed over: a script of a thousand lines about a scene of millions of
/// triangles went over all of them a thousand times.
#[inline]
fn mesh_problems(doc: &Document, before: &UndoPayload, op_id: &str) -> Option<String> {
    #[cfg(debug_assertions)]
    for (id, mesh) in doc.meshes() {
        if !may_have_written(before, doc, id) {
            continue;
        }
        let violations = mesh.validate();
        if !violations.is_empty() {
            return Some(format!(
                "`{op_id}` left {id:?} invalid ({} problem(s)), so it was undone:\n{}",
                violations.len(),
                violations
                    .iter()
                    .take(8)
                    .map(|v| format!("  - {v:?}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (doc, before, op_id);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator::Operator;
    use crate::{OpParams as OpParamsDerive, PropertyValue};
    use kreate_scene::document::{MeshId, Object, ObjectData};

    #[derive(Clone, Debug, Default, PartialEq, OpParamsDerive)]
    struct MoveParams {
        /// Distance to move the selected vertices along Z.
        #[param(unit = "length")]
        offset: f64,
    }

    /// Moves selected vertices, through the declared write-set path.
    struct MoveSelected;

    impl Operator for MoveSelected {
        type Params = MoveParams;
        fn id() -> &'static str {
            "mesh.move_selected"
        }
        fn label() -> &'static str {
            "Move Selected"
        }
        fn execute(
            params: &Self::Params,
            doc: &mut DocMut<'_>,
            _ctx: &Context,
        ) -> Result<OpResult, OpError> {
            let mesh =
                first_mesh(doc.document()).ok_or_else(|| OpError::Failed("no mesh".into()))?;
            let indices = doc.selected_vertices(mesh);
            if indices.is_empty() {
                return Ok(OpResult::Cancelled);
            }
            let offset = params.offset as f32;
            doc.edit_positions(mesh, &indices, |_, p| p.z += offset)
                .map_err(|e| OpError::Failed(e.to_string()))?;
            Ok(OpResult::Finished)
        }
    }

    #[derive(Clone, Debug, Default, PartialEq, OpParamsDerive)]
    struct CorruptParams {
        /// Present only because every operator has a parameter block.
        unused: f64,
    }

    /// Deliberately leaves the mesh structurally invalid.
    ///
    /// Exists so the safety net can be shown to be armed. A guard that is never
    /// observed to fire is indistinguishable from one that was accidentally
    /// compiled out, and this one is the project's single most important
    /// defence.
    struct CorruptMesh;

    impl Operator for CorruptMesh {
        type Params = CorruptParams;
        fn id() -> &'static str {
            "test.corrupt_mesh"
        }
        fn label() -> &'static str {
            "Corrupt Mesh"
        }
        fn execute(
            _params: &Self::Params,
            doc: &mut DocMut<'_>,
            _ctx: &Context,
        ) -> Result<OpResult, OpError> {
            let mesh =
                first_mesh(doc.document()).ok_or_else(|| OpError::Failed("no mesh".into()))?;
            let indices = vec![0u32];
            doc.edit_positions(mesh, &indices, |_, p| {
                *p = kreate_math::Vec3::splat(f32::NAN)
            })
            .map_err(|e| OpError::Failed(e.to_string()))?;
            Ok(OpResult::Finished)
        }
    }

    #[derive(Clone, Debug, Default, PartialEq, OpParamsDerive)]
    struct AddCubeParams {
        /// Edge length of the new cube.
        #[param(min = 0.001, unit = "length")]
        size: f64,
    }

    /// Adds an object, through the coarse snapshot path.
    struct AddCube;

    impl Operator for AddCube {
        type Params = AddCubeParams;
        fn id() -> &'static str {
            "object.add_cube"
        }
        fn label() -> &'static str {
            "Add Cube"
        }
        fn execute(
            params: &Self::Params,
            doc: &mut DocMut<'_>,
            _ctx: &Context,
        ) -> Result<OpResult, OpError> {
            let size = if params.size > 0.0 { params.size } else { 1.0 };
            doc.document_mut()
                .add_mesh_object("Cube", kreate_mesh::primitives::cube(size as f32));
            Ok(OpResult::Finished)
        }
    }

    struct AlwaysFails;

    impl Operator for AlwaysFails {
        type Params = AddCubeParams;
        fn id() -> &'static str {
            "test.fail"
        }
        fn label() -> &'static str {
            "Always Fails"
        }
        fn execute(
            _params: &Self::Params,
            _doc: &mut DocMut<'_>,
            _ctx: &Context,
        ) -> Result<OpResult, OpError> {
            Err(OpError::Failed("nope".into()))
        }
    }

    struct Panics;

    impl Operator for Panics {
        type Params = AddCubeParams;
        fn id() -> &'static str {
            "test.panic"
        }
        fn label() -> &'static str {
            "Panics"
        }
        fn execute(
            _params: &Self::Params,
            doc: &mut DocMut<'_>,
            _ctx: &Context,
        ) -> Result<OpResult, OpError> {
            // Half way through an edit, as the boolean's apply was.
            doc.document_mut()
                .add_mesh_object("Half", kreate_mesh::primitives::cube(1.0));
            if doc.document().objects().count() > 0 {
                panic!("attempt to subtract with overflow");
            }
            Ok(OpResult::Finished)
        }
    }

    /// A panic inside an operator is an error, not the end of the program,
    /// and what it did before is turned back.
    #[test]
    fn an_operator_that_panics_fails_and_changes_nothing() {
        let mut r = registry();
        r.register::<Panics>();
        let mut doc = doc_with_selection();
        let before = doc.objects().count();
        let mut h = History::new();
        let out = h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "test.panic",
            &PropertyMap::new(),
        );
        assert!(
            matches!(out, Err(OpError::Failed(ref m)) if m.contains("internal error")),
            "{out:?}"
        );
        assert_eq!(
            doc.objects().count(),
            before,
            "the half-made object is gone"
        );
        assert!(h.entries().is_empty());
        // And the history goes on working.
        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "object.add_cube",
            &PropertyMap::new(),
        )
        .unwrap();
        assert_eq!(doc.objects().count(), before + 1);
    }

    fn first_mesh(doc: &Document) -> Option<MeshId> {
        doc.objects().find_map(|(_, o)| o.mesh())
    }

    fn registry() -> OperatorRegistry {
        let mut r = OperatorRegistry::new();
        r.register::<MoveSelected>();
        r.register::<AddCube>();
        r.register::<AlwaysFails>();
        r
    }

    /// A grid with vertices 0 and 1 selected.
    fn doc_with_selection() -> Document {
        let mut d = Document::new();
        let mesh = d.add_mesh(kreate_mesh::primitives::grid(4.0, 3, 3));
        d.add_object(Object::new("Grid", ObjectData::Mesh(mesh)));
        let n = d.mesh(mesh).unwrap().num_verts() as usize;
        let mut sel = vec![false; n];
        sel[0] = true;
        sel[1] = true;
        d.mesh_mut(mesh).unwrap().attributes_mut().insert(
            kreate_mesh::attribute::names::SELECT_VERT,
            kreate_mesh::attribute::Domain::Point,
            kreate_mesh::attribute::AttrData::Bool(std::sync::Arc::new(sel)),
        );
        d
    }

    fn params(offset: f64) -> PropertyMap {
        let mut m = PropertyMap::new();
        m.set("offset", PropertyValue::Float(offset));
        m
    }

    fn z_of(doc: &Document, index: usize) -> f32 {
        let mesh = first_mesh(doc).unwrap();
        doc.mesh(mesh).unwrap().positions()[index].z
    }

    // --- the property the whole architecture rests on ----------------------

    #[test]
    fn apply_then_undo_restores_the_document_exactly() {
        let mut doc = doc_with_selection();
        let before: Vec<_> = doc
            .mesh(first_mesh(&doc).unwrap())
            .unwrap()
            .positions()
            .to_vec();

        let r = registry();
        let mut h = History::new();
        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(2.0),
        )
        .unwrap();
        assert_ne!(z_of(&doc, 0), before[0].z);

        assert!(h.undo(&mut doc));
        assert_eq!(
            doc.mesh(first_mesh(&doc).unwrap()).unwrap().positions(),
            before.as_slice(),
            "undo must restore the document exactly"
        );
    }

    #[test]
    fn undo_and_redo_are_symmetric_over_many_steps() {
        let mut doc = doc_with_selection();
        let original: Vec<_> = doc
            .mesh(first_mesh(&doc).unwrap())
            .unwrap()
            .positions()
            .to_vec();
        let r = registry();
        let mut h = History::new();

        for i in 1..=5 {
            h.dispatch(
                &r,
                &mut doc,
                &Context::default(),
                "mesh.move_selected",
                &params(i as f64),
            )
            .unwrap();
        }
        let after_all = z_of(&doc, 0);

        for _ in 0..5 {
            assert!(h.undo(&mut doc));
        }
        assert_eq!(
            doc.mesh(first_mesh(&doc).unwrap()).unwrap().positions(),
            original.as_slice()
        );
        assert!(!h.can_undo());

        for _ in 0..5 {
            assert!(h.redo(&r, &mut doc, &Context::default()).unwrap());
        }
        assert!(
            (z_of(&doc, 0) - after_all).abs() < 1e-6,
            "redo must reach the same state"
        );
        assert!(!h.can_redo());
    }

    #[test]
    fn a_new_operation_discards_the_redo_branch() {
        let mut doc = doc_with_selection();
        let r = registry();
        let mut h = History::new();

        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(1.0),
        )
        .unwrap();
        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(1.0),
        )
        .unwrap();
        h.undo(&mut doc);
        assert!(h.can_redo());

        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(5.0),
        )
        .unwrap();
        assert!(!h.can_redo(), "the unreachable branch must be discarded");
        assert_eq!(h.entries().len(), 2);
    }

    #[test]
    fn undoing_a_topology_change_restores_the_object_graph() {
        let mut doc = Document::new();
        let r = registry();
        let mut h = History::new();
        let mut p = PropertyMap::new();
        p.set("size", PropertyValue::Float(2.0));

        h.dispatch(&r, &mut doc, &Context::default(), "object.add_cube", &p)
            .unwrap();
        assert_eq!(doc.object_count(), 1);

        h.undo(&mut doc);
        assert_eq!(doc.object_count(), 0, "the object must be gone");

        h.redo(&r, &mut doc, &Context::default()).unwrap();
        assert_eq!(doc.object_count(), 1);
    }

    // --- adjust last operation --------------------------------------------

    #[test]
    fn adjusting_the_last_operation_replaces_its_effect() {
        // The F9 panel. Restore, then re-run with edited values — the same path
        // redo takes, which is why this needs no operator-specific support.
        let mut doc = doc_with_selection();
        let r = registry();
        let mut h = History::new();
        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(1.0),
        )
        .unwrap();
        assert!((z_of(&doc, 0) - 1.0).abs() < 1e-6);

        h.adjust_last(&r, &mut doc, &Context::default(), &params(7.0))
            .unwrap();
        assert!(
            (z_of(&doc, 0) - 7.0).abs() < 1e-6,
            "the effect must be replaced, not compounded"
        );
        assert_eq!(
            h.entries().len(),
            1,
            "adjusting must not add a history entry"
        );
    }

    #[test]
    fn adjusting_repeatedly_does_not_accumulate() {
        let mut doc = doc_with_selection();
        let r = registry();
        let mut h = History::new();
        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(1.0),
        )
        .unwrap();
        for v in [2.0, 3.0, 0.5] {
            h.adjust_last(&r, &mut doc, &Context::default(), &params(v))
                .unwrap();
        }
        assert!((z_of(&doc, 0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn undo_after_adjusting_restores_the_original_state() {
        let mut doc = doc_with_selection();
        let original = z_of(&doc, 0);
        let r = registry();
        let mut h = History::new();
        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(1.0),
        )
        .unwrap();
        h.adjust_last(&r, &mut doc, &Context::default(), &params(9.0))
            .unwrap();
        h.undo(&mut doc);
        assert!((z_of(&doc, 0) - original).abs() < 1e-6);
    }

    #[test]
    fn adjusting_with_nothing_in_the_history_is_a_no_op() {
        let mut doc = doc_with_selection();
        let r = registry();
        let mut h = History::new();
        assert!(!h
            .adjust_last(&r, &mut doc, &Context::default(), &params(1.0))
            .unwrap());
    }

    // --- what must not be recorded ----------------------------------------

    #[test]
    fn a_cancelled_operator_leaves_no_trace() {
        // A modal operator owns an uncommitted transaction until it confirms.
        let mut doc = Document::new();
        let mesh = doc.add_mesh(kreate_mesh::primitives::grid(1.0, 1, 1));
        doc.add_object(Object::new("Grid", ObjectData::Mesh(mesh)));

        let r = registry();
        let mut h = History::new();
        // Nothing is selected, so the operator cancels.
        let result = h
            .dispatch(
                &r,
                &mut doc,
                &Context::default(),
                "mesh.move_selected",
                &params(1.0),
            )
            .unwrap();
        assert_eq!(result, OpResult::Cancelled);
        assert!(h.entries().is_empty());
        assert!(!h.can_undo());
    }

    #[test]
    fn a_failing_operator_is_not_recorded() {
        let mut doc = Document::new();
        let r = registry();
        let mut h = History::new();
        assert!(h
            .dispatch(
                &r,
                &mut doc,
                &Context::default(),
                "test.fail",
                &PropertyMap::new()
            )
            .is_err());
        assert!(h.entries().is_empty());
    }

    #[test]
    fn dispatching_an_unknown_operator_is_an_error_and_records_nothing() {
        let mut doc = Document::new();
        let r = registry();
        let mut h = History::new();
        assert!(h
            .dispatch(
                &r,
                &mut doc,
                &Context::default(),
                "nope.nope",
                &PropertyMap::new()
            )
            .is_err());
        assert!(h.entries().is_empty());
    }

    // --- the history as a script ------------------------------------------

    #[test]
    fn the_history_reads_as_a_script() {
        // Macro recording and "copy as script", with no separate machinery: an
        // entry already holds exactly what a script call needs.
        let mut doc = doc_with_selection();
        let r = registry();
        let mut h = History::new();
        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(1.5),
        )
        .unwrap();
        let mut p = PropertyMap::new();
        p.set("size", PropertyValue::Float(2.0));
        h.dispatch(&r, &mut doc, &Context::default(), "object.add_cube", &p)
            .unwrap();

        assert_eq!(
            h.to_script(),
            "kreate.ops.mesh.move_selected(offset=1.5)\n\
             kreate.ops.object.add_cube(size=2.0)"
        );
    }

    #[test]
    fn an_undone_operation_is_not_in_the_script() {
        let mut doc = doc_with_selection();
        let r = registry();
        let mut h = History::new();
        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(1.0),
        )
        .unwrap();
        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(2.0),
        )
        .unwrap();
        h.undo(&mut doc);
        assert_eq!(h.to_script().lines().count(), 1);
    }

    #[test]
    fn a_recorded_entry_is_complete_even_from_a_partial_call() {
        // The record must not depend on today's defaults to be replayable
        // tomorrow, so a partial dispatch is expanded before it is stored.
        let mut doc = Document::new();
        let r = registry();
        let mut h = History::new();
        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "object.add_cube",
            &PropertyMap::new(),
        )
        .unwrap();
        assert_eq!(h.last().unwrap().params.len(), 1);
        assert!(h.last().unwrap().params.get("size").is_some());
    }

    // --- memory budget ----------------------------------------------------

    #[test]
    fn the_budget_evicts_the_oldest_entries() {
        let mut doc = doc_with_selection();
        let r = registry();
        let mut h = History::with_budget(200);

        for i in 1..=20 {
            h.dispatch(
                &r,
                &mut doc,
                &Context::default(),
                "mesh.move_selected",
                &params(i as f64),
            )
            .unwrap();
        }
        assert!(
            h.evicted() > 0,
            "the budget should have discarded something"
        );
        assert!(h.bytes() <= 200 || h.entries().len() == 1);
        // Recent undo depth is what users reach for, so it is what survives.
        assert!(h.can_undo());
    }

    /// A batch undone whole goes back to where it started though old entries
    /// were forgotten meanwhile, and says so when it cannot.
    #[test]
    fn a_batch_is_undone_to_where_it_started() {
        let r = registry();
        let step = |h: &mut History, doc: &mut Document, by: f64| {
            let ctx = Context::default();
            h.dispatch(&r, doc, &ctx, "mesh.move_selected", &params(by))
                .unwrap();
        };
        let mut doc = doc_with_selection();
        let mut h = History::new();
        for _ in 0..4 {
            step(&mut h, &mut doc, 1.0);
        }
        let (then, was) = (h.state(), z_of(&doc, 0));
        step(&mut h, &mut doc, 1.0);
        step(&mut h, &mut doc, 1.0);
        assert_ne!(h.state(), then);
        h.budget_bytes = h.bytes() * 2 / 3;
        step(&mut h, &mut doc, 1.0);
        assert!(h.evicted() > 0 && h.cursor() < 7);
        assert!(h.reaches(then) && h.state().is_past(then));
        assert!(h.undo_to(&mut doc, then));
        assert_eq!(z_of(&doc, 0), was);
        // Redone and undone again it stands where it stood; another step in
        // the same place is another state.
        let here = h.state();
        h.redo(&r, &mut doc, &Context::default()).unwrap();
        assert_ne!(h.state(), here);
        h.undo(&mut doc);
        assert_eq!(h.state(), here);
        h.undo(&mut doc);
        step(&mut h, &mut doc, 3.0);
        assert_ne!(h.state(), here);
        h.budget_bytes = 0;
        let then = h.state();
        step(&mut h, &mut doc, 1.0);
        step(&mut h, &mut doc, 1.0);
        assert!(!h.reaches(then), "the steps back are forgotten");
        assert!(!h.undo_to(&mut doc, then));
    }

    /// Steps that were taken in a history of their own go on top of the one
    /// they began at, and are undone from there. Nothing that could be done
    /// again is lost to them if there are none.
    #[test]
    fn a_history_goes_on_with_the_steps_of_another() {
        let r = registry();
        let step = |h: &mut History, doc: &mut Document, by: f64| {
            let ctx = Context::default();
            h.dispatch(&r, doc, &ctx, "mesh.move_selected", &params(by))
                .unwrap();
        };
        let mut doc = doc_with_selection();
        let mut h = History::new();
        step(&mut h, &mut doc, 1.0);
        step(&mut h, &mut doc, 2.0);
        h.undo(&mut doc);
        let (then, was) = (h.state(), z_of(&doc, 0));
        h.go_on_with(History::new());
        assert!(h.can_redo() && h.state() == then);

        let mut later = History::new();
        step(&mut later, &mut doc, 3.0);
        step(&mut later, &mut doc, 4.0);
        let far = z_of(&doc, 0);
        h.go_on_with(later);
        assert_eq!((h.cursor(), h.since(then).len()), (3, 2));
        assert!(!h.can_redo());
        let serials: Vec<u64> = h.entries().iter().map(|e| e.serial()).collect();
        assert!(serials.is_sorted_by(|a, b| a < b), "{serials:?}");
        assert!(h.undo_to(&mut doc, then));
        assert_eq!(z_of(&doc, 0), was);
        for _ in 0..2 {
            h.redo(&r, &mut doc, &Context::default()).unwrap();
        }
        assert_eq!(z_of(&doc, 0), far);

        // The older ones are forgotten before the later ones are.
        let then = h.state();
        let mut later = History::with_budget(0);
        for _ in 0..3 {
            step(&mut later, &mut doc, 1.0);
        }
        assert_eq!((later.evicted(), later.cursor()), (2, 1));
        h.go_on_with(later);
        assert_eq!((h.cursor(), h.entries().len()), (1, 1));
        assert!(!h.reaches(then));
        assert_eq!(h.state().steps, then.steps + 3);
    }

    #[test]
    fn the_most_recent_entry_is_never_evicted() {
        // A budget that could discard the operation just performed would make
        // undo untrustworthy, which is worse than exceeding a soft limit.
        let mut doc = doc_with_selection();
        let r = registry();
        let mut h = History::with_budget(0);
        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(1.0),
        )
        .unwrap();
        assert_eq!(h.entries().len(), 1);
        assert!(h.can_undo());
    }

    #[test]
    fn undo_and_redo_report_availability_correctly() {
        let mut doc = doc_with_selection();
        let r = registry();
        let mut h = History::new();
        assert!(!h.can_undo() && !h.can_redo());
        assert!(!h.undo(&mut doc));

        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(1.0),
        )
        .unwrap();
        assert!(h.can_undo() && !h.can_redo());

        h.undo(&mut doc);
        assert!(!h.can_undo() && h.can_redo());
        assert!(h.redo(&r, &mut doc, &Context::default()).is_ok());
        assert!(h.can_undo() && !h.can_redo());
    }

    #[test]
    fn a_long_text_value_is_shortened_for_reading_and_kept_for_replaying() {
        let mut params = PropertyMap::new();
        params.set(
            "data",
            kreate_reflect::PropertyValue::Text("ab".repeat(500_000)),
        );
        params.set("name", kreate_reflect::PropertyValue::Text("Chair".into()));
        let entry = HistoryEntry {
            op_id: "object.paste".into(),
            params,
            label: "Paste".into(),
            payload: UndoPayload::Snapshot(Box::new(Document::new())),
            held: 0,
            quiet: Vec::new(),
            kept: Vec::new(),
            schema: &[],
            serial: 1,
        };
        let shown = entry.to_script_preview(20);
        assert!(shown.len() < 200, "{shown}");
        assert!(shown.contains("(1000000 bytes)"));
        assert!(shown.contains("Chair"));
        assert!(entry.to_script_call().len() > 1_000_000);
    }

    /// A step is told from every other, those of its name too, for as long as
    /// it is what it was.
    #[test]
    fn a_step_is_known_by_its_number() {
        let mut doc = doc_with_selection();
        let r = registry();
        let ctx = Context::default();
        let mut h = History::new();
        let step = |h: &mut History, doc: &mut Document, by: f64| {
            h.dispatch(&r, doc, &ctx, "mesh.move_selected", &params(by))
                .unwrap();
        };
        let numbers = |h: &History| -> Vec<u64> {
            let steps = &h.entries()[..h.cursor()];
            steps.iter().map(HistoryEntry::serial).collect()
        };
        step(&mut h, &mut doc, 1.0);
        let then = h.state();
        assert!(h.since(then).is_empty());
        step(&mut h, &mut doc, 1.0);
        let was = numbers(&h);
        assert!(was[0] != was[1], "{was:?}");
        assert_eq!(h.since(then)[0].serial(), was[1]);
        h.undo(&mut doc);
        assert!(h.since(then).is_empty());
        h.redo(&registry(), &mut doc, &Context::default()).unwrap();
        assert_eq!(numbers(&h), was, "undone and done again");
        h.adjust_last(&registry(), &mut doc, &Context::default(), &params(2.0))
            .unwrap();
        let altered = numbers(&h);
        assert!(altered[0] == was[0] && altered[1] != was[1]);
        h.undo(&mut doc);
        step(&mut h, &mut doc, 1.0);
        let other = numbers(&h);
        assert!(other[0] == was[0] && !was.contains(&other[1]) && other[1] != altered[1]);
    }

    /// Steps back that were taken to look, and no further than there are any.
    #[test]
    fn a_history_is_put_back_where_it_was_without_running_anything() {
        let mut doc = doc_with_selection();
        let (r, ctx) = (registry(), Context::default());
        let mut h = History::new();
        for by in [1.0, 2.0, 3.0] {
            h.dispatch(&r, &mut doc, &ctx, "mesh.move_selected", &params(by))
                .unwrap();
        }
        h.undo(&mut doc);
        let (was, then) = (doc.clone(), h.state());
        assert_eq!(z_of(&doc, 0), 3.0);
        h.undo(&mut doc);
        h.undo(&mut doc);
        assert_eq!(z_of(&doc, 0), 0.0);
        h.skip(2);
        doc.adopt(was);
        assert!(h.state() == then && h.can_redo());
        assert!(h.redo(&r, &mut doc, &ctx).unwrap());
        assert_eq!(z_of(&doc, 0), 6.0);
        assert!(h.undo(&mut doc) && h.undo(&mut doc));
        assert_eq!(z_of(&doc, 0), 1.0);
        h.skip(-9);
        assert_eq!(h.cursor(), 0);
        h.skip(9);
        assert_eq!(h.cursor(), 3);
    }

    #[test]
    fn a_history_entry_carries_a_label_for_the_panel() {
        let mut doc = doc_with_selection();
        let r = registry();
        let mut h = History::new();
        h.dispatch(
            &r,
            &mut doc,
            &Context::default(),
            "mesh.move_selected",
            &params(1.0),
        )
        .unwrap();
        assert_eq!(h.last().unwrap().label, "Move Selected");
    }

    #[test]
    #[cfg_attr(
        not(debug_assertions),
        ignore = "the validation hook is compiled out of release builds"
    )]
    fn the_dispatcher_catches_an_operator_that_corrupts_a_mesh() {
        // The plan's first-listed risk, made observable: an operator leaves bad
        // data, and the failure names *that* operator rather than surfacing three
        // operations later as an unattributable crash — and is turned back,
        // rather than ending the application.
        let mut registry = OperatorRegistry::new();
        registry.register::<AddCube>();
        registry.register::<CorruptMesh>();
        let mut history = History::new();
        let mut doc = Document::new();
        let ctx = Context::default();

        let mut size = PropertyMap::new();
        size.set("size", PropertyValue::Float(2.0));
        history
            .dispatch(&registry, &mut doc, &ctx, "object.add_cube", &size)
            .unwrap();

        let steps = history.cursor();
        let err = history
            .dispatch(
                &registry,
                &mut doc,
                &ctx,
                "test.corrupt_mesh",
                &PropertyMap::new(),
            )
            .unwrap_err();
        assert!(err.to_string().contains("test.corrupt_mesh"), "{err}");
        assert_eq!(history.cursor(), steps, "no step for what was undone");
        assert!(doc.meshes().all(|(_, m)| m.validate().is_empty()));
    }

    #[test]
    fn modal_sessions_reuse_base_edit_sessions_across_topology_drags() {
        let mut reg = OperatorRegistry::new();
        crate::register_builtin(&mut reg);
        let mut doc = Document::new();
        let obj = doc.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        doc.selection.add(obj);
        let mesh_id = doc.object(obj).unwrap().mesh().unwrap();
        kreate_mesh::selection::set_selected(
            doc.mesh_mut(mesh_id).unwrap(),
            kreate_mesh::Domain::Face,
            0,
            true,
        );

        let mut sessions = crate::EditSessions::new();
        sessions.open_for(&doc, &[mesh_id]);
        let orig_edges = sessions.get(mesh_id).unwrap().corner_edges();

        let ctx = Context {
            mode: crate::mode::Mode::EditMesh,
        };
        let mut history = History::new();
        let mut p = PropertyMap::new();
        p.set("offset", PropertyValue::Float(0.5));

        let mut modal = history
            .begin_modal(
                &reg,
                &mut doc,
                Some(&mut sessions),
                &ctx,
                "mesh.extrude_region",
                &p,
            )
            .unwrap()
            .expect("extrude began");
        assert!(
            modal.sessions_before.is_some(),
            "topology modal captures pre-gesture EditSessions"
        );
        assert_eq!(
            std::sync::Arc::as_ptr(
                &modal
                    .sessions_before
                    .as_ref()
                    .unwrap()
                    .get(mesh_id)
                    .unwrap()
                    .corner_edges()
            ),
            std::sync::Arc::as_ptr(&orig_edges),
            "base corner_edges Arc is shared without rebuilding"
        );

        p.set("offset", PropertyValue::Float(1.2));
        history
            .update_modal(&reg, &mut doc, Some(&mut sessions), &ctx, &mut modal, &p)
            .unwrap();
        assert_eq!(doc.mesh(mesh_id).unwrap().num_faces(), 10);
        history.commit_modal(modal);
        assert!(history.undo(&mut doc));
        assert_eq!(doc.mesh(mesh_id).unwrap().num_faces(), 6);
    }

    #[test]
    fn a_gesture_ending_on_a_declined_value_leaves_no_entry() {
        let mut reg = OperatorRegistry::new();
        crate::register_builtin(&mut reg);
        let mut doc = Document::new();
        let obj = doc.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        doc.selection.add(obj);
        let mesh_id = doc.object(obj).unwrap().mesh().unwrap();
        for e in 0..doc.mesh(mesh_id).unwrap().num_edges() {
            kreate_mesh::selection::set_selected(
                doc.mesh_mut(mesh_id).unwrap(),
                kreate_mesh::Domain::Edge,
                e,
                true,
            );
        }
        let ctx = Context {
            mode: crate::mode::Mode::EditMesh,
        };
        let mut history = History::new();
        let mut p = PropertyMap::new();
        p.set("width", PropertyValue::Float(0.2));
        let mut modal = history
            .begin_modal(&reg, &mut doc, None, &ctx, "mesh.bevel", &p)
            .unwrap()
            .expect("bevel began");
        // Dragged back to no bevel at all, and confirmed there.
        p.set("width", PropertyValue::Float(0.0));
        let _ = history.update_modal(&reg, &mut doc, None, &ctx, &mut modal, &p);
        assert_eq!(doc.mesh(mesh_id).unwrap().num_faces(), 6);
        history.commit_modal(modal);
        assert_eq!(history.cursor(), 0, "nothing happened, so no step");
        assert!(!history.undo(&mut doc));
    }

    /// A mesh several snapshots have is charged once when it is replaced, and
    /// not before; one of which only the positions are new, for those.
    #[test]
    fn a_replaced_mesh_is_charged_once() {
        let r = registry();
        let ctx = Context::default();
        let mut doc = doc_with_selection();
        let mesh_id = doc.meshes().next().unwrap().0;
        *doc.mesh_mut(mesh_id).unwrap() = kreate_mesh::primitives::uv_sphere(1.0, 64, 48);
        let whole = doc.mesh(mesh_id).unwrap().memory_bytes();
        let mut h = History::new();
        let add = |h: &mut History, doc: &mut Document| {
            h.dispatch(&r, doc, &ctx, "object.add_cube", &PropertyMap::new())
                .unwrap();
        };
        for _ in 0..4 {
            add(&mut h, &mut doc);
        }
        let shared = h.bytes();
        assert!(shared < whole, "{shared} held of a live mesh of {whole}");

        // Replaced by something that is no operator: the last step has it.
        *doc.mesh_mut(mesh_id).unwrap() = kreate_mesh::primitives::uv_sphere(1.0, 64, 48);
        add(&mut h, &mut doc);
        let replaced = h.bytes() - shared;
        assert!(
            replaced >= whole && replaced < whole * 3 / 2,
            "{replaced} held of a mesh of {whole}"
        );

        // Moved: the faces are the same ones.
        let before = h.bytes();
        let mesh = doc.mesh_mut(mesh_id).unwrap();
        mesh.positions_mut()[0].z += 1.0;
        let positions = mesh.positions().len() * 12;
        add(&mut h, &mut doc);
        let moved = h.bytes() - before;
        assert!(
            moved >= positions && moved < positions + whole / 4,
            "{moved} held of {positions} bytes of positions"
        );

        // And what is forgotten is given back.
        h.budget_bytes = h.bytes() - 1;
        add(&mut h, &mut doc);
        assert!(h.evicted() > 0 && h.bytes() <= h.budget_bytes);
    }
}
