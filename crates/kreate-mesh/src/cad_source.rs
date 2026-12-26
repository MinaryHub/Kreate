//! The solid a mesh was cut from, where a CAD file described one.
//!
//! A CAD file says that a hole is a cylinder; a mesh has the triangles it was
//! cut into, and no way back. What the file said is kept beside them, so that
//! the part can go into a CAD file again as it came out of one.
//!
//! It is true of the mesh only for as long as the mesh has the shape it was
//! cut in, and so many things change a mesh that none of them is asked to
//! remember this one: the shape is written down with it, as one number, and
//! [`MeshData::cad_source`] looks whether it still is that.

use std::sync::Arc;

use kreate_math::DAffine3;

use crate::mesh_data::MeshData;

/// A solid as a CAD file had it.
#[derive(Clone, Debug)]
pub struct CadSolid {
    /// A STEP file with nothing else in it, deflated.
    pub file: Arc<[u8]>,
    /// How many of the mesh's faces each of its own was cut into, in the order
    /// it has them and the mesh theirs: what was painted on the one is on the
    /// other. Empty where that is not known.
    pub faces: Arc<[u32]>,
}

impl CadSolid {
    /// What it takes, as [`MeshData::memory_bytes`] counts.
    pub(crate) fn memory_bytes(&self) -> usize {
        self.file.len() + self.faces.len() * 4
    }
}

/// The solid a mesh is the triangles of.
#[derive(Clone, Debug)]
pub struct CadSource {
    pub solid: CadSolid,
    /// From where the file has it, in metres, to where the mesh does.
    pub place: DAffine3,
    /// The mesh's [`MeshData::shape_print`] when that was so.
    pub shape: u64,
}

impl MeshData {
    /// The solid this mesh was cut from. `None` where there was none, and as
    /// soon as the mesh has another shape: a point moved, a face taken out.
    ///
    /// Reads all of the mesh, so it is a question for a file being written
    /// and not for every frame.
    pub fn cad_source(&self) -> Option<&CadSource> {
        self.kept_cad_source()
            .filter(|source| source.shape == self.shape_print())
    }

    /// Says what the mesh, as it is now, was cut from.
    pub fn set_cad_source(&mut self, solid: CadSolid, place: DAffine3) {
        let shape = self.shape_print();
        self.keep_cad_source(Some(CadSource {
            solid,
            place,
            shape,
        }));
    }

    /// The mesh's shape as one number: another for another shape, and the
    /// same for a mesh with other colours, normals or selection.
    ///
    /// It is written into documents, so what it is of a mesh may not change.
    pub fn shape_print(&self) -> u64 {
        let mut print = 0xcbf2_9ce4_8422_2325_u64;
        let mut add = |words: &[u32]| {
            // How many there are too, so that what ends one list is not
            // taken for the start of the next.
            let count = words.len() as u64;
            let (pairs, last) = words.as_chunks::<2>();
            let pairs = pairs
                .iter()
                .map(|[a, b]| u64::from(*a) | u64::from(*b) << 32)
                .chain(last.iter().map(|a| u64::from(*a)));
            for word in pairs.chain([count]) {
                print = (print ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                print ^= print >> 32;
            }
        };
        add(bytemuck::cast_slice(self.positions()));
        add(self.face_offsets());
        add(self.corner_verts());
        print
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attribute::{names, AttrData, Domain};
    use crate::primitives;

    fn cut() -> MeshData {
        let mut mesh = primitives::cylinder(1.0, 2.0, 12);
        let solid = CadSolid {
            file: Arc::from(&b"file"[..]),
            faces: Arc::from([12, 1, 1]),
        };
        mesh.set_cad_source(solid, DAffine3::IDENTITY);
        mesh
    }

    /// The source goes along in copies and stays through what leaves the
    /// shape alone, and is gone with the first point that moves — and there
    /// again when the point is back.
    #[test]
    fn a_source_lasts_as_long_as_the_shape() {
        let mesh = cut();
        let said = &mesh.cad_source().expect("just said").solid;
        assert_eq!(&*said.file, b"file");

        let mut painted = mesh.clone();
        let faces = painted.num_faces() as usize;
        painted.attributes_mut().insert(
            names::MATERIAL_INDEX,
            Domain::Face,
            AttrData::I32(Arc::new(vec![1; faces])),
        );
        painted.ensure_selection_layers();
        assert!(painted.cad_source().is_some(), "paint is not a shape");

        let mut moved = mesh.clone();
        let was = moved.positions()[3];
        moved.positions_mut()[3].z += 1e-6 + was.z.abs() * 1e-6;
        assert!(moved.cad_source().is_none(), "a point has moved");
        moved.positions_mut()[3] = was;
        assert!(moved.cad_source().is_some(), "and is back");
        assert!(mesh.cad_source().is_some());
    }

    /// Faces count as much as points: one turned over or taken out is
    /// another shape, with every point where it was.
    #[test]
    fn a_shape_is_its_faces_too() {
        let mesh = cut();
        let points = mesh.positions().to_vec();
        let faces: Vec<Vec<u32>> = mesh.faces().map(<[u32]>::to_vec).collect();
        let same = MeshData::from_faces(points.clone(), &faces);
        assert_eq!(same.shape_print(), mesh.shape_print());
        assert!(same.cad_source().is_none(), "nobody said so of this one");

        let fewer = MeshData::from_faces(points.clone(), &faces[1..]);
        assert_ne!(fewer.shape_print(), mesh.shape_print());
        let mut turned = faces;
        turned[0].reverse();
        let turned = MeshData::from_faces(points, &turned);
        assert_ne!(turned.shape_print(), mesh.shape_print());
    }

    /// The number is in documents people have: it has to stay what it was.
    #[test]
    fn the_print_of_a_shape_does_not_change() {
        assert_eq!(MeshData::empty().shape_print(), 13_876_232_324_831_194_504);
        let points = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.1]];
        let faces = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
        let mesh = MeshData::from_faces(
            points.map(glam::Vec3::from).to_vec(),
            &faces.map(|f| f.to_vec()),
        );
        assert_eq!(mesh.shape_print(), 13_639_348_361_470_530_924);
    }
}
