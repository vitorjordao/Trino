//! Targets over `trino-core`'s parsers (`no_std` code the consoles run).
//!
//! Each body parses the input, then does what a caller does after `Ok`:
//! reads every record, poses and draws a model, lays out a screen, looks a
//! string up. The panics that matter are "validated, then an accessor
//! indexed out of range", and only these second halves reach them.

use trino_core::render3d::{self, Camera3, DEFAULT_LIGHT, Mesh};
use trino_core::{
    AnimRef, Caps, Color, InputState, Mat34, ModelId, ModelParams, Rect, Renderer, SpriteId,
    SpriteParams, Transform3, Vec2, Vec3,
};

/// A renderer that draws nothing and counts what reached it.
#[derive(Default)]
pub struct Null {
    pub calls: u64,
}

impl Renderer for Null {
    fn caps(&self) -> &Caps {
        &Caps::N64
    }
    fn begin_frame(&mut self, _: Color) {}
    fn draw_sprite(&mut self, _: SpriteId, _: Vec2, _: &SpriteParams) {
        self.calls += 1;
    }
    fn draw_model(&mut self, _: ModelId, _: &Transform3, _: trino_core::Material, _: &ModelParams) {
        self.calls += 1;
    }
    fn fill_rect(&mut self, _: Rect, _: Color) {
        self.calls += 1;
    }
    fn draw_billboard(&mut self, _: SpriteId, _: Vec3, _: &trino_core::BillboardParams) {
        self.calls += 1;
    }
    fn draw_text(&mut self, _: trino_core::FontId, _: Vec2, _: &str, _: &trino_core::TextParams) {
        self.calls += 1;
    }
    fn end_frame(&mut self) {}
}

/// Keep a value alive so the optimizer can't drop the work.
#[inline]
fn keep<T>(v: T) {
    core::hint::black_box(v);
}

// ------------------------------------------------------------------ TMDL

/// TMDL and every section the runtime reads (`SKEL`, `ANIM`/`ANMC`, `SKW2`, `SKW4`,
/// `SLOT`, `TXUV`, `BNDS`, `SUBM`, `IKCH`, `ROOT`, `AEVT`, `MRKR`, `JBND`,
/// `RLFW`, `UV2 `): parse, read every
/// vertex and index, pose each clip, and run one draw through the CPU T&L.
pub fn tmdl(data: &[u8]) {
    let Ok(mesh) = Mesh::from_tmdl(data) else {
        // Section readers that tools call on their own.
        keep(trino_core::anim::ClipMeta::from_tmdl(data));
        return;
    };
    let layout = mesh.layout(data);
    let again = Mesh::from_layout(data, &layout);
    keep(again.with_markers(data).markers().count());
    keep(layout.bounds());
    let v = again.vertex_count;
    for i in 0..v.min(4096) {
        keep(mesh.position(i));
        keep(mesh.normal(i));
        keep(mesh.color(i));
        keep(mesh.slot(i));
        keep(mesh.march_weight(i));
        keep(mesh.uv2(i));
        keep(mesh.surf(i));
        keep(mesh.joint_of_vertex(i));
        keep(mesh.blend_of(i));
        keep(mesh.wide_raw(i));
        keep(mesh.influences(i));
        if mesh.has_uvs() {
            keep(mesh.uv(i));
        }
    }
    for i in 0..mesh.index_count.min(12288) {
        keep(mesh.index(i));
    }
    keep((
        mesh.aabb(),
        mesh.bounds(),
        mesh.max_edge2(),
        mesh.opaque_colors(),
    ));
    keep(mesh.default_texture());
    // `SUBM` (issue #177): every submesh, each as the draw that selects it
    // sees the mesh, and the layout's table keys.
    for sel in 0..=(mesh.submesh_count() as u8).saturating_add(1) {
        let part = mesh.with_submesh(sel);
        keep((
            part.index_count,
            part.default_texture(),
            part.bounds(),
            part.opaque_colors(),
        ));
        for i in 0..part.index_count.min(256) {
            keep(part.index(i));
        }
        keep(layout.submesh_slot(sel));
    }
    keep((mesh.submesh_draws(), layout.submesh_count()));
    keep(mesh.ik_chains());
    keep(mesh.helper_count());
    keep(mesh.without_helpers().helper_count());
    if let Some(rig) = mesh.spring_rig() {
        keep((
            rig.skel_joints(),
            rig.collider_count(),
            rig.chain_count(),
            rig.moving_joints(),
        ));
        for i in 0..rig.collider_count() {
            keep(rig.collider(i));
        }
        for c in rig.chains() {
            keep((
                c.collider_mask,
                c.stiffness,
                c.gravity,
                c.drag,
                c.radius,
                c.joints().len(),
            ));
            for k in 0..c.joints().len() {
                keep(c.segment(k));
            }
        }
        let mut joints = [Mat34::IDENTITY; trino_core::render3d::POSE_JOINTS];
        let n = mesh.pose_world(None, &mut joints);
        if n == rig.skel_joints() {
            let mut s = trino_core::anim::Springs::<16>::new();
            s.update(
                &rig,
                &mut joints[..n],
                &Mat34::IDENTITY,
                trino_core::Vec3::new(0.2, 0.0, 0.0),
                1.0 / 60.0,
            );
            s.update(
                &rig,
                &mut joints[..n],
                &Mat34::from_trs(
                    trino_core::Vec3::new(0.1, 0.0, 0.0),
                    trino_core::Quat::IDENTITY,
                    trino_core::Vec3::ONE,
                ),
                trino_core::Vec3::ZERO,
                1.0 / 30.0,
            );
            keep(joints[0]);
        }
    }
    for k in mesh.markers() {
        keep(mesh.marker(k.name));
        keep(mesh.marker_world(k.name, None, &Mat34::IDENTITY));
    }
    for j in 0..mesh.joint_count() {
        keep(mesh.joint_bounds(j));
        keep(mesh.joint_world(j, None, &Mat34::IDENTITY));
    }
    keep(trino_core::anim::ClipMeta::from_tmdl(data));
    keep(render3d::rsp_mesh_check(&mesh));
    keep(render3d::rsp_flat_segments(&mesh));
    let mut joints = [Mat34::IDENTITY; trino_core::render3d::POSE_JOINTS];
    keep(mesh.pose(None, &mut joints));
    for c in 0..mesh.clip_count().min(8) {
        let Some(clip) = mesh.clip(c) else { continue };
        for t in [0.0, 0.37, clip.duration(), clip.duration() * 1.5 + 0.1] {
            let n = mesh.pose(Some(AnimRef::new(clip.id, t)), &mut joints);
            keep(mesh.pose_world(Some(AnimRef::new(clip.id, t)), &mut joints));
            for i in 0..v.min(256) {
                keep(mesh.posed_position(i, &joints, n));
                keep(mesh.posed_normal(i, &joints, n));
            }
        }
        if c + 1 < mesh.clip_count()
            && let Some(next) = mesh.clip(c + 1)
        {
            let blend = AnimRef::new(clip.id, 0.2).blend_to(next.id, 0.1, 0.5);
            keep(mesh.pose(Some(blend), &mut joints));
            // A layered pose over the two clips (issue #112): masks and
            // weights from the blob's own bytes, every role and mode.
            use trino_core::anim::{AnimPose, JointMask, LayerMode, PoseLayer, SampleRole};
            let byte = |i: usize| data.get(i % data.len().max(1)).copied().unwrap_or(0);
            let mut p = AnimPose::clip(clip.id, 0.3);
            p.push(0, SampleRole::From, next.id, 0.1, 1.0);
            p.push(0, SampleRole::To, clip.id, 0.0, 1.0);
            p.layers[0].decay = byte(c) as f32 / 255.0;
            for (k, mode) in [LayerMode::Override, LayerMode::Additive]
                .into_iter()
                .enumerate()
            {
                if let Some(l) = p.add_layer(PoseLayer {
                    // Four words: joints past 31 on the PC and Web tier
                    // (issue #178), the low word alone on a console.
                    mask: JointMask::from_words(std::array::from_fn(|w| {
                        u32::from_le_bytes([
                            byte(k + 4 * w),
                            byte(k + 4 * w + 1),
                            byte(k + 4 * w + 2),
                            byte(k + 4 * w + 3),
                        ])
                    })),
                    mode,
                    weight: byte(k + 4) as f32 / 255.0,
                    decay: 0.0,
                }) {
                    p.push(l, SampleRole::Pose, next.id, 0.25 * k as f32, 1.0);
                }
            }
            p.slope = trino_core::anim::FootSlope {
                left: [byte(7) as i8, byte(8) as i8],
                right: [byte(9) as i8, byte(10) as i8],
            };
            let table = [p];
            let layered = mesh.with_poses(&table);
            let a = AnimRef {
                pose: 1,
                ..p.to_ref()
            };
            let n = layered.pose(Some(a), &mut joints);
            for i in 0..v.min(64) {
                keep(layered.posed_position(i, &joints, n));
            }
            // Through the renderer's pose cache (issue #136): the same
            // joints, bit for bit.
            let mut cache = trino_core::render3d::PoseCache::new(std::vec::Vec::new());
            cache.prepare_growing(&layered, Some(a));
            let mut cached = [Mat34::IDENTITY; trino_core::render3d::POSE_JOINTS];
            let m = layered
                .with_pose_cache(cache.entries())
                .pose(Some(a), &mut cached);
            let bits = |j: &[Mat34]| {
                j.iter()
                    .flat_map(|x| x.m.iter().flatten().map(|v| v.to_bits()))
                    .collect::<std::vec::Vec<u32>>()
            };
            assert_eq!(m, n);
            assert!(
                bits(&cached[..m]) == bits(&joints[..n]),
                "the pose cache moved a joint"
            );
        }
    }
    draw_mesh(&mesh);
}

/// One draw of `mesh` through the CPU T&L, the camera backed off its bounds.
fn draw_mesh(mesh: &Mesh) {
    let (center, radius) = mesh.bounds().unwrap_or((Vec3::ZERO, 1.0));
    let radius = if radius.is_finite() && radius > 0.0 {
        radius.min(1.0e6)
    } else {
        1.0
    };
    let center = if center.x.is_finite() && center.y.is_finite() && center.z.is_finite() {
        center
    } else {
        Vec3::ZERO
    };
    let camera = Camera3 {
        eye: center + Vec3::new(0.0, radius, radius * 3.0),
        target: center,
        ..Camera3::default()
    };
    let mut tris = 0u32;
    let anim = mesh.clip(0).map(|c| AnimRef::new(c.id, 0.25));
    for params in [
        ModelParams::DEFAULT,
        ModelParams {
            anim,
            double_sided: true,
            tint: Color::rgba(255, 255, 255, 128),
            shading: trino_core::Shading::Flat,
            ..ModelParams::DEFAULT
        },
    ] {
        render3d::tessellate(
            mesh,
            &Mat34::IDENTITY,
            &camera,
            &DEFAULT_LIGHT,
            &params,
            Vec2::new(320.0, 240.0),
            &mut |_| tris += 1,
        );
    }
    keep(tris);
}

// ------------------------------------------------------------- scenes etc.

/// TSCN: every node, its LOD chain and tags, its semantic slots and
/// outline, the environment, shadows and receivers. `BakedScene` borrows `'static` (console blobs are), so the
/// input is leaked for the call and freed after every view is gone.
fn physics_section(view: &trino_core::scene::TscnView) {
    use trino_core::physics::{
        self, CastShape, CellPart, CellWorld, LAYER_ALL, Penetration, Solid,
    };
    let blank = Solid::new(trino_core::Aabb::EMPTY, 0);
    let (mut solids, mut sc) = (vec![blank; 256], vec![0u8; 256]);
    let (mut triggers, mut tc) = (vec![blank; 64], vec![0u8; 64]);
    let mut meshes = vec![(0u8, 0u32); 64];
    let mut u16s = vec![0u16; 1 << 14];
    let mut parts = vec![
        CellPart {
            cell: 0,
            base: 0,
            grid: None,
            trigger_base: 0,
            triggers: &[],
        };
        65
    ];
    if let Ok((parts, n)) = physics::load_scene(
        view,
        &mut solids,
        &mut sc,
        &mut triggers,
        &mut tc,
        &mut meshes,
        &mut u16s,
        &mut parts,
    ) {
        keep(n);
        if let Some(mut w) = CellWorld::new(parts, &[], &[]) {
            for mask in [0, u64::MAX] {
                w.set_loaded(mask);
                keep(w.raycast(Vec3::ZERO, Vec3::new(0.0, -1.0, 0.0), 100.0, LAYER_ALL));
                let mut out = [0u16; 8];
                keep(w.overlap_aabb(
                    &trino_core::Aabb::new(Vec3::ONE * -50.0, Vec3::ONE * 50.0),
                    LAYER_ALL,
                    &mut out,
                ));
                // Physics 2.2 (issue #181): the turned boxes a v10 section
                // decodes meet a capsule cast and a penetration query.
                let capsule = CastShape::Capsule {
                    radius: 0.3,
                    height: 1.2,
                };
                keep(w.shape_cast(
                    capsule,
                    Vec3::new(-60.0, 1.0, 0.0),
                    Vec3::new(60.0, 1.0, 0.0),
                    LAYER_ALL,
                ));
                let mut pen = [Penetration {
                    index: 0,
                    normal: Vec3::ZERO,
                    depth: 0.0,
                }; 8];
                for k in 0..8 {
                    let c = Vec3::new(k as f32 * 12.0 - 12.0, 1.0, 0.0);
                    keep(w.penetration(capsule, c, LAYER_ALL, &mut pen));
                    keep(physics::deepest(&pen));
                }
            }
        }
    }
}

/// Walk a props section end to end: whatever the bytes say, nothing
/// panics, hangs or allocates (issue #174).
fn props_section(section: &trino_core::PropsSection<'_>) {
    // Structures of a damaged section can share their fields, so what a walk
    // meets is bounded and not what the section holds.
    let mut left = 4096;
    for p in section.iter().take(4096) {
        keep((p.node(), p.kind(), p.len(), p.enabled()));
        props_fields(&p, 0, &mut left);
        keep(section.props(p.node()).is_some());
        keep(section.blocks(p.node()).take(256).count());
        keep(section.block(p.node(), p.kind(), 1).is_some());
    }
}

/// The fields of a block, or of a structure `depth` deep.
fn props_fields(p: &trino_core::PropFields<'_>, depth: usize, left: &mut usize) {
    use trino_core::PropValue;
    for (key, value) in p.fields().take(256) {
        if *left == 0 || depth == 64 {
            return;
        }
        *left -= 1;
        keep(key);
        match value {
            PropValue::List(list) => {
                keep(list.kind());
                for i in 0..list.len().min(256) {
                    keep((
                        list.i32(i),
                        list.f32(i),
                        list.bool(i),
                        list.str(i),
                        list.vec2(i),
                        list.vec3(i),
                        list.color(i),
                        list.asset(i),
                        list.entity(i),
                    ));
                    keep((list.enum_index(i), list.flags(i), list.block(i)));
                    if let Some(f) = list.fields(i) {
                        props_fields(&f, depth + 1, left);
                    }
                }
            }
            PropValue::Struct(f) => props_fields(&f, depth + 1, left),
            PropValue::Curve(c) => {
                for t in [f32::NEG_INFINITY, -1.0, 0.5, 1e9, f32::NAN] {
                    keep(c.evaluate(t));
                }
                keep((c.pre(), c.post(), c.key(0), c.key(usize::MAX)));
            }
            other => {
                keep(other);
            }
        }
        keep((
            p.get_i32(key),
            p.get_f32(key),
            p.get_bool(key),
            p.get_str(key),
            p.get_vec2(key),
            p.get_vec3(key),
            p.get_color(key),
            p.get_asset(key),
            p.get_ref(key),
        ));
        keep((
            p.get_enum(key),
            p.get_flags(key),
            p.get_struct(key),
            p.get_block(key),
            p.get_curve(key),
        ));
    }
}

/// What `parse` promises of the fields it accepted: each reads back, by its
/// key and by its type, and so do those of the structures in it. How many
/// there are, all told.
fn props_read_back(p: &trino_core::PropFields<'_>, entries: usize, depth: usize) -> usize {
    use trino_core::{PropKind, PropValue};
    let empty = usize::from(p.is_empty());
    let most = trino_core::props::PROPS_MAX_DEPTH + empty;
    assert!(depth <= most, "a structure too deep");
    assert_eq!(p.fields().count(), p.len(), "a field does not read back");
    let mut all = p.len();
    for (key, value) in p.fields() {
        assert_eq!(p.get(key), Some(value), "a key reads another value");
        match value {
            PropValue::I32(_) => assert!(p.get_i32(key).is_some()),
            PropValue::F32(v) => assert!(p.get_f32(key).is_some() && v.is_finite()),
            PropValue::Bool(_) => assert!(p.get_bool(key).is_some()),
            PropValue::Str(_) => assert!(p.get_str(key).is_some()),
            PropValue::Vec2(_) => assert!(p.get_vec2(key).is_some()),
            PropValue::Vec3(_) => assert!(p.get_vec3(key).is_some()),
            PropValue::Color(_) => assert!(p.get_color(key).is_some()),
            PropValue::Asset(_) => assert!(p.get_asset(key).is_some()),
            PropValue::Entity(_) => {}
            PropValue::Enum(v) => assert_eq!(p.get_enum(key), Some(v)),
            PropValue::Flags(v) => assert_eq!(p.get_flags(key), Some(v)),
            PropValue::Struct(f) => {
                assert_eq!(p.get_struct(key), Some(f));
                all += props_read_back(&f, entries, depth + 1);
            }
            PropValue::Block(b) => {
                assert!(b.is_none_or(|b| b < entries), "a block past the entries");
                assert_eq!(p.get_block(key).is_some(), b.is_some());
            }
            PropValue::Curve(c) => {
                assert_eq!(p.get_curve(key), Some(c));
                assert!(!c.is_empty());
                let keys = (0..c.len()).map(|i| c.key(i).expect("a key does not read back"));
                let keys: Vec<trino_core::CurveKey> = keys.collect();
                assert!(keys.windows(2).all(|w| w[0].time < w[1].time));
                // The core's curve over the same keys.
                let own = trino_core::Curve::new(&keys, c.pre(), c.post());
                for t in [-1.0, 0.0, 0.3, 1e9, keys[0].time] {
                    let (read, own) = (c.evaluate(t), own.evaluate(t));
                    assert!(read.to_bits() == own.to_bits() || read.is_nan() && own.is_nan());
                }
            }
            PropValue::List(list) => {
                assert!(p.get_list(key).is_some());
                for i in 0..list.len() {
                    let read = match list.kind() {
                        PropKind::I32 => list.i32(i).is_some(),
                        PropKind::F32 => list.f32(i).is_some_and(f32::is_finite),
                        PropKind::Bool => list.bool(i).is_some(),
                        PropKind::Str => list.str(i).is_some(),
                        PropKind::Vec2 => list.vec2(i).is_some(),
                        PropKind::Vec3 => list.vec3(i).is_some(),
                        PropKind::Color => list.color(i).is_some(),
                        PropKind::Asset => list.asset(i).is_some(),
                        PropKind::Entity | PropKind::Block => true,
                        PropKind::Enum => list.enum_index(i).is_some(),
                        PropKind::Flags => list.flags(i).is_some(),
                        PropKind::Struct => list.fields(i).is_some(),
                        PropKind::Curve => false,
                    };
                    assert!(read, "a list element does not read back");
                    if let Some(f) = list.fields(i) {
                        all += props_read_back(&f, entries, depth + 1);
                    }
                }
            }
        }
    }
    all
}

/// A props section's bytes on their own (issue #174): the reader on
/// whatever they say, and, when `parse` accepts them, the promise it makes:
/// every entry, field and list element reads back, and what the validator
/// accepted for `node_count` nodes never names one past them.
pub fn props(data: &[u8]) {
    use trino_core::PropsSection;
    // Unvalidated, bounded to a few nodes: nothing panics or hangs.
    props_section(&PropsSection::new(data).for_nodes(4));
    props_section(&PropsSection::new(data));
    keep(PropsSection::parse_for(data, 4).is_ok());
    let Ok(sec) = PropsSection::parse(data) else {
        return;
    };
    assert_eq!(sec.iter().count(), sec.len(), "an entry does not read back");
    let mut last = None;
    let mut blocks = 0;
    let mut fields = 0;
    for p in sec.iter() {
        assert!(last.is_none_or(|l| l <= p.node()), "entries not ascending");
        if last != Some(p.node()) {
            // Its node's first block: all of them, in the section's order.
            assert_eq!(sec.props(p.node()), Some(p));
            blocks += sec
                .blocks(p.node())
                .inspect(|q| assert_eq!(q.node(), p.node()))
                .count();
        }
        last = Some(p.node());
        fields += props_read_back(&p, sec.len(), 0);
    }
    assert_eq!(blocks, sec.len(), "a block its node does not have");
    // Every record is one block's or one structure's: none is shared, and
    // none is nobody's.
    let held = u32::from_le_bytes(data[4..8].try_into().expect("the header"));
    assert_eq!(fields, held as usize, "a field shared or of nobody");
    // The same bytes held to a node count: every index is below it.
    if let Ok(four) = PropsSection::parse_for(data, 4) {
        for p in four.iter() {
            assert!(p.node() < 4);
            for (key, _) in p.fields() {
                assert!(p.get_ref(key).is_none_or(|n| n < 4));
            }
        }
    }
}

pub fn tscn(data: &[u8]) {
    let leaked: &'static mut [u8] = Box::leak(data.to_vec().into_boxed_slice());
    let ptr: *mut [u8] = leaked;
    {
        let bytes: &'static [u8] = unsafe { &*ptr };
        if let Ok(scene) = trino_core::scene::BakedScene::parse(bytes) {
            keep((
                scene.clear(),
                scene.camera(),
                scene.light(),
                scene.shadows(),
            ));
            // v28's cascades (issue #379), through the splits a frame makes.
            if let Some(s) = scene.shadows() {
                keep(trino_core::shadow_cascades::Splits::new(
                    0.1,
                    s.distance,
                    s.cascade_count(0),
                    s.cascade_split,
                ));
            }
            // v29's wind, as a frame reads it.
            keep(scene.wind().map(|w| w.at_time(1.0)));
            for r in scene.receivers() {
                keep(r);
            }
            // v16's lights (issue #176), through the picker a game uses.
            keep(scene.validate_lights().is_ok());
            let lights = scene.lights();
            let mut world = trino_core::EntityStore::<32>::new();
            world.spawn_iter(scene.nodes());
            let view = trino_core::LightView::new(&scene.camera(), trino_core::Vec2::new(4.0, 3.0));
            let mut picker = trino_core::LightPicker::new();
            for dt in [f32::INFINITY, 0.1] {
                let sources = world.light_sources(lights, 1);
                picker.pick(&view, &trino_core::Caps::PC, dt, sources);
                assert!(picker.lights().iter().all(|l| l.intensity.is_finite()));
            }
            keep(picker.shadows().count());
            // v19's effects and cameras (issue #339): a whole one is of the
            // scene's nodes, and its views are ones a renderer takes.
            let whole = scene.validate_tables().is_ok();
            let (effects, cameras) = (scene.effects(), scene.cameras());
            for e in effects.iter().take(4096) {
                assert!(!whole || effects.of(e.node as usize) == Some(e));
                keep(e);
            }
            for c in cameras.iter().take(4096) {
                let matrix = scene.nodes().nth(c.node as usize).map(|n| n.matrix);
                assert!(!whole || matrix.is_some());
                keep(c.at(&matrix.unwrap_or(trino_core::Mat34::IDENTITY)));
                assert!(!whole || (c.near > 0.0 && c.far.is_finite()));
            }
            for node in scene.nodes().take(4096) {
                keep(node.position());
                keep(node.world_aabb());
                keep(node.has_tag("player"));
                for t in node.tags.iter() {
                    keep(t);
                }
                for l in node.lod.iter() {
                    keep(l);
                }
                // v27: how far a level that `lod: Auto` worked out reaches.
                keep(
                    (0..node.lod.len().min(64))
                        .map(|i| node.lod.reach(i))
                        .sum::<f32>(),
                );
                keep(node.lod_from(Vec3::new(1.0, 2.0, 3.0)));
                keep(node.lod_from_biased(Vec3::ZERO, 0.5));
                // v8's accessibility block (issue #96).
                keep(node.semantic());
                keep(node.outline());
            }
            // v22's chunks (issue #377): each by its tag.
            keep(scene.validate_vis().is_ok());
            for door in scene.doors().take(4096) {
                keep(door);
            }
            for cell in 0..64 {
                keep(scene.cell_env(cell));
            }
            for tag in [*b"DOOR", *b"CENV", *b"CASC", *b"PNTM", *b"AAA1"] {
                keep(scene.chunk(tag));
            }
            // v25's painted instance masks (issue #372).
            let masks = scene.masks();
            for i in 0..scene.node_count().min(64) {
                keep(trino_core::scene::mask_of(masks, i));
            }
            // v26's plants (issue #374).
            let plants = scene.chunk(trino_core::foliage::FOLI_TAG);
            if let Some(ids) = plants.and_then(trino_core::foliage::foli_ids) {
                keep(ids.take(4096).count());
            }
            // v9's and v10's physics section (issues #115, #181): decoded and
            // queried, and the v8 path's gather and grid over the same nodes.
            physics_section(&scene.view());
            keep(scene.find("player"));
            // v11's props section (issue #174): every entry, field and list
            // element, and the per-node lookup the game uses.
            keep(scene.validate_props());
            // v12's surfaces section (issue #177): validated, and every
            // node's block decoded.
            keep(scene.validate_surfaces());
            for node in scene.nodes().take(64) {
                keep(node.submesh_surfaces().map(|s| s.as_slice().len()));
            }
            // v23's surfaces with maps (issue #365): a whole table has every
            // set a node names.
            let whole = scene.validate_surface_sets().is_ok();
            let sets = scene.surface_sets();
            for s in sets.iter().take(4096) {
                assert!(trino_core::Surface::unpack(&s.pack()) == s);
            }
            for node in scene.nodes().take(64) {
                keep(node.surface(sets));
                let named = node.submesh_surfaces();
                let named = named.iter().flat_map(|s| (0..8).filter_map(|i| s.set(i)));
                for i in named {
                    assert!(!whole || sets.get(i).is_some());
                }
            }
            props_section(&scene.props_section());
            for i in 0..scene.node_count().min(64) {
                keep(scene.props(i).map(|p| p.kind().len()));
            }
        }
        // A grouped scene's view (any lifetime).
        if let Ok(view) = trino_core::scene::TscnView::parse(bytes) {
            physics_section(&view);
            keep(view.validate_props());
            keep(view.validate_surfaces());
            // The same answer as the scene's own.
            let whole = view.validate_lights();
            let scene = trino_core::BakedScene::parse(bytes).map(|s| s.validate_lights());
            assert!(scene.is_err() || scene == Ok(whole));
            props_section(&view.props_section());
            keep(view.props(0).map(|p| p.len()));
        }
    }
    // Every borrow of `bytes` ended with the block above.
    drop(unsafe { Box::from_raw(ptr) });
}

/// TTUN (issue #184): the header, then the payload read as a struct of every
/// kind of field, over and over: a table of any shape, and one that ends
/// anywhere.
pub fn ttun(data: &[u8]) {
    use trino_core::tuning::{TuningError, TuningReader};
    let schema = data
        .get(8..12)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let Ok((version, mut r)) = TuningReader::open(data, schema) else {
        return;
    };
    keep(version);
    assert!(matches!(
        TuningReader::open(data, !schema),
        Err(TuningError::Schema)
    ));
    fn round(r: &mut TuningReader<'_>) -> Option<()> {
        keep(r.text()?);
        keep((r.f32()?, r.i32()?, r.bool()?, r.vec2()?, r.vec3()?));
        keep((r.color()?, r.list::<_, 3>(|r| r.f32())?));
        Some(())
    }
    let mut rounds = 0;
    while !r.is_empty() && round(&mut r).is_some() {
        rounds += 1;
    }
    assert!(rounds <= data.len(), "every round reads something");
}

/// TPFX: the effect, a system built from it, a burst and a few updates.
pub fn tpfx(data: &[u8]) {
    let Ok(effect) = trino_core::Effect::parse(data) else {
        return;
    };
    let mut out = [0u8; trino_core::particles::TPFX_BYTES];
    effect.write(&mut out);
    let back = trino_core::Effect::parse(&out).expect("a written TPFX parses");
    let mut again = [0u8; trino_core::particles::TPFX_BYTES];
    back.write(&mut again);
    assert_eq!(out, again, "TPFX write → parse → write is stable");
    let mut sys = trino_core::ParticleSystem::<64>::from_effect(&effect, 7);
    sys.scale_limit(0.5);
    sys.burst(80);
    for _ in 0..4 {
        sys.update(1.0 / 30.0);
    }
    sys.draw(&mut Null::default());
    keep(sys.len());
}

/// TPNM: a painted instance's mask, and every vertex color under it.
pub fn tpnm(data: &[u8]) {
    let Some(mask) = trino_core::paint::MaskBlob::parse(data) else {
        return;
    };
    for (model, surf) in mask.meshes() {
        for surf in surf {
            keep(trino_core::paint::painted_color([200; 4], *surf));
        }
        keep(model);
    }
}

/// TIMP: every region, the view picked from a few angles, a draw.
pub fn timp(data: &[u8]) {
    let Ok(imp) = trino_core::Impostor::parse(data) else {
        return;
    };
    keep(imp.atlas_size());
    keep(trino_core::Impostor::model_hash(data));
    keep(trino_core::Impostor::pitch(data));
    for i in 0..=255u8 {
        keep(imp.region(i));
    }
    let mut r = Null::default();
    for eye in [
        Vec3::new(3.0, 1.0, 0.0),
        Vec3::new(-2.0, 0.5, -2.0),
        Vec3::ZERO,
    ] {
        keep(imp.view_for(&Mat34::IDENTITY, eye));
        imp.draw(&mut r, &Mat34::IDENTITY, eye, Color::WHITE);
    }
    let mut out = [0u8; 4096];
    let n = imp.write(1, 15.0, &mut out);
    if n > 0 {
        let back = trino_core::Impostor::parse(&out[..n]).expect("a written TIMP parses");
        keep(back);
    }
}

/// TFNT: glyphs for every byte value and a few non-ASCII chars, measure,
/// layout and draw through the glyph index.
pub fn tfnt(data: &[u8]) {
    use trino_core::text::{self, BitmapFont, GlyphIndex};
    let Ok(font) = BitmapFont::parse(data) else {
        return;
    };
    let index = GlyphIndex::build(&font);
    let font = font.with_index(&index);
    for c in (0u32..256)
        .filter_map(char::from_u32)
        .chain(['ç', 'é', 'ß', '中', '\u{FFFD}'])
    {
        keep(font.glyph(c));
        keep(font.glyph_or_fallback(c));
    }
    let sample = "Olá, mundo! 0123\nçãõ ?";
    keep(font.line_width(sample));
    keep(font.measure(sample, 2.0));
    let params = trino_core::TextParams::default();
    let mut n = 0;
    text::layout(&font, Vec2::ZERO, sample, &params, &mut |_, _| n += 1);
    keep(n);
}

/// TSN2 sound blobs (the runtime's header view; the PC's decode is the
/// `tsn2_decode` host target).
pub fn tsn2(data: &[u8]) {
    if let Ok(blob) = trino_core::SoundBlob::parse(data) {
        let h = blob.header();
        keep(h);
        keep(blob);
        // The bound check the PC and the Web run before lewton (#121).
        keep(trino_core::vorbis::check(blob.payload));
    }
    keep(trino_core::vorbis::check(data));
}

/// TMIX: the project mix, applied to a bus mixer.
pub fn tmix(data: &[u8]) {
    let Ok(mix) = trino_core::MixerConfig::parse(data) else {
        return;
    };
    let mut out = vec![0u8; mix.encoded_len()];
    let n = mix.encode(&mut out);
    let back = trino_core::MixerConfig::parse(&out[..n]).expect("a written TMIX parses");
    let mut again = vec![0u8; back.encoded_len()];
    let m = back.encode(&mut again);
    assert_eq!(
        out[..n],
        again[..m],
        "TMIX encode → parse → encode is stable"
    );
}

/// The 4-byte bus settings a console save stores.
pub fn bus_settings(data: &[u8]) {
    let mut b = [0u8; 4];
    let n = data.len().min(4);
    b[..n].copy_from_slice(&data[..n]);
    let s = trino_core::BusSettings::from_bytes(b);
    let back = trino_core::BusSettings::from_bytes(s.to_bytes());
    assert_eq!(
        back.to_bytes(),
        s.to_bytes(),
        "bus settings repack is stable"
    );
}

/// TUIL: the screen, laid out headless and driven by a few inputs, then
/// drawn on the N64's caps.
pub fn tuil(data: &[u8]) {
    use trino_core::ui::{Ui, UiEnv, UiScreen};
    let Ok(screen) = UiScreen::parse(data) else {
        return;
    };
    let mut ui = Ui::<64>::new();
    let idle = InputState::default();
    let mut down = InputState::default();
    down.set(trino_core::Button::DpadDown, true);
    let mut a = InputState::default();
    a.set(trino_core::Button::A, true);
    for (now, prev) in [(&idle, &idle), (&down, &idle), (&idle, &down), (&a, &idle)] {
        for e in ui.update(&screen, now, prev, 1.0 / 60.0).iter() {
            keep(e);
        }
    }
    let mut r = Null::default();
    let env = UiEnv::of_caps(&Caps::N64);
    ui.draw(&mut r, &screen, &env);
    keep(ui.stats());
}

/// TSTO: every panel, layer, key and voice, then the player driven to the
/// end with buttons and drawn on the N64's and 3DS's caps.
pub fn tsto(data: &[u8]) {
    use trino_core::story::{Story, StoryButtons, StoryEnv, StoryPlayer, camera_at, layer_rect};
    let Ok(story) = Story::parse(data) else {
        return;
    };
    let lang = trino_core::LangId::new("pt-BR");
    for i in 0..story.panels as usize {
        let p = story.panel(i);
        keep((p.seconds, p.fade, p.text, p.group, story.voice(&p, lang)));
        for j in 0..p.layers as usize {
            let l = story.layer(&p, j);
            let camera = camera_at(&story, &p, p.seconds * 0.5, false);
            keep(layer_rect(trino_core::Vec2::new(320.0, 240.0), &l, camera));
        }
    }
    struct Devices;
    impl trino_core::Platform for Devices {
        fn now_micros(&self) -> u64 {
            0
        }
        fn log(&self, _: &str) {}
    }
    struct Mute;
    impl trino_core::Audio for Mute {
        fn play_sound(&mut self, _: trino_core::SoundId) {}
        fn play_music(&mut self, _: trino_core::MusicId, _: bool) {}
        fn stop_music(&mut self) {}
        fn set_master_volume(&mut self, _: f32) {}
    }
    struct Keys;
    impl trino_core::ui::UiStrings for Keys {
        fn get(&self, _: &str) -> Option<&str> {
            Some("a caption of a few words, to wrap on a narrow screen")
        }
    }
    let access = trino_core::AccessSettings::default();
    let env = StoryEnv::new(&Keys, lang, access);
    let mut player = StoryPlayer::new();
    player.start(None);
    let mut r = Null::default();
    for frame in 0..200u32 {
        let buttons = StoryButtons {
            advance: frame % 5 == 4,
            pause: frame % 31 == 30,
            skip_pressed: frame == 190,
            skip_held: frame > 190,
        };
        player.update(&story, &mut Devices, &mut Mute, buttons, &env, 0.1);
        if frame % 7 == 0 {
            player.draw(&mut r, &story, &env);
        }
    }
    keep((player.panel(), player.time(), player.state()));
}

/// TSTR: every entry, the locale, font remaps and plural forms, and the
/// lookups through a localizer.
pub fn tstr(data: &[u8]) {
    use trino_core::i18n::{Localizer, StrKey, table::StringTable};
    let Ok(table) = StringTable::parse(data) else {
        return;
    };
    keep((
        table.version(),
        table.lang(),
        table.fallback(),
        table.name(),
    ));
    keep(table.locale());
    keep(table.group());
    keep(table.font(trino_core::FontId(1)));
    for r in table.font_remaps() {
        keep(r);
    }
    for h in table.hashes().take(4096) {
        if let Some(e) = table.entry_hash(h) {
            keep(e.text());
        }
    }
    keep(table.lookup("menu.start"));
    let mut loc = Localizer::<'_, 2>::default();
    if loc.add(table).is_ok() {
        let k = StrKey::new("menu.start");
        keep(loc.tr(k));
        for n in [0, 1, 2, 5, 21, -1, i64::MAX] {
            keep(loc.plural(k, n));
        }
        let mut buf = trino_core::TextBuf::<64>::new();
        keep(loc.tr_fmt(k, &[trino_core::Arg::int("n", 3)], &mut buf));
    }
}

/// TACH plus the save form games keep in their EEPROM/SD save.
pub fn tach(data: &[u8]) {
    use trino_core::services::table::AchievementTable;
    let Ok(t) = AchievementTable::parse(data) else {
        return;
    };
    keep((t.len(), t.stat_count(), t.presence_count()));
    for a in t.iter() {
        keep(a);
        keep(t.index(a.id));
    }
    for s in t.stats() {
        keep(s);
        keep(t.stat_index(s.id));
    }
    for k in t.presence_keys() {
        keep(k);
    }
    let mut st = trino_core::AchievementState::EMPTY;
    for i in 0..t.len() {
        st.set_unlocked(i, i % 2 == 0);
    }
    let mut out = [0u8; 512];
    let n = st.pack_for(&t, &mut out);
    if n > 0 {
        let (back, used) = trino_core::AchievementState::unpack(&out[..n]).expect("pack → unpack");
        assert_eq!(used, n);
        keep(back);
    }
}

/// `AchievementState::unpack`: bytes from a console save.
pub fn achievement_state(data: &[u8]) {
    let Ok((st, used)) = trino_core::AchievementState::unpack(data) else {
        return;
    };
    assert!(used <= data.len());
    keep(st.unlocked_count());
}

/// TACC: palettes per color-vision mode, captions, icons, the theme.
pub fn tacc(data: &[u8]) {
    use trino_core::access::{CvdMode, data::AccessData};
    let Ok(d) = AccessData::parse(data) else {
        return;
    };
    keep((d.color_count(), d.caption_count(), d.icon_count()));
    for mode in CvdMode::ALL {
        keep(d.color("danger", mode));
        for id in 0..d.color_count().min(64) as u32 {
            keep(d.color_id(id, mode));
        }
        keep(d.palette(["a", "b", "c", "d"], mode));
    }
    keep(d.caption(1));
    keep(d.icon(SpriteId(1)));
    keep(d.contrast_theme());
}

/// TANG: the graph, an instance driven through every state.
pub fn tang(data: &[u8]) {
    use trino_core::{AnimGraph, AnimGraphInstance};
    let Ok(g) = AnimGraph::parse(data) else {
        return;
    };
    keep((
        g.model(),
        g.param_count(),
        g.state_count(),
        g.transition_count(),
        g.clip_count(),
    ));
    for i in 0..g.param_count() {
        keep(g.param_info(i));
    }
    for i in 0..g.clip_count() {
        keep(g.clip(i));
    }
    for t in 0..g.transition_count() {
        keep(g.transition(t));
    }
    let mut inst = AnimGraphInstance::new(&g);
    for s in 0..g.state_count().min(32) {
        let st = g.state(s);
        for p in 0..4 {
            keep(g.point(&st, p));
        }
        for p in 0..g.param_count() {
            inst.set_float(p, 0.7);
            inst.set_bool(p, true);
            inst.set_trigger(p);
        }
        inst.play(s, 0.1);
        for _ in 0..3 {
            inst.update(&g, 1.0 / 30.0);
        }
        let mut c = [trino_core::anim::graph::Contribution {
            clip: 0,
            time: 0.0,
            weight: 0.0,
        }; 4];
        keep(inst.contributions(&g, &mut c));
        keep(inst.feet(&g));
        keep(inst.anim(&g));
        keep(inst.root_motion());
        keep(inst.digest());
        // Layers, 2D spaces and inertia (issue #112): the whole pose and
        // its folds.
        let pose = inst.pose(&g);
        for caps in [
            trino_core::anim::AnimLayers::AREF,
            trino_core::anim::AnimLayers {
                layers: 2,
                clips: 6,
            },
            trino_core::anim::AnimLayers::MAX,
        ] {
            keep(pose.fold(caps));
            keep(pose.table_entry(caps, 3));
        }
        keep((pose.to_ref(), pose.digest()));
        for l in 0..=g.layer_count() {
            keep(inst.layer_contributions(&g, l, &mut c));
            keep((
                inst.layer_state(l),
                inst.layer_transition(l),
                inst.inertia(l),
            ));
        }
    }
    for l in 1..=g.layer_count() {
        keep(g.layer(l));
    }
    // v3 binds: each bound model's view (issue #138).
    for b in 0..g.bind_count() {
        if let Some(v) = g.for_model(g.bind_model(b)) {
            for l in 1..=v.layer_count() {
                keep(v.layer(l).mask);
            }
        }
    }
    // The decoded tables play what the blob plays (issue #138): a
    // differential target, it panics where they part.
    use trino_core::anim::{GraphInstance, GraphTables};
    let mut memory = vec![core::mem::MaybeUninit::<u8>::uninit(); GraphTables::bytes_for(&g)];
    let arena = trino_core::mem::Arena::new(&mut memory);
    let t = GraphTables::decode_in(&g, &arena).expect("bytes_for is enough");
    let mut a = AnimGraphInstance::new(&g);
    let mut b = AnimGraphInstance::new(&t);
    let mut c = GraphInstance::<2, 0, 0>::new(&t);
    for step in 0..48 {
        for p in 0..g.param_count() {
            let v = match (step + p) % 5 {
                0 => 1.0,
                1 => 0.0,
                2 => 0.6,
                3 => -2.5,
                _ => continue,
            };
            a.set_float(p, v);
            b.set_float(p, v);
            c.set_float(p, v);
        }
        let dt = if step % 7 == 0 { 0.2 } else { 1.0 / 60.0 };
        a.update(&g, dt);
        b.update(&t, dt);
        c.update(&t, dt);
        assert_eq!(a.digest(), b.digest(), "tables vs blob, update {step}");
        assert_eq!(
            a.pose(&g).digest(),
            b.pose(&t).digest(),
            "tables vs blob pose, update {step}"
        );
        assert_eq!(a.events().as_slice(), b.events().as_slice());
        keep((c.digest(), c.pose(&t).digest()));
    }
}

/// TFAC (issue #397): parse, read every accessor, run `Face::update`,
/// `apply` on a joint slice, `cell_eyes`, `cell_mouth` and `clip_event`.
pub fn tfac(data: &[u8]) {
    use trino_core::{EventId, Expr, ExprId, Face, FaceRig, Mat34, Vec3, Vowel};
    let Ok(rig) = FaceRig::parse(data) else {
        return;
    };
    keep((
        rig.flags(),
        rig.model(),
        rig.joint_count(),
        rig.head_joint(),
        rig.distance(),
        rig.life(),
        rig.gaze_limits(),
        rig.head_rest(),
        rig.head_inverse(),
        rig.head_position(),
        rig.face_joint_count(),
    ));
    for i in 0..rig.face_joint_count() {
        keep(rig.face_joint(i));
    }
    keep((
        rig.has_pose(Expr::JOY),
        rig.eye_cell(Expr::JOY),
        rig.mouth_cell(Vowel::A.expr()),
        rig.event(EventId::from_name("face:joy:0.7:0.2")),
    ));
    let mut face = Face::new(7);
    face.set(Expr::JOY, 0.7);
    face.fade(Expr::SURPRISE, 0.5, 0.2);
    face.speak(Vowel::A, 0.8);
    face.look_at(Vec3::new(1.0, 1.5, 2.0));
    let head = Mat34::IDENTITY;
    for dt in [0.0, 0.016, 0.1, 0.5, f32::NAN] {
        face.update(&rig, &head, dt);
    }
    face.set(Expr::BLINK_L, 1.0);
    face.set(Expr::BLINK_R, 0.6);
    face.event("face:anger:0.4:0.1");
    face.clip_event(&rig, EventId::from_name("face:joy:0.7:0.2"));
    keep((
        face.gaze(),
        face.blinking(),
        face.closed(Expr::BLINK_L),
        face.cell_eyes(&rig),
        face.cell_mouth(&rig),
        face.weight(ExprId::from_name("joy")),
    ));
    let mut joints = [Mat34::IDENTITY; trino_core::render3d::POSE_JOINTS];
    let n = rig.joint_count().min(joints.len());
    keep(face.apply(&rig, &mut joints[..n]));
    face.life(false);
    face.look_ahead();
    face.update(&rig, &head, 0.05);
}

/// TPAL: every surface and layer of a palette.
pub fn tpal(data: &[u8]) {
    let Ok(p) = trino_core::palette::SurfacePalette::parse(data) else {
        return;
    };
    keep((p.size(), p.span_m(), p.blend(), p.dirt_scale(), p.vary()));
    keep((p.dirt(), p.tints()));
    for i in 0..=p.len() {
        keep(p.entry(i));
    }
    for i in 0..=p.layers() {
        keep((p.color_layer(i), p.maps_layer(i)));
    }
}

/// TLUT: the grade, applied to a few colors.
pub fn tlut(data: &[u8]) {
    let Ok(lut) = trino_core::post::Lut::parse(data) else {
        return;
    };
    let s = lut.size() as u32;
    keep(lut.texels());
    keep(lut.texel(0, 0, 0));
    keep(lut.texel(s.saturating_sub(1), s / 2, s.saturating_sub(1)));
    for c in [[0.0, 0.0, 0.0], [1.0, 0.5, 0.25], [2.0, -1.0, f32::NAN]] {
        keep(lut.apply(c));
    }
    keep(lut.apply_color(Color::rgba(10, 200, 90, 255)));
}

/// TCOL: the collider, queries through its BVH.
pub fn tcol(data: &[u8]) {
    use trino_core::physics::Aabb;
    use trino_core::physics::{MeshCollider, MeshInstance};
    let Ok(m) = MeshCollider::parse(data) else {
        return;
    };
    keep((
        m.vertex_count(),
        m.triangle_count(),
        m.node_count(),
        m.bounds(),
    ));
    for i in 0..m.vertex_count().min(2048) {
        keep(m.vertex(i));
    }
    for t in 0..m.triangle_count().min(2048) {
        keep(m.tri(t));
    }
    let b = m.bounds();
    let mut hits = 0;
    m.for_each_tri(&b, |_| {
        hits += 1;
        hits < 4096
    });
    let inst = MeshInstance::new(m, Mat34::IDENTITY);
    for t in 0..m.triangle_count().min(256) {
        keep(inst.triangle(t));
    }
    keep(inst.raycast(Vec3::new(0.0, 10.0, 0.0), Vec3::new(0.0, -1.0, 0.0), 100.0));
    let mut out = [0u32; 64];
    keep(inst.tris_in(
        &Aabb::new(Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)),
        &mut out,
    ));
}

/// TFOL: a scene's foliage patches.
pub fn tfol(data: &[u8]) {
    let Ok(f) = trino_core::foliage::Foliage::parse(data) else {
        return;
    };
    for i in 0..=f.species_count() {
        keep(f.species(i).map(|s| s.model.0));
    }
    // No plant is two runs', nor a run two patches': the walk is the file's.
    let mut walked = 0usize;
    for patch in f.patches() {
        for run in patch.runs() {
            assert!((run.species as usize) < f.species_count());
            keep(run.plant(run.len()).is_none());
            walked += run.len();
        }
    }
    assert!(walked <= f.plant_count());
    // What a game does each frame.
    let eye = trino_core::Vec3::new(0.0, 2.0, 0.0);
    f.visit(
        &trino_core::foliage::FoliageView::new(eye),
        |i, instance| {
            keep((i, instance.matrix));
        },
    );
}

/// TPHY: the layer matrix.
pub fn tphy(data: &[u8]) {
    let Some(m) = trino_core::physics::LayerMatrix::parse(data) else {
        return;
    };
    for i in 0..m.len().min(64) {
        keep(m.mask(i));
    }
    keep(m.mask_for(0xFFFF));
}

/// TBND: the table, every entry's path and payload, each decoded into a
/// buffer of its announced size (capped: a loader caps it too).
pub fn tbnd(data: &[u8]) {
    use trino_core::bundle::{self, Bundle};
    keep(Bundle::prefix_len(data));
    let Ok(b) = Bundle::parse(data) else { return };
    keep(b.read_total(trino_core::HwTier::Base));
    keep(b.read_total(trino_core::HwTier::Expanded));
    for e in b.entries().take(1024) {
        keep(b.path(&e));
        keep(b.payload_range(&e));
        keep(e.loads_on(trino_core::HwTier::Base));
        if let Some(stored) = b.stored(&e)
            && (e.raw as usize) <= MAX_DECODE
        {
            let mut out = vec![0u8; e.raw as usize];
            if bundle::decode(&e, stored, &mut out).is_ok() {
                keep(bundle::hash(&out));
            }
        }
    }
}

/// Largest buffer a target allocates from a size an input announces.
pub const MAX_DECODE: usize = 1 << 20;

/// LZ4 block decode (bundles, the Web pack).
pub fn lz4(data: &[u8]) {
    let mut out = [0u8; 8192];
    if let Ok(n) = trino_core::lz4::decompress(data, &mut out) {
        assert!(n <= out.len());
    }
    let mut exact = [0u8; 300];
    keep(trino_core::lz4::decompress_exact(data, &mut exact));
}

/// TREC: every frame of a recording.
pub fn trec(data: &[u8]) {
    use trino_core::replay::{Header, Reader};
    if let Ok(h) = Header::parse(data) {
        let back = Header::parse(&h.to_bytes()).expect("a written TREC header parses");
        assert_eq!(back.to_bytes(), h.to_bytes(), "TREC header round trip");
    }
    let Ok(mut r) = Reader::new(data) else { return };
    // A v2 recording's snapshot (issue #117) lies inside the input.
    if let Some(snap) = r.snapshot() {
        assert!(snap.len() <= data.len() && r.header().has_snapshot());
    }
    let mut frames = 0;
    while let Some(f) = r.next_frame() {
        frames += 1;
        if f.is_err() || frames > 100_000 {
            break;
        }
    }
    let cur = r.cursor();
    let mut again = Reader::resume(data, cur);
    keep(again.next_frame());
    r.rewind();
    keep(r.next_frame());
}

/// TTRC: trace packets, and the log lines consoles print them as.
pub fn ttrc(data: &[u8]) {
    use trino_core::trace::{Packet, TraceLine};
    let mut at = 0;
    while at < data.len() {
        match Packet::parse(&data[at..]) {
            Ok((p, len)) => {
                keep(p);
                assert!(len > 0);
                at += len;
            }
            Err(_) => break,
        }
    }
    if let Ok(text) = core::str::from_utf8(data) {
        let mut out = [0u8; 4096];
        for line in text.lines().take(256) {
            if let Some(l) = TraceLine::parse(line) {
                keep(l.decode(&mut out));
            }
            keep(trino_core::trace::base64_decode(line, &mut out));
        }
    }
}

/// The 24-byte network pad and the input sets games exchange (#67).
pub fn netpad(data: &[u8]) {
    let mut b = [0u8; trino_core::NET_PAD_LEN];
    let n = data.len().min(b.len());
    b[..n].copy_from_slice(&data[..n]);
    let pad = trino_core::NetPad::from_bytes(b);
    let back = trino_core::NetPad::from_bytes(pad.to_bytes());
    assert_eq!(back.to_bytes(), pad.to_bytes(), "NetPad repack is stable");
    let mut k = [0u8; 16];
    let m = data.len().min(16);
    k[..m].copy_from_slice(&data[..m]);
    keep(trino_core::KeySet::from_bytes(k));
    // Issue #117: the 32-byte input with keys, pointer and wheel. Any
    // bytes decode, and a decoded input crosses again unchanged.
    let mut w = [0u8; trino_core::NET_INPUT_LEN];
    let n = data.len().min(w.len());
    w[..n].copy_from_slice(&data[..n]);
    let input = trino_core::NetInput::from_bytes(w);
    let all = trino_core::NetExtras {
        keys: true,
        pointer: true,
    };
    let s = input.to_input((320, 240));
    let again = trino_core::NetInput::from_input(&s, all, (320, 240)).to_input((320, 240));
    assert_eq!(again, s, "NetInput decodes to a fixed point");
}

// ------------------------------------------------------------------- saves

/// A save medium in RAM (an EEPROM image).
pub struct Ram(pub Vec<u8>);

impl trino_core::save::Medium for Ram {
    fn size(&self) -> usize {
        self.0.len()
    }
    fn read(&mut self, at: usize, buf: &mut [u8]) {
        buf.copy_from_slice(&self.0[at..at + buf.len()]);
    }
    fn write(&mut self, at: usize, data: &[u8]) {
        self.0[at..at + data.len()].copy_from_slice(data);
    }
}

/// The save frame on a raw medium (the N64 EEPROM's A/B slots) and on a
/// slot file (PC, Web, 3DS): the input is the medium's bytes. Whatever the
/// medium holds, reading never panics, and a save written next reads back.
pub fn save_frame(data: &[u8]) {
    use trino_core::save;
    // 512 B and 2 KB EEPROMs, and whatever size the input is.
    for size in [
        512usize,
        2048,
        data.len().clamp(2 * save::SLOT_HEADER + 64, 4096),
    ] {
        let mut img = vec![0xFFu8; size];
        let n = data.len().min(size);
        img[..n].copy_from_slice(&data[..n]);
        let mut m = Ram(img);
        let mut scratch = vec![0u8; size];
        let mut out = vec![0u8; size];
        let found = save::find_newest(&mut m, &mut scratch);
        let len = save::read_newest(&mut m, &mut out, &mut scratch);
        if let Some(f) = found {
            assert!(f.offset + f.span <= size, "a found slot lies on the medium");
        }
        keep(len);
        let mut body = vec![0u8; size];
        let mut lz = save::Lz::default();
        let new = b"after-damage-save";
        save::write_now(&mut m, new, &mut body, &mut scratch, &mut lz).expect("a small save fits");
        let got = save::read_newest(&mut m, &mut out, &mut scratch);
        assert_eq!(
            &out[..got],
            new,
            "a save written over any medium reads back"
        );
    }
    // A slot file as the PC, the Web and the 3DS keep them, and two of
    // them as a store.
    if let Ok(v) = save::parse_slot(data) {
        assert!(v.data.len() + save::SLOT_HEADER == data.len());
    }
    if let Ok(v) = save::parse_host_slot(data) {
        assert!(v.data.len() + save::SLOT_HEADER == data.len());
    }
    let half = data.len() / 2;
    let mut store = Files(
        [Some(data[..half].to_vec()), Some(data[half..].to_vec())],
        None,
        None,
    );
    let mut out = vec![0u8; 4096];
    let mut scratch = vec![0u8; 4096];
    let r = save::read_slot_files(&mut store, &mut out, &mut scratch).expect("a RAM store reads");
    assert!(r.len <= 4096 || r.slot.is_none());
    let mut file = vec![0u8; 4096];
    save::write_slot_files(&mut store, b"next", &mut scratch, &mut file)
        .expect("a RAM store writes");
    let r2 = save::read_slot_files(&mut store, &mut out, &mut scratch).unwrap();
    assert_eq!(
        &out[..r2.len],
        b"next",
        "a slot-file save written after any damage reads back"
    );
    assert_eq!(r2.status, trino_core::SaveStatus::Ok);
    // The host slot path ("T2"/"T3" + corrupted-backup preservation).
    let mut host_store = Files(
        [Some(data[..half].to_vec()), Some(data[half..].to_vec())],
        None,
        None,
    );
    let hr = save::read_host_slot_files(&mut host_store, &mut out, &mut scratch)
        .expect("a host RAM store reads");
    assert!(hr.len <= 4096 || hr.slot.is_none());
    save::write_host_slot_files(&mut host_store, b"next-host", &mut scratch, &mut file)
        .expect("a host RAM store writes");
    let hr2 = save::read_host_slot_files(&mut host_store, &mut out, &mut scratch).unwrap();
    assert_eq!(&out[..hr2.len], b"next-host");
    assert_eq!(hr2.status, trino_core::SaveStatus::Ok);
    if hr.slot.is_none()
        && matches!(
            hr.status,
            trino_core::SaveStatus::Corrupted | trino_core::SaveStatus::UnsupportedVersion
        )
    {
        assert!(
            host_store.2.as_deref().is_some_and(|b| !b.is_empty()),
            "a corrupted or unsupported host store keeps a copy aside"
        );
    }
    // The legacy single-frame layout.
    if data.len() >= save::HEADER {
        let h: [u8; save::HEADER] = data[..save::HEADER].try_into().unwrap();
        keep(save::verify(&h, &data[save::HEADER..]));
    }
}

/// Two slot files in RAM (the PC's files, the Web's keys, the 3DS's SD
/// files), a legacy one, and the single corrupted-backup copy.
pub struct Files(
    pub [Option<Vec<u8>>; 2],
    pub Option<Vec<u8>>,
    pub Option<Vec<u8>>,
);

impl trino_core::save::SlotStore for Files {
    fn read_slot(
        &mut self,
        slot: u8,
        buf: &mut [u8],
    ) -> Result<Option<usize>, trino_core::SaveError> {
        Ok(self.0[slot as usize].as_ref().map(|f| {
            let n = f.len().min(buf.len());
            buf[..n].copy_from_slice(&f[..n]);
            f.len()
        }))
    }
    fn write_slot(&mut self, slot: u8, bytes: &[u8]) -> Result<(), trino_core::SaveError> {
        self.0[slot as usize] = Some(bytes.to_vec());
        Ok(())
    }
    fn read_legacy(&mut self, buf: &mut [u8]) -> Result<Option<usize>, trino_core::SaveError> {
        Ok(self.1.as_ref().map(|f| {
            let n = f.len().min(buf.len());
            buf[..n].copy_from_slice(&f[..n]);
            f.len()
        }))
    }
}

impl trino_core::save::HostSlotStore for Files {
    fn keep_corrupted(&mut self, bytes: &[u8]) -> Result<(), trino_core::SaveError> {
        self.2 = Some(bytes.to_vec());
        Ok(())
    }
}

/// The save compressor's decoder, and compress → decompress round trips.
pub fn save_lz(data: &[u8]) {
    use trino_core::save;
    let mut out = [0u8; 2048];
    keep(save::decompress(data, &mut out));
    let src = &data[..data.len().min(2048)];
    let mut packed = [0u8; 4096];
    let mut lz = save::Lz::default();
    if let Some(n) = save::compress(src, &mut packed, &mut lz) {
        let mut back = [0u8; 2048];
        assert_eq!(save::decompress(&packed[..n], &mut back), Some(src.len()));
        assert_eq!(&back[..src.len()], src, "LZ round trip");
    }
}

// -------------------------------------------------------------- text files

/// Text the core parses: the quality preset table and settings lines, the
/// accessibility settings, thread counts, tilemaps, language tags.
pub fn core_text(data: &[u8]) {
    let Ok(text) = core::str::from_utf8(data) else {
        return;
    };
    use trino_core::quality::{PresetTable, QualitySettings};
    let table = PresetTable::parse(text);
    keep(table);
    keep(QualitySettings::parse_text(
        QualitySettings::default(),
        text,
    ));
    keep(trino_core::AccessSettings::parse_text(
        trino_core::AccessSettings::DEFAULT,
        text,
    ));
    for line in text.lines().take(64) {
        keep(trino_core::ThreadSetting::parse(line));
        keep(trino_core::LangTag::parse(line));
        keep(trino_core::PadFamily::parse(line));
        keep(trino_core::CrashConsent::parse(line));
    }
    if let Ok(map) = trino_core::tilemap::Tilemap::parse(text) {
        keep(map.pixel_size());
        for c in map.cells().take(4096) {
            keep(c);
        }
        keep(map.tile(-1, 3));
        keep(map.is_solid(1000, 1000));
    }
}

/// The 3-byte accessibility save form.
pub fn access_pack(data: &[u8]) {
    let mut b = [0u8; 3];
    let n = data.len().min(3);
    b[..n].copy_from_slice(&data[..n]);
    if let Some(s) = trino_core::AccessSettings::unpack(b) {
        assert_eq!(
            trino_core::AccessSettings::unpack(s.pack()),
            Some(s),
            "access repack is stable"
        );
    }
}

/// A console build's asset index (`index.tsv`, issue #121): every line as
/// the N64 and 3DS loaders read it (`IndexLine`, the tier column, a sound's
/// codec and bus), and the same text as a group entry's locator. A parsed
/// line written back as the bake writes it parses to the same line.
pub fn asset_index(data: &[u8]) {
    use trino_core::HwTier;
    use trino_core::asset::{IndexKind, IndexLine, Locator, SoundColumns};
    let Ok(text) = core::str::from_utf8(data) else {
        return;
    };
    for raw in text.lines().take(4096) {
        let loc = Locator::parse(raw);
        keep(loc.file);
        keep(SoundColumns::read(&mut loc.extra()));
        keep(loc.extra().count());
        let Some(line) = IndexLine::parse(raw) else {
            continue;
        };
        keep((line.loads_on(HwTier::Base), line.loads_on(HwTier::Expanded)));
        keep(SoundColumns::read(&mut line.extra()));
        keep(line.extra().count());
        let label = match line.kind {
            IndexKind::Entry(k) => k.label(),
            IndexKind::Group => "group",
            IndexKind::Boot => "boot",
            IndexKind::Compression => "compression",
            IndexKind::Mixer => "mixer",
            IndexKind::Unknown(l) => l,
        };
        // The bake's form (`{id:08x} \t kind \t file`) reads back the same.
        let canon = format!("{:08x}\t{label}\t{}", line.id, line.file);
        let back = IndexLine::parse(&canon).expect("a written index line parses");
        assert_eq!(
            (back.id, back.kind, back.file, back.tier),
            (line.id, line.kind, line.file, None)
        );
    }
}
