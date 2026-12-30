//! Kreate mesh kernel: attribute layers, `MeshData` storage, and the `BMesh`
//! edit structure with its validator.
//!
//! This crate depends only on `kreate-math`. No wgpu, no egui, no async, no
//! scene — it must stand alone as a library and compile to wasm.

#![forbid(unsafe_code)]

pub mod along;
pub mod arch;
pub mod arena;
pub mod attribute;
pub mod bake;
pub mod bmesh;
pub mod cad_source;
pub mod check;
pub mod dyntopo;
pub mod earcut;
pub mod edit;
pub mod fits;
pub mod gear;
pub mod intersect;
pub mod measure;
pub mod mech;
pub mod mesh_data;
pub mod modifiers;
pub mod patches;
pub mod primitives;
pub mod profile;
pub mod quadremesh;
pub mod recipe;
pub mod regions;
pub mod remesh;
pub mod sculpt;
pub mod section;
pub mod selection;
pub mod stdparts;
pub mod tangents;
pub mod tessellate;
pub mod text;

pub use arena::{Arena, ArenaIndex, EdgeId, FaceId, LoopId, VertId};
pub use attribute::{AttrData, AttrType, AttributeStore, Domain, ElementValues, Layer};
pub use bmesh::{BMesh, BmError, BmViolation, Edge, ElementId, Face, Loop, SelectMode, Vert};
pub use cad_source::{CadSolid, CadSource};
pub use edit::{
    delete, dissolve_edges, dissolve_faces, dissolve_verts, extrude_faces, extrude_selected_faces,
    subdivide_faces, subdivide_selected, DeleteMode, Dissolution, Extrusion, Subdivision,
};
pub use mesh_data::{MeshData, Violation};
pub use tessellate::{triangulate_polygon, CornerTriangulation, Triangulation};
