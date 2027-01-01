//! Material key `alpha_cutoff` (issue #398, ADR 0085 §6) across every scene
//! layer: RON bare optional, validation (`scene check`), resolve (PC/Web vs
//! consoles, submesh warning, `DrawItem::draw_with`), TSCN v20 bake &
//! validation (and zero-byte change without it), exported Rust code, and
//! `trino_core::scene::draw_nodes_with`.

use std::cell::RefCell;
use std::collections::HashMap;

use trino_core::scene::{
    NODE_SURFACES_BYTES, SceneError, TSCN_BASE_VERSION, TSCN_CUTOFF_VERSION, TSCN_SURFACES_VERSION,
    TscnView, draw_nodes_with,
};
use trino_core::{
    BakedScene, Camera3, Caps, Color, Light, Mat34, Material, ModelId, ModelParams, Renderer,
    SpriteId, Transform3, Vec3,
};
use trino_scene::{
    Entity, Library, LiquidDef, MaterialDef, ModelComponent, Scene, Target, WaterDef, bake,
    codegen, resolve, resolve_for,
};

fn hair_card() -> MaterialDef {
    MaterialDef {
        texture: Some("sprites/hair_atlas".into()),
        double_sided: true,
        alpha_cutoff: Some(0.5),
        ..MaterialDef::default()
    }
}

fn scene_with_card(mat: MaterialDef) -> (Scene, Library) {
    let mut lib = Library::default();
    lib.materials.insert("materials/hair_card".into(), mat);
    lib.materials
        .insert("materials/plain".into(), MaterialDef::default());
    let mut s = Scene::new("hair");
    s.entities
        .push(Entity::new("card").with_model(ModelComponent {
            material: Some("materials/hair_card".into()),
            ..ModelComponent::new("models/card")
        }));
    s.entities
        .push(Entity::new("body").with_model(ModelComponent {
            material: Some("materials/plain".into()),
            ..ModelComponent::new("models/body")
        }));
    (s, lib)
}

#[test]
fn ron_round_trips_bare_and_omits_when_none() {
    let ron = hair_card().to_ron();
    assert!(
        ron.contains("alpha_cutoff: 0.5") && !ron.contains("Some(0.5)"),
        "expected bare optional: {ron}"
    );
    assert_eq!(MaterialDef::from_ron(&ron).unwrap(), hair_card());

    // Bare form is accepted on read (the repo convention for `bare` optional fields).
    let bare = MaterialDef::from_ron("(version: 1, alpha_cutoff: 0.25)").unwrap();
    assert_eq!(bare.alpha_cutoff, Some(0.25));

    // Omitted when None; existing files parse to None.
    let plain = MaterialDef::default().to_ron();
    assert!(!plain.contains("alpha_cutoff"), "{plain}");
    assert_eq!(
        MaterialDef::from_ron("(version: 1)").unwrap().alpha_cutoff,
        None
    );
}

#[test]
fn scene_check_validates_alpha_cutoff_range_and_conflicts() {
    for good in [0.0, 0.25, 0.5, 1.0] {
        let m = MaterialDef {
            alpha_cutoff: Some(good),
            ..MaterialDef::default()
        };
        assert!(m.problems().is_empty(), "{good}: {:?}", m.problems());
    }
    for bad in [-0.01, 1.01, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let m = MaterialDef {
            alpha_cutoff: Some(bad),
            ..MaterialDef::default()
        };
        let p = m.problems();
        assert!(
            p.iter().any(|msg| msg.contains("alpha_cutoff")),
            "{bad}: {p:?}"
        );
    }
    let water = MaterialDef {
        water: Some(WaterDef::default()),
        alpha_cutoff: Some(0.5),
        ..MaterialDef::default()
    };
    assert!(
        water
            .problems()
            .iter()
            .any(|msg| msg.contains("alpha_cutoff") && msg.contains("water")),
        "{:?}",
        water.problems()
    );
    assert_eq!(water.alpha_cutoff_byte(), None);

    let liquid = MaterialDef {
        liquid: Some(Box::new(LiquidDef::default())),
        alpha_cutoff: Some(0.5),
        ..MaterialDef::default()
    };
    assert!(
        liquid
            .problems()
            .iter()
            .any(|msg| msg.contains("alpha_cutoff") && msg.contains("liquid")),
        "{:?}",
        liquid.problems()
    );
    assert_eq!(liquid.alpha_cutoff_byte(), None);
}

#[test]
fn resolve_carries_cutoff_on_pc_and_web_and_warns_on_submesh() {
    let (s, lib) = scene_with_card(hair_card());
    for target in [Target::Pc, Target::Web] {
        let r = resolve_for(&s, &lib, 0.0, target);
        assert!(r.warnings.is_empty(), "{target:?}: {:?}", r.warnings);
        assert_eq!(r.items[0].alpha_cutoff, Some(128));
        assert_eq!(r.items[1].alpha_cutoff, None);
    }
    for target in [Target::N64, Target::N3ds] {
        let r = resolve_for(&s, &lib, 0.0, target);
        assert!(r.warnings.is_empty(), "{target:?}: {:?}", r.warnings);
        assert_eq!(r.items[0].alpha_cutoff, None, "{target:?} ignores cutoff");
    }

    // On a submesh material in `materials: [...]`: emits a warning.
    let mut sub = Scene::new("sub");
    sub.entities
        .push(Entity::new("char").with_model(ModelComponent {
            materials: vec!["materials/plain".into(), "materials/hair_card".into()],
            ..ModelComponent::new("models/char")
        }));
    let r = resolve(&sub, &lib, 0.0);
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("alpha_cutoff") && w.contains("submesh")),
        "{:?}",
        r.warnings
    );
}

#[test]
fn tscn_v20_round_trips_validates_and_leaves_plain_scenes_unchanged() {
    let version = |b: &[u8]| u16::from_le_bytes([b[4], b[5]]);
    let (plain_scene, plain_lib) = scene_with_card(MaterialDef {
        alpha_cutoff: None,
        ..hair_card()
    });
    let (plain_blob, w) = bake::to_tscn(&plain_scene, &plain_lib);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(version(&plain_blob), TSCN_BASE_VERSION);

    // On consoles, a material with alpha_cutoff keeps the exact same blob as without it.
    let (cut_scene, cut_lib) = scene_with_card(hair_card());
    for target in [Target::N64, Target::N3ds] {
        let (b_cut, _) = bake::to_tscn_for(&cut_scene, &cut_lib, target);
        let (b_plain, _) = bake::to_tscn_for(&plain_scene, &plain_lib, target);
        assert_eq!(b_cut, b_plain, "{target:?} must not change bytes");
    }

    // On PC/Web: v20 blob round-trips every boundary value including 0.0 and 1.0.
    for (cutoff, byte) in [(0.0, 0), (0.25, 64), (0.5, 128), (0.75, 192), (1.0, 255)] {
        let (s, lib) = scene_with_card(MaterialDef {
            alpha_cutoff: Some(cutoff),
            ..hair_card()
        });
        let (blob, warnings) = bake::to_tscn(&s, &lib);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(version(&blob), TSCN_CUTOFF_VERSION);
        let view = TscnView::parse(&blob).unwrap();
        view.validate_surfaces().unwrap();
        let baked = BakedScene::parse(Box::leak(blob.clone().into_boxed_slice())).unwrap();
        baked.validate_surfaces().unwrap();
        assert_eq!(baked.node(0).alpha_cutoff_byte(), Some(byte));
        assert!(baked.node(0).submesh_surfaces().is_none());
        assert!(baked.node(0).liquid().is_none());
        assert_eq!(baked.node(1).alpha_cutoff_byte(), None);

        // Corrupt a reserved trailing byte of the CUTOFF_BLOCK -> validator refuses it.
        let mut damaged = blob.clone();
        let last = damaged.len() - 1;
        damaged[last] = 1;
        assert_eq!(
            TscnView::parse(&damaged).unwrap().validate_surfaces(),
            Err(SceneError::BadSurfaces)
        );
    }

    // Multi-submesh node with base material alpha_cutoff carries both surfaces and cutoff.
    let mut multi = Scene::new("multi");
    multi
        .entities
        .push(Entity::new("hero").with_model(ModelComponent {
            material: Some("materials/hair_card".into()),
            materials: vec!["materials/plain".into(), "materials/plain".into()],
            ..ModelComponent::new("models/hero")
        }));
    let (blob, warnings) = bake::to_tscn(&multi, &cut_lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(version(&blob), TSCN_CUTOFF_VERSION);
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    baked.validate_surfaces().unwrap();
    assert_eq!(baked.node(0).alpha_cutoff_byte(), Some(128));
    assert_eq!(
        baked.node(0).submesh_surfaces().unwrap().as_slice().len(),
        2
    );

    // Without alpha_cutoff on the base material, multi-submesh stays v12.
    let (blob_plain, _) = bake::to_tscn(&multi, &plain_lib);
    assert_eq!(version(&blob_plain), TSCN_SURFACES_VERSION);
}

#[test]
fn codegen_emits_cutoff_only_when_used() {
    let (s, lib) = scene_with_card(hair_card());
    let (pc_code, warnings) = codegen::to_rust_for(&s, &lib, Target::Pc);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(
        pc_code.contains("Some(&trino_core::scene::node_cutoff(128))"),
        "{pc_code}"
    );

    let (n64_code, _) = codegen::to_rust_for(&s, &lib, Target::N64);
    assert!(!n64_code.contains("node_cutoff"), "{n64_code}");

    let (plain_s, plain_lib) = scene_with_card(MaterialDef {
        alpha_cutoff: None,
        ..hair_card()
    });
    let (plain_n64, _) = codegen::to_rust_for(&plain_s, &plain_lib, Target::N64);
    assert_eq!(
        n64_code, plain_n64,
        "console strips cutoff -> identical codegen"
    );
    let (plain_pc, _) = codegen::to_rust_for(&plain_s, &plain_lib, Target::Pc);
    assert!(!plain_pc.contains("node_cutoff"), "{plain_pc}");

    // Multi-submesh with base material cutoff uses `node_surfaces_with_cutoff`.
    let mut multi = Scene::new("multi");
    multi
        .entities
        .push(Entity::new("hero").with_model(ModelComponent {
            material: Some("materials/hair_card".into()),
            materials: vec!["materials/plain".into(), "materials/plain".into()],
            ..ModelComponent::new("models/hero")
        }));
    let (m_code, _) = codegen::to_rust_for(&multi, &lib, Target::Pc);
    assert!(
        m_code.contains("trino_core::scene::node_surfaces_with_cutoff(")
            && m_code.contains(", 128)"),
        "{m_code}"
    );
}

/// Recording mock renderer to verify `draw_nodes_with` and `DrawItem::draw_with`
/// bracket only cutoff draws with `set_alpha_cutoff(Some(c))` / `set_alpha_cutoff(None)`.
struct RecordingRenderer {
    events: RefCell<Vec<String>>,
    caps: Caps,
}

impl Default for RecordingRenderer {
    fn default() -> Self {
        Self {
            events: RefCell::new(Vec::new()),
            caps: Caps::PC,
        }
    }
}

impl Renderer for RecordingRenderer {
    fn caps(&self) -> &Caps {
        &self.caps
    }
    fn begin_frame(&mut self, _clear: Color) {}
    fn draw_sprite(&mut self, _: SpriteId, _: trino_core::Vec2, _: &trino_core::SpriteParams) {}
    fn fill_rect(&mut self, _: trino_core::Rect, _: Color) {}
    fn draw_text(
        &mut self,
        _: trino_core::FontId,
        _: trino_core::Vec2,
        _: &str,
        _: &trino_core::TextParams,
    ) {
    }
    fn set_camera(&mut self, _: &Camera3) {}
    fn set_light(&mut self, _: &Light) {}
    fn set_alpha_cutoff(&mut self, cutoff: Option<f32>) {
        let msg = match cutoff {
            Some(c) => format!("cutoff:{:.3}", c),
            None => "cutoff:none".into(),
        };
        self.events.borrow_mut().push(msg);
    }
    fn draw_model(&mut self, m: ModelId, _: &Transform3, _: Material, _: &ModelParams) {
        self.events.borrow_mut().push(format!("draw:{:#x}", m.0));
    }
    fn draw_model_matrix(&mut self, m: ModelId, _: &Mat34, _: Material, _: &ModelParams) {
        self.events.borrow_mut().push(format!("draw:{:#x}", m.0));
    }
    fn draw_billboard(&mut self, _: SpriteId, _: Vec3, _: &trino_core::BillboardParams) {}
    fn end_frame(&mut self) {}
}

#[test]
fn draw_nodes_and_resolve_bracket_only_cutoff_draws() {
    let (s, lib) = scene_with_card(hair_card());
    let card_id = trino_core::asset_id("models/card");
    let body_id = trino_core::asset_id("models/body");
    let want = vec![
        format!("cutoff:{:.3}", 128.0 / 255.0),
        format!("draw:{card_id:#x}"),
        "cutoff:none".to_string(),
        format!("draw:{body_id:#x}"),
    ];

    // 1. Baked TSCN through `draw_nodes_with`.
    let (blob, _) = bake::to_tscn(&s, &lib);
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    let nodes: Vec<_> = baked.nodes().collect();
    let mut rec = RecordingRenderer::default();
    draw_nodes_with(
        &mut rec,
        &nodes,
        &Mat34::IDENTITY,
        0.0,
        Vec3::ZERO,
        u64::MAX,
        &trino_core::scene::NodeAccess::NONE,
    );
    assert_eq!(*rec.events.borrow(), want);

    // 2. Resolved scene through `DrawItem::draw_with`.
    let resolved = resolve(&s, &lib, 0.0);
    let mut rec2 = RecordingRenderer::default();
    for item in &resolved.items {
        if let Some((id, _)) = item.model {
            item.draw_with(
                &mut rec2,
                id,
                &item.matrix,
                &item.params,
                &trino_core::scene::NodeAccess::NONE,
            );
        }
    }
    assert_eq!(*rec2.events.borrow(), want);

    // 3. Verify core struct sizes did not change (ADR 0085 §6).
    let _ = (NODE_SURFACES_BYTES, HashMap::<u8, u8>::new());
    #[cfg(target_pointer_width = "64")]
    {
        assert_eq!(std::mem::size_of::<trino_core::ModelParams>(), 144);
        // (408 and 360 since issue #372: a painted mask id, host and Web only.)
        assert_eq!(std::mem::size_of::<trino_core::SceneNode>(), 408);
        assert_eq!(std::mem::size_of::<trino_core::Entity>(), 360);
    }
}
