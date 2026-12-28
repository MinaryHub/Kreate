use super::*;

const BOTH: [Model; 2] = [Model::Drawn, Model::Scanned];

fn of(model: Model) -> Body {
    Body {
        model,
        ..Default::default()
    }
}

fn height_of(f: &Figure) -> f32 {
    let (lo, hi) = ground_and_crown(&f.points, blob::get(f.model));
    hi - lo
}

fn plain(figure: &Figure) -> MeshData {
    mesh(figure, |bone| format!("weight:{bone}"))
}

/// The mesh is whole, stands on the ground, and has all its layers.
#[test]
fn a_figure_is_a_sound_mesh_standing_on_the_ground() {
    for model in BOTH {
        let f = figure(&of(model), &[]);
        let m = plain(&f);
        m.assert_valid();
        assert_eq!(m.num_verts() as usize, point_count(model));
        let (lo, hi) = ground_and_crown(&f.points, blob::get(model));
        assert!(lo.abs() < 1e-5 && (1.6..1.75).contains(&hi), "{lo} {hi}");
        // Facing -Y, its left on +X.
        let at = |name: &str| f.bones.iter().find(|b| b.name == name).unwrap();
        assert!(at("Hand.L").head.x > 0.3 && at("Foot.L").tail.y < at("Foot.L").head.y - 0.05);
        let slots = m.attributes().get_i32(names::MATERIAL_INDEX).unwrap();
        for slot in 0..SLOTS.len() as i32 {
            assert!(slots.contains(&slot), "{slot}");
        }
        let uvs = m.attributes().get_f32x2(names::UV).unwrap();
        assert!(uvs
            .iter()
            .all(|uv| uv.min_element() >= 0.0 && uv.max_element() <= 1.0));
    }
}

/// Hair grows on the head, above the brows and behind the ears, on both its
/// sides, and nowhere on the face or below the neck.
#[test]
fn the_scalp_is_where_hair_grows() {
    for model in BOTH {
        let f = figure(&of(model), &[]);
        let scalp = scalp(model);
        assert_eq!(scalp.len(), f.points.len());
        assert!(scalp.iter().all(|w| (0.0..=1.0).contains(w)));
        let head = f.bones.iter().find(|b| b.name == "Head").unwrap().head;
        let tall = height_of(&f);
        let grown: Vec<_> = f
            .points
            .iter()
            .zip(&scalp)
            .filter(|(_, w)| **w > 0.5)
            .map(|(p, _)| *p)
            .collect();
        assert!(grown.len() > 100, "{model:?}: {}", grown.len());
        assert!(grown.iter().all(|p| p.z > head.z as f32 - 0.06 * tall));
        assert!(grown.iter().any(|p| p.z > tall * 0.99), "the crown");
        let left = grown.iter().filter(|p| p.x > 0.0).count() as f32;
        let part = left / grown.len() as f32;
        assert!((0.45..0.55).contains(&part), "on its left: {part}");
        // The front of the face, below the forehead, has none.
        let front = f.points.iter().map(|p| p.y).fold(f32::MAX, f32::min);
        let bare = |p: &glam::Vec3| p.y < front + 0.06 && p.z < tall * 0.93;
        assert!(!grown.iter().any(bare));
    }
}

/// The two models are told what to be, and pull faces, by the same names, and
/// a skeleton made for one is one for the other.
#[test]
fn the_models_answer_to_the_same_names() {
    let [drawn, scanned] = BOTH.map(blob::get);
    assert_eq!(drawn.sliders, scanned.sliders);
    assert_eq!(drawn.expressions, scanned.expressions);
    assert_eq!(drawn.keys, scanned.keys);
    let bones = |b: &'static blob::Blob| -> Vec<_> {
        let bone = |b: &'static blob::Bone| (b.name.as_str(), b.parent.as_deref());
        b.bones.iter().map(bone).collect()
    };
    assert_eq!(bones(drawn), bones(scanned));
}

/// It is never made undressed: every face between the collar and the wrists
/// and ankles is the suit's.
#[test]
fn a_figure_is_always_dressed() {
    // The scans' feet have no toes to show, and are dressed too.
    for (model, ankles, least) in [(Model::Drawn, 0.05, 2500), (Model::Scanned, -9.0, 10_000)] {
        let b = blob::get(model);
        let f = figure(&of(model), &[]);
        let at = |name: &str| f.bones.iter().find(|b| b.name == name).unwrap();
        let (neck, ankle) = (at("Neck").head.z as f32, at("Foot.L").head.z as f32);
        let wrist = at("Hand.L").head.x as f32;
        let mut suited = 0;
        for (face, part) in b.part.iter().enumerate() {
            let corners = &b.quads[face * 4..face * 4 + 4];
            let c = corners.iter().map(|v| f.points[*v as usize]).sum::<Vec3>() / 4.0;
            if c.z > ankle + ankles && c.z < neck - 0.07 && c.x.abs() < wrist - 0.05 {
                assert_eq!(*part, 1, "a face at {c}");
                suited += 1;
            }
        }
        assert!(suited > least, "{suited}");
    }
}

/// Its two sides are one another's mirror until it is asked not to be.
#[test]
fn a_figure_is_even_until_it_is_asked_not_to_be() {
    let off = |f: &Figure| {
        let b = blob::get(f.model);
        (0..b.points)
            .map(|v| {
                let m = f.points[b.mirror[v] as usize];
                (f.points[v] - Vec3::new(-m.x, m.y, m.z)).length()
            })
            .fold(0.0, f32::max)
    };
    for model in BOTH {
        assert!(off(&figure(&of(model), &[("nose_width", 1.0)])) < 3e-4);
        assert!(off(&figure(&of(model), &[("asymmetry", 1.0)])) > 5e-4);
    }
    // Nobody's face is.
    let somebody = Body {
        individual: 3,
        ..of(Model::Scanned)
    };
    assert!(off(&figure(&somebody, &[])) > 5e-4);
}

/// It is as tall as it is asked to be, whatever else is asked of it.
#[test]
fn a_figure_is_as_tall_as_it_is_asked_to_be() {
    for model in BOTH {
        for want in [0.9, 1.4, 1.62, 1.8, 2.2] {
            for (age, individual) in [(4.0, 0), (25.0, 1), (80.0, 2)] {
                let body = Body {
                    height: want,
                    age,
                    individual,
                    ..of(model)
                };
                let f = figure(&body, &[("head_height", 0.8), ("thigh_length", -0.5)]);
                assert!(
                    (height_of(&f) as f64 - want).abs() < 1e-3,
                    "{want} at {age}"
                );
            }
        }
    }
}

/// The parts of a person stay together however it is asked to be: the head on
/// the neck, the teeth behind the lips, the fingers on the hand.
#[test]
fn a_figure_holds_together_whatever_it_is_asked_to_be() {
    for model in BOTH {
        let b = blob::get(model);
        let still = figure(&of(model), &[]);
        let edges: Vec<[usize; 2]> = b
            .quads
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|q| [[q[0], q[1]], [q[1], q[2]], [q[2], q[3]], [q[3], q[0]]])
            .map(|e| e.map(usize::from))
            .collect();
        let long = |f: &Figure, e: &[usize; 2]| f.points[e[0]].distance(f.points[e[1]]);
        for (i, height) in [1.45, 1.6, 1.75, 1.9, 2.05].into_iter().enumerate() {
            for gender in [0.0, 1.0] {
                for (african, asian, european) in
                    [(1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)]
                {
                    let body = Body {
                        gender,
                        height,
                        age: [25.0, 80.0][i % 2],
                        weight: [0.2, 0.8, 0.5][i % 3],
                        muscle: [0.9, 0.1][i % 2],
                        african,
                        asian,
                        european,
                        ..of(model)
                    };
                    let f = figure(&body, &[]);
                    let size = height as f32 / height_of(&still);
                    for e in &edges {
                        let (was, is) = (long(&still, e) * size, long(&f, e));
                        assert!(is < was * 3.0 + 0.03, "{model:?} {body:?}: {was} {is}");
                    }
                    let at = |name: &str| f.bones.iter().find(|b| b.name == name).unwrap();
                    let neck = (at("Neck").tail - at("Neck").head).length() / height;
                    assert!((0.045..0.1).contains(&neck), "{model:?} {body:?}: {neck}");
                }
            }
        }
    }
}

/// Age, sex, weight and muscle do what they say.
#[test]
fn the_body_numbers_do_what_they_say() {
    let d = Body::default();
    let tall = |age| height_of(&figure(&Body { age, ..d }, &[]));
    assert!(tall(1.0) < 0.9 && tall(1.0) < tall(6.0) && tall(6.0) < tall(12.0));
    assert!(tall(12.0) < tall(25.0) && tall(90.0) < tall(25.0) + 0.02);
    for model in BOTH {
        numbers_do_what_they_say(of(model));
    }
    // Nobody who was scanned was a child.
    let child = Body {
        age: 5.0,
        ..of(Model::Scanned)
    };
    assert_eq!(
        figure(&child, &[]),
        figure(&Body { age: 18.0, ..child }, &[])
    );
}

fn numbers_do_what_they_say(d: Body) {
    let of = |body: Body| figure(&body, &[]);
    let volume = |body: Body| {
        kreate_mesh::measure::mass_properties(&plain(&of(body)), |p| p)
            .volume
            .abs()
    };
    let at = |weight, muscle| {
        volume(Body {
            weight,
            muscle,
            ..d
        })
    };
    assert!(at(1.0, 0.5) > at(0.5, 0.5) * 1.08 && at(0.0, 0.5) < at(0.5, 0.5) * 0.95);
    // Muscle is width: across the shoulders and the arms at the chest.
    let wide = |muscle| {
        let f = of(Body { muscle, ..d });
        let chest = f.bones.iter().find(|b| b.name == "UpperArm.L").unwrap();
        let z = chest.head.z as f32;
        let level = f.points.iter().filter(|p| (p.z - z).abs() < 0.02);
        level.map(|p| p.x).fold(0.0, f32::max)
    };
    assert!(wide(1.0) > wide(0.5) && wide(0.5) > wide(0.0));
    let sex = |gender| height_of(&of(Body { gender, ..d }));
    assert!(sex(1.0) > sex(0.0) + 0.05);
    // Whoever it is, it is as tall as people are, until its legs are longer.
    let asian = Body {
        gender: 0.0,
        african: 0.0,
        european: 0.0,
        ..d
    };
    assert!((height_of(&of(asian)) - 1.63).abs() < 1e-3);
    assert!(height_of(&figure(&asian, &[("thigh_length", 1.0)])) > 1.65);
    let drawn = Body {
        model: Model::Drawn,
        age: 5.0,
        ..asian
    };
    assert!((natural_height(&drawn) - 1.09).abs() < 1e-9);
}

/// Each individual is one person and always the same one, no two are alike,
/// and `difference` says how far from the middle.
#[test]
fn an_individual_is_somebody_and_stays_so() {
    let of = |individual, difference| {
        let body = Body {
            individual,
            difference,
            ..of(Model::Scanned)
        };
        figure(&body, &[])
    };
    let apart = |a: &Figure, b: &Figure| {
        let sum: f32 = a
            .points
            .iter()
            .zip(&b.points)
            .map(|(a, b)| a.distance_squared(*b))
            .sum();
        (sum / a.points.len() as f32).sqrt()
    };
    let middle = of(0, 1.0);
    let people: Vec<Figure> = (1..=6).map(|i| of(i, 1.0)).collect();
    assert_eq!(people[2], of(3, 1.0));
    for (i, a) in people.iter().enumerate() {
        let far = apart(a, &middle);
        assert!((0.003..0.06).contains(&far), "{i}: {far}");
        for b in &people[..i] {
            assert!(apart(a, b) > 0.003, "{i}");
        }
        // Their eyes are in their heads.
        let b = blob::get(Model::Scanned);
        let centre = eyes::centre(&a.points[b.points..b.points + eyes::POINTS]);
        assert!((0.025..0.038).contains(&centre.x), "{i}: {centre}");
    }
    assert_eq!(of(3, 0.0), middle);
    assert!(apart(&of(3, 2.0), &middle) > apart(&people[2], &middle) * 1.7);
    // The middle has nothing to be further from, nor has a drawn one.
    assert_eq!(of(0, 2.0), middle);
    let drawn = Body {
        individual: 3,
        ..Default::default()
    };
    assert_eq!(figure(&drawn, &[]), figure(&Body::default(), &[]));
}

/// Every slider moves the figure, a signed one both ways, and none of them
/// throws a point across the room.
#[test]
fn every_slider_moves_something_and_nothing_far() {
    for model in BOTH {
        every_slider_of(of(model));
    }
}

fn every_slider_of(body: Body) {
    let still = figure(&body, &[]);
    for slider in sliders() {
        let ends = if slider.signed {
            &[-1.0, 1.0][..]
        } else {
            &[1.0]
        };
        let moved: Vec<Figure> = ends
            .iter()
            .map(|a| figure(&body, &[(&slider.name, *a)]))
            .collect();
        for f in &moved {
            let both = still.points.iter().zip(&f.points);
            let far = both.map(|(a, b)| (*a - *b).length()).fold(0.0, f32::max);
            assert!((3e-4..0.25).contains(&far), "{}: {far}", slider.name);
        }
        assert!(moved.len() == 1 || moved[0] != moved[1], "{}", slider.name);
    }
    // One there is not is left alone.
    assert_eq!(figure(&body, &[("no_such", 1.0)]), still);
}

/// Numbers that are not numbers make a figure all the same.
#[test]
fn nonsense_makes_a_figure_all_the_same() {
    let numbers = [f64::NAN, f64::INFINITY, -1e300, 1e300];
    for (model, x) in BOTH.iter().flat_map(|m| numbers.map(|x| (*m, x))) {
        let body = Body {
            model,
            individual: u32::MAX,
            difference: x,
            gender: x,
            age: x,
            height: x,
            weight: x,
            muscle: x,
            proportions: x,
            african: x,
            asian: x,
            european: x,
        };
        let f = figure(&body, &[("nose_width", x), ("face_round", x)]);
        assert!(f.points.iter().all(|p| p.is_finite()), "{x}");
        assert!(f.bones.iter().all(|b| b.head.is_finite()), "{x}");
    }
}

/// The bones are parents first, joined up, and every point follows some.
#[test]
fn the_skeleton_holds_the_whole_figure() {
    for model in BOTH {
        skeleton_holds(&figure(&of(model), &[]));
    }
}

fn skeleton_holds(f: &Figure) {
    for (i, b) in f.bones.iter().enumerate() {
        assert!((b.tail - b.head).length() > 0.005, "{}", b.name);
        let held = b
            .parent
            .map(|p| f.bones[..i].iter().any(|other| other.name == p));
        assert!(held.unwrap_or(b.name == "Hips"), "{}", b.name);
    }
    let m = plain(f);
    let mut sum = vec![0.0f32; m.num_verts() as usize];
    for b in &f.bones {
        let w = m.attributes().get_f32(&format!("weight:{}", b.name));
        for (s, w) in sum.iter_mut().zip(w.expect("its layer")) {
            *s += w;
        }
    }
    assert!(sum.iter().all(|s| (s - 1.0).abs() < 0.02));
}

/// The eyes sit in the head, look ahead, and turn the way they are told.
#[test]
fn the_eyes_look_where_they_are_told() {
    for model in BOTH {
        eyes_look(&figure(&of(model), &[]));
    }
}

fn eyes_look(f: &Figure) {
    let first = blob::get(f.model).points;
    let left = &f.points[first..first + eyes::POINTS];
    let centre = eyes::centre(left);
    assert!((0.02..0.045).contains(&centre.x), "{centre}");
    let ahead = (left[0] - centre).normalize();
    assert!(ahead.y < -0.98, "{ahead}");
    for p in left {
        let r = (*p - centre).length();
        assert!((0.012..0.018).contains(&r), "{r}");
    }
    let moves = expression_moves(f);
    let pupil = |name: &str, eye: usize| {
        let i = expressions().iter().position(|e| e == name).unwrap();
        moves[i][first + eye * eyes::POINTS]
    };
    assert!(pupil("eyeLookUpLeft", 0).z > 0.004 && pupil("eyeLookUpLeft", 1) == Vec3::ZERO);
    assert!(pupil("eyeLookDownRight", 1).z < -0.004);
    assert!(pupil("eyeLookOutLeft", 0).x > 0.004 && pupil("eyeLookInLeft", 0).x < -0.004);
    assert!(pupil("eyeLookOutRight", 1).x < -0.004);
}

/// Every expression pulls the face, and the mouth opens downwards.
#[test]
fn every_expression_pulls_the_face() {
    for model in BOTH {
        expressions_pull(&figure(&of(model), &[]));
    }
}

fn expressions_pull(f: &Figure) {
    let moves = expression_moves(f);
    assert_eq!(moves.len(), 52);
    for (name, m) in expressions().iter().zip(&moves) {
        let far = m.iter().map(|v| v.length()).fold(0.0, f32::max);
        assert!((5e-4..0.08).contains(&far), "{name}: {far}");
    }
    let i = expressions().iter().position(|e| e == "jawOpen").unwrap();
    let lowest = moves[i].iter().map(|v| v.z).fold(0.0, f32::min);
    assert!(lowest < -0.01, "{lowest}");
}

/// The eyes' faces look outwards.
#[test]
fn the_eyes_are_right_side_out() {
    for model in BOTH {
        right_side_out(&figure(&of(model), &[]));
    }
}

fn right_side_out(f: &Figure) {
    let m = plain(f);
    // And so does all of it: it holds what a person's body does.
    let volume = kreate_mesh::measure::mass_properties(&m, |p| p).volume;
    assert!((0.05..0.11).contains(&volume), "{volume}");
    let normals = m.compute_face_normals();
    for eye in 0..2 {
        let first = blob::get(f.model).points + eye * eyes::POINTS;
        let its = first..first + eyes::POINTS;
        let centre = eyes::centre(&f.points[its.clone()]);
        let mut seen = 0;
        for (face, n) in m.faces().zip(&normals) {
            if its.contains(&(face[0] as usize)) {
                let sum: Vec3 = face.iter().map(|v| f.points[*v as usize]).sum();
                assert!((sum / face.len() as f32 - centre).dot(*n) > 0.0);
                seen += 1;
            }
        }
        assert!(seen > 400);
    }
}

/// The pictures are painted, and what is asked for shows in them.
#[test]
fn the_pictures_are_painted() {
    for model in BOTH {
        pictures_of(model);
    }
}

fn pictures_of(model: Model) {
    let look = Look {
        model,
        skin: [0.6, 0.4, 0.3],
        lips: [0.5, 0.2, 0.2],
        hair: [0.02, 0.015, 0.01],
        iris: [0.1, 0.2, 0.4],
        scalp: 1.0,
        brows: 1.0,
        beard: 0.0,
        blush: 0.4,
    };
    let dark = |look: &Look| {
        let p = skin_picture(look);
        // As if it were as large as the drawn one's.
        let all = p.rgba.len() / 4 / (1024 * 1024);
        let dark = p
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|c| c[0] < 90)
            .count();
        dark / all
    };
    let (haired, bald) = (dark(&look), dark(&Look { scalp: 0.0, ..look }));
    assert!(haired > bald + 100_000, "{haired} {bald}");
    let bearded = dark(&Look { beard: 1.0, ..look });
    assert!(bearded > haired + 10_000, "{bearded} {haired}");
    let eye = eye_picture(&look);
    let middle = (eye.size / 2 * eye.size + eye.size / 2) as usize * 4;
    assert!(eye.rgba[middle] < 30, "a pupil");
    let lashes = lash_picture(model);
    let shown = lashes
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|c| c[3] > 128)
        .count();
    let clear = lashes
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|c| c[3] == 0)
        .count();
    // The scanned one's strips fill their picture.
    let times = if model == Model::Drawn { 10 } else { 2 };
    assert!(shown > 300 && clear > shown * times, "{shown} {clear}");
}
