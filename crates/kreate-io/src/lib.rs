//! Import and export.
//!
//! Every format goes through the neutral [`ir::ImportScene`] rather than
//! touching a document directly, so the hard interoperability semantics live in
//! exactly one place.

#![forbid(unsafe_code)]

pub mod archive;
pub mod build;
pub mod bvh;
pub mod clipboard;
pub mod container;
pub mod dae;
pub mod drawing;
pub mod drawing_record;
pub mod dxf_read;
pub mod dxf_write;
pub mod evaluate;
pub mod exr;
pub mod fbx;
pub mod fbx_export;
pub mod gltf_export;
pub mod gltf_import;
mod gltf_unpack;
pub mod ies;
pub mod ifc;
pub mod image_import;
pub mod ir;
pub mod kbake;
pub mod kmesh;
pub mod ktile;
pub mod library;
pub mod migrate;
pub mod motion;
pub mod movie;
pub mod mtl;
pub mod obj;
pub mod off;
pub mod pdf;
pub mod physics_record;
pub mod plot;
pub mod ply;
pub mod scene_file;
pub mod sheet;
pub mod sheet_record;
pub mod step;
pub mod step_read;
pub mod step_scene;
pub mod stl;
pub mod sync;
pub mod threemf;
pub mod urdf;
pub mod usd;
pub mod usd_read;
pub mod usda;
pub mod usdc;
pub mod usdc_write;
pub mod xml;

pub use build::{build_into, scene_from_document, BuildNote};
pub use container::{ContainerError, Manifest, UnknownEntry};
pub use fbx::{parse_fbx, FbxError};
pub use fbx_export::write_fbx;
pub use gltf_export::{write_gltf, write_gltf_scene, GltfExportOptions};
pub use gltf_import::{parse_gltf, GltfError, GltfOptions};
pub use image_import::{load_image, load_image_file, ImageError};
pub use ir::{
    ExportNode, ExportScene, ImportMaterial, ImportMesh, ImportScene, LossyNote, SourceMetadata,
    UvOrigin,
};
pub use kmesh::{KmeshError, UnknownBuffer};
pub use ktile::KtileError;
pub use obj::{parse_obj, write_obj, write_obj_package, ObjError, ObjOptions, ObjPart};
pub use off::{parse_off, OffError};
pub use ply::{parse_ply, PlyError};
pub use stl::{parse_stl, write_stl, StlError, StlOptions};
pub use threemf::{parse_3mf, ThreeMfError};
