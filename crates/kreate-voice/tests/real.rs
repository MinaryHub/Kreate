//! Against the real network, for whoever has it: nothing here runs by itself.
//!
//! `KREATE_VOICE_KIT` is the folder Kreate installs it into, and
//! `KREATE_VOICE_SOUND` a recording of somebody speaking:
//!
//! `cargo test --release -p kreate-voice --test real -- --ignored --nocapture`

use std::path::PathBuf;

use kreate_voice::{face_of, kit, Wish};

#[test]
#[ignore = "takes the network, which is no part of Kreate"]
fn a_voice_moves_the_mouth() {
    let folder = |name: &str| std::env::var_os(name).map(PathBuf::from).expect(name);
    let (dir, sound) = (folder("KREATE_VOICE_KIT"), folder("KREATE_VOICE_SOUND"));
    assert_eq!(kit::missing(&dir), []);
    let began = std::time::Instant::now();
    let wish = Wish {
        blinks: false,
        ..Wish::default()
    };
    let mut last = 0.0;
    let face = face_of(&sound, &dir, &wish, &mut |done| {
        assert!(done >= last);
        last = done;
    })
    .unwrap();
    println!("{} moments in {:?}", face.seconds.len(), began.elapsed());
    let n = face.names.len();
    let mut most: Vec<(f32, f32, &str)> = (0..n)
        .map(|i| {
            let of = || face.values.iter().skip(i).step_by(n);
            let sum: f32 = of().sum();
            let most = of().fold(0.0f32, |a, b| a.max(*b));
            (most, sum / face.seconds.len() as f32, &*face.names[i])
        })
        .collect();
    most.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (most, mean, name) in &most[..22] {
        println!("{name:20} most {most:.2} mean {mean:.2}");
    }
    let up = |name: &str| most.iter().find(|m| m.2 == name).unwrap().0;
    assert!(up("jawOpen") > 0.1, "the mouth opens");
    if let Some(table) = std::env::var_os("KREATE_VOICE_TABLE") {
        let mut text = format!("seconds,{}\n", face.names.join(","));
        for (at, row) in face.seconds.iter().zip(face.values.chunks_exact(n)) {
            text += &format!("{at:.4}");
            for value in row {
                text += &format!(",{value:.5}");
            }
            text += "\n";
        }
        std::fs::write(table, text).unwrap();
    }
}
