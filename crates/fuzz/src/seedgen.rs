//! Seeds for the targets whose inputs no bake writes (`Seeds::Committed`):
//! each made by the format's own writer, so a seed is always a valid input
//! the fuzzer mutates from.

/// `(target, file name, bytes)` for every generated seed.
pub fn generated() -> Vec<(&'static str, String, Vec<u8>)> {
    use trino_core::save;
    let mut out = Vec::new();
    let mut put =
        |t: &'static str, name: &str, bytes: Vec<u8>| out.push((t, name.to_string(), bytes));

    // Save media: blank, one save, two saves (both slots), a wide save, the
    // legacy single frame.
    for size in [512usize, 2048] {
        let mut m = crate::core_targets::Ram(vec![0xFF; size]);
        put("save_frame", &format!("blank-{size}"), m.0.clone());
        let mut body = vec![0u8; size];
        let mut scratch = vec![0u8; size];
        let mut lz = save::Lz::default();
        save::write_now(
            &mut m,
            b"stars=3;coins=42;stage=2",
            &mut body,
            &mut scratch,
            &mut lz,
        )
        .unwrap();
        put("save_frame", &format!("one-{size}"), m.0.clone());
        let long: Vec<u8> = (0..size / 3).map(|i| (i % 7) as u8).collect();
        save::write_now(&mut m, &long, &mut body, &mut scratch, &mut lz).unwrap();
        put("save_frame", &format!("two-{size}"), m.0.clone());
        let wide: Vec<u8> = (0..size * 3 / 4).map(|i| (i * 31 % 251) as u8).collect();
        save::write_now(&mut m, &wide, &mut body, &mut scratch, &mut lz).unwrap();
        put("save_frame", &format!("wide-{size}"), m.0.clone());
    }
    let data = b"trino-save-v1";
    let mut legacy = save::header(data).to_vec();
    legacy.extend_from_slice(data);
    put("save_frame", "legacy", legacy);
    let mut slot = vec![0u8; 256];
    let n = save::encode_slot(5, b"slot file save", &mut slot).unwrap();
    put("save_frame", "slot-file", slot[..n].to_vec());
    let n3 = save::encode_slot_v3(6, b"slot file v3 save", &mut slot).unwrap();
    put("save_frame", "slot-file-v3", slot[..n3].to_vec());

    // The save compressor.
    let mut lz = save::Lz::default();
    let src: Vec<u8> = (0..1500)
        .map(|i| if i % 7 == 0 { (i / 7) as u8 } else { 0 })
        .collect();
    let mut packed = vec![0u8; 2048];
    let n = save::compress(&src, &mut packed, &mut lz).unwrap();
    put("save_lz", "repetitive", packed[..n].to_vec());
    put(
        "save_lz",
        "text",
        b"stars=3;coins=42;stars=3;coins=42;".to_vec(),
    );

    // Small save forms.
    put(
        "bus_settings",
        "default",
        trino_core::BusSettings::default().to_bytes().to_vec(),
    );
    put(
        "access_pack",
        "default",
        trino_core::AccessSettings::DEFAULT.pack().to_vec(),
    );
    let mut st = trino_core::AchievementState::EMPTY;
    st.set_unlocked(0, true);
    st.set_unlocked(2, true);
    st.set_stat(0, 42);
    let mut p = [0u8; 64];
    let n = st.pack(3, 2, &mut p);
    put("achievement_state", "three-two", p[..n].to_vec());
    let pad = trino_core::NetPad::from_bytes([3; trino_core::NET_PAD_LEN]);
    put("netpad", "pad", pad.to_bytes().to_vec());

    // Console asset indexes (`index.tsv`, issue #121), in the bake's form:
    // the N64's (compression levels, wav64 sounds with codec and bus, a tier
    // twin, groups) and the 3DS's (a packed boot bundle, the mixer).
    put(
        "asset_index",
        "n64",
        b"00000002\tcompression\tlibdragon\n\
          0d5c1f2a\tsprite\t0d5c1f2a.sprite\n\
          3b7a01c4\tsound\t3b7a01c4.wav64\t\tvadpcm\tsfx\n\
          77e0aa10\tmusic\t77e0aa10.wav64\t\topus\tmusic\n\
          5a5a0001\tmodel\t5a5a0001.tmdl\n\
          5a5a0002\tmodel\t5a5a0002.tmdl\texpanded\n\
          9e3779b9\tblob\t9e3779b9.base.blob\tbase\n\
          9e3779b9\tblob\t9e3779b9.expanded.blob\texpanded\n\
          1234abcd\tfont\t1234abcd.tfnt\n\
          00000000\tmixer\taudio/mixer\n\
          c0ffee01\tgroup\tgroups/level1.tbnd\n"
            .to_vec(),
    );
    put(
        "asset_index",
        "3ds",
        b"8a1e2b3c\tboot\tgroups/boot.tbnd\r\n\
          3b7a01c4\tsound\t3b7a01c4.t3au\r\n\
          0d5c1f2a\tsprite\t0d5c1f2a.t3x\r\n\
          5a5a0002\tmodel\t5a5a0002.tmdl\tbase\r\n\
          c0ffee01\tgroup\tgroups/level1.tbnd\r\n\
          zz\tblob\tbad-id.blob\r\n\
          00000001\tdeluxe\tunknown-kind\r\n\
          00000001\tblob\r\n"
            .to_vec(),
    );

    // A tuning table: one round of the target's fields (issue #184).
    let mut fields = 2u32.to_le_bytes().to_vec();
    fields.extend("hi".bytes());
    fields.extend(2.5f32.to_le_bytes());
    fields.extend((-3i32).to_le_bytes());
    fields.push(1);
    for v in [1.0f32, 2.0, 3.0, 4.0, 5.0] {
        fields.extend(v.to_le_bytes());
    }
    fields.extend([9, 8, 7, 255]);
    for v in [0.1f32, 0.2, 0.3] {
        fields.extend(v.to_le_bytes());
    }
    let mut table = trino_core::tuning::TTUN_MAGIC.to_vec();
    for word in [trino_core::tuning::TTUN_FORMAT, 0x1234_5678, 3] {
        table.extend(word.to_le_bytes());
    }
    table.extend((fields.len() as u32).to_le_bytes());
    table.extend(fields);
    put("ttun", "table", table);

    // A trace packet.
    let mut ring = trino_core::trace::TraceRing::<64>::default();
    ring.zone("frame", 0, 10, 200);
    ring.counter("tris", 0, 20, 512);
    ring.frame(30, 1);
    let mut pkt = Vec::new();
    ring.encode(trino_core::trace::TracePlatform::from_u8(0), &mut |b| {
        pkt.push(b)
    });
    put("ttrc", "packet", pkt);

    out
}

/// One triangle with no section.
#[cfg(feature = "host")]
fn triangle() -> Vec<u8> {
    let mut out = b"TMDL".to_vec();
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes());
    for v in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in [0.0f32, 0.0, 1.0].repeat(3) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[255; 12]);
    for i in [0u16, 1, 2] {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out
}

/// A triangle with a second coordinate a vertex (`UV2 `).
#[cfg(feature = "host")]
fn second_uvs_triangle() -> Vec<u8> {
    let mut out = triangle();
    out.extend_from_slice(b"UV2 ");
    out.extend_from_slice(&24u32.to_le_bytes());
    for v in [-3.5f32, 0.0, 12.25, -1.0, 40.0, 7.5] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// A palette model's one triangle, with its `SURF`.
#[cfg(feature = "host")]
fn surf_triangle() -> Vec<u8> {
    let mut out = triangle();
    out.extend_from_slice(b"SURF");
    out.extend_from_slice(&20u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&trino_core::asset_id("surfaces/seed").to_le_bytes());
    out.extend_from_slice(&[0, 0, 255, 0, 2, 200, 10, 0, 0, 0, 128, 1]);
    out
}

/// Host-side writers: LZ4 blocks, a 3DS T3AU sound, lobby lines, a ggrs
/// message.
#[cfg(feature = "host")]
pub fn generated_host() -> Vec<(&'static str, String, Vec<u8>)> {
    let mut out = Vec::new();
    let text: Vec<u8> = b"the quick brown fox jumps over the lazy dog. ".repeat(20);
    // Foliage patches (issue #374), as the scatter writes them: two species
    // on a flat floor over four patches.
    {
        use trino_scene::foliage as fo;
        struct Floor;
        impl fo::ScatterWorld for Floor {
            fn ground(&self, _: f32, _: f32, _: f32, _: f32) -> Option<fo::Hit> {
                Some(fo::Hit {
                    y: 0.0,
                    normal: trino_core::Vec3::new(0.0, 1.0, 0.0),
                })
            }
            fn keep_off(&self, _: trino_core::Vec3, _: &[String], _: f32) -> bool {
                false
            }
            fn indoors(&self, _: trino_core::Vec3) -> bool {
                false
            }
        }
        let rules = fo::FoliageRules::from_ron(
            r#"(species: [(model: "models/grass", per_m2: 2.0),
                (model: "models/fern", per_m2: 0.5, wind: 0.5)])"#,
        )
        .expect("the seed's rules parse");
        let area = fo::Area::Box {
            place: trino_core::Mat34::IDENTITY,
            size: [10.0, 1.0, 10.0],
        };
        let s = fo::scatter(&rules, &area, 1.0, Some(1), &Floor, 64).expect("a small area");
        out.push((
            "tfol",
            "patches".to_string(),
            fo::encode(&rules, &s.plants, &[0.5; 2]),
        ));
        out.push(("tfol", "empty".to_string(), fo::encode(&rules, &[], &[])));
    }
    out.push((
        "lz4",
        "text".to_string(),
        trino_asset_pipeline::lz4::compress(&text),
    ));
    out.push((
        "lz4",
        "zeros".to_string(),
        trino_asset_pipeline::lz4::compress(&[0u8; 2000]),
    ));
    // The table of a surface palette (issue #367), as the bake writes it.
    {
        use trino_asset_pipeline::palette;
        const PALETTE: &str = r##"(version: 1, entries: [
            (index: 0, name: "plaster", color: "sprites/plaster", tint: "walls"),
            (index: 2, name: "brick", color: "sprites/brick", maps: "sprites/brick_nrh",
             untile: true, project: true),
        ], tints: [(name: "walls", color: "#e8d9b0")], dirt: "sprites/dirt", dirt_project: true)"##;
        let def = trino_scene::palette::PaletteDef::from_ron(PALETTE).expect("a palette");
        let textures = palette::Textures {
            width: 4,
            height: 4,
            indices: vec![0, 2],
            color: vec![vec![200; 64]; 2],
            maps: vec![vec![128; 64]; 2],
            dirt: Some((4, 4, vec![90; 64])),
        };
        let blob = palette::blob("surfaces/seed", &def, &textures);
        out.push(("tpal", "two".to_string(), blob));
        // A palette model's triangle, so the `tmdl` target reads `SURF`.
        out.push(("tmdl", "surf".to_string(), surf_triangle()));
        // A decal over a marched wall's, for `UV2 `.
        out.push(("tmdl", "second_uvs".to_string(), second_uvs_triangle()));
    }
    // A sprite as its BC blocks alone (issue #309), which only a package's bake
    // writes: the PC loader's kind byte, then a mipmapped `TBCS` file.
    {
        use trino_asset_pipeline::{BcFormat, texture::bc};
        use trino_core::{SpriteAlpha, mip::MipAlpha};
        let rgba: Vec<u8> = (0..16 * 16u32)
            .flat_map(|i| [(i * 3) as u8, i as u8, 90, if i % 4 < 2 { 0 } else { 255 }])
            .collect();
        // (And two data maps', issue #365: a height's and a normal map's.)
        for (name, format, mean, alpha) in [
            (
                "blocks",
                BcFormat::Bc3,
                MipAlpha::Opacity,
                SpriteAlpha::Cutout,
            ),
            (
                "height",
                BcFormat::Bc4,
                MipAlpha::Linear,
                SpriteAlpha::Opaque,
            ),
            (
                "normal",
                BcFormat::Bc5,
                MipAlpha::Normal,
                SpriteAlpha::Opaque,
            ),
        ] {
            let blocks = format.encode_chain(16, 16, &rgba, mean);
            let file = bc::BlockSprite {
                width: 16,
                height: 16,
                format,
                traits: bc::Traits {
                    chain: Some(mean),
                    alpha,
                },
                blocks: &blocks,
            }
            .write();
            out.push(("pc_asset", name.to_string(), [&[0], &file[..]].concat()));
        }
    }
    // The props section (issue #174), as the scene writer writes it: none,
    // one of every type, and lists (two nodes, a reference between them).
    {
        use trino_scene::props::{NodeProps, write_section};
        use trino_scene::{BlockRef, CurveProp, PropField, PropValue};
        let f = |key: &str, value: PropValue<u32>| PropField {
            key: key.to_string(),
            value,
        };
        let node = |node: u32, kind: &str, fields: Vec<PropField<u32>>| NodeProps {
            node,
            kind: kind.to_string(),
            enabled: kind != "off",
            fields,
        };
        // (`entity` is the block's entry in the section.)
        let to = |entity: u32| BlockRef { entity, nth: 0 };
        let curve = CurveProp {
            post: trino_scene::curve::WrapDef::Loop,
            keys: [(0.0, 1.0), (0.5, 0.25), (2.0, 0.0)]
                .map(|(time, value)| trino_scene::curve::KeyDef {
                    time,
                    value,
                    in_tangent: Default::default(),
                    out: Default::default(),
                })
                .to_vec(),
            ..CurveProp::default()
        };
        let sets: [(&str, Vec<NodeProps>); 5] = [
            (
                "types",
                vec![
                    node(
                        0,
                        "guard",
                        vec![
                            f("mode", PropValue::Enum(2)),
                            f("moods", PropValue::Enums(vec![1, 0])),
                            f("on", PropValue::Flags(vec![0, 31])),
                            f(
                                "eye",
                                PropValue::Struct(vec![
                                    f("range", PropValue::F32(2.5)),
                                    f("in", PropValue::Struct(vec![f("n", PropValue::I32(1))])),
                                ]),
                            ),
                            f(
                                "stops",
                                PropValue::Structs(vec![
                                    vec![
                                        f("at", PropValue::Vec3([1.0, 2.0, 3.0])),
                                        f("to", PropValue::Block(to(1))),
                                    ],
                                    Vec::new(),
                                    vec![f("at", PropValue::Vec3([0.0; 3]))],
                                ]),
                            ),
                            f("opens", PropValue::Block(to(1))),
                            f("shuts", PropValue::Blocks(vec![to(0), to(u32::MAX)])),
                            f("fade", PropValue::Curve(curve)),
                        ],
                    ),
                    node(1, "door", vec![f("unset", PropValue::Block(to(u32::MAX)))]),
                ],
            ),
            (
                "blocks",
                vec![
                    node(0, "door", vec![f("n", PropValue::I32(1))]),
                    node(0, "off", vec![f("n", PropValue::I32(2))]),
                    node(0, "door", vec![f("to", PropValue::Entity(1))]),
                    node(1, "door", Vec::new()),
                ],
            ),
            ("empty", Vec::new()),
            (
                "every-type",
                vec![node(
                    0,
                    "all",
                    vec![
                        f("i", PropValue::I32(-7)),
                        f("f", PropValue::F32(0.25)),
                        f("b", PropValue::Bool(true)),
                        f("t", PropValue::Text("hello".into())),
                        f("v2", PropValue::Vec2([1.0, -2.0])),
                        f("v3", PropValue::Vec3([1.0, 2.0, 3.0])),
                        f("c", PropValue::Color([255, 128, 0, 255])),
                        f("a", PropValue::Asset("models/boar".into())),
                        f("e", PropValue::Entity(1)),
                        f("unset", PropValue::Entity(u32::MAX)),
                    ],
                )],
            ),
            (
                "lists",
                vec![
                    node(
                        0,
                        "route",
                        vec![
                            f("is", PropValue::I32s(vec![1, 2, 3])),
                            f("fs", PropValue::F32s(vec![0.5, 1.5])),
                            f("bs", PropValue::Bools(vec![true, false])),
                            f("ts", PropValue::Texts(vec!["a".into(), "bc".into()])),
                            f("v2s", PropValue::Vec2s(vec![[0.0, 1.0], [2.0, 3.0]])),
                            f("v3s", PropValue::Vec3s(vec![[0.0, 1.0, 2.0]])),
                            f("cs", PropValue::Colors(vec![[1, 2, 3, 4]])),
                            f("as", PropValue::Assets(vec!["sounds/x".into()])),
                            f("es", PropValue::Entities(vec![1, u32::MAX, 0])),
                            f("none", PropValue::I32s(Vec::new())),
                        ],
                    ),
                    node(1, "mark", vec![f("n", PropValue::I32(2))]),
                ],
            ),
        ];
        for (name, nodes) in sets {
            if let Ok(bytes) = write_section(&nodes) {
                out.push(("props", name.to_string(), bytes));
            }
        }
    }
    // TFAC face rigs (issue #397): PC (poses + cells), Web (poses), console (cells).
    {
        use trino_scene::face::{FaceDef, FaceJoint, FaceModel, Parts, to_tfac};
        let def = FaceDef::from_ron(
            r#"(
                model: "models/hero",
                poses: {
                    "blink_l": { "face_lid_up_l": (turn: (38, 0, 0)) },
                    "blink_r": { "face_lid_up_r": (turn: (38, 0, 0)) },
                    "joy": { "face_lid_up_l": (turn: (18, 0, 0)), "face_jaw": (move: (0, -0.4, 0)) },
                    "a": { "face_jaw": (turn: (20, 0, 0)) },
                },
                gaze: (left: "leftEye", right: "rightEye", yaw: 28, pitch: 20, lids: 0.35, lid_up: ["face_lid_up_l", "face_lid_up_r"]),
                eyes: { "neutral": "sprites/e_n", "blink": "sprites/e_b", "joy": "sprites/e_j", "look_l": "sprites/e_l" },
                mouth: { "neutral": "sprites/m_n", "a": "sprites/m_a" },
                life: (blink: (2.0, 6.0), close: 0.07, open: 0.11, glance: (0.8, 3.0), glance_deg: 3.0),
                distance: 14.0,
            )"#,
        )
        .unwrap();
        let id = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, -1.5],
            [0.0, 0.0, 1.0, 0.0],
        ];
        let j = |name: &str, parent: Option<usize>| FaceJoint {
            name: name.into(),
            parent,
            inverse_bind: id,
        };
        let model = FaceModel {
            joints: vec![
                j("head", None),
                j("leftEye", Some(0)),
                j("rightEye", Some(0)),
                j("face_lid_up_l", Some(0)),
                j("face_lid_up_r", Some(0)),
                j("face_jaw", Some(0)),
            ],
            mirror_x: false,
        };
        let events = vec!["face:joy:0.7:0.2".to_string()];
        for (name, parts) in [
            (
                "pc",
                Parts {
                    poses: true,
                    cells: true,
                },
            ),
            (
                "web",
                Parts {
                    poses: true,
                    cells: false,
                },
            ),
            (
                "console",
                Parts {
                    poses: false,
                    cells: true,
                },
            ),
        ] {
            if let Ok(bytes) = to_tfac(&def, Some(&model), &events, parts) {
                out.push(("tfac", name.to_string(), bytes));
            }
        }
    }
    use trino_asset_pipeline::audio as a;
    let master = a::Master::new(
        16000,
        (0..1600).map(|i| ((i as f32) * 0.05).sin() * 0.5).collect(),
    );
    let settings = a::AudioSettings {
        codec: a::Codec::auto(trino_asset_pipeline::Platform::N3ds),
        auto: true,
        quality: 6.0,
        stereo: false,
        sample_rate: None,
        stream: false,
        looped: true,
        bus: trino_core::Bus::Sfx,
    };
    if let Ok(e) = a::encode(trino_asset_pipeline::Platform::N3ds, &settings, &master, 1)
        && let Some(blob) = e.blob
    {
        out.push(("t3au", "tone".to_string(), blob.clone()));
        out.push(("t3au_shim", "adpcm".to_string(), blob));
    }
    // The shim's other paths (issue #121): a streamed DSP-ADPCM sound over
    // three chunks (contexts), PCM16 whole and streamed.
    let long = a::Master::new(
        16000,
        (0..30000)
            .map(|i| ((i as f32) * 0.03).sin() * 0.4)
            .collect(),
    );
    let short = a::Master::new(
        8000,
        (0..600).map(|i| ((i as f32) * 0.2).sin() * 0.3).collect(),
    );
    for (name, codec, stream, m) in [
        ("adpcm-stream", a::Codec::DspAdpcm, true, &long),
        ("pcm", a::Codec::Pcm, false, &short),
        ("pcm-stream", a::Codec::Pcm, true, &short),
    ] {
        let s = a::AudioSettings {
            codec,
            auto: false,
            stream,
            looped: !stream,
            bus: trino_core::Bus::Music,
            ..settings
        };
        if let Ok(e) = a::encode(trino_asset_pipeline::Platform::N3ds, &s, m, 1)
            && let Some(blob) = e.blob
        {
            out.push(("t3au_shim", name.to_string(), blob));
        }
    }
    // A painted instance: two channels over a quad.
    {
        use trino_asset_pipeline::paint::{Channel, Paint, PaintMesh, Texel};
        let mesh = PaintMesh {
            positions: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 1.0],
            ],
            normals: vec![[0.0, 1.0, 0.0]; 4],
            indices: vec![0, 2, 1, 1, 2, 3],
        };
        let mut paint = Paint::new(&mesh);
        paint.channel_mut(Channel::Dirt)[0] = Texel {
            value: 200,
            cover: 255,
        };
        paint.channel_mut(Channel::Entry)[3] = Texel {
            value: 2,
            cover: 128,
        };
        out.push(("tpnt", "quad".to_string(), paint.write()));
        let mut surf = vec![trino_asset_pipeline::paint::PLAIN; 4];
        for (v, s) in surf.iter_mut().enumerate() {
            trino_asset_pipeline::paint::paint_over(s, &paint, v);
        }
        let mask = trino_asset_pipeline::paint::mask_blob(trino_core::ModelId(7), &surf);
        out.push(("tpnm", "quad".to_string(), mask));
    }
    // The PC's player files, as the runner writes them.
    use trino_platform_pc::{audio, input, system};
    let b = input::Bindings::default();
    out.push((
        "input_text",
        "default".to_string(),
        input::bindings_to_text(&b).into_bytes(),
    ));
    let all: [input::Bindings; trino_core::MAX_PLAYERS] =
        core::array::from_fn(|_| input::Bindings::default());
    out.push((
        "input_text",
        "players".to_string(),
        input::players_bindings_to_text(&all).into_bytes(),
    ));
    out.push((
        "display_text",
        "default".to_string(),
        system::display_settings_to_text(&trino_core::DisplaySettings::DEFAULT).into_bytes(),
    ));
    let access = system::access_settings_to_text(&trino_core::AccessSettings::DEFAULT);
    let mix = audio::settings_to_text(&trino_core::BusSettings::default());
    out.push(("settings_text", "access".to_string(), access.into_bytes()));
    out.push(("settings_text", "audio".to_string(), mix.into_bytes()));
    out.push((
        "settings_text",
        "quality".to_string(),
        b"render_scale=0.75\nmsaa=4\nframe_limit=60\nshadows=high\n".to_vec(),
    ));
    out.push((
        "services_text",
        "achievements".to_string(),
        b"# Trino achievements and stats (issue #61)\nunlocked=FIRST\nstat COINS=12\n".to_vec(),
    ));
    out.push((
        "services_text",
        "crash".to_string(),
        b"upload=yes\n".to_vec(),
    ));
    out.push((
        "services_text",
        "package".to_string(),
        b"name=castle64\ntitle=Castle 64\nversion=1.0.0\nassets=assets/pc\nprofile=native\n"
            .to_vec(),
    ));
    // The Web's pack, a base64 save and a pad id.
    use trino_platform_web::pack;
    let sprite = {
        let mut v = b"TSPR".to_vec();
        v.extend_from_slice(&2u32.to_le_bytes());
        v.extend_from_slice(&2u32.to_le_bytes());
        v.extend_from_slice(&[255u8; 16]);
        v
    };
    let tone: Vec<u8> = {
        let mut v = b"TS16".to_vec();
        v.extend_from_slice(&8000u32.to_le_bytes());
        v.extend_from_slice(&4u32.to_le_bytes());
        v.extend_from_slice(&[0, 0, 0xFF, 0x7F, 0, 0x80, 0, 0]);
        v
    };
    out.push((
        "tpak",
        "small".to_string(),
        pack::write(&[
            (pack::Kind::Sprite, 1, sprite.clone()),
            (pack::Kind::Sound, 2, tone.clone()),
        ]),
    ));
    out.push(("tpak", "sprite".to_string(), sprite));
    out.push((
        "tpak",
        "base64".to_string(),
        trino_platform_web::b64::encode(b"save bytes!").into_bytes(),
    ));
    out.push((
        "tpak",
        "pad".to_string(),
        b"045e-028e-Xbox 360 Controller".to_vec(),
    ));
    // The PC renderer (issue #121): `[op, len lo, len hi, payload]`
    // uploads, one frame. Ops: 0 RGBA8, 1 BC, 2 TMDL, 3 TFNT + text, 4 KTX2.
    let op = |op: u8, payload: &[u8]| {
        let mut v = vec![op];
        v.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        v.extend_from_slice(payload);
        v
    };
    let rgba: Vec<u8> = (0..8 * 8 * 4).map(|i| (i * 7 % 256) as u8).collect();
    let mut sprite = vec![8, 8, 0];
    sprite.extend_from_slice(&rgba);
    let mut bc = vec![0, 2, 2, 0];
    bc.extend((0..32u8).map(|i| i.wrapping_mul(37)));
    let mesh = {
        use trino_asset_pipeline::primitive::{Primitive, Shape};
        Primitive {
            shape: Shape::Box {
                size: [1.0, 0.5, 0.75],
            },
            color: [200, 120, 60, 255],
            ..Primitive::default()
        }
        .build()
        .encode()
        .unwrap_or_default()
    };
    let glyphs: Vec<trino_core::text::Glyph> = (b'A'..=b'D')
        .enumerate()
        .map(|(i, c)| trino_core::text::Glyph {
            codepoint: c as u32,
            x: i as u16 * 6,
            y: 0,
            w: 5,
            h: 7,
            x_offset: 0,
            advance: 6,
        })
        .collect();
    let tfnt = trino_asset_pipeline::font::encode_tfnt(8, 7, &glyphs);
    let mut font = vec![tfnt.len() as u8];
    font.extend_from_slice(&tfnt);
    font.extend_from_slice(b"ABCD DCBA");
    let ktx2 = |mode| {
        trino_asset_pipeline::texture::ktx2::encode(mode, 8, 8, &rgba)
            .map(|e| e.ktx2)
            .unwrap_or_default()
    };
    use trino_asset_pipeline::texture::ktx2::Ktx2Mode;
    let all: Vec<u8> = [
        op(0, &sprite),
        op(1, &bc),
        op(2, &mesh),
        op(3, &font),
        op(4, &ktx2(Ktx2Mode::Etc1s)),
    ]
    .concat();
    out.push(("pc_renderer", "all".to_string(), all));
    out.push(("pc_renderer", "mesh".to_string(), op(2, &mesh)));
    out.push((
        "pc_renderer",
        "uastc".to_string(),
        op(4, &ktx2(Ktx2Mode::Uastc)),
    ));
    out.push(("pc_renderer", "font".to_string(), op(3, &font)));
    out.push((
        "net",
        "lobby".to_string(),
        b"JOIN ABCD 2\nJOIN ABCD 2\nSIGNAL 1 hello\nLEAVE\nSTART 0 2 1.2.3.4:5 6.7.8.9:10\n"
            .to_vec(),
    ));
    // A Unity export (issue #172): a skinned triangle and a two-frame clip
    // as `.tuxb`, and a document in canonical JSON with every number shape.
    use trino_unity::tuxb::{self, Elem};
    let le = |v: &[f32]| -> Vec<u8> { v.iter().flat_map(|f| f.to_le_bytes()).collect() };
    let pos = le(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let weights = le(&[1.0, 0.0, 0.0, 0.0].repeat(3));
    let idx: Vec<u8> = [0u16, 2, 1].iter().flat_map(|i| i.to_le_bytes()).collect();
    out.push((
        "tuxb",
        "mesh".to_string(),
        tuxb::encode(
            tuxb::KIND_MESH,
            &[
                (b"POS ", Elem::F32, 3, 0, &pos),
                (b"IDX ", Elem::U16, 1, 0, &idx),
                (b"BIX ", Elem::U8, 4, 0, &[0u8; 12]),
                (b"BWT ", Elem::F32, 4, 0, &weights),
            ],
        ),
    ));
    let trs = le(&[0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0].repeat(2));
    out.push((
        "tuxb",
        "clip".to_string(),
        tuxb::encode(tuxb::KIND_CLIP, &[(b"TRS ", Elem::F32, 10, 0, &trs)]),
    ));
    out.push((
        "unity_json",
        "document".to_string(),
        concat!(
            "{\n  \"guid\": \"00000000000000000000000000000001\",\n",
            "  \"kind\": \"meshes\",\n  \"meshes\": [\n    {\n",
            "      \"bounds\": {\n        \"center\": [0, -0.4, 1E-05],\n",
            "        \"extents\": [0.3, 1.5E+20, \"Infinity\"]\n      },\n",
            "      \"data\": null,\n      \"file_id\": \"-4300000\",\n",
            "      \"name\": \"A/B \\\"\\u0001\\n caf\u{e9}\",\n",
            "      \"readable\": true\n    }\n  ],\n",
            "  \"path\": \"Assets/M.asset\"\n}\n"
        )
        .as_bytes()
        .to_vec(),
    ));
    out.push((
        "unity_check",
        "export".to_string(),
        unity_export_seed(false),
    ));
    out.push((
        "unity_check",
        "long-clip".to_string(),
        unity_export_seed(true),
    ));
    out
}

/// A small Unity export as one input of the `unity_check` target (issue
/// #172): a model with a two-joint rig and a sampled clip, a mesh, the
/// project settings and the manifest; it passes every group. With `huge` the
/// clip's `length` is absurd, which once overflowed the frame count.
#[cfg(feature = "host")]
pub fn unity_export_seed(huge: bool) -> Vec<u8> {
    use trino_unity::json;
    use trino_unity::tuxb::{self, Elem};

    let canon = |text: &str| json::to_canonical(&json::parse(text).expect("the seed's JSON"));
    let le = |v: &[f32]| -> Vec<u8> { v.iter().flat_map(|f| f.to_le_bytes()).collect() };
    let mesh = tuxb::encode(
        tuxb::KIND_MESH,
        &[
            (
                b"POS ",
                Elem::F32,
                3,
                0,
                &le(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
            ),
            (
                b"IDX ",
                Elem::U32,
                1,
                0,
                &[0u32, 1, 2]
                    .iter()
                    .flat_map(|i| i.to_le_bytes())
                    .collect::<Vec<u8>>(),
            ),
        ],
    );
    let rest = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    let frames: Vec<f32> = rest.iter().cycle().take(10 * 2 * 16).copied().collect();
    let clip = tuxb::encode(
        tuxb::KIND_CLIP,
        &[(b"TRS ", Elem::F32, 10, 0, &le(&frames))],
    );
    let (mesh_hash, clip_hash) = (
        trino_unity::sha256::bin_name(&mesh),
        trino_unity::sha256::bin_name(&clip),
    );

    let guid = |c: char| c.to_string().repeat(32);
    let (model_guid, mesh_guid) = (guid('4'), guid('2'));
    let model_file = format!("models/Rig.{model_guid}.json");
    let mesh_file = format!("meshes/Tri.{mesh_guid}.json");
    let bounds = r#"{"center": [0.5, 0.5, 0], "extents": [0.5, 0.5, 0]}"#;
    let object = |id: &str, name: &str, path: &str, parent: &str| {
        format!(
            r#"{{"id": "{id}", "name": "{name}", "path": "{path}", "parent": {parent},
               "local": {{"t": [0, 0, 0], "r": [0, 0, 0, 1], "s": [1, 1, 1]}},
               "world": [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0]}}"#
        )
    };
    let length = if huge { "1E+30" } else { "0.5" };
    let model = canon(&format!(
        r#"{{"kind": "models", "guid": "{model_guid}", "path": "Assets/Game/Rig.fbx",
            "importer": "ModelImporter", "main": "100",
            "model_import": {{"global_scale": 1, "file_scale": 1, "use_file_scale": true,
              "use_file_units": true, "bake_axis_conversion": false, "animation_type": "generic",
              "source_avatar": null, "import_blend_shapes": true, "import_animation": true,
              "weld_vertices": true, "optimize_bones": false, "mesh_compression": "off",
              "index_format": "auto", "normals": "import", "tangents": "calculate_mikk",
              "material_import_mode": "none", "max_bones_per_vertex": 4,
              "external_objects": []}},
            "objects": [{}, {}],
            "clips": [{{"file_id": "7400000", "name": "Walk", "length": {length},
              "frame_rate": 30, "loop": true, "loop_pose": false, "wrap_mode": "loop",
              "legacy": false, "human_motion": false, "has_root_curves": false,
              "has_motion_curves": false,
              "root": {{"keep_original_orientation": true, "keep_original_position_y": true,
                       "keep_original_position_xz": false, "loop_blend_orientation": false,
                       "loop_blend_position_y": false, "loop_blend_position_xz": false,
                       "height_from_feet": false, "mirror": false, "orientation_offset_y": 0,
                       "level": 0}},
              "average_speed": [0, 0, 0], "average_angular_speed": 0, "events": [], "curves": [],
              "samples": [{{"rig": {{"file_id": "100", "guid": "{model_guid}",
                                    "type": "UnityEngine.GameObject"}},
                           "joints": ["100", "101"], "frame_count": 16, "data": "{clip_hash}",
                           "missing_paths": []}}]}}]}}"#,
        object("100", "Rig", "Rig", "null"),
        object("101", "Joint", "Rig/Joint", "\"100\""),
    ));
    let meshes = canon(&format!(
        r#"{{"kind": "meshes", "guid": "{mesh_guid}", "path": "Assets/Game/Tri.asset",
            "importer": "NativeFormatImporter", "main": "4300000",
            "meshes": [{{"file_id": "4300000", "name": "Tri", "origin": "asset",
              "data": "{mesh_hash}", "vertex_count": 3, "index_count": 3,
              "source_index_format": 16, "bounds": {bounds},
              "submeshes": [{{"index_start": 0, "index_count": 3, "topology": "triangles",
                             "bounds": {bounds}}}],
              "bones_per_vertex": 0, "bind_pose_count": 0, "readable": true}}]}}"#
    ));
    let layers = (0..32)
        .map(|i| if i == 0 { "\"Default\"" } else { "\"\"" })
        .collect::<Vec<_>>()
        .join(", ");
    let project = canon(&format!(
        r#"{{"color_space": "linear", "render_pipeline": {{"name": "builtin", "asset": null}},
            "physics": {{"gravity": [0, -9.81, 0], "default_solver_iterations": 6,
              "default_contact_offset": 0.01, "bounce_threshold": 2, "sleep_threshold": 0.005,
              "queries_hit_triggers": true, "auto_sync_transforms": false,
              "simulation_mode": "fixed_update"}},
            "time": {{"fixed_timestep": 0.02, "maximum_allowed_timestep": 0.333333343,
                     "time_scale": 1}},
            "layers": [{layers}], "collision_matrix": [{matrix}], "tags": ["Untagged"],
            "sorting_layers": [{{"name": "Default", "unique_id": 0}}],
            "quality": {{"current": 0, "levels": []}}}}"#,
        matrix = vec!["4294967295"; 32].join(", ")
    ));
    let mut bins = [
        (&mesh_hash, "mesh", mesh.len()),
        (&clip_hash, "clip", clip.len()),
    ];
    bins.sort();
    let bin = |(hash, kind, bytes): &(&String, &str, usize)| {
        format!(r#"{{"hash": "{hash}", "kind": "{kind}", "bytes": {bytes}}}"#)
    };
    let manifest = canon(&format!(
        r#"{{"format": "trino-unity-export", "format_version": 2, "format_revision": 0,
            "exporter_version": "seed", "unity_version": "6000.3.24f1",
            "build_target": "StandaloneLinux64", "product_name": "Seed", "commit": null,
            "roots": ["Assets"], "scenes": [],
            "assets": [
              {{"guid": "{model_guid}", "path": "Assets/Game/Rig.fbx", "file": "{model_file}",
                "kind": "models", "main": "100", "main_type": "UnityEngine.GameObject"}},
              {{"guid": "{mesh_guid}", "path": "Assets/Game/Tri.asset", "file": "{mesh_file}",
                "kind": "meshes", "main": "4300000", "main_type": "UnityEngine.Mesh"}}],
            "external": [], "bins": [{}], "diagnostics": []}}"#,
        bins.iter().map(bin).collect::<Vec<_>>().join(","),
    ));
    let (mesh_bin, clip_bin) = (
        format!("bin/{mesh_hash}.tuxb"),
        format!("bin/{clip_hash}.tuxb"),
    );
    crate::host_targets::unity_archive(&[
        ("manifest.json", manifest.as_bytes()),
        ("project.json", project.as_bytes()),
        (&model_file, model.as_bytes()),
        (&mesh_file, meshes.as_bytes()),
        (&mesh_bin, &mesh),
        (&clip_bin, &clip),
    ])
}
