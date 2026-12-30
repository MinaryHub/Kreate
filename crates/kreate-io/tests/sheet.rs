//! Drawing sheets as they come out on paper: `kreate_io::sheet`.

use kreate_geom2d::{Curve2D, DVec2};
use kreate_io::sheet::*;
use kreate_math::{DAffine3, DVec3};
use kreate_mesh::mech::{hole_cutter, HoleKind, METRIC};
use kreate_mesh::modifiers::{boolean, BooleanOp};
use kreate_mesh::{primitives, MeshData};
use kreate_scene::drawing::{EntityKind, Tolerance};
use kreate_scene::sheet::{Characteristic, Condition, Finishing};
use kreate_scene::Uid;

const MM: f64 = 1e-3;

fn block(x: f64, y: f64, z: f64) -> MeshData {
    let mut m = primitives::cube(1.0);
    for p in m.positions_mut() {
        *p *= kreate_math::Vec3::new(x as f32, y as f32, z as f32) * 1e-3;
    }
    m
}

/// A metric hole drilled in a part's top, going down.
fn drilled(m: &MeshData, kind: HoleKind, size: &str, at: [f64; 3], deep: Option<f64>) -> MeshData {
    let size = METRIC.iter().find(|s| s.name == size).expect("a size");
    let mut cutter = hole_cutter(kind, size, None, deep.unwrap_or(1.0), deep.is_none());
    for p in cutter.positions_mut() {
        *p += (DVec3::from(at) * MM).as_vec3();
    }
    boolean(m, &cutter, BooleanOp::Difference)
}

fn at(x: f64, y: f64, z: f64) -> DAffine3 {
    DAffine3::from_translation(DVec3::new(x, y, z) * MM)
}

fn texts(page: &Page) -> Vec<String> {
    let text = |e: &kreate_scene::drawing::Entity| match &e.kind {
        EntityKind::Text(t) => Some(t.content.clone()),
        _ => None,
    };
    page.drawing.entities.iter().filter_map(text).collect()
}

fn sheet_of(parts: &[Part]) -> Page {
    compose(&Sheet::default(), &Job::new(parts))
}

fn view(page: &Page, side: Side) -> &Placed {
    page.views
        .iter()
        .find(|v| v.look == Look::From(side))
        .unwrap_or_else(|| panic!("no {side:?} view"))
}

/// Everything drawn is within the frame.
fn inside(page: &Page) {
    let (lo, hi) = page.drawing.extents().expect("something drawn");
    let (w, h) = (page.width_mm, page.height_mm);
    assert!(lo.x >= 20.0 * MM - 1e-9 && lo.y >= 10.0 * MM - 1e-9, "{lo}");
    assert!(
        hi.x <= (w - 10.0) * MM + 1e-9 && hi.y <= (h - 10.0) * MM + 1e-9,
        "{hi} in {w} x {h}"
    );
}

/// A 120 x 60 x 40 mm block on A3: at a standard scale, its sizes the
/// model's, the title block filled.
#[test]
fn a_block_is_drawn_inside_the_frame_with_its_own_sizes() {
    let mesh = block(120.0, 60.0, 40.0);
    let mut sheet = Sheet::default();
    sheet.block.title = "브래킷".into();
    sheet.block.number = "KR-001".into();
    sheet.block.revision = "C".into();
    let parts = [Part {
        row: Some(0),
        ..Part::from((&mesh, DAffine3::IDENTITY))
    }];
    let mut job = Job::new(&parts);
    job.rows = vec![PartRow {
        name: "Block".into(),
        count: 1,
        material: "AL6061".into(),
    }];
    let page = compose(&sheet, &job);
    assert_eq!((page.width_mm, page.height_mm), (420.0, 297.0));
    assert!(SCALES.contains(&page.scale));
    inside(&page);
    let t = texts(&page);
    for size in ["120", "60", "40"] {
        // Each once: a size said twice is one that can be changed once.
        let n = t.iter().filter(|s| *s == size).count();
        assert_eq!(n, 1, "{size}: {t:?}");
    }
    for word in ["브래킷", "KR-001", "C", "AL6061", "Block"] {
        assert!(t.iter().any(|s| s == word), "{word}: {t:?}");
    }
    assert!(t.iter().any(|s| s.starts_with(&scale_label(page.scale))));
    // As lines that a program can keep as sizes too.
    assert_eq!(page.sizes.len(), 3);
}

/// In third angle the top view is above the front and the right view to its
/// right; in first angle, below and to its left: each in line with the
/// front, and none over another.
#[test]
fn the_views_go_where_the_projection_puts_them() {
    let mesh = block(100.0, 50.0, 30.0);
    let parts = [Part::from((&mesh, DAffine3::IDENTITY))];
    for projection in [Projection::Third, Projection::First] {
        let sheet = Sheet {
            projection,
            ..Default::default()
        };
        let page = compose(&sheet, &Job::new(&parts));
        inside(&page);
        let [front, top, right, iso] =
            [Side::Front, Side::Top, Side::Right, Side::Iso].map(|s| view(&page, s));
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        assert!(near(top.lo.x, front.lo.x) && near(top.hi.x, front.hi.x));
        assert!(near(right.lo.y, front.lo.y) && near(right.hi.y, front.hi.y));
        match projection {
            Projection::Third => {
                assert!(top.lo.y > front.hi.y, "the top view above the front");
                assert!(right.lo.x > front.hi.x, "the right view to its right");
            }
            Projection::First => {
                assert!(top.hi.y < front.lo.y, "the top view below the front");
                assert!(right.hi.x < front.lo.x, "the right view to its left");
            }
        }
        for other in [front, top, right] {
            let apart = iso.hi.x < other.lo.x
                || iso.lo.x > other.hi.x
                || iso.hi.y < other.lo.y
                || iso.lo.y > other.hi.y;
            assert!(apart, "the isometric view is over another");
        }
        // A point of the parts is where the view says it is.
        let corner = DVec3::new(50.0, -25.0, 15.0) * MM;
        assert!(front.see(corner).distance(front.hi) < 1e-4);
        assert!(front.to_page(front.hi).distance(DVec2::new(0.05, 0.015)) < 1e-7);
    }
}

/// Holes are told by what they are: how many, how wide, how deep, with
/// their counterbores and countersinks; once, where they are seen end on;
/// and where they are from the part's edges.
#[test]
fn holes_say_what_they_are_and_where() {
    let mut m = block(100.0, 60.0, 20.0);
    for x in [-40.0, 0.0, 40.0] {
        m = drilled(&m, HoleKind::Counterbore, "M5", [x, 20.0, 10.0], None);
    }
    m = drilled(&m, HoleKind::Countersink, "M6", [-20.0, -10.0, 10.0], None);
    m = drilled(
        &m,
        HoleKind::Simple,
        "M8",
        [20.0, -10.0, 10.0],
        Some(12.0 * MM),
    );
    let page = sheet_of(&[Part::from((&m, DAffine3::IDENTITY))]);
    inside(&page);
    let t = texts(&page).join("\n");
    let size = |n: &str| METRIC.iter().find(|s| s.name == n).expect("a size");
    let trim = |v: f64| {
        format!("{v:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    };
    let m5 = size("M5");
    for words in [
        format!("3x Ø{} THRU", trim(m5.clearance)),
        format!("Ø{}", trim(m5.cbore_d)),
        format!("Ø{} THRU", trim(size("M6").clearance)),
        "90°".into(),
        format!("Ø{}", trim(size("M8").clearance)),
        "12".into(),
        // Along the top: 10 from the edge, and four steps of 20.
        "4x 20 (=80)".into(),
    ] {
        assert!(t.contains(&words), "{words:?} is not written:\n{t}");
    }
    assert_eq!(t.matches("THRU").count(), 2, "each kind of hole once:\n{t}");
}

/// A thread is nothing a wall tells: it is what the drawing is told.
#[test]
fn a_tapped_hole_is_called_by_its_thread() {
    let m = drilled(
        &block(50.0, 50.0, 20.0),
        HoleKind::Tapped,
        "M6",
        [0.0, 0.0, 10.0],
        None,
    );
    let parts = [Part::from((&m, DAffine3::IDENTITY))];
    let mut job = Job::new(&parts);
    job.threads = vec![Thread {
        at: DVec3::Z * 10.0 * MM,
        out: DVec3::Z,
        name: "M6".into(),
        drill: 5.0 * MM,
        depth: None,
        repeated: false,
    }];
    let t = texts(&compose(&Sheet::default(), &job)).join("\n");
    assert!(t.contains("M6 (Ø5) THRU"), "{t}");
    assert!(!t.lines().any(|l| l.starts_with('Ø')), "a plain hole:\n{t}");
}

/// Two posts on a plate: their centres marked, one diameter for the two,
/// where they stand from the corner.
#[test]
fn round_things_are_sized_and_placed_where_they_are_seen_end_on() {
    let plate = block(120.0, 60.0, 10.0);
    let post = primitives::cylinder(0.005, 0.02, 32);
    let page = sheet_of(&[
        Part::from((&plate, DAffine3::IDENTITY)),
        Part::from((&post, at(-30.0, 0.0, 15.0))),
        Part::from((&post, at(30.0, 10.0, 15.0))),
    ]);
    inside(&page);
    let t = texts(&page);
    let round: Vec<&String> = t.iter().filter(|s| s.contains('Ø')).collect();
    assert_eq!(round, ["2x Ø10"], "{t:?}");
    // Both ways from the plate's corner.
    for place in ["30", "90", "40"] {
        assert!(t.iter().any(|s| s == place), "{place}: {t:?}");
    }
}

/// A section: captioned, hatched with its holes left clear, marked with its
/// letter at both ends on a view that sees it from the side; and what is
/// behind the cut does not show through it.
#[test]
fn a_section_is_cut_hatched_and_marked() {
    let mut m = drilled(
        &block(60.0, 60.0, 30.0),
        HoleKind::Simple,
        "M10",
        [0.0, 0.0, 15.0],
        None,
    );
    m = drilled(&m, HoleKind::Simple, "M10", [20.0, 20.0, 15.0], None);
    let parts = [Part::from((&m, DAffine3::IDENTITY))];
    let mut sheet = Sheet::with(&[Look::From(Side::Top)]);
    let letter = sheet.next_letter();
    let id = sheet.add_view(Look::Cut {
        side: Side::Front,
        at: None,
        letter,
    });
    let page = compose(&sheet, &Job::new(&parts));
    inside(&page);
    let t = texts(&page);
    assert!(t.iter().any(|w| w.starts_with("SECTION A-A")), "{t:?}");
    assert_eq!(t.iter().filter(|w| *w == "A").count(), 2);
    let placed = page.views.iter().find(|v| v.id == id).expect("cut");
    let layer = |name: &str| {
        page.drawing
            .layers
            .iter()
            .find(|l| l.name == name)
            .unwrap()
            .id
    };
    let lines = |name: &str| -> Vec<(DVec2, DVec2)> {
        let layer = layer(name);
        page.drawing
            .entities
            .iter()
            .filter(|e| e.layer == layer)
            .filter_map(|e| match &e.kind {
                EntityKind::Curve(Curve2D::Line { a, b }) => Some((*a / MM, *b / MM)),
                _ => None,
            })
            .filter(|(a, b)| placed.has((*a + *b) * 0.5))
            .collect()
    };
    let hatched = lines("HATCH");
    assert!(hatched.len() > 10, "{}", hatched.len());
    let hole = placed.see(DVec3::ZERO);
    let wide = 5.5 * placed.scale;
    assert!(hatched.iter().all(|(a, b)| {
        // Neither end past the hole's wall, nor across it.
        let past = |p: &DVec2| (p.x - hole.x).abs() >= wide - 0.1;
        past(a) && past(b) && (a.x < hole.x) == (b.x < hole.x)
    }));
    // The hole behind is within the cut, and not seen.
    let behind = placed.see(DVec3::new(20.0, 20.0, 0.0) * MM).x;
    let seen = lines("VISIBLE");
    assert!(
        seen.iter().all(|(a, b)| {
            let x = (a.x + b.x) * 0.5;
            (x - behind).abs() > 6.0 * placed.scale || (a.y - b.y).abs() < 0.01
        }),
        "a line of the hole behind the cut"
    );
}

/// No view lies over another or over the title block, and all are on the
/// paper.
fn apart(page: &Page) {
    let (w, h) = (page.width_mm, page.height_mm);
    let mut all: Vec<_> = page
        .views
        .iter()
        .map(|v| (format!("{:?}", v.look), v.lo, v.hi))
        .collect();
    let title = DVec2::new(w - 190.0, 10.0);
    all.push(("the title".into(), title, title + DVec2::new(180.0, 36.0)));
    for (i, (name, lo, hi)) in all.iter().enumerate() {
        assert!(lo.x > 19.9 && lo.y > 9.9, "{name} from {lo}");
        assert!(hi.x < w - 9.9 && hi.y < h - 9.9, "{name} to {hi}");
        for (other, a, b) in &all[i + 1..] {
            let over = hi.min(*b) - lo.max(*a);
            assert!(over.min_element() <= 0.0, "{name} over {other}");
        }
    }
}

/// A section has the scale of the other views and does not make them small:
/// it goes where there is room, in line with the view from its side, or takes
/// that one's place when it is not there.
#[test]
fn a_section_goes_where_there_is_room_for_it() {
    let bar = block(240.0, 60.0, 40.0);
    let parts = [Part::from((&bar, DAffine3::IDENTITY))];
    let cut = |side| Look::Cut {
        side,
        at: None,
        letter: "A".into(),
    };
    let middle = |v: &Placed| (v.lo + v.hi) * 0.5;

    // Upright on A4 a column of its own beside the others would have halved
    // them all.
    let mut sheet = Sheet::with(&[Look::From(Side::Front), Look::From(Side::Top)]);
    (sheet.paper, sheet.landscape) = (Paper::A4, false);
    let without = compose(&sheet, &Job::new(&parts));
    sheet.add_view(cut(Side::Front));
    let page = compose(&sheet, &Job::new(&parts));
    apart(&page);
    inside(&page);
    assert_eq!(page.scale, without.scale);
    assert!(page.views.iter().all(|v| v.scale == page.scale));
    let (front, section) = (middle(&page.views[0]), middle(&page.views[2]));
    assert!((front.x - section.x).abs() < 1e-6, "{front} and {section}");

    // In the place of the front view, under the top one.
    let sheet = Sheet::with(&[
        Look::From(Side::Top),
        cut(Side::Front),
        Look::From(Side::Iso),
    ]);
    let page = compose(&sheet, &Job::new(&parts));
    apart(&page);
    let (top, section) = (&page.views[0], &page.views[1]);
    assert_eq!(section.scale, top.scale);
    assert!((middle(top).x - middle(section).x).abs() < 1e-6);
    assert!(section.hi.y < top.lo.y);
}

/// The tables on a sheet of a building go into the paper that its views
/// leave, which are drawn as large as without them.
#[test]
fn tables_leave_a_building_as_large_as_it_was() {
    let house = block(10_000.0, 8_000.0, 5_000.0);
    let parts = [Part::from((&house, at(0.0, 0.0, 2_500.0)))];
    let building = Building::default();
    let table = |kind, rows: usize| Table {
        kind,
        heads: ["MARK", "TYPE", "WIDTH (m)", "HEIGHT (m)", "OPENING", "QTY"]
            .map(|w| Head {
                words: w.into(),
                number: false,
            })
            .to_vec(),
        rows: vec![
            TableRow {
                cells: ["W1", "Casement, 2 sashes", "1.2", "1.4", "1.2 x 1.4", "4"]
                    .map(String::from)
                    .to_vec(),
                ..Default::default()
            };
            rows
        ],
    };
    let tables = [table(TableKind::Doors, 3), table(TableKind::Windows, 6)];
    let mut job = Job::new(&parts);
    (job.building, job.tables) = (Some(&building), &tables);
    let plan = Look::Cut {
        side: Side::Top,
        at: Some(1.2),
        letter: String::new(),
    };
    let views = [plan, Look::From(Side::Front), Look::From(Side::Right)];
    let mut sheet = Sheet::with(&views);
    sheet.paper = Paper::A2;
    let without = compose(&sheet, &job);
    for kind in [TableKind::Doors, TableKind::Windows] {
        sheet.add_view(Look::Table(kind));
    }
    let page = compose(&sheet, &job);
    apart(&page);
    inside(&page);
    assert_eq!(page.scale, without.scale);
    // Nor on paper where there is less room are they off it.
    sheet.paper = Paper::A3;
    let page = compose(&sheet, &job);
    apart(&page);
    inside(&page);
    assert!(page.scale >= 1.0 / 200.0, "{}", scale_label(page.scale));
    // At a scale that was asked for they are found room at that one.
    sheet.scale = Some(1.0 / 200.0);
    let page = compose(&sheet, &job);
    apart(&page);
    assert_eq!(page.scale, 1.0 / 200.0);
}

/// A detail is a round piece of its view, larger, with its letter on both.
#[test]
fn a_detail_is_drawn_larger() {
    let m = drilled(
        &block(80.0, 40.0, 20.0),
        HoleKind::Simple,
        "M4",
        [30.0, 10.0, 10.0],
        None,
    );
    let parts = [Part::from((&m, DAffine3::IDENTITY))];
    let mut sheet = Sheet::default();
    let top = sheet.views[1].id;
    let id = sheet.add_view(Look::Detail {
        of: top,
        centre: DVec2::new(0.875, 0.75),
        radius: 0.2,
        letter: "A".into(),
    });
    let page = compose(&sheet, &Job::new(&parts));
    inside(&page);
    let t = texts(&page);
    assert!(t.iter().any(|w| w.starts_with("DETAIL A (")), "{t:?}");
    assert!(t.iter().any(|w| w == "A"));
    let detail = page.views.iter().find(|v| v.id == id).expect("a detail");
    let of = page.views.iter().find(|v| v.id == top).expect("the top");
    assert!(detail.scale >= of.scale * 2.0 - 1e-9);
    // Its middle is the hole's.
    let hole = DVec3::new(30.0, 10.0, 0.0) * MM;
    assert!(detail.see(hole).distance((detail.lo + detail.hi) * 0.5) < 1e-3);
}

/// The parts are numbered as the list has them, a number once however many
/// there are of it, and a long list is all there.
#[test]
fn parts_are_numbered_and_a_long_list_is_whole() {
    let m = block(10.0, 10.0, 10.0);
    let n = 40;
    let parts: Vec<Part> = (0..n + 5)
        .map(|i| Part {
            row: Some(i % n),
            ..Part::from((&m, at(i as f64 * 12.0, 0.0, 0.0)))
        })
        .collect();
    let mut job = Job::new(&parts);
    job.rows = (0..n)
        .map(|i| PartRow {
            name: format!("Part {i}"),
            count: 1 + u32::from(i < 5),
            material: String::new(),
        })
        .collect();
    let page = compose(&Sheet::default(), &job);
    inside(&page);
    let t = texts(&page);
    for i in 0..n {
        let name = format!("Part {i}");
        assert_eq!(t.iter().filter(|w| **w == name).count(), 1, "{name}");
        // In the list and in its circle.
        let number = (i + 1).to_string();
        assert!(t.iter().filter(|w| **w == number).count() >= 2, "{number}");
    }
    // Not asked for, neither is there.
    let without = Sheet {
        list: false,
        ..Default::default()
    };
    let t = texts(&compose(&without, &job));
    assert!(!t.iter().any(|w| w.starts_with("Part ")), "{t:?}");
}

/// What somebody wrote stays with its part: moved, or made longer, the size
/// between its corners is what it is now.
#[test]
fn what_is_written_follows_the_part() {
    fn part(m: &MeshData, place: DAffine3) -> Part<'_> {
        Part {
            of: Some(Uid::from_raw(7)),
            ..Part::from((m, place))
        }
    }
    let m = block(80.0, 40.0, 20.0);
    let on_first = |x: f64| {
        let parts = [part(&m, DAffine3::IDENTITY)];
        let corner = DVec3::new(x, -20.0, 10.0) * MM;
        tie(corner, &Job::new(&parts), &mut Seen::default())
    };
    let mut sheet = Sheet::default();
    let front = sheet.views[0].id;
    sheet.view_mut(front).expect("the front").sizes = false;
    let size = |tolerance| Item::Size {
        kind: SizeKind::Horizontal,
        points: vec![on_first(-40.0), on_first(40.0)],
        offset: DVec2::new(0.0, 12.0),
        text: String::new(),
        tolerance,
    };
    let id = sheet.add_item(
        front,
        DVec2::ZERO,
        size(Some(Tolerance::Symmetric(0.1 * MM))),
    );
    sheet.add_item(front, DVec2::ZERO, size(Some(Tolerance::Fit("h6".into()))));
    let say = |m: &MeshData, place| {
        let parts = [part(m, place)];
        let page = compose(&sheet, &Job::new(&parts));
        assert!(page.items.iter().any(|(i, ..)| *i == id));
        texts(&page)
    };
    let has = |t: &[String], w: &str| assert!(t.iter().any(|s| s == w), "{w}: {t:?}");
    let t = say(&m, DAffine3::IDENTITY);
    has(&t, "80 ±0.1");
    has(&t, "80 h6");
    has(&say(&m, at(500.0, 20.0, 3.0)), "80 ±0.1");
    has(
        &say(&block(95.0, 40.0, 20.0), DAffine3::IDENTITY),
        "95 ±0.1",
    );
}

/// Notes, finishes, datums and tolerances are all drawn, where they were
/// put, and say where they are for the pointer to find them.
#[test]
fn everything_that_can_be_written_is_drawn() {
    let m = block(80.0, 40.0, 20.0);
    let parts = [Part::from((&m, DAffine3::IDENTITY))];
    let mut sheet = Sheet::default();
    let front = sheet.views[0].id;
    let to = Anchor::free(DVec3::new(40.0, -20.0, 10.0) * MM);
    let by = DVec2::new(15.0, 15.0);
    let items = [
        Item::Note {
            text: "BREAK EDGES\nALL OVER".into(),
            to: Some(to.clone()),
        },
        Item::Finish {
            ra: 1.6,
            how: Finishing::Machined,
            to: to.clone(),
        },
        Item::Frame {
            what: Characteristic::Position,
            tolerance: 0.05 * MM,
            round: true,
            condition: Condition::Most,
            datums: vec!["A".into(), "B".into()],
            to: Some(to.clone()),
        },
        Item::Datum {
            letter: "D".into(),
            to: to.clone(),
        },
    ];
    let mut ids: Vec<u32> = items
        .into_iter()
        .map(|i| sheet.add_item(front, by, i))
        .collect();
    ids.push(sheet.add_item(
        0,
        DVec2::new(30.0, 60.0),
        Item::Note {
            text: "ON THE PAPER".into(),
            to: None,
        },
    ));
    let page = compose(&sheet, &Job::new(&parts));
    let t = texts(&page);
    for w in [
        "BREAK EDGES",
        "ALL OVER",
        "Ra 1.6",
        "Ø0.05",
        "B",
        "D",
        "ON THE PAPER",
    ] {
        assert!(t.iter().any(|s| s == w), "{w}: {t:?}");
    }
    for id in &ids {
        let (_, lo, hi) = page.items.iter().find(|i| i.0 == *id).expect("drawn");
        assert!((*hi - *lo).min_element() > 1.0, "{id}: {lo} {hi}");
    }
    let (_, lo, _) = page.items.iter().find(|i| i.0 == ids[4]).expect("drawn");
    assert!(lo.distance(DVec2::new(30.0, 60.0)) < 3.0, "{lo}");
    // On a view that is gone it is not written, and nothing is harmed.
    sheet.views.retain(|v| v.id != front);
    let t = texts(&compose(&sheet, &Job::new(&parts)));
    assert!(!t.iter().any(|s| s == "D") && t.iter().any(|s| s == "ON THE PAPER"));
}

/// A hole that is moved or made larger has the sizes that were taken from it
/// say so; and a size whose part is gone is drawn red and told of.
#[test]
fn a_size_follows_the_hole_it_is_of() {
    let plate = |x: f64, size: &str| {
        let m = block(80.0, 40.0, 20.0);
        drilled(&m, HoleKind::Simple, size, [x, 5.0, 10.0], None)
    };
    fn part(m: &MeshData) -> Part<'_> {
        Part {
            of: Some(Uid::from_raw(3)),
            ..Part::from((m, DAffine3::IDENTITY))
        }
    }
    let first = plate(10.0, "M8");
    let mut sheet = Sheet::with(&[Look::From(Side::Top)]);
    let top = sheet.views[0].id;
    sheet.view_mut(top).expect("the top").sizes = false;
    let ids = {
        let parts = [part(&first)];
        let (job, mut seen) = (Job::new(&parts), Seen::default());
        let page = compose_again(&sheet, &job, &mut seen);
        let v = view(&page, Side::Top);
        let mut at =
            |x: f64, y: f64| catch(v.see(DVec3::new(x, y, 10.0) * MM), v, 2.0, &job, &mut seen);
        // An M8's hole is 9 mm wide.
        let Some(Caught::Circle {
            middle,
            rim,
            whole: true,
        }) = at(14.5, 5.0)
        else {
            panic!("the hole's rim: {:?}", at(14.5, 5.0));
        };
        let Some(Caught::Point(centre)) = at(10.0, 5.0) else {
            panic!("its middle");
        };
        assert_eq!((centre.hold, rim.hold), (Hold::Centre, Hold::Rim));
        let Some(Caught::Point(corner)) = at(-40.0, -20.0) else {
            panic!("a corner");
        };
        let size = |kind, points| Item::Size {
            kind,
            points,
            offset: DVec2::new(8.0, 12.0),
            text: String::new(),
            tolerance: None,
        };
        [
            sheet.add_item(
                top,
                DVec2::ZERO,
                size(SizeKind::Diameter, vec![middle, rim]),
            ),
            sheet.add_item(
                top,
                DVec2::ZERO,
                size(SizeKind::Horizontal, vec![corner, centre]),
            ),
        ]
    };
    let say = |m: &MeshData| {
        let parts = [part(m)];
        let page = compose(&sheet, &Job::new(&parts));
        (texts(&page), page.lost)
    };
    for (x, screw, wide, across) in [
        (10.0, "M8", "Ø9", "50"),
        (17.0, "M8", "Ø9", "57"),
        (17.0, "M10", "Ø11", "57"),
        (4.0, "M5", "Ø5.5", "44"),
    ] {
        let (t, lost) = say(&plate(x, screw));
        for w in [wide, across] {
            assert!(t.iter().any(|s| s == w), "{w}: {t:?}");
        }
        assert!(lost.is_empty(), "{lost:?}");
    }
    let (_, lost) = say(&block(80.0, 40.0, 20.0));
    assert_eq!(lost, ids, "there is no hole any more");
    let other = [Part::from((&first, DAffine3::IDENTITY))];
    let page = compose(&sheet, &Job::new(&other));
    assert_eq!(page.lost, ids, "nor is the part drawn");
    let red = page.drawing.entities.iter();
    let red = red.filter(|e| e.color == kreate_scene::drawing::ColorRef::Index(1));
    assert!(red.count() > 5);
}

/// The angle between two edges is that of the side it is written on.
#[test]
fn an_angle_is_between_two_edges() {
    // A wedge, 40 mm along and 30 mm up.
    let p = |x: f32, y: f32, z: f32| kreate_math::Vec3::new(x, y, z) * 1e-3;
    let m = MeshData::from_faces(
        vec![
            p(0.0, 0.0, 0.0),
            p(40.0, 0.0, 0.0),
            p(40.0, 0.0, 30.0),
            p(0.0, 20.0, 0.0),
            p(40.0, 20.0, 0.0),
            p(40.0, 20.0, 30.0),
        ],
        &[
            vec![0, 1, 2],
            vec![3, 5, 4],
            vec![0, 3, 4, 1],
            vec![1, 4, 5, 2],
            vec![0, 2, 5, 3],
        ],
    );
    let parts = [Part {
        of: Some(Uid::from_raw(5)),
        ..Part::from((&m, DAffine3::IDENTITY))
    }];
    let (job, mut seen) = (Job::new(&parts), Seen::default());
    let mut sheet = Sheet::with(&[Look::From(Side::Front)]);
    let front = sheet.views[0].id;
    sheet.view_mut(front).expect("the front").sizes = false;
    let page = compose_again(&sheet, &job, &mut seen);
    let v = view(&page, Side::Front).clone();
    let mut edge =
        |x: f64, z: f64| match catch(v.see(DVec3::new(x, 0.0, z) * MM), &v, 2.0, &job, &mut seen) {
            Some(Caught::Edge { ends, .. }) => ends,
            other => panic!("an edge at {x}, {z}: {other:?}"),
        };
    let (low, slope) = (edge(10.0, 0.0), edge(12.0, 9.0));
    let said = |offset: DVec2| {
        let mut s = sheet.clone();
        let points = low.iter().chain(&slope).cloned().collect();
        let item = Item::Size {
            kind: SizeKind::Angle,
            points,
            offset,
            text: String::new(),
            tolerance: None,
        };
        s.add_item(front, DVec2::ZERO, item);
        texts(&compose(&s, &job))
    };
    let has = |t: Vec<String>, w: &str| assert!(t.iter().any(|s| s == w), "{w}: {t:?}");
    has(said(DVec2::new(20.0, 5.0)), "36.87°");
    has(said(DVec2::new(-20.0, -5.0)), "36.87°");
    has(said(DVec2::new(-5.0, 20.0)), "143.13°");
}

/// The pointer finds a corner, the middle of an edge and the middle of a
/// hole, and tells which part they are of.
#[test]
fn a_point_of_the_parts_is_caught() {
    let of = Uid::from_raw(3);
    let m = drilled(
        &block(80.0, 40.0, 20.0),
        HoleKind::Simple,
        "M8",
        [10.0, 5.0, 10.0],
        None,
    );
    let parts = [Part {
        of: Some(of),
        ..Part::from((&m, DAffine3::IDENTITY))
    }];
    let job = Job::new(&parts);
    let mut seen = Seen::default();
    let page = compose_again(&Sheet::default(), &job, &mut seen);
    let top = view(&page, Side::Top);
    let mut look = |x: f64, y: f64| {
        let p = top.see(DVec3::new(x, y, 0.0) * MM) + DVec2::new(0.3, -0.5);
        match catch(p, top, 2.0, &job, &mut seen) {
            Some(Caught::Point(a)) => Some((a.at / MM, a.of)),
            Some(other) => panic!("{other:?}"),
            None => None,
        }
    };
    let (hole, whose) = look(10.0, 5.0).expect("the hole's middle");
    assert!((hole.x - 10.0).hypot(hole.y - 5.0) < 1e-3, "{hole}");
    assert_eq!(whose, Some(of));
    let (corner, _) = look(40.0, 20.0).expect("a corner");
    assert!(
        corner.distance(DVec3::new(40.0, 20.0, 10.0)) < 1e-3,
        "the near one: {corner}"
    );
    let (half, _) = look(0.0, 20.0).expect("half way along an edge");
    assert!(half.distance(DVec3::new(0.0, 20.0, 10.0)) < 1e-3, "{half}");
    assert!(look(-20.0, -8.0).is_none(), "nothing is there");
    // A note is put anywhere: on an edge, or on the face where it is.
    let mut on = |x: f64, y: f64, surface: bool| {
        let p = top.see(DVec3::new(x, y, 0.0) * MM);
        touch(p, top, 2.0, surface, &job, &mut seen).map(|a| (a.at / MM, a.hold))
    };
    let (edge, hold) = on(-25.0, 20.3, false).expect("an edge");
    assert!(
        edge.distance(DVec3::new(-25.0, 20.0, 10.0)) < 1e-2,
        "{edge}"
    );
    assert_eq!(hold, Hold::Place);
    assert_eq!(on(-20.0, -8.0, false), None);
    let (face, _) = on(-20.0, -8.0, true).expect("the top");
    assert!(
        face.distance(DVec3::new(-20.0, -8.0, 10.0)) < 1e-2,
        "{face}"
    );
    assert_eq!(
        on(10.0, 6.5, true),
        None,
        "through the hole there is nothing"
    );
    // From the front the hole is seen from beside it: how wide it is.
    let front = view(&page, Side::Front);
    let p = front.see(DVec3::new(14.5, 0.0, -4.0) * MM);
    let caught = catch(p, front, 2.0, &job, &mut seen);
    let Some(Caught::Edge {
        ends,
        across: false,
    }) = caught
    else {
        panic!("the hole's side: {caught:?}");
    };
    assert!(ends
        .iter()
        .all(|e| e.hold == Hold::Rim && (e.at.x / MM - 14.5).abs() < 0.01));
}

/// A moved view takes those about it along when it is the front, and the
/// rest stay.
#[test]
fn a_view_goes_where_it_is_put() {
    let m = block(80.0, 40.0, 20.0);
    let parts = [Part::from((&m, DAffine3::IDENTITY))];
    let job = Job::new(&parts);
    let mut sheet = Sheet::default();
    let page = compose(&sheet, &job);
    let middle = |v: &Placed| (v.lo + v.hi) * 0.5;
    let by = DVec2::new(8.0, 5.0);
    let (front, top, iso) = (
        middle(view(&page, Side::Front)),
        middle(view(&page, Side::Top)),
        middle(view(&page, Side::Iso)),
    );
    let ids: Vec<u32> = sheet.views.iter().map(|v| v.id).collect();
    sheet.view_mut(ids[0]).expect("the front").at = Some(front + by);
    let moved = compose(&sheet, &job);
    assert!(middle(view(&moved, Side::Front)).distance(front + by) < 1e-6);
    assert!(middle(view(&moved, Side::Top)).distance(top + by) < 1e-6);
    assert!(middle(view(&moved, Side::Iso)).distance(iso) < 1e-6);
    sheet.view_mut(ids[3]).expect("the iso").scale = Some(0.2);
    let page = compose(&sheet, &job);
    assert_eq!(view(&page, Side::Iso).scale, 0.2);
    assert!(texts(&page).iter().any(|t| t == "(1:5)"), "and it says so");
}

/// Nothing to draw is an empty sheet and not a crash.
/// In a DXF each size is a dimension that measures the paper and says what
/// the parts are, and it looks as it does on the sheet.
#[test]
fn the_sizes_of_a_sheet_are_dimensions_in_a_dxf() {
    let mesh = block(120.0, 60.0, 40.0);
    let parts = [Part::from((&mesh, DAffine3::IDENTITY))];
    let mut sheet = Sheet::with(&[Look::From(Side::Front)]);
    sheet.scale = Some(0.5);
    let end = |x: f64| Anchor::free(DVec3::new(x, 0.0, 20.0) * MM);
    let item = Item::Size {
        kind: SizeKind::Horizontal,
        points: vec![end(-60.0), end(30.0)],
        offset: DVec2::new(0.0, 12.0),
        text: "<> TYP".into(),
        tolerance: Some(Tolerance::Symmetric(0.0002)),
    };
    sheet.add_item(1, DVec2::ZERO, item);
    let page = compose(&sheet, &Job::new(&parts));
    assert_eq!(
        page.sizes.len(),
        3,
        "its width, its height and the one asked for"
    );
    let dxf = kreate_io::dxf_write::write_with_sizes(&page.drawing, &page.sizes, 1e-3);
    if let Ok(to) = std::env::var("KREATE_SHEET_DXF") {
        std::fs::write(to, &dxf).expect("written");
    }
    assert_eq!(dxf.matches("\nDIMENSION\n").count(), 3);
    assert!(
        dxf.contains("\n144\n2\n"),
        "half size: two for a millimetre"
    );
    assert!(dxf.contains("\n1\n<> %%p0.2 TYP\n"), "{:?}", page.sizes);
    // Everything there is on the sheet, once.
    let back = kreate_io::dxf_read::parse_dxf(&dxf, "back").expect("reads");
    let back = back.objects().find_map(|(_, o)| o.drawing.as_deref());
    let back = back.expect("a drawing");
    let count = |d: &kreate_scene::drawing::Drawing| {
        let words = |e: &&kreate_scene::drawing::Entity| matches!(e.kind, EntityKind::Text(_));
        (d.entities.len(), d.entities.iter().filter(words).count())
    };
    assert_eq!(count(back), count(&page.drawing));
}

#[test]
fn a_sheet_of_nothing_is_its_frame() {
    let page = compose(&Sheet::default(), &Job::new(&[]));
    assert!(page.views.is_empty());
    inside(&page);
}

/// A square plate with two flanges: its blank has the plate's two bare
/// edges, each flange unrolled, two bend lines and a note on each.
#[test]
fn a_flat_pattern_has_its_cut_its_bends_and_their_notes() {
    use kreate_math::Vec2;
    let p = kreate_mesh::mech::Plate {
        outline: vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(0.1, 0.0),
            Vec2::new(0.1, 0.1),
            Vec2::new(0.0, 0.1),
        ],
        holes: Vec::new(),
        thickness: 0.002,
        radius: 0.002,
        k_factor: 0.5,
        flanges: [0, 2]
            .map(|edge| kreate_mesh::mech::Flange {
                edge,
                angle: std::f32::consts::FRAC_PI_2,
                height: 0.02,
            })
            .to_vec(),
        flat: true,
    };
    let d = flat_pattern(&p, 1e-3, "mm");
    let on = |name: &str| {
        let id = d.layers.iter().find(|l| l.name == name).unwrap().id;
        d.entities.iter().filter(move |e| e.layer == id)
    };
    // Two bare edges and three lines for each flange.
    assert_eq!(on("CUT").count(), 2 + 3 + 3);
    assert_eq!(on("BEND").count(), 2);
    let notes: Vec<String> = on("NOTE")
        .filter_map(|e| match &e.kind {
            EntityKind::Text(t) => Some(t.content.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(notes, ["UP 90° R2 mm", "UP 90° R2 mm"]);
    // The blank is the plate and each flange's allowance and height long:
    // 100 + 2 x (π/2 x 3 + 20) mm.
    let (lo, hi) = d.extents().unwrap();
    let want = 0.1 + 2.0 * (std::f64::consts::FRAC_PI_2 * 0.003 + 0.02);
    assert!(((hi.y - lo.y) - want).abs() < 1e-6, "{}", hi.y - lo.y);
}

/// From an exact shape a circle is a circle, and its hole is told from its
/// own walls.
#[cfg(feature = "occt")]
#[test]
fn an_exact_shape_is_drawn_in_arcs() {
    use kreate_occt::{Piece, Shape};
    let ring = |r: f64| {
        vec![Piece::Circle {
            centre: [0.0, 0.0],
            radius: r,
        }]
    };
    let tube = Shape::face(&ring(0.02), &[ring(0.008)])
        .unwrap()
        .extrude([0.0, 0.0, 0.05])
        .unwrap();
    let mesh = primitives::cylinder(0.02, 0.05, 32);
    let parts = [Part {
        solid: Some(&tube),
        ..Part::from((&mesh, at(0.0, 0.0, 25.0)))
    }];
    let mut job = Job::new(&parts);
    job.exact = Some(&tube);
    let page = compose(&Sheet::default(), &job);
    let round = page
        .drawing
        .entities
        .iter()
        .filter(|e| {
            matches!(
                e.kind,
                EntityKind::Curve(Curve2D::Arc { .. } | Curve2D::Circle { .. })
            )
        })
        .count();
    assert!(round >= 2, "{round}");
    let t = texts(&page);
    assert!(t.iter().any(|w| w.starts_with("Ø16")), "{t:?}");
    assert!(t.iter().any(|w| w == "Ø40"), "{t:?}");
}
