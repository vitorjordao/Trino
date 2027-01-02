//! Surfaces with maps (`trino_core::surface_set`, issue #365, ADR 0121)
//! through the public API: the bytes a scene holds, the id a draw carries,
//! the submeshes that name their own, and what the targets without maps do.
//! The shading's own numbers are in the module's tests.

use trino_core::scene::{
    draw_nodes_surfaced, draw_nodes_with, node_surface, node_surfaces, node_surfaces_with_cutoff,
    node_surfaces_with_sets,
};
use trino_core::surface_set::SURFACE_SET_BYTES;
use trino_core::{
    Caps, Color, DetailTexture, LayerBlend, LayersId, Mat34, Material, ModelId, ModelParams,
    NodeAccess, NodeView, PaletteId, PaletteRef, Parallax, QualityPreset, QualitySettings,
    Renderer, SceneNode, SpriteId, SubmeshSurface, SubmeshSurfaces, Surface, SurfaceLayer,
    SurfaceLayers, SurfaceMaps, SurfaceSets, SurfaceSetting, TexFilter, Transform3, Vec3,
};

/// Every field at a value of its own.
const FULL: Surface = Surface {
    maps: SurfaceMaps {
        normal: SpriteId(0x1122_3344),
        orm: SpriteId(0x5566_7788),
        height: SpriteId(0x99AA_BBCC),
        normal_scale_64: 65,
        gloss: 12,
        metal: 34,
        relief_mm: 56,
    },
    layers: Some(
        SurfaceLayers::new(SpriteId(0xA0A1_A2A3), 16.0)
            .with(
                0,
                SurfaceLayer::new(SpriteId(7), 0.5, LayerBlend::Overlay).turned(0.25),
            )
            .with(
                2,
                SurfaceLayer::new(SpriteId(8), 3.0, LayerBlend::Height { sharpness: 200 }),
            )
            .with_relief(9)
            .untiled()
            .vertex_weighted(),
    ),
    parallax: Some(Parallax {
        depth_mm: 400,
        steps: 24,
        fade_dm: [120, 1800],
        flags: Parallax::SHADOW | Parallax::WRITE_DEPTH,
    }),
    palette: Some(PaletteRef {
        id: PaletteId(0xDEAD_BEEF),
        tints: [
            Color::rgba(1, 2, 3, 4),
            Color::rgba(5, 6, 7, 8),
            Color::rgba(9, 10, 11, 12),
            Color::rgba(13, 14, 15, 16),
        ],
    }),
    detail: Some(DetailTexture {
        sprite: SpriteId(0x0102_0304),
        scale_log2: 3,
    }),
};

#[test]
fn a_set_reads_back_from_its_bytes() {
    // In a static, as an exported scene builds it.
    static PACKED: [u8; SURFACE_SET_BYTES] = FULL.pack();
    assert_eq!(Surface::unpack(&PACKED), FULL);
    // Each part alone, so that none leans on another's flag.
    for s in [
        Surface::NONE,
        Surface::of(FULL.maps),
        Surface {
            layers: FULL.layers,
            ..Surface::NONE
        },
        Surface {
            parallax: FULL.parallax,
            ..Surface::NONE
        },
        Surface {
            palette: FULL.palette,
            ..Surface::NONE
        },
        Surface {
            detail: FULL.detail,
            ..Surface::NONE
        },
    ] {
        assert_eq!(Surface::unpack(&s.pack()), s);
    }
    // The bytes parallax (#366), palettes (#367) and every blob count on.
    assert_eq!((SURFACE_SET_BYTES, PACKED[0]), (104, 15));
    assert_eq!(PACKED[4..8], 0x1122_3344u32.to_le_bytes());
    assert_eq!((PACKED[17], PACKED[18]), (24, 144), "steps, depth");
    assert_eq!(PACKED[100..], [0; 4]);
    // Any bytes are a set.
    for fill in [0xFF, 0x55, 0x01] {
        let s = Surface::unpack(&[fill; SURFACE_SET_BYTES]);
        assert_eq!(Surface::unpack(&s.pack()), s, "{fill}");
    }
}

#[test]
fn a_table_gives_whole_sets_only() {
    let mut bytes = Surface::NONE.pack().to_vec();
    bytes.extend(FULL.pack());
    let sets = SurfaceSets::new(&bytes);
    assert_eq!((sets.len(), sets.is_empty()), (2, false));
    assert_eq!(sets.get(1), Some(FULL));
    assert_eq!(sets.get(2), None);
    assert_eq!(sets.iter().last(), Some(FULL));
    let cut = SurfaceSets::new(&bytes[..bytes.len() - 1]);
    assert_eq!((cut.len(), cut.get(1)), (1, None));
    assert!(SurfaceSets::NONE.is_empty());
}

#[test]
fn the_ids_of_the_four_tables_never_meet() {
    for i in [0, 1, 42, LayersId::MAX - 1] {
        let id = LayersId::of_surface(i);
        assert_eq!(id.surface(), Some(i));
        assert_eq!((id.layer(), id.toon(), id.liquid()), (None, None, None));
        assert!(!id.is_none());
        for other in [
            LayersId::of_toon(i),
            LayersId::of_liquid(i),
            LayersId(i as u16 + 1),
        ] {
            assert_eq!(other.surface(), None);
        }
    }
    assert!(LayersId::of_surface(LayersId::MAX).is_none());
    assert_eq!(LayersId::NONE.surface(), None);
}

#[test]
fn what_a_surface_says_of_itself() {
    assert!(Surface::NONE.is_none() && Surface::NONE.is_plain());
    let layers = Surface::NONE.with_layers(FULL.layers.unwrap());
    assert!(layers.is_plain() && !layers.is_none());
    let bump = SurfaceMaps::NONE.with_height(SpriteId(3), 20);
    assert!(!Surface::of(bump).is_plain());
    assert!((bump.relief() - 0.02).abs() < 1e-7);
    let sprites: Vec<u32> = FULL.sprites().map(|s| s.0).collect();
    let maps = [0x1122_3344, 0x5566_7788, 0x99AA_BBCC];
    assert_eq!(sprites[..3], maps);
    assert_eq!(sprites[3..], [0xA0A1_A2A3, 7, 8]);
    let scale = |v: f32| SurfaceMaps::NONE.scaled(v).normal_scale_64;
    assert_eq!([scale(1.0), scale(0.0), scale(-1.0)], [64, 0, 0]);
    assert_eq!([scale(9.0), scale(f32::NAN)], [255, 0]);
}

#[test]
fn only_the_pc_and_the_web_draw_maps() {
    const {
        assert!(Caps::PC.surface_maps && Caps::WEB.surface_maps);
        assert!(!Caps::N64.surface_maps && !Caps::N64_EXPANDED.surface_maps);
        assert!(!Caps::N3DS.surface_maps && !Caps::N3DS_NEW.surface_maps);
    }
    // No draw and no node grew for them; a surface of a submesh did by four
    // bytes (it lives on the stack while its model is drawn).
    assert_eq!(size_of::<ModelParams>(), 144);
    assert_eq!(size_of::<SubmeshSurface>(), 40);
}

#[test]
fn each_preset_has_its_level_and_a_console_none() {
    let level = |p| QualitySettings::preset(p).surface;
    assert_eq!(level(QualityPreset::Low), SurfaceSetting::Off);
    assert_eq!(level(QualityPreset::Medium), SurfaceSetting::Low);
    assert_eq!(level(QualityPreset::High), SurfaceSetting::Medium);
    assert_eq!(level(QualityPreset::Ultra), SurfaceSetting::High);
    for caps in [Caps::N64, Caps::N3DS, Caps::N3DS_NEW] {
        let q = QualitySettings::console(&caps);
        assert_eq!(q.surface, SurfaceSetting::Off);
    }
    let mut q = QualitySettings::HIGH;
    let mut text = String::new();
    assert!(q.set_field("surface", "low") && !q.set_field("surface", "most"));
    q.write_text(&mut text).unwrap();
    assert!(text.contains("surface=low"), "{text}");
    let back = QualitySettings::parse_text(QualitySettings::ULTRA, &text);
    assert_eq!(back.surface, SurfaceSetting::Low);
    // A file from before there was one keeps the preset's.
    let old = QualitySettings::parse_text(QualitySettings::ULTRA, "post=low\n");
    assert_eq!(old.surface, SurfaceSetting::High);
}

/// A renderer that notes its draws, and hands out ids for the surfaces when
/// it draws maps.
struct Log {
    caps: Caps,
    sets: Vec<Surface>,
    draws: Vec<(ModelId, ModelParams)>,
}

impl Log {
    fn new(caps: Caps) -> Log {
        Log {
            caps,
            sets: Vec::new(),
            draws: Vec::new(),
        }
    }
}

impl Renderer for Log {
    fn caps(&self) -> &Caps {
        &self.caps
    }
    fn begin_frame(&mut self, _: Color) {}
    fn draw_sprite(&mut self, _: SpriteId, _: trino_core::Vec2, _: &trino_core::SpriteParams) {}
    fn draw_model(&mut self, m: ModelId, _: &Transform3, _: Material, p: &ModelParams) {
        self.draws.push((m, *p));
    }
    fn surface(&mut self, s: &Surface) -> LayersId {
        if !self.caps.surface_maps {
            return LayersId::NONE;
        }
        self.sets.push(*s);
        LayersId::of_surface(self.sets.len() - 1)
    }
    fn end_frame(&mut self) {}
}

#[test]
fn a_surface_over_a_draw() {
    let base = ModelParams {
        gloss: 90,
        layers: LayersId(5),
        ..ModelParams::DEFAULT
    };
    let mut pc = Log::new(Caps::PC);
    let p = FULL.over(&mut pc, &base);
    assert_eq!(p.layers, LayersId::of_surface(0));
    assert_eq!((p.detail, p.gloss), (FULL.detail, 90));
    // Where there are none the draw keeps what it had.
    let p = Surface::of(FULL.maps).over(&mut Log::new(Caps::N64), &base);
    assert_eq!((p.layers, p.detail), (LayersId(5), None));
}

fn named(tint: u8) -> SubmeshSurface {
    SubmeshSurface {
        tint: Color::rgb(tint, 0, 0),
        filter: TexFilter::Bilinear,
        metal: 0xA5,
        detail: Some(DetailTexture::new(SpriteId(9), 2)),
        ..SubmeshSurface::of(&ModelParams::DEFAULT)
    }
}

#[test]
fn a_record_names_a_set_and_keeps_the_rest() {
    let list = [named(1), named(2), named(3)];
    // No names, the same bytes as ever.
    assert_eq!(
        node_surfaces_with_sets(&list, &[0, 0]),
        node_surfaces(&list)
    );
    let block = node_surfaces_with_sets(&list, &[2, 0, 300]);
    let back = SubmeshSurfaces::decode(&block);
    let set: Vec<_> = (0..4).map(|i| back.set(i)).collect();
    assert_eq!(set, [Some(1), None, Some(299), None]);
    // The detail of a surface with a set is the set's; the one without keeps
    // its own.
    let bare = |s: SubmeshSurface| SubmeshSurface { detail: None, ..s };
    assert_eq!(back.as_slice(), [bare(named(1)), named(2), bare(named(3))]);
    // An alpha cutoff lives beside them.
    let cut = node_surfaces_with_cutoff(&list, 128);
    assert_eq!(cut[4..], node_surfaces(&list)[4..]);
}

#[test]
fn a_submesh_with_its_own_surface_replaces_the_draws() {
    let base = ModelParams {
        layers: LayersId(5),
        ..ModelParams::DEFAULT
    };
    let own = SubmeshSurface {
        layers: LayersId::of_surface(3),
        ..named(1)
    };
    assert_eq!(own.over(&base).layers, LayersId::of_surface(3));
    assert_eq!(named(1).over(&base).layers, LayersId(5), "NONE keeps it");
    assert_eq!(SubmeshSurface::of(&base).layers, LayersId(5));
}

static SETS: [u8; 2 * SURFACE_SET_BYTES] = {
    let (a, b) = (FULL.pack(), Surface::of(FULL.maps).pack());
    let mut out = [0; 2 * SURFACE_SET_BYTES];
    let mut i = 0;
    while i < SURFACE_SET_BYTES {
        out[i] = a[i];
        out[SURFACE_SET_BYTES + i] = b[i];
        i += 1;
    }
    out
};

static BLOCK: [u8; trino_core::NODE_SURFACES_BYTES] = {
    let plain = SubmeshSurface::of(&ModelParams::DEFAULT);
    node_surfaces_with_sets(&[plain, plain, plain], &[2, 0, 1])
};

fn node() -> SceneNode {
    SceneNode {
        name: "wall",
        tags: trino_core::Tags::List(&[]),
        matrix: Mat34::IDENTITY,
        model: Some(ModelId(77)),
        params: ModelParams::DEFAULT,
        anim: None,
        collider: None,
        lod: trino_core::Lods::NONE,
        sound: None,
        cell: trino_core::NO_CELL,
        vis: None,
        glow: None,
        character: None,
        access: None,
        surfaces: Some(&BLOCK),
        light: 0,
        mask: None,
    }
}

#[test]
fn a_scenes_nodes_draw_with_the_sets_they_name() {
    let nodes = [node()];
    let view = NodeView {
        root: &Mat34::IDENTITY,
        time: 0.0,
        eye: Vec3::ZERO,
        visible: u64::MAX,
        access: &NodeAccess::NONE,
    };
    let sets = SurfaceSets::new(&SETS);
    let mut pc = Log::new(Caps::PC);
    draw_nodes_surfaced(&mut pc, &nodes, &view, sets);
    assert_eq!(pc.sets, [Surface::of(FULL.maps), FULL]);
    let ids: Vec<_> = pc.draws.iter().map(|(_, p)| p.layers).collect();
    let want = [
        LayersId::of_surface(0),
        LayersId::NONE,
        LayersId::of_surface(1),
    ];
    assert_eq!(ids, want);
    assert_eq!(pc.draws[2].1.detail, FULL.detail);
    // Without the table, and where no maps are drawn: the same draws, plain.
    let mut plain = Log::new(Caps::PC);
    draw_nodes_with(
        &mut plain,
        &nodes,
        view.root,
        0.0,
        view.eye,
        u64::MAX,
        view.access,
    );
    let mut n64 = Log::new(Caps::N64);
    draw_nodes_surfaced(&mut n64, &nodes, &view, sets);
    assert_eq!(plain.draws.len(), 3);
    // (The renderer is told which ones lost their maps.)
    let lost = [LayersId::UNNAMED, LayersId::NONE, LayersId::UNNAMED];
    for ((a, b), lost) in plain.draws.iter().zip(&n64.draws).zip(lost) {
        assert_eq!((a.1.layers, b.1.layers), (lost, LayersId::NONE));
        assert_eq!(a.1.submesh, b.1.submesh);
    }
    assert_eq!(nodes[0].surface(sets), None, "one per submesh");
}

#[test]
fn a_whole_models_surface_goes_with_every_level_of_it() {
    static WHOLE: [u8; trino_core::NODE_SURFACES_BYTES] = node_surface(2, Some(40));
    static FAR: [trino_core::LodLevel; 1] = [trino_core::LodLevel::model(10.0, Some(ModelId(78)))];
    let detail = Some(DetailTexture::new(SpriteId(9), 2));
    let node = SceneNode {
        surfaces: Some(&WHOLE),
        lod: trino_core::Lods::List(&FAR),
        params: ModelParams {
            detail,
            ..ModelParams::DEFAULT
        },
        ..node()
    };
    let sets = SurfaceSets::new(&SETS);
    // What a game that keeps the node as an entity asks.
    assert_eq!(node.surface(sets), Some(Surface::of(FULL.maps)));
    assert_eq!(node.surface(SurfaceSets::NONE), None);
    assert!(node.submesh_surfaces().is_none());
    assert_eq!(node.alpha_cutoff_byte(), Some(40));
    // As an entity: with the table its maps, without it a name for none.
    let mut store = trino_core::EntityStore::<2>::new();
    let mut pc = Log::new(Caps::PC);
    assert_eq!(store.spawn_surfaced(&mut pc, [node], sets), 1);
    store.spawn_nodes(&[node]);
    let layers: Vec<_> = store.iter().map(|(_, e)| e.params.layers).collect();
    assert_eq!(layers, [LayersId::of_surface(0), LayersId::UNNAMED]);
    assert_eq!(LayersId::UNNAMED.surface(), Some(LayersId::MAX));
    for (eye, model) in [(0.0, 77), (50.0, 78)] {
        let view = NodeView {
            root: &Mat34::IDENTITY,
            time: 0.0,
            eye: Vec3::new(0.0, 0.0, eye),
            visible: u64::MAX,
            access: &NodeAccess::NONE,
        };
        let mut pc = Log::new(Caps::PC);
        draw_nodes_surfaced(&mut pc, &[node], &view, sets);
        assert_eq!(pc.draws.len(), 1);
        let (id, p) = pc.draws[0];
        assert_eq!((id, p.layers), (ModelId(model), LayersId::of_surface(0)));
        assert_eq!(p.detail, detail, "the node's own");
    }
}
