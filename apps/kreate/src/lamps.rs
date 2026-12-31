//! The scene's lamps, all together, as the renderer is told of them.
//!
//! [`crate::scenelights`] turns one lamp into the renderer's terms. What is
//! here needs all of them at once: which objects each lamp leaves alone, which
//! picture is in whose beam, which channel of the mixer each one's light goes
//! to, and which panel of the path tracer's is which lamp's.

use std::collections::HashMap;

use kreate_render::lights::{PlacedLight, Slide, CLASSES, EVERY_CLASS};
use kreate_render::pathtrace::{MIXER_CHANNELS, MIXER_OTHERS};
use kreate_render::viewport::Viewport;
use kreate_scene::document::{ImageId, ObjectData};
use kreate_scene::light::{Fog, LightLinks};
use kreate_scene::{Document, LightKind, ObjectId};

use crate::relight::{Channel, Source};
use crate::scenelights::{self, AreaPanel, Preview};

/// Which of the lamps a view shows alone, to see what each one does. A way to
/// look at the scene and not a part of it: no render is made so.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Solo {
    pub lamps: Vec<ObjectId>,
    /// What is round the scene.
    pub world: bool,
}

impl Solo {
    /// Whether anything is shown alone at all.
    pub fn any(&self) -> bool {
        self.world || !self.lamps.is_empty()
    }

    pub fn shows(&self, lamp: ObjectId) -> bool {
        !self.any() || self.lamps.contains(&lamp)
    }

    pub fn shows_world(&self) -> bool {
        !self.any() || self.world
    }

    /// Shows a lamp alone, or not any more; `along` with those that are.
    pub fn turn(&mut self, lamp: ObjectId, along: bool) {
        match self.lamps.iter().position(|l| *l == lamp) {
            Some(at) if along || (self.lamps.len() == 1 && !self.world) => {
                self.lamps.remove(at);
            }
            _ if along => self.lamps.push(lamp),
            _ => {
                *self = Self {
                    lamps: vec![lamp],
                    world: false,
                }
            }
        }
    }

    /// The same for the world.
    pub fn turn_world(&mut self, along: bool) {
        match (self.world, along) {
            (true, true) => self.world = false,
            (true, false) if self.lamps.is_empty() => self.world = false,
            (_, true) => self.world = true,
            (_, false) => {
                *self = Self {
                    lamps: Vec::new(),
                    world: true,
                }
            }
        }
    }

    /// Forgets the lamps that are gone, so that nobody is left in the dark by
    /// one.
    pub fn keep_to(&mut self, doc: &Document) {
        self.lamps.retain(|id| {
            doc.object(*id)
                .is_some_and(|o| matches!(o.data, ObjectData::Light(_)))
        });
    }
}

/// The lamps of a scene, or of a view's own light.
#[derive(Default)]
pub struct Lamps {
    pub lights: Vec<PlacedLight>,
    /// The object each of them is, in the same order. None for a view's own.
    pub objects: Vec<ObjectId>,
    /// The panels among them, for the path tracer.
    pub panels: Vec<AreaPanel>,
    /// The mixer's channels that the lamps' light goes to.
    pub channels: Vec<Channel>,
    /// What each object that some lamp treats in its own way is of: see
    /// [`PlacedLight::lit`]. Any other is of class nought.
    classes: HashMap<ObjectId, u32>,
    /// The pictures in the beams, and whether each keeps its shape.
    pictures: Vec<(ImageId, bool)>,
    fog: Option<kreate_render::fog::Fog>,
}

impl Lamps {
    /// The document's, each shining everywhere; those that `solo` leaves.
    pub fn of(doc: &Document, solo: &Solo) -> Self {
        let mut all = Self {
            fog: fog_of(doc),
            ..Self::default()
        };
        let mut links: Vec<LightLinks> = Vec::new();
        for (id, light, world) in doc.lit_by() {
            if !solo.shows(id) {
                continue;
            }
            let number = all.lights.len() as u32;
            let mut placed = scenelights::place(light, &world);
            placed.picture = all.slide(doc, light, &world);
            if let Some(mut panel) = scenelights::panel_at(light, &world) {
                panel.lamp.light = Some(number);
                all.panels.push(panel);
            }
            all.lights.push(placed);
            all.objects.push(id);
            links.push(
                doc.object(id)
                    .map_or_else(Default::default, |o| o.light_links.clone()),
            );
        }
        all.link(doc, &links);
        all.mix(doc);
        all
    }

    /// The document's, each only as far as it is worth it: what a view is
    /// drawn with, looking at `subject`.
    pub fn culled(doc: &Document, solo: &Solo, subject: kreate_math::DVec3) -> Self {
        let mut all = Self::of(doc, solo);
        scenelights::cull(doc, subject, &mut all.lights);
        all
    }

    /// A view's own light.
    pub fn of_preview(preview: &Preview) -> Self {
        Self {
            lights: preview.lights.clone(),
            ..Self::default()
        }
    }

    /// What an object is of, for the lamps that tell objects apart.
    pub fn class_of(&self, object: ObjectId) -> u32 {
        self.classes.get(&object).copied().unwrap_or(0)
    }

    /// Hands them over, each view with the eye it is seen from.
    pub fn hand_to<'v>(
        &self,
        doc: &Document,
        views: impl Iterator<Item = (&'v mut Viewport, kreate_math::DVec3)>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) {
        let serial = self.pictures_serial(doc);
        // Read once however many views want them, and only when one does.
        type Read = (u32, u32, Vec<u8>, bool);
        let mut read: Option<Vec<Read>> = None;
        for (view, eye) in views {
            if view.light_pictures_serial() != serial {
                let read = read.get_or_insert_with(|| {
                    let of = |&(id, keeps): &(ImageId, bool)| match doc.image(id) {
                        Some(i) => {
                            let pixels = crate::environment::pixels_of(i);
                            (i.width(), i.height(), pixels, keeps)
                        }
                        None => (1, 1, vec![0; 8], keeps),
                    };
                    self.pictures.iter().map(of).collect()
                });
                let pictures: Vec<_> = read
                    .iter()
                    .map(|(width, height, pixels, keeps)| {
                        kreate_render::light_pictures::SlidePicture {
                            width: *width,
                            height: *height,
                            pixels,
                            keeps_shape: *keeps,
                        }
                    })
                    .collect();
                view.set_light_pictures(device, queue, serial, &pictures);
            }
            view.set_fog(device, self.fog);
            view.set_lights(device, queue, eye, &self.lights);
        }
    }

    /// A number for the pictures as they are; nought for none.
    fn pictures_serial(&self, doc: &Document) -> u64 {
        use std::hash::{Hash, Hasher};
        if self.pictures.is_empty() {
            return 0;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for (id, keeps) in &self.pictures {
            let image = doc.image(*id);
            image
                .map(|i| (i.uid, i.revision(), i.resident_tiles()))
                .hash(&mut h);
            image.map(|i| i.color_space.id()).hash(&mut h);
            keeps.hash(&mut h);
        }
        h.finish().max(1)
    }

    /// The picture in a lamp's beam, put among the others.
    fn slide(
        &mut self,
        doc: &Document,
        light: &kreate_scene::Light,
        world: &kreate_math::DAffine3,
    ) -> Option<Slide> {
        let image = light.picture.filter(|id| doc.image(*id).is_some())?;
        // Before a spot, a slide with black round it; on a panel, all of it.
        let keeps_shape = match light.kind {
            LightKind::Spot { .. } => true,
            LightKind::Area { .. } => false,
            _ => return None,
        };
        let want = (image, keeps_shape);
        let at = match self.pictures.iter().position(|p| *p == want) {
            Some(at) => at,
            None if self.pictures.len() < kreate_render::light_pictures::MOST => {
                self.pictures.push(want);
                self.pictures.len() - 1
            }
            None => return None,
        };
        Some(Slide {
            picture: at as u32,
            right: world.matrix3.x_axis.as_vec3(),
        })
    }

    /// Sorts the objects by what the lamps make of them, and tells the lamps.
    fn link(&mut self, doc: &Document, links: &[LightLinks]) {
        let told: Vec<(usize, &LightLinks)> = (links.iter().enumerate())
            .filter(|(_, l)| !l.is_all())
            .collect();
        if told.is_empty() {
            return;
        }
        // What the lamps make of a thing nobody names comes first: it is of
        // class nought, and so is what is not an object at all.
        let made_of = |uids: &[kreate_scene::Uid]| -> Vec<(bool, bool)> {
            (told.iter())
                .map(|(_, l)| {
                    let takes = |r: &kreate_scene::light::Reach| r.takes(uids.iter().copied());
                    (takes(&l.lit), takes(&l.shadowed))
                })
                .collect()
        };
        let mut kinds = vec![made_of(&[])];
        for (id, object) in doc.objects() {
            let mut uids = vec![object.uid];
            let mut above = object.parent;
            while let Some(parent) = above.and_then(|p| doc.object(p)) {
                uids.push(parent.uid);
                above = parent.parent;
            }
            let made = made_of(&uids);
            let class = match kinds.iter().position(|k| *k == made) {
                Some(at) => at,
                None if kinds.len() < CLASSES as usize => {
                    kinds.push(made);
                    kinds.len() - 1
                }
                // More ways than there are classes: the one most like it.
                None => {
                    let apart =
                        |k: &Vec<(bool, bool)>| k.iter().zip(&made).filter(|(a, b)| a != b).count();
                    (0..kinds.len())
                        .min_by_key(|at| apart(&kinds[*at]))
                        .unwrap_or(0)
                }
            };
            if class > 0 {
                self.classes.insert(id, class as u32);
            }
        }
        for (n, (lamp, _)) in told.iter().enumerate() {
            let (mut lit, mut shadowed) = (EVERY_CLASS, EVERY_CLASS);
            for (class, kind) in kinds.iter().enumerate() {
                let (l, s) = kind[n];
                if !l {
                    lit &= !(1 << class);
                }
                if !s {
                    shadowed &= !(1 << class);
                }
            }
            self.lights[*lamp].lit = lit;
            self.lights[*lamp].shadowed = shadowed;
        }
    }

    /// Gives each lamp its channel of the mixer: one for each group and one
    /// for each lamp that is in none, and the last for all that are left.
    fn mix(&mut self, doc: &Document) {
        let most = (MIXER_CHANNELS - MIXER_OTHERS) as usize;
        // By what each is told apart by: its group, or itself.
        let mut told: Vec<(Option<String>, ObjectId, Channel)> = Vec::new();
        let mut of = Vec::with_capacity(self.objects.len());
        for id in &self.objects {
            let Some(object) = doc.object(*id) else {
                of.push(0);
                continue;
            };
            let group = match object.data {
                ObjectData::Light(light) => doc.light(light).map(|l| l.group.trim().to_owned()),
                _ => None,
            };
            let group = group.filter(|g| !g.is_empty());
            let had = told.iter().position(|(g, i, _)| match (&group, g) {
                (Some(a), Some(b)) => a == b,
                (None, None) => i == id,
                _ => false,
            });
            of.push(had.unwrap_or_else(|| {
                let (who, name) = match &group {
                    Some(group) => (group.clone(), group.clone()),
                    None => (object.uid.raw().to_string(), object.name.clone()),
                };
                let source = Source::Lamps(vec![who]);
                told.push((group, *id, Channel { source, name }));
                told.len() - 1
            }));
        }
        let crowded = told.len() > most;
        for (light, at) in self.lights.iter_mut().zip(of) {
            light.channel = at.min(most - 1) as u32;
        }
        self.channels = told.into_iter().map(|(_, _, channel)| channel).collect();
        if crowded {
            let rest = self.channels.split_off(most - 1);
            let who = rest.into_iter().flat_map(|c| match c.source {
                Source::Lamps(who) => who,
                _ => Vec::new(),
            });
            self.channels.push(Channel {
                source: Source::Lamps(who.collect()),
                name: String::new(),
            });
        }
    }

    /// All of the mixer's channels, in the path tracer's order: what is round
    /// the scene, what glows in it, and the lamps'.
    pub fn mixer(&self) -> Vec<Channel> {
        let others = [Source::World, Source::Glow].map(|source| Channel {
            source,
            name: String::new(),
        });
        others.into_iter().chain(self.channels.clone()).collect()
    }
}

/// The active world's fog, in the renderer's terms.
fn fog_of(doc: &Document) -> Option<kreate_render::fog::Fog> {
    let fog = doc.world(doc.active_world()?)?.fog?;
    Some(fog_as(&fog))
}

fn fog_as(fog: &Fog) -> kreate_render::fog::Fog {
    kreate_render::fog::Fog {
        thickness: fog.thickness() as f32,
        height: fog.height.max(0.0) as f32,
        base: fog.base,
        // As thick everywhere it would swallow all of the sky, and the sun
        // with it: it ends where a haze would, not far over what is in it.
        top: match fog.height > 0.0 {
            true => 1e30,
            false => fog.base + 0.5 * fog.visibility,
        },
        color: fog.color.to_array(),
        ahead: fog.ahead as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_scene::light::Reach;
    use kreate_scene::{Light, Object};

    fn lamp(doc: &mut Document, name: &str, group: &str) -> ObjectId {
        let light = doc.add_light(Light {
            group: group.into(),
            ..Light::new(name)
        });
        doc.add_object(Object::new(name, ObjectData::Light(light)))
    }

    fn thing(doc: &mut Document, name: &str) -> ObjectId {
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
        doc.add_object(Object::new(name, ObjectData::Mesh(mesh)))
    }

    /// Whether a lamp lights an object, by the two numbers the renderer goes
    /// by.
    fn lights(all: &Lamps, lamp: usize, object: ObjectId) -> bool {
        all.lights[lamp].lit & (1 << all.class_of(object)) != 0
    }

    #[test]
    fn a_lamp_told_nothing_lights_everything() {
        let mut doc = Document::new();
        lamp(&mut doc, "Key", "");
        let cube = thing(&mut doc, "Cube");
        let all = Lamps::of(&doc, &Solo::default());
        assert_eq!(all.class_of(cube), 0);
        assert_eq!(all.lights[0].lit, EVERY_CLASS);
        assert_eq!(all.lights[0].shadowed, EVERY_CLASS);
    }

    #[test]
    fn a_lamp_lights_what_it_names_and_what_hangs_from_it() {
        let mut doc = Document::new();
        let key = lamp(&mut doc, "Key", "");
        let rim = lamp(&mut doc, "Rim", "");
        let (hero, wall) = (thing(&mut doc, "Hero"), thing(&mut doc, "Wall"));
        let hat = thing(&mut doc, "Hat");
        doc.set_parent(hat, Some(hero)).expect("a hat on a head");
        let uid = |doc: &Document, id| doc.object(id).unwrap().uid;
        let (h, w) = (uid(&doc, hero), uid(&doc, wall));
        // The rim is for the hero only, and the key for all but the wall.
        doc.object_mut(rim).unwrap().light_links.lit = Reach {
            only: true,
            objects: vec![h],
        };
        doc.object_mut(key).unwrap().light_links.lit = Reach {
            only: false,
            objects: vec![w],
        };
        doc.object_mut(key).unwrap().light_links.shadowed = Reach {
            only: false,
            objects: vec![h],
        };
        let all = Lamps::of(&doc, &Solo::default());
        let at = |id| all.objects.iter().position(|o| *o == id).unwrap();
        let (key, rim) = (at(key), at(rim));
        assert!(lights(&all, rim, hero) && lights(&all, rim, hat));
        assert!(!lights(&all, rim, wall));
        assert!(lights(&all, key, hero) && !lights(&all, key, wall));
        let throws = |o| all.lights[key].shadowed & (1 << all.class_of(o)) != 0;
        assert!(!throws(hero) && !throws(hat) && throws(wall));
        // What is no object — a floor under a backdrop — is of class nought:
        // the key lights it and the rim, which is for the hero, does not.
        assert_eq!(all.lights[key].lit & 1, 1);
        assert_eq!(all.lights[rim].lit & 1, 0);
    }

    #[test]
    fn more_ways_to_be_lit_than_there_are_classes_do_no_harm() {
        let mut doc = Document::new();
        for n in 0..40 {
            let light = lamp(&mut doc, &format!("Lamp {n}"), "");
            let cube = thing(&mut doc, &format!("Cube {n}"));
            let uid = doc.object(cube).unwrap().uid;
            doc.object_mut(light).unwrap().light_links.lit = Reach {
                only: true,
                objects: vec![uid],
            };
        }
        let all = Lamps::of(&doc, &Solo::default());
        for (id, _) in doc.objects() {
            assert!(all.class_of(id) < CLASSES);
        }
    }

    #[test]
    fn lamps_of_a_group_go_to_one_channel_and_the_last_takes_the_rest() {
        let mut doc = Document::new();
        lamp(&mut doc, "Key", "");
        lamp(&mut doc, "Left", "Ceiling");
        lamp(&mut doc, "Right", "Ceiling");
        let all = Lamps::of(&doc, &Solo::default());
        let names: Vec<&str> = all.channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Key", "Ceiling"]);
        let of: Vec<u32> = all.lights.iter().map(|l| l.channel).collect();
        assert_eq!(of, [0, 1, 1]);

        for n in 0..9 {
            lamp(&mut doc, &format!("Spot {n}"), "");
        }
        let all = Lamps::of(&doc, &Solo::default());
        let most = (MIXER_CHANNELS - MIXER_OTHERS) as usize;
        assert_eq!(all.channels.len(), most);
        let rest = &all.channels[most - 1];
        assert_eq!(rest.name, "", "the lamps that are left have no name");
        assert!(matches!(&rest.source, Source::Lamps(who) if who.len() > 1));
        assert!(all.lights.iter().all(|l| (l.channel as usize) < most));
    }

    #[test]
    fn a_lamp_shown_alone_is_the_only_one_there() {
        let mut doc = Document::new();
        let (a, b) = (lamp(&mut doc, "A", ""), lamp(&mut doc, "B", ""));
        let mut solo = Solo::default();
        assert_eq!(Lamps::of(&doc, &solo).objects, [a, b]);
        solo.turn(a, false);
        assert_eq!(Lamps::of(&doc, &solo).objects, [a]);
        assert!(!solo.shows_world());
        // Another instead, then the first along with it, then none.
        solo.turn(b, false);
        assert_eq!(Lamps::of(&doc, &solo).objects, [b]);
        solo.turn(a, true);
        assert_eq!(Lamps::of(&doc, &solo).objects, [a, b]);
        solo.turn(a, true);
        solo.turn(b, false);
        assert!(!solo.any());
        // The world alone, and one that is gone leaves nobody in the dark.
        solo.turn_world(false);
        assert!(Lamps::of(&doc, &solo).objects.is_empty());
        solo.turn_world(false);
        solo.turn(a, false);
        doc.remove_object(a);
        solo.keep_to(&doc);
        assert_eq!(Lamps::of(&doc, &solo).objects, [b]);
    }

    /// A panel's number is the number of its lamp among those handed over,
    /// whatever is left out before it.
    #[test]
    fn a_panel_knows_which_lamp_it_is() {
        let mut doc = Document::new();
        let bulb = lamp(&mut doc, "Bulb", "");
        let light = doc.add_light(Light::of_kind(
            "Panel",
            LightKind::Area {
                shape: kreate_scene::AreaShape::Disc { radius: 0.5 },
                spread: std::f64::consts::PI,
            },
        ));
        let panel = doc.add_object(Object::new("Panel", ObjectData::Light(light)));
        let all = Lamps::of(&doc, &Solo::default());
        let at = all.objects.iter().position(|o| *o == panel).unwrap();
        assert_eq!(all.panels[0].lamp.light, Some(at as u32));
        let mut solo = Solo::default();
        solo.turn(panel, false);
        let alone = Lamps::of(&doc, &solo);
        assert_eq!(alone.panels[0].lamp.light, Some(0));
        solo.turn(bulb, false);
        assert!(Lamps::of(&doc, &solo).panels.is_empty());
    }

    #[test]
    fn a_picture_two_lamps_share_is_handed_over_once_for_each_way_it_is_shown() {
        let mut doc = Document::new();
        let format = kreate_scene::image::PixelFormat::Rgba8;
        let image = doc.add_image(kreate_scene::image::Image::new("Slide", 8, 8, format));
        let spot = LightKind::Spot {
            radius: 0.05,
            cone_angle: 1.0,
            blend: 0.1,
        };
        let area = LightKind::Area {
            shape: kreate_scene::AreaShape::Disc { radius: 0.5 },
            spread: std::f64::consts::PI,
        };
        for (n, kind) in [spot, spot, area, LightKind::SUN].into_iter().enumerate() {
            let light = doc.add_light(Light {
                picture: Some(image),
                ..Light::of_kind(format!("Lamp {n}"), kind)
            });
            doc.add_object(Object::new(format!("Lamp {n}"), ObjectData::Light(light)));
        }
        let all = Lamps::of(&doc, &Solo::default());
        let of: Vec<_> = (all.lights.iter())
            .map(|l| l.picture.map(|p| p.picture))
            .collect();
        assert_eq!(of, [Some(0), Some(0), Some(1), None]);
        assert_eq!(all.pictures, [(image, true), (image, false)]);
        assert_ne!(all.pictures_serial(&doc), 0);
    }
}
