use super::*;

fn height(f: &Figure) -> f32 {
    let (lo, hi) = ground_and_crown(&f.points);
    hi - lo
}

fn plain(figure: &Figure) -> MeshData {
    mesh(figure, |bone| format!("weight:{bone}"))
}

/// The mesh is whole, stands on the ground, and has all its layers.
#[test]
fn a_figure_is_a_sound_mesh_standing_on_the_ground() {
    let f = figure(&Body::default(), &[]);
    let m = plain(&f);
    m.assert_valid();
    assert_eq!(m.num_verts() as usize, point_count());
    let (lo, hi) = ground_and_crown(&f.points);
    assert!(lo.abs() < 1e-5 && (1.6..1.75).contains(&hi), "{lo} {hi}");
    // Facing -Y, its left on +X.
    let at = |name: &str| f.bones.iter().find(|b| b.name == name).unwrap();
    assert!(at("Hand.L").head.x > 0.3 && at("Foot.L").tail.y < at("Foot.L").head.y - 0.05);
    let slots = m.attributes().get_i32(names::MATERIAL_INDEX).unwrap();
    for slot in 0..SLOTS.len() as i32 {
        assert!(slots.contains(&slot), "{slot}");
    }
}

/// It is never made undressed: every face between the collar and the wrists
/// and ankles is the suit's.
#[test]
fn a_figure_is_always_dressed() {
    let b = blob::get();
    let f = figure(&Body::default(), &[]);
    let at = |name: &str| f.bones.iter().find(|b| b.name == name).unwrap();
    let (neck, ankle) = (at("Neck").head.z as f32, at("Foot.L").head.z as f32);
    let wrist = at("Hand.L").head.x as f32;
    let mut suited = 0;
    for (face, part) in b.part.iter().enumerate() {
        let corners = &b.quads[face * 4..face * 4 + 4];
        let c = corners.iter().map(|v| f.points[*v as usize]).sum::<Vec3>() / 4.0;
        if c.z > ankle + 0.05 && c.z < neck - 0.07 && c.x.abs() < wrist - 0.05 {
            assert_eq!(*part, 1, "a face at {c}");
            suited += 1;
        }
    }
    assert!(suited > 2500, "{suited}");
}

/// Its two sides are one another's mirror until it is asked not to be.
#[test]
fn a_figure_is_even_until_it_is_asked_not_to_be() {
    let b = blob::get();
    let off = |f: &Figure| {
        (0..b.points)
            .map(|v| {
                let m = f.points[b.mirror[v] as usize];
                (f.points[v] - Vec3::new(-m.x, m.y, m.z)).length()
            })
            .fold(0.0, f32::max)
    };
    assert!(off(&figure(&Body::default(), &[("nose_width", 1.0)])) < 3e-4);
    assert!(off(&figure(&Body::default(), &[("asymmetry", 1.0)])) > 5e-4);
}

/// It is as tall as it is asked to be, whatever else is asked of it.
#[test]
fn a_figure_is_as_tall_as_it_is_asked_to_be() {
    for want in [0.9, 1.4, 1.62, 1.8, 2.2] {
        for age in [4.0, 25.0, 80.0] {
            let body = Body {
                height: want,
                age,
                ..Default::default()
            };
            let f = figure(&body, &[("head_height", 0.8), ("thigh_length", -0.5)]);
            assert!((height(&f) as f64 - want).abs() < 1e-3, "{want} at {age}");
        }
    }
}

/// Age, sex, weight and muscle do what they say.
#[test]
fn the_body_numbers_do_what_they_say() {
    let of = |body: Body| figure(&body, &[]);
    let d = Body::default();
    let tall = |age| height(&of(Body { age, ..d }));
    assert!(tall(1.0) < 0.9 && tall(1.0) < tall(6.0) && tall(6.0) < tall(12.0));
    assert!(tall(12.0) < tall(25.0) && tall(90.0) < tall(25.0) + 0.02);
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
    let sex = |gender| height(&of(Body { gender, ..d }));
    assert!(sex(1.0) > sex(0.0) + 0.05);
    // Whoever it is, it is as tall as people are, until its legs are longer.
    let asian = Body {
        gender: 0.0,
        african: 0.0,
        european: 0.0,
        ..d
    };
    assert!((height(&of(asian)) - 1.63).abs() < 1e-3);
    assert!(height(&figure(&asian, &[("thigh_length", 1.0)])) > 1.65);
    assert!((natural_height(&Body { age: 5.0, ..asian }) - 1.09).abs() < 1e-9);
}

/// Every slider moves the figure, a signed one both ways, and none of them
/// throws a point across the room.
#[test]
fn every_slider_moves_something_and_nothing_far() {
    let still = figure(&Body::default(), &[]);
    for slider in sliders() {
        let ends = if slider.signed {
            &[-1.0, 1.0][..]
        } else {
            &[1.0]
        };
        let moved: Vec<Figure> = ends
            .iter()
            .map(|a| figure(&Body::default(), &[(&slider.name, *a)]))
            .collect();
        for f in &moved {
            let both = still.points.iter().zip(&f.points);
            let far = both.map(|(a, b)| (*a - *b).length()).fold(0.0, f32::max);
            assert!((3e-4..0.25).contains(&far), "{}: {far}", slider.name);
        }
        assert!(moved.len() == 1 || moved[0] != moved[1], "{}", slider.name);
    }
    // One there is not is left alone.
    assert_eq!(figure(&Body::default(), &[("no_such", 1.0)]), still);
}

/// Numbers that are not numbers make a figure all the same.
#[test]
fn nonsense_makes_a_figure_all_the_same() {
    for x in [f64::NAN, f64::INFINITY, -1e300, 1e300] {
        let body = Body {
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
    let f = figure(&Body::default(), &[]);
    for (i, b) in f.bones.iter().enumerate() {
        assert!((b.tail - b.head).length() > 0.005, "{}", b.name);
        let held = b
            .parent
            .map(|p| f.bones[..i].iter().any(|other| other.name == p));
        assert!(held.unwrap_or(b.name == "Hips"), "{}", b.name);
    }
    let m = plain(&f);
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
    let f = figure(&Body::default(), &[]);
    let first = blob::get().points;
    let left = &f.points[first..first + eyes::POINTS];
    let centre = eyes::centre(left);
    assert!((0.02..0.045).contains(&centre.x), "{centre}");
    let ahead = (left[0] - centre).normalize();
    assert!(ahead.y < -0.98, "{ahead}");
    for p in left {
        let r = (*p - centre).length();
        assert!((0.012..0.018).contains(&r), "{r}");
    }
    let moves = expression_moves(&f);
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
    let f = figure(&Body::default(), &[]);
    let moves = expression_moves(&f);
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
    let f = figure(&Body::default(), &[]);
    let m = plain(&f);
    let normals = m.compute_face_normals();
    for eye in 0..2 {
        let first = blob::get().points + eye * eyes::POINTS;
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
    let look = Look {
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
        p.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|c| c[0] < 90)
            .count()
    };
    let (haired, bald) = (dark(&look), dark(&Look { scalp: 0.0, ..look }));
    assert!(haired > bald + 100_000, "{haired} {bald}");
    let bearded = dark(&Look { beard: 1.0, ..look });
    assert!(bearded > haired + 10_000, "{bearded} {haired}");
    let eye = eye_picture(&look);
    let middle = (eye.size / 2 * eye.size + eye.size / 2) as usize * 4;
    assert!(eye.rgba[middle] < 30, "a pupil");
    let lashes = lash_picture();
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
    assert!(shown > 300 && clear > shown * 10, "{shown} {clear}");
}
