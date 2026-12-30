//! What a wall is built of: its layers from its front, which is the outside,
//! to its back, as a line of text that a person can write and a file keeps:
//! `Brick 102, Cavity 50, Insulation 100, Block 100, Plaster 13`. A number is
//! millimetres, unless it has a unit of its own.

use kreate_io::sheet::Fill;
use kreate_scene::document::Material;
use kreate_scene::expression::evaluate_in;

use crate::ops::arch;

/// How a material looks when it is made.
type Look = fn(&mut Material);

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// What it is of, as it was written.
    pub name: String,
    /// How thick, in metres.
    pub thick: f64,
}

/// Walls as they are often built, by name, from the outside in.
pub const WALL_TYPES: [(&str, &str); 8] = [
    (
        "Cavity wall, brick outside",
        "Brick 102, Cavity 50, Insulation 100, Block 100, Plaster 13",
    ),
    (
        "Concrete, insulated outside",
        "Render 10, Insulation 120, Concrete 200, Plaster 13",
    ),
    (
        "Concrete, insulated inside",
        "Concrete 200, Insulation 90, Plasterboard 12.5",
    ),
    (
        "Block, insulated outside",
        "Render 10, Insulation 140, Block 200, Plaster 13",
    ),
    (
        "Timber frame, boarded outside",
        "Timber cladding 20, Cavity 40, Sheathing 12, Insulation 140, Plasterboard 12.5",
    ),
    (
        "Stud partition",
        "Plasterboard 12.5, Insulation 75, Plasterboard 12.5",
    ),
    ("Block partition", "Plaster 13, Block 100, Plaster 13"),
    ("Brick partition", "Plaster 13, Brick 102, Plaster 13"),
];

/// What a layer is of: the words that say so, how it is filled where it is
/// cut, and the material its face has.
struct Kind {
    words: &'static [&'static str],
    fill: Fill,
    material: &'static str,
    look: Look,
}

/// The first that has a word of a layer's name: `Plasterboard` is no board of
/// wood, and `Concrete block` is a block.
const KINDS: [Kind; 13] = [
    Kind {
        words: &["cavity", "air", "gap", "void", "공기", "중공"],
        fill: Fill::None,
        material: "Wall",
        look: arch::painted,
    },
    Kind {
        words: &[
            "insulation",
            "wool",
            "eps",
            "xps",
            "pir",
            "foam",
            "cellulose",
            "단열",
        ],
        fill: Fill::Soft,
        material: "Insulation",
        look: insulation,
    },
    Kind {
        words: &["render", "stucco", "스타코"],
        fill: Fill::None,
        material: "Outside Wall",
        look: arch::render,
    },
    Kind {
        words: &[
            "plaster",
            "gypsum",
            "drywall",
            "paint",
            "mortar",
            "석고",
            "미장",
            "모르타르",
            "페인트",
        ],
        fill: Fill::None,
        material: "Wall",
        look: arch::painted,
    },
    Kind {
        words: &["brick", "벽돌"],
        fill: Fill::Masonry,
        material: "Brick",
        look: arch::brick,
    },
    Kind {
        words: &["block", "masonry", "블록"],
        fill: Fill::Masonry,
        material: "Blockwork",
        look: arch::concrete,
    },
    Kind {
        words: &["concrete", "screed", "콘크리트"],
        fill: Fill::Concrete,
        material: "Concrete",
        look: arch::concrete,
    },
    Kind {
        words: &[
            "stone",
            "granite",
            "marble",
            "slate",
            "석재",
            "대리석",
            "화강",
        ],
        fill: Fill::Masonry,
        material: "Stone",
        look: arch::stone,
    },
    Kind {
        words: &["tile", "ceramic", "terracotta", "타일"],
        fill: Fill::Masonry,
        material: "Clay Tiles",
        look: arch::terracotta,
    },
    Kind {
        words: &["glass", "glazing", "유리"],
        fill: Fill::None,
        material: "Glass",
        look: arch::glass,
    },
    Kind {
        words: &[
            "steel", "metal", "zinc", "alumin", "copper", "금속", "강판", "철판",
        ],
        fill: Fill::Solid,
        material: "Metal Cladding",
        look: arch::zinc,
    },
    Kind {
        words: &[
            "timber",
            "wood",
            "cladding",
            "stud",
            "sheathing",
            "plywood",
            "osb",
            "board",
            "clt",
            "oak",
            "pine",
            "목재",
            "합판",
        ],
        fill: Fill::Wood,
        material: "Timber Cladding",
        look: arch::pine,
    },
    Kind {
        words: &[""],
        fill: Fill::Masonry,
        material: "Wall",
        look: arch::painted,
    },
];

fn insulation(m: &mut Material) {
    m.base_color = kreate_math::SceneRgb::new(0.75, 0.62, 0.28);
    m.roughness = 0.95;
    m.density = Some(30.0);
}

impl Layer {
    fn kind(&self) -> &'static Kind {
        let name = self.name.to_lowercase();
        let of = |k: &&Kind| k.words.iter().any(|w| name.contains(w));
        KINDS.iter().find(of).expect("the last is for all")
    }

    /// How it is filled where a drawing cuts it.
    pub fn fill(&self) -> Fill {
        self.kind().fill
    }

    /// Nothing but air.
    pub fn is_air(&self) -> bool {
        std::ptr::eq(self.kind(), &KINDS[0])
    }

    /// The material a wall's face has where it is this, and its look.
    pub(crate) fn face(&self) -> (&'static str, Look) {
        let kind = self.kind();
        (kind.material, kind.look)
    }

    /// How heavy a cubic metre of it is, in kilograms.
    pub fn density(&self) -> f64 {
        if self.is_air() {
            return 0.0;
        }
        let mut m = Material::default();
        (self.kind().look)(&mut m);
        // Paint is what plaster is seen by.
        m.density.unwrap_or(1200.0)
    }
}

/// The layers a text tells, or what is wrong with it. An empty one has none.
pub fn read(text: &str) -> Result<Vec<Layer>, String> {
    let mut out = Vec::new();
    for part in text.split([',', ';', '+', '\n']).map(str::trim) {
        if part.is_empty() {
            continue;
        }
        // The number is the last thing in it, with its unit.
        let at = part
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_ascii_digit() || ". ".contains(*c) || c.is_alphabetic())
            .filter(|(i, c)| {
                c.is_ascii_digit()
                    && !part[..*i].ends_with(|b: char| b.is_ascii_digit() || b == '.')
            })
            .map(|(i, _)| i)
            .next();
        let Some(at) = at.filter(|at| *at > 0) else {
            return Err(format!(
                "{part:?}: a layer is what it is of and how thick, as in \"Brick 102\""
            ));
        };
        let (name, number) = (part[..at].trim_end(), part[at..].trim());
        if name.ends_with(" -") && part[..at].ends_with('-') {
            return Err(format!("{part:?}: a layer is thicker than nothing"));
        }
        let name = name.trim_end_matches(['-', ':', '=']).trim();
        let plain = number.ends_with(|c: char| c.is_ascii_digit() || c == '.');
        let one = if plain { 1e-3 } else { 1.0 };
        let thick = evaluate_in(number, 1.0, &|_| None).map(|v| v * one);
        match thick {
            Ok(thick) if thick > 0.0 && thick < 10.0 => out.push(Layer {
                name: name.into(),
                thick,
            }),
            _ => return Err(format!("{part:?}: {number:?} is no thickness")),
        }
    }
    Ok(out)
}

/// The build-ups the walls and rooms of a document have, each once.
pub fn used(doc: &kreate_scene::Document) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (id, o) in doc.objects() {
        let line = o.generator.as_deref().unwrap_or_default();
        if !line.contains("layers=") {
            continue;
        }
        let Some(call) = crate::ops::walls::line_of(doc, id) else {
            continue;
        };
        let text = crate::ops::walls::words(&call, "layers");
        if !text.trim().is_empty() && !out.contains(&text) {
            out.push(text);
        }
    }
    out
}

/// How thick they are together, in metres; `None` where a text tells none.
pub fn thickness(text: &str) -> Option<f64> {
    let layers = read(text).ok().filter(|l| !l.is_empty())?;
    Some(layers.iter().map(|l| l.thick).sum())
}

/// How a wall of these layers is called: by the name it has among the usual
/// ones, or by what it is of.
pub fn type_name(text: &str) -> String {
    let Ok(layers) = read(text) else {
        return text.trim().into();
    };
    let usual = WALL_TYPES
        .iter()
        .find(|(_, t)| read(t) == Ok(layers.clone()));
    match usual {
        Some((name, _)) => (*name).into(),
        None => {
            let names: Vec<&str> = layers.iter().map(|l| l.name.as_str()).collect();
            names.join(" + ")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wall_is_told_from_the_outside_in() {
        let l = read("Brick 102.5, Cavity 50mm, Insulation 0.1 m; Block 100\nPlaster 13").unwrap();
        let all: Vec<(&str, f64)> = l.iter().map(|l| (l.name.as_str(), l.thick)).collect();
        let wanted = [
            ("Brick", 0.1025),
            ("Cavity", 0.05),
            ("Insulation", 0.1),
            ("Block", 0.1),
            ("Plaster", 0.013),
        ];
        assert_eq!(all.len(), 5);
        for ((name, thick), (n, t)) in all.iter().zip(wanted) {
            assert!(*name == n && (thick - t).abs() < 1e-9, "{all:?}");
        }
        assert!(l[1].is_air() && l[1].density() == 0.0);
        assert_eq!((l[0].fill(), l[2].fill()), (Fill::Masonry, Fill::Soft));
        assert_eq!(l[0].face().0, "Brick");
        assert!(l[0].density() > 1500.0, "{}", l[0].density());
        assert_eq!(read(""), Ok(vec![]));
        assert_eq!(thickness(""), None);
        for bad in ["Brick", "102", "Brick 0", "Brick -5"] {
            assert!(read(bad).is_err(), "{bad}: {:?}", read(bad));
        }
    }

    #[test]
    fn a_name_is_of_the_thing_it_ends_in_meaning() {
        let of = |name: &str| read(&format!("{name} 10")).unwrap()[0].face().0;
        assert_eq!(of("Plasterboard"), "Wall");
        assert_eq!(of("Concrete block"), "Blockwork");
        assert_eq!(of("OSB board"), "Timber Cladding");
        assert_eq!(of("M50 mix"), "Wall");
        assert_eq!(of("콘크리트 블록"), "Blockwork");
        assert_eq!(of("석고보드"), "Wall");
        for (name, layers) in WALL_TYPES {
            assert!(thickness(layers).unwrap() > 0.09, "{name}");
            assert_eq!(type_name(layers), name);
        }
        assert_eq!(type_name("Brick 90, Plaster 10"), "Brick + Plaster");
    }
}
