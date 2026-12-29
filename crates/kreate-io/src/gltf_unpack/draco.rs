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
/// not come to more than `room` bytes.
pub(super) fn unpack(data: &[u8], wanted: &[u32], room: usize) -> Result<Unpacked, String> {
    // A flat sheet of a million squares packs into next to nothing. A few
    // bytes that say they are a billion do not.
    let room = room.min(data.len().saturating_mul(4096).saturating_add(1 << 27)) as u64;
    let limits = DecodeLimits::default()
        .with_max_points(room / 4)
        .with_max_faces(room / 12)
        .with_max_decoded_bytes(room);
    let mesh = MeshDecoder::new()
        .decode_bytes(data, limits)
        .map_err(|e| e.to_string())?;
    let points = mesh.num_points();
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
