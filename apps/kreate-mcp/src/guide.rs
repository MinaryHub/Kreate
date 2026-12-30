//! What an assistant is told of Kreate: in a breath when it connects, and a
//! topic at a time when it asks.
//!
//! What it is told at the start it reads again with every step it takes after,
//! and its program shows it the first few thousand characters and no more. So
//! that is what to do first, and how each kind of work is done is told when it
//! is wanted. The scripts in the topics are copied as they stand: a test of
//! the application runs every one of them.

/// What a model reads before it uses the tools. Kept under 2,000 characters:
/// some programs show no more.
pub const INSTRUCTIONS: &str = "\
Kreate is a 3D modelling, CAD and animation program, open on the user's screen. These tools \
work on the document it has open; every change is a step the user sees and can undo.

In few calls:
1. get_scene: what is there. get_context: what the user means by \"this\" or \"here\".
2. guide(topic) before the first script of a kind: script, modelling, cad, parts, drawings, \
architecture, building, materials, lighting, sculpting, rigging, animation, posing, motion, hair, robots, assets. \
list_operators(search=\"round edges\") before an operator not used yet: ask, do not guess.
3. run_script for a whole step of the work at once: names, loops, functions, units (20mm, \
45deg), questions such as bbox(\"Table\").max.z. With look=[\"user\"], \
[\"front\", \"right\", \"top\"] or [\"camera\"] the pictures come in the same answer.
4. Look at what changed and at the picture, mend it, go on. After a line that failed send \
fix=[{\"line\": 7, \"text\": \"...\"}], not the script again.

What always holds:
- Lengths are metres and angles radians unless a unit is written. Z is up; the front is seen \
from -Y. Speak to the user in the unit get_scene calls display_length.
- Names are unique. Give name= to what you make, and say what a line acts on with \
object=\"Leg\" or objects=[\"Leg*\"] rather than by selecting it first.
- Work to real sizes. Light is physical: a sun gives 100,000 lux, a bulb 70 candela.
- Save when the user asks. open_file takes the place of what is open; import_file adds to it.";

/// One kind of work.
pub struct Topic {
    pub name: &'static str,
    /// What is in it, for choosing.
    pub about: &'static str,
    text: &'static str,
}

macro_rules! topic {
    ($name:literal, $about:literal) => {
        Topic {
            name: $name,
            about: $about,
            text: include_str!(concat!("guide/", $name, ".md")),
        }
    };
}

pub const TOPICS: [Topic; 17] = [
    topic!(
        "script",
        "the language of run_script: values, units, what a line acts on, questions about the \
         scene, mending a line"
    ),
    topic!(
        "modelling",
        "furniture, products, props: primitives, profiles turned and swept, modifiers, faces and \
         edges, arrays, checking a shape"
    ),
    topic!(
        "cad",
        "parts to measure: drawings with constraints and dimensions, extrude, revolve, fillets, \
         holes, parameters, assemblies"
    ),
    topic!(
        "parts",
        "bought parts to their standards (screws, pins, bearings, shafts, gears, profiles), \
         versions of a part, splitting, sheet metal"
    ),
    topic!(
        "drawings",
        "drawing sheets on paper: views, sections and details of the parts, sizes, tolerances, \
         notes, a title block and a parts list, as PDF or DXF"
    ),
    topic!(
        "architecture",
        "rooms, walls, doors, windows, stairs, roofs, furniture on the floor, plans, sunlight at \
         a place and an hour"
    ),
    topic!(
        "building",
        "a building of several storeys: levels, a grid, walls along a plan that meet, stairs \
         through floors; its floor plans, elevations and sections on paper"
    ),
    topic!(
        "materials",
        "the material library, a material of your own, textures, patterns, UVs"
    ),
    topic!(
        "lighting",
        "lamps, sun and sky in real units, cameras, exposure, rendering a picture"
    ),
    topic!(
        "sculpting",
        "creatures, faces, cloth, rocks: volumes joined into one skin, shaping by place, a \
         likeness to a reference, surface detail"
    ),
    topic!(
        "rigging",
        "bones, a person's rig in one line, posing, IK, weights"
    ),
    topic!(
        "animation",
        "keys, things that follow others, paths, a walk, rigid bodies, cloth, fluids"
    ),
    topic!(
        "posing",
        "an animator's tools: poses kept and mixed, breakdowns, tails that swing after, timing, \
         sound, a film to work from"
    ),
    topic!(
        "motion",
        "people who walk, act and speak: movements out of words, motion capture and voices"
    ),
    topic!(
        "hair",
        "hair for a person, fur, grass: combed, cut, curled, hanging, blown by the wind"
    ),
    topic!(
        "robots",
        "joints with limits and motors, a machine that moves by its own strength, gripping and \
         carrying, files for robot simulators"
    ),
    topic!(
        "assets",
        "free models, materials and skies, models made by AI, files in and out"
    ),
];

impl Topic {
    /// The topic as it is read. (A Windows checkout may have put carriage
    /// returns into it.)
    pub fn text(&self) -> String {
        self.text.replace('\r', "")
    }

    /// The scripts in it, in the order they stand: one builds on what those
    /// before it made.
    pub fn scripts(&self) -> Vec<String> {
        let mut all = Vec::new();
        let mut script: Option<String> = None;
        for line in self.text().lines() {
            match (&mut script, line == "```") {
                (None, true) => script = Some(String::new()),
                (Some(done), true) => {
                    all.push(std::mem::take(done));
                    script = None;
                }
                (Some(script), false) => {
                    script.push_str(line);
                    script.push('\n');
                }
                (None, false) => {}
            }
        }
        all
    }
}

/// The topics asked for, one or several, or what there is to ask for.
pub fn answer(asked: &str) -> Result<String, String> {
    let list = || {
        let each = TOPICS.iter().map(|t| format!("- {}: {}", t.name, t.about));
        each.collect::<Vec<_>>().join("\n")
    };
    let asked: Vec<String> = asked
        .split([',', ' '])
        .map(|t| t.trim().to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    if asked.is_empty() {
        return Ok(format!("guide(topic) tells of:\n{}", list()));
    }
    let mut texts = Vec::new();
    for name in &asked {
        let topic = TOPICS.iter().find(|t| t.name == name);
        let topic =
            topic.ok_or_else(|| format!("no topic called `{name}`. There are:\n{}", list()));
        texts.push(topic?.text());
    }
    Ok(texts.join("\n\n"))
}

/// Workflows a client offers as commands: a name, what it does, the argument
/// it takes, and what the assistant is told, `{}` the argument.
pub const PROMPTS: [(&str, &str, &str, &str); 5] = [
    (
        "make_model",
        "Make a model from a description",
        "description",
        "Make {} in Kreate. Read guide(\"modelling\") (guide(\"cad\") for a part that is to be \
         made or measured, guide(\"sculpting\") for something grown), build it to real sizes in \
         one or two scripts, look at it from the front, the right and above with \
         look=[\"front\", \"right\", \"top\"], and mend what is off. Then tell me its size.",
    ),
    (
        "dress_scene",
        "Build a scene from free assets",
        "scene",
        "Build {} in Kreate. Read guide(\"assets\") and guide(\"lighting\"). Find each thing it \
         needs with search_assets, add it at its real height, set the things out so that none \
         runs into another (check_overlaps), light it, put a camera, and show me the picture.",
    ),
    (
        "render_picture",
        "Light the scene and render a picture of it",
        "picture",
        "Render {} from the document open in Kreate. Read guide(\"lighting\"): light it, put a \
         camera and check the framing with look=[\"camera\"], then render_image to a file and \
         tell me where it is.",
    ),
    (
        "rig_character",
        "Rig a standing character so it bends cleanly",
        "character",
        "Rig {} in Kreate. Read guide(\"rigging\"). Give it bones, then loop: check_rig, mend \
         the bone that tears most, check_rig again, until none tears. Then pose an arm and a leg \
         and show me.",
    ),
    (
        "sculpt_to_reference",
        "Shape a model toward a reference picture",
        "picture",
        "Shape the selected model in Kreate toward the picture at {}. Read guide(\"sculpting\"). \
         Loop: compare_silhouette with it (front, and right if it shows the side); shape the \
         biggest difference; analyze_mesh and smooth what got bumpy; compare again. Tell me the \
         agreement each round and stop when it stops rising.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_told_at_the_start_is_short_and_names_every_topic() {
        assert!(
            INSTRUCTIONS.chars().count() < 2_000,
            "{}",
            INSTRUCTIONS.len()
        );
        for topic in &TOPICS {
            assert!(INSTRUCTIONS.contains(topic.name), "{}", topic.name);
        }
    }

    #[test]
    fn a_topic_is_told_whole_and_several_together() {
        let topics = answer("").expect("the list");
        for topic in &TOPICS {
            assert!(topics.contains(&format!("- {}: ", topic.name)));
            let told = answer(topic.name).expect(topic.name);
            assert!(told.starts_with("# "), "{}", topic.name);
            // Some six thousand characters are read in one go; more is for
            // two topics.
            assert!(told.len() < 6_500, "{}: {}", topic.name, told.len());
            assert!(!told.contains('\r'));
            assert_eq!(told.matches("\n```").count() % 2, 0, "{}", topic.name);
            assert!(!topic.scripts().is_empty(), "{}", topic.name);
        }
        let two = answer("Rigging, animation").expect("two");
        assert!(two.contains("# Rigging") && two.contains("# Animation"));
        let wrong = answer("knitting").expect_err("no such topic");
        assert!(wrong.contains("knitting") && wrong.contains("- sculpting: "));
    }

    /// What a topic sends the reader to is there.
    #[test]
    fn the_topics_name_topics_and_tools_there_are() {
        let tools = crate::tools();
        let tools: Vec<&str> = tools
            .as_array()
            .expect("a list")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        let said = TOPICS.iter().map(|t| (t.name, t.text()));
        let said = said.chain(PROMPTS.iter().map(|p| (p.0, p.3.to_string())));
        for (name, text) in said.chain([("instructions", INSTRUCTIONS.to_string())]) {
            for asked in text.split("guide(\"").skip(1) {
                let topic = asked.split('"').next().unwrap_or_default();
                assert!(answer(topic).is_ok(), "{name} sends to {topic}");
            }
            for prefix in [
                "get_",
                "check_",
                "search_",
                "generate_",
                "list_",
                "compare_",
            ] {
                for (at, _) in text.match_indices(prefix) {
                    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
                    // Not the end of a longer word, nor an operator's.
                    let before = text[..at].chars().next_back().unwrap_or(' ');
                    if word(before) || before == '.' {
                        continue;
                    }
                    let tool: String = text[at..].chars().take_while(|c| word(*c)).collect();
                    assert!(tools.contains(&tool.as_str()), "{name} names {tool}");
                }
            }
        }
    }
}
