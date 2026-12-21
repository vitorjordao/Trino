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

/// Host-side writers: LZ4 blocks, a 3DS T3AU sound, lobby lines, a ggrs
/// message.
#[cfg(feature = "host")]
pub fn generated_host() -> Vec<(&'static str, String, Vec<u8>)> {
    let mut out = Vec::new();
    let text: Vec<u8> = b"the quick brown fox jumps over the lazy dog. ".repeat(20);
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
    // The props section (issue #174), as the scene writer writes it: none,
    // one of every type, and lists (two nodes, a reference between them).
    {
        use trino_scene::props::{NodeProps, write_section};
        use trino_scene::{PropField, PropValue};
        let f = |key: &str, value: PropValue<u32>| PropField {
            key: key.to_string(),
            value,
        };
        let node = |node: u32, kind: &str, fields: Vec<PropField<u32>>| NodeProps {
            node,
            kind: kind.to_string(),
            fields,
        };
        let sets: [(&str, Vec<NodeProps>); 3] = [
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
    use trino_asset_pipeline::audio as a;
    let master = a::Master {
        rate: 16000,
        samples: (0..1600).map(|i| ((i as f32) * 0.05).sin() * 0.5).collect(),
    };
    let settings = a::AudioSettings {
        codec: a::Codec::auto(trino_asset_pipeline::Platform::N3ds),
        auto: true,
        quality: 6.0,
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
    let long = a::Master {
        rate: 16000,
        samples: (0..30000)
            .map(|i| ((i as f32) * 0.03).sin() * 0.4)
            .collect(),
    };
    let short = a::Master {
        rate: 8000,
        samples: (0..600).map(|i| ((i as f32) * 0.2).sin() * 0.3).collect(),
    };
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
    out
}
