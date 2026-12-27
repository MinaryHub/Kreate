//! Movements out of files: a body's, and a face's.
//!
//! A body's comes as BVH, or in a scene file whose skeleton moves — the FBX
//! files the movement libraries give, a glTF, another `.kreate`. A face's
//! comes as a table, a column for each of the fifty-two expressions phones
//! tell of a face and a line for each moment: what face capture on a phone
//! writes, and what Kreate writes of a voice.

use std::path::Path;

use kreate_scene::animation::apply_to_pose;
use kreate_scene::armature::posed;
use kreate_scene::document::{Document, ObjectId};
use kreate_scene::retarget::{recorded, Motion};

/// Reads the movement in the file at `path`.
pub fn read_motion(path: &Path) -> Result<Motion, String> {
    let ending = path.extension().unwrap_or_default().to_string_lossy();
    if ending.eq_ignore_ascii_case("bvh") {
        let bytes = std::fs::read(path).map_err(|e| format!("cannot read: {e}"))?;
        return crate::bvh::parse_bvh(&String::from_utf8_lossy(&bytes));
    }
    let doc = crate::scene_file::take(path)?;
    // The skeleton that moves the longest, if there are several.
    doc.objects()
        .filter_map(|(id, _)| Some((doc.object(id)?.action?, id)))
        .filter(|(_, id)| doc.armature_of(*id).is_some())
        .max_by_key(|(action, _)| doc.action(*action).map(|a| a.key_frames().len()))
        .and_then(|(_, id)| motion_of(&doc, id))
        .ok_or_else(|| "there is no skeleton in it that moves".into())
}

/// The movement `object`, an armature, has in the document: its action's,
/// from its first key to its last.
pub fn motion_of(doc: &Document, object: ObjectId) -> Option<Motion> {
    let (_, armature) = doc.armature_of(object)?;
    let o = doc.object(object)?;
    let action = doc.action(o.action?)?;
    let keys = action.key_frames();
    let (first, last) = (keys.first()?.floor(), keys.last()?.ceil());
    // A hundred thousand frames are over an hour.
    if !(last > first && last - first < 1e5) {
        return None;
    }
    let mut pose = o.pose.clone();
    Some(recorded(
        armature,
        doc.playback.fps,
        first as i32,
        last as i32,
        |frame| {
            apply_to_pose(action, frame, &mut pose);
            posed(armature, &pose)
        },
    ))
}

/// A face's movement: how far each expression is turned up, moment by
/// moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FaceMotion {
    /// The expressions, as the file calls them.
    pub names: Vec<String>,
    /// The moments, from 0, each after the one before it.
    pub seconds: Vec<f64>,
    /// Expression by expression, moment after moment.
    pub values: Vec<f32>,
}

impl FaceMotion {
    /// How far expression `name` is up at `seconds`.
    pub fn at(&self, name: usize, seconds: f64) -> f64 {
        let n = self.names.len();
        let value = |i: usize| f64::from(self.values[i * n + name]);
        let after = self.seconds.partition_point(|s| *s <= seconds);
        match (after.checked_sub(1), after < self.seconds.len()) {
            (None, _) => value(0),
            (Some(before), false) => value(before),
            (Some(before), true) => {
                let (a, b) = (self.seconds[before], self.seconds[after]);
                let t = (seconds - a) / (b - a);
                value(before) * (1.0 - t) + value(after) * t
            }
        }
    }
}

/// `17:29:24:41.6`, hours, minutes, seconds and frames.
fn timecode(text: &str) -> Option<[f64; 4]> {
    let mut parts = text.split([':', ';']).map(|n| n.trim().parse::<f64>().ok());
    let mut next = || parts.next().flatten().filter(|n| n.is_finite());
    Some([next()?, next()?, next()?, next()?])
}

/// Reads a face's movement: a comma between the columns, their names in the
/// first line. A column `seconds`, or `Timecode`, says when; without either a
/// line is a sixtieth of a second.
pub fn parse_face_motion(text: &str) -> Result<FaceMotion, String> {
    const SIXTIETH: f64 = 1.0 / 60.0;
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty());
    let (_, head) = lines.next().ok_or("it is empty")?;
    let cells = |line: &str| -> Vec<String> {
        line.split(',')
            .map(|cell| cell.trim().trim_matches('"').to_string())
            .collect()
    };
    let head = cells(head);
    let column = |names: &[&str]| {
        head.iter()
            .position(|h| names.iter().any(|name| h.eq_ignore_ascii_case(name)))
    };
    let seconds = column(&["seconds", "time"]);
    let code = column(&["timecode"]);
    let kept: Vec<usize> = (0..head.len())
        .filter(|i| Some(*i) != seconds && Some(*i) != code)
        .filter(|i| !head[*i].is_empty() && !head[*i].eq_ignore_ascii_case("BlendShapeCount"))
        .collect();
    let mut face = FaceMotion {
        names: kept.iter().map(|i| head[*i].clone()).collect(),
        ..FaceMotion::default()
    };
    let mut codes: Vec<[f64; 4]> = Vec::new();
    for (at, line) in lines {
        let cells = cells(line);
        let number = |i: usize| -> Result<f64, String> {
            let cell = cells.get(i).map_or("", String::as_str);
            let number = cell.parse::<f64>().ok().filter(|n| n.is_finite());
            number.ok_or_else(|| format!("line {}: {cell:?} is no number", at + 1))
        };
        if let Some(i) = seconds {
            face.seconds.push(number(i)?);
        } else if let Some(code) = code.and_then(|i| timecode(cells.get(i)?)) {
            codes.push(code);
        }
        for i in &kept {
            face.values.push(number(*i)? as f32);
        }
    }
    let count = face.values.len() / face.names.len().max(1);
    if count == 0 {
        return Err("it has no line of numbers under its names".into());
    }
    if seconds.is_none() {
        face.seconds = if codes.len() == count {
            // Whether there are thirty frames in a second or sixty is only
            // told by how far they are counted.
            let most = codes.iter().map(|c| c[3]).fold(0.0, f64::max);
            let fps = if most >= 30.0 { 60.0 } else { 30.0 };
            codes
                .iter()
                .map(|[h, m, s, f]| h * 3600.0 + m * 60.0 + s + f / fps)
                .collect()
        } else {
            (0..count).map(|i| i as f64 * SIXTIETH).collect()
        };
    }
    // From 0, and always on: two lines of one moment would be divided by.
    let first = face.seconds[0];
    let mut before = -SIXTIETH;
    for moment in &mut face.seconds {
        *moment -= first;
        if *moment <= before {
            *moment = before + 1e-3;
        }
        before = *moment;
    }
    Ok(face)
}

/// Writes a face's movement as [`parse_face_motion`] reads it.
pub fn write_face_motion(face: &FaceMotion) -> String {
    use std::fmt::Write;
    let mut text = format!("seconds,{}\n", face.names.join(","));
    let lines = face.values.chunks_exact(face.names.len().max(1));
    for (seconds, values) in face.seconds.iter().zip(lines) {
        let _ = write!(text, "{seconds:.4}");
        for value in values {
            let _ = write!(text, ",{value:.4}");
        }
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phones_table_is_read_by_its_timecode() {
        let text = "Timecode,BlendShapeCount,EyeBlinkLeft,JawOpen,HeadYaw\n\
                    17:29:24:41.5,61,0.1,0.5,-0.2\n\
                    17:29:24:42.5,61,0.2,0.7,-0.2\n\
                    17:29:24:44.5,61,0.4,0.1,-0.2\n";
        let face = parse_face_motion(text).unwrap();
        assert_eq!(face.names, ["EyeBlinkLeft", "JawOpen", "HeadYaw"]);
        assert!((face.seconds[2] - 3.0 / 60.0).abs() < 1e-9);
        assert!((face.at(1, 1.0 / 60.0) - 0.7).abs() < 1e-6);
        // Half way over the frame the phone left out.
        assert!((face.at(1, 2.0 / 60.0) - 0.4).abs() < 1e-6);
        assert!((face.at(1, 9.0) - 0.1).abs() < 1e-6);
        assert!((face.at(1, -1.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn what_is_written_is_read() {
        let face = FaceMotion {
            names: vec!["jawOpen".into(), "mouthClose".into()],
            seconds: vec![0.0, 0.5, 0.6],
            values: vec![0.0, 1.0, 0.25, 0.5, 1.0, 0.0],
        };
        assert_eq!(parse_face_motion(&write_face_motion(&face)).unwrap(), face);
    }

    #[test]
    fn a_table_that_is_none_is_said() {
        assert!(parse_face_motion("").is_err());
        assert!(parse_face_motion("a,b\n").is_err());
        let why = parse_face_motion("jawOpen\n0.5\nwide\n").unwrap_err();
        assert!(why.contains("line 3"), "{why}");
        // Two lines of one moment, and one that goes back.
        let face = parse_face_motion("seconds,jawOpen\n1,0\n1,1\n0.5,0\n").unwrap();
        assert!(face.seconds.windows(2).all(|w| w[0] < w[1]));
    }
}
