//! The makes of one design: the short bracket and the long one, with the hole
//! and without. Each is what the parameters are and which features are left
//! out; the design in the scene is one of them at a time.

use kreate_scene::design::{Configuration, DesignSettings};
use kreate_scene::{DocMut, Document};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<ConfigAdd>();
    registry.register::<ConfigUse>();
    registry.register::<ConfigSet>();
    registry.register::<ConfigFeature>();
    registry.register::<ConfigRename>();
    registry.register::<ConfigRemove>();
}

fn failed<T>(why: String) -> Result<T, OpError> {
    Err(OpError::Failed(why))
}

/// Where the configuration of this name is in the table.
fn called(doc: &Document, name: &str) -> Result<usize, OpError> {
    let name = name.trim();
    let all = &doc.design.configurations;
    if let Some(at) = all.iter().position(|c| c.name == name) {
        return Ok(at);
    }
    if all.is_empty() {
        return failed("the design has no configurations: design.config_add makes one".into());
    }
    let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
    failed(format!(
        "no configuration called {name:?}: there are {}",
        names.join(", ")
    ))
}

/// A name nothing in the table has yet.
fn free_name(doc: &Document, name: &str, but: Option<usize>) -> Result<String, OpError> {
    let name = name.trim();
    if name.is_empty() {
        return failed("a configuration needs a name".into());
    }
    let mut all = doc.design.configurations.iter().enumerate();
    if all.any(|(i, c)| c.name == name && Some(i) != but) {
        return failed(format!("there is a configuration called {name:?} already"));
    }
    Ok(name.to_string())
}

/// The design's parameters as `configuration` has them, and what is wrong
/// with them.
fn as_in(design: &DesignSettings, configuration: &Configuration) -> Vec<(String, String)> {
    let mut trial = design.clone();
    for (name, expression) in &configuration.values {
        if let Some(p) = trial.parameters.iter_mut().find(|p| p.name == *name) {
            p.expression.clone_from(expression);
        }
    }
    trial.evaluate_parameters()
}

/// The configurations that would be left reading a parameter that is gone.
pub(super) fn readers_of(design: &DesignSettings) -> Vec<String> {
    let of_it = |c: &&Configuration| !as_in(design, c).is_empty();
    let all = design.configurations.iter().enumerate();
    // What the design is now is in the design itself.
    all.filter(|(i, _)| Some(*i) != design.configuration)
        .map(|(_, c)| c)
        .filter(of_it)
        .map(|c| c.name.clone())
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ConfigAddParams {
    /// What it is called: `Long`, `M8`. Empty takes the next number.
    pub name: String,
}

/// Adds a make of the design, as the design is now, and goes on in it: what
/// is changed from here on is changed in this one alone.
pub struct ConfigAdd;

impl Operator for ConfigAdd {
    type Params = ConfigAddParams;
    fn id() -> &'static str {
        "design.config_add"
    }
    fn label() -> &'static str {
        "Add Configuration"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let name = if params.name.trim().is_empty() {
            (d.design.configurations.len() + 1..)
                .map(|n| format!("Configuration {n}"))
                .find(|n| free_name(d, n, None).is_ok())
                .expect("numbers do not run out")
        } else {
            free_name(d, &params.name, None)?
        };
        let d = doc.document_mut();
        d.keep_configuration();
        let new = d.as_configuration(&name);
        d.design.configurations.push(new);
        d.design.configuration = Some(d.design.configurations.len() - 1);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ConfigUseParams {
    /// Which one, by name.
    pub name: String,
}

/// Makes the design this one of its configurations. The one it was keeps
/// everything that was changed in it.
pub struct ConfigUse;

impl Operator for ConfigUse {
    type Params = ConfigUseParams;
    fn id() -> &'static str {
        "design.config_use"
    }
    fn label() -> &'static str {
        "Use Configuration"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let at = called(doc.document(), &params.name)?;
        let d = doc.document_mut();
        d.use_configuration(at);
        super::arch::follow_parameters(d)?;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ConfigSetParams {
    /// Which configuration, by name.
    pub name: String,
    /// The parameter to change in it.
    pub parameter: String,
    /// What the parameter is there: a number or an expression, as in
    /// `design.parameter_set`.
    pub value: String,
}

/// Changes what a parameter is in one configuration: a cell of the table. The
/// design in the scene follows when it is that one.
pub struct ConfigSet;

impl Operator for ConfigSet {
    type Params = ConfigSetParams;
    fn id() -> &'static str {
        "design.config_set"
    }
    fn label() -> &'static str {
        "Set Configuration Value"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = called(d, &params.name)?;
        let (parameter, value) = (params.parameter.trim(), params.value.trim());
        if !d.design.parameters.iter().any(|p| p.name == parameter) {
            return failed(format!(
                "no parameter called {parameter:?}: design.parameter_set makes one"
            ));
        }
        if value.is_empty() {
            return failed(format!("{parameter} needs a value or an expression"));
        }
        let now = d.design.configuration == Some(at);
        let mut row = match now {
            true => d.as_configuration(&d.design.configurations[at].name),
            false => d.design.configurations[at].clone(),
        };
        match row.values.iter_mut().find(|(name, _)| name == parameter) {
            Some((_, cell)) => *cell = value.to_string(),
            None => row.values.push((parameter.into(), value.into())),
        }
        let problems = as_in(&d.design, &row);
        if let Some((_, why)) = problems.iter().find(|(name, _)| name == parameter) {
            return failed(format!("{parameter} = {value}: {why}"));
        }
        let d = doc.document_mut();
        d.design.configurations[at] = row;
        if now {
            let mut parameters = d.design.parameters.iter_mut();
            if let Some(p) = parameters.find(|p| p.name == parameter) {
                p.expression = value.to_string();
            }
            d.design.evaluate_parameters();
            super::design::parameters_changed(d)?;
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct ConfigFeatureParams {
    /// Which configuration, by name.
    pub name: String,
    /// The body the feature is of, by name; empty for the active object.
    pub body: String,
    /// The feature, by its number in the timeline.
    pub index: u32,
    /// Whether the configuration has it, or leaves it out.
    pub present: bool,
}

impl Default for ConfigFeatureParams {
    fn default() -> Self {
        ConfigFeatureParams {
            name: String::new(),
            body: String::new(),
            index: 0,
            present: true,
        }
    }
}

/// Says whether one configuration has a feature or leaves it out: the plate
/// with the hole and without.
pub struct ConfigFeature;

impl Operator for ConfigFeature {
    type Params = ConfigFeatureParams;
    fn id() -> &'static str {
        "design.config_feature"
    }
    fn label() -> &'static str {
        "Feature in Configuration"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let at = called(d, &params.name)?;
        let name = params.body.trim();
        let id = match name.is_empty() {
            true => d.selection.active,
            false => d.objects().find(|(_, o)| o.name == name).map(|(id, _)| id),
        };
        let Some(id) = id else {
            return failed(format!("no body called {name:?}"));
        };
        let order = u64::from(params.index);
        let features = &d.object(id).expect("an object").features;
        if !features.iter().any(|f| f.order == order) {
            return failed(format!("the body has no feature {order}"));
        }
        let uid = d.object_uid(id).expect("an object");
        let now = d.design.configuration == Some(at);
        let d = doc.document_mut();
        let row = &mut d.design.configurations[at].left_out;
        row.retain(|left_out| *left_out != (uid, order));
        if !params.present {
            row.push((uid, order));
        }
        if now {
            let body = d.object_mut(id).expect("an object");
            for f in body.features.iter_mut().filter(|f| f.order == order) {
                f.suppressed = !params.present;
            }
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ConfigRenameParams {
    /// Which one, by the name it has.
    pub name: String,
    /// The name it gets.
    pub to: String,
}

/// Gives a configuration another name.
pub struct ConfigRename;

impl Operator for ConfigRename {
    type Params = ConfigRenameParams;
    fn id() -> &'static str {
        "design.config_rename"
    }
    fn label() -> &'static str {
        "Rename Configuration"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let at = called(doc.document(), &params.name)?;
        let to = free_name(doc.document(), &params.to, Some(at))?;
        doc.document_mut().design.configurations[at].name = to;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ConfigRemoveParams {
    /// Which one, by name.
    pub name: String,
}

/// Takes a configuration out of the table. When it is the one the design is,
/// the design becomes the one before it; the last one leaves the design as it
/// is.
pub struct ConfigRemove;

impl Operator for ConfigRemove {
    type Params = ConfigRemoveParams;
    fn id() -> &'static str {
        "design.config_remove"
    }
    fn label() -> &'static str {
        "Remove Configuration"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let at = called(doc.document(), &params.name)?;
        let d = doc.document_mut();
        if d.design.configuration == Some(at) && d.design.configurations.len() > 1 {
            d.use_configuration(if at == 0 { 1 } else { at - 1 });
            super::arch::follow_parameters(d)?;
        }
        d.design.configurations.remove(at);
        d.design.configuration = match d.design.configuration {
            Some(now) if now > at => Some(now - 1),
            Some(now) if now == at => None,
            other => other,
        };
        Ok(OpResult::Finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator::OperatorRegistry;
    use crate::script::take_apart;
    use crate::History;

    struct Bench {
        registry: OperatorRegistry,
        history: History,
        doc: Document,
    }

    impl Bench {
        fn new(script: &str) -> Bench {
            let mut registry = OperatorRegistry::new();
            crate::register_builtin(&mut registry);
            let mut bench = Bench {
                registry,
                history: History::new(),
                doc: Document::new(),
            };
            for line in script.lines().map(str::trim).filter(|l| !l.is_empty()) {
                bench.run(line).expect(line);
            }
            bench
        }

        fn run(&mut self, line: &str) -> Result<OpResult, String> {
            let apart = take_apart(&self.registry, line).map_err(|e| e.to_string())?;
            let (registry, ctx) = (&self.registry, Context::default());
            let done = self
                .history
                .run_line(registry, &mut self.doc, None, &ctx, &apart);
            done.map(|done| done.0).map_err(|e| e.to_string())
        }

        /// The body's volume, in cubic millimetres.
        fn volume(&self) -> f64 {
            let mut all = self.doc.objects();
            let (id, o) = all.find(|(_, o)| !o.features.is_empty()).expect("a body");
            let place = self.doc.world_transform(id);
            let mesh = kreate_scene::feature::body(&self.doc, &o.features, place);
            1e9 * kreate_mesh::measure::mass_properties(&mesh, |p| p).volume
        }
    }

    const PLATE: &str = r#"
        design.parameter_set(name="wide", expression="40mm")
        design.parameter_set(name="thick", expression="10mm")
        draft.new(plane="xy", name="Outline")
        draft.rectangle(a=(0, 0, 0), b=(40mm, 20mm, 0))
        feature.extrude(name="Part", distance=10mm)
        design.bind(kind="feature", object="Part", index=1, expression="thick")
        draft.new(plane="xy", name="Hole")
        draft.rectangle(a=(5mm, 5mm, 0), b=(15mm, 15mm, 0))
        feature.extrude(distance=10mm, operation="cut", target="Part")
        design.config_add(name="Thick")
    "#;

    #[test]
    fn each_configuration_keeps_its_values_and_what_it_leaves_out() {
        let mut b = Bench::new(PLATE);
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1.0, "{a} is not {b}");
        near(b.volume(), 7000.0);
        b.run(r#"design.config_add(name="Thin")"#).unwrap();
        b.run(r#"design.parameter_set(name="thick", expression="wide / 8")"#)
            .unwrap();
        near(b.volume(), 3500.0);
        // The hole left out of one of them, while the design is the other.
        b.run(r#"design.config_feature(name="Thick", body="Part", index=2, present=False)"#)
            .unwrap();
        near(b.volume(), 3500.0);
        b.run(r#"design.config_use(name="Thick")"#).unwrap();
        near(b.volume(), 8000.0);
        // A cell of the one the design is not, and of the one it is.
        b.run(r#"design.config_set(name="Thin", parameter="thick", value="2mm")"#)
            .unwrap();
        near(b.volume(), 8000.0);
        b.run(r#"design.config_set(name="Thick", parameter="thick", value="wide / 2")"#)
            .unwrap();
        near(b.volume(), 16000.0);
        b.run(r#"design.config_use(name="Thin")"#).unwrap();
        near(b.volume(), 1400.0);
        // One step back is the other again, all of it.
        assert!(b.history.undo(&mut b.doc));
        near(b.volume(), 16000.0);
        assert_eq!(b.doc.design.configuration, Some(0));
    }

    #[test]
    fn the_table_is_kept_whole() {
        let mut b = Bench::new(PLATE);
        b.run("design.config_add()").unwrap();
        let names = |b: &Bench| -> Vec<String> {
            let all = b.doc.design.configurations.iter();
            all.map(|c| c.name.clone()).collect()
        };
        assert_eq!(names(&b), ["Thick", "Configuration 2"]);
        b.run(r#"design.config_rename(name="Configuration 2", to="Thin")"#)
            .unwrap();
        for (line, why) in [
            (r#"design.config_add(name="Thin")"#, "already"),
            (
                r#"design.config_rename(name="Thin", to="Thick")"#,
                "already",
            ),
            (r#"design.config_use(name="Long")"#, "Thick, Thin"),
            (
                r#"design.config_set(name="Thin", parameter="thick", value="nothing * 2")"#,
                "thick = nothing * 2",
            ),
            (
                r#"design.config_set(name="Thin", parameter="deep", value="2")"#,
                "deep",
            ),
        ] {
            let said = b.run(line).unwrap_err();
            assert!(said.contains(why), "{line}: {said}");
        }
        // A parameter one of them reads is not taken from under it.
        b.run(r#"design.config_set(name="Thick", parameter="thick", value="wide / 4")"#)
            .unwrap();
        let said = b
            .run(r#"design.parameter_remove(name="wide")"#)
            .unwrap_err();
        assert!(said.contains("Thick"), "{said}");
        // The one the design is goes, and the design is the one before it.
        b.run(r#"design.config_remove(name="Thin")"#).unwrap();
        assert_eq!(names(&b), ["Thick"]);
        assert_eq!(b.doc.design.configuration, Some(0));
        b.run(r#"design.config_set(name="Thick", parameter="thick", value="3mm")"#)
            .unwrap();
        b.run(r#"design.parameter_remove(name="wide")"#).unwrap();
        b.run(r#"design.config_remove(name="Thick")"#).unwrap();
        assert_eq!(b.doc.design.configuration, None);
        assert!((b.volume() - 2100.0).abs() < 1.0);
    }
}
