//! Linking datablocks from other documents.
//!
//! # What linking is for
//!
//! A studio's assets do not live in the file being worked on. A prop is authored
//! once, and every shot that uses it wants *that* prop — so that fixing it fixes
//! it everywhere, rather than in one of eleven copies somebody has to find. §1.4
//! puts the object-to-datablock indirection in place from day one precisely so
//! that this is possible; this module is the part that reads the other file.
//!
//! # What is deliberately not done
//!
//! **Nothing is written back.** A linked datablock is read-only, enforced by
//! [`kreate_scene::document::Linkage::is_editable`], and this module has no way
//! to save into a library. Editing an asset through a document that merely links
//! it is how a shot file silently changes a prop for every other shot; the
//! answer is to open the library, not to reach through.
//!
//! **Links are not followed transitively.** A library that itself links to a
//! third file resolves its own links when it is opened, and this reads the result
//! — it does not chase the chain. A cycle is therefore impossible by
//! construction rather than by detection, which is a much better place to be
//! than one where cycle detection has to be correct.
//!
//! # Paths
//!
//! A library reference is stored **relative to the document that holds it**, and
//! resolved against the document's own directory. This is the difference between
//! a project folder that can be moved, copied to another machine, or checked into
//! version control, and one that only works on the machine it was authored on.
//!
//! An absolute path is accepted when that is genuinely what was meant — a shared
//! asset server mounted at the same place everywhere — but it is never *produced*
//! by [`relative_reference`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use kreate_scene::document::{
    ImageId, Linkage, MaterialId, MaterialMap, MeshId, Object, ObjectData,
};
use kreate_scene::looks::Looks;
use kreate_scene::Document;

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("cannot read library {path}: {source}")]
    Unreadable {
        path: String,
        #[source]
        source: crate::container::ContainerError,
    },
    #[error("library {library} has no object named {name}")]
    NoSuchObject { library: String, name: String },
    #[error("{name} in {library} has no mesh to link")]
    NotGeometry { library: String, name: String },
    #[error(
        "{path} is on another computer, and was not read again. \
         To read links from it, add {host} to {LINK_HOSTS}"
    )]
    AnotherComputer { path: String, host: String },
}

/// The environment variable that names the computers whose libraries may be
/// read when a document opens, separated by commas or semicolons.
pub const LINK_HOSTS: &str = "KREATE_LINK_HOSTS";

/// The computer a stored reference would have this one sign in to, unless the
/// user has said it may (`allowed`, as in [`LINK_HOSTS`]).
///
/// Opening a document reads its links, and Windows gives the user's
/// credentials to whichever computer a network path names: a document from a
/// stranger could collect them by linking to its own. A library on the share
/// the document itself is on, or on a drive letter the user mapped, is one
/// they already reach.
fn stranger(document_dir: &Path, library: &str, allowed: &str) -> Option<String> {
    let host = crate::scene_file::elsewhere(document_dir, library)?;
    let known = !host.is_empty()
        && allowed.split([',', ';']).any(|h| {
            h.trim()
                .trim_matches(['\\', '/'])
                .eq_ignore_ascii_case(&host)
        });
    (!known).then_some(host)
}

/// What a link asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The library, as written in the document: relative to it where possible.
    pub library: String,
    /// The name of the object in that library.
    pub name: String,
}

/// Turns a library path into the form to store in a document.
///
/// Relative to `document_dir` when the two are on the same volume and the
/// library is not above it; absolute otherwise. The "not above it" rule is the
/// interesting one: a reference of `../../../assets/prop.kreate` is technically
/// relative and practically useless, because it only resolves from a directory
/// at exactly the right depth. A path that has to climb out of the project is not
/// really part of the project.
pub fn relative_reference(document_dir: &Path, library: &Path) -> String {
    let Ok(library) = library.canonicalize() else {
        return library.to_string_lossy().to_string();
    };
    let Ok(base) = document_dir.canonicalize() else {
        return library.to_string_lossy().to_string();
    };
    match library.strip_prefix(&base) {
        // Forward slashes, always. A path written with backslashes is a path
        // that only resolves on Windows, and a document is meant to be openable
        // by whoever the file is sent to.
        Ok(relative) => relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => library.to_string_lossy().to_string(),
    }
}

/// Resolves a stored reference against the document's own directory.
///
/// An absolute reference resolves to itself, and that needs no branch here:
/// `Path::join` replaces the base when its argument is absolute. A version of
/// this with an explicit `is_absolute` check was dead code — removing the check
/// changed no behaviour and no test, which is how it was found.
pub fn resolve_path(document_dir: &Path, library: &str) -> PathBuf {
    document_dir.join(Path::new(library))
}

/// Resolves the geometry to import for a library object, evaluating parametric
/// CAD features, curves, and modifiers when present so linked CAD parts do not
/// arrive as empty meshes.
fn evaluated_library_mesh(
    doc: &Document,
    id: kreate_scene::document::ObjectId,
    cache: &mut kreate_scene::modifier::ModifierCache,
) -> Option<(kreate_scene::document::MeshId, kreate_mesh::MeshData)> {
    let source = doc.object(id)?;
    let ObjectData::Mesh(mesh_id) = source.data else {
        return None;
    };
    let needs_eval =
        !source.features.is_empty() || !source.modifiers.is_empty() || source.curve.is_some();
    if needs_eval {
        let eval_ctx = kreate_scene::modifier::EvalCtx::still();
        if let Some(eval) = cache.evaluated(doc, id, &eval_ctx) {
            return Some((mesh_id, (*eval).clone()));
        }
    }
    doc.mesh(mesh_id).map(|m| (mesh_id, m.clone()))
}

/// Reads one object's mesh out of a library and adds it to `document`.
///
/// The new object is marked [`Linkage::Linked`], which makes it read-only. Its
/// transform is the library object's, so a linked prop arrives where the asset
/// puts it and can then be moved — moving a linked object is allowed, because
/// the transform belongs to *this* document's object, not to the asset.
pub fn link_object(
    document: &mut Document,
    document_dir: &Path,
    reference: &Reference,
) -> Result<kreate_scene::document::ObjectId, LibraryError> {
    let path = resolve_path(document_dir, &reference.library);
    let file = std::fs::File::open(&path).map_err(|e| LibraryError::Unreadable {
        path: path.display().to_string(),
        source: crate::container::ContainerError::Io(e),
    })?;
    let loaded = crate::container::read(std::io::BufReader::new(file)).map_err(|e| {
        LibraryError::Unreadable {
            path: path.display().to_string(),
            source: e,
        }
    })?;

    let (src_id, source) = loaded
        .document
        .objects()
        .find(|(_, object)| object.name == reference.name)
        .ok_or_else(|| LibraryError::NoSuchObject {
            library: reference.library.clone(),
            name: reference.name.clone(),
        })?;

    let mut eval_cache = kreate_scene::modifier::ModifierCache::new();
    let (mesh_id, mesh) = evaluated_library_mesh(&loaded.document, src_id, &mut eval_cache)
        .ok_or_else(|| LibraryError::NotGeometry {
            library: reference.library.clone(),
            name: reference.name.clone(),
        })?;

    // Cloned into this document rather than shared. There is no shared ownership
    // to have: the library's document is dropped at the end of this function,
    // and the mesh's `Arc`-per-array layout means the clone shares every buffer
    // with the copy that was just read — so this is a handful of pointer bumps,
    // not a copy of the geometry.
    let local_mesh = document.add_mesh(mesh);
    let mut copies = MaterialCopies::default();
    let slots = copies.slots(
        &loaded.document,
        loaded.document.mesh_slots(mesh_id),
        document,
    );
    if !slots.is_empty() {
        document.set_mesh_slots(local_mesh, slots);
    }
    let mut object = Object::new(source.name.clone(), ObjectData::Mesh(local_mesh));
    object.transform = source.transform;
    object.material_overrides =
        copies.slots(&loaded.document, &source.material_overrides, document);
    object.looks = copies.looks(&loaded.document, &source.looks, document);
    object.linkage = Linkage::Linked {
        library: reference.library.clone(),
        name: reference.name.clone(),
    };
    Ok(document.add_object(object))
}

/// Copies a library's materials into a document, and the images they reach.
/// Each once, however many slots name it, so what the library shared stays
/// shared.
#[derive(Default)]
struct MaterialCopies {
    materials: HashMap<MaterialId, MaterialId>,
    images: HashMap<ImageId, ImageId>,
    /// The document's own copies from the last time this library was read, to
    /// be written over by name instead of joined by more: see [`Spare`].
    spare: Spare,
}

/// Materials and images that hold a library's as they were read last time and
/// that nothing but this library's links uses, so nothing else changes when
/// they are read again.
///
/// Without them every open of a file with links left another whole set behind,
/// which was saved with it: a shot of forty props grew by forty meshes and
/// their textures each time it was opened.
#[derive(Default)]
struct Spare {
    materials: Vec<MaterialId>,
    images: Vec<ImageId>,
}

impl Spare {
    fn of(document: &Document, library: &str) -> Self {
        let ours: HashSet<MeshId> = document
            .objects()
            .filter(|(_, o)| links_to(o, library, None))
            .filter_map(|(_, o)| o.mesh())
            .filter(|mesh| shown_only_by(document, *mesh, library, None))
            .collect();
        // In the order the slots name them, which is the order they are asked
        // for again.
        let mut materials: Vec<MaterialId> = Vec::new();
        for (_, object) in document.objects() {
            let Some(mesh) = object.mesh().filter(|m| ours.contains(m)) else {
                continue;
            };
            for material in document.mesh_slots(mesh).iter().flatten() {
                if !materials.contains(material) {
                    materials.push(*material);
                }
            }
        }
        // An override is this document's own, and so is whatever another mesh
        // is made of.
        let held: HashSet<MaterialId> = document
            .objects()
            .flat_map(|(_, o)| o.material_overrides.iter().chain(&o.looks.slots))
            .flatten()
            .copied()
            .chain(
                document
                    .meshes()
                    .filter(|(id, _)| !ours.contains(id))
                    .flat_map(|(id, _)| document.mesh_slots(id).iter().flatten().copied()),
            )
            .collect();
        materials.retain(|m| !held.contains(m));

        let mut images: Vec<ImageId> = Vec::new();
        for material in &materials {
            for image in document
                .material(*material)
                .iter()
                .flat_map(|m| every_image(m))
            {
                if !images.contains(&image) {
                    images.push(image);
                }
            }
        }
        let reached: HashSet<ImageId> = document
            .materials()
            .filter(|(id, _)| !materials.contains(id))
            .flat_map(|(_, m)| every_image(m))
            .chain(document.worlds().filter_map(|(_, w)| match w.background {
                kreate_scene::Background::Image(image) => Some(image),
                _ => None,
            }))
            .collect();
        images.retain(|i| !reached.contains(i));
        Self { materials, images }
    }

    fn material(&mut self, document: &Document, name: &str) -> Option<MaterialId> {
        let named = |id: &MaterialId| document.material(*id).is_some_and(|m| m.name == name);
        let at = self.materials.iter().position(named)?;
        Some(self.materials.remove(at))
    }

    fn image(&mut self, document: &Document, name: &str) -> Option<ImageId> {
        let named = |id: &ImageId| document.image(*id).is_some_and(|i| i.name == name);
        let at = self.images.iter().position(named)?;
        Some(self.images.remove(at))
    }
}

/// The images a material holds, in its slots as well as its graph.
fn every_image(material: &kreate_scene::Material) -> Vec<ImageId> {
    MaterialMap::ALL
        .iter()
        .filter_map(|map| material.map(*map))
        .chain(material.graph.iter().flat_map(|g| g.images()))
        .collect()
}

/// Whether `object` is linked from `library`, and as `name` when one is given.
fn links_to(object: &Object, library: &str, name: Option<&str>) -> bool {
    match &object.linkage {
        Linkage::Linked {
            library: from,
            name: as_,
        } => from == library && name.is_none_or(|n| n == as_),
        Linkage::Local => false,
    }
}

/// Whether every object that shows `mesh` is linked from `library`.
fn shown_only_by(document: &Document, mesh: MeshId, library: &str, name: Option<&str>) -> bool {
    document
        .objects()
        .filter(|(_, o)| o.mesh() == Some(mesh))
        .all(|(_, o)| links_to(o, library, name))
}

impl MaterialCopies {
    fn slots(
        &mut self,
        src: &Document,
        slots: &[Option<MaterialId>],
        dst: &mut Document,
    ) -> Vec<Option<MaterialId>> {
        slots
            .iter()
            .map(|slot| slot.map(|m| self.material(src, m, dst)))
            .collect()
    }

    /// How an object of the library's looks, in materials of the document's.
    fn looks(&mut self, src: &Document, looks: &Looks, dst: &mut Document) -> Looks {
        looks.named(|m| Some(self.material(src, m, dst)))
    }

    fn image(&mut self, src: &Document, id: ImageId, dst: &mut Document) -> Option<ImageId> {
        if let Some(&done) = self.images.get(&id) {
            return Some(done);
        }
        let mut image = src.image(id)?.clone();
        let copied = match self.spare.image(dst, &image.name) {
            Some(old) => {
                if let Some(slot) = dst.image_mut(old) {
                    image.uid = slot.uid;
                    *slot = image;
                }
                old
            }
            None => dst.add_image(image),
        };
        self.images.insert(id, copied);
        Some(copied)
    }

    fn material(&mut self, src: &Document, id: MaterialId, dst: &mut Document) -> MaterialId {
        if let Some(&done) = self.materials.get(&id) {
            return done;
        }
        let mut material = src.material(id).cloned().unwrap_or_default();
        for map in MaterialMap::ALL {
            let slot = material.map_mut(map);
            *slot = slot.and_then(|i| self.image(src, i, dst));
        }
        if let Some(graph) = &mut material.graph {
            // Inside its node groups too.
            graph.remap_images(&mut |i| self.image(src, i, dst));
        }
        material.action = None;
        let copied = match self.spare.material(dst, &material.name) {
            Some(old) => {
                if let Some(slot) = dst.material_mut(old) {
                    material.uid = slot.uid;
                    *slot = material;
                }
                old
            }
            None => dst.add_material(material),
        };
        self.materials.insert(id, copied);
        copied
    }
}

/// Links every mesh object a library holds, reading it once.
///
/// The asset browser's Link: a `.kreate` of props, each arriving where the
/// library put it, read-only, and refreshed from the library on every open.
/// The library is named by `library` as it should be written in the
/// document — absolute for a document not yet saved, which has no folder to
/// be relative to.
pub fn link_all(
    document: &mut Document,
    document_dir: &Path,
    library: &str,
) -> Result<Vec<kreate_scene::document::ObjectId>, LibraryError> {
    let path = resolve_path(document_dir, library);
    let file = std::fs::File::open(&path).map_err(|e| LibraryError::Unreadable {
        path: path.display().to_string(),
        source: crate::container::ContainerError::Io(e),
    })?;
    let loaded = crate::container::read(std::io::BufReader::new(file)).map_err(|e| {
        LibraryError::Unreadable {
            path: path.display().to_string(),
            source: e,
        }
    })?;
    let mut made = Vec::new();
    let mut copies = MaterialCopies::default();
    let mut eval_cache = kreate_scene::modifier::ModifierCache::new();
    for (src_id, source) in loaded.document.objects() {
        let Some((mesh_id, mesh)) =
            evaluated_library_mesh(&loaded.document, src_id, &mut eval_cache)
        else {
            continue;
        };
        let local_mesh = document.add_mesh(mesh);
        let slots = copies.slots(
            &loaded.document,
            loaded.document.mesh_slots(mesh_id),
            document,
        );
        if !slots.is_empty() {
            document.set_mesh_slots(local_mesh, slots);
        }
        let mut object = Object::new(source.name.clone(), ObjectData::Mesh(local_mesh));
        object.transform = source.transform;
        object.material_overrides =
            copies.slots(&loaded.document, &source.material_overrides, document);
        object.looks = copies.looks(&loaded.document, &source.looks, document);
        object.linkage = Linkage::Linked {
            library: library.to_string(),
            name: source.name.clone(),
        };
        made.push(document.add_object(object));
    }
    Ok(made)
}

/// Re-reads every linked object in `document` from its library.
///
/// This is what makes linking worth having: the asset changed, and the shot that
/// links it picks the change up. Called on open.
///
/// Failures are collected rather than propagated, and this is the important
/// decision in the function. A missing or broken library must not stop the
/// document opening — the user needs to *see* their scene in order to do anything
/// about the link, and a shot file that will not open because a prop moved on the
/// server is a shot file nobody can rescue. The stale geometry stays, and the
/// caller reports what could not be refreshed.
///
/// A library on a computer the user has not allowed is one of those, and is
/// not so much as looked for: see [`LINK_HOSTS`].
pub fn refresh_links(document: &mut Document, document_dir: &Path) -> Vec<LibraryError> {
    let mut problems = Vec::new();

    // Collected first, because resolving mutates the document and the iteration
    // borrows it.
    let linked: Vec<(kreate_scene::document::ObjectId, Reference)> = document
        .objects()
        .filter_map(|(id, object)| match &object.linkage {
            Linkage::Linked { library, name } => Some((
                id,
                Reference {
                    library: library.clone(),
                    name: name.clone(),
                },
            )),
            Linkage::Local => None,
        })
        .collect();

    // One library read per file, not per object: a scene linking forty props
    // from one asset file should open it once.
    struct Library {
        document: Document,
        evaluated: kreate_scene::modifier::ModifierCache,
        copies: MaterialCopies,
    }
    let mut cache: std::collections::BTreeMap<String, Option<Library>> =
        std::collections::BTreeMap::new();
    // Libraries already reported as unreadable.
    let mut reported_libraries: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    let allowed = std::env::var(LINK_HOSTS).unwrap_or_default();

    for (id, reference) in linked {
        if let Some(host) = stranger(document_dir, &reference.library, &allowed) {
            if reported_libraries.insert(reference.library.clone()) {
                problems.push(LibraryError::AnotherComputer {
                    path: reference.library,
                    host,
                });
            }
            continue;
        }
        let library = cache.entry(reference.library.clone()).or_insert_with(|| {
            let path = resolve_path(document_dir, &reference.library);
            std::fs::File::open(&path)
                .ok()
                .and_then(|f| crate::container::read(std::io::BufReader::new(f)).ok())
                .map(|loaded| Library {
                    document: loaded.document,
                    evaluated: kreate_scene::modifier::ModifierCache::new(),
                    copies: MaterialCopies {
                        spare: Spare::of(document, &reference.library),
                        ..Default::default()
                    },
                })
        });
        let Some(library) = library else {
            // Once per library, not once per object. A scene linking forty props
            // from one missing asset file has one problem — the file — and
            // saying so forty times buries it. A *missing object* in a library
            // that does read is genuinely per-object, and is reported that way
            // below.
            if reported_libraries.insert(reference.library.clone()) {
                problems.push(LibraryError::Unreadable {
                    path: resolve_path(document_dir, &reference.library)
                        .display()
                        .to_string(),
                    source: crate::container::ContainerError::NotAKreateDocument(
                        "cannot be opened".to_string(),
                    ),
                });
            }
            continue;
        };

        let src_id = library
            .document
            .objects()
            .find(|(_, object)| object.name == reference.name)
            .map(|(oid, _)| oid);
        let found = src_id
            .and_then(|oid| evaluated_library_mesh(&library.document, oid, &mut library.evaluated));
        let Some((src_mesh_id, mesh)) = found else {
            problems.push(LibraryError::NoSuchObject {
                library: reference.library.clone(),
                name: reference.name.clone(),
            });
            continue;
        };

        let slots = library.copies.slots(
            &library.document,
            library.document.mesh_slots(src_mesh_id),
            document,
        );
        // Over the mesh it had, where that shows nothing but this same link:
        // a new one beside it would leave the old in the document for good.
        let old = document
            .object(id)
            .and_then(|o| o.mesh())
            .filter(|m| shown_only_by(document, *m, &reference.library, Some(&reference.name)));
        let refreshed = match old {
            Some(old) => {
                if let Some(slot) = document.mesh_mut(old) {
                    *slot = mesh;
                }
                old
            }
            None => document.add_mesh(mesh),
        };
        if old.is_some() || !slots.is_empty() {
            document.set_mesh_slots(refreshed, slots);
        }
        if let Some(object) = document.object_mut(id) {
            // Only the geometry (and its mesh material slots). The transform,
            // the name, the parent, local material overrides, and visibility
            // belong to this document's object.
            object.data = ObjectData::Mesh(refreshed);
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_computer_the_user_allowed_is_asked_for_a_library() {
        let here = Path::new("C:/shots");
        let on_nas = r"\\NAS\props\bolt.kreate";
        assert_eq!(stranger(here, "props/bolt.kreate", ""), None);
        assert_eq!(stranger(here, r"\\?\C:\props\bolt.kreate", ""), None);
        assert_eq!(stranger(here, on_nas, "").as_deref(), Some("nas"));
        assert_eq!(stranger(here, on_nas, "nasty").as_deref(), Some("nas"));
        assert_eq!(stranger(here, on_nas, r"studio, \\nas"), None);
        assert_eq!(stranger(Path::new(r"\\nas\shots"), on_nas, ""), None);
        // One that cannot be told is not let in by an empty entry.
        assert!(stranger(here, r"\\?\GLOBALROOT\x", ",").is_some());
    }
}
