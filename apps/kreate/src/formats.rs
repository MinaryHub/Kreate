//! The file formats File ▸ Import and File ▸ Export offer one by one, each
//! with the extensions it goes by.
//!
//! One table for the menus and the file dialogs, so a format the readers
//! learn is offered in both places or in neither.

use std::path::Path;

/// A format: the name people know it by, and its extensions (the first is
/// the one a new file gets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub name: &'static str,
    pub extensions: &'static [&'static str],
}

impl Format {
    /// "glTF (.gltf, .glb)": for a menu.
    pub fn label(&self) -> String {
        let exts: Vec<String> = self.extensions.iter().map(|e| format!(".{e}")).collect();
        format!("{} ({})", self.name, exts.join(", "))
    }
}

/// What Import reads, in the order the menu offers it.
pub const IMPORT: &[Format] = &[
    Format {
        name: "glTF",
        extensions: &["glb", "gltf"],
    },
    Format {
        name: "FBX",
        extensions: &["fbx"],
    },
    Format {
        name: "Wavefront OBJ",
        extensions: &["obj"],
    },
    Format {
        name: "STL",
        extensions: &["stl"],
    },
    Format {
        name: "PLY",
        extensions: &["ply"],
    },
    Format {
        name: "3MF",
        extensions: &["3mf"],
    },
    Format {
        name: "OFF",
        extensions: &["off"],
    },
    Format {
        name: "USD",
        extensions: &["usd", "usda", "usdc", "usdz"],
    },
    Format {
        name: "COLLADA",
        extensions: &["dae"],
    },
    Format {
        name: "URDF (robot)",
        extensions: &["urdf"],
    },
    Format {
        name: "STEP (CAD)",
        extensions: &["step", "stp"],
    },
    Format {
        name: "DXF (2D drawing)",
        extensions: &["dxf"],
    },
];

/// What Export writes, in the order the menu offers it.
pub const EXPORT: &[Format] = &[
    Format {
        name: "glTF binary",
        extensions: &["glb"],
    },
    Format {
        name: "glTF",
        extensions: &["gltf"],
    },
    Format {
        name: "FBX (binary 7.4)",
        extensions: &["fbx"],
    },
    Format {
        name: "Wavefront OBJ",
        extensions: &["obj"],
    },
    Format {
        name: "STL",
        extensions: &["stl"],
    },
    Format {
        name: "3MF (3D printing)",
        extensions: &["3mf"],
    },
    Format {
        name: "STEP (CAD)",
        extensions: &["step", "stp"],
    },
    Format {
        name: "IFC (building information)",
        extensions: &["ifc"],
    },
    Format {
        name: "Parts list (CSV)",
        extensions: &["csv"],
    },
    Format {
        name: "PDF (drawing sheets)",
        extensions: &["pdf"],
    },
    Format {
        name: "DXF (selected 2D drawing, or drawing sheet)",
        extensions: &["dxf"],
    },
    Format {
        name: "USD (text)",
        extensions: &["usda"],
    },
    Format {
        name: "USD (binary)",
        extensions: &["usdc", "usd"],
    },
    Format {
        name: "USDZ (one file, for AR)",
        extensions: &["usdz"],
    },
    Format {
        name: "URDF (robot)",
        extensions: &["urdf"],
    },
];

/// What an export to `path` is written as: what it ends in, without the dot,
/// and a glTF binary where it ends in nothing.
pub fn ending_of(path: &Path) -> String {
    path.extension()
        .map_or("glb".into(), |e| e.to_string_lossy().to_ascii_lowercase())
}

/// Whether Export writes files that end in this, and what it does write when
/// it does not.
pub fn exported(ending: &str) -> Result<(), String> {
    let mut endings = EXPORT.iter().flat_map(|f| f.extensions);
    if endings.any(|e| *e == ending) {
        return Ok(());
    }
    if ending == "kreate" {
        return Err("cannot export: a .kreate file is what Save writes".into());
    }
    let endings = EXPORT.iter().flat_map(|f| f.extensions);
    let all: Vec<String> = endings.map(|e| format!(".{e}")).collect();
    Err(format!(
        "cannot export: .{ending} is not written, only {}",
        all.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_offers_exactly_what_the_readers_read() {
        let mut offered: Vec<&str> = IMPORT
            .iter()
            .flat_map(|f| f.extensions.iter().copied())
            .collect();
        let mut read: Vec<&str> = kreate_io::scene_file::SCENE_FORMATS.to_vec();
        offered.sort_unstable();
        read.sort_unstable();
        assert_eq!(offered, read);
    }

    #[test]
    fn an_ending_that_is_not_written_is_refused_with_those_that_are() {
        for (path, ending) in [("a.STEP", "step"), ("a.b.glb", "glb"), ("a", "glb")] {
            assert_eq!(ending_of(Path::new(path)), ending);
            assert_eq!(exported(ending), Ok(()));
        }
        // Read, and not written.
        let why = exported(&ending_of(Path::new("scan.PLY"))).unwrap_err();
        assert!(why.contains(".ply is not written"), "{why}");
        assert!(why.contains(".glb, ") && why.contains(", .urdf"), "{why}");
        let why = exported("kreate").unwrap_err();
        assert!(why.contains("Save"), "{why}");
    }

    #[test]
    fn a_label_names_its_extensions() {
        assert_eq!(IMPORT[0].label(), "glTF (.glb, .gltf)");
    }
}
