//! My Materials, and the ones of the library with a star: what the Materials
//! window has in every document.
//!
//! The materials are a document of their own, `materials.kreate` in the
//! settings folder, with the pictures they use, so one of them is all that it
//! was in the document it was kept from. The stars are the library's ids, a
//! line each.

use std::collections::BTreeSet;
use std::path::PathBuf;

use kreate_scene::{Document, MaterialId};

#[derive(Default)]
pub struct Shelf {
    /// The user's own materials, and nothing else.
    pub doc: Document,
    /// Library ids.
    pub stars: BTreeSet<String>,
    /// Where they are kept; `None` keeps them nowhere.
    folder: Option<PathBuf>,
}

const MATERIALS: &str = "materials.kreate";
const STARS: &str = "material-favorites.txt";

impl Shelf {
    /// What `folder` has of them. A file that cannot be read is put aside
    /// under another name, so that keeping the next material does not write
    /// over it.
    pub fn load(folder: Option<PathBuf>) -> Self {
        let mut out = Self {
            folder,
            ..Self::default()
        };
        let Some(folder) = &out.folder else {
            return out;
        };
        if let Ok(text) = std::fs::read_to_string(folder.join(STARS)) {
            let ids = text.lines().map(str::trim).filter(|l| !l.is_empty());
            out.stars = ids.map(str::to_string).collect();
        }
        let path = folder.join(MATERIALS);
        if let Ok(bytes) = std::fs::read(&path) {
            match kreate_io::container::read(std::io::Cursor::new(bytes)) {
                Ok(loaded) => out.doc = loaded.document,
                Err(_) => {
                    let _ = std::fs::rename(&path, folder.join("materials-unreadable.kreate"));
                }
            }
        }
        out
    }

    fn save(&self) -> Result<(), String> {
        let Some(folder) = &self.folder else {
            return Ok(());
        };
        let manifest = kreate_io::container::Manifest::default();
        let bytes =
            kreate_io::container::write(&self.doc, &manifest, &[]).map_err(|e| e.to_string())?;
        crate::prefs::write_bytes_atomic(&folder.join(MATERIALS), &bytes).map_err(|e| e.to_string())
    }

    /// Keeps a material of `from`'s, in place of one kept before that has its
    /// name.
    pub fn keep(&mut self, from: &Document, id: MaterialId) -> Result<(), String> {
        let name = from
            .material(id)
            .map(|m| m.name.clone())
            .unwrap_or_default();
        let was = self.doc.materials().find(|(_, m)| m.name == name);
        let was = was.map(|(id, _)| id);
        let now = self.doc.bring_material(from, id);
        if let Some(was) = was.filter(|was| Some(*was) != now) {
            self.doc.remove_material(was);
            self.doc.purge_images();
        }
        self.save()
    }

    pub fn forget(&mut self, id: MaterialId) -> Result<(), String> {
        self.doc.remove_material(id);
        self.doc.purge_images();
        self.save()
    }

    /// Gives a material of the library its star, or takes it back.
    pub fn star(&mut self, id: &str, on: bool) -> Result<(), String> {
        match on {
            true => self.stars.insert(id.to_string()),
            false => self.stars.remove(id),
        };
        let Some(folder) = &self.folder else {
            return Ok(());
        };
        let text: String = self.stars.iter().map(|id| format!("{id}\n")).collect();
        crate::prefs::write_atomic(&folder.join(STARS), &text).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_scene::{Image, Material, PixelFormat};

    fn folder(name: &str) -> PathBuf {
        let at = std::env::temp_dir().join(format!("kreate-shelf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        at
    }

    fn names(shelf: &Shelf) -> Vec<String> {
        let mut names: Vec<_> = shelf.doc.materials().map(|(_, m)| m.name.clone()).collect();
        names.sort();
        names
    }

    #[test]
    fn what_is_kept_is_there_the_next_time() {
        let at = folder("kept");
        let mut doc = Document::new();
        let image = doc.add_image(Image::new("Planks", 4, 4, PixelFormat::Rgba8));
        let floor = doc.add_material(Material {
            name: "Floor".into(),
            base_color_image: Some(image),
            ..Default::default()
        });
        let oak = kreate_scene::material_library::find("oak")
            .unwrap()
            .material("My Oak");
        let oak = doc.add_material(oak);
        let mut shelf = Shelf::load(Some(at.clone()));
        shelf.keep(&doc, floor).unwrap();
        shelf.keep(&doc, oak).unwrap();
        shelf.star("brass", true).unwrap();
        shelf.star("gold", true).unwrap();
        shelf.star("gold", false).unwrap();

        // Changed and kept again, it is the one that is there.
        doc.material_mut(floor).unwrap().roughness = 0.1;
        shelf.keep(&doc, floor).unwrap();
        let again = Shelf::load(Some(at.clone()));
        assert_eq!(names(&again), ["Floor", "My Oak"]);
        assert_eq!(again.stars.iter().collect::<Vec<_>>(), ["brass"]);
        let (id, kept) = again
            .doc
            .materials()
            .find(|(_, m)| m.name == "Floor")
            .unwrap();
        assert_eq!(kept.roughness, 0.1);
        assert!(again.doc.image(kept.base_color_image.unwrap()).is_some());
        assert_eq!(again.doc.images().count(), 1);

        let mut again = again;
        again.forget(id).unwrap();
        assert_eq!(names(&Shelf::load(Some(at.clone()))), ["My Oak"]);
        std::fs::remove_dir_all(at).unwrap();
    }

    /// A file of a newer version, or a broken one, is not written over.
    #[test]
    fn a_file_that_cannot_be_read_is_put_aside() {
        let at = folder("broken");
        std::fs::write(at.join(MATERIALS), b"not a file of ours").unwrap();
        let mut shelf = Shelf::load(Some(at.clone()));
        let mut doc = Document::new();
        let id = doc.add_material(Material {
            name: "Red".into(),
            ..Default::default()
        });
        shelf.keep(&doc, id).unwrap();
        let aside = std::fs::read(at.join("materials-unreadable.kreate")).unwrap();
        assert_eq!(aside, b"not a file of ours");
        assert_eq!(names(&Shelf::load(Some(at.clone()))), ["Red"]);
        std::fs::remove_dir_all(at).unwrap();
    }
}
