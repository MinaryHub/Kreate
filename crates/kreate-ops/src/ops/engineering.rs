//! What an object is in the machine it is part of: the tags KOrchestra reads.

use kreate_scene::DocMut;

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<SetEngineering>();
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetEngineeringParams {
    /// The object, by uid; the active one when empty.
    #[param(hidden)]
    pub uid: String,
    /// Its id in KOrchestra. Empty for none, as everywhere here.
    pub entity_uid: String,
    pub kind: String,
    /// In millimetres; 0 for none.
    #[param(min = 0.0)]
    pub stroke_mm: f64,
    /// In kilowatts; 0 for none.
    #[param(min = 0.0)]
    pub power_kw: f64,
    pub material: String,
    pub kynex_template: String,
}

/// Tags an object with what it is, as one step: written straight into the
/// document, a tag was lost to the undo of any older step on that object.
pub struct SetEngineering;

impl Operator for SetEngineering {
    type Params = SetEngineeringParams;
    fn id() -> &'static str {
        "object.set_engineering"
    }
    fn label() -> &'static str {
        "Set Engineering Tags"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let id = if params.uid.is_empty() {
            d.selection.active
        } else {
            params
                .uid
                .trim()
                .parse::<u64>()
                .ok()
                .and_then(|raw| d.object_by_uid(kreate_scene::Uid::from_raw(raw)))
        };
        let Some((id, object)) = id.and_then(|id| Some((id, d.object(id)?))) else {
            return Err(OpError::Failed("no object to tag".into()));
        };
        let text = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        let number = |v: f64| Some(v).filter(|v| v.is_finite() && *v > 0.0);
        let entity_uid = text(&params.entity_uid);
        let kind = text(&params.kind);
        let mut props = object.engineering_props.clone();
        props.stroke_mm = number(params.stroke_mm);
        props.power_kw = number(params.power_kw);
        props.material = text(&params.material);
        props.kynex_template = text(&params.kynex_template);
        if object.entity_uid == entity_uid
            && object.engineering_kind == kind
            && object.engineering_props == props
        {
            return Ok(OpResult::Cancelled);
        }
        if let Some(object) = doc.document_mut().object_mut(id) {
            object.entity_uid = entity_uid;
            object.engineering_kind = kind;
            object.engineering_props = props;
        }
        Ok(OpResult::Finished)
    }
}

#[cfg(test)]
mod tests {
    use crate::operator::{Context, OperatorRegistry};
    use crate::{History, PropertyMap, PropertyValue as V};
    use kreate_scene::Document;

    #[test]
    fn a_tag_is_one_step_and_undone_as_one() {
        let mut r = OperatorRegistry::new();
        crate::ops::register_builtin(&mut r);
        let (mut doc, mut h, ctx) = (Document::default(), History::new(), Context::default());
        h.dispatch(
            &r,
            &mut doc,
            &ctx,
            "object.add_primitive",
            &PropertyMap::new(),
        )
        .expect("a cube");
        let id = doc.selection.active.expect("active");
        let mut p = PropertyMap::new();
        p.set("kind", V::Text("cylinder".into()));
        p.set("stroke_mm", V::Float(250.0));
        let tag = |h: &mut History, doc: &mut Document| {
            h.dispatch(&r, doc, &ctx, "object.set_engineering", &p)
                .expect("tagged");
        };
        tag(&mut h, &mut doc);
        tag(&mut h, &mut doc);
        let o = doc.object(id).unwrap();
        assert_eq!(o.engineering_kind.as_deref(), Some("cylinder"));
        assert_eq!(o.engineering_props.stroke_mm, Some(250.0));
        assert_eq!(o.engineering_props.power_kw, None);
        assert_eq!(h.cursor(), 2, "the same again is no step");
        assert!(h.undo(&mut doc));
        assert!(doc.object(id).unwrap().engineering_kind.is_none());
    }
}
