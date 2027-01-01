//! Random edits of a scene, the same ones on every run (issue #329), for the
//! tests that compare what is kept from an edit to the next with what is made
//! anew: `resolve_part.rs` here, and the editor's document (`changes.rs`).
//!
//! Besides the edits written out, an entity takes the components of one of
//! the repository's own scenes: a component added later is edited too, as
//! soon as one of them has it.

use std::path::Path;

use trino_scene::schema::PropsSchema;
use trino_scene::{
    AnimComponent, BlockOverride, BlockRef, CameraComponent, ColliderComponent, Entity,
    LampShadowDef, Library, LightComponent, MaterialDef, ModelComponent, Override,
    ParticlesComponent, Prefab, PrefabInstance, PropField, PropValue, PropsComponent, Scene,
    SpriteComponent, Swap, Target, TransformOverride, Variant, VisComponent,
};

/// xorshift64.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Dice {
        Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    pub fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % sides
    }

    pub fn of<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.roll(from.len())]
    }

    /// `good` most of the time, `bad` (what there is a warning about) else.
    fn mostly<'a>(&mut self, good: &[&'a str], bad: &'a str) -> &'a str {
        if self.roll(12) == 0 {
            return bad;
        }
        self.of(good)
    }

    fn number(&mut self) -> f32 {
        self.roll(80) as f32 * 0.25 - 10.0
    }

    /// The path of one entity of `scene`, which has some.
    pub fn path(&mut self, scene: &Scene) -> Vec<usize> {
        let mut paths = Vec::new();
        scene.walk(|p, _| paths.push(p.to_vec()));
        self.of(&paths).clone()
    }
}

pub struct World {
    pub scene: Scene,
    pub lib: Library,
    /// Entities with every component the repository's scenes use.
    donors: Vec<Entity>,
}

fn field(key: &str, value: PropValue) -> PropField {
    let key = key.into();
    PropField { key, value }
}

/// Kinds whose blocks refer to entities and to blocks, in a list too.
fn schema() -> PropsSchema {
    let fields = r#"[
        (key: "next", default: Entity("")),
        (key: "of", default: Entity("")),
        (key: "beside", default: Block((entity: "")), block: "guard"),
        (key: "stops", default: Structs([]), fields: [
            (key: "at", default: Block((entity: "")), block: "guard"),
            (key: "way", default: Enum("in"), options: ["in", "out"]),
        ]),
    ]"#;
    let kinds = ["home", "guard", "bulb"].map(|k| format!("(kind: {k:?}, fields: {fields})"));
    PropsSchema::from_ron(&format!("(version: 1, kinds: [{}])", kinds.join(","))).unwrap()
}

/// A few streets of houses: a prefab lamp at each, one house a cell, data that
/// names other entities, and the library of the repository.
pub fn world() -> World {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut lib = Library::load(&repo);
    let mut lamp = Entity::new("lamp").with_model(ModelComponent::new("models/lamp"));
    let mut bulb = Entity::new("bulb").at([0.0, 2.0, 0.0]);
    bulb.light = Some(LightComponent::default());
    bulb.props = Some(PropsComponent {
        kind: "bulb".into(),
        enabled: true,
        fields: vec![field("of", PropValue::Entity(".".into()))],
    });
    lamp.children.push(bulb);
    // (And a variant of it, whose bulb is higher.)
    let mut tall = PrefabInstance::new("prefabs/post");
    tall.overrides.push(Override {
        target: "bulb".into(),
        transform: TransformOverride {
            pos: Some([0.0, 4.0, 0.0]),
            ..Default::default()
        },
        ..Default::default()
    });
    lib.prefabs
        .insert("prefabs/tall".into(), Prefab::variant(tall));
    lib.insert_prefab("prefabs/post", Prefab::new(lamp));
    lib.materials
        .insert("materials/red".into(), MaterialDef::default());
    lib.props_schema = Some(schema());
    let unit = ([-0.5; 3], [0.5; 3]);
    for model in ["models/crate", "models/lamp"] {
        lib.model_bounds.insert(model.into(), unit);
    }

    let mut donors = Vec::new();
    for f in std::fs::read_dir(repo.join("scenes")).unwrap() {
        let path = f.unwrap().path();
        if path.to_string_lossy().ends_with(".scene.ron") {
            Scene::load(&path).unwrap().walk(|_, e| {
                let children = Vec::new();
                let name = e.name.clone();
                donors.push(Entity {
                    name,
                    children,
                    ..e.clone()
                });
            });
        }
    }
    donors.sort_by(|a, b| a.name.cmp(&b.name));

    let mut scene = Scene::new("town");
    for street in 0..4 {
        let mut top = Entity::new(format!("street-{street}")).at([street as f32 * 20.0, 0.0, 0.0]);
        top.transform.rot[1] = 30.0;
        top.transform.scale = [2.0, 1.0, 1.0];
        for house in 0..4 {
            let mut h = Entity::new(format!("house-{street}-{house}"))
                .at([house as f32, 0.0, 1.0])
                .with_model(ModelComponent::new("models/crate"));
            h.collider = Some(ColliderComponent::default());
            h.children.push(Entity::new("door").at([0.0, 0.0, 0.5]));
            let mut post = Entity::new("post").at([1.0, 0.0, 0.0]);
            post.prefab = Some(PrefabInstance::new("prefabs/post"));
            h.children.push(post);
            if house == 1 {
                h.props = Some(PropsComponent {
                    kind: "home".into(),
                    enabled: true,
                    fields: vec![field(
                        "next",
                        PropValue::Entity("street-0/house-0-0".into()),
                    )],
                });
            }
            top.children.push(h);
        }
        scene.entities.push(top);
    }
    World { scene, lib, donors }
}

impl World {
    /// Change `e`, and nothing outside of it.
    pub fn change(&self, e: &mut Entity, dice: &mut Dice) {
        match dice.roll(38) {
            0..=4 => e.transform.pos[dice.roll(3)] = dice.number(),
            5..=6 => e.transform.rot[dice.roll(3)] = dice.number() * 9.0,
            7..=8 => e.transform.scale[dice.roll(3)] = 0.25 + dice.roll(12) as f32 * 0.25,
            9 => e.visible = !e.visible,
            10 => e.name = format!("named-{}", dice.roll(9)),
            11 => e.tags.push(format!("tag-{}", dice.roll(9))),
            12 => {
                let model = ["models/crate", "models/lamp", "models/none"];
                e.model = Some(ModelComponent::new(*dice.of(&model)));
            }
            13..=14 => {
                if let Some(m) = &mut e.model {
                    let good = ["materials/red", "materials/water"];
                    m.material = Some(dice.mostly(&good, "materials/none").into());
                    m.tint = Some([dice.roll(256) as u8; 4]);
                }
            }
            15 => {
                if let Some(m) = &mut e.model {
                    let speed = dice.number();
                    let clip = "walk".into();
                    m.anim = Some(AnimComponent { clip, speed });
                }
            }
            16 => {
                let c = ColliderComponent {
                    trigger: dice.roll(2) == 0,
                    ..Default::default()
                };
                e.collider = (dice.roll(3) > 0).then_some(c);
            }
            17..=18 => {
                let shadow = LampShadowDef {
                    strength: dice.roll(3) as f32 * 0.5,
                    ..Default::default()
                };
                let light = LightComponent {
                    radius: 1.0 + dice.roll(9) as f32,
                    shadow: (dice.roll(2) == 0).then_some(shadow),
                    ..Default::default()
                };
                e.light = (dice.roll(4) > 0).then_some(light);
            }
            19 => {
                let cell = VisComponent::Cell {
                    size: [4.0; 3],
                    groups: vec!["town".into()],
                    exterior: false,
                    environment: None,
                };
                let portal = VisComponent::Portal {
                    size: [1.0; 3],
                    a: "street-0".into(),
                    b: "street-1".into(),
                    open: true,
                    preload: 8.0,
                    limit: 2.0,
                    stand_in: false,
                };
                e.vis = [None, Some(cell), Some(portal)][dice.roll(3)].clone();
            }
            20..=21 => {
                // None, one or several blocks, of a kind or not, on or off.
                let blocks = (0..dice.roll(4)).map(|_| {
                    let to = dice.mostly(&["street-0", "street-1", ""], "named-1");
                    let mut fields = vec![field("next", PropValue::Entity(to.into()))];
                    if dice.roll(2) == 0 {
                        // One among the blocks of the whole scene, a choice
                        // of the schema's, and both inside a structure.
                        let block = |dice: &mut Dice| {
                            let to = ["street-0", "street-1", ""];
                            let entity = dice.mostly(&to, "named-1").into();
                            let nth = dice.roll(8) / 7;
                            PropValue::Block(BlockRef { entity, nth })
                        };
                        let way = |dice: &mut Dice| {
                            PropValue::Enum(dice.mostly(&["in", "out"], "up").into())
                        };
                        let stops = (0..dice.roll(3))
                            .map(|_| vec![field("at", block(dice)), field("way", way(dice))]);
                        fields.push(field("stops", PropValue::Structs(stops.collect())));
                        fields.push(field("beside", block(dice)));
                    }
                    if dice.roll(12) == 0 {
                        // (Another type than some other of its kind has it as.)
                        fields.push(field("next", PropValue::F32(dice.number())));
                    }
                    PropsComponent {
                        kind: ["home", "guard"][dice.roll(2)].into(),
                        enabled: dice.roll(3) > 0,
                        fields,
                    }
                });
                let blocks = blocks.collect();
                e.set_blocks(blocks);
            }
            22 => {
                let v = Variant {
                    scale: (dice.roll(2) == 0).then_some([0.5; 3]),
                    visible: (dice.roll(3) == 0).then_some(dice.roll(2) == 0),
                    disabled: dice.roll(4) == 0,
                    ..Default::default()
                };
                e.platforms.n64 = Some(v);
            }
            23 => {
                let good = ["prefabs/post", "prefabs/lamp", "prefabs/tall"];
                let mut p = PrefabInstance::new(dice.mostly(&good, "prefabs/none"));
                let mut o = Override {
                    target: dice.mostly(&["bulb"], "gone").into(),
                    visible: Some(dice.roll(2) == 0),
                    blocks: vec![BlockOverride {
                        kind: dice.mostly(&["bulb"], "gone").into(),
                        enabled: Some(dice.roll(2) == 0),
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                // What an instance does with a whole component, or a part.
                match dice.roll(9) {
                    0 => o.model = Some(Swap::Replace(ModelComponent::new("models/crate"))),
                    1 => o.model = Some(Swap::Remove),
                    2 => o.light = Some(Swap::Replace(LightComponent::default())),
                    3 => o.light = Some(Swap::Remove),
                    4 => o.removed = true,
                    5..=6 => {
                        let mut more = Entity::new("more").at([dice.number(), 0.0, 0.0]);
                        more.model = Some(ModelComponent::new("models/crate"));
                        let next = dice.mostly(&["./bulb", "."], "./gone").into();
                        more.props = Some(PropsComponent {
                            kind: "home".into(),
                            enabled: true,
                            fields: vec![field("next", PropValue::Entity(next))],
                        });
                        if dice.roll(2) == 0 {
                            let mut post = Entity::new("post");
                            post.prefab = Some(PrefabInstance::new("prefabs/post"));
                            more.children.push(post);
                        }
                        o.target = dice.mostly(&["", "bulb"], "gone").into();
                        o.added.push(more);
                    }
                    _ => {}
                }
                p.overrides.push(o);
                e.prefab = (dice.roll(3) > 0).then_some(p);
            }
            24 => e.sprite = Some(SpriteComponent::new("sprites/none")),
            25 => {
                // The same number of items, and others.
                e.children.reverse();
            }
            26..=27 => {
                // An exact rotation, one that is none, or the angles alone.
                let turn = [0.0, dice.number(), 0.0, 1.0];
                e.transform.quat = [None, Some(turn), Some(turn), Some([0.0; 4])][dice.roll(4)];
            }
            28..=29 => {
                // The last block alone, on or off.
                if let Some(p) = e.blocks_mut().last() {
                    p.enabled = !p.enabled;
                }
            }
            30..=31 => {
                let effect = dice.mostly(&["particles/a", "particles/b"], "sprites/none");
                let p = ParticlesComponent {
                    playing: dice.roll(2) == 0,
                    ..ParticlesComponent::new(effect)
                };
                e.particles = (dice.roll(4) > 0).then_some(p);
            }
            32..=33 => {
                // (One of 0 degrees has a warning.)
                let c = CameraComponent {
                    fov: dice.roll(9) as f32 * 10.0,
                    far: (dice.roll(2) == 0).then_some(50.0),
                    ..Default::default()
                };
                e.camera = (dice.roll(4) > 0).then_some(c);
            }
            _ => {
                let own = (std::mem::take(&mut e.children), e.name.clone(), e.part);
                *e = dice.of(&self.donors).clone();
                (e.children, e.name, e.part) = own;
            }
        }
    }

    /// Change which entities there are, or where.
    pub fn arrange(&self, scene: &mut Scene, dice: &mut Dice) {
        let path = dice.path(scene);
        let mut count = 0;
        scene.walk(|_, _| count += 1);
        match if count > 150 { 0 } else { dice.roll(6) } {
            0 => {
                if path.len() > 1 || scene.entities.len() > 1 {
                    scene.remove(&path);
                }
            }
            1 => {
                let copy = scene.get(&path).unwrap().clone();
                let list = scene.siblings_mut(&path).unwrap();
                list.insert(path[path.len() - 1], copy);
            }
            2 => {
                let to = dice.path(scene);
                scene.reparent(&path, Some(&to));
            }
            3 => {
                if scene.entities.len() < 8 {
                    scene.reparent(&path, None);
                }
            }
            4 => {
                let list = scene.siblings_mut(&path).unwrap();
                let (a, b) = (dice.roll(list.len()), dice.roll(list.len()));
                list.swap(a, b);
            }
            _ => {
                let new = Entity::new(format!("new-{}", dice.roll(5)));
                scene.insert(Some(&path), new);
            }
        }
    }

    /// Change the scene's own settings.
    pub fn set(&self, scene: &mut Scene, dice: &mut Dice) {
        let env = &mut scene.environment;
        match dice.roll(4) {
            0 => env.clear = [dice.roll(256) as u8; 3],
            1 => {
                env.linear_light = match env.linear_light {
                    None => Some(Default::default()),
                    Some(_) => None,
                }
            }
            2 => {
                env.shadows = match env.shadows {
                    None => Some(Default::default()),
                    Some(_) => None,
                }
            }
            _ => env.camera.eye[dice.roll(3)] = dice.number(),
        }
    }

    /// Change a file of the library, as an edit on disk does.
    pub fn change_library(&mut self, dice: &mut Dice) {
        match dice.roll(4) {
            0 => {
                let mut root = self.lib.prefabs["prefabs/post"].root.clone();
                // (Its last part goes, or comes back.)
                if dice.roll(3) == 0 {
                    match root.children.pop() {
                        Some(_) => {}
                        None => root.children.push(Entity::new("bulb")),
                    }
                }
                let part = match root.children.first_mut() {
                    Some(bulb) => bulb,
                    None => &mut root,
                };
                part.transform.pos[1] = dice.number();
                let post = "prefabs/post".to_string();
                self.lib.insert_prefab(post, Prefab::new(root));
            }
            1 => {
                let red = self.lib.materials.get_mut("materials/red").unwrap();
                red.tint = [dice.roll(256) as u8; 4];
            }
            2 => {
                // (Without one, a key has the type some entity has it as.)
                self.lib.props_schema = match self.lib.props_schema {
                    None => Some(schema()),
                    Some(_) => None,
                }
            }
            _ => {
                let top = 0.5 + dice.roll(4) as f32;
                let bounds = ([-0.5; 3], [0.5, top, 0.5]);
                self.lib.model_bounds.insert("models/crate".into(), bounds);
            }
        }
    }
}

pub const TARGETS: [Target; 3] = [Target::Pc, Target::N64, Target::N3ds];
