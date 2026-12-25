//! Which names the objects have, so that naming a new one is a lookup.
//!
//! Every new object is given a name no other has. Reading the whole scene to
//! find one is nothing for one object and everything for many: duplicating
//! five thousand parts compared twenty-five million names, for seconds.

use std::collections::HashMap;
use std::sync::Arc;

use kreate_mesh::arena::Arena;

use super::{Object, ObjectId};

/// `name` without the `.NNN` that made it one of several.
pub(super) fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, digits)) if digits.len() == 3 && digits.bytes().all(|b| b.is_ascii_digit()) => {
            stem
        }
        _ => name,
    }
}

/// The names in use, read from the objects the first time one is asked for.
///
/// Kept right by being told **which** objects may have changed, rather than
/// what became of them: an object is written through a plain `&mut`, and a
/// rename is one of the things that can happen there. Those are looked at
/// again the next time a name is wanted.
#[derive(Debug, Default)]
pub(super) struct ObjectNames {
    /// Whether the rest is filled in.
    ready: bool,
    of: HashMap<ObjectId, String>,
    /// How many have each name. A file may hold two of the same.
    uses: HashMap<String, usize>,
    /// For a stem, a number below which every `stem.NNN` is taken.
    from: HashMap<String, usize>,
    changed: Vec<ObjectId>,
}

/// A copy of the document is an undo step, which names nothing: it starts
/// without, and reads the names if it is ever asked.
impl Clone for ObjectNames {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl ObjectNames {
    /// This object was added, removed, or may have been renamed.
    pub(super) fn changed(&mut self, id: ObjectId) {
        if !self.ready || self.changed.last() == Some(&id) {
            return;
        }
        // Playback writes every object at every frame. Past a point, reading
        // the scene again is the shorter work.
        if self.changed.len() > self.of.len() + 64 {
            *self = Self::default();
            return;
        }
        self.changed.push(id);
    }

    /// `name`, or the first `name.NNN` that none of `objects` has.
    pub(super) fn free(&mut self, objects: &Arena<ObjectId, Arc<Object>>, name: &str) -> String {
        self.refresh(objects);
        if name.is_empty() || !self.uses.contains_key(name) {
            return name.to_string();
        }
        let stem = stem(name);
        let mut i = self.from.get(stem).copied().unwrap_or(1);
        loop {
            let candidate = format!("{stem}.{i:03}");
            if !self.uses.contains_key(&candidate) {
                self.from.insert(stem.to_string(), i);
                return candidate;
            }
            i += 1;
        }
    }

    fn refresh(&mut self, objects: &Arena<ObjectId, Arc<Object>>) {
        if !self.ready {
            *self = Self::default();
            self.ready = true;
            for (id, o) in objects.iter() {
                self.take(id, &o.name);
            }
            return;
        }
        for id in std::mem::take(&mut self.changed) {
            let now = objects.get(id).map(|o| o.name.as_str());
            if self.of.get(&id).map(String::as_str) == now {
                continue;
            }
            if let Some(old) = self.of.remove(&id) {
                if let Some(n) = self.uses.get_mut(&old) {
                    *n -= 1;
                    if *n == 0 {
                        self.uses.remove(&old);
                        // A number below the mark may be free again.
                        self.from.remove(stem(&old));
                    }
                }
            }
            if let Some(name) = now {
                self.take(id, name);
            }
        }
    }

    fn take(&mut self, id: ObjectId, name: &str) {
        self.of.insert(id, name.to_string());
        *self.uses.entry(name.to_string()).or_insert(0) += 1;
    }
}

#[cfg(test)]
mod tests {
    use crate::document::{Object, ObjectData};
    use crate::Document;

    /// The index gives the name a look through the scene would, whatever
    /// happened in between.
    #[test]
    fn a_new_name_is_the_one_a_look_through_the_scene_finds() {
        let mut doc = Document::new();
        let mut ids = Vec::new();
        // A small generator: the same run every time.
        let mut seed = 7u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize % n
        };
        let names = ["Cube", "Cube.002", "Cube.001.001", "Lamp", "Lamp.010", ""];
        for step in 0..600 {
            let name = names[next(names.len())];
            match next(6) {
                0 if !ids.is_empty() => {
                    let id = ids.swap_remove(next(ids.len()));
                    doc.remove_object(id);
                }
                1 if !ids.is_empty() => {
                    let id = ids[next(ids.len())];
                    doc.object_mut(id).unwrap().name = name.to_string();
                }
                2 if ids.len() > 4 => {
                    let gone = [ids.swap_remove(1), ids.swap_remove(2)];
                    doc.remove_objects(&gone);
                }
                3 => doc = doc.clone(),
                _ => {
                    let wanted = doc.unique_object_name(name);
                    let id = doc.add_object(Object::new(name, ObjectData::Empty));
                    assert_eq!(doc.object(id).unwrap().name, wanted, "step {step}");
                    ids.push(id);
                }
            }
        }
    }

    /// Removing many at once leaves what removing them one by one does.
    #[test]
    fn removing_many_leaves_the_same_scene_as_one_at_a_time() {
        use kreate_math::{DQuat, DVec3};
        let mut doc = Document::new();
        let ids: Vec<_> = (0..9)
            .map(|i| {
                let id = doc.add_object(Object::new(format!("O{i}"), ObjectData::Empty));
                let o = doc.object_mut(id).unwrap();
                o.transform.translation = DVec3::new(i as f64, 1.0, -0.5 * i as f64);
                o.transform.rotation = DQuat::from_rotation_z(0.3 * i as f64);
                id
            })
            .collect();
        // A chain 0-1-2-3-4-5, with 6 and 7 under 2, and 8 on its own.
        for (c, p) in [(1, 0), (2, 1), (3, 2), (4, 3), (5, 4), (6, 2), (7, 2)] {
            doc.set_parent(ids[c], Some(ids[p])).unwrap();
        }
        doc.scene_camera = Some(ids[2]);
        doc.selection.add_all(ids.iter().copied());
        for gone in [vec![1, 2, 4], vec![0, 1, 8], vec![0], vec![5, 6, 3]] {
            let gone: Vec<_> = gone.into_iter().map(|i| ids[i]).collect();
            let mut one = doc.clone();
            for id in &gone {
                one.remove_object(*id);
            }
            let mut many = doc.clone();
            many.remove_objects(&gone);
            assert_eq!(one.object_count(), many.object_count());
            assert_eq!(one.scene_camera, many.scene_camera);
            assert_eq!(one.selection.objects, many.selection.objects);
            assert_eq!(one.selection.active, many.selection.active);
            for (id, o) in one.objects() {
                assert_eq!(o.parent, many.object(id).unwrap().parent);
                let at = (one.world_transform(id), many.world_transform(id));
                assert!(at.0.abs_diff_eq(at.1, 1e-9), "{}: {at:?}", o.name);
                assert!(at.0.abs_diff_eq(doc.world_transform(id), 1e-9));
            }
        }
    }
}
