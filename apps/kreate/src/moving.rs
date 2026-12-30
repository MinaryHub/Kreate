//! What the Make Motion window asks of the application: a file, the making,
//! and what is made put on whom it was made for.

use super::*;
use kreate::make_motion::{Said, Slot};
use kreate::movement::{self, Event, Made, Order};

impl App {
    pub(super) fn pick_motion_file(&mut self, slot: u32) {
        let Some(slot) = Slot::of(slot) else {
            return;
        };
        let (name, kinds): (&str, &[&str]) = match slot {
            Slot::Movement => (
                "Motion",
                &[
                    "bvh", "fbx", "glb", "gltf", "dae", "usd", "usda", "usdc", "usdz", "kreate",
                ],
            ),
            Slot::Voice => ("Speech", &movement::SOUNDS),
            Slot::Table => ("Face motion", &["csv"]),
        };
        let title = self.ui.catalog.get("op-anim-make-motion");
        let picked = rfd::FileDialog::new()
            .add_filter(name, kinds)
            .set_title(title)
            .pick_file();
        if picked.is_some() {
            self.ui.make_motion.files[slot as usize] = picked;
            self.ui.make_motion.said = Said::Nothing;
        }
        self.redraw.set(RedrawReason::UI);
    }

    /// Begins what the window describes; a movement that is in a file already
    /// is put on at once.
    pub(super) fn make_motion(&mut self) {
        let active = self.doc.selection.active;
        let Some(whom) = active.and_then(|id| self.doc.object_uid(id)) else {
            return;
        };
        self.made_for = Some((whom, self.doc.playback.frame.round()));
        let window = &self.ui.make_motion;
        self.made_from = None;
        if let Some(order) = window.order() {
            if let Order::Voice { sound, .. } = &order {
                self.made_from = window.with_sound.then(|| sound.clone());
            }
            self.begin_making(order);
            return;
        }
        let made = if window.face {
            window.file(Slot::Table).map(|p| Made::Face(p.into()))
        } else {
            window.file(Slot::Movement).map(|p| Made::Body(p.into()))
        };
        if let Some(made) = made {
            self.put_on(made);
        }
    }

    fn begin_making(&mut self, order: Order) {
        self.ui.make_motion.said = Said::Going(String::new());
        self.maker.start(order);
        self.redraw.set(RedrawReason::UI);
    }

    pub(super) fn stop_motion(&mut self) {
        self.maker.stop();
        self.ui.make_motion.said = Said::Nothing;
        self.ui.make_motion.look();
        self.redraw.set(RedrawReason::UI);
    }

    pub(super) fn install_voice(&mut self) {
        self.begin_making(Order::Install);
    }

    pub(super) fn remove_voice(&mut self) {
        let removed = movement::kit_folder().map(|dir| movement::remove(&dir));
        self.ui.make_motion.said = match removed {
            Some(Err(why)) => Said::Wrong(why),
            _ => Said::Nothing,
        };
        self.ui.make_motion.look();
        self.redraw.set(RedrawReason::UI);
    }

    /// What the maker has to say, on the window; what it has made, put on.
    pub(super) fn serve_motion(&mut self) {
        for event in self.maker.poll() {
            match event {
                Event::Progress(said) => {
                    let (key, count) = said.split_once('|').unwrap_or((said.as_str(), ""));
                    let said = self.ui.catalog.get_args(key, &[("count", count)]);
                    self.ui.make_motion.said = Said::Going(said);
                }
                Event::Done(Ok(Made::Installed)) => {
                    self.ui.make_motion.look();
                    let said = self.ui.catalog.get("motion-installed");
                    self.ui.make_motion.said = Said::Done(said);
                }
                Event::Done(Ok(made)) => self.put_on(made),
                Event::Done(Err(why)) => {
                    // It may be closed by now.
                    if !self.ui.make_motion.open {
                        self.status(&why);
                    }
                    self.ui.make_motion.look();
                    self.ui.make_motion.said = Said::Wrong(why);
                }
            }
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            self.redraw.set(RedrawReason::UI);
        }
    }

    /// Puts a movement on whom it was made for, who may no longer be the
    /// active object: that was a minute ago.
    fn put_on(&mut self, made: Made) {
        let (op, path) = match made {
            Made::Body(path) => ("anim.motion", path),
            Made::Face(path) => ("anim.face_motion", path),
            Made::Installed => return,
        };
        let path = path.display().to_string();
        let found = self
            .made_for
            .take()
            .and_then(|(whom, start)| Some((self.doc.object_by_uid(whom)?, start)));
        let Some((whom, start)) = found else {
            let gone = self
                .ui
                .catalog
                .get_args("motion-gone", &[("path", path.as_str())]);
            self.status(&gone);
            self.ui.make_motion.said = Said::Wrong(gone);
            return;
        };
        if self.doc.selection.active != Some(whom) {
            self.doc.selection.clear();
            self.doc.selection.add(whom);
        }
        let mut params = PropertyMap::new();
        params.set("path", PropertyValue::Text(path));
        params.set("start", PropertyValue::Float(start));
        if op == "anim.motion" {
            params.set("place", PropertyValue::Enum(self.ui.make_motion.place));
            params.set("blend", PropertyValue::Float(self.ui.make_motion.blend));
        }
        let before = self.history.last().map(|step| step.serial());
        self.run_op(op, params);
        let done = self.history.last().map(|step| step.serial()) != before;
        let said = self.ui.status.clone().unwrap_or_default();
        if let Some(recording) = self.made_from.take().filter(|_| done) {
            self.lay_under(&recording, start);
        }
        self.ui.make_motion.said = if done {
            Said::Done(said)
        } else {
            Said::Wrong(said)
        };
    }

    /// Puts a recording on the timeline from `start` on, unless it is there
    /// from the time before: a face is often made again in another mood.
    fn lay_under(&mut self, recording: &std::path::Path, start: f64) {
        let there = std::fs::read(recording).is_ok_and(|data| {
            let mut sounds = self.doc.sounds.iter();
            sounds.any(|s| s.start == start && *s.data == data)
        });
        if there {
            return;
        }
        let path = recording.display().to_string();
        let mut params = PropertyMap::new();
        params.set("path", PropertyValue::Text(path));
        params.set("frame", PropertyValue::Float(start));
        self.run_op("sound.add", params);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn an_app_with_people(n: usize) -> App {
        let mut registry = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut registry);
        let mut app = App::empty(Document::new(), "en-US", registry);
        for _ in 0..n {
            app.run_op("object.add_human", PropertyMap::new());
        }
        app.ui.make_motion.open = true;
        app
    }

    fn written(name: &str, text: &str) -> PathBuf {
        let name = format!("kreate-moving-{}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    /// Who stands with the arms out and turns its right one for a second.
    fn a_movement() -> String {
        let joints = [
            ("Hips", 0, "0 95 0"),
            ("Spine", 1, "0 12 0"),
            ("Head", 2, "0 50 0"),
            ("RightArm", 2, "-16 40 0"),
            ("RightForeArm", 3, "-27 0 0"),
            ("RightHand", 4, "-25 0 0"),
            ("LeftUpLeg", 1, "9 -3 0"),
            ("LeftLeg", 2, "0 -42 0"),
            ("LeftFoot", 3, "0 -42 0"),
            ("RightUpLeg", 1, "-9 -3 0"),
            ("RightLeg", 2, "0 -42 0"),
            ("RightFoot", 3, "0 -42 0"),
        ];
        let mut text = String::from("HIERARCHY\n");
        for (i, (joint, depth, at)) in joints.iter().enumerate() {
            let (word, places) = match depth {
                0 => ("ROOT", "6 Xposition Yposition Zposition"),
                _ => ("JOINT", "3"),
            };
            text += &format!(
                "{word} {joint}\n{{\nOFFSET {at}\nCHANNELS {places} Zrotation Xrotation Yrotation\n"
            );
            let next = joints.get(i + 1).map_or(0, |(_, depth, _)| *depth);
            text += &"}\n".repeat((depth + 1_usize).saturating_sub(next));
        }
        text += "MOTION\nFrames: 31\nFrame Time: 0.0333333\n";
        for frame in 0..31 {
            text += "0 95 0";
            for (joint, ..) in joints {
                let turn = if joint == "RightArm" { frame * 2 } else { 0 };
                text += &format!(" {turn} 0 0");
            }
            text += "\n";
        }
        text
    }

    fn ask(app: &mut App, command: Command) {
        app.ui.queue.push(command);
        app.drain_ui_commands();
    }

    #[test]
    fn a_file_is_put_on_at_once_and_is_one_step_to_undo() {
        let mut app = an_app_with_people(1);
        let path = written("body.bvh", &a_movement());
        app.doc.playback.frame = 10.0;
        app.ui.make_motion.from_file[0] = true;
        app.ui.make_motion.files[Slot::Movement as usize] = Some(path.clone());
        let steps = app.history.cursor();
        ask(&mut app, Command::MakeMotion);
        let said = app.ui.make_motion.said.clone();
        assert!(
            matches!(&said, Said::Done(s) if s.contains("frame 10")),
            "{said:?}"
        );
        assert_eq!(app.history.cursor(), steps + 1);
        let moves = |app: &App| app.doc.objects().any(|(_, o)| o.action.is_some());
        assert!(moves(&app));
        app.undo();
        assert!(!moves(&app));

        // One that is no movement: why, in the window.
        std::fs::write(&path, "HIERARCHY\n").unwrap();
        ask(&mut app, Command::MakeMotion);
        std::fs::remove_file(&path).unwrap();
        let said = app.ui.make_motion.said.clone();
        assert!(matches!(said, Said::Wrong(_)), "{said:?}");
    }

    #[test]
    fn what_was_made_goes_to_whom_it_was_made_for() {
        let mut app = an_app_with_people(2);
        let table = "seconds,jawOpen\n0,0\n0.5,1\n1,0\n";
        let path = written("face.csv", table);
        let whom = app.doc.selection.active.unwrap();
        let other = app.doc.objects().map(|(id, _)| id).find(|id| *id != whom);
        app.made_for = app.doc.object_uid(whom).map(|uid| (uid, 1.0));
        // While it was being made another was selected.
        app.doc.selection.clear();
        app.doc.selection.add(other.unwrap());
        app.put_on(Made::Face(path.clone()));
        let said = app.ui.make_motion.said.clone();
        assert!(matches!(said, Said::Done(_)), "{said:?}");
        let moved = app
            .doc
            .objects()
            .filter(|(_, o)| o.action.is_some())
            .map(|(id, _)| id);
        assert_eq!(moved.collect::<Vec<_>>(), [whom]);

        // The voice it was made from is laid under it, once.
        assert!(app.doc.sounds.is_empty());
        let mut wav = b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
        wav.extend(8_000_u32.to_le_bytes());
        wav.extend(16_000_u32.to_le_bytes());
        wav.extend(b"\x02\0\x10\0data\x08\0\0\0\0\0\x01\0\x02\0\x03\0");
        let voice = std::env::temp_dir().join(format!("kreate-line-{}.wav", std::process::id()));
        std::fs::write(&voice, wav).unwrap();
        for _ in 0..2 {
            app.made_for = app.doc.object_uid(whom).map(|uid| (uid, 5.0));
            app.made_from = Some(voice.clone());
            app.put_on(Made::Face(path.clone()));
        }
        std::fs::remove_file(&voice).unwrap();
        let starts = app.doc.sounds.iter().map(|s| s.start);
        assert_eq!(starts.collect::<Vec<_>>(), [5.0]);

        // And one that is gone gets nothing; where the file is, is said.
        app.made_for = app.doc.object_uid(whom).map(|uid| (uid, 1.0));
        app.run_op("object.delete", PropertyMap::new());
        app.put_on(Made::Face(path.clone()));
        std::fs::remove_file(&path).unwrap();
        let said = app.ui.make_motion.said.clone();
        assert!(
            matches!(&said, Said::Wrong(s) if s.contains("face.csv")),
            "{said:?}"
        );
    }
}
