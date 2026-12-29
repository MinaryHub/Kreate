//! Draco's compression of a glTF's meshes, undone.

use draco_core::{DataType, DecodeLimits, MeshDecoder};

/// The numbers of one attribute, as many together as its type has.
pub(super) struct Numbers {
    /// glTF's name for how each is stored.
    pub component: u32,
    pub each: usize,
    pub bytes: Vec<u8>,
}

pub(super) struct Unpacked {
    pub points: usize,
    pub corners: Vec<u32>,
    /// In the order they were asked for.
    pub attributes: Vec<Numbers>,
}

impl Unpacked {
    pub fn size(&self) -> usize {
        let numbers = self.attributes.iter().map(|a| a.bytes.len()).sum::<usize>();
        numbers + self.corners.len() * 4
    }
}

/// One mesh, with the attributes Draco knows by the numbers `wanted`. It may
/// not come to more than `room` bytes, nor what is taken out of it.
pub(super) fn unpack(data: &[u8], wanted: &[u32], room: usize) -> Result<Unpacked, String> {
    let most = room as u64;
    let limits = DecodeLimits::default()
        .with_max_points(most / 4)
        .with_max_faces(most / 12)
        .with_max_decoded_bytes(most);
    let mesh = MeshDecoder::new()
        .decode_bytes(data, limits)
        .map_err(|e| e.to_string())?;
    let points = mesh.num_points();
    // The same attribute may be asked for under a thousand names.
    let mut size = mesh.num_faces().saturating_mul(12);
    for attribute in wanted
        .iter()
        .filter_map(|w| mesh.attribute_by_unique_id(*w))
    {
        let each = usize::from(attribute.num_components()) * attribute.data_type().byte_length();
        size = size.saturating_add(points.saturating_mul(each));
    }
    if size > room {
        return Err("it would not fit in memory unpacked".to_string());
    }
    let corners = mesh.faces().iter().flat_map(|f| f.map(|p| p.0)).collect();
    let attributes = wanted
        .iter()
        .map(|id| {
            let attribute = mesh
                .attribute_by_unique_id(*id)
                .ok_or_else(|| format!("it has no attribute {id}"))?;
            let component = match attribute.data_type() {
                DataType::Int8 => 5120,
                DataType::Uint8 => 5121,
                DataType::Int16 => 5122,
                DataType::Uint16 => 5123,
                DataType::Uint32 => 5125,
                DataType::Float32 => 5126,
                other => return Err(format!("its attribute {id} is of {other:?}")),
            };
            Ok(Numbers {
                component,
                each: attribute.num_components().into(),
                bytes: attribute
                    .read_packed_bytes(points)
                    .map_err(|e| e.to_string())?,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(Unpacked {
        points,
        corners,
        attributes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use draco_core::{EncoderOptions, GeometryAttributeType, Mesh, MeshEncoder, PointAttribute};

    #[test]
    fn one_attribute_under_many_names_is_as_large_as_all_of_them() {
        // A strip of a hundred squares.
        let points: Vec<f32> = (0..202)
            .flat_map(|i| [(i / 2) as f32, (i % 2) as f32, 0.0])
            .collect();
        let corners: Vec<u32> = (0..200).flat_map(|i| [i, i + 1, i + 2]).collect();
        let mut mesh = Mesh::new();
        mesh.set_num_points(202);
        mesh.set_num_faces(200);
        mesh.set_faces_from_flat_indices(&corners);
        let id = mesh.add_attribute(
            PointAttribute::from_packed_bytes(
                GeometryAttributeType::Position,
                3,
                DataType::Float32,
                false,
                202,
                points.iter().flat_map(|n| n.to_le_bytes()).collect(),
            )
            .expect("made"),
        );
        let mut options = EncoderOptions::new();
        options.set_attribute_quantization(id, 14);
        let packed = MeshEncoder::encode_to_vec(mesh, &options).expect("packed");
        let id = id as u32;

        let room = 16 << 10;
        let one = unpack(&packed, &[id], room).expect("it fits");
        assert_eq!(one.corners.len(), 600);
        assert_eq!(one.size(), 600 * 4 + one.points * 12);
        let why = unpack(&packed, &[id; 1000], room).err().expect("too large");
        assert!(why.contains("would not fit"), "{why}");
        assert!(unpack(&packed, &[id; 1000], 1 << 24).is_ok());
    }
}
