//! The shape of the typed parts of a document (§4.2, §6.3, §6.4, §7, §8, §9):
//! every field the format names, with its type, so a value that is not what
//! the format says is refused where it is (`missing_field`, `bad_field`)
//! and not later, when a reader trips on it. A name outside a closed list is
//! read and warned about (`unknown_enum`).

use super::Cx;
use super::text::{T, fits, known, need, optional};
use crate::json::Value;

const SHADOWS: &[&str] = &["off", "on", "two_sided", "shadows_only"];
const LIGHT_PROBES: &[&str] = &["off", "blend_probes", "use_proxy_volume", "custom_provided"];
const REFLECTION_PROBES: &[&str] = &["off", "blend_probes", "blend_probes_and_skybox", "simple"];
const INTERPOLATION: &[&str] = &["none", "interpolate", "extrapolate"];
const COLLISION: &[&str] = &[
    "discrete",
    "continuous",
    "continuous_dynamic",
    "continuous_speculative",
];
const LIGHT_TYPES: &[&str] = &[
    "spot",
    "directional",
    "point",
    "rectangle",
    "disc",
    "pyramid",
    "box",
    "tube",
];
const LIGHT_SHADOWS: &[&str] = &["none", "hard", "soft"];
const LIGHT_MODES: &[&str] = &["realtime", "mixed", "baked"];
const CLEAR_FLAGS: &[&str] = &["skybox", "solid_color", "depth", "nothing"];
const FADE_MODES: &[&str] = &["none", "cross_fade", "speed_tree"];
const UPDATE_MODES: &[&str] = &["normal", "fixed", "unscaled_time"];
const CULLING_MODES: &[&str] = &[
    "always_animate",
    "cull_update_transforms",
    "cull_completely",
];
const ROLLOFF: &[&str] = &["logarithmic", "linear", "custom"];
const FOG_MODES: &[&str] = &["linear", "exponential", "exponential_squared"];
const AMBIENT_MODES: &[&str] = &["skybox", "trilight", "flat", "custom"];
const REFLECTION_MODES: &[&str] = &["skybox", "custom"];
const SIMULATION_MODES: &[&str] = &["fixed_update", "update", "script"];
const WRAP_MODES: &[&str] = &["default", "once", "loop", "ping_pong", "clamp_forever"];
const ANIMATION_TYPES: &[&str] = &["none", "legacy", "generic", "human"];
const INDEX_FORMATS: &[&str] = &["auto", "uint16", "uint32"];
const MATERIAL_IMPORT: &[&str] = &["none", "import_standard", "import_via_material_description"];
const PARAMETER_TYPES: &[&str] = &["float", "int", "bool", "trigger"];
const BLENDING: &[&str] = &["override", "additive"];
const CONDITION_MODES: &[&str] = &["if", "if_not", "greater", "less", "equals", "not_equal"];
const INTERRUPTIONS: &[&str] = &[
    "none",
    "source",
    "destination",
    "source_then_destination",
    "destination_then_source",
];
const BLEND_TREES: &[&str] = &[
    "simple_1d",
    "simple_directional_2d",
    "freeform_directional_2d",
    "freeform_cartesian_2d",
    "direct",
];
const PROPERTY_TYPES: &[&str] = &["color", "vector", "float", "range", "int", "texture"];
const DIMENSIONS: &[&str] = &["2d", "3d", "cube", "2d_array", "cube_array"];
const CULL: &[&str] = &["off", "front", "back"];
const SURFACES: &[&str] = &["opaque", "transparent"];
const URP_BLEND: &[&str] = &["alpha", "premultiply", "additive", "multiply"];
const ALPHA_SOURCES: &[&str] = &["none", "from_input", "from_gray_scale"];
const FILTERS: &[&str] = &["point", "bilinear", "trilinear"];
const WRAPS: &[&str] = &["repeat", "clamp", "mirror", "mirror_once"];
const SPRITE_MODES: &[&str] = &["none", "single", "multiple", "polygon"];
const LOAD_TYPES: &[&str] = &["decompress_on_load", "compressed_in_memory", "streaming"];

const COLLIDER: [(&str, T); 5] = [
    ("is_trigger", T::Bool),
    ("material", T::Ref),
    ("include_layers", T::U32),
    ("exclude_layers", T::U32),
    ("layer_override_priority", T::I32),
];

const RENDERER: [(&str, T); 10] = [
    ("cast_shadows", T::Enum(SHADOWS)),
    ("receive_shadows", T::Bool),
    ("light_probes", T::Enum(LIGHT_PROBES)),
    ("reflection_probes", T::Enum(REFLECTION_PROBES)),
    ("lightmap_index", T::I32),
    ("lightmap_scale_offset", T::F32s(4)),
    ("sorting_layer_id", T::I32),
    ("sorting_order", T::I32),
    ("rendering_layer_mask", T::U32),
    ("materials", T::Refs),
];

/// A bounds (§3.1): `center` and `extents`.
pub(super) fn bounds(cx: &mut Cx, file: &str, at: &str, what: &str, v: &Value) -> bool {
    need(
        cx,
        file,
        &format!("{at}.{what}"),
        v,
        &[("center", T::F32s(3)), ("extents", T::F32s(3))],
    )
}

/// The `props` of a component of a typed kind (§6.3).
pub(super) fn props(cx: &mut Cx, file: &str, at: &str, kind: &str, props: &Value) {
    let fields: Vec<(&str, T)> = match kind {
        "mesh_filter" => vec![("mesh", T::Ref)],
        "mesh_renderer" | "skinned_mesh_renderer" => {
            let mut f = RENDERER.to_vec();
            f.push(("bounds_world", T::Obj));
            f.push(("bounds_local", T::Obj));
            if kind == "skinned_mesh_renderer" {
                f.extend([
                    ("mesh", T::Ref),
                    ("bones", T::Refs),
                    ("root_bone", T::Ref),
                    ("quality", T::U32),
                    ("update_when_offscreen", T::Bool),
                    ("blend_shape_weights", T::Arr),
                ]);
            }
            f
        }
        "box_collider" | "sphere_collider" | "capsule_collider" | "mesh_collider" => {
            let mut f = COLLIDER.to_vec();
            match kind {
                "box_collider" => f.extend([("center", T::F32s(3)), ("size", T::F32s(3))]),
                "sphere_collider" => f.extend([("center", T::F32s(3)), ("radius", T::F32)]),
                "capsule_collider" => f.extend([
                    ("center", T::F32s(3)),
                    ("radius", T::F32),
                    ("height", T::F32),
                    ("direction", T::U32),
                ]),
                _ => f.extend([
                    ("mesh", T::Ref),
                    ("convex", T::Bool),
                    ("cooking_options", T::U32),
                ]),
            }
            f
        }
        "rigidbody" => vec![
            ("mass", T::F32),
            ("linear_damping", T::F32),
            ("angular_damping", T::F32),
            ("use_gravity", T::Bool),
            ("is_kinematic", T::Bool),
            ("interpolation", T::Enum(INTERPOLATION)),
            ("collision_detection", T::Enum(COLLISION)),
            ("constraints", T::U32),
            ("automatic_center_of_mass", T::Bool),
            ("center_of_mass", T::F32s(3)),
        ],
        "character_controller" => vec![
            ("center", T::F32s(3)),
            ("radius", T::F32),
            ("height", T::F32),
            ("slope_limit", T::F32),
            ("step_offset", T::F32),
            ("skin_width", T::F32),
            ("min_move_distance", T::F32),
        ],
        "light" => vec![
            ("type", T::Enum(LIGHT_TYPES)),
            ("color", T::F32s(4)),
            ("intensity", T::F32),
            ("bounce_intensity", T::F32),
            ("range", T::F32),
            ("spot_angle", T::F32),
            ("inner_spot_angle", T::F32),
            ("shadows", T::Enum(LIGHT_SHADOWS)),
            ("shadow_strength", T::F32),
            ("shadow_bias", T::F32),
            ("shadow_normal_bias", T::F32),
            ("shadow_near_plane", T::F32),
            ("culling_mask", T::U32),
            ("mode", T::Enum(LIGHT_MODES)),
            ("use_color_temperature", T::Bool),
            ("color_temperature", T::F32),
            ("cookie", T::Ref),
            ("area_size", T::F32s(2)),
        ],
        "camera" => vec![
            ("orthographic", T::Bool),
            ("orthographic_size", T::F32),
            ("field_of_view", T::F32),
            ("near", T::F32),
            ("far", T::F32),
            ("clear_flags", T::Enum(CLEAR_FLAGS)),
            ("background", T::F32s(4)),
            ("culling_mask", T::U32),
            ("depth", T::F32),
            ("rect", T::F32s(4)),
            ("target_texture", T::Ref),
            ("allow_hdr", T::Bool),
        ],
        "lod_group" => vec![
            ("fade_mode", T::Enum(FADE_MODES)),
            ("animate_cross_fading", T::Bool),
            ("size", T::F32),
            ("local_reference_point", T::F32s(3)),
            ("lods", T::Arr),
        ],
        "animator" => vec![
            ("controller", T::Ref),
            ("avatar", T::Ref),
            ("apply_root_motion", T::Bool),
            ("update_mode", T::Enum(UPDATE_MODES)),
            ("culling_mode", T::Enum(CULLING_MODES)),
        ],
        "audio_source" => vec![
            ("clip", T::Ref),
            ("volume", T::F32),
            ("pitch", T::F32),
            ("loop", T::Bool),
            ("play_on_awake", T::Bool),
            ("mute", T::Bool),
            ("priority", T::I32),
            ("spatial_blend", T::F32),
            ("min_distance", T::F32),
            ("max_distance", T::F32),
            ("rolloff", T::Enum(ROLLOFF)),
            ("output", T::Ref),
        ],
        _ => return,
    };
    if !need(cx, file, at, props, &fields) {
        return;
    }
    for key in ["bounds_world", "bounds_local"] {
        if let Some(b) = props.get(key) {
            bounds(cx, file, at, key, b);
        }
    }
    for lod in props.arr("lods") {
        need(
            cx,
            file,
            at,
            lod,
            &[
                ("screen_relative_height", T::F32),
                ("fade_transition_width", T::F32),
                ("renderers", T::Refs),
            ],
        );
    }
    if props
        .arr("blend_shape_weights")
        .iter()
        .any(|w| !fits(w, T::F32))
    {
        cx.err(
            "bad_field",
            file,
            at,
            "`blend_shape_weights` holds something that is not an f32",
        );
    }
}

/// `render_settings` of a scene (§6.4).
pub(super) fn render_settings(cx: &mut Cx, file: &str, rs: &Value) {
    need(
        cx,
        file,
        "render_settings",
        rs,
        &[
            ("fog", T::Bool),
            ("fog_mode", T::Enum(FOG_MODES)),
            ("fog_color", T::F32s(4)),
            ("fog_density", T::F32),
            ("fog_start", T::F32),
            ("fog_end", T::F32),
            ("ambient_mode", T::Enum(AMBIENT_MODES)),
            ("ambient_sky", T::F32s(4)),
            ("ambient_equator", T::F32s(4)),
            ("ambient_ground", T::F32s(4)),
            ("ambient_intensity", T::F32),
            ("skybox", T::Ref),
            ("sun", T::Ref),
            ("subtractive_shadow_color", T::F32s(4)),
            ("reflection_mode", T::Enum(REFLECTION_MODES)),
            ("reflection_intensity", T::F32),
            ("reflection_bounces", T::I32),
            ("custom_reflection", T::Ref),
        ],
    );
}

/// The `rect` of a RectTransform (§6.1).
pub(super) fn rect_transform(cx: &mut Cx, file: &str, at: &str, rect: &Value) {
    need(
        cx,
        file,
        at,
        rect,
        &[
            ("anchor_min", T::F32s(2)),
            ("anchor_max", T::F32s(2)),
            ("anchored_position", T::F32s(2)),
            ("size_delta", T::F32s(2)),
            ("pivot", T::F32s(2)),
        ],
    );
}

/// `project.json` (§4.2).
pub(super) fn project(cx: &mut Cx, project: &Value) {
    let file = "project.json";
    if let Some(rp) = project.get("render_pipeline") {
        need(
            cx,
            file,
            "render_pipeline",
            rp,
            &[("name", T::Str), ("asset", T::Ref)],
        );
    }
    if let Some(physics) = project.get("physics") {
        need(
            cx,
            file,
            "physics",
            physics,
            &[
                ("gravity", T::F32s(3)),
                ("default_solver_iterations", T::I32),
                ("default_contact_offset", T::F32),
                ("bounce_threshold", T::F32),
                ("sleep_threshold", T::F32),
                ("queries_hit_triggers", T::Bool),
                ("auto_sync_transforms", T::Bool),
                ("simulation_mode", T::Enum(SIMULATION_MODES)),
            ],
        );
    }
    if let Some(time) = project.get("time") {
        need(
            cx,
            file,
            "time",
            time,
            &[
                ("fixed_timestep", T::F32),
                ("maximum_allowed_timestep", T::F32),
                ("time_scale", T::F32),
            ],
        );
    }
    for (key, t) in [("layers", T::Str), ("collision_matrix", T::U32)] {
        if project.arr(key).iter().any(|v| !fits(v, t)) {
            cx.err(
                "bad_field",
                file,
                key,
                "an entry is not what the format says (§4.2)",
            );
        }
    }
    if project.arr("tags").iter().any(|v| v.as_str().is_none()) {
        cx.err("bad_field", file, "tags", "a tag that is not a string");
    }
    for (i, layer) in project.arr("sorting_layers").iter().enumerate() {
        need(
            cx,
            file,
            &format!("sorting_layers[{i}]"),
            layer,
            &[("name", T::Str), ("unique_id", T::I32)],
        );
    }
    if let Some(quality) = project.get("quality")
        && need(
            cx,
            file,
            "quality",
            quality,
            &[("current", T::U32), ("levels", T::Arr)],
        )
    {
        for (i, level) in quality.arr("levels").iter().enumerate() {
            let at = format!("quality.levels[{i}]");
            if need(
                cx,
                file,
                &at,
                level,
                &[
                    ("name", T::Str),
                    ("render_pipeline", T::Ref),
                    ("fields", T::Arr),
                ],
            ) {
                super::text::fields(cx, file, &at, level.at("fields"));
            }
        }
    }
}

/// `model_import` (§7.3).
pub(super) fn model_import(cx: &mut Cx, file: &str, v: &Value) {
    if !need(
        cx,
        file,
        "model_import",
        v,
        &[
            ("global_scale", T::F32),
            ("file_scale", T::F32),
            ("use_file_scale", T::Bool),
            ("use_file_units", T::Bool),
            ("bake_axis_conversion", T::Bool),
            ("animation_type", T::Enum(ANIMATION_TYPES)),
            ("source_avatar", T::Ref),
            ("import_blend_shapes", T::Bool),
            ("import_animation", T::Bool),
            ("weld_vertices", T::Bool),
            ("optimize_bones", T::Bool),
            ("mesh_compression", T::Str),
            ("index_format", T::Enum(INDEX_FORMATS)),
            ("normals", T::Str),
            ("tangents", T::Str),
            ("material_import_mode", T::Enum(MATERIAL_IMPORT)),
            ("max_bones_per_vertex", T::U32),
            ("external_objects", T::Arr),
        ],
    ) {
        return;
    }
    for remap in v.arr("external_objects") {
        need(
            cx,
            file,
            "model_import",
            remap,
            &[("type", T::Str), ("name", T::Str), ("target", T::Ref)],
        );
    }
}

/// An entry of `avatars` (§7.2), past its required fields.
pub(super) fn avatar(cx: &mut Cx, file: &str, at: &str, a: &Value) {
    optional(
        cx,
        file,
        at,
        a,
        &[
            ("root_motion_bone", T::Str),
            ("human", T::Arr),
            ("skeleton", T::Arr),
            ("settings", T::Obj),
        ],
    );
    for h in a.arr("human") {
        need(cx, file, at, h, &[("human", T::Str), ("bone", T::Str)]);
    }
    for bone in a.arr("skeleton") {
        need(
            cx,
            file,
            at,
            bone,
            &[
                ("name", T::Str),
                ("t", T::F32s(3)),
                ("r", T::F32s(4)),
                ("s", T::F32s(3)),
            ],
        );
    }
    if let Some(settings) = a.get("settings") {
        need(
            cx,
            file,
            at,
            settings,
            &[
                ("arm_stretch", T::F32),
                ("leg_stretch", T::F32),
                ("upper_arm_twist", T::F32),
                ("lower_arm_twist", T::F32),
                ("upper_leg_twist", T::F32),
                ("lower_leg_twist", T::F32),
                ("feet_spacing", T::F32),
                ("translation_dof", T::Bool),
            ],
        );
    }
}

/// What a clip holds past its required fields (§8.1, §8.2).
pub(super) fn clip(cx: &mut Cx, file: &str, at: &str, clip: &Value) {
    known(cx, file, at, "wrap_mode", clip.str("wrap_mode"), WRAP_MODES);
    optional(
        cx,
        file,
        at,
        clip,
        &[("cycle_offset", T::F32), ("skipped_curves", T::U32)],
    );
    need(
        cx,
        file,
        at,
        clip.at("root"),
        &[
            ("keep_original_orientation", T::Bool),
            ("keep_original_position_y", T::Bool),
            ("keep_original_position_xz", T::Bool),
            ("loop_blend_orientation", T::Bool),
            ("loop_blend_position_y", T::Bool),
            ("loop_blend_position_xz", T::Bool),
            ("height_from_feet", T::Bool),
            ("mirror", T::Bool),
            ("orientation_offset_y", T::F32),
            ("level", T::F32),
        ],
    );
    for curve in clip.arr("curves") {
        let has_curve = curve.get("curve").is_some();
        let has_keys = curve.get("object_keys").is_some();
        if has_curve == has_keys {
            cx.err(
                "bad_field",
                file,
                at,
                "a curve entry has exactly one of `curve` and `object_keys`",
            );
        } else if has_curve {
            if let Some(why) = super::text::value_problem("curve", "", curve.at("curve")) {
                cx.err("bad_field", file, at, format!("`curve`: {why}"));
            }
        } else {
            for key in curve.arr("object_keys") {
                need(cx, file, at, key, &[("time", T::F32), ("value", T::Ref)]);
            }
        }
    }
    for sample in clip.arr("samples") {
        if sample.arr("joints").iter().any(|j| j.as_str().is_none())
            || sample
                .arr("missing_paths")
                .iter()
                .any(|j| j.as_str().is_none())
        {
            cx.err(
                "bad_field",
                file,
                at,
                "`joints` and `missing_paths` hold strings",
            );
        }
    }
}

/// A material (§9.1), past its required fields.
pub(super) fn material(cx: &mut Cx, file: &str, at: &str, m: &Value) {
    optional(cx, file, at, m, &[("parent", T::Ref), ("urp", T::Obj)]);
    for tag in m.arr("tags") {
        need(cx, file, at, tag, &[("name", T::Str), ("value", T::Str)]);
    }
    for k in ["keywords", "disabled_passes"] {
        if !fits(m.at(k), T::Strs) {
            cx.err("bad_field", file, at, format!("`{k}` holds a non-string"));
        }
    }
    for property in m.arr("properties") {
        let ty = property.str("type").unwrap_or("");
        known(cx, file, at, "property type", Some(ty), PROPERTY_TYPES);
        if !fits(property.at("flags"), T::Strs) {
            cx.err(
                "bad_field",
                file,
                at,
                "a property's `flags` hold a non-string",
            );
        }
        match ty {
            "color" => {
                need(cx, file, at, property, &[("value", T::F32s(4))]);
            }
            "vector" => {
                need(cx, file, at, property, &[("value", T::F32s(4))]);
            }
            "float" => {
                need(cx, file, at, property, &[("value", T::F32)]);
            }
            "range" => {
                need(
                    cx,
                    file,
                    at,
                    property,
                    &[("value", T::F32), ("min", T::F32), ("max", T::F32)],
                );
            }
            "int" => {
                need(cx, file, at, property, &[("value", T::I32)]);
            }
            "texture" => {
                need(
                    cx,
                    file,
                    at,
                    property,
                    &[
                        ("texture", T::Ref),
                        ("scale", T::F32s(2)),
                        ("offset", T::F32s(2)),
                        ("dimension", T::Enum(DIMENSIONS)),
                    ],
                );
            }
            _ => {}
        }
    }
    let state = m.at("state");
    if need(
        cx,
        file,
        at,
        state,
        &[
            ("cull", T::Any),
            ("z_write", T::Any),
            ("z_test", T::Any),
            ("src_blend", T::Any),
            ("dst_blend", T::Any),
            ("src_blend_alpha", T::Any),
            ("dst_blend_alpha", T::Any),
            ("alpha_clip", T::Any),
            ("cutoff", T::Any),
        ],
    ) {
        // Each is `null` when the shader does not declare the property.
        let nullable = |cx: &mut Cx, key: &str, t: T| {
            let v = state.at(key);
            if !v.is_null() && !fits(v, t) {
                cx.err(
                    "bad_field",
                    file,
                    at,
                    format!(
                        "state `{key}` is {}, not null or the type §9.1 gives",
                        v.type_name()
                    ),
                );
            }
        };
        nullable(cx, "cull", T::Enum(CULL));
        known(cx, file, at, "cull", state.str("cull"), CULL);
        for key in ["z_write", "alpha_clip"] {
            nullable(cx, key, T::Bool);
        }
        for key in [
            "z_test",
            "src_blend",
            "dst_blend",
            "src_blend_alpha",
            "dst_blend_alpha",
        ] {
            nullable(cx, key, T::Str);
        }
        nullable(cx, "cutoff", T::F32);
    }
    if let Some(urp) = m.get("urp") {
        let blend_known = |cx: &mut Cx| {
            known(cx, file, at, "urp surface", urp.str("surface"), SURFACES);
            known(cx, file, at, "urp blend", urp.str("blend"), URP_BLEND);
        };
        if need(
            cx,
            file,
            at,
            urp,
            &[
                ("surface", T::Str),
                ("blend", T::Str),
                ("double_sided", T::Bool),
                ("base_color", T::F32s(4)),
                ("base_map", T::Obj),
                ("emission", T::Bool),
                ("queue_offset", T::I32),
                ("metallic", T::Any),
                ("smoothness", T::Any),
                ("bump_scale", T::Any),
                ("occlusion_strength", T::Any),
                ("normal_map", T::Ref),
                ("metallic_gloss_map", T::Ref),
                ("occlusion_map", T::Ref),
                ("emission_map", T::Ref),
                ("emission_color", T::Any),
                ("receive_shadows", T::Any),
            ],
        ) {
            blend_known(cx);
            need(
                cx,
                file,
                at,
                urp.at("base_map"),
                &[
                    ("texture", T::Ref),
                    ("scale", T::F32s(2)),
                    ("offset", T::F32s(2)),
                ],
            );
            for key in ["metallic", "smoothness", "bump_scale", "occlusion_strength"] {
                let v = urp.at(key);
                if !v.is_null() && !fits(v, T::F32) {
                    cx.err(
                        "bad_field",
                        file,
                        at,
                        format!("urp `{key}` is not null or an f32"),
                    );
                }
            }
            let color = urp.at("emission_color");
            if !color.is_null() && !fits(color, T::F32s(4)) {
                cx.err(
                    "bad_field",
                    file,
                    at,
                    "urp `emission_color` is not null or a color",
                );
            }
            let shadows = urp.at("receive_shadows");
            if !shadows.is_null() && shadows.as_bool().is_none() {
                cx.err(
                    "bad_field",
                    file,
                    at,
                    "urp `receive_shadows` is not null or a boolean",
                );
            }
        }
    }
}

/// A `texture_import` (§9.2).
pub(super) fn texture_import(cx: &mut Cx, file: &str, v: &Value) {
    if !need(
        cx,
        file,
        "texture_import",
        v,
        &[
            ("type", T::Str),
            ("shape", T::Str),
            ("srgb", T::Bool),
            ("alpha_source", T::Enum(ALPHA_SOURCES)),
            ("alpha_is_transparency", T::Bool),
            ("mipmaps", T::Bool),
            ("filter", T::Enum(FILTERS)),
            ("wrap_u", T::Enum(WRAPS)),
            ("wrap_v", T::Enum(WRAPS)),
            ("wrap_w", T::Enum(WRAPS)),
            ("aniso", T::I32),
            ("max_size", T::U32),
            ("npot_scale", T::Str),
            ("compression", T::Str),
            ("readable", T::Bool),
            ("sprite_mode", T::Enum(SPRITE_MODES)),
            ("pixels_per_unit", T::F32),
            ("platforms", T::Arr),
        ],
    ) {
        return;
    }
    for platform in v.arr("platforms") {
        need(
            cx,
            file,
            "texture_import",
            platform,
            &[
                ("target", T::Str),
                ("overridden", T::Bool),
                ("max_size", T::U32),
                ("format", T::Str),
                ("compression", T::Str),
            ],
        );
    }
}

/// An `audio_import` (§9.3).
pub(super) fn audio_import(cx: &mut Cx, file: &str, v: &Value) {
    need(
        cx,
        file,
        "audio_import",
        v,
        &[
            ("force_to_mono", T::Bool),
            ("load_in_background", T::Bool),
            ("ambisonic", T::Bool),
            ("preload", T::Bool),
            ("load_type", T::Enum(LOAD_TYPES)),
            ("compression_format", T::Str),
            ("quality", T::F32),
            ("sample_rate_setting", T::Str),
            ("sample_rate_override", T::U32),
        ],
    );
}

/// An entry of `controllers` (§8.3), past its required fields.
pub(super) fn controller(cx: &mut Cx, file: &str, at: &str, c: &Value) {
    for parameter in c.arr("parameters") {
        if need(
            cx,
            file,
            at,
            parameter,
            &[("name", T::Str), ("type", T::Enum(PARAMETER_TYPES))],
        ) {
            optional(
                cx,
                file,
                at,
                parameter,
                &[
                    ("default_float", T::F32),
                    ("default_int", T::I32),
                    ("default_bool", T::Bool),
                ],
            );
        }
    }
    for layer in c.arr("layers") {
        need(
            cx,
            file,
            at,
            layer,
            &[
                ("default_weight", T::F32),
                ("blending", T::Enum(BLENDING)),
                ("avatar_mask", T::Ref),
                ("ik_pass", T::Bool),
                ("synced_layer", T::I32),
                ("state_overrides", T::Arr),
            ],
        );
        for o in layer.arr("state_overrides") {
            if need(
                cx,
                file,
                at,
                o,
                &[
                    ("state", T::Str),
                    ("motion", T::Any),
                    ("behaviours", T::Arr),
                ],
            ) {
                motion(cx, file, at, o.at("motion"), 0);
                for b in o.arr("behaviours") {
                    behaviour(cx, file, at, b);
                }
            }
        }
    }
}

/// A `StateMachineBehaviour` of a state or a machine (§8.3): the shape of a
/// `scriptable_objects` entry.
pub(super) fn behaviour(cx: &mut Cx, file: &str, at: &str, b: &Value) {
    if need(
        cx,
        file,
        at,
        b,
        &[
            ("file_id", T::Str),
            ("name", T::Str),
            ("script", T::Obj),
            ("fields", T::Arr),
        ],
    ) {
        super::text::script(cx, file, at, b.at("script"));
        super::text::fields(cx, file, at, b.at("fields"));
    }
}

/// A motion: `null`, `{"clip": ref}` or `{"blend_tree": …}` (§8.3).
pub(super) fn motion(cx: &mut Cx, file: &str, at: &str, m: &Value, depth: usize) {
    if m.is_null() {
        return;
    }
    if let Some(clip) = m.get("clip") {
        if !fits(clip, T::Ref) || m.as_obj().map(<[_]>::len) != Some(1) {
            cx.err(
                "bad_field",
                file,
                at,
                "a motion `clip` is a reference, alone",
            );
        }
        return;
    }
    let Some(tree) = m.get("blend_tree") else {
        cx.err(
            "bad_field",
            file,
            at,
            "a motion is null, {\"clip\"} or {\"blend_tree\"}",
        );
        return;
    };
    if depth > 32
        || !need(
            cx,
            file,
            at,
            tree,
            &[
                ("name", T::Str),
                ("type", T::Enum(BLEND_TREES)),
                ("parameter", T::Str),
                ("parameter_y", T::Str),
                ("automatic_thresholds", T::Bool),
                ("min_threshold", T::F32),
                ("max_threshold", T::F32),
                ("children", T::Arr),
            ],
        )
    {
        return;
    }
    for child in tree.arr("children") {
        if need(
            cx,
            file,
            at,
            child,
            &[
                ("motion", T::Any),
                ("threshold", T::F32),
                ("position", T::F32s(2)),
                ("time_scale", T::F32),
                ("cycle_offset", T::F32),
                ("direct_parameter", T::Str),
                ("mirror", T::Bool),
            ],
        ) {
            motion(cx, file, at, child.at("motion"), depth + 1);
        }
    }
}

/// One transition (§8.3). `full` for a state's and an any-state's, which
/// carry the timing fields; the entry and exit ones have the base only.
pub(super) fn transition(cx: &mut Cx, file: &str, at: &str, t: &Value, full: bool) {
    if !need(
        cx,
        file,
        at,
        t,
        &[
            ("to_state", T::StrOrNull),
            ("to_machine", T::StrOrNull),
            ("to_exit", T::Bool),
            ("conditions", T::Arr),
            ("mute", T::Bool),
            ("solo", T::Bool),
        ],
    ) {
        return;
    }
    for condition in t.arr("conditions") {
        need(
            cx,
            file,
            at,
            condition,
            &[
                ("parameter", T::Str),
                ("mode", T::Enum(CONDITION_MODES)),
                ("threshold", T::F32),
            ],
        );
    }
    if full {
        need(
            cx,
            file,
            at,
            t,
            &[
                ("has_exit_time", T::Bool),
                ("exit_time", T::F32),
                ("fixed_duration", T::Bool),
                ("duration", T::F32),
                ("offset", T::F32),
                ("interruption", T::Enum(INTERRUPTIONS)),
                ("ordered_interruption", T::Bool),
                ("can_transition_to_self", T::Bool),
            ],
        );
    }
}

/// A state machine (§8.3), sub-machines included.
pub(super) fn machine(cx: &mut Cx, file: &str, at: &str, m: &Value, depth: usize) {
    let ok = need(
        cx,
        file,
        at,
        m,
        &[
            ("name", T::Str),
            ("default_state", T::StrOrNull),
            ("states", T::Arr),
            ("machines", T::Arr),
            ("any_state_transitions", T::Arr),
            ("entry_transitions", T::Arr),
            ("exit_transitions", T::Arr),
            ("behaviours", T::Arr),
        ],
    );
    if !ok || depth > 32 {
        return;
    }
    for state in m.arr("states") {
        if need(
            cx,
            file,
            at,
            state,
            &[
                ("name", T::Str),
                ("tag", T::Str),
                ("motion", T::Any),
                ("speed", T::F32),
                ("cycle_offset", T::F32),
                ("speed_parameter", T::Str),
                ("time_parameter", T::Str),
                ("cycle_offset_parameter", T::Str),
                ("mirror_parameter", T::Str),
                ("mirror", T::Bool),
                ("write_defaults", T::Bool),
                ("foot_ik", T::Bool),
                ("position", T::F32s(2)),
                ("transitions", T::Arr),
                ("behaviours", T::Arr),
            ],
        ) {
            motion(cx, file, at, state.at("motion"), 0);
            for t in state.arr("transitions") {
                transition(cx, file, at, t, true);
            }
            for b in state.arr("behaviours") {
                behaviour(cx, file, at, b);
            }
        }
    }
    for b in m.arr("behaviours") {
        behaviour(cx, file, at, b);
    }
    for t in m.arr("any_state_transitions") {
        transition(cx, file, at, t, true);
    }
    for key in ["entry_transitions", "exit_transitions"] {
        for t in m.arr(key) {
            transition(cx, file, at, t, false);
        }
    }
    for sub in m.arr("machines") {
        machine(cx, file, at, sub, depth + 1);
    }
}
