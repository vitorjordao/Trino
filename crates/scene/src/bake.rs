//! Scene → `TSCN` blob (format in `trino_core::scene`): the runtime-loaded
//! twin of [`crate::codegen`]. Same resolve, same node filter, same values —
//! a level baked as data and the same level exported as code draw and
//! collide identically (tested in `xtask/tests/showcase_render.rs`).

use trino_core::DrawFlags;
use trino_core::scene::{
    NODE_SURFACES_BYTES, TSCN_BASE_VERSION, TSCN_BLOCKS_VERSION, TSCN_CASCADES_TAG,
    TSCN_CASCADES_VERSION, TSCN_CELL_ENV_TAG, TSCN_CHUNKS_VERSION, TSCN_CUTOFF_VERSION,
    TSCN_DOORS_TAG, TSCN_ENV_BYTES, TSCN_ENV_CHUNKS_BYTES, TSCN_ENV_LIGHTS_BYTES,
    TSCN_ENV_PROPS_BYTES, TSCN_ENV_SETS_BYTES, TSCN_ENV_SURFACES_BYTES, TSCN_ENV_TABLES_BYTES,
    TSCN_ENV_WIND_AT, TSCN_FOLIAGE_VERSION, TSCN_HEADER, TSCN_LIGHTS_VERSION, TSCN_LIQUID_VERSION,
    TSCN_LODS_VERSION, TSCN_MAGIC, TSCN_MATERIAL_VERSION, TSCN_NODE_BYTES, TSCN_PAINT_VERSION,
    TSCN_PALETTE_VERSION, TSCN_PROPS_VERSION, TSCN_SURFACE_VERSION, TSCN_SURFACES_VERSION,
    TSCN_TABLES_VERSION, TSCN_TEXTURE_VERSION, TSCN_TOON_VERSION, TSCN_TYPES_VERSION, TSCN_VERSION,
    TSCN_WIND_VERSION, has_material, node_cutoff, node_liquid, node_surface, node_surfaces,
    node_surfaces_with_cutoff, node_surfaces_with_sets, node_toon,
};
use trino_core::{Color, Shading, Shape};

use crate::{Library, Resolved, Scene, Target, resolve_for};
use std::collections::BTreeMap;

fn f32s(out: &mut Vec<u8>, v: &[f32]) {
    for x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
}

fn rgba(out: &mut Vec<u8>, c: Color) {
    out.extend_from_slice(&[c.r, c.g, c.b, c.a]);
}

/// Bake `scene` (resolved against `lib`) into a TSCN blob for the PC.
/// Returns (blob, warnings).
pub fn to_tscn(scene: &Scene, lib: &Library) -> (Vec<u8>, Vec<String>) {
    to_tscn_for(scene, lib, Target::Pc)
}

/// The tables of a v22 blob, by tag ([`trino_core::scene::BakedScene::chunk`]).
/// The bake of a scene adds its own; another stage of a bake hands its ones to
/// [`to_tscn_of`].
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Chunks(BTreeMap<[u8; 4], Vec<u8>>);

impl Chunks {
    /// Add (or replace) the chunk `tag`. An empty one is no chunk.
    pub fn insert(&mut self, tag: [u8; 4], bytes: Vec<u8>) {
        if bytes.is_empty() {
            self.0.remove(&tag);
        } else {
            self.0.insert(tag, bytes);
        }
    }

    pub fn get(&self, tag: [u8; 4]) -> Option<&[u8]> {
        self.0.get(&tag).map(Vec::as_slice)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Every chunk, by tag.
    pub fn iter(&self) -> impl Iterator<Item = ([u8; 4], &[u8])> {
        self.0.iter().map(|(tag, bytes)| (*tag, bytes.as_slice()))
    }

    /// Append the chunks and then their directory to the data table; returns
    /// the directory's (offset, length).
    fn write(&self, data: &mut Vec<u8>) -> (u32, u32) {
        let mut directory = (self.0.len() as u32).to_le_bytes().to_vec();
        for (tag, bytes) in &self.0 {
            directory.extend_from_slice(tag);
            directory.extend_from_slice(&(data.len() as u32).to_le_bytes());
            directory.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            data.extend_from_slice(bytes);
        }
        let at = (data.len() as u32, directory.len() as u32);
        data.extend_from_slice(&directory);
        at
    }
}

impl FromIterator<([u8; 4], Vec<u8>)> for Chunks {
    fn from_iter<I: IntoIterator<Item = ([u8; 4], Vec<u8>)>>(all: I) -> Self {
        let mut chunks = Chunks::default();
        for (tag, bytes) in all {
            chunks.insert(tag, bytes);
        }
        chunks
    }
}

/// [`to_tscn`] with `target`'s platform variants applied — what the asset
/// bake of each platform writes.
pub fn to_tscn_for(scene: &Scene, lib: &Library, target: Target) -> (Vec<u8>, Vec<String>) {
    let resolved = resolve_for(scene, lib, 0.0, target);
    to_tscn_of(scene, &resolved, &Chunks::default())
}

/// The blob of a scene already resolved (`resolve_for`, at time 0, and changed
/// by its products, issue #381), with `chunks` beside the scene's own. Without
/// any the blob is the one it always was; with one it is a v22 blob.
pub fn to_tscn_of(scene: &Scene, resolved: &Resolved, chunks: &Chunks) -> (Vec<u8>, Vec<String>) {
    let items: Vec<_> = resolved.items.iter().filter(|i| i.exported()).collect();

    // The props section (v11, issue #174): written only for a scene that
    // has props, which is then a v11 blob. The writer picks the lowest
    // version that holds the scene (`trino_core::scene::TSCN_VERSION`'s
    // table, ADR 0053): without turned boxes and props the blob is the v9
    // one it always was, byte for byte.
    let mut warnings = resolved.warnings.clone();
    let props = match crate::props::write_section(&resolved.props) {
        Ok(bytes) if !resolved.props.is_empty() => Some(bytes),
        Ok(_) => None,
        Err(e) => {
            if !warnings.contains(&e) {
                warnings.push(e);
            }
            None
        }
    };

    // Several blocks on a node, or a disabled one (v17, issue #325, ADR 0097).
    let blocks = props.is_some() && crate::props::needs_blocks(&resolved.props);
    // A field of a type from `Enum` up (v18, issue #326, ADR 0098).
    let types = props.is_some() && crate::props::needs_types(&resolved.props);

    // The surfaces section (v12, issue #177, ADR 0059): one surface per
    // submesh for the nodes that draw a model under `materials`. Written
    // only when some node has them, which makes the blob a v12 one.
    // The surfaces with maps those name are a table of their own (v23, issue
    // #365, ADR 0121).
    let set_table = surface_table(&items);
    let surfaces = surfaces_section(&items, &set_table);
    let sets = table_section(&set_table, trino_core::Surface::pack);

    // An emissive strength or a metal (v13, issue #186, ADR 0065) sits in
    // bytes an older reader takes for something else: the version keeps it
    // from reading them.
    let material = items.iter().any(|it| {
        has_material(it.params.emissive_strength, it.params.metal)
            || it
                .surfaces
                .iter()
                .any(|s| has_material(s.emissive_strength, s.metal))
    });
    // So does a decal, a clamped or a scrolling texture (v14, ADR 0066).
    let texture = items.iter().any(|it| {
        it.params.flags.material() != DrawFlags::NONE
            || scroll_of(&it.params).is_some()
            || it
                .surfaces
                .iter()
                .any(|s| s.flags.material() != DrawFlags::NONE)
    });
    // The lights section (v16, issue #176, ADR 0088).
    let lit = scene_lights(&items);
    let lights = lights_section(&lit);
    // The effects and the cameras (v19, issue #339, ADR 0107).
    let effects = table_section(&scene_effects(&items), trino_core::SceneEffect::to_bytes);
    let cameras = table_section(&scene_cameras(&items), trino_core::SceneCamera::to_bytes);
    let tables = effects.is_some() || cameras.is_some();
    // A liquid (v15, issue #259, ADR 0073), an alpha cutoff (v20, issue #398,
    // ADR 0085 §6) or a toon surface (v21, issue #400, ADR 0115) is a block of
    // the surfaces section that an older reader would call damaged.
    let cutoff = items.iter().any(|it| has_cutoff(it));
    let liquid = items.iter().any(|it| has_liquid(it));
    let toon = items.iter().any(|it| has_toon(it));
    // The doors and the cells' environments are chunks.
    let mut chunks = chunks.clone();
    let mut doors = Vec::new();
    for d in exported_doors(resolved) {
        doors.extend_from_slice(&(d.item.min(u16::MAX as u32) as u16).to_le_bytes());
        let quarters = (d.preload * 4.0).ceil().clamp(0.0, 255.0) as u8;
        let tenths = (d.limit * 10.0).round().clamp(0.0, 255.0) as u8;
        doors.extend_from_slice(&[d.portal, quarters, tenths, 0, 0, 0]);
    }
    chunks.insert(TSCN_DOORS_TAG, doors);
    let mut envs = Vec::new();
    for (cell, e) in resolved.cell_envs.iter().enumerate() {
        let Some(e) = e else { continue };
        envs.extend_from_slice(&[cell as u8, u8::from(e.fog.enabled()), 0, 0]);
        f32s(&mut envs, &[e.ambient]);
        rgba(&mut envs, e.ambient_color);
        f32s(&mut envs, &[e.fog.near, e.fog.far]);
        rgba(&mut envs, e.fog.color);
        f32s(&mut envs, &[e.exposure]);
    }
    chunks.insert(TSCN_CELL_ENV_TAG, envs);
    // The sun's cascades (v28, issue #379, ADR 0135), only for a scene that
    // asks for them.
    let shadows = scene.environment.core_shadows();
    let cascades = shadows.filter(|s| s.cascades != 1);
    if let Some(s) = &cascades {
        let mut casc = vec![s.cascades, 0, 0, 0];
        f32s(&mut casc, &[s.cascade_split]);
        chunks.insert(TSCN_CASCADES_TAG, casc);
    }
    // A chunk, or a volume with flags, makes the blob a v22 one.
    let flagged = items
        .iter()
        .any(|it| it.vis.is_some_and(|v| v.flags().0 != 0));
    // The levels of `lod: Auto` (v27, issue #376, ADR 0132) are in the LOD
    // records: the version alone says they are read another way.
    let lods = items.iter().flat_map(|it| &it.lod).any(|l| l.reach > 0.0);
    // A chunk (v22) sits behind every pointer the layouts before it have.
    let chunked = flagged || !chunks.is_empty();
    // Painted masks (v25) are a chunk, behind v23's environment.
    let painted = chunks.get(*b"PNTM").is_some();
    // The last two sit in v12's layout, and v16's holds it.
    let v12 = chunked
        || surfaces.is_some()
        || material
        || texture
        || lights.is_some()
        || blocks
        || types
        || tables
        || cutoff
        || toon
        || sets.is_some()
        || lods
        || scene.environment.wind.is_some();

    let mut out = Vec::new();
    out.extend_from_slice(TSCN_MAGIC);
    // The version is patched at the end, once the physics section says
    // whether a box is turned.
    out.extend_from_slice(&TSCN_BASE_VERSION.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(items.len() as u32).to_le_bytes());

    let env = &scene.environment;
    let cam = env.core_camera();
    let light = env.core_light();
    out.extend_from_slice(&[env.clear[0], env.clear[1], env.clear[2], 0]);
    f32s(
        &mut out,
        &[
            cam.eye.x,
            cam.eye.y,
            cam.eye.z,
            cam.target.x,
            cam.target.y,
            cam.target.z,
            cam.fov_y,
        ],
    );
    f32s(
        &mut out,
        &[light.dir.x, light.dir.y, light.dir.z, light.ambient],
    );
    rgba(&mut out, light.color);
    rgba(&mut out, light.ambient_color);
    rgba(&mut out, light.fog.color);
    f32s(&mut out, &[light.fog.near, light.fog.far]);
    let s = shadows.unwrap_or(trino_core::ShadowSettings::DEFAULT);
    out.extend_from_slice(&[shadows.is_some() as u8, s.tier_max as u8]);
    out.extend_from_slice(&s.map_size.to_le_bytes());
    f32s(&mut out, &[s.distance]);
    out.extend_from_slice(&[s.softness, 0, 0, 0]);
    rgba(&mut out, s.color);
    // The physics section's (offset, length), patched at the end (v9+).
    let physics_at = out.len();
    out.extend_from_slice(&[0; 8]);
    debug_assert_eq!(out.len(), TSCN_HEADER + TSCN_ENV_BYTES);
    // The props section's (offset, length), patched at the end (v11).
    let props_at = out.len();
    if props.is_some() || v12 {
        out.extend_from_slice(&[0; TSCN_ENV_PROPS_BYTES]);
    }
    // The surfaces section's (v12); from v12 on a blob has both pointers.
    let surfaces_at = out.len();
    if v12 {
        out.extend_from_slice(&[0; TSCN_ENV_SURFACES_BYTES]);
    }
    let lights_at = out.len();
    // (v25 to v27 have v23's pointers, at length 0 without a set; v23 has
    // v22's, at length 0 without a chunk.)
    // Plants (v26) sit on v23's layout too.
    let plants = chunks.get(trino_core::foliage::FOLI_TAG).is_some();
    let wind = env.core_wind();
    let v23 = sets.is_some() || painted || lods || plants || cascades.is_some() || wind.is_some();
    let v22 = chunked || v23;
    let v19 = tables || cutoff || toon || v22;
    if lights.is_some() || blocks || types || v19 {
        out.extend_from_slice(&[0; TSCN_ENV_LIGHTS_BYTES]);
    }
    let tables_at = out.len();
    if v19 {
        out.extend_from_slice(&[0; TSCN_ENV_TABLES_BYTES]);
    }
    let chunks_at = out.len();
    if v22 {
        out.extend_from_slice(&[0; TSCN_ENV_CHUNKS_BYTES]);
    }
    let sets_at = out.len();
    if v23 {
        out.extend_from_slice(&[0; TSCN_ENV_SETS_BYTES]);
    }
    // The wind (v29), behind everything before it.
    if let Some(w) = wind {
        debug_assert_eq!(out.len(), TSCN_HEADER + TSCN_ENV_WIND_AT);
        let (x, y) = (w.direction.x, w.direction.y);
        let len = trino_core::math3d::sqrt(x * x + y * y);
        let axis = |v: f32| (v / len.max(1e-6) * 32767.0).round() as i16;
        out.extend_from_slice(&axis(w.direction.x).to_le_bytes());
        out.extend_from_slice(&axis(w.direction.y).to_le_bytes());
        f32s(&mut out, &[w.strength, w.gust]);
    }

    let mut strings = Vec::new();
    fn intern(strings: &mut Vec<u8>, s: &str) -> (u32, u32) {
        let at = strings.len() as u32;
        strings.extend_from_slice(s.as_bytes());
        (at, s.len() as u32)
    }
    // The node a light is on says which one it is.
    let mut next_light = 0;
    for (node, item) in items.iter().enumerate() {
        let start = out.len();
        let (no, nl) = intern(&mut strings, &item.name);
        let (to, tl) = intern(&mut strings, &item.tags.join("\n"));
        for v in [no, nl, to, tl] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for row in &item.matrix.m {
            f32s(&mut out, row);
        }
        let p = &item.params;
        // Same rule as codegen: the owner's clip speed.
        let speed = scene
            .get(&item.owner)
            .and_then(|e| e.model.as_ref())
            .and_then(|m| m.anim.as_ref())
            .map_or(1.0, |a| a.speed);
        let mut flags = 0u32;
        if item.model.is_some() {
            flags |= 1;
        }
        if p.anim.is_some() {
            flags |= 2;
        }
        if p.double_sided {
            flags |= 4;
        }
        if p.texture.is_some() {
            flags |= 8;
        }
        if item.sound.is_some() {
            flags |= 16;
        }
        if p.water.is_some() {
            flags |= 64;
        }
        if p.detail.is_some() {
            flags |= 32;
        }
        if item.glow.is_some() {
            flags |= 128;
        }
        flags |= match p.shading {
            Shading::Gouraud => 0,
            Shading::Flat => 1,
            Shading::Unlit => 2,
        } << 8;
        let (shape_bits, abc) = match item.collider.map(|c| c.shape) {
            Some(Shape::Box { half }) => (1, [half.x, half.y, half.z]),
            Some(Shape::Sphere { radius }) => (2, [radius, 0.0, 0.0]),
            Some(Shape::Capsule { radius, height }) => (3, [radius, height, 0.0]),
            Some(Shape::Ramp { half, .. }) => (4, [half.x, half.y, half.z]),
            Some(Shape::Mesh { half, .. }) => (5, [half.x, half.y, half.z]),
            None => (0, [0.0; 3]),
        };
        flags |= shape_bits << 12;
        if item.collider.is_some_and(|c| c.trigger) {
            flags |= 1 << 15;
        }
        if item.character.is_some() {
            flags |= 1 << 16;
        }
        if item.outline.is_some() {
            flags |= 1 << 17;
        }
        if p.palette.is_some() {
            flags |= 1 << 18;
        }
        // The texture's marks and scroll (issue #186): water has neither.
        flags |= (p.flags.0 as u32 & 3) << 10;
        // The marks past those two (issue #373): a projected decal's blend
        // and order, and an entity's `unshadowed` (bit 20). 0 in a node
        // with none.
        flags |= (p.flags.0 as u32 >> 2) << 20;
        let scroll = scroll_of(p);
        if scroll.is_some() {
            flags |= 1 << 19;
        }
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&item.model.as_ref().map_or(0, |(id, _)| id.0).to_le_bytes());
        rgba(&mut out, p.tint);
        rgba(&mut out, p.emissive);
        out.extend_from_slice(&p.anim.map_or(0, |a| a.clip.0).to_le_bytes());
        f32s(&mut out, &[if p.anim.is_some() { speed } else { 0.0 }]);
        f32s(&mut out, &abc);
        let off = item.collider.map_or(trino_core::Vec3::ZERO, |c| c.offset);
        f32s(&mut out, &[off.x, off.y, off.z]);
        out.extend_from_slice(&p.texture.map_or(0, |t| t.0).to_le_bytes());
        // LOD records live in the data table (4-aligned offsets are not
        // required: readers decode bytes, never cast).
        let lod_at = strings.len() as u32;
        for l in &item.lod {
            // (The sign says that `lod: Auto` worked it out: `Lods::reach`.)
            let auto = l.reach > 0.0;
            let distance = if auto { -l.distance } else { l.distance };
            strings.extend_from_slice(&distance.to_le_bytes());
            let (model, imp) = match &l.draw {
                crate::LodDraw::Model(id, _) => (id.0, None),
                crate::LodDraw::Impostor(_, imp) => (0, Some(*imp)),
                crate::LodDraw::Cull => (0, None),
            };
            strings.extend_from_slice(&model.to_le_bytes());
            match imp {
                Some(i) => {
                    strings.extend_from_slice(&i.sprite.0.to_le_bytes());
                    strings.extend_from_slice(&[i.views, i.cols]);
                    strings.extend_from_slice(&i.tile.to_le_bytes());
                    f32s(&mut strings, &[i.size, i.center.x, i.center.y, i.center.z]);
                }
                None => {
                    let mut rest = [0; trino_core::scene::LOD_RECORD_BYTES - 8];
                    if auto {
                        rest[8..12].copy_from_slice(&l.reach.to_le_bytes());
                    }
                    strings.extend_from_slice(&rest);
                }
            }
        }
        out.extend_from_slice(&lod_at.to_le_bytes());
        out.extend_from_slice(&(item.lod.len() as u32).to_le_bytes());
        let snd = item.sound;
        out.extend_from_slice(&snd.map_or(0, |s| s.sound.0).to_le_bytes());
        f32s(
            &mut out,
            &[snd.map_or(0.0, |s| s.radius), snd.map_or(0.0, |s| s.volume)],
        );
        let (kind, a, b, half) = match item.vis {
            Some(v) => {
                let (a, b) = v.ends().unwrap_or((0, 0));
                let kind = if v.is_cell() { 1u8 } else { 2 };
                (kind | v.flags().0 << 4, a, b, v.half())
            }
            None => (0, 0, 0, trino_core::Vec3::ZERO),
        };
        out.extend_from_slice(&[item.cell, kind, a, b]);
        f32s(&mut out, &[half.x, half.y, half.z]);
        let filter = match p.filter {
            trino_core::TexFilter::Default => 0u8,
            trino_core::TexFilter::Point => 1,
            trino_core::TexFilter::Bilinear => 2,
        };
        let blend = (p.blend == trino_core::Blend::Add) as u8;
        out.extend_from_slice(&[p.gloss, filter, p.detail.map_or(0, |d| d.scale_log2), blend]);
        out.extend_from_slice(&p.detail.map_or(0, |d| d.sprite.0).to_le_bytes());
        let w = p.water.unwrap_or(trino_core::Water::DEFAULT);
        match scroll {
            Some([u, v]) => {
                out.extend_from_slice(&u.to_le_bytes());
                out.extend_from_slice(&v.to_le_bytes());
            }
            None => out.extend_from_slice(&w.flow_speed.x.to_le_bytes()),
        }
        for v in [
            w.flow_speed.y,
            w.detail_flow.x,
            w.detail_flow.y,
            w.wave_amplitude,
            w.wave_frequency,
            w.ripple_responsiveness,
        ] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let (cast, radius) = match p.shadow {
            trino_core::ShadowCast::None => (0u8, 0.0),
            trino_core::ShadowCast::Blob { radius } => (1, radius),
            trino_core::ShadowCast::Mesh => (2, 0.0),
            trino_core::ShadowCast::Auto { blob_radius } => (3, blob_radius),
        };
        out.extend_from_slice(&[
            cast,
            item.receiver.is_some() as u8,
            trino_core::scene::strength_code(p.emissive_strength),
            p.metal,
        ]);
        let r = item.receiver.unwrap_or(trino_core::ShadowPlane::horizontal(
            trino_core::Vec3::ZERO,
            0.0,
            0.0,
        ));
        f32s(
            &mut out,
            &[radius, r.point.x, r.point.y, r.point.z, r.half.x, r.half.y],
        );
        // Glow (v6, issue #64): the halo the consoles draw for bloom.
        let g = item
            .glow
            .unwrap_or(trino_core::Glow::new(0.0, trino_core::Color::WHITE));
        out.extend_from_slice(&g.sprite.0.to_le_bytes());
        f32s(&mut out, &[g.radius]);
        out.extend_from_slice(&[g.color.r, g.color.g, g.color.b, g.color.a]);
        let mode = (g.mode == trino_core::GlowMode::Always) as u8;
        out.extend_from_slice(&[mode, 0]);
        let carries = lit.get(next_light).is_some_and(|l| l.node == node as u32);
        next_light += carries as usize;
        let word = if carries { next_light as u16 } else { 0 };
        out.extend_from_slice(&word.to_le_bytes());
        // Physics (v7, issue #66): layer, one-way, ramp, mesh, character.
        let c = item.collider;
        out.extend_from_slice(
            &c.map_or(trino_core::physics::LAYER_DEFAULT, |c| c.layer)
                .to_le_bytes(),
        );
        let (dir, mesh) = match c.map(|c| c.shape) {
            Some(Shape::Ramp { dir, .. }) => (dir.code(), 0),
            Some(Shape::Mesh { mesh, .. }) => (0, mesh),
            _ => (0, 0),
        };
        out.extend_from_slice(&[c.is_some_and(|c| c.one_way) as u8, dir]);
        out.extend_from_slice(&mesh.to_le_bytes());
        let ch = item.character.unwrap_or(trino_core::physics::Character {
            radius: 0.0,
            height: 0.0,
            max_slope_deg: 0.0,
            step_height: 0.0,
        });
        f32s(
            &mut out,
            &[ch.radius, ch.height, ch.max_slope_deg, ch.step_height],
        );
        // Accessibility (v8, issue #96): semantic slots, the palette
        // (their base colors), the high-contrast outline.
        for id in item.semantic {
            out.extend_from_slice(&id.to_le_bytes());
        }
        for c in p.palette.unwrap_or([trino_core::Color::WHITE; 4]) {
            rgba(&mut out, c);
        }
        let o = item.outline.unwrap_or(trino_core::scene::NodeOutline {
            color: trino_core::Color::BLACK,
            center: trino_core::Vec3::ZERO,
            radius: 0.0,
            pixels: 0.0,
        });
        rgba(&mut out, o.color);
        f32s(
            &mut out,
            &[o.center.x, o.center.y, o.center.z, o.radius, o.pixels],
        );
        debug_assert_eq!(out.len() - start, TSCN_NODE_BYTES);
    }
    // Physics (v9, issue #115; v10 adds the turned boxes, #181): every cell's solids, triggers and mesh
    // colliders, gridded by the core's own code (what a v8 load did).
    let nodes: Vec<_> = items
        .iter()
        .map(|it| it.collider.map(|c| (it.cell, c, it.matrix)))
        .collect();
    let mut version = TSCN_BASE_VERSION;
    if let Some(section) = physics_section(&nodes) {
        // A section that turns a box is v10's; a v9 one has none. One this
        // writer cannot read back is a bug, never a silent v9.
        match trino_core::physics::BakedPhysics::parse(&section) {
            Ok(p) if p.yawed() > 0 => version = TSCN_VERSION,
            Ok(_) => {}
            Err(e) => warnings.push(format!(
                "the physics section this bake wrote does not parse back ({e:?}): \
                 the scene cannot say its TSCN version"
            )),
        }
        let at = strings.len() as u32;
        strings.extend_from_slice(&section);
        out[physics_at..physics_at + 4].copy_from_slice(&at.to_le_bytes());
        out[physics_at + 4..physics_at + 8].copy_from_slice(&(section.len() as u32).to_le_bytes());
    }
    if let Some(section) = &props {
        version = TSCN_PROPS_VERSION;
        let at = strings.len() as u32;
        strings.extend_from_slice(section);
        out[props_at..props_at + 4].copy_from_slice(&at.to_le_bytes());
        out[props_at + 4..props_at + 8].copy_from_slice(&(section.len() as u32).to_le_bytes());
    }
    if let Some(section) = &surfaces {
        version = TSCN_SURFACES_VERSION;
        let at = strings.len() as u32;
        strings.extend_from_slice(section);
        out[surfaces_at..surfaces_at + 4].copy_from_slice(&at.to_le_bytes());
        out[surfaces_at + 4..surfaces_at + 8]
            .copy_from_slice(&(section.len() as u32).to_le_bytes());
    }
    if material {
        version = TSCN_MATERIAL_VERSION;
    }
    if texture {
        version = TSCN_TEXTURE_VERSION;
    }
    if liquid {
        version = TSCN_LIQUID_VERSION;
    }
    if let Some(section) = &lights {
        version = TSCN_LIGHTS_VERSION;
        let at = strings.len() as u32;
        strings.extend_from_slice(section);
        out[lights_at..lights_at + 4].copy_from_slice(&at.to_le_bytes());
        out[lights_at + 4..lights_at + 8].copy_from_slice(&(section.len() as u32).to_le_bytes());
    }
    if blocks {
        version = TSCN_BLOCKS_VERSION;
    }
    if types {
        version = TSCN_TYPES_VERSION;
    }
    if tables {
        version = TSCN_TABLES_VERSION;
        for (section, to) in [(&effects, tables_at), (&cameras, tables_at + 8)] {
            let Some(section) = section else { continue };
            let at = strings.len() as u32;
            strings.extend_from_slice(section);
            out[to..to + 4].copy_from_slice(&at.to_le_bytes());
            out[to + 4..to + 8].copy_from_slice(&(section.len() as u32).to_le_bytes());
        }
    }
    if cutoff {
        version = TSCN_CUTOFF_VERSION;
    }
    if toon {
        version = TSCN_TOON_VERSION;
    }
    if chunked {
        version = TSCN_CHUNKS_VERSION;
        let (at, len) = chunks.write(&mut strings);
        out[chunks_at..chunks_at + 4].copy_from_slice(&at.to_le_bytes());
        out[chunks_at + 4..chunks_at + 8].copy_from_slice(&len.to_le_bytes());
    }
    if let Some(section) = &sets {
        version = match set_table
            .iter()
            .any(trino_core::Surface::needs_palette_version)
        {
            true => TSCN_PALETTE_VERSION,
            false => TSCN_SURFACE_VERSION,
        };
        let at = strings.len() as u32;
        strings.extend_from_slice(section);
        out[sets_at..sets_at + 4].copy_from_slice(&at.to_le_bytes());
        out[sets_at + 4..sets_at + 8].copy_from_slice(&(section.len() as u32).to_le_bytes());
    }
    if painted {
        version = TSCN_PAINT_VERSION;
    }
    // Plants (v26): v23's layout, and the `FOLI` chunk names their blobs.
    if plants {
        version = TSCN_FOLIAGE_VERSION;
    }
    if lods {
        version = TSCN_LODS_VERSION;
    }
    if cascades.is_some() {
        version = TSCN_CASCADES_VERSION;
    }
    // The last: a v29 blob may hold everything before it (a `CASC` chunk too).
    if wind.is_some() {
        version = TSCN_WIND_VERSION;
    }
    out[4..6].copy_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&strings);
    (out, warnings)
}

/// The doors, `item` counted among the exported items (the blob's nodes).
pub(crate) fn exported_doors(resolved: &Resolved) -> Vec<trino_core::DoorDef> {
    resolved
        .doors
        .iter()
        .map(|d| {
            let before = resolved.items[..d.item as usize].iter();
            trino_core::DoorDef {
                item: before.filter(|i| i.exported()).count() as u32,
                ..*d
            }
        })
        .collect()
}

/// The texture scroll a node stores (water has its own flow, in the same
/// bytes).
fn scroll_of(p: &trino_core::ModelParams) -> Option<[i16; 2]> {
    (p.water.is_none() && !p.uv_scroll.is_none()).then_some(p.uv_scroll.0)
}

/// Whether the node is written as a stylized liquid.
fn has_liquid(it: &crate::DrawItem) -> bool {
    it.model.is_some() && it.liquid.is_some()
}

/// Whether the node is written with a stylized toon surface (ADR 0115).
fn has_toon(it: &crate::DrawItem) -> bool {
    it.model.is_some() && it.liquid.is_none() && it.toon.is_some()
}

/// Whether the node carries a material alpha cutoff (ADR 0085 §6).
fn has_cutoff(it: &crate::DrawItem) -> bool {
    it.model.is_some() && it.alpha_cutoff.is_some() && it.liquid.is_none()
}

/// The surfaces with maps the exported `items` are drawn with (issue #365, ADR
/// 0121), each once, in the order they are first named: by node, then by
/// submesh. A submesh's holds its detail layer too: its record has room for one
/// of the two.
pub(crate) fn surface_table(items: &[&crate::DrawItem]) -> Vec<trino_core::Surface> {
    let mut out = Vec::new();
    for it in items.iter().filter(|it| it.model.is_some()) {
        let each = (0..it.sets.len()).filter_map(|i| submesh_set(it, i));
        for s in it.surface.into_iter().chain(each) {
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

/// Submesh `i`'s surface with maps as the table holds it.
fn submesh_set(it: &crate::DrawItem, i: usize) -> Option<trino_core::Surface> {
    Some(trino_core::Surface {
        detail: it.surfaces.get(i)?.detail,
        ..it.sets.get(i).copied()??
    })
}

/// 1 + the place of a surface in `table`, 0 for none.
fn name_of(table: &[trino_core::Surface], set: Option<trino_core::Surface>) -> u16 {
    let place = set.and_then(|s| table.iter().position(|t| *t == s));
    place.map_or(0, |i| u16::try_from(i + 1).unwrap_or(0))
}

/// What the node's submeshes name in `table`, `None` when it names nothing.
pub(crate) fn submesh_names(
    it: &crate::DrawItem,
    table: &[trino_core::Surface],
) -> Option<Vec<u16>> {
    let names: Vec<u16> = (0..it.surfaces.len())
        .map(|i| name_of(table, submesh_set(it, i)))
        .collect();
    names.iter().any(|n| *n != 0).then_some(names)
}

/// What the node's whole model names in `table`.
pub(crate) fn whole_name(it: &crate::DrawItem, table: &[trino_core::Surface]) -> Option<u16> {
    Some(name_of(table, it.surface)).filter(|n| *n != 0)
}

/// The lights of the exported `items`, each with its node.
pub(crate) fn scene_lights(items: &[&crate::DrawItem]) -> Vec<trino_core::SceneLight> {
    let lit = items.iter().enumerate();
    lit.filter_map(|(i, it)| {
        Some(trino_core::SceneLight {
            node: i as u32,
            ..it.light?
        })
    })
    .take(trino_core::scene_light::MAX_SCENE_LIGHTS)
    .collect()
}

/// The particle effects of the exported `items`, each with its node.
pub(crate) fn scene_effects(items: &[&crate::DrawItem]) -> Vec<trino_core::SceneEffect> {
    let all = items.iter().enumerate();
    all.filter_map(|(i, it)| Some(it.particles.as_ref()?.core(i as u32)))
        .collect()
}

/// The cameras of the exported `items`, each with its node.
pub(crate) fn scene_cameras(items: &[&crate::DrawItem]) -> Vec<trino_core::SceneCamera> {
    let all = items.iter().enumerate();
    all.filter_map(|(i, it)| {
        Some(trino_core::SceneCamera {
            node: i as u32,
            ..it.camera?
        })
    })
    .collect()
}

/// A section of the v19 tables (`u32 count`, then the records), or `None`
/// without any.
fn table_section<T, const B: usize>(records: &[T], bytes: fn(&T) -> [u8; B]) -> Option<Vec<u8>> {
    if records.is_empty() {
        return None;
    }
    let mut out = (records.len() as u32).to_le_bytes().to_vec();
    out.extend(records.iter().flat_map(bytes));
    Some(out)
}

/// The lights section (`u32 count`, then the records), or `None` without
/// one.
fn lights_section(lights: &[trino_core::SceneLight]) -> Option<Vec<u8>> {
    if lights.is_empty() {
        return None;
    }
    let mut out = (lights.len() as u32).to_le_bytes().to_vec();
    for l in lights {
        out.extend_from_slice(&l.to_bytes());
    }
    Some(out)
}

/// The surfaces section of the exported `items` (`u32 count`, the nodes'
/// indices, then a block per node), or `None` when no node has surfaces.
fn surfaces_section(items: &[&crate::DrawItem], table: &[trino_core::Surface]) -> Option<Vec<u8>> {
    let with: Vec<(usize, &crate::DrawItem)> = items
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            has_liquid(it)
                || has_toon(it)
                || has_cutoff(it)
                || (it.model.is_some() && it.surface.is_some())
                || (it.model.is_some() && !it.surfaces.is_empty())
        })
        .map(|(i, it)| (i, *it))
        .collect();
    if with.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(4 + with.len() * (4 + NODE_SURFACES_BYTES));
    out.extend_from_slice(&(with.len() as u32).to_le_bytes());
    for (i, _) in &with {
        out.extend_from_slice(&(*i as u32).to_le_bytes());
    }
    for (_, it) in &with {
        out.extend_from_slice(&node_block(it, table));
    }
    Some(out)
}

/// The block of a node that has one.
pub(crate) fn node_block(
    it: &crate::DrawItem,
    table: &[trino_core::Surface],
) -> [u8; NODE_SURFACES_BYTES] {
    match (&it.liquid, &it.toon, it.alpha_cutoff) {
        (Some(l), ..) => return node_liquid(l),
        (None, Some(t), cutoff) => return node_toon(t, cutoff),
        _ => {}
    }
    if let Some(name) = whole_name(it, table) {
        return node_surface(name, it.alpha_cutoff);
    }
    let plain = match it.alpha_cutoff {
        Some(c) if it.surfaces.is_empty() => return node_cutoff(c),
        Some(c) => node_surfaces_with_cutoff(&it.surfaces, c),
        None => node_surfaces(&it.surfaces),
    };
    match submesh_names(it, table) {
        Some(names) => {
            let mut b = node_surfaces_with_sets(&it.surfaces, &names);
            b[..4].copy_from_slice(&plain[..4]);
            b
        }
        None => plain,
    }
}

/// The physics section of the nodes (per node: its cell, collider and
/// matrix, `None` without a collider), or `None` without colliders (or when
/// a cell's grid can't fit; the scene then grids at load).
pub fn physics_section(
    nodes: &[Option<(u8, trino_core::Collider, trino_core::Mat34)>],
) -> Option<Vec<u8>> {
    use trino_core::physics::{self, CellPart, Solid};
    if nodes.iter().all(Option::is_none) {
        return None;
    }
    let n = nodes.len();
    let blank = Solid::new(trino_core::Aabb::EMPTY, 0);
    let (mut solids, mut sc) = (vec![blank; n], vec![0u8; n]);
    let (mut triggers, mut tc) = (vec![blank; n], vec![0u8; n]);
    let mut meshes = vec![(0u8, 0u32); n];
    let g = physics::gather_nodes(
        nodes.len(),
        &|i| nodes[i],
        &mut solids,
        &mut sc,
        &mut triggers,
        &mut tc,
        &mut meshes,
    );
    solids.truncate(g.solids);
    sc.truncate(g.solids);
    triggers.truncate(g.triggers);
    tc.truncate(g.triggers);
    meshes.truncate(g.meshes);
    let mut u16s = vec![0u16; physics::grids_size(&solids, &sc, 0.0)?];
    let mut parts = vec![
        CellPart {
            cell: 0,
            base: 0,
            grid: None,
            trigger_base: 0,
            triggers: &[],
        };
        physics::part_count(&sc, &tc)
    ];
    let parts = physics::build_parts(&solids, &sc, &triggers, &tc, 0.0, &mut u16s, &mut parts)?;
    let mut out = vec![0u8; physics::section_bytes(parts, meshes.len())];
    physics::write_section(parts, &meshes, &mut out).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AnimComponent, ColliderComponent, Entity, ModelComponent, ShapeDef};
    use trino_core::scene::BakedScene;

    #[test]
    fn lod_levels_bake_sorted_and_select_by_distance() {
        let mut scene = Scene::new("t");
        scene.entities.push(
            Entity::new("tree").with_model(ModelComponent {
                lod: vec![
                    crate::LodDef {
                        distance: 40.0,
                        path: None,
                        ..Default::default()
                    },
                    crate::LodDef {
                        distance: 15.0,
                        path: Some("models/tree-far".into()),
                        ..Default::default()
                    },
                ]
                .into(),
                ..ModelComponent::new("models/tree")
            }),
        );
        let (blob, _) = to_tscn(&scene, &Library::default());
        let blob: &'static [u8] = Box::leak(blob.into_boxed_slice());
        let n = BakedScene::parse(blob).unwrap().find("tree").unwrap();
        assert_eq!(n.lod.len(), 2);
        assert_eq!(n.lod.get(0).unwrap().distance, 15.0, "sorted");
        let eye = |z: f32| trino_core::Vec3::new(0.0, 0.0, z);
        let id = trino_core::ModelId::from_path;
        assert_eq!(n.model_from(eye(5.0)), Some(id("models/tree")));
        assert_eq!(n.model_from(eye(20.0)), Some(id("models/tree-far")));
        assert_eq!(n.model_from(eye(50.0)), None);
        // The editor-side resolve agrees.
        let item = &crate::resolve(&scene, &Library::default(), 0.0).items[0];
        assert_eq!(item.model_from(eye(20.0)), Some(id("models/tree-far")));
    }

    /// A material's `order` is the draw's on every way a scene is drawn:
    /// resolved, exported as code and baked. Without one, the same bytes.
    #[test]
    fn a_materials_order_reaches_every_way_a_scene_is_drawn() {
        let library = |order: i8| {
            let mut lib = Library::default();
            lib.materials.insert(
                "materials/late".into(),
                crate::MaterialDef {
                    order,
                    ..crate::MaterialDef::default()
                },
            );
            lib
        };
        let mut scene = Scene::new("t");
        for name in ["sky", "rock"] {
            let material = (name == "sky").then(|| "materials/late".to_string());
            scene
                .entities
                .push(Entity::new(name).with_model(ModelComponent {
                    material,
                    ..ModelComponent::new("models/rock")
                }));
        }
        let lib = library(3);
        let orders: Vec<i8> = crate::resolve(&scene, &lib, 0.0)
            .items
            .iter()
            .map(|i| i.params.order())
            .collect();
        assert_eq!(orders, [3, 0]);
        let (blob, _) = to_tscn(&scene, &lib);
        let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
        assert_eq!(baked.find("sky").unwrap().params.order(), 3);
        assert_eq!(baked.find("rock").unwrap().params.order(), 0);
        let flags = |code: &str, n: u8| code.matches(&format!("flags: DrawFlags({n})")).count();
        let (code, _) = crate::codegen::to_rust(&scene, &lib);
        assert_eq!((flags(&code, 3 << 4), flags(&code, 0)), (1, 1), "{code}");
        // An order of 0 is no order: the bytes of a material without one.
        let (plain, _) = crate::codegen::to_rust(&scene, &library(0));
        assert_eq!(flags(&plain, 0), 2, "{plain}");
        let mut bare = scene.clone();
        bare.entities[0].model.as_mut().unwrap().material = None;
        let (without, _) = to_tscn(&bare, &lib);
        assert_eq!(to_tscn(&scene, &library(0)).0, without);
    }

    #[test]
    fn an_additive_material_bakes_its_blend() {
        let mut lib = Library::default();
        lib.materials.insert(
            "materials/spark".into(),
            crate::MaterialDef {
                blend: crate::BlendDef::Add,
                ..crate::MaterialDef::default()
            },
        );
        let mut scene = Scene::new("t");
        scene
            .entities
            .push(Entity::new("spark").with_model(ModelComponent {
                material: Some("materials/spark".into()),
                ..ModelComponent::new("models/spark")
            }));
        scene
            .entities
            .push(Entity::new("rock").with_model(ModelComponent::new("models/rock")));
        let (blob, _) = to_tscn(&scene, &lib);
        let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
        let blend = |n: &str| baked.find(n).unwrap().params.blend;
        assert_eq!(blend("spark"), trino_core::Blend::Add);
        assert_eq!(blend("rock"), trino_core::Blend::Alpha);
    }

    #[test]
    fn round_trips_through_the_core_reader() {
        let mut scene = Scene::new("t");
        scene.environment.clear = [1, 2, 3];
        let mut robot = Entity::new("robot")
            .at([1.0, 2.0, 3.0])
            .with_model(ModelComponent {
                anim: Some(AnimComponent {
                    clip: "walk".into(),
                    speed: 1.5,
                }),
                ..ModelComponent::new("models/robot")
            });
        robot.tags = vec!["npc".into(), "friendly".into()];
        robot.sound = Some(crate::SoundComponent {
            path: "sounds/hum".into(),
            radius: 6.0,
            volume: 0.5,
        });
        robot.collider = Some(ColliderComponent {
            shape: ShapeDef::Capsule {
                radius: 0.4,
                height: 1.8,
            },
            offset: [0.0, 0.9, 0.0],
            trigger: false,
            ..Default::default()
        });
        let mut parent = Entity::new("group");
        parent
            .children
            .push(Entity::new("marker").at([0.0, 5.0, 0.0]));
        scene.entities.extend([robot, parent]);
        let (blob, warnings) = to_tscn(&scene, &Library::default());
        assert!(warnings.is_empty(), "{warnings:?}");
        let blob: &'static [u8] = Box::leak(blob.into_boxed_slice());
        let baked = BakedScene::parse(blob).unwrap();
        assert_eq!(baked.clear(), Color::rgb(1, 2, 3));
        assert_eq!(baked.node_count(), 3);
        let r = baked.find("robot").unwrap();
        assert!(r.has_tag("npc") && r.has_tag("friendly"));
        assert_eq!(r.position(), trino_core::Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(
            r.model,
            Some(trino_core::ModelId::from_path("models/robot"))
        );
        assert_eq!(r.anim, Some((trino_core::ClipId::from_name("walk"), 1.5)));
        let c = r.collider.unwrap();
        assert_eq!(
            c.shape,
            Shape::Capsule {
                radius: 0.4,
                height: 1.8
            }
        );
        assert!(r.lod.is_empty());
        let snd = r.sound.unwrap();
        assert_eq!(snd.sound, trino_core::SoundId::from_path("sounds/hum"));
        assert_eq!((snd.radius, snd.volume), (6.0, 0.5));
        let m = baked.find("group/marker").unwrap();
        assert!(m.sound.is_none());
        assert!(m.model.is_none() && m.tags.is_empty());
        assert_eq!(m.position().y, 5.0);
    }

    #[test]
    fn cells_and_portals_bake_and_cull() {
        use crate::VisComponent;
        use trino_core::{Camera3, Cells, NO_CELL, Vec2, Vec3, VisVolume};
        let mut scene = Scene::new("t");
        // The doorway comes first: portal names resolve after the walk.
        let mut door = Entity::new("door").at([4.0, 1.0, 2.0]);
        door.vis = Some(VisComponent::Portal {
            size: [0.2, 2.0, 1.0],
            a: "hall".into(),
            b: "house/kitchen".into(),
            open: true,
            preload: 8.0,
            limit: 2.0,
            stand_in: false,
        });
        scene.entities.push(door);
        let mut bad = Entity::new("bad").at([0.0, 0.0, 0.0]);
        bad.vis = Some(VisComponent::Portal {
            size: [1.0; 3],
            a: "hall".into(),
            b: "attic".into(),
            open: true,
            preload: 8.0,
            limit: 2.0,
            stand_in: false,
        });
        scene.entities.push(bad);
        let mut house = Entity::new("house");
        for (name, x) in [("hall", 2.0), ("kitchen", 6.0)] {
            let mut room = Entity::new(name).at([x, 1.5, 2.0]);
            room.vis = Some(VisComponent::Cell {
                size: [4.0, 3.0, 4.0],
                groups: Vec::new(),
                exterior: false,
                environment: None,
            });
            room.children.push(
                Entity::new("lamp")
                    .at([0.0, 1.0, 0.0])
                    .with_model(ModelComponent::new("models/lamp")),
            );
            house.children.push(room);
        }
        scene.entities.push(house);
        scene
            .entities
            .push(Entity::new("sky").with_model(ModelComponent::new("models/sky")));

        let (blob, warnings) = to_tscn(&scene, &Library::default());
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("attic"), "{warnings:?}");
        let blob: &'static [u8] = Box::leak(blob.into_boxed_slice());
        let baked = BakedScene::parse(blob).unwrap();
        let nodes: Vec<_> = baked.nodes().collect();
        let node = |n: &str| nodes.iter().find(|x| x.name == n).unwrap();
        assert_eq!(
            node("door").vis,
            Some(VisVolume::Portal {
                half: Vec3::new(0.1, 1.0, 0.5),
                a: 0,
                b: 1
            })
        );
        assert_eq!(node("bad").vis, None);
        assert_eq!(node("house/hall/lamp").cell, 0);
        assert_eq!(node("house/kitchen/lamp").cell, 1);
        assert_eq!(node("sky").cell, NO_CELL);

        let cells: Cells<4> = Cells::from_nodes(&nodes);
        assert_eq!((cells.cell_count(), cells.portal_count()), (2, 1));
        let cam = |target: Vec3| Camera3 {
            eye: Vec3::new(1.0, 1.0, 2.0),
            target,
            fov_y: 1.0,
            ..Camera3::DEFAULT
        };
        let screen = Vec2::new(320.0, 240.0);
        let through = cells.visible(&cam(Vec3::new(8.0, 1.0, 2.0)), screen);
        let away = cells.visible(&cam(Vec3::new(-8.0, 1.0, 2.0)), screen);
        assert_eq!((through & 3, away & 3), (3, 1));
        // The editor-side resolve and codegen agree on the same numbers.
        let r = crate::resolve(&scene, &Library::default(), 0.0);
        let lamp = r
            .items
            .iter()
            .find(|i| i.name == "house/kitchen/lamp")
            .unwrap();
        assert_eq!(lamp.cell, 1);
        let away_cam = cam(Vec3::new(-8.0, 1.0, 2.0));
        assert_eq!(r.visible_cells(&away_cam, screen) & 3, 1);
        let no_cells = crate::resolve(&Scene::new("e"), &Library::default(), 0.0);
        assert_eq!(no_cells.visible_cells(&away_cam, screen), u64::MAX);
        let (code, _) = crate::codegen::to_rust(&scene, &Library::default());
        assert!(
            code.contains(
                "vis: Some(VisVolume::Portal { half: Vec3::new(0.1, 1.0, 0.5), a: 0, b: 1 })"
            ),
            "{code}"
        );
        assert!(code.contains("cell: NO_CELL"));
    }
}
