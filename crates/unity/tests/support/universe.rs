//! A small export that holds every kind of thing the format has and that the
//! validator accepts: the base of the failure-code table (`tests/codes.rs`).
//! Every document is JSON text written by hand here, from the spec's tables
//! alone; the binaries are built with the crate's own container writer.

use std::path::{Path, PathBuf};

use trino_unity::json::{self, Value};
use trino_unity::sha256;
use trino_unity::tuxb::{self, Elem};

pub const SCENE: &str = "11111111111111111111111111111111";
pub const MESHES: &str = "22222222222222222222222222222222";
pub const PREFAB: &str = "33333333333333333333333333333333";
pub const MODEL: &str = "44444444444444444444444444444444";
pub const CONTROLLER: &str = "55555555555555555555555555555555";
pub const MATERIALS: &str = "66666666666666666666666666666666";
pub const TEXTURES: &str = "77777777777777777777777777777777";
pub const AUDIO: &str = "88888888888888888888888888888888";
pub const DATA: &str = "99999999999999999999999999999999";
pub const SCRIPT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

pub const SCENE_FILE: &str = "scenes/Main.11111111111111111111111111111111.json";
pub const MESHES_FILE: &str = "meshes/Tri.22222222222222222222222222222222.json";
pub const PREFAB_FILE: &str = "prefabs/Thing.33333333333333333333333333333333.json";
pub const MODEL_FILE: &str = "models/Rig.44444444444444444444444444444444.json";
pub const CONTROLLER_FILE: &str = "controllers/Ctl.55555555555555555555555555555555.json";
pub const MATERIALS_FILE: &str = "materials/Mat.66666666666666666666666666666666.json";
pub const TEXTURES_FILE: &str = "textures/Tex.77777777777777777777777777777777.json";
pub const AUDIO_FILE: &str = "audio/Beep.88888888888888888888888888888888.json";
pub const DATA_FILE: &str = "data/Data.99999999999999999999999999999999.json";
pub const IMAGE: &str = "textures/Tex.77777777777777777777777777777777.png";
pub const SOUND: &str = "audio/Beep.88888888888888888888888888888888.ogg";

fn j(text: &str) -> Value {
    json::parse(text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

fn r(text: &str) -> String {
    text.replace("@S@", SCENE)
        .replace("@MD@", MESHES)
        .replace("@PF@", PREFAB)
        .replace("@MO@", MODEL)
        .replace("@CT@", CONTROLLER)
        .replace("@MA@", MATERIALS)
        .replace("@TX@", TEXTURES)
        .replace("@AU@", AUDIO)
        .replace("@DT@", DATA)
        .replace("@SC@", SCRIPT)
}

fn le(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn le16(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn le32(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

const POSITIONS: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

/// The mesh binary of a triangle.
pub fn triangle() -> Vec<u8> {
    tuxb::encode(
        tuxb::KIND_MESH,
        &[
            (b"POS ", Elem::F32, 3, 0, &le(&POSITIONS)),
            (b"IDX ", Elem::U32, 1, 0, &le32(&[0, 1, 2])),
        ],
    )
}

/// The mesh binary of a triangle skinned to one bone.
pub fn skinned_triangle() -> Vec<u8> {
    let bind = le(&[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    tuxb::encode(
        tuxb::KIND_MESH,
        &[
            (b"POS ", Elem::F32, 3, 0, &le(&POSITIONS)),
            (b"IDX ", Elem::U32, 1, 0, &le32(&[0, 1, 2])),
            (b"BIX ", Elem::U16, 1, 0, &le16(&[0, 0, 0])),
            (b"BWT ", Elem::F32, 1, 0, &le(&[1.0, 1.0, 1.0])),
            (b"BIND", Elem::F32, 12, 0, &bind),
        ],
    )
}

/// 31 frames of two joints at rest.
pub fn clip_samples() -> Vec<u8> {
    let rest = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    let all: Vec<f32> = rest.iter().cycle().take(10 * 2 * 31).copied().collect();
    tuxb::encode(tuxb::KIND_CLIP, &[(b"TRS ", Elem::F32, 10, 0, &le(&all))])
}

/// An unused binary (a mesh nobody names).
pub fn spare() -> Vec<u8> {
    tuxb::encode(
        tuxb::KIND_MESH,
        &[(b"POS ", Elem::F32, 3, 0, &le(&[5.0, 5.0, 5.0]))],
    )
}

/// A PNG's signature and header: 32 x 16.
pub fn png() -> Vec<u8> {
    let mut b = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    b.extend(b"IHDR");
    b.extend(32u32.to_be_bytes());
    b.extend(16u32.to_be_bytes());
    b.extend([8, 6, 0, 0, 0]);
    b
}

fn collider(extra: &str) -> String {
    format!(
        r#"{{"is_trigger": false, "material": null, "include_layers": 0, "exclude_layers": 0,
            "layer_override_priority": 0, {extra}}}"#
    )
}

const BOUNDS: &str = r#"{"center": [0.5, 0.5, 0], "extents": [0.5, 0.5, 0]}"#;

fn renderer(extra: &str) -> String {
    format!(
        r#"{{"cast_shadows": "on", "receive_shadows": true, "light_probes": "blend_probes",
            "reflection_probes": "blend_probes", "lightmap_index": -1,
            "lightmap_scale_offset": [1, 1, 0, 0], "sorting_layer_id": 0, "sorting_order": 0,
            "rendering_layer_mask": 1, "bounds_world": {BOUNDS}, "bounds_local": {BOUNDS},
            {extra}}}"#
    )
}

const MESH_REF: &str = r#"{"file_id": "4300000", "guid": "@MD@", "type": "UnityEngine.Mesh"}"#;
const SKIN_REF: &str = r#"{"file_id": "4300002", "guid": "@MD@", "type": "UnityEngine.Mesh"}"#;
const MAT_REF: &str = r#"{"file_id": "2100000", "guid": "@MA@", "type": "UnityEngine.Material"}"#;
const CLIP_REF: &str =
    r#"{"file_id": "7400000", "guid": "@MO@", "type": "UnityEngine.AnimationClip"}"#;
const TEX_REF: &str = r#"{"file_id": "2800000", "guid": "@TX@", "type": "UnityEngine.Texture2D"}"#;

const IDENTITY: &str = "[1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0]";
const LOCAL_IDENTITY: &str = r#"{"t": [0, 0, 0], "r": [0, 0, 0, 1], "s": [1, 1, 1]}"#;

fn object(id: &str, name: &str, path: &str, parent: &str, extra: &str) -> String {
    format!(
        r#"{{"id": "{id}", "name": "{name}", "path": "{path}", "parent": {parent},
            "local": {LOCAL_IDENTITY}, "world": {IDENTITY}{extra}}}"#
    )
}

fn scene() -> Value {
    let plain = [
        format!(
            r#"{{"id": "11-0", "kind": "box_collider", "type": "UnityEngine.BoxCollider",
               "props": {}}}"#,
            collider(r#""center": [0, 0, 0], "size": [1, 1, 1]"#)
        ),
        r#"{"id": "12-0", "kind": "rigidbody", "type": "UnityEngine.Rigidbody",
            "props": {"mass": 1, "linear_damping": 0, "angular_damping": 0.05, "use_gravity": true,
                      "is_kinematic": false, "interpolation": "none",
                      "collision_detection": "discrete", "constraints": 0,
                      "automatic_center_of_mass": true, "center_of_mass": [0, 0, 0]}}"#
            .into(),
        r#"{"id": "13-0", "kind": "light", "type": "UnityEngine.Light", "enabled": true,
            "props": {"type": "point", "color": [1, 1, 1, 1], "intensity": 1.5,
                      "bounce_intensity": 1, "range": 10, "spot_angle": 30,
                      "inner_spot_angle": 21.8, "shadows": "soft", "shadow_strength": 1,
                      "shadow_bias": 0.05, "shadow_normal_bias": 0.4, "shadow_near_plane": 0.2,
                      "culling_mask": 4294967295, "mode": "mixed", "use_color_temperature": false,
                      "color_temperature": 6570, "cookie": null, "area_size": [1, 1]},
            "fields": []}"#
            .into(),
        r#"{"id": "14-0", "kind": "camera", "type": "UnityEngine.Camera", "enabled": true,
            "props": {"orthographic": false, "orthographic_size": 5, "field_of_view": 60,
                      "near": 0.3, "far": 1000, "clear_flags": "skybox",
                      "background": [0.19, 0.3, 0.47, 0], "culling_mask": 4294967295, "depth": -1,
                      "rect": [0, 0, 1, 1], "target_texture": null, "allow_hdr": true},
            "fields": []}"#
            .into(),
        r#"{"id": "15-0", "kind": "lod_group", "type": "UnityEngine.LODGroup", "enabled": true,
            "props": {"fade_mode": "none", "animate_cross_fading": false, "size": 2,
                      "local_reference_point": [0, 0, 0],
                      "lods": [{"screen_relative_height": 0.5, "fade_transition_width": 0,
                                "renderers": [null]}]},
            "fields": []}"#
            .into(),
        r#"{"id": "16-0", "kind": "animator", "type": "UnityEngine.Animator", "enabled": true,
            "props": {"controller": {"file_id": "9100000", "guid": "@CT@",
                                     "type": "UnityEditor.Animations.AnimatorController"},
                      "avatar": {"file_id": "9000000", "guid": "@MO@", "type": "UnityEngine.Avatar"},
                      "apply_root_motion": false, "update_mode": "normal",
                      "culling_mode": "always_animate"},
            "fields": []}"#
            .into(),
        r#"{"id": "17-0", "kind": "audio_source", "type": "UnityEngine.AudioSource",
            "enabled": true,
            "props": {"clip": {"file_id": "8300000", "guid": "@AU@", "type": "UnityEngine.AudioClip"},
                      "volume": 1, "pitch": 1, "loop": false, "play_on_awake": true, "mute": false,
                      "priority": 128, "spatial_blend": 0, "min_distance": 1, "max_distance": 500,
                      "rolloff": "logarithmic", "output": null},
            "fields": []}"#
            .into(),
        r#"{"id": "18-0", "kind": "script", "type": "Game.Thing", "enabled": true,
            "script": {"guid": "@SC@", "file_id": "11500000", "class": "Game.Thing",
                       "assembly": "Game", "path": "Assets/Game/Thing.cs"},
            "fields": [{"kind": "int", "name": "_count", "type": "int", "value": 3},
                       {"kind": "ref", "name": "_other", "type": "PPtr<$BoxCollider>",
                        "value": {"component": "11-0", "object": "10-0",
                                  "type": "UnityEngine.BoxCollider"}}]}"#
            .into(),
        r#"{"id": "19-0", "kind": "other", "type": "UnityEngine.ParticleSystem", "fields": []}"#
            .into(),
        r#"{"id": null, "kind": "missing_script", "type": "UnityEngine.MonoBehaviour"}"#.into(),
    ]
    .join(",");

    let colliders = [
        format!(
            r#"{{"id": "51-0", "kind": "sphere_collider", "type": "UnityEngine.SphereCollider",
               "props": {}}}"#,
            collider(r#""center": [0, 0, 0], "radius": 0.5"#)
        ),
        format!(
            r#"{{"id": "52-0", "kind": "capsule_collider", "type": "UnityEngine.CapsuleCollider",
               "props": {}}}"#,
            collider(r#""center": [0, 0, 0], "radius": 0.5, "height": 2, "direction": 1"#)
        ),
        format!(
            r#"{{"id": "53-0", "kind": "mesh_collider", "type": "UnityEngine.MeshCollider",
               "props": {}}}"#,
            collider(&format!(
                r#""mesh": {MESH_REF}, "convex": true, "cooking_options": 14"#
            ))
        ),
        r#"{"id": "54-0", "kind": "character_controller", "type": "UnityEngine.CharacterController",
            "props": {"center": [0, 1, 0], "radius": 0.5, "height": 2, "slope_limit": 45,
                      "step_offset": 0.3, "skin_width": 0.08, "min_move_distance": 0.001},
            "fields": []}"#
            .into(),
    ]
    .join(",");

    let objects = [
        object(
            "10-0",
            "Plain",
            "Plain",
            "null",
            &format!(r#", "components": [{plain}]"#),
        ),
        // A parent at (1, 0, 0) turned 90 degrees about Y and scaled by 2; the
        // child is one unit along its Z, which is world X.
        r#"{"id": "20-0", "name": "Turned", "path": "Turned", "parent": null,
            "local": {"t": [1, 0, 0], "r": [0, 0.707106769, 0, 0.707106769], "s": [2, 2, 2]},
            "world": [0, 0, 2, 1, 0, 2, 0, 0, -2, 0, 0, 0]}"#
            .to_string(),
        format!(
            r#"{{"id": "21-0", "name": "Child", "path": "Turned/Child", "parent": "20-0",
               "local": {{"t": [0, 0, 1], "r": [0, 0, 0, 1], "s": [1, 1, 1]}},
               "world": [0, 0, 2, 3, 0, 2, 0, 0, -2, 0, 0, 0],
               "components": [
                 {{"id": "22-0", "kind": "mesh_filter", "type": "UnityEngine.MeshFilter",
                   "props": {{"mesh": {MESH_REF}}}}},
                 {{"id": "23-0", "kind": "mesh_renderer", "type": "UnityEngine.MeshRenderer",
                   "enabled": true, "props": {}}}]}}"#,
            renderer(&format!(r#""materials": [{MAT_REF}]"#))
        ),
        object(
            "30-0",
            "Skin",
            "Skin",
            "null",
            &format!(
                r#", "components": [
                 {{"id": "31-0", "kind": "skinned_mesh_renderer",
                   "type": "UnityEngine.SkinnedMeshRenderer", "enabled": true, "props": {}}}]"#,
                renderer(&format!(
                    r#""materials": [{MAT_REF}], "mesh": {SKIN_REF},
                       "bones": [{{"object": "32-0", "type": "UnityEngine.GameObject"}}],
                       "root_bone": {{"object": "32-0", "type": "UnityEngine.GameObject"}},
                       "quality": 0, "update_when_offscreen": false, "blend_shape_weights": []"#
                ))
            ),
        ),
        object("32-0", "Bone", "Skin/Bone", "\"30-0\"", ""),
        object(
            "40-0",
            "Inst",
            "Inst",
            "null",
            r#", "prefab": {"root": "40-0", "source": "7000"},
               "instance": {
                 "asset": {"file_id": "7000", "guid": "@PF@", "type": "UnityEngine.GameObject"},
                 "asset_kind": "prefab",
                 "modifications": [
                   {"target": {"file_id": "7000", "guid": "@PF@", "type": "UnityEngine.GameObject"},
                    "target_path": "", "property": "m_Name", "value": "Inst", "object": null}],
                 "added_objects": ["41-0"], "added_components": [],
                 "removed_components": [], "removed_objects": [],
                 "orphan_modifications": [{"property": "m_Gone", "value": "1", "object": null}]}"#,
        ),
        object("41-0", "Added", "Inst/Added", "\"40-0\"", ""),
        object(
            "50-0",
            "Colliders",
            "Colliders",
            "null",
            &format!(r#", "components": [{colliders}]"#),
        ),
        r#"{"id": "60-0", "name": "Ui", "path": "Ui", "parent": null,
            "local": {"t": [0, 0, 0], "r": [0, 0, 0, 1], "s": [1, 1, 1]},
            "world": [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0],
            "active": false, "layer": 5, "tag": "MainCamera", "static_flags": 65,
            "rect": {"anchor_min": [0, 0], "anchor_max": [1, 1], "anchored_position": [0, 0],
                     "size_delta": [0, 0], "pivot": [0.5, 0.5]}}"#
            .to_string(),
    ]
    .join(",");

    let mut v = j(&r(&format!(
        r#"{{"kind": "scenes", "guid": "@S@", "path": "Assets/Game/Main.unity",
            "importer": "DefaultImporter", "lighting": null, "objects": [{objects}],
            "render_settings": null}}"#
    )));
    set_member(&mut v, "render_settings", super::render_settings());
    v
}

pub fn set_member(object: &mut Value, key: &str, value: Value) {
    if let Value::Obj(members) = object {
        for (k, v) in members.iter_mut() {
            if k == key {
                *v = value;
                return;
            }
        }
        members.push((key.to_string(), value));
    }
}

fn prefab() -> Value {
    j(&r(
        r#"{"kind": "prefabs", "guid": "@PF@", "path": "Assets/Game/Thing.prefab",
            "importer": "DefaultImporter", "main": "7000",
            "objects": [{"id": "7000", "name": "Thing", "path": "Thing", "parent": null,
                         "local": {"t": [0, 0, 0], "r": [0, 0, 0, 1], "s": [1, 1, 1]},
                         "world": [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0]}]}"#,
    ))
}

fn meshes() -> Value {
    let entry = |id: &str, hash: &str, bones: u32| {
        format!(
            r#"{{"file_id": "{id}", "name": "Tri", "origin": "asset", "data": "{hash}",
               "vertex_count": 3, "index_count": 3, "source_index_format": 16,
               "bounds": {BOUNDS},
               "submeshes": [{{"index_start": 0, "index_count": 3, "topology": "triangles",
                               "bounds": {BOUNDS}}}],
               "bones_per_vertex": {bones}, "bind_pose_count": {bones}, "readable": true}}"#
        )
    };
    j(&r(&format!(
        r#"{{"kind": "meshes", "guid": "@MD@", "path": "Assets/Game/Tri.asset",
            "importer": "NativeFormatImporter", "main": "4300000",
            "meshes": [{}, {}]}}"#,
        entry("4300000", &sha256::bin_name(&triangle()), 0),
        entry("4300002", &sha256::bin_name(&skinned_triangle()), 1),
    )))
}

fn model() -> Value {
    j(&r(&format!(
        r#"{{"kind": "models", "guid": "@MO@", "path": "Assets/Game/Rig.fbx",
            "importer": "ModelImporter", "main": "100",
            "model_import": {{"global_scale": 1, "file_scale": 1, "use_file_scale": true,
                              "use_file_units": true, "bake_axis_conversion": false,
                              "animation_type": "generic", "source_avatar": null,
                              "import_blend_shapes": true, "import_animation": true,
                              "weld_vertices": true, "optimize_bones": false,
                              "mesh_compression": "off", "index_format": "auto",
                              "normals": "import", "tangents": "calculate_mikk",
                              "material_import_mode": "import_standard",
                              "max_bones_per_vertex": 4,
                              "external_objects": [{{"type": "UnityEngine.Material", "name": "M",
                                                    "target": {MAT_REF}}}]}},
            "objects": [{}, {}],
            "avatars": [{{"file_id": "9000000", "name": "RigAvatar", "is_human": true,
                         "is_valid": true, "root_motion_bone": "Rig",
                         "human": [{{"human": "Hips", "bone": "Rig"}}],
                         "skeleton": [{{"name": "Rig", "t": [0, 0, 0], "r": [0, 0, 0, 1],
                                       "s": [1, 1, 1]}}],
                         "settings": {{"arm_stretch": 0.05, "leg_stretch": 0.05,
                                      "upper_arm_twist": 0.5, "lower_arm_twist": 0.5,
                                      "upper_leg_twist": 0.5, "lower_leg_twist": 0.5,
                                      "feet_spacing": 0, "translation_dof": false}}}}],
            "clips": [{{"file_id": "7400000", "name": "Walk", "length": 1, "frame_rate": 30,
                       "loop": true, "loop_pose": false, "wrap_mode": "loop", "legacy": false,
                       "human_motion": false, "has_root_curves": false,
                       "has_motion_curves": false, "cycle_offset": 0.25, "skipped_curves": 2,
                       "root": {{"keep_original_orientation": true,
                                "keep_original_position_y": true,
                                "keep_original_position_xz": false, "loop_blend_orientation": false,
                                "loop_blend_position_y": false, "loop_blend_position_xz": false,
                                "height_from_feet": false, "mirror": false,
                                "orientation_offset_y": 0, "level": 0}},
                       "average_speed": [0, 0, 1], "average_angular_speed": 0,
                       "events": [{{"time": 0.5, "function": "Step", "float": 0, "int": 0,
                                   "string": "", "object": null}}],
                       "curves": [{{"path": "Rig", "component_type": "UnityEngine.Transform",
                                   "property": "custom",
                                   "curve": {{"keys": [[0, 0, 0, 0, 0, 0, 0],
                                                      [1, 1, "Infinity", "Infinity", 0, 0, 0]],
                                             "post_wrap": 8, "pre_wrap": 8}}}},
                                  {{"path": "Rig", "component_type": "UnityEngine.MeshRenderer",
                                   "property": "m_Materials",
                                   "object_keys": [{{"time": 0, "value": {MAT_REF}}}]}}],
                       "samples": [{{"rig": {{"file_id": "100", "guid": "@MO@",
                                             "type": "UnityEngine.GameObject"}},
                                    "joints": ["100", "101"], "frame_count": 31,
                                    "data": "{}", "missing_paths": ["Gone"]}}]}}]}}"#,
        object("100", "Rig", "Rig", "null", ""),
        object("101", "Joint", "Rig/Joint", "\"100\"", ""),
        sha256::bin_name(&clip_samples()),
    )))
}

const TRANSITION: &str = r#"{"to_state": "Walk", "to_machine": null, "to_exit": false,
    "conditions": [{"parameter": "Speed", "mode": "greater", "threshold": 0.1}],
    "mute": false, "solo": false, "has_exit_time": false, "exit_time": 0.75,
    "fixed_duration": true, "duration": 0.25, "offset": 0, "interruption": "none",
    "ordered_interruption": true, "can_transition_to_self": false}"#;

fn state(name: &str, motion: &str, transitions: &str) -> String {
    format!(
        r#"{{"name": "{name}", "tag": "", "motion": {motion}, "speed": 1, "cycle_offset": 0,
            "speed_parameter": "", "time_parameter": "", "cycle_offset_parameter": "",
            "mirror_parameter": "", "mirror": false, "write_defaults": true, "foot_ik": false,
            "position": [0, 0], "transitions": [{transitions}], "behaviours": []}}"#
    )
}

fn machine(name: &str, default: &str, states: &str, machines: &str, extra: &str) -> String {
    format!(
        r#"{{"name": "{name}", "default_state": {default}, "states": [{states}],
            "machines": [{machines}], "any_state_transitions": [{extra}],
            "entry_transitions": [], "exit_transitions": [], "behaviours": []}}"#
    )
}

fn controller() -> Value {
    let tree = format!(
        r#"{{"blend_tree": {{"name": "BT", "type": "simple_1d", "parameter": "Speed",
            "parameter_y": "", "automatic_thresholds": true, "min_threshold": 0,
            "max_threshold": 1, "children": [{{"motion": {{"clip": {CLIP_REF}}}, "threshold": 0,
            "position": [0, 0], "time_scale": 1, "cycle_offset": 0, "direct_parameter": "",
            "mirror": false}}]}}}}"#
    );
    let sub = machine("Sub", "\"Inner\"", &state("Inner", "null", ""), "", "");
    let base = machine(
        "Base",
        "\"Idle\"",
        &[
            state("Idle", &tree, TRANSITION),
            state("Walk", &format!(r#"{{"clip": {CLIP_REF}}}"#), ""),
        ]
        .join(","),
        &sub,
        TRANSITION,
    );
    j(&r(&format!(
        r#"{{"kind": "controllers", "guid": "@CT@", "path": "Assets/Game/Ctl.controller",
            "importer": "NativeFormatImporter", "main": "9100000",
            "controllers": [{{"file_id": "9100000", "name": "Ctl",
              "parameters": [{{"name": "Speed", "type": "float", "default_float": 0}},
                             {{"name": "Jump", "type": "trigger"}}],
              "layers": [
                {{"name": "Base", "default_weight": 0, "blending": "override",
                  "avatar_mask": null, "ik_pass": false, "synced_layer": -1,
                  "state_overrides": [], "machine": {base}}},
                {{"name": "Sync", "default_weight": 1, "blending": "additive",
                  "avatar_mask": null, "ik_pass": false, "synced_layer": 0,
                  "state_overrides": [{{"state": "Walk", "motion": {{"clip": {CLIP_REF}}},
                                       "behaviours": []}}],
                  "machine": null}}]}}]}}"#
    )))
}

fn materials() -> Value {
    j(&r(&format!(
        r#"{{"kind": "materials", "guid": "@MA@", "path": "Assets/Game/Mat.mat",
            "importer": "NativeFormatImporter", "main": "2100000",
            "materials": [{{"file_id": "2100000", "name": "Mat",
              "shader": {{"name": "Universal Render Pipeline/Lit", "ref": null}},
              "render_queue": 2000, "custom_render_queue": -1, "keywords": ["_EMISSION"],
              "disabled_passes": ["MOTIONVECTORS"], "instancing": false, "double_sided_gi": false,
              "tags": [{{"name": "RenderType", "value": "Opaque"}}],
              "properties": [
                {{"name": "_BaseColor", "type": "color", "flags": ["main_color"],
                  "value": [1, 1, 1, 1]}},
                {{"name": "_Vec", "type": "vector", "flags": [], "value": [0, 1, 2, 3]}},
                {{"name": "_Cutoff", "type": "float", "flags": [], "value": 0.5}},
                {{"name": "_Smoothness", "type": "range", "flags": [], "value": 0.5,
                  "min": 0, "max": 1}},
                {{"name": "_Mode", "type": "int", "flags": [], "value": 2}},
                {{"name": "_BaseMap", "type": "texture", "flags": ["main_texture"],
                  "texture": {TEX_REF}, "scale": [1, 1], "offset": [0, 0], "dimension": "2d"}}],
              "state": {{"cull": "back", "z_write": true, "z_test": "less_equal",
                         "src_blend": "one", "dst_blend": "zero", "src_blend_alpha": null,
                         "dst_blend_alpha": null, "alpha_clip": false, "cutoff": 0.5}},
              "urp": {{"surface": "opaque", "blend": "alpha", "double_sided": false,
                       "base_color": [1, 1, 1, 1],
                       "base_map": {{"texture": {TEX_REF}, "scale": [1, 1], "offset": [0, 0]}},
                       "metallic": 0, "smoothness": 0.5, "bump_scale": 1,
                       "occlusion_strength": 1, "normal_map": null, "metallic_gloss_map": null,
                       "occlusion_map": null, "emission_map": null, "emission": true,
                       "emission_color": [0, 0, 0, 1], "receive_shadows": true,
                       "queue_offset": 0}}}}]}}"#
    )))
}

fn textures() -> Value {
    j(&r(&format!(
        r#"{{"kind": "textures", "guid": "@TX@", "path": "Assets/Game/Tex.png",
            "importer": "TextureImporter", "main": "2800000",
            "texture_import": {{"type": "sprite", "shape": "2d", "srgb": true,
              "alpha_source": "from_input", "alpha_is_transparency": true, "mipmaps": false,
              "filter": "bilinear", "wrap_u": "repeat", "wrap_v": "clamp", "wrap_w": "mirror",
              "aniso": 1, "max_size": 8, "npot_scale": "to_nearest", "compression": "compressed",
              "readable": false, "sprite_mode": "multiple", "pixels_per_unit": 100,
              "platforms": [{{"target": "Android", "overridden": true, "max_size": 16,
                             "format": "ASTC_6x6", "compression": "compressed"}}]}},
            "textures": [{{"file_id": "2800000", "name": "Tex", "image": "{IMAGE}",
                          "image_origin": "source", "width": 8, "height": 4, "source_width": 32,
                          "source_height": 16, "format": "RGBA32", "mip_count": 1}}],
            "sprites": [{{"file_id": "21300000", "name": "Tex_0", "texture": {TEX_REF},
                         "rect": [0, 0, 16, 16], "pivot": [0.5, 0.5], "border": [0, 0, 0, 0],
                         "pixels_per_unit": 100}}]}}"#
    )))
}

fn audio() -> Value {
    j(&r(&format!(
        r#"{{"kind": "audio", "guid": "@AU@", "path": "Assets/Game/Beep.ogg",
            "importer": "AudioImporter", "main": "8300000",
            "audio_import": {{"force_to_mono": false, "load_in_background": false,
              "ambisonic": false, "preload": true, "load_type": "decompress_on_load",
              "compression_format": "vorbis", "quality": 0.5,
              "sample_rate_setting": "preserve_sample_rate", "sample_rate_override": 44100}},
            "audio": [{{"file_id": "8300000", "name": "Beep", "file": "{SOUND}", "channels": 1,
                       "frequency": 44100, "samples": 8820, "length": 0.2}}]}}"#
    )))
}

/// Every `kind` of §6.3.
fn data() -> Value {
    let all = format!(
        r#"[
          {{"kind": "int", "name": "i", "type": "int", "value": 7}},
          {{"kind": "int", "name": "big", "type": "ulong", "value": 18446744073709551615}},
          {{"kind": "char", "name": "c", "type": "char", "value": 65}},
          {{"kind": "bool", "name": "b", "type": "bool", "value": true}},
          {{"kind": "string", "name": "s", "type": "string", "value": "text"}},
          {{"kind": "float", "name": "f", "type": "float", "value": 1.5}},
          {{"kind": "float", "name": "d", "type": "double", "value": 0.1}},
          {{"kind": "enum", "name": "e", "type": "Enum", "enum_type": "Game.Mode",
            "value": {{"name": "Patrol", "value": 1}}}},
          {{"kind": "enum", "name": "flags", "type": "Enum", "value": {{"name": null, "value": 6}}}},
          {{"kind": "layer_mask", "name": "mask", "type": "LayerMask", "value": 4294967295}},
          {{"kind": "vec2", "name": "v2", "type": "Vector2f", "value": [1, 2]}},
          {{"kind": "vec3", "name": "v3", "type": "Vector3f", "value": [1, 2, 3]}},
          {{"kind": "vec4", "name": "v4", "type": "Vector4f", "value": [1, 2, 3, 4]}},
          {{"kind": "quat", "name": "q", "type": "Quaternionf", "value": [0, 0, 0, 1]}},
          {{"kind": "color", "name": "col", "type": "ColorRGBA", "value": [1, 0, 0, 1]}},
          {{"kind": "vec2i", "name": "v2i", "type": "Vector2Int", "value": [1, -2]}},
          {{"kind": "vec3i", "name": "v3i", "type": "Vector3Int", "value": [1, 2, 3]}},
          {{"kind": "rect", "name": "rect", "type": "Rectf", "value": [0, 0, 1, 1]}},
          {{"kind": "recti", "name": "recti", "type": "RectInt", "value": [0, 0, 1, 1]}},
          {{"kind": "bounds", "name": "bounds", "type": "AABB", "value": {BOUNDS}}},
          {{"kind": "boundsi", "name": "boundsi", "type": "BoundsInt",
            "value": {{"position": [0, 0, 0], "size": [1, 1, 1]}}}},
          {{"kind": "hash128", "name": "h", "type": "Hash128",
            "value": "00112233445566778899aabbccddeeff"}},
          {{"kind": "ref", "name": "ref_asset", "type": "PPtr<$Mesh>", "value": {MESH_REF}}},
          {{"kind": "ref", "name": "ref_null", "type": "PPtr<$Mesh>", "value": null}},
          {{"kind": "ref", "name": "ref_scene", "type": "PPtr<$GameObject>",
            "value": {{"file_id": "21-0", "guid": "@S@", "type": "UnityEngine.GameObject"}}}},
          {{"kind": "ref", "name": "ref_missing", "type": "PPtr<$Mesh>",
            "value": {{"missing": true}}}},
          {{"kind": "curve", "name": "curve", "type": "AnimationCurve",
            "value": {{"keys": [[0, 0, "Infinity", 1, 0, 0.33, 3]], "post_wrap": 1, "pre_wrap": 1}}}},
          {{"kind": "gradient", "name": "g", "type": "Gradient",
            "value": {{"alpha_keys": [[0, 1]], "color_keys": [[0, 1, 0, 0]], "color_space": 0,
                      "mode": 0}}}},
          {{"kind": "struct", "name": "st", "type": "Section",
            "value": [{{"kind": "float", "name": "Length", "type": "float", "value": 2}}]}},
          {{"kind": "array", "name": "floats", "type": "vector", "element_kind": "float",
            "element_type": "float", "value": [1, 2.5]}},
          {{"kind": "array", "name": "empty", "type": "vector", "value": []}},
          {{"kind": "array", "name": "structs", "type": "Section", "element_kind": "struct",
            "element_type": "Section",
            "value": [[{{"kind": "float", "name": "Length", "type": "float", "value": 2}}]]}},
          {{"kind": "managed_ref", "name": "m", "type": "managedReference<Game.Rule>",
            "value": {{"fields": [{{"kind": "int", "name": "n", "type": "int", "value": 1}}],
                      "managed_type": "Game Game.Rule", "ref_id": 100}}}},
          {{"kind": "managed_ref", "name": "m_again", "type": "managedReference<Game.Rule>",
            "value": {{"ref_id": 100}}}},
          {{"kind": "managed_ref", "name": "m_null", "type": "managedReference<Game.Rule>",
            "value": null}},
          {{"kind": "exposed_ref", "name": "x", "type": "ExposedReference<Transform>",
            "value": {{"exposed_name": "abc", "default": null}}}},
          {{"kind": "unsupported", "name": "u", "type": "FixedBuffer", "value": "FixedBufferSize"}}
        ]"#
    );
    j(&r(&format!(
        r#"{{"kind": "data", "guid": "@DT@", "path": "Assets/Game/Data.asset",
            "importer": "NativeFormatImporter", "main": "11400000",
            "scriptable_objects": [{{"file_id": "11400000", "name": "Data",
              "script": {{"guid": "@SC@", "file_id": "11500000", "class": "Game.Data",
                         "assembly": "Game", "path": "Assets/Game/Thing.cs"}},
              "fields": {all}}}],
            "native": [{{"file_id": "13400000", "name": "Phys", "type": "UnityEngine.PhysicsMaterial",
                        "fields": [{{"kind": "float", "name": "m_Friction", "type": "float",
                                    "value": 0.6}}]}}]}}"#
    )))
}

fn project() -> Value {
    j(&format!(
        r#"{{"color_space": "linear",
            "render_pipeline": {{"name": "builtin", "asset": null}},
            "physics": {{"gravity": [0, -9.81, 0], "default_solver_iterations": 6,
                        "default_contact_offset": 0.01, "bounce_threshold": 2,
                        "sleep_threshold": 0.005, "queries_hit_triggers": true,
                        "auto_sync_transforms": false, "simulation_mode": "fixed_update"}},
            "time": {{"fixed_timestep": 0.0199999921, "maximum_allowed_timestep": 0.333333343,
                     "time_scale": 1}},
            "layers": [{layers}], "collision_matrix": [{matrix}],
            "tags": ["Untagged", "MainCamera"],
            "sorting_layers": [{{"name": "Default", "unique_id": 0}}],
            "quality": {{"current": 0,
              "levels": [{{"name": "High", "render_pipeline": null,
                          "fields": [{{"kind": "int", "name": "skinWeights", "type": "int",
                                      "value": 4}}]}}]}}}}"#,
        layers = (0..32)
            .map(|i| if i == 0 { "\"Default\"" } else { "\"\"" })
            .collect::<Vec<_>>()
            .join(", "),
        matrix = vec!["4294967295"; 32].join(", "),
    ))
}

/// A document of the universe: `(file, kind, guid, path, main, main_type, json)`.
pub struct Doc {
    pub file: &'static str,
    pub kind: &'static str,
    pub guid: &'static str,
    pub path: &'static str,
    pub main: &'static str,
    pub main_type: &'static str,
    pub json: Value,
}

pub fn docs() -> Vec<Doc> {
    let d = |file, kind, guid, path, main, main_type, json| Doc {
        file,
        kind,
        guid,
        path,
        main,
        main_type,
        json,
    };
    vec![
        d(
            PREFAB_FILE,
            "prefabs",
            PREFAB,
            "Assets/Game/Thing.prefab",
            "7000",
            "UnityEngine.GameObject",
            prefab(),
        ),
        d(
            MESHES_FILE,
            "meshes",
            MESHES,
            "Assets/Game/Tri.asset",
            "4300000",
            "UnityEngine.Mesh",
            meshes(),
        ),
        d(
            MODEL_FILE,
            "models",
            MODEL,
            "Assets/Game/Rig.fbx",
            "100",
            "UnityEngine.GameObject",
            model(),
        ),
        d(
            CONTROLLER_FILE,
            "controllers",
            CONTROLLER,
            "Assets/Game/Ctl.controller",
            "9100000",
            "UnityEditor.Animations.AnimatorController",
            controller(),
        ),
        d(
            MATERIALS_FILE,
            "materials",
            MATERIALS,
            "Assets/Game/Mat.mat",
            "2100000",
            "UnityEngine.Material",
            materials(),
        ),
        d(
            TEXTURES_FILE,
            "textures",
            TEXTURES,
            "Assets/Game/Tex.png",
            "2800000",
            "UnityEngine.Texture2D",
            textures(),
        ),
        d(
            AUDIO_FILE,
            "audio",
            AUDIO,
            "Assets/Game/Beep.ogg",
            "8300000",
            "UnityEngine.AudioClip",
            audio(),
        ),
        d(
            DATA_FILE,
            "data",
            DATA,
            "Assets/Game/Data.asset",
            "11400000",
            "Game.Data",
            data(),
        ),
    ]
}

/// The manifest for these documents and binaries.
pub fn manifest(docs: &[Doc], bins: &[(String, &str, usize)]) -> Value {
    let mut assets: Vec<&Doc> = docs.iter().collect();
    assets.sort_by(|a, b| a.path.cmp(b.path));
    let asset = |d: &&Doc| {
        format!(
            r#"{{"guid": "{}", "path": "{}", "file": "{}", "kind": "{}", "main": "{}",
                "main_type": "{}"}}"#,
            d.guid, d.path, d.file, d.kind, d.main, d.main_type
        )
    };
    let bin = |(hash, kind, bytes): &(String, &str, usize)| {
        format!(r#"{{"hash": "{hash}", "kind": "{kind}", "bytes": {bytes}}}"#)
    };
    let mut sorted_bins = bins.to_vec();
    sorted_bins.sort();
    j(&r(&format!(
        r#"{{"format": "trino-unity-export", "format_version": 2, "format_revision": 0,
            "exporter_version": "by-hand", "unity_version": "6000.3.24f1",
            "build_target": "StandaloneLinux64", "product_name": "Universe", "commit": null,
            "roots": ["Assets"],
            "scenes": [{{"guid": "@S@", "path": "Assets/Game/Main.unity", "file": "{SCENE_FILE}",
                        "build_index": 0, "name": "Main"}}],
            "assets": [{}],
            "external": [{{"guid": "@SC@", "file_id": "11500000", "path": "Assets/Game/Thing.cs",
                          "type": "UnityEditor.MonoScript", "name": "Thing"}}],
            "bins": [{}], "diagnostics": []}}"#,
        assets.iter().map(asset).collect::<Vec<_>>().join(","),
        sorted_bins.iter().map(bin).collect::<Vec<_>>().join(","),
    )))
}

/// Writes the universe under `dir` (recreating it) and returns the binaries'
/// hashes: `(triangle, skinned triangle, clip)`.
pub fn write(dir: &Path) -> (String, String, String) {
    let _ = std::fs::remove_dir_all(dir);
    for sub in [
        "scenes",
        "meshes",
        "prefabs",
        "models",
        "controllers",
        "materials",
        "textures",
        "audio",
        "data",
        "bin",
    ] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let put = |rel: &str, value: &Value| {
        std::fs::write(dir.join(rel), json::to_canonical(value)).unwrap();
    };
    let docs = docs();
    for d in &docs {
        put(d.file, &d.json);
    }
    put(SCENE_FILE, &scene());
    put("project.json", &project());

    let bins = [
        (triangle(), "mesh"),
        (skinned_triangle(), "mesh"),
        (clip_samples(), "clip"),
    ];
    let mut listed = Vec::new();
    let mut hashes = Vec::new();
    for (bytes, kind) in &bins {
        let hash = sha256::bin_name(bytes);
        std::fs::write(dir.join(format!("bin/{hash}.tuxb")), bytes).unwrap();
        listed.push((hash.clone(), *kind, bytes.len()));
        hashes.push(hash);
    }
    std::fs::write(dir.join(IMAGE), png()).unwrap();
    std::fs::write(dir.join(SOUND), b"OggS").unwrap();
    put("manifest.json", &manifest(&docs, &listed));
    (hashes[0].clone(), hashes[1].clone(), hashes[2].clone())
}

/// A fresh directory for one case.
pub fn case_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-projects")
        .join(format!("unity-codes-{name}-{}", std::process::id()))
}
