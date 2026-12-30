//! Drawing sheets: making them, laying views on them, and writing sizes,
//! notes, tolerances and surface finishes there. See
//! `kreate_scene::sheet` for what a sheet is and `kreate_io::sheet` for how
//! it is drawn.
//!
//! A sheet, a view and each thing written have a number, their identity in
//! the sheet, which an operator that makes one says and `sheet.set`,
//! `sheet.move` and `sheet.remove` take.

use kreate_math::{DVec2, DVec3};
use kreate_scene::drawing::Tolerance;
use kreate_scene::expression::evaluate_in;
use kreate_scene::sheet::{
    scale_from, Anchor, Characteristic, Condition, Finishing, Item, Look, Paper, Projection, Sheet,
    Side, SizeKind, TableKind,
};
use kreate_scene::{DocMut, Document, Uid};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::sheets::Stuff;
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<New>();
    registry.register::<Copy>();
    registry.register::<EachPart>();
    registry.register::<Set>();
    registry.register::<Move>();
    registry.register::<Remove>();
    registry.register::<AddView>();
    registry.register::<AddDetail>();
    registry.register::<AddSize>();
    registry.register::<AddNote>();
    registry.register::<AddFinish>();
    registry.register::<AddTolerance>();
    registry.register::<AddDatum>();
}

fn failed<T>(why: impl Into<String>) -> Result<T, OpError> {
    Err(OpError::Failed(why.into()))
}

/// The place in the list of the sheet asked for: by its name, its drawing
/// number or its identity; the last one when none is.
pub fn asked(doc: &Document, what: &str) -> Result<usize, OpError> {
    let sheets = &doc.design.sheets;
    let what = what.trim();
    if what.is_empty() {
        return sheets
            .len()
            .checked_sub(1)
            .ok_or_else(|| OpError::Failed("there is no drawing sheet yet: sheet.new".into()));
    }
    let by_name = sheets.iter().position(|s| s.name == what);
    let by_id = || {
        let id: u32 = what.parse().ok()?;
        sheets.iter().position(|s| s.id == id)
    };
    let by_number = || sheets.iter().position(|s| s.block.number == what);
    by_name.or_else(by_id).or_else(by_number).ok_or_else(|| {
        let names: Vec<&str> = sheets.iter().map(|s| s.name.as_str()).collect();
        OpError::Failed(match names.is_empty() {
            true => "there is no drawing sheet yet: sheet.new".into(),
            false => format!("no sheet {what:?}: there is {}", names.join(", ")),
        })
    })
}

/// A length as somebody writes one: metres, or with a unit of its own.
fn length(text: &str) -> Result<f64, OpError> {
    let v = evaluate_in(text, 1.0, &|_| None)
        .map_err(|e| OpError::Failed(format!("{text:?} is no length: {e}")))?;
    match v.is_finite() {
        true => Ok(v),
        false => failed(format!("{text:?} is no length")),
    }
}

/// Two numbers: `120, 80`.
fn two(text: &str) -> Result<DVec2, OpError> {
    let of = |t: &str| t.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    text.trim()
        .trim_matches(['(', ')'])
        .split_once(',')
        .and_then(|(x, y)| Some(DVec2::new(of(x)?, of(y)?)))
        .ok_or_else(|| OpError::Failed(format!("{text:?}: two numbers are wanted, x, y")))
}

fn yes_or_no(text: &str) -> Result<bool, OpError> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => failed(format!("{text:?}: true or false is wanted")),
    }
}

/// A scale, or none for one the sheet finds itself.
fn scale(text: &str) -> Result<Option<f64>, OpError> {
    match text.trim() {
        "" | "auto" => Ok(None),
        t => match scale_from(t) {
            Some(s) => Ok(Some(s)),
            None => failed(format!("{t:?} is no scale: 1:5, 2:1 or auto")),
        },
    }
}

fn side(text: &str) -> Result<Side, OpError> {
    Side::from_tag(&text.trim().to_ascii_lowercase()).ok_or_else(|| {
        let all = Side::ALL.iter().map(|s| s.tag());
        let all: Vec<&str> = all.chain(TableKind::ALL.iter().map(|t| t.tag())).collect();
        OpError::Failed(format!("no view {text:?}: there is {}", all.join(", ")))
    })
}

/// How high over a floor its plan is cut: over the sills of the windows, so
/// they are in it with the doors.
pub const PLAN_HEIGHT: f64 = 1.2;

/// What a view shows, in words: `front`, `iso`, `section right`, `section
/// front 20mm`, `plan`, `plan 1F`, `plan 4.2`, or the table `doors`.
fn look(doc: &Document, words: &str, sheet: &Sheet) -> Result<Look, OpError> {
    let words = words.trim();
    let (first, rest) = words.split_once(char::is_whitespace).unwrap_or((words, ""));
    let rest = rest.trim();
    let first = first.to_ascii_lowercase();
    let table = if first == "table" {
        rest.to_ascii_lowercase()
    } else {
        first.clone()
    };
    if let Some(kind) = TableKind::from_tag(&table).filter(|_| rest.is_empty() || first == "table")
    {
        return Ok(Look::Table(kind));
    }
    match first.as_str() {
        "section" => {
            let (of, at) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let side = side(if of.is_empty() { "front" } else { of })?;
            if side == Side::Iso {
                return failed("a section is square to one of the sides, not from the iso view");
            }
            Ok(Look::Cut {
                side,
                at: match at.trim() {
                    "" | "middle" => None,
                    at => Some(length(at)?),
                },
                letter: sheet.next_letter(),
            })
        }
        "plan" => {
            let storey = doc
                .design
                .storeys
                .iter()
                .filter(|s| s.name == rest || rest.is_empty())
                // The one at the ground, when none is named.
                .min_by(|a, b| a.level.abs().total_cmp(&b.level.abs()));
            let at = match (storey, rest) {
                (Some(s), _) => s.level + PLAN_HEIGHT,
                (None, "") => PLAN_HEIGHT,
                (None, at) => length(at)?,
            };
            Ok(Look::Cut {
                side: Side::Top,
                at: Some(at),
                letter: String::new(),
            })
        }
        _ => Ok(Look::From(side(words)?)),
    }
}

/// Objects by their names, parted by commas.
fn objects(doc: &Document, names: &str) -> Result<Vec<Uid>, OpError> {
    names
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(|n| {
            let id = super::object_asked(doc, n)?;
            Ok(doc.object(id).expect("just found").uid)
        })
        .collect()
}

/// A tolerance as a drawing writes it: `±0.1`, `+0.2 -0.1`, `10.2/9.9`, `H7`.
/// Its numbers are in `one`s: the document's unit, or degrees.
pub fn tolerance(text: &str, one: f64) -> Result<Option<Tolerance>, OpError> {
    let t = text.trim();
    if t.is_empty() || t == "none" {
        return Ok(None);
    }
    let number = |s: &str| {
        let s = s.trim().replace('−', "-");
        s.parse::<f64>().ok().filter(|v| v.is_finite())
    };
    let both = ["±", "+/-", "+-"].iter().find_map(|p| t.strip_prefix(p));
    if let Some(v) = both {
        return match number(v) {
            Some(v) => Ok(Some(Tolerance::Symmetric(v.abs() * one))),
            None => failed(format!("{t:?}: a number is wanted after ±")),
        };
    }
    let letters = t.chars().any(char::is_alphabetic);
    if letters {
        return Ok(Some(Tolerance::Fit(t.into())));
    }
    let parts: Vec<f64> = t
        .split(['/', ' '])
        .filter(|p| !p.trim().is_empty())
        .filter_map(number)
        .collect();
    let signed = t.starts_with(['+', '-', '−']) || parts.first() == Some(&0.0);
    match (signed, parts.as_slice()) {
        (true, [a, b]) => Ok(Some(Tolerance::Deviation {
            upper: a.max(*b) * one,
            lower: a.min(*b) * one,
        })),
        (false, [a, b]) => Ok(Some(Tolerance::Limits {
            upper: a.max(*b) * one,
            lower: a.min(*b) * one,
        })),
        _ => failed(format!(
            "{t:?} is no tolerance: ±0.1, +0.2 -0.1, 10.2/9.9 or a fit like H7"
        )),
    }
}

/// A tolerance as [`tolerance`] reads it back.
pub fn tolerance_text(t: &Tolerance, one: f64) -> String {
    let say = |v: f64| {
        let s = format!("{:.6}", v / one);
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s == "-0" { "0" } else { s }.to_string()
    };
    let signed = |v: f64| match say(v) {
        s if s.starts_with('-') || s == "0" => s,
        s => format!("+{s}"),
    };
    match t {
        Tolerance::Symmetric(v) => format!("±{}", say(*v)),
        Tolerance::Deviation { upper, lower } => {
            // One of them has to have its sign, to be told from two limits.
            let (upper, lower) = (signed(*upper), signed(*lower));
            let upper = if upper == "0" { "+0".into() } else { upper };
            format!("{upper} {lower}")
        }
        Tolerance::Limits { upper, lower } => format!("{}/{}", say(*upper), say(*lower)),
        Tolerance::Fit(fit) => fit.clone(),
    }
}

/// What a sheet is called that nobody named.
fn free_name(doc: &Document, wish: &str) -> String {
    let taken = |n: &str| doc.design.sheets.iter().any(|s| s.name == n);
    if !wish.is_empty() && !taken(wish) {
        return wish.into();
    }
    let stem = if wish.is_empty() { "Sheet" } else { wish };
    (1..)
        // i18n-exempt: the document's content
        .map(|n| format!("{stem} {n}"))
        .find(|n| !taken(n))
        .unwrap_or_default()
}

fn next_id(doc: &Document) -> u32 {
    doc.design.sheets.iter().map(|s| s.id).max().unwrap_or(0) + 1
}

/// Says what was made, for whoever is to name it next.
fn made(sheet: &Sheet, what: &str, id: u32) {
    crate::report::say(format!("{what} {id} on {}", sheet.name));
}

// --- the sheet ---------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct NewParams {
    /// What it is called in the list; empty for "Sheet 1" and on.
    pub name: String,
    #[param(variants("A4", "A3", "A2", "A1", "A0"))]
    pub paper: u32,
    pub landscape: bool,
    /// How the views lie about the front one: third angle has the top view
    /// above it, first angle below.
    #[param(variants("first", "third"))]
    pub projection: u32,
    /// The scale, `1:5`; empty for the largest standard one the views fit at.
    pub scale: String,
    /// What it shows, parted by commas: `front`, `back`, `left`, `right`,
    /// `top`, `bottom`, `iso`; `section right 20mm` for a cut at an X of
    /// 20 mm, `section front` for one through the middle; `plan 1F` for a
    /// storey's floor plan, or `plan 1.2` for one cut at that height; and of a
    /// building the tables `doors`, `windows`, `rooms`, `walls` (what they
    /// are built of) and `quantities`.
    /// Empty for what suits the scene: the front, the top, the right and an
    /// isometric view of parts; the plan of each storey, two elevations and
    /// a section of a building.
    pub views: String,
    /// The objects it draws, by name, parted by commas; empty for all that
    /// are shown.
    pub objects: String,
    /// With a parts list, and the parts numbered; `auto` for one on every
    /// sheet but a building's.
    #[param(variants("auto", "yes", "no"))]
    pub list: u32,
    pub title: String,
    /// The drawing number.
    pub number: String,
    pub revision: String,
    pub material: String,
    pub author: String,
    pub date: String,
    /// What holds where nothing else is said: `ISO 2768-mK`.
    pub general: String,
}

impl Default for NewParams {
    fn default() -> Self {
        Self {
            name: String::new(),
            paper: 1,
            landscape: true,
            projection: 1,
            scale: String::new(),
            views: String::new(),
            objects: String::new(),
            list: 0,
            title: String::new(),
            number: String::new(),
            revision: String::new(),
            material: String::new(),
            author: String::new(),
            date: String::new(),
            general: String::new(),
        }
    }
}

/// Makes a drawing sheet: views of the parts on paper, their sizes, a title
/// block and a parts list. It is kept in the document and follows the parts
/// as they change; export it as a PDF or a DXF.
pub struct New;

impl Operator for New {
    type Params = NewParams;
    fn id() -> &'static str {
        "sheet.new"
    }
    fn label() -> &'static str {
        "New Drawing Sheet"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let mut sheet = Sheet::with(&[]);
        sheet.objects = objects(d, &params.objects)?;
        let building = crate::sheets::is_building(d, &sheet);
        let mut views: Vec<String> = params
            .views
            .split(',')
            .filter(|w| !w.trim().is_empty())
            .map(str::to_string)
            .collect();
        if views.is_empty() && building {
            let storeys = d.design.storeys.iter();
            views.extend(storeys.map(|s| format!("plan {}", s.name)));
            if views.is_empty() {
                views.push("plan".into());
            }
            views.extend(["front", "right", "section front"].map(String::from));
        }
        if views.is_empty() {
            for look in Sheet::default().views {
                sheet.add_view(look.look);
            }
        }
        for words in views {
            let look = look(d, &words, &sheet)?;
            let id = sheet.add_view(look);
            if let (true, Some(v)) = (building, sheet.view_mut(id)) {
                v.hidden = false;
            }
        }
        sheet.id = next_id(d);
        sheet.name = free_name(d, params.name.trim());
        sheet.paper = Paper::ALL[(params.paper as usize).min(Paper::ALL.len() - 1)];
        sheet.landscape = params.landscape;
        sheet.projection = match params.projection {
            0 => Projection::First,
            _ => Projection::Third,
        };
        sheet.scale = scale(&params.scale)?;
        sheet.list = match params.list {
            0 => !building,
            n => n == 1,
        };
        let b = &mut sheet.block;
        b.title.clone_from(&params.title);
        b.number.clone_from(&params.number);
        b.revision.clone_from(&params.revision);
        b.material.clone_from(&params.material);
        b.author.clone_from(&params.author);
        b.date.clone_from(&params.date);
        b.general.clone_from(&params.general);
        crate::report::say(format!("{} ({})", sheet.name, sheet.id));
        doc.document_mut().design.sheets.push(sheet);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct CopyParams {
    /// The sheet, by name, number or identity; empty for the last.
    pub sheet: String,
    /// The copy's name; empty for the sheet's own with a number after it.
    pub name: String,
}

/// Another sheet like one there is.
pub struct Copy;

impl Operator for Copy {
    type Params = CopyParams;
    fn id() -> &'static str {
        "sheet.copy"
    }
    fn label() -> &'static str {
        "Duplicate Drawing Sheet"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.sheets.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = asked(d, &params.sheet)?;
        let mut sheet = d.design.sheets[at].clone();
        let wish = params.name.trim();
        sheet.name = free_name(d, if wish.is_empty() { &sheet.name } else { wish });
        sheet.id = next_id(d);
        crate::report::say(format!("{} ({})", sheet.name, sheet.id));
        doc.document_mut().design.sheets.insert(at + 1, sheet);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct EachPartParams {
    /// The sheet of them together, by name, number or identity; empty for
    /// the last.
    pub sheet: String,
}

/// A sheet for each part of a sheet's parts list, on paper like that one's:
/// what a workshop makes the parts by, where that one shows how they go
/// together.
pub struct EachPart;

impl Operator for EachPart {
    type Params = EachPartParams;
    fn id() -> &'static str {
        "sheet.each_part"
    }
    fn label() -> &'static str {
        "New Sheet for Each Part"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.sheets.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = asked(d, &params.sheet)?;
        let of = d.design.sheets[at].clone();
        let stuff = Stuff::of(d, &of, &mut Default::default(), &Default::default());
        let each = stuff.one_of_each();
        if each.len() < 2 {
            return failed(format!("{} has one part only, and is its sheet", of.name));
        }
        for (k, (part, row)) in each.into_iter().zip(stuff.rows()).enumerate() {
            let d = doc.document_mut();
            let mut sheet = Sheet {
                id: next_id(d),
                name: free_name(d, &row.name),
                paper: of.paper,
                landscape: of.landscape,
                projection: of.projection,
                list: false,
                objects: vec![part],
                block: of.block.clone(),
                ..Sheet::default()
            };
            sheet.block.title.clone_from(&row.name);
            sheet.block.material.clone_from(&row.material);
            if !of.block.number.trim().is_empty() {
                // i18n-exempt: a drawing number
                sheet.block.number = format!("{}-{}", of.block.number.trim(), k + 1);
            }
            crate::report::say(format!("{} ({})", sheet.name, sheet.id));
            d.design.sheets.push(sheet);
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetParams {
    /// The sheet, by name, number or identity; empty for the last.
    pub sheet: String,
    /// The view or the thing written, by its number on the sheet; 0 for the
    /// sheet itself.
    pub id: u32,
    /// Of the sheet: `name`, `paper`, `landscape`, `projection`, `scale`,
    /// `list`, `objects`, `title`, `number`, `revision`, `material`,
    /// `author`, `date`, `general`. Of a view: `side`, `cut`, `letter`,
    /// `centre`, `radius`, `at`, `scale`, `hidden`, `sizes`, `caption`, and of
    /// a table `table`, `at`, `caption`. Of a
    /// size: `text`, `tolerance`, `kind`, `at`; of the rest: `text`, `ra`,
    /// `how`, `what`, `tolerance`, `round`, `condition`, `datums`, `letter`,
    /// `at`.
    pub property: String,
    /// What it is to be, as text: `1:5`, `auto`, `true`, `±0.1`, `120, 80`.
    pub value: String,
}

/// Changes one property of a sheet, of a view on it, or of something written
/// there.
pub struct Set;

impl Operator for Set {
    type Params = SetParams;
    fn id() -> &'static str {
        "sheet.set"
    }
    fn label() -> &'static str {
        "Change Drawing Sheet"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.sheets.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = asked(d, &params.sheet)?;
        let mut sheet = d.design.sheets[at].clone();
        let (what, value) = (params.property.trim(), params.value.as_str());
        if params.id == 0 {
            if what == "name" {
                let wish = value.trim();
                if wish.is_empty() {
                    return failed("a sheet needs a name");
                }
                if wish != sheet.name {
                    sheet.name = free_name(d, wish);
                }
            } else {
                set_sheet(d, &mut sheet, what, value)?;
            }
        } else if sheet.view(params.id).is_some() {
            set_view(&mut sheet, params.id, what, value)?;
        } else if sheet.item(params.id).is_some() {
            let one = d.design.length_unit.metres();
            set_item(&mut sheet, params.id, what, value, one)?;
        } else {
            return failed(format!("nothing {} on {}", params.id, sheet.name));
        }
        doc.document_mut().design.sheets[at] = sheet;
        Ok(OpResult::Finished)
    }
}

fn unknown<T>(of: &str, what: &str, known: &str) -> Result<T, OpError> {
    failed(format!("{of} has no {what:?}: it has {known}"))
}

fn set_sheet(d: &Document, s: &mut Sheet, what: &str, value: &str) -> Result<(), OpError> {
    let b = &mut s.block;
    match what {
        "paper" => match Paper::from_name(value) {
            Some(p) => s.paper = p,
            None => return failed(format!("no paper {value:?}: A4, A3, A2, A1 or A0")),
        },
        "landscape" => s.landscape = yes_or_no(value)?,
        "projection" => {
            s.projection = match value.trim() {
                "first" => Projection::First,
                "third" => Projection::Third,
                _ => return failed(format!("{value:?}: first or third is wanted")),
            }
        }
        "scale" => s.scale = scale(value)?,
        "list" => s.list = yes_or_no(value)?,
        "objects" => s.objects = objects(d, value)?,
        "title" => b.title = value.into(),
        "number" => b.number = value.into(),
        "revision" => b.revision = value.into(),
        "material" => b.material = value.into(),
        "author" => b.author = value.into(),
        "date" => b.date = value.into(),
        "general" => b.general = value.into(),
        _ => {
            return unknown(
                "a sheet",
                what,
                "name, paper, landscape, projection, scale, list, objects, title, number, \
                 revision, material, author, date, general",
            )
        }
    }
    Ok(())
}

fn set_view(s: &mut Sheet, id: u32, what: &str, value: &str) -> Result<(), OpError> {
    let v = s.view_mut(id).expect("looked for");
    match (what, &mut v.look) {
        ("side", Look::From(of)) => *of = side(value)?,
        ("side", Look::Cut { side: of, at, .. }) => {
            let to = side(value)?;
            if to == Side::Iso {
                return failed("a section is square to one of the sides, not from the iso view");
            }
            if to.axis() != of.axis() {
                *at = None;
            }
            *of = to;
        }
        ("cut", Look::Cut { at, .. }) => {
            *at = match value.trim() {
                "" | "middle" => None,
                v => Some(length(v)?),
            }
        }
        ("letter", Look::Cut { letter, .. } | Look::Detail { letter, .. }) => {
            *letter = value.trim().into()
        }
        ("centre", Look::Detail { centre, .. }) => {
            *centre = two(value)?.clamp(DVec2::ZERO, DVec2::ONE)
        }
        ("radius", Look::Detail { radius, .. }) => {
            let r = value.trim().parse::<f64>().ok().filter(|r| r.is_finite());
            *radius = match r {
                Some(r) => r.clamp(Look::DETAIL_RADIUS.0, Look::DETAIL_RADIUS.1),
                None => return failed(format!("{value:?}: a share of the view is wanted")),
            }
        }
        ("at", _) => {
            v.at = match value.trim() {
                "" | "auto" => None,
                t => Some(two(t)?),
            }
        }
        ("scale" | "hidden" | "sizes", Look::Table(_)) => {
            return unknown("a table", what, "table, at, caption");
        }
        ("table", Look::Table(kind)) => match TableKind::from_tag(value.trim()) {
            Some(to) => *kind = to,
            None => {
                let all: Vec<&str> = TableKind::ALL.iter().map(|t| t.tag()).collect();
                return failed(format!("no table {value:?}: there is {}", all.join(", ")));
            }
        },
        ("scale", _) => v.scale = scale(value)?,
        ("hidden", _) => v.hidden = yes_or_no(value)?,
        ("sizes", _) => v.sizes = yes_or_no(value)?,
        ("caption", _) => v.caption = value.trim().into(),
        (_, look) => {
            let own = match look {
                Look::From(_) => "side",
                Look::Cut { .. } => "side, cut, letter",
                Look::Detail { .. } => "centre, radius, letter",
                Look::Table(_) => return unknown("a table", what, "table, at, caption"),
            };
            let known = format!("{own}, at, scale, hidden, sizes, caption");
            return unknown("this view", what, &known);
        }
    }
    Ok(())
}

fn set_item(s: &mut Sheet, id: u32, what: &str, value: &str, unit: f64) -> Result<(), OpError> {
    let i = s.item_mut(id).expect("looked for");
    if what == "at" {
        let to = two(value)?;
        match &mut i.item {
            Item::Size { offset, .. } => *offset = to,
            _ => i.at = to,
        }
        return Ok(());
    }
    let known = match (&mut i.item, what) {
        (Item::Size { text, .. }, "text") => {
            *text = value.into();
            return Ok(());
        }
        (
            Item::Size {
                kind, tolerance: t, ..
            },
            "tolerance",
        ) => {
            *t = tolerance(value, one_of(*kind, unit))?;
            return Ok(());
        }
        (Item::Size { kind, points, .. }, "kind") => {
            let to = size_kind(value)?;
            if points.len() < to.points() {
                return failed(format!("{} takes {} points", to.tag(), to.points()));
            }
            *kind = to;
            return Ok(());
        }
        (Item::Size { .. }, _) => "text, tolerance, kind, at",
        (Item::Note { text, .. }, "text") => {
            *text = value.into();
            return Ok(());
        }
        (Item::Note { .. }, _) => "text, at",
        (Item::Finish { ra, .. }, "ra") => {
            *ra = positive(value)?;
            return Ok(());
        }
        (Item::Finish { how, .. }, "how") => {
            let Some(to) = Finishing::from_tag(value.trim()) else {
                return failed(format!("{value:?}: any, machined or unmachined is wanted"));
            };
            *how = to;
            return Ok(());
        }
        (Item::Finish { .. }, _) => "ra, how, at",
        (Item::Frame { what: of, .. }, "what") => {
            *of = characteristic(value)?;
            return Ok(());
        }
        (Item::Frame { tolerance, .. }, "tolerance") => {
            *tolerance = positive(value)? * unit;
            return Ok(());
        }
        (Item::Frame { round, .. }, "round") => {
            *round = yes_or_no(value)?;
            return Ok(());
        }
        (Item::Frame { condition, .. }, "condition") => {
            *condition = match value.trim() {
                "none" | "" => Condition::None,
                "most" | "M" => Condition::Most,
                "least" | "L" => Condition::Least,
                _ => return failed(format!("{value:?}: none, most or least is wanted")),
            };
            return Ok(());
        }
        (Item::Frame { datums, .. }, "datums") => {
            *datums = datum_letters(value);
            return Ok(());
        }
        (Item::Frame { .. }, _) => "what, tolerance, round, condition, datums, at",
        (Item::Datum { letter, .. }, "letter") => {
            *letter = value.trim().into();
            return Ok(());
        }
        (Item::Datum { .. }, _) => "letter, at",
    };
    unknown("this", what, known)
}

/// What a tolerance's numbers are of: the document's unit, or degrees.
fn one_of(kind: SizeKind, unit: f64) -> f64 {
    match kind {
        SizeKind::Angle => 1f64.to_radians(),
        _ => unit,
    }
}

fn positive(text: &str) -> Result<f64, OpError> {
    match text.trim().parse::<f64>() {
        Ok(v) if v.is_finite() && v > 0.0 => Ok(v),
        _ => failed(format!("{text:?}: a number over nought is wanted")),
    }
}

fn size_kind(text: &str) -> Result<SizeKind, OpError> {
    SizeKind::from_tag(text.trim()).ok_or_else(|| {
        let all: Vec<&str> = SizeKind::ALL.iter().map(|k| k.tag()).collect();
        OpError::Failed(format!("no kind {text:?}: there is {}", all.join(", ")))
    })
}

fn characteristic(text: &str) -> Result<Characteristic, OpError> {
    Characteristic::from_tag(text.trim()).ok_or_else(|| {
        let all: Vec<&str> = Characteristic::ALL.iter().map(|k| k.tag()).collect();
        OpError::Failed(format!("no {text:?}: there is {}", all.join(", ")))
    })
}

fn datum_letters(text: &str) -> Vec<String> {
    text.split([',', ' ', '|'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct MoveParams {
    /// The sheet, by name, number or identity; empty for the last.
    pub sheet: String,
    /// The view or the thing written, by its number on the sheet.
    pub id: u32,
    /// How far, in millimetres of paper, right and up.
    pub x: f64,
    pub y: f64,
}

/// Moves a view, or something written, over the paper. A view that was
/// where the projection had it stays from then on where it is put.
pub struct Move;

impl Operator for Move {
    type Params = MoveParams;
    fn id() -> &'static str {
        "sheet.move"
    }
    fn label() -> &'static str {
        "Move on Drawing Sheet"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.sheets.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = asked(d, &params.sheet)?;
        let mut sheet = d.design.sheets[at].clone();
        let by = DVec2::new(params.x, params.y);
        if !by.is_finite() {
            return failed("how far is wanted, in millimetres");
        }
        if let Some(i) = sheet.item_mut(params.id) {
            match &mut i.item {
                Item::Size { offset, .. } => *offset += by,
                _ => i.at += by,
            }
        } else if let Some(view) = sheet.view(params.id) {
            let from = match view.at {
                Some(at) => at,
                None => {
                    let stuff = Stuff::meshes_of(d, &sheet);
                    let page = stuff.with_job(&Default::default(), |job| {
                        kreate_io::sheet::compose(&sheet, job)
                    });
                    let placed = page.views.iter().find(|v| v.id == params.id);
                    match placed {
                        Some(v) => (v.lo + v.hi) * 0.5,
                        None => return failed("this view shows nothing: there are no parts"),
                    }
                }
            };
            sheet.view_mut(params.id).expect("just seen").at = Some(from + by);
        } else {
            return failed(format!("nothing {} on {}", params.id, sheet.name));
        }
        doc.document_mut().design.sheets[at] = sheet;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct RemoveParams {
    /// The sheet, by name, number or identity; empty for the last.
    pub sheet: String,
    /// The view or the thing written, by its number on the sheet; 0 for the
    /// whole sheet.
    pub id: u32,
}

/// Takes a sheet away, or a view with what is written on it, or one thing
/// written.
pub struct Remove;

impl Operator for Remove {
    type Params = RemoveParams;
    fn id() -> &'static str {
        "sheet.remove"
    }
    fn label() -> &'static str {
        "Remove from Drawing Sheet"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.sheets.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let at = asked(doc.document(), &params.sheet)?;
        let sheets = &mut doc.document_mut().design.sheets;
        if params.id == 0 {
            sheets.remove(at);
        } else if !sheets[at].remove(params.id) {
            return failed(format!("nothing {} on {}", params.id, sheets[at].name));
        }
        Ok(OpResult::Finished)
    }
}

// --- views -------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddViewParams {
    /// The sheet, by name, number or identity; empty for the last.
    pub sheet: String,
    /// What it shows: `front`, `back`, `left`, `right`, `top`, `bottom`,
    /// `iso`; `section right 20mm`, `section front`; `plan 1F`, `plan 1.2`;
    /// or a building's table: `doors`, `windows`, `rooms`, `walls`,
    /// `quantities`.
    pub view: String,
    /// Its own scale, `2:1`; empty for the sheet's.
    pub scale: String,
    /// Where its middle goes on the paper, in millimetres from the lower
    /// left corner, instead of where the projection has it.
    pub placed: bool,
    pub x: f64,
    pub y: f64,
}

impl Default for AddViewParams {
    fn default() -> Self {
        Self {
            sheet: String::new(),
            view: "front".into(),
            scale: String::new(),
            placed: false,
            x: 0.0,
            y: 0.0,
        }
    }
}

/// Lays another view of the parts on a sheet: from a side, or cut.
pub struct AddView;

impl Operator for AddView {
    type Params = AddViewParams;
    fn id() -> &'static str {
        "sheet.add_view"
    }
    fn label() -> &'static str {
        "Add View to Sheet"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.sheets.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = asked(d, &params.sheet)?;
        let mut sheet = d.design.sheets[at].clone();
        let look = look(d, &params.view, &sheet)?;
        let building = crate::sheets::is_building(d, &sheet);
        let id = sheet.add_view(look);
        if let (true, Some(v)) = (building, sheet.view_mut(id)) {
            v.hidden = false;
        }
        let v = sheet.view_mut(id).expect("just made");
        if v.look.table().is_none() {
            v.scale = scale(&params.scale)?;
        }
        let to = DVec2::new(params.x, params.y);
        v.at = (params.placed && to.is_finite()).then_some(to);
        made(&sheet, "view", id);
        doc.document_mut().design.sheets[at] = sheet;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddDetailParams {
    /// The sheet, by name, number or identity; empty for the last.
    pub sheet: String,
    /// The view it is a piece of, by its number; 0 for the first.
    pub of: u32,
    /// What it is about, in the world.
    #[param(unit = "length")]
    pub point: [f64; 3],
    /// How far about that it goes, on the parts.
    #[param(min = 0.0, unit = "length")]
    pub radius: f64,
    /// Its scale; empty for twice that of the view it is of.
    pub scale: String,
    /// Where its middle goes on the paper, in millimetres from the lower
    /// left corner, instead of where there is room.
    pub placed: bool,
    pub x: f64,
    pub y: f64,
}

impl Default for AddDetailParams {
    fn default() -> Self {
        Self {
            sheet: String::new(),
            of: 0,
            point: [0.0; 3],
            radius: 0.01,
            scale: String::new(),
            placed: false,
            x: 0.0,
            y: 0.0,
        }
    }
}

/// Draws a round piece of a view again, larger: a detail.
pub struct AddDetail;

impl Operator for AddDetail {
    type Params = AddDetailParams;
    fn id() -> &'static str {
        "sheet.add_detail"
    }
    fn label() -> &'static str {
        "Add Detail to Sheet"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.sheets.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = asked(d, &params.sheet)?;
        let mut sheet = d.design.sheets[at].clone();
        let of = view_asked(&sheet, params.of)?;
        let side = seen_from(&sheet, of).unwrap_or_default();
        let stuff = Stuff::meshes_of(d, &sheet);
        let page = stuff.with_job(&Default::default(), |job| {
            kreate_io::sheet::compose(&sheet, job)
        });
        let Some(view) = page.views.iter().find(|v| v.id == of) else {
            return failed("the view shows nothing: there are no parts");
        };
        let size = view.hi - view.lo;
        let on = view.to_paper(side.project(DVec3::from_array(params.point)));
        let centre = (on - view.lo) / size.max(DVec2::splat(1e-9));
        if !(centre.cmpge(DVec2::splat(-0.05)).all() && centre.cmple(DVec2::splat(1.05)).all()) {
            return failed(format!("the point is not in view {of}"));
        }
        let r = params.radius * 1e3 * view.scale / size.min_element().max(1e-9);
        let letter = sheet.next_letter();
        let id = sheet.add_view(Look::Detail {
            of,
            centre: centre.clamp(DVec2::ZERO, DVec2::ONE),
            radius: r.clamp(Look::DETAIL_RADIUS.0, Look::DETAIL_RADIUS.1),
            letter,
        });
        let v = sheet.view_mut(id).expect("just made");
        v.scale = scale(&params.scale)?;
        let to = DVec2::new(params.x, params.y);
        v.at = (params.placed && to.is_finite()).then_some(to);
        made(&sheet, "view", id);
        doc.document_mut().design.sheets[at] = sheet;
        Ok(OpResult::Finished)
    }
}

/// The side a view is seen from; a detail's is that of what it is of.
fn seen_from(sheet: &Sheet, id: u32) -> Option<Side> {
    let mut id = id;
    for _ in 0..=sheet.views.len() {
        match &sheet.view(id)?.look {
            Look::Detail { of, .. } => id = *of,
            look => return look.side(),
        }
    }
    None
}

/// A view by its number; the first one for 0.
fn view_asked(sheet: &Sheet, id: u32) -> Result<u32, OpError> {
    let found = match id {
        0 => sheet.views.iter().find(|v| v.look.table().is_none()),
        id => sheet.view(id),
    };
    if found.is_some_and(|v| v.look.table().is_some()) {
        return failed(format!(
            "{id} is a table: there are no parts to be seen on it"
        ));
    }
    found.map(|v| v.id).ok_or_else(|| {
        let known: Vec<String> = sheet.views.iter().map(|v| v.id.to_string()).collect();
        OpError::Failed(match known.is_empty() {
            true => format!("{} has no views", sheet.name),
            false => format!(
                "no view {id} on {}: there is {}",
                sheet.name,
                known.join(", ")
            ),
        })
    })
}

// --- what is written ---------------------------------------------------------

/// Writes something on a view and says its number.
fn write(
    doc: &mut DocMut<'_>,
    at: usize,
    view: u32,
    by: DVec2,
    what: &str,
    item: Item,
) -> Result<OpResult, OpError> {
    if !by.is_finite() {
        return failed("where it goes is wanted, in millimetres of paper");
    }
    let sheet = &mut doc.document_mut().design.sheets[at];
    let id = sheet.add_item(view, by, item);
    made(sheet, what, id);
    Ok(OpResult::Finished)
}

/// A point of the world tied to the part it is on.
fn tied(doc: &Document, sheet: &Sheet, p: [f64; 3]) -> Result<Anchor, OpError> {
    let mut all = Stuff::meshes_of(doc, sheet).tie(&[finite(p)?]);
    Ok(all.remove(0))
}

fn finite(p: [f64; 3]) -> Result<DVec3, OpError> {
    let p = DVec3::from_array(p);
    match p.is_finite() {
        true => Ok(p),
        false => failed("a point of the parts is wanted"),
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddSizeParams {
    /// The sheet, by name, number or identity; empty for the last.
    pub sheet: String,
    /// The view it is written on, by its number; 0 for the first.
    pub view: u32,
    /// Across the page, up it, straight between the points, across a
    /// circle, its radius, or an angle.
    #[param(variants("horizontal", "vertical", "aligned", "diameter", "radius", "angle"))]
    pub kind: u32,
    /// What it measures, in the world, three numbers a point: the two ends;
    /// for a diameter or a radius the middle and a point of the circle; for
    /// an angle its corner and a point each way, or two points of each of
    /// the two lines it is between.
    #[param(unit = "length")]
    pub points: Vec<f64>,
    /// How far its line is from what it measures, in millimetres of paper.
    pub x: f64,
    pub y: f64,
    /// In place of the number; `<>` in it stands for the number: `<> TYP`.
    pub text: String,
    /// `±0.1`, `+0.2 -0.1`, `10.2/9.9`, or a fit like `H7`: numbers in the
    /// scene's unit.
    pub tolerance: String,
}

impl Default for AddSizeParams {
    fn default() -> Self {
        Self {
            sheet: String::new(),
            view: 0,
            kind: 0,
            points: Vec::new(),
            x: 0.0,
            y: 10.0,
            text: String::new(),
            tolerance: String::new(),
        }
    }
}

/// Writes a size on a view. It is tied to the parts and goes on measuring
/// them when they change.
pub struct AddSize;

impl Operator for AddSize {
    type Params = AddSizeParams;
    fn id() -> &'static str {
        "sheet.add_size"
    }
    fn label() -> &'static str {
        "Add Size to Sheet"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.sheets.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = asked(d, &params.sheet)?;
        let sheet = &d.design.sheets[at];
        let view = view_asked(sheet, params.view)?;
        let kind = SizeKind::ALL[(params.kind as usize).min(SizeKind::ALL.len() - 1)];
        let points = params.points.as_chunks::<3>().0;
        if points.len() < kind.points() || !params.points.len().is_multiple_of(3) {
            return failed(format!(
                "{} takes {} points, three numbers each",
                kind.tag(),
                kind.points()
            ));
        }
        let some = match kind {
            SizeKind::Angle => points.len().min(4),
            _ => kind.points(),
        };
        let points = points[..some]
            .iter()
            .map(|p| finite(*p))
            .collect::<Result<Vec<_>, _>>()?;
        if points[0].distance(points[1]) < 1e-9 {
            return failed("the points are one and the same");
        }
        let points = Stuff::meshes_of(d, sheet).tie(&points);
        let one = one_of(kind, d.design.length_unit.metres());
        let item = Item::Size {
            kind,
            points,
            offset: DVec2::new(params.x, params.y),
            text: params.text.clone(),
            tolerance: tolerance(&params.tolerance, one)?,
        };
        write(doc, at, view, DVec2::ZERO, "size", item)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddNoteParams {
    /// The sheet, by name, number or identity; empty for the last.
    pub sheet: String,
    pub text: String,
    /// With a line to `point`.
    pub arrow: bool,
    /// The view it is written on when it has a line, by its number; 0 for
    /// the first.
    pub view: u32,
    /// What it is about, in the world.
    #[param(unit = "length")]
    pub point: [f64; 3],
    /// Where it is, in millimetres of paper: from the point it is about, or
    /// from the paper's lower left corner when it is about none.
    pub x: f64,
    pub y: f64,
}

impl Default for AddNoteParams {
    fn default() -> Self {
        Self {
            sheet: String::new(),
            text: String::new(),
            arrow: false,
            view: 0,
            point: [0.0; 3],
            x: 25.0,
            y: 15.0,
        }
    }
}

/// Writes words on a sheet, with a line to a point of the parts or on their
/// own.
pub struct AddNote;

impl Operator for AddNote {
    type Params = AddNoteParams;
    fn id() -> &'static str {
        "sheet.add_note"
    }
    fn label() -> &'static str {
        "Add Note to Sheet"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.sheets.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = asked(d, &params.sheet)?;
        if params.text.trim().is_empty() {
            return failed("what the note says is wanted: `text`");
        }
        let sheet = &d.design.sheets[at];
        let (view, to) = if params.arrow {
            let view = view_asked(sheet, params.view)?;
            (view, Some(tied(d, sheet, params.point)?))
        } else {
            (0, None)
        };
        // A line as a script writes one.
        let text = params.text.replace("\\n", "\n");
        let by = DVec2::new(params.x, params.y);
        write(doc, at, view, by, "note", Item::Note { text, to })
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddFinishParams {
    /// The sheet, by name, number or identity; empty for the last.
    pub sheet: String,
    /// The view it is written on, by its number; 0 for the first.
    pub view: u32,
    /// How rough the surface may be: Ra, in micrometres.
    #[param(min = 0.0, soft_max = 25.0)]
    pub ra: f64,
    /// By any means, with material taken off, or with none taken off.
    #[param(variants("any", "machined", "unmachined"))]
    pub how: u32,
    /// The point of the surface it stands at, in the world.
    #[param(unit = "length")]
    pub point: [f64; 3],
    /// How far from that point it is written, in millimetres of paper; on
    /// the surface itself when nought.
    pub x: f64,
    pub y: f64,
}

impl Default for AddFinishParams {
    fn default() -> Self {
        Self {
            sheet: String::new(),
            view: 0,
            ra: 3.2,
            how: 1,
            point: [0.0; 3],
            x: 0.0,
            y: 0.0,
        }
    }
}

/// Writes how smooth a surface is to be: ISO 21920's symbol.
pub struct AddFinish;

impl Operator for AddFinish {
    type Params = AddFinishParams;
    fn id() -> &'static str {
        "sheet.add_finish"
    }
    fn label() -> &'static str {
        "Add Surface Finish to Sheet"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.sheets.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = asked(d, &params.sheet)?;
        let sheet = &d.design.sheets[at];
        let view = view_asked(sheet, params.view)?;
        if !(params.ra.is_finite() && params.ra > 0.0) {
            return failed("Ra is wanted, in micrometres, over nought");
        }
        let item = Item::Finish {
            ra: params.ra,
            how: Finishing::ALL[(params.how as usize).min(2)],
            to: tied(d, sheet, params.point)?,
        };
        let by = DVec2::new(params.x, params.y);
        write(doc, at, view, by, "finish", item)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddToleranceParams {
    /// The sheet, by name, number or identity; empty for the last.
    pub sheet: String,
    /// The view it is written on, by its number; 0 for the first.
    pub view: u32,
    /// What it holds: ISO 1101's characteristics.
    #[param(variants(
        "straightness",
        "flatness",
        "roundness",
        "cylindricity",
        "line_profile",
        "surface_profile",
        "parallelism",
        "perpendicularity",
        "angularity",
        "position",
        "concentricity",
        "symmetry",
        "runout",
        "total_runout"
    ))]
    pub what: u32,
    /// How far out it may be.
    #[param(min = 0.0, soft_max = 0.001, unit = "length")]
    pub tolerance: f64,
    /// Within a round zone, written Ø.
    pub round: bool,
    /// At the most material (M) or the least (L), or whatever there is.
    #[param(variants("none", "most", "least"))]
    pub condition: u32,
    /// What it is held to, parted by commas: `A, B`.
    pub datums: String,
    /// The point of the parts it is about, in the world.
    #[param(unit = "length")]
    pub point: [f64; 3],
    /// How far from that point its frame is, in millimetres of paper.
    pub x: f64,
    pub y: f64,
}

impl Default for AddToleranceParams {
    fn default() -> Self {
        Self {
            sheet: String::new(),
            view: 0,
            what: 1,
            tolerance: 1e-4,
            round: false,
            condition: 0,
            datums: String::new(),
            point: [0.0; 3],
            x: 12.0,
            y: 12.0,
        }
    }
}

/// Writes a geometrical tolerance in its frame, with a line to what it
/// holds.
pub struct AddTolerance;

impl Operator for AddTolerance {
    type Params = AddToleranceParams;
    fn id() -> &'static str {
        "sheet.add_tolerance"
    }
    fn label() -> &'static str {
        "Add Geometric Tolerance to Sheet"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.sheets.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = asked(d, &params.sheet)?;
        let sheet = &d.design.sheets[at];
        let view = view_asked(sheet, params.view)?;
        let what = Characteristic::ALL[(params.what as usize).min(13)];
        if !(params.tolerance.is_finite() && params.tolerance > 0.0) {
            return failed("the tolerance is wanted, over nought");
        }
        let datums = datum_letters(&params.datums);
        if !what.takes_datums() && !datums.is_empty() {
            return failed(format!("{} is held to nothing else: no datums", what.tag()));
        }
        let item = Item::Frame {
            what,
            tolerance: params.tolerance,
            round: params.round,
            condition: match params.condition {
                1 => Condition::Most,
                2 => Condition::Least,
                _ => Condition::None,
            },
            datums,
            to: Some(tied(d, sheet, params.point)?),
        };
        let by = DVec2::new(params.x, params.y);
        write(doc, at, view, by, "tolerance", item)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddDatumParams {
    /// The sheet, by name, number or identity; empty for the last.
    pub sheet: String,
    /// The view it is written on, by its number; 0 for the first.
    pub view: u32,
    /// Its letter; empty for the next that is free.
    pub letter: String,
    /// The point of the surface it names, in the world.
    #[param(unit = "length")]
    pub point: [f64; 3],
    /// How far from that point its box is, in millimetres of paper.
    pub x: f64,
    pub y: f64,
}

impl Default for AddDatumParams {
    fn default() -> Self {
        Self {
            sheet: String::new(),
            view: 0,
            letter: String::new(),
            point: [0.0; 3],
            x: 0.0,
            y: -8.0,
        }
    }
}

/// Gives a surface the letter the tolerances call it by: a datum.
pub struct AddDatum;

impl Operator for AddDatum {
    type Params = AddDatumParams;
    fn id() -> &'static str {
        "sheet.add_datum"
    }
    fn label() -> &'static str {
        "Add Datum to Sheet"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.sheets.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = asked(d, &params.sheet)?;
        let sheet = &d.design.sheets[at];
        let view = view_asked(sheet, params.view)?;
        let taken: Vec<&str> = sheet
            .items
            .iter()
            .filter_map(|i| match &i.item {
                Item::Datum { letter, .. } => Some(letter.as_str()),
                _ => None,
            })
            .collect();
        let letter = match params.letter.trim() {
            "" => ('A'..='Z')
                .filter(|c| !matches!(c, 'I' | 'O'))
                .map(String::from)
                .find(|c| !taken.contains(&c.as_str()))
                .unwrap_or_else(|| "A".into()),
            l => l.to_string(),
        };
        let item = Item::Datum {
            letter,
            to: tied(d, sheet, params.point)?,
        };
        let by = DVec2::new(params.x, params.y);
        write(doc, at, view, by, "datum", item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::operator::OperatorRegistry;

    fn try_run(doc: &mut Document, lines: &str) -> Result<(), String> {
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        let mut history = History::new();
        for line in lines.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let call = crate::script::parse_call(&registry, line).map_err(|e| format!("{e:?}"))?;
            history
                .dispatch(
                    &registry,
                    doc,
                    &Context::default(),
                    call.op_id,
                    &call.params,
                )
                .map_err(|e| format!("{line}: {e:?}"))?;
        }
        Ok(())
    }

    fn run(doc: &mut Document, lines: &str) {
        try_run(doc, lines).unwrap_or_else(|e| panic!("{e}"));
    }

    fn refused(doc: &mut Document, line: &str) -> String {
        let before = doc.design.clone();
        let e = try_run(doc, line).expect_err("refused");
        assert_eq!(doc.design, before, "and nothing changed: {line}");
        e
    }

    const PLATE: &str = "kreate.ops.object.add_primitive(shape=\"cube\", size=0.1)\n";

    #[test]
    fn a_sheet_is_made_changed_and_taken_away() {
        let mut doc = Document::new();
        run(
            &mut doc,
            &format!(
                "{PLATE}kreate.ops.sheet.new(name=\"Plate\", paper=\"A2\", projection=\"first\", \
                 scale=\"1:2\", views=\"front, top, section right 20mm, iso\", title=\"Plate\", \
                 number=\"P-1\", list=\"no\")\n\
                 kreate.ops.sheet.set(property=\"revision\", value=\"B\")\n\
                 kreate.ops.sheet.set(sheet=\"P-1\", id=1, property=\"hidden\", value=\"false\")\n\
                 kreate.ops.sheet.set(id=3, property=\"cut\", value=\"middle\")\n\
                 kreate.ops.sheet.move(id=1, x=5, y=-2)\n\
                 kreate.ops.sheet.move(id=1, x=1)\n"
            ),
        );
        let s = &doc.design.sheets[0];
        assert_eq!(
            (s.name.as_str(), s.paper, s.list),
            ("Plate", Paper::A2, false)
        );
        assert_eq!((s.projection, s.scale), (Projection::First, Some(0.5)));
        assert_eq!(
            (s.block.number.as_str(), s.block.revision.as_str()),
            ("P-1", "B")
        );
        assert_eq!(s.views.len(), 4);
        assert!(!s.views[0].hidden);
        assert_eq!(
            s.views[2].look,
            Look::Cut {
                side: Side::Right,
                at: None,
                letter: "A".into()
            }
        );
        // The second move is from where the first put it.
        let at = s.views[0].at.expect("put there");
        run(&mut doc, "kreate.ops.sheet.move(id=1, x=-6, y=2)");
        let was = doc.design.sheets[0].views[0].at.expect("still");
        assert!((at - was).abs_diff_eq(DVec2::new(6.0, -2.0), 1e-9));
        run(
            &mut doc,
            "kreate.ops.sheet.set(id=1, property=\"at\", value=\"auto\")",
        );
        assert_eq!(doc.design.sheets[0].views[0].at, None);

        run(&mut doc, "kreate.ops.sheet.copy()");
        assert_eq!(doc.design.sheets[1].name, "Plate 1");
        assert_ne!(doc.design.sheets[1].id, doc.design.sheets[0].id);
        run(&mut doc, "kreate.ops.sheet.remove(sheet=\"Plate 1\", id=2)");
        assert_eq!(doc.design.sheets[1].views.len(), 3);
        run(&mut doc, "kreate.ops.sheet.remove(sheet=\"Plate\")");
        assert_eq!(doc.design.sheets.len(), 1);

        let known = refused(
            &mut doc,
            "kreate.ops.sheet.set(property=\"size\", value=\"A4\")",
        );
        assert!(known.contains("paper"), "{known}");
        refused(
            &mut doc,
            "kreate.ops.sheet.set(property=\"scale\", value=\"big\")",
        );
        refused(
            &mut doc,
            "kreate.ops.sheet.set(id=99, property=\"at\", value=\"1, 2\")",
        );
        refused(&mut doc, "kreate.ops.sheet.new(views=\"under\")");
        refused(
            &mut doc,
            "kreate.ops.sheet.set(sheet=\"Plate\", property=\"scale\", value=\"1:1\")",
        );
    }

    #[test]
    fn what_is_written_is_tied_to_the_part() {
        let mut doc = Document::new();
        run(
            &mut doc,
            &format!(
                "{PLATE}kreate.ops.sheet.new()\n\
                 kreate.ops.sheet.add_size(kind=\"horizontal\", \
                 points=[-0.05, -0.05, 0.05, 0.05, -0.05, 0.05], y=12, tolerance=\"±0.1\")\n\
                 kreate.ops.sheet.add_note(text=\"Break edges\", arrow=true, \
                 point=(0.05, -0.05, 0.05))\n\
                 kreate.ops.sheet.add_note(text=\"All over\", x=30, y=40)\n\
                 kreate.ops.sheet.add_finish(ra=1.6, point=(0.05, 0, 0.05))\n\
                 kreate.ops.sheet.add_datum(point=(0, -0.05, -0.05))\n\
                 kreate.ops.sheet.add_datum(point=(0, -0.05, 0.05))\n\
                 kreate.ops.sheet.add_tolerance(what=\"parallelism\", tolerance=0.05mm, \
                 datums=\"A\", point=(0, -0.05, 0.05))\n"
            ),
        );
        let s = &doc.design.sheets[0];
        assert_eq!(s.items.len(), 7);
        let part = doc.objects().next().expect("the plate").1.uid;
        let Item::Size {
            points, tolerance, ..
        } = &s.items[0].item
        else {
            panic!("a size");
        };
        // Tolerances are written in the scene's unit, metres here.
        assert_eq!(*tolerance, Some(Tolerance::Symmetric(0.1)));
        assert!(points.iter().all(|p| p.of == Some(part)));
        assert!(points[0].share.abs_diff_eq(DVec3::Z, 1e-6));
        let letters: Vec<&str> = s
            .items
            .iter()
            .filter_map(|i| match &i.item {
                Item::Datum { letter, .. } => Some(letter.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(letters, ["A", "B"]);
        assert_eq!(s.items[2].view, 0, "on the paper");
        let id = s.items[0].id;
        run(
            &mut doc,
            &format!("kreate.ops.sheet.set(id={id}, property=\"tolerance\", value=\"H7\")"),
        );
        let Item::Size { tolerance, .. } = &doc.design.sheets[0].items[0].item else {
            panic!("a size");
        };
        assert_eq!(*tolerance, Some(Tolerance::Fit("H7".into())));
        refused(
            &mut doc,
            "kreate.ops.sheet.add_size(kind=\"angle\", points=[0,0,0, 1,0,0])",
        );
        refused(
            &mut doc,
            "kreate.ops.sheet.add_tolerance(what=\"flatness\", datums=\"A\")",
        );
    }

    #[test]
    fn each_part_has_its_sheet() {
        let mut doc = Document::new();
        run(
            &mut doc,
            "kreate.ops.object.add_primitive(shape=\"cube\", size=0.05)\n\
             kreate.ops.sheet.new(name=\"All\", number=\"K-1\", paper=\"A4\")\n",
        );
        refused(&mut doc, "kreate.ops.sheet.each_part()");
        run(
            &mut doc,
            "kreate.ops.object.add_primitive(shape=\"cube\", size=0.02, \
             location=(0.1, 0, 0))\n\
             kreate.ops.sheet.each_part()\n",
        );
        let sheets = &doc.design.sheets;
        assert_eq!(sheets.len(), 3);
        for (s, number) in sheets[1..].iter().zip(["K-1-1", "K-1-2"]) {
            assert_eq!(s.block.number, number);
            assert_eq!((s.paper, s.list, s.objects.len()), (Paper::A4, false, 1));
        }
        assert_ne!(sheets[1].objects, sheets[2].objects);
    }

    #[test]
    fn a_tolerance_reads_as_a_drawing_writes_it() {
        let t = |s: &str| tolerance(s, 1e-3).expect("reads");
        assert_eq!(t(""), None);
        assert_eq!(t("±0.1"), Some(Tolerance::Symmetric(0.1 * 1e-3)));
        assert_eq!(t("+/-0.1"), t("±0.1"));
        let both = Some(Tolerance::Deviation {
            upper: 0.2 * 1e-3,
            lower: -0.1 * 1e-3,
        });
        assert_eq!(t("+0.2 -0.1"), both);
        assert_eq!(t("+0.2/-0.1"), both);
        assert_eq!(
            t("0/-0.02"),
            Some(Tolerance::Deviation {
                upper: 0.0,
                lower: -0.02 * 1e-3,
            })
        );
        assert_eq!(
            t("10.2/9.9"),
            Some(Tolerance::Limits {
                upper: 10.2 * 1e-3,
                lower: 9.9 * 1e-3,
            })
        );
        assert_eq!(t("H7/g6"), Some(Tolerance::Fit("H7/g6".into())));
        for said in ["±0.1", "+0.2 -0.1", "+0 -0.02", "+0.05 0", "10.2/9.9", "H7"] {
            let read = t(said).expect("one");
            assert_eq!(tolerance_text(&read, 1e-3), said);
        }
        assert!(tolerance("0.1", 1.0).is_err(), "which way is not said");
        assert!(tolerance("±x", 1.0).is_err());
    }

    /// A tapped hole says so on the sheet, whichever way it was made, and its
    /// copies with it.
    #[test]
    fn tapped_holes_are_known() {
        let mut doc = Document::new();
        run(
            &mut doc,
            "kreate.ops.object.add_primitive(shape=\"cube\", size=0.05)\n\
             kreate.ops.object.hole(kind=\"tapped\", size=\"M6\", at_cursor=false, \
             location=(0, 0, 0.025), through=false, depth=0.02)\n\
             kreate.ops.object.hole(kind=\"tapped\", size=\"M4\", at_cursor=false, \
             location=(0.015, 0.015, 0.025))\n",
        );
        let stuff = Stuff::of(
            &doc,
            &Sheet::default(),
            &mut Default::default(),
            &Default::default(),
        );
        stuff.with_job(&Default::default(), |job| {
            assert_eq!(job.threads.len(), 2, "{:?}", job.threads);
            assert_eq!(job.threads[0].name, "M6");
            let deep = job.threads[0].depth.expect("blind");
            assert!((deep - 0.02).abs() < 1e-5, "{deep}");
            assert_eq!(
                (job.threads[1].name.as_str(), job.threads[1].depth),
                ("M4", None)
            );
        });
    }
}
