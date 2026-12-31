//! A finished render as an OpenEXR: the picture in scene-linear light, its
//! passes beside it, and who is seen in each pixel, for a compositor to pick
//! things out by.

use rayon::prelude::*;

use crate::stills::Passes;

/// Computed 2-rank anti-aliased Cryptomatte channels and manifest attributes.
struct CryptomatteLayer {
    id0: Vec<f32>,
    cov0: Vec<f32>,
    id1: Vec<f32>,
    cov1: Vec<f32>,
    attributes: Vec<(String, String)>,
}

/// Builds 5-tap edge-antialiased 2-rank Cryptomatte channels (`id0, cov0, id1, cov1`)
/// and MurmurHash3 manifest attributes for `layer_name` (`"CryptoObject"` or `"CryptoMaterial"`).
///
/// `ids` says who each pixel shows: one more than its place in `names`, or
/// zero for nobody. A name that is empty is nobody's either.
fn build_cryptomatte_layer(
    w: u32,
    h: u32,
    layer_name: &str,
    ids: &[u32],
    names: &[String],
) -> CryptomatteLayer {
    let (wi, hi) = (w as usize, h as usize);
    let n = wi * hi;
    // Each name hashed once, and not once for every pixel that shows it.
    let hashed: Vec<Option<f32>> = names
        .iter()
        .map(|name| (!name.is_empty()).then(|| kreate_io::exr::cryptomatte_id(name)))
        .collect();
    let place = |id: u32| (id as usize).checked_sub(1);
    let hash_at = |x: usize, y: usize| -> Option<f32> {
        place(ids[y * wi + x]).and_then(|i| hashed.get(i).copied().flatten())
    };
    // 5-tap cross filter (center weight 0.6, 4 cardinal neighbours 0.1 each):
    // interior pixels stay pure rank-0 (cov0 = 1.0, cov1 = 0.0) while object /
    // material boundaries receive clean 2-rank coverage for compositors.
    let taps: [(isize, isize, f32); 5] = [
        (0, 0, 0.6),
        (-1, 0, 0.1),
        (1, 0, 0.1),
        (0, -1, 0.1),
        (0, 1, 0.1),
    ];
    // The two that a pixel shows most of, and how much: `[id0, cov0, id1, cov1]`.
    let ranked: Vec<[f32; 4]> = (0..n)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % wi, i / wi);
            let mut entries: [(f32, f32); 5] = [(0.0, 0.0); 5];
            let mut count = 0usize;
            for (dx, dy, weight) in taps {
                let sx = x.saturating_add_signed(dx).min(wi - 1);
                let sy = y.saturating_add_signed(dy).min(hi - 1);
                let Some(id) = hash_at(sx, sy) else {
                    continue;
                };
                if let Some(slot) = entries[..count]
                    .iter_mut()
                    .find(|e| e.0.to_bits() == id.to_bits())
                {
                    slot.1 += weight;
                } else {
                    entries[count] = (id, weight);
                    count += 1;
                }
            }
            entries[..count].sort_by(|a, b| b.1.total_cmp(&a.1));
            [entries[0].0, entries[0].1, entries[1].0, entries[1].1]
        })
        .collect();
    let channel = |c: usize| ranked.par_iter().map(|r| r[c]).collect::<Vec<f32>>();

    let mut seen = vec![false; names.len()];
    for id in ids {
        if let Some(seen) = place(*id).and_then(|i| seen.get_mut(i)) {
            *seen = true;
        }
    }
    let mut shown: Vec<&str> = names
        .iter()
        .zip(&seen)
        .filter(|(name, seen)| **seen && !name.is_empty())
        .map(|(name, _)| name.as_str())
        .collect();
    shown.sort_unstable();
    shown.dedup();
    let attributes = kreate_io::exr::cryptomatte_attributes(layer_name, &shown);
    CryptomatteLayer {
        id0: channel(0),
        cov0: channel(1),
        id1: channel(2),
        cov1: channel(3),
        attributes,
    }
}

/// What a lamp's layer is called: `Light_Key_1`, with no letter a compositor
/// stumbles over, and its number so that no two are called the same.
fn light_layer(passes: &Passes, i: usize) -> String {
    use crate::relight::Source;
    let name = match passes.channels.get(i) {
        Some(c) if !c.name.is_empty() => c.name.as_str(),
        Some(c) if c.source == Source::World => return "Light_World".into(),
        Some(c) if c.source == Source::Glow => return "Light_Glow".into(),
        _ => "Others",
    };
    let plain = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
    let name: String = name.chars().map(plain).collect();
    format!("Light_{name}_{i}")
}

/// A render's Multi-AOV Float32 ZIP16 OpenEXR: `R/G/B/A`, `Z`, `N.X/Y/Z`,
/// `Albedo.R/G/B`, `Diffuse.R/G/B`, `Specular.R/G/B`, `Emission.R/G/B`,
/// plus 5-tap 2-rank `CryptoObject00` and `CryptoMaterial00` with manifests.
pub fn exr_of(passes: &Passes) -> Vec<u8> {
    use kreate_io::exr::Channel;
    let p = &passes.layers;
    let n = p.combined.len();

    let crypto: Vec<([&str; 4], CryptomatteLayer)> = [
        (
            "CryptoObject",
            [
                "CryptoObject00.R",
                "CryptoObject00.G",
                "CryptoObject00.B",
                "CryptoObject00.A",
            ],
            &p.mesh_ids,
            &passes.objects,
        ),
        (
            "CryptoMaterial",
            [
                "CryptoMaterial00.R",
                "CryptoMaterial00.G",
                "CryptoMaterial00.B",
                "CryptoMaterial00.A",
            ],
            &p.material_ids,
            &passes.materials,
        ),
    ]
    .into_iter()
    .filter(|(_, _, ids, names)| ids.len() == n && n > 0 && !names.is_empty())
    .map(|(layer, channels, ids, names)| {
        let made = build_cryptomatte_layer(p.width, p.height, layer, ids, names);
        (channels, made)
    })
    .collect();

    // One plane of each: the format keeps a channel's numbers together.
    let four: Vec<Vec<f32>> = (0..4)
        .into_par_iter()
        .map(|c| p.combined.iter().map(|v| v[c]).collect())
        .collect();
    let threes: Vec<([&str; 3], Vec<Vec<f32>>)> = [
        (["N.X", "N.Y", "N.Z"], &p.normal),
        (["Albedo.R", "Albedo.G", "Albedo.B"], &p.albedo),
        (["Diffuse.R", "Diffuse.G", "Diffuse.B"], &p.diffuse),
        (["Specular.R", "Specular.G", "Specular.B"], &p.specular),
        (["Emission.R", "Emission.G", "Emission.B"], &p.emission),
    ]
    .into_iter()
    .filter(|(_, values)| values.len() == n)
    .map(|(names, values)| {
        let planes = (0..3)
            .into_par_iter()
            .map(|c| values.iter().map(|v| v[c]).collect())
            .collect();
        (names, planes)
    })
    .collect();

    // Each lamp's light by itself, by the lamp's name: they add up to the
    // picture, for a compositor to mix.
    let lamps: Vec<([String; 3], Vec<Vec<f32>>)> = (p.lights.iter().enumerate())
        .filter(|(_, light)| light.len() == n && light.iter().flatten().any(|v| *v > 0.0))
        .map(|(i, light)| {
            let name = light_layer(passes, i);
            let planes = (0..3)
                .into_par_iter()
                .map(|c| light.iter().map(|v| v[c]).collect())
                .collect();
            (["R", "G", "B"].map(|c| format!("{name}.{c}")), planes)
        })
        .collect();

    let mut planes: Vec<(&str, &[f32])> = ["R", "G", "B", "A"]
        .into_iter()
        .zip(four.iter().map(Vec::as_slice))
        .collect();
    if p.depth.len() == n {
        planes.push(("Z", &p.depth));
    }
    for (names, values) in &threes {
        planes.extend(names.iter().copied().zip(values.iter().map(Vec::as_slice)));
    }
    for (names, values) in &lamps {
        let names = names.iter().map(String::as_str);
        planes.extend(names.zip(values.iter().map(Vec::as_slice)));
    }
    for (names, layer) in &crypto {
        let four = [&layer.id0, &layer.cov0, &layer.id1, &layer.cov1];
        planes.extend(names.iter().copied().zip(four.map(Vec::as_slice)));
    }
    let channels: Vec<Channel<'_>> = planes
        .into_iter()
        .map(|(name, values)| Channel {
            name,
            values,
            full_float: true,
        })
        .collect();
    let strings: Vec<(&str, &str)> = crypto
        .iter()
        .flat_map(|(_, layer)| &layer.attributes)
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    kreate_io::exr::write_zip16(p.width, p.height, &channels, &strings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relight::Source;

    #[test]
    fn phase4_multi_aov_exr_and_two_rank_cryptomatte_round_trip() {
        let (w, h) = (4u32, 4u32);
        let n = (w * h) as usize;
        // Half the picture one thing, half another, and a pixel of nothing.
        let ids: Vec<u32> = (0..n)
            .map(|i| {
                if i == n - 1 {
                    0
                } else if i % 4 < 2 {
                    1
                } else {
                    2
                }
            })
            .collect();
        let named = |names: [&str; 3]| names.map(str::to_string).to_vec();
        let lamp = |source, name: &str| crate::relight::Channel {
            source,
            name: name.to_string(),
        };
        let passes = Passes {
            layers: kreate_render::viewport::RenderPasses {
                width: w,
                height: h,
                combined: vec![[0.5, 0.25, 0.125, 1.0]; n],
                normal: vec![[0.0, 0.0, 1.0]; n],
                depth: vec![2.5; n],
                albedo: vec![[0.8, 0.7, 0.6]; n],
                diffuse: vec![[0.3, 0.15, 0.05]; n],
                specular: vec![[0.2, 0.1, 0.075]; n],
                emission: vec![[0.0, 0.0, 0.0]; n],
                material_ids: ids.clone(),
                mesh_ids: ids.clone(),
                lights: vec![
                    vec![[0.0; 3]; n],
                    vec![[0.0; 3]; n],
                    vec![[0.4, 0.2, 0.1]; n],
                    vec![[0.1, 0.05, 0.025]; n],
                ],
            },
            objects: named(["Prism", "Floor", "Elsewhere"]),
            materials: named(["Glass", "Matte", ""]),
            channels: vec![
                lamp(Source::World, ""),
                lamp(Source::Glow, ""),
                lamp(Source::Lamps(vec!["1".into()]), "Key light"),
                lamp(Source::Lamps(vec!["2".into(), "3".into()]), ""),
            ],
            gain: [1.0; 3],
        };

        let bytes = exr_of(&passes);
        assert!(bytes.len() > 256 && &bytes[0..4] == b"\x76\x2f\x31\x01");
        let read = kreate_io::exr::read(&bytes).expect("reads back");
        let plane = |name: &str| {
            let (_, values) = read
                .channels
                .iter()
                .find(|(n, _)| n == name)
                .unwrap_or_else(|| panic!("no {name}"));
            values.clone()
        };
        assert_eq!(plane("G"), vec![0.25; n]);
        assert_eq!(plane("Z"), vec![2.5; n]);
        assert_eq!(plane("Specular.R"), vec![0.2; n]);
        assert_eq!(plane("Light_Key_light_2.G"), vec![0.2; n]);
        assert_eq!(plane("Light_Others_3.B"), vec![0.025; n]);
        let named_world = |(n, _): &(String, _)| n.starts_with("Light_World");
        assert!(!read.channels.iter().any(named_world), "nothing from there");
        let prism = kreate_io::exr::cryptomatte_id("Prism");
        assert_eq!(plane("CryptoObject00.R")[0].to_bits(), prism.to_bits());

        let layer = build_cryptomatte_layer(w, h, "CryptoObject", &ids, &passes.objects);
        let edge = w as usize + 1;
        assert!(
            layer.cov0[edge] > 0.5 && layer.cov1[edge] > 0.0,
            "boundary pixel should carry rank-0 and rank-1 Cryptomatte coverage: cov0={}, cov1={}",
            layer.cov0[edge],
            layer.cov1[edge]
        );
        assert_eq!(layer.cov0[n - 1], 0.2, "nothing there but its neighbours");
        let manifest = |layer: &CryptomatteLayer| {
            layer
                .attributes
                .iter()
                .find(|(k, _)| k.ends_with("/manifest"))
                .map(|(_, v)| v.clone())
                .expect("a manifest")
        };
        let said = manifest(&layer);
        assert!(said.contains("Prism") && said.contains("Floor"), "{said}");
        assert!(!said.contains("Elsewhere"), "only who is seen: {said}");
        let materials = build_cryptomatte_layer(w, h, "CryptoMaterial", &ids, &passes.materials);
        let said = manifest(&materials);
        assert!(
            said.contains("Glass") && said.contains("Matte"),
            "CryptoMaterial manifest must include both materials: {said}"
        );
    }
}
