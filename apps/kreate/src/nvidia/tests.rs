use super::*;

#[test]
fn a_folder_says_what_is_in_it() {
    for (folder, name) in [
        ("food_produce_mango_b01", "Mango b01"),
        ("food_beverage_bottledDrink_d01", "Bottled drink d01"),
        ("appliance_toaster_a01", "Toaster a01"),
        ("handTool_wrench_spud_a01", "Hand tool wrench spud a01"),
        ("box_multiDepth_a05", "Box multi depth a05"),
        ("rack_h3m_s01", "Rack h3m s01"),
        // Nothing is left but its number.
        ("furniture_a01", "Furniture a01"),
        ("food_egg_a01", "Egg a01"),
    ] {
        assert_eq!(title(folder), name);
    }
    let e = entry_of("food_beverage_bottledDrink_d01");
    for search in ["bottled drink", "beverage", "FOOD drink", "bottle"] {
        assert!(e.matches(search), "{search}");
    }
    assert!(!e.matches("mango"));
    let credit = e.credit().expect("CC BY asks for it");
    assert!(
        credit.contains("NVIDIA") && credit.contains(PAGE),
        "{credit}"
    );
}

#[test]
fn only_folders_with_a_name_that_is_one_are_listed() {
    let page = r#"[
        {"type":"file","path":"README.md","size":12},
        {"type":"directory","path":"rack_h3m_s01"},
        {"type":"directory","path":"../up"},
        {"type":"directory","path":".metadata"}
    ]"#;
    assert_eq!(folders_in(page).expect("a list"), ["rack_h3m_s01"]);
    assert!(folders_in("{}").is_err());
}

/// What Hugging Face says of a model, shortened, with one more file.
fn listed(extra: &str) -> String {
    let file = |path: &str, size: u32| {
        format!(r#"{{"type":"file","path":"mug_a01/{path}","size":{size}}}"#)
    };
    let mut all = vec![
        file(".metadata/LICENSE.txt", 10),
        file("simready_usd/sm_mug_a01_01.usda", 10),
        file("simready_usd/.thumbs/256x256/sm_mug_a01_01.usda.png", 10),
        file("simready_usd/payloads/base.usda", 10),
        file("simready_usd/payloads/instances.usda", 10),
        file("simready_usd/payloads/instances_physx.usda", 10),
        file("simready_usd/payloads/Physics/physics.usda", 10),
        file("simready_usd/payloads/PhysX/enabled.usda", 10),
        file("simready_usd/runnables/physics/physx.usda", 10),
        file("simready_usd/Textures/a.png", 5_000_000),
        file("simready_usd/Textures/b.png", 5_000_000),
        file("simready_usd/Textures/.thumbs/512x512/a.png.png", 5000),
        file("simready_usd/source_assets/a.png", 5_000_000),
        file("simready_usd/source_assets/OmniPBR.mdl", 10),
        extra.to_string(),
    ];
    all.retain(|f| !f.is_empty());
    format!("[{}]", all.join(","))
}

#[test]
fn what_is_seen_is_fetched_and_no_more() {
    let whole = plan("mug_a01", &listed(""), false).expect("a plan");
    assert_eq!(whole.stage, "sm_mug_a01_01.usda");
    let to: Vec<&str> = whole.files.iter().map(|f| f.to.as_str()).collect();
    assert_eq!(
        to,
        [
            "Textures/a.png",
            "Textures/b.png",
            "payloads/Physics/physics.usda",
            "payloads/base.usda",
            "payloads/instances.usda",
            "sm_mug_a01_01.usda",
        ]
    );
    assert_eq!(whole.files[0].from, "mug_a01/simready_usd/Textures/a.png");
    // The small copy where there is one, in the large one's place.
    let small = plan("mug_a01", &listed(""), true).expect("a plan");
    assert_eq!(small.files[0].to, "Textures/a.png");
    assert_eq!(
        small.files[0].from,
        "mug_a01/simready_usd/Textures/.thumbs/512x512/a.png.png"
    );
    assert_eq!(small.files[1].from, whole.files[1].from);
}

#[test]
fn a_list_does_not_say_where_on_the_disk_to_write() {
    for path in [
        "mug_a01/simready_usd/../../../up.usda",
        "mug_a01/simready_usd/C:/up.usda",
        "mug_a01/simready_usd/..\\\\up.usda",
        "other/simready_usd/up.usda",
    ] {
        let file = format!(r#"{{"type":"file","path":"{path}","size":1}}"#);
        let plan = plan("mug_a01", &listed(&file), false).expect("a plan");
        assert_eq!(plan.files.len(), 6, "{path}");
    }
    let vast = r#"{"type":"file","path":"mug_a01/simready_usd/x.usd","size":9000000000}"#;
    assert!(plan("mug_a01", &listed(vast), false).is_err());
    assert!(plan("bowl_a01", &listed(""), false).is_err(), "no stage");
}

#[test]
fn a_picture_is_made_the_size_asked_for() {
    let dir = std::env::temp_dir().join(format!("kreate-nvidia-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    // Named as it is while it comes.
    let file = dir.join("a.png.coming");
    let picture = image::RgbImage::from_pixel(64, 32, image::Rgb([200, 100, 50]));
    picture
        .save_with_format(&file, image::ImageFormat::Png)
        .expect("written");
    let read = || {
        let bytes = std::fs::read(&file).expect("there");
        image::load_from_memory(&bytes).expect("read").to_rgb8()
    };
    shrink(&file, 128).expect("small enough");
    assert_eq!(read().dimensions(), (64, 32));
    shrink(&file, 16).expect("made smaller");
    assert_eq!(read().dimensions(), (16, 8));
    assert_eq!(read().get_pixel(5, 5).0, [200, 100, 50]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parts_go_by_what_they_are() {
    for (name, what) in [
        ("lever_obj_01", "lever"),
        ("button_02_obj_00", "button_02"),
        ("body_mesh_01", "body"),
        ("sm_mug_a01_lid", "lid"),
        ("sm_mug_a01_lid_mesh_01", "lid"),
        ("sm_mug_a01_", "sm_mug_a01_"),
        ("sm_mug_a02_lid", "sm_mug_a02_lid"),
        ("RootNode", "RootNode"),
        ("_obj_01", "_obj_01"),
    ] {
        assert_eq!(part(name, "mug_a01"), what);
    }
}

#[test]
fn a_model_is_kept_as_one_thing_with_its_parts() {
    let dir = std::env::temp_dir().join(format!("kreate-nvidia-keep-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let quad = "point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
                int[] faceVertexCounts = [4]
                int[] faceVertexIndices = [0, 1, 2, 3]";
    let stage = format!(
        "#usda 1.0
(
    defaultPrim = \"RootNode\"
    metersPerUnit = 1
    upAxis = \"Z\"
)
def Xform \"RootNode\" {{
    def Xform \"Geometry\" {{
        def Xform \"lid_obj_01\" {{
            double3 xformOp:translate = (0, 0, 2)
            uniform token[] xformOpOrder = [\"xformOp:translate\"]
            def Mesh \"lid_mesh_01\" {{ {quad} }}
        }}
        def Xform \"body_obj_01\" {{ def Mesh \"body_mesh_01\" {{ {quad} }} }}
    }}
    def Scope \"Joints\" {{ def PhysicsRevoluteJoint \"hinge\" {{}} }}
}}
"
    );
    let from = dir.join("jar.usda");
    std::fs::write(&from, stage).expect("written");
    let kept = dir.join("kept").join("jar.glb");
    keep(&from, &entry_of("utensil_jar_small_a01"), &kept).expect("kept");
    let (doc, _) = kreate_io::scene_file::read_scene_file(&kept).expect("read");
    let mut names: Vec<&str> = doc.objects().map(|(_, o)| o.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Jar small a01", "body", "lid"]);
    let (lid, _) = doc.objects().find(|(_, o)| o.name == "lid").expect("a lid");
    let up = doc.world_transform(lid).translation;
    assert!((up.z - 2.0).abs() < 1e-5, "{up}");
    assert!(doc.meshes().all(|(_, m)| m.num_faces() == 1), "still quads");

    // A stage with nothing in it is no model.
    std::fs::write(&from, "#usda 1.0\ndef Xform \"RootNode\" {}\n").expect("written");
    assert!(keep(&from, &entry_of("utensil_jar_small_a01"), &kept).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Against the real thing: `cargo test -p kreate --lib nvidia -- --ignored`.
/// `NVIDIA_MODEL` names another than a mug, `NVIDIA_SIZE` a size.
#[test]
#[ignore = "asks Hugging Face, over the network"]
fn models_are_listed_and_one_is_fetched() {
    let all = list(Kind::Model).expect("listed");
    eprintln!("{} models", all.len());
    assert!(all.len() > 3000);
    let wanted = std::env::var("NVIDIA_MODEL").unwrap_or("mug".into());
    let size = std::env::var("NVIDIA_SIZE").unwrap_or("1k".into());
    let one = all.iter().find(|e| e.id == wanted || e.matches(&wanted));
    let one = one.expect("one of those");
    assert!(thumbnail(&one.id).is_some());
    let said = Mutex::new(Vec::new());
    let began = std::time::Instant::now();
    let file = fetch(one, &size, &|s| said.lock().expect("said").push(s)).expect("fetched");
    let last = said.lock().expect("said").last().cloned();
    eprintln!("{} {last:?} {:?}", file.display(), began.elapsed());
    let (doc, notes) = kreate_io::scene_file::read_scene_file(&file).expect("read");
    eprintln!("{notes:?}");
    for (_, o) in doc.objects() {
        eprintln!("  {}", o.name);
    }
    assert!(doc.objects().count() >= 1 && doc.images().count() >= 1);
}
