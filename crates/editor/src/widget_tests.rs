//! Headless widget tests (egui_kittest without a renderer, so no GPU and no
//! `#[ignore]`): the inspector's material and fake-object editors and the
//! Console panel, driven by accessibility labels like a user would.

use eframe::egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use trino_asset_pipeline::{Pivot, Primitive, Shape};
use trino_scene::{MaterialDef, ShadingDef};

use crate::log::{Level, Log};
use crate::panels::hierarchy::shape_glyph;
use crate::panels::inspector::{
    liquid_editor, material_editor, material_editor_on, primitive_editor, water_editor,
};
use crate::theme::icon;

struct MatState {
    def: MaterialDef,
    changes: usize,
}

/// The material's water section: off by default, on with the engine's
/// defaults and every slider, off again; a nudged slider reports a change
/// and the material file round-trips it.
#[test]
fn water_editor_turns_a_surface_on_and_edits_it() {
    let mut h = Harness::new_ui_state(
        |ui, s: &mut MatState| {
            if water_editor(ui, &mut s.def.water) {
                s.changes += 1;
            }
        },
        MatState {
            def: MaterialDef::default(),
            changes: 0,
        },
    );
    h.run();
    assert!(h.query_by_label("Wave height").is_none(), "off: no sliders");
    h.get_by_label("Water surface").click();
    h.run();
    assert_eq!(h.state().def.water, Some(trino_scene::WaterDef::default()));
    for label in [
        "Flow u",
        "Flow v",
        "Detail flow u",
        "Detail flow v",
        "Wave height",
        "Wave frequency",
        "Ripples",
    ] {
        assert!(h.query_by_label(label).is_some(), "{label}");
    }
    let sliders: Vec<_> = h.get_all_by_role(Role::Slider).collect();
    assert_eq!(sliders.len(), 7);
    // Keyboard on the wave height slider (the fifth): up a step.
    sliders[4].focus();
    h.run();
    h.key_press(eframe::egui::Key::ArrowRight);
    h.run();
    let w = h.state().def.water.unwrap();
    assert!(
        w.wave_amplitude > trino_scene::WaterDef::default().wave_amplitude,
        "{w:?}"
    );
    let def = &h.state().def;
    assert_eq!(&MaterialDef::from_ron(&def.to_ron()).unwrap(), def);
    h.get_by_label("Water surface").click();
    h.run();
    assert_eq!(h.state().def.water, None);
    assert!(h.state().changes >= 3);
}

/// The material's liquid section: off by default, on with the engine's
/// defaults, every number of the file in one of its groups; showing it
/// alters nothing, an untick keeps the tuning.
#[test]
fn liquid_editor_shows_every_number_and_edits_it() {
    use trino_scene::LiquidDef;
    let masks = ["sprites/cells".to_string(), "sprites/drops".to_string()];
    let mut h = Harness::builder()
        .with_size(eframe::egui::vec2(420.0, 4000.0))
        .build_ui_state(
            |ui, s: &mut MatState| {
                if liquid_editor(ui, &mut s.def.liquid, &masks) {
                    s.changes += 1;
                }
            },
            MatState {
                def: MaterialDef::default(),
                changes: 0,
            },
        );
    h.run();
    assert!(h.query_by_label("Mask").is_none(), "off: nothing to set");
    h.get_by_label("Stylized liquid").click();
    h.run();
    assert_eq!(h.state().def.liquid.as_deref(), Some(&LiquidDef::default()));
    for title in [
        "Reads",
        "Tones",
        "Streaks",
        "Foam",
        "Border, shape and glow",
    ] {
        h.get_by_label(title).click();
        // What it opens moves the next titles down.
        for _ in 0..20 {
            h.step();
        }
    }
    let numbers = LiquidDef::default().values().len();
    assert_eq!(h.get_all_by_role(Role::SpinButton).count(), numbers);
    for label in [
        "repeat",
        "reads 0 flow u",
        "light cut at",
        "churn self",
        "waves 1 height",
    ] {
        assert!(h.query_by_label(label).is_some(), "{label}");
    }
    assert_eq!(h.state().changes, 1, "showing it changes nothing");
    // A value out of its range, written by hand, is left alone.
    let hand = LiquidDef {
        veins: 9.0,
        mask: "sprites/drops".into(),
        ..LiquidDef::default()
    };
    h.state_mut().def.liquid = Some(Box::new(hand.clone()));
    h.run();
    assert_eq!(h.state().def.liquid.as_deref(), Some(&hand));
    h.get_by_label("By the vertex colors").click();
    h.run();
    let painted = LiquidDef {
        painted: true,
        ..hand
    };
    assert_eq!(h.state().def.liquid.as_deref(), Some(&painted));
    let def = &h.state().def;
    assert_eq!(&MaterialDef::from_ron(&def.to_ron()).unwrap(), def);
    h.get_by_label("Stylized liquid").click();
    h.run();
    assert_eq!(h.state().def.liquid, None);
    h.get_by_label("Stylized liquid").click();
    h.run();
    assert_eq!(h.state().def.liquid.as_deref(), Some(&painted), "kept");
}

#[test]
fn material_editor_sets_shading_sides_and_texture() {
    let textures = vec!["sprites/brick".to_string(), "sprites/planks".to_string()];
    let mut h = Harness::new_ui_state(
        |ui, s: &mut MatState| {
            if material_editor(ui, &mut s.def, &textures) {
                s.changes += 1;
            }
        },
        MatState {
            def: MaterialDef::default(),
            changes: 0,
        },
    );
    h.run();
    assert_eq!(h.state().changes, 0, "no edit, no change");

    h.get_by_label("Flat").click();
    h.run();
    assert_eq!(h.state().def.shading, ShadingDef::Flat);
    h.get_by_label("Unlit").click();
    h.run();
    assert_eq!(h.state().def.shading, ShadingDef::Unlit);

    h.get_by_label("Double-sided").click();
    h.run();
    assert!(h.state().def.double_sided);
    h.get_by_label("Additive").click();
    h.run();
    assert_eq!(h.state().def.blend, trino_scene::BlendDef::Add);

    // Pick a texture from the combo box, then clear it again.
    h.get_all_by_role(Role::ComboBox).next().unwrap().click();
    h.run();
    h.get_by_label("sprites/planks").click();
    h.run();
    assert_eq!(h.state().def.texture.as_deref(), Some("sprites/planks"));
    h.get_all_by_role(Role::ComboBox).next().unwrap().click();
    h.run();
    h.get_by_label("None (model default / vertex colors)")
        .click();
    h.run();
    assert_eq!(h.state().def.texture, None);
    // Filter, and a detail layer from the second combo box.
    h.get_by_label("Point").click();
    h.run();
    assert_eq!(h.state().def.filter, trino_scene::FilterDef::Point);
    h.get_all_by_role(Role::ComboBox).nth(1).unwrap().click();
    h.run();
    h.get_by_label("sprites/brick").click();
    h.run();
    let d = h.state().def.detail.clone().expect("a detail layer");
    assert_eq!((d.texture.as_str(), d.scale_log2), ("sprites/brick", 2));
    assert!(h.state().changes >= 8, "every edit reports a change");
    // The edited definition still round-trips through its file format.
    let def = &h.state().def;
    assert_eq!(&MaterialDef::from_ron(&def.to_ron()).unwrap(), def);
}

/// A sheet picked as a material's `Texture` takes its maps along, and only
/// `Texture` is held to the layout's sheets (issue #369).
#[test]
fn a_sheet_picked_as_texture_takes_its_maps() {
    let layout = r#"(size: (64, 64), density: 64, maps: [normal, orm],
        strips: [(name: "a", y: 0, h: 32, pad: 4)],
        sheets: [
            (color: "sprites/stone", normal: "sprites/stone_n", orm: "sprites/stone_orm"),
            (color: "sprites/wood", normal: "sprites/wood_n", orm: "sprites/wood_orm"),
        ])"#;
    let layouts = vec![(
        "kit".to_string(),
        trino_scene::trim::TrimLayout::parse(layout).unwrap(),
    )];
    let textures: Vec<String> = ["sprites/grain", "sprites/stone", "sprites/wood"]
        .map(String::from)
        .into();
    let worn = |sheet: &str| MaterialDef {
        texture: Some(format!("sprites/{sheet}")),
        maps: Some(trino_scene::MapsDef {
            normal: format!("sprites/{sheet}_n"),
            orm: format!("sprites/{sheet}_orm"),
            ..Default::default()
        }),
        ..MaterialDef::default()
    };
    let size = eframe::egui::vec2(420.0, 2000.0);
    let mut h = Harness::builder().with_size(size).build_ui_state(
        move |ui, s: &mut MatState| {
            let sheets = crate::trim_swap::Sheets { layouts: &layouts };
            if material_editor_on(ui, &mut s.def, &textures, sheets) {
                s.changes += 1;
            }
        },
        MatState {
            def: worn("stone"),
            changes: 0,
        },
    );
    h.run();
    h.get_all_by_role(Role::ComboBox).next().unwrap().click();
    h.run();
    assert!(h.query_by_label("sprites/grain").is_none(), "not a sheet");
    h.get_by_label("sprites/wood").click();
    h.run();
    assert_eq!(h.state().def, worn("wood"));
    // The detail layer is still any texture.
    h.get_all_by_role(Role::ComboBox).nth(1).unwrap().click();
    h.run();
    h.get_by_label("sprites/grain").click();
    h.run();
    let detail = h.state().def.detail.clone().expect("a detail layer");
    assert_eq!(detail.texture, "sprites/grain");
    assert_eq!(h.state().changes, 2);
}

/// The set of a texture by its siblings' names, each map on its own switch,
/// and the layers (issue #365).
#[test]
fn the_material_editor_takes_a_set_and_switches_each_map() {
    let textures: Vec<String> = ["sprites/brick", "sprites/brick_n", "sprites/brick_orm"]
        .map(String::from)
        .into();
    // (Tall: nothing scrolls here, and a click below the window is lost.)
    let size = eframe::egui::vec2(420.0, 2000.0);
    let mut h = Harness::builder().with_size(size).build_ui_state(
        |ui, s: &mut MatState| {
            if material_editor(ui, &mut s.def, &textures) {
                s.changes += 1;
            }
        },
        MatState {
            def: MaterialDef {
                texture: Some("sprites/brick".into()),
                ..MaterialDef::default()
            },
            changes: 0,
        },
    );
    h.run();
    h.get_by_label("Take the set").click();
    h.run();
    let maps = h.state().def.maps.clone().expect("the set");
    assert_eq!(
        (
            maps.normal.as_str(),
            maps.orm.as_str(),
            maps.height.as_str()
        ),
        ("sprites/brick_n", "sprites/brick_orm", "")
    );
    assert_eq!(h.state().changes, 1);

    // Each map goes off and comes back; the last one takes the block away.
    h.get_by_label("Normal map").click();
    h.run();
    assert_eq!(h.state().def.maps.as_ref().unwrap().normal, "");
    h.get_by_label("Occlusion, roughness, metal").click();
    h.run();
    assert_eq!(h.state().def.maps, None);
    h.get_by_label("Normal map").click();
    h.run();
    h.get_by_label("Occlusion, roughness, metal").click();
    h.run();
    assert_eq!(h.state().def.maps, Some(maps));

    h.get_by_label("Textures over the base").click();
    h.run();
    let layers = h.state().def.layers.clone().expect("layers");
    assert_eq!(layers.slots.len(), 1, "one to fill in");
    h.get_by_label("Layer 1 texture").click();
    h.run();
    h.get_all_by_label("sprites/brick").last().unwrap().click();
    h.run();
    h.get_by_label("Add a layer").click();
    h.run();
    h.get_by_label("Remove layer 2").click();
    h.run();
    let def = &h.state().def;
    let slots = &def.layers.as_ref().unwrap().slots;
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].texture, "sprites/brick");
    assert_eq!(&MaterialDef::from_ron(&def.to_ron()).unwrap(), def);

    // Parallax marches the layers (issue #366): on with the defaults, kept
    // across an untick.
    h.get_by_label("Depth by the height").click();
    h.run();
    let p = h.state().def.parallax.expect("a parallax");
    assert_eq!(p, trino_scene::ParallaxDef::DEFAULT);
    h.get_by_label("Write the depth shown").click();
    h.run();
    h.get_by_label("Depth by the height").click();
    h.run();
    assert_eq!(h.state().def.parallax, None);
    h.get_by_label("Depth by the height").click();
    h.run();
    assert!(h.state().def.parallax.is_some_and(|p| p.write_depth));
    let def = &h.state().def;
    assert_eq!(&MaterialDef::from_ron(&def.to_ron()).unwrap(), def);
}

struct PrimState {
    prim: Primitive,
    changes: usize,
    fonts: bool,
}

#[test]
fn primitive_editor_switches_shape_pivot_and_keeps_sizes_valid() {
    let mut h = Harness::new_ui_state(
        |ui, s: &mut PrimState| {
            // The editor's bold font family must exist before a frame uses it.
            if !s.fonts {
                crate::theme::install(ui.ctx());
                s.fonts = true;
                return;
            }
            if primitive_editor(ui, &mut s.prim) {
                s.changes += 1;
            }
        },
        PrimState {
            prim: Primitive {
                shape: Shape::Box {
                    size: [-3.0, 2.0, 0.0],
                },
                ..Primitive::default()
            },
            changes: 0,
            fonts: false,
        },
    );
    h.run();
    // Degenerate box sizes are clamped to a minimum.
    match h.state().prim.shape {
        Shape::Box { size } => assert_eq!(size, [0.01, 2.0, 0.01]),
        ref other => panic!("{other:?}"),
    }

    h.get_by_label(shape_glyph(&Shape::Sphere { radius: 1.0 }))
        .click();
    h.run();
    assert!(matches!(h.state().prim.shape, Shape::Sphere { .. }));

    h.get_by_label("Bottom").click();
    h.run();
    assert_eq!(h.state().prim.pivot, Pivot::Bottom);

    // A capsule is never shorter than its two caps.
    h.state_mut().prim.shape = Shape::Capsule {
        radius: 2.0,
        height: 1.0,
    };
    h.run();
    match h.state().prim.shape {
        Shape::Capsule { radius, height } => assert_eq!((radius, height), (2.0, 4.0)),
        ref other => panic!("{other:?}"),
    }

    // Every other shape renders its own fields without losing them.
    for shape in Shape::all_defaults() {
        h.state_mut().prim.shape = shape.clone();
        h.run();
        assert_eq!(
            std::mem::discriminant(&h.state().prim.shape),
            std::mem::discriminant(&shape)
        );
    }
    assert!(h.state().changes >= 2);
}

#[test]
fn console_counts_filters_and_clears() {
    let mut log = Log::new();
    log.info("baked 3 assets");
    log.warn("scene has a missing model");
    log.error("cannot parse prefab");
    log.push(Level::Ok, "saved");
    for i in 0..6 {
        log.toast(Level::Info, format!("toast {i}"));
    }
    assert_eq!(log.counts(), (1, 1));
    assert_eq!(log.last().unwrap().text, "toast 5");
    assert_eq!(log.entries.len(), 10, "toasts are logged too");

    // Toasts are drawn on a context (at most four at a time).
    let ctx = eframe::egui::Context::default();
    let mut shown = false;
    let _ = ctx.run_ui(Default::default(), |ui| shown = log.show_toasts(ui.ctx()));
    assert!(shown, "fresh toasts are on screen");

    let mut h = Harness::new_ui_state(|ui, log: &mut Log| log.ui(ui), log);
    h.run();
    assert!(h.query_by_label("cannot parse prefab").is_some());
    // The Error filter hides error lines.
    h.get_by_label(&format!("{} 1", Level::Error.glyph()))
        .click();
    h.run();
    assert!(!h.state().filter[3]);
    assert!(h.query_by_label("cannot parse prefab").is_none());
    assert!(h.query_by_label("baked 3 assets").is_some());
    // Clear empties the console.
    h.get_by_label(icon::BROOM).click();
    h.run();
    assert!(h.state().entries.is_empty());
    assert_eq!(h.state().counts(), (0, 0));
}

struct PlatState {
    e: trino_scene::Entity,
    changes: usize,
    fonts: bool,
}

fn platforms_harness(width: f32) -> Harness<'static, PlatState> {
    platforms_harness_sized(width, 900.0)
}

fn platforms_harness_sized(width: f32, height: f32) -> Harness<'static, PlatState> {
    use crate::panels::platforms::{Choices, ModelInfo};
    let models: &'static [ModelInfo] = Box::leak(Box::new([
        ModelInfo {
            logical: "models/tree".into(),
            verts: 400,
            tris: 600,
        },
        ModelInfo {
            logical: "models/tree-low-poly-for-consoles".into(),
            verts: 40,
            tris: 48,
        },
    ]));
    let materials: &'static [String] = Box::leak(Box::new(["materials/leaf-flat".to_string()]));
    let mut e = trino_scene::Entity::new("tree");
    e.model = Some(trino_scene::ModelComponent::new("models/tree"));
    let mut h = Harness::builder()
        .with_size(eframe::egui::vec2(width, height))
        .build_ui_state(
            move |ui, s: &mut PlatState| {
                if !s.fonts {
                    crate::theme::install(ui.ctx());
                    s.fonts = true;
                    return;
                }
                let choices = Choices { models, materials };
                use crate::panels::platforms;
                let mut gone = Vec::new();
                let mut back = |t| gone.push(t);
                let changed = platforms::ui(ui, &mut s.e, &choices, &mut back);
                gone.iter().for_each(|t| platforms::follow(&mut s.e, *t));
                if changed || !gone.is_empty() {
                    s.changes += 1;
                }
            },
            PlatState {
                e,
                changes: 0,
                fonts: false,
            },
        );
    h.run();
    h
}

#[test]
fn platforms_tab_edits_variants_per_platform() {
    let mut h = platforms_harness(520.0);
    assert_eq!(h.state().changes, 0);
    // The N64 column picks the low model; the 3DS stays "Same as PC".
    h.get_by_label("N64 model").click();
    h.run();
    h.get_by_label("models/tree-low-poly-for-consoles").click();
    h.run();
    let v = h.state().e.platforms.n64.clone().expect("an N64 variant");
    assert_eq!(
        v.model.as_deref(),
        Some("models/tree-low-poly-for-consoles")
    );
    assert!(h.state().e.platforms.n3ds.is_none());
    // The cost line follows the variant's model (48 tris, not 600).
    assert!(h.query_by_label_contains("48 tris").is_some());

    // "Not on 3DS" drops it there; "Hidden on PC" hides it on PC.
    h.get_by_label("Not on 3DS").click();
    h.run();
    assert!(h.state().e.platforms.n3ds.as_ref().unwrap().disabled);
    h.get_by_label("Hidden on PC").click();
    h.run();
    assert_eq!(
        h.state().e.platforms.pc.as_ref().unwrap().visible,
        Some(false)
    );
    // The Web follows the PC (its column shows the PC's hidden flag)
    // until it says otherwise: visible there is a Web variant of its own.
    h.get_by_label("Hidden on Web").click();
    h.run();
    assert_eq!(
        h.state().e.platforms.web,
        Some(trino_scene::Variant::default()),
        "the Web keeps an empty variant: as written, not as on PC"
    );
    // A scale of its own, then back.
    h.get_by_label("Scale on N64").click();
    h.run();
    assert_eq!(
        h.state().e.platforms.n64.as_ref().unwrap().scale,
        Some([1.0; 3])
    );
    h.get_by_label("Scale on N64").click();
    h.run();
    assert_eq!(h.state().e.platforms.n64.as_ref().unwrap().scale, None);

    // Unticking "Hidden on PC" leaves a no-op variant, which is pruned.
    h.get_by_label("Hidden on PC").click();
    h.run();
    assert!(
        h.state().e.platforms.pc.is_none(),
        "same as written: no block"
    );
    assert!(
        h.state().e.platforms.web.is_none(),
        "with nothing on the PC to override, the Web's empty variant goes too"
    );
    // What the inspector edited is what the file stores.
    let text = ron::to_string(&h.state().e).unwrap();
    let back: trino_scene::Entity = ron::from_str(&text).unwrap();
    assert_eq!(back, h.state().e);
    assert!(h.state().changes >= 6);
}

/// The four columns side by side in a wide inspector, stacked in a narrow
/// one — and in both, nothing runs off the panel or overlaps.
#[test]
fn platforms_tab_fits_wide_and_narrow_inspectors() {
    for width in [240.0, 300.0, 520.0, 900.0] {
        let mut h = platforms_harness(width);
        // Fill every column so the longest labels show.
        h.get_by_label("N64 model").click();
        h.run();
        h.get_by_label("models/tree-low-poly-for-consoles").click();
        h.run();
        h.get_by_label("Scale on 3DS").click();
        h.run();
        crate::layout_audit::assert_clean(
            &mut h,
            eframe::egui::vec2(width, 900.0),
            false,
            &format!("Platforms tab at {width} px"),
        );
        let n64 = h.get_by_label("N64 model").rect();
        let n3ds = h.get_by_label("3DS model").rect();
        if width >= crate::panels::platforms::COLUMNS_MIN_WIDTH + 16.0 {
            assert!((n64.top() - n3ds.top()).abs() < 1.0, "columns at {width}");
        } else {
            assert!(n3ds.top() > n64.bottom(), "stacked at {width}");
        }
    }
}

/// The consoles' tiers (issue #54): collapsed under their console until
/// "Tiers" shows one; its column starts from the console's variant, says
/// it follows it, writes a variant of its own, and goes back to following.
#[test]
fn platform_tier_columns_follow_their_console_until_they_have_their_own() {
    use trino_scene::Target;
    let mut h = platforms_harness(520.0);
    assert!(
        h.query_by_label("N64+Pak model").is_none(),
        "collapsed by default"
    );
    // An N64 variant: the low tree.
    h.get_by_label("N64 model").click();
    h.run();
    h.get_by_label("models/tree-low-poly-for-consoles").click();
    h.run();
    h.get_by_label("Show N64 + Expansion Pak").click();
    h.run();
    assert!(h.query_by_label("N64+Pak model").is_some());
    assert!(
        h.query_by_label("New 3DS model").is_none(),
        "one switch per tier"
    );
    assert!(h.query_by_label("as on N64").is_some(), "follows the N64");
    assert_eq!(
        h.state().e.platforms.get(Target::N64Expanded),
        h.state().e.platforms.n64.as_ref()
    );
    // The Pak's RAM affords the full tree: a variant of its own, the
    // N64's kept.
    h.get_by_label("N64+Pak model").click();
    h.run();
    h.get_by_label("models/tree").click();
    h.run();
    let p = &h.state().e.platforms;
    assert_eq!(
        p.n64_expanded.as_ref().unwrap().model.as_deref(),
        Some("models/tree")
    );
    assert_eq!(
        p.n64.as_ref().unwrap().model.as_deref(),
        Some("models/tree-low-poly-for-consoles")
    );
    assert!(h.query_by_label("as on N64").is_none());
    assert!(h.query_by_label("own").is_some());
    // Hidden on the N64 only: the Pak keeps its own look.
    h.get_by_label("Hidden on N64").click();
    h.run();
    assert_eq!(
        h.state().e.platforms.n64.as_ref().unwrap().visible,
        Some(false)
    );
    assert_eq!(
        h.state().e.platforms.n64_expanded.as_ref().unwrap().visible,
        None
    );
    // What the inspector edited is what the file stores.
    let text = ron::to_string(&h.state().e).unwrap();
    assert!(text.contains("n64_expanded"));
    let back: trino_scene::Entity = ron::from_str(&text).unwrap();
    assert_eq!(back, h.state().e);
    // Back to the N64 look (the N64's reset, then the tier's): the tier
    // follows again and its column stays shown.
    h.get_by_label("N64+Pak: back to the N64 look").click();
    h.run();
    assert!(h.state().e.platforms.n64_expanded.is_none());
    assert!(h.query_by_label("as on N64").is_some());
    assert!(h.query_by_label("N64+Pak model").is_some());
}

/// With both tiers shown, the Platforms tab still fits: six columns in a
/// wide inspector, stacked blocks in a narrow one, the tier right after its
/// console either way.
#[test]
fn platform_tier_columns_fit_wide_and_narrow_inspectors() {
    use crate::panels::platforms::{COLUMNS_MIN_WIDTH, TIER_COLUMN_WIDTH};
    for width in [260.0, 340.0, 420.0, 520.0, 640.0] {
        let mut h = platforms_harness_sized(width, 1500.0);
        h.get_by_label("Show N64 + Expansion Pak").click();
        h.run();
        h.get_by_label("Show New 3DS").click();
        h.run();
        h.get_by_label("Scale on New 3DS").click();
        h.run();
        assert_eq!(
            h.state().e.platforms.n3ds_new.as_ref().unwrap().scale,
            Some([1.0; 3])
        );
        crate::layout_audit::assert_clean(
            &mut h,
            eframe::egui::vec2(width, 1500.0),
            false,
            &format!("Platforms tab with tiers at {width} px"),
        );
        let n64 = h.get_by_label("N64 model").rect();
        let pak = h.get_by_label("N64+Pak model").rect();
        let n3ds = h.get_by_label("3DS model").rect();
        if width >= COLUMNS_MIN_WIDTH + 2.0 * TIER_COLUMN_WIDTH + 16.0 {
            assert!((n64.top() - pak.top()).abs() < 1.0, "columns at {width}");
            assert!(n64.left() < pak.left() && pak.left() < n3ds.left());
        } else {
            assert!(pak.top() > n64.bottom(), "stacked at {width}");
            assert!(n3ds.top() > pak.bottom(), "the Pak before the 3DS");
        }
    }
}

struct LodState {
    lod: trino_scene::art::LodChain,
    preview: Option<f32>,
    changes: usize,
    fonts: bool,
    /// What the bake made of the tree.
    made: Vec<trino_asset_pipeline::lods::LevelReport>,
    /// The chain as the view draws it.
    drawn: Vec<trino_scene::LodItem>,
}

fn lod_harness(width: f32, lod: Vec<trino_scene::LodDef>) -> Harness<'static, LodState> {
    use crate::panels::platforms::ModelInfo;
    let models: &'static [ModelInfo] = Box::leak(Box::new([
        ModelInfo {
            logical: "models/tree".into(),
            verts: 400,
            tris: 600,
        },
        ModelInfo {
            logical: "models/tree-light".into(),
            verts: 60,
            tris: 80,
        },
    ]));
    let impostors: &'static [String] = Box::leak(Box::new(["impostors/tree".to_string()]));
    let mut h = Harness::builder()
        .with_size(eframe::egui::vec2(width, 700.0))
        .build_ui_state(
            move |ui, s: &mut LodState| {
                if !s.fonts {
                    crate::theme::install(ui.ctx());
                    s.fonts = true;
                    return;
                }
                let choices = crate::panels::lod::Choices {
                    models,
                    impostors,
                    base: models.first(),
                    made: &s.made,
                    scale: 2.0,
                    drawn: &s.drawn,
                };
                if crate::panels::lod::chain(ui, &mut s.lod, &choices, &mut s.preview) {
                    s.changes += 1;
                }
            },
            LodState {
                lod: lod.into(),
                preview: None,
                changes: 0,
                fonts: false,
                made: Vec::new(),
                drawn: Vec::new(),
            },
        );
    h.run();
    h
}

/// The levels the bake made stand beside the ones written by hand; an empty
/// chain becomes `Auto`, and `Auto` a list of them (issue #376).
#[test]
fn the_levels_the_bake_made_are_shown_and_become_a_chain() {
    use trino_asset_pipeline::lods::{LevelReport, starts};
    use trino_scene::art::LodChain;
    use trino_scene::{LodDraw, LodItem};
    let made = |k: usize, error: f32, tris: usize| LevelReport {
        path: format!("models/tree.lod{k}"),
        allowed: error,
        error,
        tris,
        verts: tris,
        bytes: tris * 20,
        drawn: true,
        errors: [error; 4],
        starts: starts(error, &([-1.0, 0.0, 0.0], [0.0; 3])),
    };
    for width in [260.0, 480.0] {
        let mut h = lod_harness(width, Vec::new());
        assert!(h.query_by_label_contains("Use the made levels").is_none());
        h.state_mut().made = vec![made(1, 0.01, 300), made(2, 0.04, 90)];
        h.run();
        assert!(h.query_by_label_contains("lod1: 300 tris (50 %)").is_some());
        assert!(h.query_by_label_contains("lod2: 90 tris (15 %)").is_some());
        let size = eframe::egui::vec2(width, 700.0);
        crate::layout_audit::assert_clean(&mut h, size, false, "the made levels");
        h.get_by_label_contains("Use the made levels").click();
        h.run();
        let plain = trino_scene::art::AutoLod::default();
        assert_eq!(h.state().lod, LodChain::Auto(plain));
        assert_eq!(h.state().changes, 1);
        // What it draws at a distance is what the view was given.
        let level = |at: f32, k: usize| LodItem {
            distance: at,
            reach: 2.0,
            draw: LodDraw::Model(trino_core::ModelId(k as u32), format!("models/tree.lod{k}")),
        };
        let cull = LodItem::at(300.0, LodDraw::Cull);
        h.state_mut().drawn = vec![level(18.7, 1), level(74.8, 2), cull];
        for (at, says) in [(20.0, "the full mesh"), (21.0, "LOD 1"), (301.0, "LOD 3")] {
            h.state_mut().preview = Some(at);
            h.run();
            let says = format!("at {at:.1} m: {says}");
            assert!(h.query_by_label_contains(&says).is_some(), "{says}");
        }
        crate::layout_audit::assert_clean(&mut h, size, false, "`lod: Auto`");
        assert_eq!(h.state().changes, 1, "looking at it changes nothing");
        // Two pixels allowed: the list starts where `Auto` does.
        let LodChain::Auto(a) = &mut h.state_mut().lod else {
            panic!("still `Auto`");
        };
        a.pixels = 2.0;
        h.state_mut().preview = None;
        h.run();
        h.get_by_label_contains("Levels by hand").click();
        h.run();
        let s = h.state();
        assert_eq!((s.lod.len(), s.changes), (2, 2));
        assert_eq!(s.lod[1].path.as_deref(), Some("models/tree.lod2"));
        // Twice the size, twice as far (`beside` says the same).
        assert!((s.lod[0].distance - 2.0 * (9.353 / 2.0 + 1.0)).abs() < 0.11);
        // A chain of its own stays as it is: they are only shown.
        assert!(h.query_by_label_contains("Use the made levels").is_none());
        assert!(h.query_by_label_contains("lod1: 300 tris").is_some());
    }
}

/// The LOD chain editor: add levels, make one an impostor, skip it on the
/// N64, give the N64 its own cull distance, and preview a distance.
#[test]
fn lod_panel_builds_a_chain_with_per_platform_distances() {
    let mut h = lod_harness(320.0, Vec::new());
    h.get_by_label_contains("Add level").click();
    h.run();
    h.get_by_label_contains("Add level").click();
    h.run();
    assert_eq!(h.state().lod.len(), 2);
    assert_eq!(
        (h.state().lod[0].distance, h.state().lod[1].distance),
        (15.0, 30.0)
    );
    // Level 1: the light mesh; level 2: the impostor.
    h.get_by_label("LOD 1 draws").click();
    h.run();
    h.get_by_label_contains("models/tree-light").click();
    h.run();
    h.get_by_label("LOD 2 draws").click();
    h.run();
    h.get_by_label_contains(" impostors/tree").click();
    h.run();
    let s = h.state();
    assert_eq!(s.lod[0].path.as_deref(), Some("models/tree-light"));
    assert_eq!(s.lod[1].impostor.as_deref(), Some("impostors/tree"));
    assert!(s.lod[1].path.is_none());
    // The impostor never on the N64.
    h.get_by_label("LOD 2 on N64").click();
    h.run();
    h.get_by_label("never").click();
    h.run();
    assert_eq!(
        h.state().lod[1].platforms.n64,
        Some(trino_scene::LodAt::Never)
    );
    assert_eq!(h.state().lod[1].distance_on(trino_scene::Target::N64), None);
    assert_eq!(
        h.state().lod[1].distance_on(trino_scene::Target::N3ds),
        Some(30.0)
    );
    // Costs per level.
    assert!(h.query_by_label_contains("80 tris").is_some());
    assert!(h.query_by_label_contains("impostor · 2 tris").is_some());

    // Preview: on, then the label says which level draws there.
    h.get_by_label("Preview LOD").click();
    h.run();
    assert_eq!(h.state().preview, Some(0.0));
    h.state_mut().preview = Some(31.0);
    h.run();
    assert!(
        h.query_by_label_contains("at 31.0 m: LOD 2 — impostor")
            .is_some(),
        "the preview names the impostor level"
    );
    h.state_mut().preview = Some(20.0);
    h.run();
    assert!(h.query_by_label_contains("at 20.0 m: LOD 1").is_some());
    h.state_mut().preview = Some(5.0);
    h.run();
    assert!(
        h.query_by_label_contains("the full mesh (600 tris)")
            .is_some()
    );
    // The edited chain is what the scene file stores.
    let text = ron::to_string(&h.state().lod).unwrap();
    let back: trino_scene::art::LodChain = ron::from_str(&text).unwrap();
    assert_eq!(back, h.state().lod);
    assert!(h.state().changes >= 5);
}

#[test]
fn lod_and_impostor_panels_fit_narrow_inspectors() {
    let chain = vec![
        trino_scene::LodDef {
            distance: 12.0,
            path: Some("models/tree-light".into()),
            ..Default::default()
        },
        trino_scene::LodDef {
            distance: 30.0,
            impostor: Some("impostors/tree".into()),
            platforms: trino_scene::LodPlatforms {
                n64: Some(trino_scene::LodAt::At(45.0)),
                ..Default::default()
            },
            ..Default::default()
        },
    ];
    for width in [260.0, 320.0, 480.0] {
        let mut h = lod_harness(width, chain.clone());
        h.state_mut().preview = Some(25.0);
        h.run();
        crate::layout_audit::assert_clean(
            &mut h,
            eframe::egui::vec2(width, 700.0),
            false,
            &format!("LOD panel at {width} px"),
        );
    }
    struct ImpState {
        def: trino_asset_pipeline::impostor::ImpostorDef,
        fonts: bool,
    }
    for width in [260.0, 320.0] {
        let mut h = Harness::builder()
            .with_size(eframe::egui::vec2(width, 400.0))
            .build_ui_state(
                |ui, s: &mut ImpState| {
                    if !s.fonts {
                        crate::theme::install(ui.ctx());
                        s.fonts = true;
                        return;
                    }
                    crate::panels::impostor::settings_editor(ui, &mut s.def);
                },
                ImpState {
                    def: trino_asset_pipeline::impostor::ImpostorDef::new("models/tree"),
                    fonts: false,
                },
            );
        h.run();
        crate::layout_audit::assert_clean(
            &mut h,
            eframe::egui::vec2(width, 400.0),
            false,
            &format!("impostor settings at {width} px"),
        );
        // The N64 tile follows the PC tile until it is set.
        assert!(
            h.query_by_label_contains("N64 64x32 CI4 fits TMEM")
                .is_some()
        );
        h.state_mut().def.views = 4;
        h.run();
        assert!(
            h.query_by_label_contains("N64 64x64 CI4 fits TMEM")
                .is_some()
        );
        h.state_mut().def.n64_tile = Some(64);
        h.run();
        assert!(h.query_by_label_contains("past TMEM!").is_some());
    }
}

/// A LOD level's start on a tier (issue #54): hidden until "Tiers" shows
/// it, then "=N64" (the console's start) until it has its own.
#[test]
fn lod_tier_rows_follow_their_console_until_they_have_their_own() {
    use trino_scene::{LodAt, Target};
    let chain = vec![trino_scene::LodDef {
        distance: 30.0,
        impostor: Some("impostors/tree".into()),
        platforms: trino_scene::LodPlatforms {
            n64: Some(LodAt::At(45.0)),
            ..Default::default()
        },
        ..Default::default()
    }];
    let mut h = lod_harness(320.0, chain.clone());
    assert!(h.query_by_label("LOD 1 on N64+Pak").is_none());
    h.get_by_label("Show N64 + Expansion Pak").click();
    h.run();
    assert!(h.query_by_label("LOD 1 on New 3DS").is_none());
    assert_eq!(
        h.state().lod[0].distance_on(Target::N64Expanded),
        Some(45.0),
        "as on the N64"
    );
    // The Pak skips the impostor: never there, the N64 keeps its 45 m.
    h.get_by_label("LOD 1 on N64+Pak").click();
    h.run();
    h.get_by_label("never").click();
    h.run();
    let level = &h.state().lod[0];
    assert_eq!(level.platforms.n64_expanded, Some(LodAt::Never));
    assert_eq!(level.platforms.n64, Some(LodAt::At(45.0)));
    assert_eq!(level.distance_on(Target::N64Expanded), None);
    let text = ron::to_string(&h.state().lod).unwrap();
    assert!(text.contains("n64_expanded"));
    assert!(h.state().changes >= 1);
    // Both tiers shown, in narrow and wide inspectors.
    for width in [260.0, 320.0, 480.0, 720.0] {
        let mut h = lod_harness(width, chain.clone());
        h.get_by_label("Show N64 + Expansion Pak").click();
        h.run();
        h.get_by_label("Show New 3DS").click();
        h.run();
        crate::layout_audit::assert_clean(
            &mut h,
            eframe::egui::vec2(width, 700.0),
            false,
            &format!("LOD panel with tiers at {width} px"),
        );
    }
}

struct PfxState {
    def: trino_asset_pipeline::particles::ParticlesDef,
    changes: usize,
    fonts: bool,
}

fn pfx_harness(width: f32) -> Harness<'static, PfxState> {
    let sprites: &'static [String] = Box::leak(Box::new([
        "sprites/spark".to_string(),
        "sprites/smoke-puff-with-a-long-name".to_string(),
    ]));
    let mut h = Harness::builder()
        .with_size(eframe::egui::vec2(width, 900.0))
        .build_ui_state(
            move |ui, s: &mut PfxState| {
                if !s.fonts {
                    crate::theme::install(ui.ctx());
                    s.fonts = true;
                    return;
                }
                if crate::panels::particles::editor(ui, &mut s.def, sprites) {
                    s.changes += 1;
                }
            },
            PfxState {
                def: trino_asset_pipeline::particles::ParticlesDef::new("sprites/spark"),
                changes: 0,
                fonts: false,
            },
        );
    h.run();
    h
}

/// The particle editor: a sprite, the caps per platform (own cap, off), and
/// what the file stores; it fits narrow inspectors.
#[test]
fn particle_editor_sets_fields_and_per_platform_caps() {
    use trino_asset_pipeline::Platform;
    let mut h = pfx_harness(340.0);
    h.get_all_by_role(Role::ComboBox).next().unwrap().click();
    h.run();
    h.get_by_label("sprites/smoke-puff-with-a-long-name")
        .click();
    h.run();
    assert_eq!(h.state().def.sprite, "sprites/smoke-puff-with-a-long-name");
    h.get_by_label("Own cap on N64").click();
    h.run();
    assert_eq!(h.state().def.cap(Platform::N64), 32, "starts at the max");
    h.state_mut().def.platforms.n64.as_mut().unwrap().max = Some(6);
    h.run();
    assert!(
        h.query_by_label_contains("N64: up to 6 · 12 tris")
            .is_some()
    );
    h.get_by_label("Off on 3DS").click();
    h.run();
    assert_eq!(h.state().def.cap(Platform::N3ds), 0);
    assert!(h.query_by_label_contains("3DS: off").is_some());
    // Unticking leaves no platform block.
    h.get_by_label("Off on 3DS").click();
    h.run();
    assert!(h.state().def.platforms.n3ds.is_none());
    let text = h.state().def.to_ron();
    assert_eq!(
        trino_asset_pipeline::particles::ParticlesDef::from_ron(&text).unwrap(),
        h.state().def
    );
    assert!(h.state().changes >= 3);
    for width in [260.0, 340.0, 480.0] {
        let mut h = pfx_harness(width);
        crate::layout_audit::assert_clean(
            &mut h,
            eframe::egui::vec2(width, 900.0),
            false,
            &format!("particle editor at {width} px"),
        );
    }
}

/// A particle cap per tier (issue #54): the New 3DS row shows under
/// "Tiers", takes the 3DS's cap until it has its own, and writes its own.
#[test]
fn particle_tier_caps_follow_their_console_until_they_have_their_own() {
    use trino_asset_pipeline::particles::PlatformCap;
    use trino_scene::Target;
    let mut h = pfx_harness(340.0);
    h.state_mut().def.platforms.n3ds = Some(PlatformCap {
        max: Some(10),
        disabled: false,
    });
    h.run();
    assert!(h.query_by_label("Off on New 3DS").is_none());
    h.get_by_label("Show New 3DS").click();
    h.run();
    assert!(
        h.query_by_label_contains("New 3DS (as on 3DS): up to 10")
            .is_some()
    );
    assert_eq!(h.state().def.cap(Target::N3dsNew), 10);
    // Off on the New 3DS only.
    h.get_by_label("Off on New 3DS").click();
    h.run();
    let def = &h.state().def;
    assert_eq!(def.cap(Target::N3dsNew), 0);
    assert_eq!(def.cap(Target::N3ds), 10);
    assert!(def.platforms.n3ds_new.unwrap().disabled);
    assert!(h.query_by_label_contains("New 3DS: off").is_some());
    let text = h.state().def.to_ron();
    assert!(text.contains("n3ds_new"));
    assert_eq!(
        trino_asset_pipeline::particles::ParticlesDef::from_ron(&text).unwrap(),
        h.state().def
    );
    for width in [260.0, 340.0, 480.0] {
        let mut h = pfx_harness(width);
        h.get_by_label("Show N64 + Expansion Pak").click();
        h.run();
        h.get_by_label("Show New 3DS").click();
        h.run();
        crate::layout_audit::assert_clean(
            &mut h,
            eframe::egui::vec2(width, 900.0),
            false,
            &format!("particle editor with tiers at {width} px"),
        );
    }
}

struct AxisState {
    cam: crate::gizmo::OrbitCam,
    events: Vec<crate::gizmo::AxisEvent>,
    fonts: bool,
}

const AXIS_CENTER: eframe::egui::Pos2 = eframe::egui::pos2(120.0, 120.0);

fn axis_proj(cam: &crate::gizmo::OrbitCam) -> crate::gizmo::Proj {
    let rect = eframe::egui::Rect::from_min_size(
        eframe::egui::Pos2::ZERO,
        eframe::egui::vec2(240.0, 240.0),
    );
    crate::gizmo::Proj::new(&cam.camera(), (240, 240), rect)
}

/// The orientation widget, driven with the pointer: a tip click snaps (and
/// the app's camera flips on a second one), a drag orbits, the centre and
/// the label switch the projection.
#[test]
fn axis_widget_snaps_orbits_and_toggles_the_projection() {
    use crate::gizmo::{AxisEvent, OrbitCam, axis_tips};
    let mut h = Harness::builder()
        .with_size(eframe::egui::vec2(240.0, 240.0))
        .build_ui_state(
            |ui, s: &mut AxisState| {
                if !s.fonts {
                    crate::theme::install(ui.ctx());
                    s.fonts = true;
                    return;
                }
                let proj = axis_proj(&s.cam);
                if let Some(e) = crate::gizmo::axis_widget(ui, &proj, AXIS_CENTER, s.cam.ortho) {
                    s.events.push(e);
                }
            },
            AxisState {
                cam: OrbitCam::default(),
                events: Vec::new(),
                fonts: false,
            },
        );
    h.run();
    assert!(h.query_by_label("View orientation").is_some());
    let tip = |h: &Harness<'_, AxisState>, idx: usize| {
        axis_tips(&axis_proj(&h.state().cam).view, AXIS_CENTER)
            .into_iter()
            .find(|t| t.0 == idx)
            .unwrap()
            .1
    };
    let click = |h: &mut Harness<'_, AxisState>, p: eframe::egui::Pos2| {
        h.hover_at(p);
        h.run();
        h.drag_at(p);
        h.run();
        h.drop_at(p);
        h.run();
    };

    // Click +X: snap to it.
    let p = tip(&h, 0);
    click(&mut h, p);
    assert_eq!(h.state().events, vec![AxisEvent::Snap(0)]);

    // Drag across the disc: orbit events adding up to the pointer's travel.
    h.state_mut().events.clear();
    let start = AXIS_CENTER + eframe::egui::vec2(-20.0, 22.0);
    h.hover_at(start);
    h.run();
    h.drag_at(start);
    h.run();
    for k in 1..=6 {
        h.hover_at(start + eframe::egui::vec2(5.0 * k as f32, 0.0));
        h.run();
    }
    h.drop_at(start + eframe::egui::vec2(30.0, 0.0));
    h.run();
    let orbit: eframe::egui::Vec2 = h
        .state()
        .events
        .iter()
        .map(|e| match e {
            AxisEvent::Orbit(d) => *d,
            other => panic!("a drag only orbits: {other:?}"),
        })
        .fold(eframe::egui::Vec2::ZERO, |a, b| a + b);
    assert!(orbit.x > 20.0 && orbit.y.abs() < 1e-3, "{orbit:?}");

    // The centre and the label both switch the projection.
    h.state_mut().events.clear();
    click(&mut h, AXIS_CENTER);
    assert_eq!(h.state().events, vec![AxisEvent::ToggleOrtho]);
    h.state_mut().cam.ortho = true;
    h.run();
    h.get_by_label("Projection: Ortho (5)").click();
    h.run();
    assert_eq!(
        h.state().events,
        vec![AxisEvent::ToggleOrtho, AxisEvent::ToggleOrtho]
    );
}

/// Framing a big object backs the Scene view's eye off; its fog follows,
/// so the framed object isn't painted the fog's color. Near, the scene's
/// fog is unchanged, and no fog stays no fog.
#[test]
fn scene_view_fog_follows_a_far_orbit() {
    use crate::viewport::scene_view_fog;
    use trino_core::{Color, Fog};
    let fog = Fog {
        color: Color::rgb(130, 180, 230),
        near: 16.0,
        far: 42.0,
    };
    let near = scene_view_fog(fog, 8.0);
    assert_eq!((near.near, near.far), (16.0, 42.0));
    let far = scene_view_fog(fog, 45.0);
    assert_eq!((far.near, far.far), (49.0, 75.0));
    assert!(far.far > 45.0, "the target stays clear of full fog");
    let none = Fog { far: 0.0, ..fog };
    assert_eq!(scene_view_fog(none, 45.0).far, 0.0);
}

// ------------------------------------------------ the Inspector's settings --
//
// Showing is not editing: egui's sliders and drag values rewrite a value
// outside their range (and one with more decimals than `max_decimals`) every
// frame they are shown, with `changed()` false. A scene or material an agent
// wrote by hand holds values the engine accepts and the widgets' ranges do
// not (a 15 degree FOV, an AO radius of 0.02 at Solid Eleven's 1/64 scale):
// these tests draw each such section for a few frames and compare.

use crate::panels::inspector::{
    ambient_occlusion, clamp_fog_far, clamp_fog_near, light_card, scene_post, scene_shadows,
    scene_stereo, slot_colors,
};

/// Run `n` frames (a `Harness::run` stops at the first settled one).
fn frames<S>(h: &mut Harness<'_, S>, n: usize) {
    for _ in 0..n {
        h.run_steps(1);
    }
}

#[test]
fn a_hand_written_water_material_is_not_altered_by_being_shown() {
    let hand = trino_scene::WaterDef {
        flow_speed: (3.5, -0.123456),
        detail_flow: (-9.0, 0.25),
        wave_amplitude: 0.03517,
        wave_frequency: 0.01,
        ripple_responsiveness: 3.7,
    };
    let mut h = Harness::new_ui_state(
        |ui, s: &mut MatState| {
            if water_editor(ui, &mut s.def.water) {
                s.changes += 1;
            }
        },
        MatState {
            def: MaterialDef {
                water: Some(hand),
                ..MaterialDef::default()
            },
            changes: 0,
        },
    );
    frames(&mut h, 4);
    assert_eq!(h.state().def.water, Some(hand));
    assert_eq!(h.state().changes, 0);
}

#[test]
fn a_hand_written_material_keeps_its_detail_scale_and_gloss() {
    let textures = vec!["sprites/brick".to_string()];
    let def = MaterialDef {
        detail: Some(trino_scene::DetailDef {
            texture: "sprites/brick".into(),
            scale_log2: 200,
        }),
        emissive_strength: 2.3,
        metal: 99,
        uv_scroll: (0.1, -7.77),
        alpha_cutoff: Some(0.37),
        ..MaterialDef::default()
    };
    let mut h = Harness::new_ui_state(
        |ui, s: &mut MatState| {
            if material_editor(ui, &mut s.def, &textures) {
                s.changes += 1;
            }
        },
        MatState {
            def: def.clone(),
            changes: 0,
        },
    );
    // (The scale's label shifts 1 << 200 if it trusted the value: no panic.)
    frames(&mut h, 3);
    assert_eq!(h.state().def, def);
    assert_eq!(h.state().changes, 0);
}

#[test]
fn the_material_editor_sets_a_decal_and_a_clamped_texture() {
    let mut h = Harness::new_ui_state(
        |ui, s: &mut MatState| {
            if material_editor(ui, &mut s.def, &[]) {
                s.changes += 1;
            }
        },
        MatState {
            def: MaterialDef::default(),
            changes: 0,
        },
    );
    h.run();
    h.get_by_label("Lies on a surface").click();
    h.run();
    h.get_by_label("Clamp").click();
    h.run();
    let want = MaterialDef {
        decal: true,
        wrap: trino_scene::WrapDef::Clamp,
        ..MaterialDef::default()
    };
    assert_eq!((&h.state().def, h.state().changes), (&want, 2));
    // What the Inspector writes is what the file reads back.
    assert_eq!(MaterialDef::from_ron(&want.to_ron()).unwrap(), want);
}

#[test]
fn the_material_editor_sets_and_clears_alpha_cutoff() {
    let mut h = Harness::new_ui_state(
        |ui, s: &mut MatState| {
            if material_editor(ui, &mut s.def, &[]) {
                s.changes += 1;
            }
        },
        MatState {
            def: MaterialDef::default(),
            changes: 0,
        },
    );
    h.run();
    h.get_by_label("Alpha cutoff").click();
    h.run();
    assert_eq!(h.state().def.alpha_cutoff, Some(0.5));
    assert_eq!(h.state().changes, 1);
    let ron = h.state().def.to_ron();
    assert!(ron.contains("alpha_cutoff: 0.5"), "{ron}");
    assert_eq!(MaterialDef::from_ron(&ron).unwrap(), h.state().def);

    h.get_by_label("Alpha cutoff").click();
    h.run();
    assert_eq!(h.state().def.alpha_cutoff, None);
    assert_eq!(h.state().changes, 2);
}

#[test]
fn unticking_water_remembers_its_tuning_for_the_session() {
    let mut h = Harness::new_ui_state(
        |ui, s: &mut MatState| {
            if water_editor(ui, &mut s.def.water) {
                s.changes += 1;
            }
        },
        MatState {
            def: MaterialDef::default(),
            changes: 0,
        },
    );
    h.run();
    h.get_by_label("Water surface").click();
    h.run();
    let tuned = trino_scene::WaterDef {
        wave_amplitude: 0.2,
        flow_speed: (1.5, -0.5),
        ..trino_scene::WaterDef::default()
    };
    h.state_mut().def.water = Some(tuned);
    h.run();
    h.get_by_label("Water surface").click();
    h.run();
    assert_eq!(h.state().def.water, None);
    h.get_by_label("Water surface").click();
    h.run();
    assert_eq!(h.state().def.water, Some(tuned), "the tuning came back");
}

#[test]
fn a_hand_written_scene_light_is_not_altered_by_being_shown() {
    let hand = trino_scene::LightDef {
        // Pointing up (a fill from below) and not a unit vector.
        dir: [0.3, 0.9, 0.2],
        ambient: 1.4,
        rim: 3.0,
        ..trino_scene::LightDef::default()
    };
    let mut h = Harness::new_ui_state(|ui, l: &mut trino_scene::LightDef| light_card(ui, l), hand);
    frames(&mut h, 4);
    assert_eq!(*h.state(), hand);
}

#[test]
fn the_azimuth_slider_leaves_an_upward_lights_elevation_alone() {
    let hand = trino_scene::LightDef {
        dir: [0.3, 0.9, 0.2],
        ..trino_scene::LightDef::default()
    };
    let elevation = |d: [f32; 3]| {
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        (-d[1] / len).asin().to_degrees()
    };
    let before = elevation(hand.dir);
    assert!(before < -60.0, "{before}: an upward light");
    let mut h = Harness::new_ui_state(|ui, l: &mut trino_scene::LightDef| light_card(ui, l), hand);
    h.run();
    h.get_by_label("Light azimuth").focus();
    h.run();
    h.key_press(eframe::egui::Key::ArrowRight);
    h.run();
    let after = h.state().dir;
    assert_ne!(after, hand.dir, "the azimuth moved");
    assert!(
        (elevation(after) - before).abs() < 0.01,
        "elevation {before} became {}",
        elevation(after)
    );
}

#[test]
fn hand_written_ao_shadows_stereo_and_post_settings_are_not_altered_by_being_shown() {
    use trino_scene::{AmbientOcclusionDef, BloomDef, PostDef, ShadowsDef, StereoDef};
    let ao = AmbientOcclusionDef {
        radius: 0.02,
        intensity: 3.0,
        bias: 0.00042,
        ..AmbientOcclusionDef::default()
    };
    let mut h = Harness::new_ui_state(
        |ui, s: &mut Option<AmbientOcclusionDef>| ambient_occlusion(ui, s),
        Some(ao),
    );
    frames(&mut h, 4);
    assert_eq!(*h.state(), Some(ao));

    let shadows = ShadowsDef {
        distance: 0.5,
        soft_growth: 9.0,
        fade_distance: 2000.0,
        normal_bias: 99.0,
        ..ShadowsDef::default()
    };
    let mut h = Harness::new_ui_state(
        |ui, s: &mut Option<ShadowsDef>| scene_shadows(ui, s, 60.0, None),
        Some(shadows),
    );
    frames(&mut h, 4);
    assert_eq!(*h.state(), Some(shadows));

    let stereo = StereoDef {
        max_separation: 20.0,
        convergence: 0.01,
        budget_us: 500,
        ..StereoDef::default()
    };
    let mut h = Harness::new_ui_state(
        |ui, s: &mut Option<StereoDef>| scene_stereo(ui, s, None),
        Some(stereo),
    );
    frames(&mut h, 4);
    assert_eq!(*h.state(), Some(stereo));

    let post = PostDef {
        exposure: 0.0,
        bloom: Some(BloomDef {
            threshold: 9.0,
            intensity: 7.0,
            radius: 2.0,
        }),
        grading_to: Some("luts/x".into()),
        grading_mix: 4.0,
        vignette: 2.0,
        grain: -1.0,
        ..PostDef::default()
    };
    let mut h = Harness::new_ui_state(
        |ui, s: &mut Option<PostDef>| scene_post(ui, s, &[]),
        Some(post.clone()),
    );
    frames(&mut h, 4);
    assert_eq!(*h.state(), Some(post));
}

#[test]
fn the_shadows_card_edits_soft_growth_and_fade_height() {
    use trino_scene::ShadowsDef;
    let mut h = Harness::new_ui_state(
        |ui, s: &mut Option<ShadowsDef>| scene_shadows(ui, s, 60.0, None),
        Some(ShadowsDef::default()),
    );
    h.run();
    assert!(h.query_by_label("Soft growth").is_some());
    assert!(h.query_by_label("Fade height").is_some());
    h.state_mut().as_mut().unwrap().soft_growth = 0.5;
    h.state_mut().as_mut().unwrap().fade_distance = 3.0;
    assert!(h.query_by_label("Normal bias").is_some());
    h.state_mut().as_mut().unwrap().normal_bias = 1.0;
    h.run();
    h.get_by_label("Reset to defaults").click();
    h.run();
    let s = h.state().unwrap();
    assert_eq!((s.soft_growth, s.fade_distance), (0.0, 0.0));
    assert_eq!(s.normal_bias, 0.0);
}

#[test]
fn fog_edits_keep_near_non_negative_and_far_past_it() {
    use trino_scene::FogDef;
    let fog = |near, far| FogDef {
        color: [0; 3],
        near,
        far,
    };
    let mut f = fog(-5.0, 40.0);
    clamp_fog_near(&mut f);
    assert_eq!((f.near, f.far), (0.0, 40.0));
    let mut f = fog(50.0, 40.0);
    clamp_fog_near(&mut f);
    assert!(f.near < f.far && f.near >= 0.0, "{f:?}");
    let mut f = fog(12.0, 5.0);
    clamp_fog_far(&mut f);
    assert!(f.far > f.near, "{f:?}");
    let mut f = fog(12.0, f32::NAN);
    clamp_fog_far(&mut f);
    assert!(f.far > f.near, "{f:?}");
    let mut f = fog(f32::NAN, 10.0);
    clamp_fog_near(&mut f);
    assert_eq!(f.near, 0.0);
    // A far smaller than the gap leaves 0 as the only start that fits.
    let mut f = fog(3.0, 0.05);
    clamp_fog_near(&mut f);
    assert_eq!(f.near, 0.0);
    // In range: untouched.
    let mut f = fog(12.0, 40.0);
    clamp_fog_near(&mut f);
    clamp_fog_far(&mut f);
    assert_eq!((f.near, f.far), (12.0, 40.0));
}

/// An RGBA tint edited through the picker: showing it changes nothing, and an
/// edit of only the alpha keeps the RGB bytes, at low alpha and at 0 (a
/// premultiplied round trip saved them drifted or black).
#[test]
fn a_tint_keeps_its_color_when_only_its_alpha_changes() {
    use eframe::egui::ecolor::Hsva;
    for alpha in [255u8, 128, 10, 0] {
        let rgba = [200u8, 90, 30, alpha];
        let mut h = Harness::new_ui_state(
            |ui, c: &mut ([u8; 4], usize)| {
                if crate::theme::color_rgba(ui, &mut c.0) {
                    c.1 += 1;
                }
            },
            (rgba, 0usize),
        );
        frames(&mut h, 3);
        assert_eq!(
            *h.state(),
            (rgba, 0),
            "showing alpha {alpha} changes nothing"
        );

        // The picker's alpha slider moves `a` and nothing else.
        let before = Hsva::from_srgba_unmultiplied(rgba);
        for a in [0.0, 0.04, 0.5, 1.0] {
            let mut out = rgba;
            crate::theme::apply_hsva_edit(&mut out, before, Hsva { a, ..before });
            assert_eq!(out[..3], rgba[..3], "alpha {alpha} to {a}: RGB kept");
            assert_eq!(out[3], (a * 255.0).round() as u8);
        }
        // A hue or value edit writes the new color.
        let mut out = rgba;
        crate::theme::apply_hsva_edit(&mut out, before, Hsva { h: 0.5, ..before });
        assert_ne!(out[..3], rgba[..3]);
    }
}

#[test]
fn clicking_the_color_slot_already_chosen_keeps_its_color() {
    use trino_scene::{ModelComponent, SlotColor, SlotColorDef};
    let mut m = ModelComponent::new("models/x");
    m.palette = vec![SlotColorDef {
        slot: 1,
        color: SlotColor::Rgb([10, 20, 30]),
    }];
    let semantic: Vec<(String, trino_core::Color)> = Vec::new();
    let sim = std::collections::BTreeMap::new();
    let mut h = Harness::new_ui_state(
        |ui, m: &mut ModelComponent| {
            slot_colors(
                ui,
                m,
                0b10,
                &semantic,
                &sim,
                trino_core::access::CvdMode::Off,
                &crate::panels::marks::Marks::none(),
            )
        },
        m,
    );
    h.run();
    h.get_by_label("Slot 1 color").click();
    h.run();
    h.get_by_role_and_label(Role::Button, "Color").click();
    h.run();
    assert_eq!(
        h.state().palette[0].color,
        SlotColor::Rgb([10, 20, 30]),
        "re-picking Color did not reset it to white"
    );
}

/// A number box that takes the focus and gives it up, with nothing typed,
/// leaves the value as it is: outside the range, or with more decimals than
/// it shows (issue #175). With something typed, the value is held to the
/// range as ever.
#[test]
fn a_number_box_changes_nothing_until_something_is_typed() {
    use crate::theme;
    use eframe::egui::{self, Key, Modifiers};
    struct State {
        drag: f32,
        slider: f32,
        fine: [f32; 3],
        whole: i32,
        view: f32,
    }
    let mut themed = false;
    let ui = move |ui: &mut egui::Ui, s: &mut State| {
        if !themed {
            theme::install(ui.ctx());
            themed = true;
            return; // the fonts are there from the next frame on
        }
        let _ = ui.button("before");
        ui.add(theme::drag(&mut s.drag).range(0.5..=8.0).suffix(" m"));
        ui.add(theme::slider(&mut s.slider, 0.5..=8.0));
        theme::vec3_row(ui, "fine", &mut s.fine, 0.05, "");
        ui.add(theme::drag(&mut s.whole).range(0..=5));
        ui.add(theme::view_slider(&mut s.view, 0.0..=1.0));
        let _ = ui.button("after");
    };
    let start = || State {
        drag: 12.0,
        slider: 12.0,
        fine: [0.123_456_7, 1.000_012, -7.654_321],
        whole: 9,
        view: 0.123_456_7,
    };
    let all = |s: &State| {
        let [x, y, z] = s.fine;
        [s.drag, s.slider, x, y, z, s.whole as f32, s.view].map(f32::to_bits)
    };
    // The box being typed in: the one with the focus.
    let editing = |h: &Harness<'_, State>| {
        let mut boxes = h.get_all_by_role(Role::SpinButton);
        boxes.position(|b| b.is_focused())
    };
    let mut h = Harness::new_ui_state(ui, start());
    h.run();
    assert_eq!(all(h.state()), all(&start()), "shown");
    // All the way through and back, by Tab. (The boxes and the two tracks.)
    let mut boxes = 0;
    for back in [Modifiers::NONE, Modifiers::SHIFT] {
        for _ in 0..12 {
            h.key_press_modifiers(back, Key::Tab);
            h.run();
            boxes += usize::from(editing(&h).is_some());
            assert_eq!(all(h.state()), all(&start()), "after a Tab");
        }
    }
    assert!(boxes >= 14, "{boxes} number boxes took the focus");
    // Clicked, and left for the button above, below, or with Enter.
    let count = h.get_all_by_role(Role::SpinButton).count();
    assert_eq!(count, 7);
    for i in 0..count {
        for leave in ["before", "after", ""] {
            let boxes: Vec<_> = h.get_all_by_role(Role::SpinButton).collect();
            boxes[i].click();
            drop(boxes);
            h.run();
            assert_eq!(editing(&h), Some(i));
            if leave.is_empty() {
                h.key_press(Key::Enter);
            } else {
                h.get_by_label(leave).focus();
            }
            h.run();
            assert_eq!(all(h.state()), all(&start()), "box {i}, to {leave:?}");
        }
    }
    // Typed: stored, inside the range.
    for (i, typed) in [(0, "30"), (1, "0.1"), (5, "4")] {
        let boxes: Vec<_> = h.get_all_by_role(Role::SpinButton).collect();
        boxes[i].click();
        drop(boxes);
        h.run();
        h.event(egui::Event::Text(typed.into()));
        h.run();
        h.get_by_label("before").focus();
        h.run();
    }
    let s = h.state();
    assert_eq!((s.drag, s.slider, s.whole), (8.0, 0.5, 4));
    // The arrow keys step inside the range too, and stop at its ends.
    let drag = h.get_all_by_role(Role::SpinButton).next().unwrap();
    drag.click();
    h.run();
    for (key, steps, want) in [
        (Key::ArrowUp, 2, 8.0),
        (Key::ArrowDown, 1, 7.0),
        (Key::ArrowDown, 12, 0.5),
    ] {
        for _ in 0..steps {
            h.key_press(key);
            h.run();
        }
        assert_eq!(h.state().drag, want, "{steps} x {key:?}");
    }
}

/// A slider of a row with several values (issue #330): the value the one
/// shown has already, chosen on the track or typed, is a choice, and it is
/// everybody's. A click in its number box, with nothing typed, is none.
#[test]
fn a_slider_says_the_value_it_has_was_chosen() {
    use crate::theme::{self, several};
    use eframe::egui::{self, Key};
    let mut themed = false;
    let ui = move |ui: &mut egui::Ui, s: &mut (f32, usize)| {
        if !themed {
            theme::install(ui.ctx());
            themed = true;
            return; // the fonts are there from the next frame on
        }
        let add = || ui.add(theme::slider(&mut s.0, 0.0..=1.0));
        let (_, wrote) = several::row(true, add);
        s.1 += usize::from(wrote);
    };
    let mut h = Harness::new_ui_state(ui, (1.0, 0));
    h.run();
    assert_eq!(*h.state(), (1.0, 0), "shown");
    let number = |h: &Harness<'_, (f32, usize)>| h.get_by_role(Role::SpinButton).rect().center();
    let at = number(&h);
    h.hover_at(at);
    h.drag_at(at);
    h.drop_at(at);
    h.run();
    h.key_press(Key::Tab);
    h.run();
    assert_eq!(*h.state(), (1.0, 0), "nothing typed");
    h.get_by_role(Role::SpinButton).click();
    h.run();
    h.event(egui::Event::Text("1".into()));
    h.run();
    h.key_press(Key::Enter);
    h.run();
    let typed = h.state().1;
    assert!(h.state().0 == 1.0 && typed > 0, "typed");
    // The end of the track, where its handle is.
    let track = h.get_by_role(Role::Slider).rect();
    let end = egui::pos2(track.max.x - 1.0, track.center().y);
    h.hover_at(end);
    h.drag_at(end);
    h.run();
    h.drop_at(end);
    h.run();
    assert!(h.state().0 == 1.0 && h.state().1 > typed, "on the track");
}

/// Every number of the editor goes through `theme`'s widgets, which don't
/// rewrite a value that is only looked at.
#[test]
fn no_number_box_goes_around_the_theme() {
    fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if !path.ends_with("theme.rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                for w in ["DragValue", "Slider"] {
                    if text.contains(&format!("egui::{w}::new(")) {
                        out.push(format!("{}: egui::{w}", path.display()));
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut out,
    );
    assert_eq!(out, [""; 0], "use theme::drag, slider or view_slider");
}
