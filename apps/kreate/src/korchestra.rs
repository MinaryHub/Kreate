//! Zero-Copy digital-twin integration with MinaryHub `KOrchestra Live Hub`.
//!
//! - Persists hub connection settings (`hub_url`, `project_id`, `bearer_token`)
//!   in `config_dir()/korchestra.json`.
//! - Pushes mechanical overlay patches (`POST <hub>/mcp/design` ->
//!   `twin.patch_layer` with `layer="mech"`) on save or manual sync (never
//!   during interactive viewport drags).
//! - Protects downstream electrical/control layers by calling
//!   `twin.orphan_entity` when a previously synced object is deleted.
//! - Stores incoming `notifications/twin_patch` updates from other departments
//!   (`cae`, `elec`, `ctrl`, `sim`, `doc`) so the Object Inspector can surface
//!   safety factors, PLC addresses/terminals, and simulation collisions live.
//! - Provides pure-Rust FIPS 180-4 SHA-256 hashing for `mhub.artifact_export`
//!   and `mhub.snapshot`.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use kreate_scene::document::{EngineeringProps, Object};
use kreate_scene::Document;
use serde_json::{json, Value};

/// Standard mechanical engineering kinds offered in the Object Inspector.
pub const ENGINEERING_KINDS: &[&str] = &[
    "", "cylinder", "motor", "conveyor", "robot", "sensor", "valve", "panel", "bracket", "fixture",
];

/// Saved KOrchestra Live Hub connection settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KOrchestraConfig {
    pub hub_url: String,
    pub project_id: u64,
    pub bearer_token: String,
}

impl KOrchestraConfig {
    pub fn is_configured(&self) -> bool {
        !self.hub_url.trim().is_empty() && self.project_id > 0
    }

    pub fn mcp_design_url(&self) -> String {
        format!("{}/mcp/design", self.hub_url.trim().trim_end_matches('/'))
    }
}

/// Loads KOrchestra settings from `path`, returning defaults when absent or invalid.
pub fn load_config(path: &Path) -> KOrchestraConfig {
    let Ok(text) = std::fs::read_to_string(path) else {
        return KOrchestraConfig::default();
    };
    let Ok(val) = serde_json::from_str::<Value>(&text) else {
        return KOrchestraConfig::default();
    };
    KOrchestraConfig {
        hub_url: val
            .get("hub_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        project_id: val
            .get("project_id")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
            })
            .unwrap_or(0),
        bearer_token: val
            .get("bearer_token")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    }
}

/// Saves KOrchestra settings atomically (owner-only permissions on Unix).
pub fn save_config(path: &Path, cfg: &KOrchestraConfig) -> Result<(), std::io::Error> {
    let payload = json!({
        "hub_url": cfg.hub_url,
        "project_id": cfg.project_id,
        "bearer_token": cfg.bearer_token,
    });
    let body = serde_json::to_string_pretty(&payload)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    crate::prefs::write_atomic(path, &body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Snapshot of one engineering object ready to be pushed to `layer:mech`.
#[derive(Clone, Debug, PartialEq)]
pub struct MechSyncItem {
    pub object_uid: u64,
    pub entity_uid: String,
    pub kind: String,
    pub display_name: String,
    pub cad_node_id: String,
    pub position_mm: [f64; 3],
    pub rotation_deg: [f64; 3],
    pub props: EngineeringProps,
}

impl MechSyncItem {
    pub fn to_patch_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("cad_node_id".into(), json!(self.cad_node_id));
        map.insert("object_uid".into(), json!(self.object_uid));
        map.insert("position_mm".into(), json!(self.position_mm));
        map.insert("rotation_deg".into(), json!(self.rotation_deg));
        if let Some(v) = self.props.stroke_mm {
            map.insert("stroke_mm".into(), json!(v));
        }
        if let Some(v) = self.props.power_kw {
            map.insert("power_kw".into(), json!(v));
        }
        if let Some(v) = self
            .props
            .material
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            map.insert("material".into(), json!(v));
        }
        if let Some(v) = self
            .props
            .kynex_template
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            map.insert("kynex_template".into(), json!(v));
        }
        if let Some(v) = self.props.mass_kg {
            map.insert("mass_kg".into(), json!(v));
        }
        if !self.props.mount_points.is_empty() {
            map.insert("mount_points".into(), json!(self.props.mount_points));
        }
        for (k, v) in &self.props.extra {
            if !k.trim().is_empty() {
                map.insert(k.clone(), json!(v));
            }
        }
        Value::Object(map)
    }
}

/// Ensures every object with a non-empty `engineering_kind` has a persisted
/// `entity_uid` stored on the object itself before saving `.kreate`.
pub fn ensure_entity_uids(doc: &mut Document) -> Vec<String> {
    let to_assign: Vec<(kreate_scene::ObjectId, String)> = doc
        .objects()
        .filter_map(|(id, o)| {
            let has_kind = o
                .engineering_kind
                .as_deref()
                .is_some_and(|k| !k.trim().is_empty());
            if !has_kind {
                return None;
            }
            let existing = o
                .entity_uid
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if existing.is_some() {
                return None;
            }
            o.resolved_entity_uid().map(|uid| (id, uid))
        })
        .collect();
    let mut assigned = Vec::with_capacity(to_assign.len());
    for (id, uid) in to_assign {
        if let Some(obj) = doc.object_mut(id) {
            obj.entity_uid = Some(uid.clone());
            assigned.push(uid);
        }
    }
    assigned
}

/// Collects all engineering-tagged objects from `doc` for `layer:mech` sync.
pub fn collect_mech_sync_items(doc: &Document) -> Vec<MechSyncItem> {
    let mut out = Vec::new();
    for (id, o) in doc.objects() {
        let Some(kind) = o
            .engineering_kind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(entity_uid) = o.resolved_entity_uid() else {
            continue;
        };
        let (position_mm, rotation_deg) = doc
            .object_world_pose_mm_deg(id)
            .unwrap_or(([0.0; 3], [0.0; 3]));
        let cad_node_id = doc
            .object_hierarchy_path(id)
            .unwrap_or_else(|| o.name.clone());
        out.push(MechSyncItem {
            object_uid: o.uid.raw(),
            entity_uid,
            kind: kind.to_string(),
            display_name: o.name.clone(),
            cad_node_id,
            position_mm,
            rotation_deg,
            props: o.engineering_props.clone(),
        });
    }
    out
}

/// Serializes `EngineeringProps` to a JSON object (empty map when unset).
pub fn engineering_props_to_json(props: &EngineeringProps) -> Value {
    let mut map = serde_json::Map::new();
    if let Some(v) = props.stroke_mm {
        map.insert("stroke_mm".into(), json!(v));
    }
    if let Some(v) = props.power_kw {
        map.insert("power_kw".into(), json!(v));
    }
    if let Some(v) = props
        .material
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("material".into(), json!(v));
    }
    if let Some(v) = props
        .kynex_template
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("kynex_template".into(), json!(v));
    }
    if let Some(v) = props.mass_kg {
        map.insert("mass_kg".into(), json!(v));
    }
    if !props.mount_points.is_empty() {
        map.insert("mount_points".into(), json!(props.mount_points));
    }
    for (k, v) in &props.extra {
        if !k.trim().is_empty() {
            map.insert(k.clone(), json!(v));
        }
    }
    Value::Object(map)
}

/// Builds a JSON-RPC 2.0 `tools/call` payload for KOrchestra `twin.patch_layer`.
pub fn build_patch_layer_request(id: u64, project_id: u64, item: &MechSyncItem) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": "twin.patch_layer",
            "arguments": {
                "project_id": project_id,
                "entity_uid": item.entity_uid,
                "kind": item.kind,
                "display_name": item.display_name,
                "layer": "mech",
                "patch": item.to_patch_json(),
            }
        }
    })
}

/// Builds a JSON-RPC 2.0 `tools/call` payload for KOrchestra `twin.orphan_entity`.
pub fn build_orphan_entity_request(
    id: u64,
    project_id: u64,
    entity_uid: &str,
    reason: &str,
) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": "twin.orphan_entity",
            "arguments": {
                "project_id": project_id,
                "entity_uid": entity_uid,
                "reason": reason,
            }
        }
    })
}

/// Result summary of one background KOrchestra synchronization batch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub patched: Vec<String>,
    pub orphaned: Vec<String>,
    pub errors: Vec<String>,
}

fn post_mcp_design(cfg: &KOrchestraConfig, payload: &Value) -> Result<(), String> {
    let url = cfg.mcp_design_url();
    let body = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    let auth = (!cfg.bearer_token.trim().is_empty())
        .then(|| format!("Bearer {}", cfg.bearer_token.trim()));
    let mut headers: Vec<(&str, &str)> = vec![("Content-Type", "application/json")];
    if let Some(ref auth_val) = auth {
        headers.push(("Authorization", auth_val.as_str()));
    }
    let (status, resp_text) = crate::http::post_text_with_status(
        &url,
        &headers,
        &body,
        Duration::from_secs(10),
        262_144,
    )?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status} from {url}: {}", resp_text.trim()));
    }
    if let Ok(parsed) = serde_json::from_str::<Value>(&resp_text) {
        if let Some(err) = parsed.get("error") {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("KOrchestra RPC error");
            return Err(msg.to_string());
        }
        if parsed.pointer("/result/isError") == Some(&json!(true)) {
            let msg = parsed
                .pointer("/result/content/0/text")
                .and_then(Value::as_str)
                .unwrap_or("KOrchestra tool error");
            return Err(msg.to_string());
        }
    }
    Ok(())
}

/// Sends `twin.patch_layer` for every `MechSyncItem` and `twin.orphan_entity`
/// for every deleted entity UID to `POST <hub_url>/mcp/design`.
pub fn push_mech_sync(
    cfg: &KOrchestraConfig,
    items: &[MechSyncItem],
    orphans: &[String],
    orphan_reason: &str,
) -> SyncReport {
    let mut report = SyncReport::default();
    if !cfg.is_configured() {
        return report;
    }
    let mut rpc_id = 1u64;
    for item in items {
        let req = build_patch_layer_request(rpc_id, cfg.project_id, item);
        rpc_id += 1;
        match post_mcp_design(cfg, &req) {
            Ok(()) => report.patched.push(item.entity_uid.clone()),
            Err(e) => report.errors.push(format!("{}: {e}", item.entity_uid)),
        }
    }
    for uid in orphans {
        let req = build_orphan_entity_request(rpc_id, cfg.project_id, uid, orphan_reason);
        rpc_id += 1;
        match post_mcp_design(cfg, &req) {
            Ok(()) => report.orphaned.push(uid.clone()),
            Err(e) => report.errors.push(format!("orphan {uid}: {e}")),
        }
    }
    report
}

/// Latest cross-department overlay layer data received via `notifications/twin_patch`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TwinLayerSummary {
    pub seq: u64,
    pub ts: u64,
    pub op: String,
    pub fields: serde_json::Map<String, Value>,
}

impl TwinLayerSummary {
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(Value::as_str)
    }

    pub fn get_f64(&self, key: &str) -> Option<f64> {
        self.fields.get(key).and_then(Value::as_f64)
    }

    pub fn get_u64(&self, key: &str) -> Option<u64> {
        self.fields
            .get(key)
            .and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|n| n.max(0) as u64)))
    }
}

/// Aggregated cross-department digital-twin state for one `entity_uid`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TwinEntityState {
    pub entity_uid: String,
    pub orphaned: bool,
    pub cae: Option<TwinLayerSummary>,
    pub elec: Option<TwinLayerSummary>,
    pub ctrl: Option<TwinLayerSummary>,
    pub sim: Option<TwinLayerSummary>,
    pub doc: Option<TwinLayerSummary>,
}

/// Merges one `notifications/twin_patch` params JSON object into `store`.
/// Returns the affected `entity_uid` when valid.
pub fn apply_twin_patch(
    store: &mut BTreeMap<String, TwinEntityState>,
    params: &Value,
) -> Option<String> {
    let entity_uid = params
        .get("entity_uid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let layer = params
        .get("layer")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let op = params
        .get("op")
        .and_then(Value::as_str)
        .unwrap_or("patch")
        .trim()
        .to_ascii_lowercase();
    let seq = params.get("seq").and_then(Value::as_u64).unwrap_or(0);
    let ts = params.get("ts").and_then(Value::as_u64).unwrap_or(0);

    let patch_val = params.get("patch_json").or_else(|| params.get("patch"));
    let patch_obj: Option<serde_json::Map<String, Value>> = match patch_val {
        Some(Value::Object(m)) => Some(m.clone()),
        Some(Value::String(s)) => serde_json::from_str::<Value>(s)
            .ok()
            .and_then(|v| v.as_object().cloned()),
        _ => None,
    };

    let entry = store
        .entry(entity_uid.clone())
        .or_insert_with(|| TwinEntityState {
            entity_uid: entity_uid.clone(),
            ..Default::default()
        });

    if op == "orphan" {
        entry.orphaned = true;
    } else if op == "upsert" || op == "rebind" {
        entry.orphaned = false;
    }

    let slot = match layer.as_str() {
        "cae" => Some(&mut entry.cae),
        "elec" => Some(&mut entry.elec),
        "ctrl" => Some(&mut entry.ctrl),
        "sim" => Some(&mut entry.sim),
        "doc" => Some(&mut entry.doc),
        _ => None,
    };
    if let Some(slot) = slot {
        let summary = slot.get_or_insert_with(TwinLayerSummary::default);
        if seq >= summary.seq {
            summary.seq = seq;
            summary.ts = ts;
            summary.op = op;
        }
        if let Some(obj) = patch_obj {
            for (k, v) in obj {
                summary.fields.insert(k, v);
            }
        }
    }
    Some(entity_uid)
}

/// Looks up cross-department twin state for `object` in `store`.
pub fn twin_state_for_object<'a>(
    store: &'a BTreeMap<String, TwinEntityState>,
    object: &Object,
) -> Option<&'a TwinEntityState> {
    if let Some(uid) = object.resolved_entity_uid() {
        if let Some(found) = store.get(&uid) {
            return Some(found);
        }
    }
    if !object.uid.is_none() {
        let num = object.uid.raw().to_string();
        if let Some(found) = store.get(&num) {
            return Some(found);
        }
    }
    store.get(&object.name)
}

/// Computes lowercase hex SHA-256 digest (FIPS 180-4) with zero external crates.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).next_multiple_of(64));
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_scene::document::ObjectData;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn config_round_trips_on_disk() {
        let path = std::env::temp_dir().join(format!("korchestra-cfg-{}.json", std::process::id()));
        let cfg = KOrchestraConfig {
            hub_url: "http://127.0.0.1:8070/".into(),
            project_id: 7,
            bearer_token: "secret-token".into(),
        };
        save_config(&path, &cfg).unwrap();
        let loaded = load_config(&path);
        assert_eq!(loaded, cfg);
        assert!(loaded.is_configured());
        assert_eq!(loaded.mcp_design_url(), "http://127.0.0.1:8070/mcp/design");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn twin_patch_merges_cae_elec_sim_layers_and_orphan() {
        let mut store = BTreeMap::new();
        apply_twin_patch(
            &mut store,
            &json!({
                "ts": 1764400000000u64,
                "seq": 10,
                "project_id": 1,
                "entity_uid": "ent:cyl_stopper_01",
                "layer": "cae",
                "op": "patch",
                "patch_json": {
                    "safety_factor": 1.35,
                    "max_von_mises_mpa": 182.5,
                    "verdict": "fail"
                }
            }),
        );
        apply_twin_patch(
            &mut store,
            &json!({
                "seq": 11,
                "entity_uid": "ent:cyl_stopper_01",
                "layer": "elec",
                "op": "patch",
                "patch_json": {
                    "plc_channel": "DO0.0 / DI0.0,DI0.1",
                    "terminal": "TB1-12",
                    "voltage": "24VDC"
                }
            }),
        );
        apply_twin_patch(
            &mut store,
            &json!({
                "seq": 12,
                "entity_uid": "ent:cyl_stopper_01",
                "layer": "sim",
                "op": "patch",
                "patch_json": {
                    "collisions": 2,
                    "uph": 128.0
                }
            }),
        );
        let st = store.get("ent:cyl_stopper_01").unwrap();
        assert!(!st.orphaned);
        assert_eq!(
            st.cae.as_ref().unwrap().get_f64("safety_factor"),
            Some(1.35)
        );
        assert_eq!(
            st.elec.as_ref().unwrap().get_str("terminal"),
            Some("TB1-12")
        );
        assert_eq!(
            st.elec.as_ref().unwrap().get_str("plc_channel"),
            Some("DO0.0 / DI0.0,DI0.1")
        );
        assert_eq!(st.sim.as_ref().unwrap().get_u64("collisions"), Some(2));
    }

    #[test]
    fn push_mech_sync_posts_patch_layer_and_orphan_entity_to_mcp_design() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = std::thread::spawn(move || {
            let mut received = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut raw = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut expected_total: Option<usize> = None;
                loop {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&chunk[..n]);
                    if expected_total.is_none() {
                        if let Some(hdr_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let hdrs = String::from_utf8_lossy(&raw[..hdr_end]);
                            let content_len = hdrs
                                .lines()
                                .find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    k.eq_ignore_ascii_case("content-length")
                                        .then(|| v.trim().parse::<usize>().ok())
                                        .flatten()
                                })
                                .unwrap_or(0);
                            expected_total = Some(hdr_end + 4 + content_len);
                        }
                    }
                    if expected_total.is_some_and(|total| raw.len() >= total) {
                        break;
                    }
                }
                let req = String::from_utf8_lossy(&raw).into_owned();
                received.push(req);
                let resp_body = r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
            received
        });

        let mut doc = Document::new();
        let mut cyl = Object::new("Stopper01", ObjectData::Empty);
        cyl.transform.translation = glam::DVec3::new(0.25, 0.2, 0.0);
        cyl.engineering_kind = Some("cylinder".into());
        cyl.entity_uid = Some("ent:cyl_stopper_01".into());
        cyl.engineering_props = EngineeringProps {
            stroke_mm: Some(80.0),
            material: Some("SUS304".into()),
            ..Default::default()
        };
        doc.add_object(cyl);

        let items = collect_mech_sync_items(&doc);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].position_mm, [250.0, 200.0, 0.0]);

        let cfg = KOrchestraConfig {
            hub_url: format!("http://{addr}"),
            project_id: 3,
            bearer_token: "tok-xyz".into(),
        };
        let report = push_mech_sync(
            &cfg,
            &items,
            &["ent:old_motor_02".to_string()],
            "Deleted in Kreate",
        );
        let received = server.join().unwrap();

        assert_eq!(report.patched, vec!["ent:cyl_stopper_01"]);
        assert_eq!(report.orphaned, vec!["ent:old_motor_02"]);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(received[0].starts_with("POST /mcp/design "));
        assert!(received[0].contains("Bearer tok-xyz"));
        assert!(received[0].contains("twin.patch_layer"));
        assert!(received[0].contains("\"layer\":\"mech\""));
        assert!(received[1].contains("twin.orphan_entity"));
        assert!(received[1].contains("ent:old_motor_02"));
    }
}
