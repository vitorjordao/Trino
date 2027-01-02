//! The project on disk as the editor sees it: baked assets (sprites, models
//! with their stats and clip names), placeholder primitives, thumbnails, and
//! the file operations behind *Create → Fake object*, *Replace with real
//! model*, etc. Every operation writes plain text files (manifest, RON) —
//! the same files an AI agent or a human edits — and lets the hot-reload
//! watchers pick the change up.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use eframe::egui;
use trino_asset_pipeline as pipeline;
use trino_asset_pipeline::manifest::edit;
use trino_asset_pipeline::{Manifest, Primitive};
use trino_core::{
    Camera3, Color, DEFAULT_LIGHT, Mat34, Material, Mesh, ModelId, ModelParams, Renderer, Vec3,
    render3d::{POSE_JOINTS, posed_sphere},
};
use trino_platform_pc::{PcRenderer, SimProfile};

pub const BAKED: &str = "target/assets/pc";
pub const PROXY_DIR: &str = "models/proxies";

pub struct SpriteAsset {
    pub logical: String,
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// What the 3DS samples from the sprite's 3DS format (the bake's
    /// `preview_3ds`), drawn by the Game view's 3DS profile.
    pub preview_3ds: Option<Vec<u8>>,
    /// What the N64 draws of a sprite with `bake_light`, for its look.
    pub graded: Option<Vec<u8>>,
    /// The PC's BCn blocks (the bake's `compressed`): the Game view's PC
    /// profile draws them decoded, what any BC GPU samples.
    pub compressed: Option<pipeline::CompressedSprite>,
    /// The manifest's `mipmaps = true` (Bongo-Kart #178): the views upload
    /// its chain, which only the PC profile samples.
    pub mipmaps: bool,
    /// How that chain is averaged (the manifest's `mip_alpha`).
    pub mip_alpha: trino_core::mip::MipAlpha,
    /// What its texels are (the manifest's `kind`).
    pub kind: pipeline::texture::TexKind,
    pub thumb: Option<egui::TextureHandle>,
}

impl SpriteAsset {
    /// Upload the master (and its mipmap chain when it has one).
    fn upload_master(&self, r: &mut PcRenderer) {
        let id = trino_core::SpriteId(self.id);
        if self.mipmaps {
            let (w, h) = (self.width, self.height);
            r.upload_sprite_mipmapped_with(id, w, h, &self.rgba, self.mip_alpha);
        } else {
            r.upload_sprite(id, self.width, self.height, &self.rgba);
        }
    }

    /// Upload what `target` samples of it in its own format, where that
    /// shows: the PC's blocks decoded, the 3DS's preview.
    fn upload_look(&self, r: &mut PcRenderer, target: trino_scene::Target) {
        let id = trino_core::SpriteId(self.id);
        let (w, h) = (self.width, self.height);
        match target {
            trino_scene::Target::Pc => {
                let Some(c) = &self.compressed else { return };
                let levels = c.format.levels(w, h, &c.data);
                let Some(px) = levels.and_then(|l| c.format.decode(w, h, l[0])) else {
                    return;
                };
                if self.mipmaps {
                    r.upload_sprite_mipmapped_with(id, w, h, &px, self.mip_alpha);
                } else {
                    r.upload_sprite(id, w, h, &px);
                }
            }
            trino_scene::Target::N3ds => {
                if let Some(p) = &self.preview_3ds {
                    r.upload_sprite(id, w, h, p);
                }
            }
            _ => {}
        }
    }
}

pub struct ModelAsset {
    pub logical: String,
    /// Manifest key (`crate` for `models/crate`).
    pub name: String,
    pub id: u32,
    pub tmdl: std::sync::Arc<Vec<u8>>,
    pub verts: usize,
    pub tris: usize,
    pub joints: usize,
    /// The joints' names (glTF nodes, TMDL order): what layer masks name.
    pub joint_names: Vec<String>,
    pub clips: Vec<String>,
    /// What each submesh is called (its glTF material), in the order of
    /// `ModelComponent::materials`; empty for a model that is one.
    pub submeshes: Vec<String>,
    /// Bind-pose AABB (model space).
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// What each joint moves (`Mesh::joint_reach`): a bound in any pose.
    pub reach: Vec<Option<(Vec3, Vec3)>>,
    /// The model it is a generated level of (the manifest's `lods`, issue
    /// #376), and how far from it, in metres.
    pub lod: Option<(String, f32)>,
    /// Bounding sphere (covers animation).
    pub center: [f32; 3],
    pub radius: f32,
    /// Manifest `file` (relative to assets/shared).
    pub source: String,
    /// Parsed placeholder when `source` is a `.prim.ron`.
    pub proxy: Option<Primitive>,
    /// Ambient occlusion baked into its vertex colors (the manifest's
    /// `ao`).
    pub ao: Option<pipeline::AoBake>,
    /// Manifest `lods` (the levels of detail the bake makes of it).
    pub lods: Option<pipeline::simplify::LodGenDecl>,
    /// Manifest `relief_edges`, and the triangles of its strip (issue #368).
    pub relief: Option<pipeline::relief::ReliefEdgesDecl>,
    pub relief_triangles: usize,
    /// The LUT the consoles' bake grades its colors through (the manifest's
    /// `grading`, issue #64), and that graded twin: what the Game view's
    /// console profiles draw.
    pub grading: Option<String>,
    pub graded: Option<Vec<u8>>,
    /// The 3DS profile's, where its relief strip is not the N64's.
    pub graded_3ds: Option<Vec<u8>>,
    /// The sprite each submesh samples unless a material says otherwise (one
    /// entry for a model without submeshes): what the bake stored.
    pub slot_textures: Vec<Option<String>>,
    /// Clips whose root motion the bake extracts and each clip's timeline
    /// events (the manifest's `root_motion` and `events.<clip>`, issue #65).
    pub root_motion: Vec<String>,
    pub events: std::collections::BTreeMap<String, Vec<(f32, String)>>,
    pub thumb: Option<egui::TextureHandle>,
}

impl ModelAsset {
    /// The mesh `r`'s profile draws: that console's twin where its bake
    /// differs (graded colors, relief strip), else the model as baked.
    pub fn tmdl_for(&self, r: &PcRenderer) -> Vec<u8> {
        let twin = match r.profile() {
            SimProfile::N64 => self.graded.as_ref(),
            SimProfile::N3ds => self.graded_3ds.as_ref().or(self.graded.as_ref()),
            _ => None,
        };
        twin.map_or_else(|| self.tmdl.to_vec(), Clone::clone)
    }

    pub fn is_proxy(&self) -> bool {
        self.proxy.is_some()
    }

    /// A sphere around a model with joints in the pose `anim`, in its own
    /// space, without posing a vertex. `None` for one that has none.
    pub fn posed_sphere(&self, anim: Option<trino_core::AnimRef>) -> Option<(Vec3, f32)> {
        let mesh = Mesh::from_tmdl(&self.tmdl).ok()?;
        // (Where the joints are: `pose` has the inverse bind in it already.)
        let mut joints = [Mat34::IDENTITY; POSE_JOINTS];
        let count = mesh.pose_world(anim, &mut joints);
        posed_sphere(&self.reach, &joints[..count])
    }
}

pub struct Project {
    pub root: PathBuf,
    /// Baked assets that did not load (issue #68), newest reload's: the
    /// Console lists each with a re-bake button.
    pub load_errors: Vec<pipeline::AssetError>,
    pub sprites: BTreeMap<String, SpriteAsset>,
    pub models: BTreeMap<String, ModelAsset>,
    /// Each model's logical path by its handle.
    model_ids: HashMap<u32, String>,
    pub sounds: Vec<String>,
    pub music: Vec<String>,
    /// Font glyph tables by logical path (`fonts/x` -> (id, TFNT)); the
    /// atlas is in `sprites` under the same logical path.
    pub fonts: BTreeMap<String, (u32, Vec<u8>)>,
    /// Each sprite's N64 TMEM bytes, by handle, from its size and its
    /// manifest `n64` format (`None`: a palette, which can't share TMEM).
    /// The budget HUD's water lines read it.
    pub tmem: BTreeMap<u32, Option<u32>>,
    /// Each sprite's N64 format as the PC bake chose it (the index's
    /// `n64_format`): what the renderers' strict mode on the N64 profile
    /// checks TMEM by (GitHub #125).
    pub n64_formats: BTreeMap<u32, trino_core::TexelFormat>,
    /// The grading LUTs (`luts/x` -> (id, TLUT), issue #64), and the scene
    /// files the consoles' bake grades (`bake_grading` on `[scenes.*]`).
    pub luts: BTreeMap<String, (u32, Vec<u8>)>,
    /// The surface palettes' tables and textures (issue #367), by logical
    /// path.
    pub palette_blobs: BTreeMap<String, (u32, Vec<u8>)>,
    pub bake_grading: Vec<String>,
    /// Baked collision meshes (`TCOL`, issue #66) by blob id
    /// (`collision/<name>`; `Shape::Mesh::mesh`).
    pub collision: BTreeMap<u32, Vec<u8>>,
    /// The trim layouts (`assets/trims/*.trim.ron`, issue #369) by name, and
    /// what is wrong with those that did not load.
    /// Shared, so a panel can hold them while it changes the project.
    pub trims: std::sync::Arc<Vec<(String, trino_scene::trim::TrimLayout)>>,
    pub trim_errors: Vec<String>,
    /// Bumped whenever asset content changes (viewports re-upload, caches
    /// invalidate).
    pub generation: u64,
}

impl Project {
    pub fn new(root: PathBuf) -> Self {
        Project {
            root,
            sprites: BTreeMap::new(),
            models: BTreeMap::new(),
            model_ids: HashMap::new(),
            sounds: Vec::new(),
            music: Vec::new(),
            fonts: BTreeMap::new(),
            tmem: BTreeMap::new(),
            n64_formats: BTreeMap::new(),
            luts: BTreeMap::new(),
            palette_blobs: BTreeMap::new(),
            bake_grading: Vec::new(),
            collision: BTreeMap::new(),
            trims: Default::default(),
            trim_errors: Vec::new(),
            generation: 0,
            load_errors: Vec::new(),
        }
    }

    /// Read the trim layouts again (a layout is no baked asset).
    pub fn reload_trims(&mut self) {
        let (trims, errors) = trino_scene::trim::load_layouts(&self.root);
        (self.trims, self.trim_errors) = (std::sync::Arc::new(trims), errors);
    }

    /// The models whose collision mesh is baked (`Mesh` colliders).
    pub fn collision_models(&self) -> Vec<String> {
        self.models
            .keys()
            .filter(|m| {
                let id = trino_core::asset_id(&trino_scene::collision_blob_path(m));
                self.collision.contains_key(&id)
            })
            .cloned()
            .collect()
    }

    /// A baked collision mesh by its blob id.
    pub fn collision_mesh(&self, id: u32) -> Option<trino_core::physics::MeshCollider<'_>> {
        trino_core::physics::MeshCollider::parse(self.collision.get(&id)?).ok()
    }

    /// How many submeshes each model has (`Library::model_submeshes`).
    pub fn model_submeshes(&self) -> BTreeMap<String, usize> {
        let count = |m: &ModelAsset| (m.logical.clone(), m.submeshes.len());
        self.models.values().map(count).collect()
    }

    /// The generated levels of each model that has any, as `lod: Auto`
    /// draws them (`Library::model_lods`).
    pub fn model_lods(&self) -> BTreeMap<String, Vec<trino_scene::ModelLod>> {
        let mut out = BTreeMap::<String, Vec<_>>::new();
        for m in self.models.values() {
            if let Some((of, _)) = &m.lod {
                out.entry(of.clone()).or_default().push(m);
            }
        }
        let levels = |(of, levels): (String, Vec<&ModelAsset>)| {
            let drawn = self.drawn_levels(&of, levels.into_iter());
            (of, drawn)
        };
        out.into_iter().map(levels).collect()
    }

    /// [`model_lods`](Self::model_lods) of the model `of` alone: what a panel
    /// asks on every frame.
    pub fn model_lods_of(&self, of: &str) -> Vec<trino_scene::ModelLod> {
        let its = |m: &&ModelAsset| m.lod.as_ref().is_some_and(|(o, _)| o == of);
        self.drawn_levels(of, self.models.values().filter(its))
    }

    fn drawn_levels<'a>(
        &self,
        of: &str,
        levels: impl Iterator<Item = &'a ModelAsset>,
    ) -> Vec<trino_scene::ModelLod> {
        let level = |m: &ModelAsset| {
            Some(trino_scene::ModelLod {
                path: m.logical.clone(),
                error: m.lod.as_ref()?.1,
                tris: m.tris,
            })
        };
        let full = self.models.get(of).map_or(usize::MAX, |m| m.tris);
        pipeline::model::useful_levels(full, levels.filter_map(level).collect())
    }

    /// What `manifest` gives each model's submeshes to be shaded by
    /// (`Library::model_maps`), of the models as they are loaded.
    pub fn model_maps(&self, manifest: &pipeline::Manifest) -> pipeline::ModelMapsMap {
        let models = manifest.models.iter().filter(|(_, d)| !d.maps.is_empty());
        models
            .filter_map(|(name, decl)| {
                let m = self.models.get(&format!("models/{name}"))?;
                let called = |i: usize, _| m.submeshes.get(i).cloned();
                let maps = pipeline::maps_by_submesh(decl, &m.tmdl, &called)?;
                Some((m.logical.clone(), maps))
            })
            .collect()
    }

    /// Bind-pose AABB per model logical path (`Auto` scene colliders).
    pub fn model_bounds(&self) -> BTreeMap<String, trino_scene::ModelBounds> {
        self.models
            .iter()
            .map(|(k, m)| (k.clone(), (m.min, m.max)))
            .collect()
    }

    pub fn assets_dir(&self) -> PathBuf {
        self.root.join("assets")
    }

    pub fn baked_dir(&self) -> PathBuf {
        self.root.join(BAKED)
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.assets_dir().join("manifest.toml")
    }

    /// Bake everything and load it. Returns log lines.
    pub fn bake_and_load(&mut self) -> Vec<Result<String, String>> {
        self.bake_and_load_with(true)
    }

    /// Opening a project: bake only when something the bake reads changed
    /// since the last one (a real project's bake takes a minute, and it
    /// used to run on every start), then load.
    pub fn open_assets(&mut self) -> Vec<Result<String, String>> {
        self.bake_and_load_with(false)
    }

    fn bake_and_load_with(&mut self, force: bool) -> Vec<Result<String, String>> {
        use pipeline::Baked;
        let mut log = Vec::new();
        let (assets, baked) = (self.assets_dir(), self.baked_dir());
        let pc = pipeline::Platform::Pc;
        let result = if force {
            pipeline::bake_and_stamp(&assets, pc, &baked).map(Baked::Rebuilt)
        } else {
            pipeline::bake_if_stale(&assets, pc, &baked)
        };
        match result {
            Ok(Baked::Rebuilt(report)) => {
                log.push(Ok(format!("baked {} asset(s)", report.entries.len())));
            }
            Ok(Baked::UpToDate { files }) => log.push(Ok(format!(
                "assets are up to date ({files} baked file(s) kept; Assets › Reimport All bakes again)"
            ))),
            Err(e) => log.push(Err(format!("bake failed:\n{e}"))),
        }
        match self.reload(None) {
            Ok(n) => log.push(Ok(format!("loaded {n} asset(s)"))),
            Err(e) => log.push(Err(e)),
        }
        log
    }

    /// (Re)load baked assets — all, or only `ids`. Returns how many loaded.
    pub fn reload(&mut self, ids: Option<&[u32]>) -> Result<usize, String> {
        let (assets, errors) = pipeline::load_dir_report(&self.baked_dir(), ids)?;
        match ids {
            None => self.load_errors = errors,
            Some(ids) => {
                self.load_errors.retain(|e| !ids.contains(&e.id));
                self.load_errors.extend(errors);
            }
        }
        let manifest = Manifest::load(&self.manifest_path()).ok();
        if ids.is_none() {
            self.reload_trims();
        }
        if let Ok(formats) = pipeline::texture_formats(&self.baked_dir()) {
            self.n64_formats = formats.into_iter().collect();
        }
        let lods = pipeline::generated_lods(&self.baked_dir()).unwrap_or_default();
        let mut lods: BTreeMap<String, (String, f32)> =
            lods.into_iter().map(|(l, of, e)| (l, (of, e))).collect();
        let mut n = 0;
        for s in assets.sprites {
            n += 1;
            self.tmem.insert(
                s.id,
                n64_tmem(manifest.as_ref(), &s.logical, s.width, s.height),
            );
            let decl = manifest.as_ref().zip(s.logical.strip_prefix("sprites/"));
            let decl = decl.and_then(|(m, name)| m.sprites.get(name));
            self.sprites.insert(
                s.logical.clone(),
                SpriteAsset {
                    logical: s.logical,
                    id: s.id,
                    width: s.width,
                    height: s.height,
                    rgba: s.rgba,
                    preview_3ds: s.preview_3ds,
                    graded: s.graded,
                    compressed: s.compressed,
                    mipmaps: s.mipmaps,
                    mip_alpha: s.mip_alpha,
                    kind: decl.map(|d| d.tex_kind()).unwrap_or_default(),
                    thumb: None,
                },
            );
        }
        for m in assets.models {
            n += 1;
            let name = m.logical.trim_start_matches("models/").to_string();
            let decl = manifest.as_ref().and_then(|man| man.models.get(&name));
            let source = decl.map(|d| d.file.clone()).unwrap_or_default();
            let opts = decl.map(|d| d.options()).unwrap_or_default();
            let ao = opts.ao.clone();
            let asked = decl.and_then(|d| d.lods.clone());
            let relief = decl.and_then(|d| d.relief_edges.clone());
            let grading = decl.and_then(|d| d.grading.clone());
            let src_path = self.resolve_source(&source);
            let proxy = if source.ends_with(".prim.ron") {
                src_path.as_ref().and_then(|p| Primitive::load(p).ok())
            } else {
                None
            };
            let clips = src_path
                .as_ref()
                .map(|p| pipeline::clip_names(p))
                .unwrap_or_default();
            let Ok(mesh) = Mesh::from_tmdl(&m.tmdl) else {
                continue;
            };
            let mut min = [f32::MAX; 3];
            let mut max = [f32::MIN; 3];
            for i in 0..mesh.vertex_count {
                let p = mesh.position(i);
                for (k, v) in [p.x, p.y, p.z].into_iter().enumerate() {
                    min[k] = min[k].min(v);
                    max[k] = max[k].max(v);
                }
            }
            let (center, radius) = mesh
                .bounds()
                .map(|(c, r)| ([c.x, c.y, c.z], r))
                .unwrap_or(([0.0; 3], 1.0));
            let mut reach = vec![None; mesh.joint_count()];
            mesh.joint_reach(&mut reach);
            let joint_names = match (&src_path, mesh.joint_count() > 0) {
                (Some(p), true) => pipeline::joint_names(p, &opts).unwrap_or_default(),
                _ => Vec::new(),
            };
            let submeshes = match mesh.submesh_count() {
                0 => Vec::new(),
                n => {
                    let names = src_path.as_deref().map(pipeline::material_names);
                    let names = names.unwrap_or_default();
                    let of = |i| names.get(mesh.submesh(i)?.material as usize).cloned();
                    (0..n)
                        .map(|i| of(i).unwrap_or_else(|| "default".into()))
                        .collect()
                }
            };
            // What the strip added: the master's own triangles are without.
            let relief_triangles = match (&opts.relief, &src_path) {
                (Some(_), Some(p)) => pipeline::model::load_mesh_with(p, &opts)
                    .map_or(0, |plain| {
                        (mesh.index_count / 3).saturating_sub(plain.indices.len() / 3)
                    }),
                _ => 0,
            };
            let sprite = |id: trino_core::SpriteId| {
                let mut all = self.sprites.values();
                all.find(|s| s.id == id.0).map(|s| s.logical.clone())
            };
            let default = mesh
                .default_texture()
                .and_then(sprite)
                .or_else(|| decl.and_then(|d| d.texture.clone()));
            let slot_textures = match mesh.submesh_count() {
                0 => vec![default],
                n => (0..n)
                    .map(|i| {
                        let own = mesh.submesh(i).and_then(|s| s.texture);
                        own.and_then(sprite).or_else(|| default.clone())
                    })
                    .collect(),
            };
            let asset = ModelAsset {
                submeshes,
                verts: mesh.vertex_count,
                tris: mesh.index_count / 3,
                joints: mesh.joint_count(),
                joint_names,
                logical: m.logical.clone(),
                name,
                id: m.id,
                min,
                max,
                reach,
                lod: lods.remove(&m.logical),
                center,
                radius,
                clips,
                source,
                proxy,
                ao,
                lods: asked,
                relief,
                relief_triangles,
                grading,
                slot_textures,
                graded: m.graded,
                graded_3ds: m.graded_3ds,
                root_motion: opts.root_motion,
                events: opts.events,
                thumb: None,
                tmdl: m.tmdl.into(),
            };
            self.model_ids.insert(m.id, m.logical.clone());
            self.models.insert(m.logical, asset);
        }
        for f in assets.fonts {
            n += 1;
            self.fonts.insert(f.logical, (f.id, f.table));
        }
        for b in assets.blobs {
            if b.bytes.starts_with(&trino_core::palette::PALETTE_MAGIC)
                || b.bytes.starts_with(b"TBCS")
            {
                n += 1;
                self.palette_blobs.insert(b.logical, (b.id, b.bytes));
            } else if b.bytes.starts_with(&trino_core::post::TLUT_MAGIC) {
                n += 1;
                self.luts.insert(b.logical, (b.id, b.bytes));
            } else if b.bytes.starts_with(trino_core::physics::TCOL_MAGIC) {
                n += 1;
                self.collision.insert(b.id, b.bytes);
            }
        }
        if let Some(m) = &manifest {
            self.bake_grading = m
                .scenes
                .values()
                .filter(|d| d.bake_grading)
                .map(|d| d.file.clone())
                .collect();
        }
        if ids.is_none() {
            self.sounds = assets.sounds.into_iter().map(|s| s.logical).collect();
            self.music = assets.music.into_iter().map(|s| s.logical).collect();
        }
        self.generation += 1;
        Ok(n)
    }

    fn resolve_source(&self, file: &str) -> Option<PathBuf> {
        if file.is_empty() {
            return None;
        }
        pipeline::resolve_source(&self.assets_dir(), pipeline::Platform::Pc, file).ok()
    }

    /// Upload every asset into a renderer (new viewport / profile switch).
    pub fn upload_all(&self, r: &mut PcRenderer) {
        for (&id, &f) in &self.n64_formats {
            r.set_texture_format(trino_core::SpriteId(id), Some(f));
        }
        for s in self.sprites.values() {
            s.upload_master(r);
        }
        for m in self.models.values() {
            r.upload_mesh(ModelId(m.id), m.tmdl_for(r));
        }
        for (id, table) in self.fonts.values() {
            r.upload_font(trino_core::FontId(*id), table.clone());
        }
        for (id, lut) in self.luts.values() {
            r.take_lut_blob(*id, lut);
        }
        let ids: Vec<u32> = self.palette_blobs.values().map(|(id, _)| *id).collect();
        self.upload_palettes(r, &ids);
    }

    pub(crate) fn upload_palettes(&self, r: &mut PcRenderer, ids: &[u32]) {
        let blob = |id| {
            let mut all = self.palette_blobs.values();
            all.find(|(b, _)| *b == id)
                .map(|(_, bytes)| bytes.as_slice())
        };
        crate::surface_upload::upload_palettes(r, blob, ids);
    }

    /// The `TLUT` blob of `logical` (`luts/x`), when the bake has it.
    pub fn lut(&self, logical: &str) -> Option<trino_core::Lut<'_>> {
        self.luts
            .get(logical)
            .and_then(|(_, b)| trino_core::Lut::parse(b).ok())
    }

    /// Sprites a console bakes from its own override file — the impostor
    /// atlases, whose N64 version has smaller tiles (and a palette) — so the
    /// Game view's N64 profile samples what the console will; on the 3DS,
    /// each sprite's 3DS format (ETC1 blocks, 4-bit banding); on the PC,
    /// the BCn blocks decoded. Every other sprite keeps the master.
    pub fn upload_platform_sprites(&self, r: &mut PcRenderer, target: trino_scene::Target) {
        for s in self.sprites.values() {
            s.upload_look(r, target);
        }
        if target != trino_scene::Target::N64 {
            return;
        }
        for s in self.sprites.values() {
            if let Some(lit) = &s.graded {
                r.upload_sprite(trino_core::SpriteId(s.id), s.width, s.height, lit);
            }
        }
        for name in pipeline::impostor::names(&self.assets_dir()) {
            let file = self.assets_dir().join(format!("n64/impostors/{name}.png"));
            if let Some((w, h, rgba)) = decode_png_rgba(&file) {
                let id =
                    trino_core::SpriteId::from_path(&pipeline::impostor::sprite_logical(&name));
                r.upload_sprite(id, w, h, &rgba);
            }
        }
    }

    /// [`upload_platform_sprites`](Self::upload_platform_sprites) for the
    /// sprites `logicals` alone.
    pub fn upload_platform_some(
        &self,
        r: &mut PcRenderer,
        target: trino_scene::Target,
        logicals: &[String],
    ) {
        for s in logicals.iter().filter_map(|l| self.sprites.get(l)) {
            s.upload_look(r, target);
        }
    }

    /// Upload only the given logical paths.
    pub fn upload_some(&self, r: &mut PcRenderer, logicals: &[String]) {
        let palettes = logicals.iter().filter_map(|l| self.palette_blobs.get(l));
        self.upload_palettes(r, &palettes.map(|(id, _)| *id).collect::<Vec<_>>());
        for l in logicals {
            if let Some(s) = self.sprites.get(l) {
                let format = self.n64_formats.get(&s.id).copied();
                r.set_texture_format(trino_core::SpriteId(s.id), format);
                s.upload_master(r);
            }
            if let Some(m) = self.models.get(l) {
                r.upload_mesh(ModelId(m.id), m.tmdl_for(r));
            }
            if let Some((id, table)) = self.fonts.get(l) {
                r.upload_font(trino_core::FontId(*id), table.clone());
            }
            if let Some((id, lut)) = self.luts.get(l) {
                r.take_lut_blob(*id, lut);
            }
        }
    }

    pub fn logicals_for_ids(&self, ids: &[u32]) -> Vec<String> {
        let mut out: Vec<String> = self
            .sprites
            .values()
            .filter(|s| ids.contains(&s.id))
            .map(|s| s.logical.clone())
            .collect();
        out.extend(
            self.models
                .values()
                .filter(|m| ids.contains(&m.id))
                .map(|m| m.logical.clone()),
        );
        out.extend(
            self.palette_blobs
                .iter()
                .filter(|(_, (id, _))| ids.contains(id))
                .map(|(l, _)| l.clone()),
        );
        out.extend(
            self.luts
                .iter()
                .filter(|(_, (id, _))| ids.contains(id))
                .map(|(l, _)| l.clone()),
        );
        out
    }

    pub fn model_by_id(&self, id: ModelId) -> Option<&ModelAsset> {
        let is = |m: &&ModelAsset| m.id == id.0;
        let known = self.model_ids.get(&id.0).and_then(|l| self.models.get(l));
        // (One put in `models` by somebody else is found all the same.)
        known.filter(is).or_else(|| self.models.values().find(is))
    }

    /// The box of a model by its handle.
    pub fn bounds_of(&self, id: ModelId) -> Option<trino_scene::ModelBounds> {
        self.model_by_id(id).map(|m| (m.min, m.max))
    }

    // ------------------------------------------------------ file ops ----

    /// Write a placeholder primitive and register it in the manifest.
    /// Returns the logical path (`models/<name>`); the asset watcher bakes it.
    pub fn create_proxy(&self, name: &str, prim: &Primitive) -> Result<String, String> {
        if !edit::valid_name(name) {
            return Err(format!(
                "`{name}` is not a valid asset name (use lowercase letters, digits, - and _)"
            ));
        }
        let rel = format!("{PROXY_DIR}/{name}.prim.ron");
        self.declare(
            ("models", name),
            |t| edit::add_model(t, name, &rel),
            &self.assets_dir().join("shared").join(&rel),
            prim.to_ron().as_bytes(),
        )?;
        Ok(format!("models/{name}"))
    }

    /// Import a `.glb`/`.gltf` as a model or a `.png` as a sprite, copied
    /// under `assets/shared/<kind>/imported/`. The logical path and the file
    /// under `shared/`.
    pub fn import(&self, source: &Path) -> Result<(String, String), String> {
        let ext = source
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let stem = source
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("file has no name")?;
        let name = edit::name_from_stem(stem);
        if !edit::valid_name(&name) {
            return Err(format!("cannot derive an asset name from `{stem}`"));
        }
        let kind = match ext.as_str() {
            "glb" | "gltf" => "models",
            "png" => "sprites",
            other => {
                return Err(format!(
                    "cannot import `.{other}` (models: .glb/.gltf, sprites: .png)"
                ));
            }
        };
        let rel = format!("{kind}/imported/{name}.{ext}");
        // (Read before anything is written: it may be the file it becomes.)
        let bytes = std::fs::read(source).map_err(|e| format!("{}: {e}", source.display()))?;
        self.declare(
            (kind, &name),
            |t| match kind {
                "models" => edit::add_model(t, &name, &rel),
                // CI8: a safe N64 format for imported art (≤256 colors).
                _ => edit::add_sprite(t, &name, &rel, "CI8"),
            },
            &self.assets_dir().join("shared").join(&rel),
            &bytes,
        )?;
        Ok((format!("{kind}/{name}"), rel))
    }

    /// Declare an asset (`add` edits the manifest) and put `bytes` at `file`.
    /// The edit is asked about first: refused, nothing is left behind. A file
    /// already there is never written over: the same bytes are declared as
    /// they are, others refuse.
    fn declare(
        &self,
        asked: (&str, &str),
        add: impl FnOnce(&str) -> Result<String, String>,
        file: &Path,
        bytes: &[u8],
    ) -> Result<(), String> {
        let manifest = self.manifest_path();
        let text = std::fs::read_to_string(&manifest)
            .map_err(|e| format!("cannot read {}: {e}", manifest.display()))?;
        let new = add(&text)?;
        edit::check(&manifest, &text, &new, &[asked])?;
        let failed = |e: std::io::Error| format!("{}: {e}", file.display());
        let ours = match std::fs::read(file) {
            Ok(there) if there == bytes => false,
            Ok(_) => {
                return Err(format!(
                    "{}: a file the manifest does not declare is there already; move it, or \
                     rename what you add",
                    file.display()
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
            Err(e) => return Err(failed(e)),
        };
        let put = || {
            file.parent().map_or(Ok(()), std::fs::create_dir_all)?;
            std::fs::write(file, bytes)
        };
        let done = (if ours { put().map_err(failed) } else { Ok(()) })
            .and_then(|()| edit::write(&manifest, &text, &new, &[asked]).map(drop));
        // (Only what was put here just now is taken back.)
        if done.is_err() && ours {
            let _ = std::fs::remove_file(file);
        }
        done
    }

    /// Rewrite a placeholder's parameters (live: the watcher rebakes).
    pub fn save_proxy(&self, model: &ModelAsset, prim: &Primitive) -> Result<(), String> {
        let path = self
            .resolve_source(&model.source)
            .ok_or_else(|| format!("cannot locate {}", model.source))?;
        std::fs::write(&path, prim.to_ron()).map_err(|e| e.to_string())
    }

    /// Point a model at another source file (e.g. placeholder → real .glb).
    pub fn retarget_model(&self, name: &str, file: &str) -> Result<(), String> {
        if self.resolve_source(file).is_none() {
            return Err(format!(
                "`{file}` not found under assets/shared/ (or a platform override)"
            ));
        }
        self.edit_manifest(&[("models", name)], |t| edit::set_model_file(t, name, file))
    }

    /// Bake ambient occlusion into a model's vertex colors (`Some`) or
    /// stop (`None`): its manifest `ao` line (live: the watcher rebakes).
    pub fn set_model_ao(&self, name: &str, ao: Option<&pipeline::AoBake>) -> Result<(), String> {
        let value = ao.map(|a| a.to_toml());
        self.edit_manifest(&[("models", name)], |t| {
            edit::set_model_ao(t, name, value.as_deref())
        })
    }

    /// Cut and move a strip along a model's sharp edges (`Some`) or stop
    /// (`None`): its manifest `relief_edges` line (live: the watcher rebakes).
    pub fn set_model_relief_edges(
        &self,
        name: &str,
        edges: Option<&pipeline::relief::ReliefEdgesDecl>,
    ) -> Result<(), String> {
        let value = edges.map(|e| e.to_toml());
        self.edit_manifest(&[("models", name)], |t| {
            edit::set_model_relief_edges(t, name, value.as_deref())
        })
    }

    /// Have the bake make levels of detail of a model (`Some`) or none: its
    /// manifest `lods` line (live: the watcher rebakes).
    pub fn set_model_lods(
        &self,
        name: &str,
        lods: Option<&pipeline::simplify::LodGenDecl>,
    ) -> Result<(), String> {
        let value = lods.map(|l| l.to_toml());
        self.edit_manifest(&[("models", name)], |t| {
            edit::set_model_lods(t, name, value.as_deref())
        })
    }

    /// Take up the `lods` the manifest has now, and let go of the levels it no
    /// longer asks for: a line taken away bakes nothing, so no handle changes
    /// and nothing is reloaded. `true` when something was not so before. A
    /// manifest that doesn't load changes nothing.
    pub fn follow_lods(&mut self) -> bool {
        let Ok(manifest) = Manifest::load(&self.manifest_path()) else {
            return false;
        };
        let before = self.models.len();
        self.models
            .retain(|_, m| m.lod.is_none() || manifest.models.contains_key(&m.name));
        let mut changed = self.models.len() != before;
        for m in self.models.values_mut() {
            let now = manifest.models.get(&m.name).and_then(|d| d.lods.clone());
            if m.lods != now {
                m.lods = now;
                changed = true;
            }
        }
        changed
    }

    /// The models somebody made: without the levels of detail the bake did,
    /// and the meshes it cut for a scene (`scenes/<scene>/gen/...`: a decal).
    pub fn own_models(&self) -> impl Iterator<Item = &ModelAsset> {
        let made = |m: &&ModelAsset| m.lod.is_none() && !m.logical.starts_with("scenes/");
        self.models.values().filter(made)
    }

    /// A clip's timeline events (Animation tab): its manifest
    /// `events.<clip>` line. Live: the watcher rebakes the model.
    pub fn set_clip_events(
        &self,
        model: &str,
        clip: &str,
        events: &[(f32, String)],
    ) -> Result<(), String> {
        let name = model.trim_start_matches("models/");
        self.edit_manifest(&[("models", name)], |t| {
            edit::set_model_events(t, name, clip, events)
        })
    }

    /// The clips whose root motion the bake extracts (`root_motion`).
    pub fn set_root_motion(&self, model: &str, clips: &[String]) -> Result<(), String> {
        let name = model.trim_start_matches("models/");
        self.edit_manifest(&[("models", name)], |t| {
            edit::set_model_root_motion(t, name, clips)
        })
    }

    /// Set (`Some`, `"auto"` included) or remove (`None`: the platform's
    /// default) the `formats` entry of a sprite or font atlas
    /// (`sprites/x`, `fonts/x`) for `platform`. Live: the watcher rebakes.
    pub fn set_texture_format(
        &mut self,
        logical: &str,
        platform: pipeline::Platform,
        format: Option<&str>,
    ) -> Result<(), String> {
        let (kind, name) = crate::textures::table(logical)?;
        self.edit_manifest(&[(kind, name)], |t| {
            edit::set_texture_format(t, kind, name, platform.key(), format)
        })?;
        // The budget's TMEM map follows the manifest at once (a format with
        // the same bytes rebakes nothing, and the watcher reports nothing).
        let manifest = Manifest::load(&self.manifest_path()).ok();
        if let Some(s) = self.sprites.get(logical) {
            let tmem = n64_tmem(manifest.as_ref(), logical, s.width, s.height);
            self.tmem.insert(s.id, tmem);
        }
        Ok(())
    }

    /// Set or remove a texture's `quality` or `min_psnr`.
    pub fn set_texture_key(
        &self,
        logical: &str,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        let (kind, name) = crate::textures::table(logical)?;
        self.edit_manifest(&[(kind, name)], |t| {
            edit::set_texture_key(t, kind, name, key, value)
        })
    }

    /// Set a sprite's mipmap chain (`mipmaps` and `mip_alpha` together).
    /// Live: the watcher rebakes.
    pub fn set_sprite_mipmaps(
        &self,
        logical: &str,
        chain: Option<trino_core::mip::MipAlpha>,
    ) -> Result<(), String> {
        let name = logical
            .strip_prefix("sprites/")
            .ok_or_else(|| format!("`{logical}` is not a sprite"))?;
        self.edit_manifest(&[("sprites", name)], |t| {
            edit::set_sprite_mipmaps(t, name, chain)
        })
    }

    /// Say what a sprite's texels are (`kind`), without the keys another kind
    /// had. Live: the watcher rebakes.
    pub fn set_sprite_kind(
        &self,
        logical: &str,
        kind: pipeline::texture::TexKind,
    ) -> Result<(), String> {
        let name = logical
            .strip_prefix("sprites/")
            .ok_or_else(|| format!("`{logical}` is not a sprite"))?;
        self.edit_manifest(&[("sprites", name)], |t| {
            edit::set_sprite_kind(t, name, kind)
        })
    }

    /// Set or remove a sprite's color-vision icon (`cvd_icon`, issue #96).
    pub fn set_sprite_icon(&self, logical: &str, icon: Option<&str>) -> Result<(), String> {
        let name = logical
            .strip_prefix("sprites/")
            .ok_or_else(|| format!("`{logical}` is not a sprite"))?;
        self.edit_manifest(&[("sprites", name)], |t| {
            edit::set_sprite_icon(t, name, icon)
        })
    }

    /// Set or remove a sound's `quality`, `stream`, `loop` or `bus`
    /// (`sounds/x`, `music/x`). Live: the watcher rebakes.
    pub fn set_audio_key(
        &self,
        logical: &str,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        let (music, name) = crate::audio::split(logical)?;
        let kind = if music { "music" } else { "sounds" };
        self.edit_manifest(&[(kind, name)], |t| {
            edit::set_audio_key(t, kind, name, key, value)
        })
    }

    /// Set (`Some`, `"auto"` included) or remove (`None`: the default) one
    /// platform's `codec` or `sample_rate` entry of a sound.
    pub fn set_audio_platform(
        &self,
        logical: &str,
        key: &str,
        platform: pipeline::Platform,
        value: Option<&str>,
    ) -> Result<(), String> {
        let (music, name) = crate::audio::split(logical)?;
        let kind = if music { "music" } else { "sounds" };
        self.edit_manifest(&[(kind, name)], |t| {
            edit::set_audio_platform(t, kind, name, key, platform, value)
        })
    }

    /// Put `logical` in `groups` (issue #56): its manifest `groups` line,
    /// new groups declared. Live: the watcher rebakes.
    pub fn set_groups(&self, logical: &str, groups: &[String]) -> Result<(), String> {
        let asked = logical.split_once('/').unwrap_or_default();
        self.edit_manifest(&[asked], |t| edit::set_groups(t, logical, groups))
    }

    /// Declare `[groups.<name>]`.
    pub fn add_group(&self, name: &str) -> Result<(), String> {
        self.edit_manifest(&[("groups", name)], |t| edit::add_group(t, name))
    }

    /// Write the manifest as `f` edits its tables `asked`, unless that would
    /// not load or would change more ([`edit::write`]).
    fn edit_manifest(
        &self,
        asked: &[(&str, &str)],
        f: impl FnOnce(&str) -> Result<String, String>,
    ) -> Result<(), String> {
        let manifest = self.manifest_path();
        let text = std::fs::read_to_string(&manifest).map_err(|e| e.to_string())?;
        edit::write(&manifest, &text, &f(&text)?, asked).map(drop)
    }

    /// Any free `base`, `base-2`, ... model name.
    pub fn unique_model_name(&self, base: &str) -> String {
        let taken = |n: &str| self.models.contains_key(&format!("models/{n}"));
        if !taken(base) {
            return base.to_string();
        }
        (2..)
            .map(|i| format!("{base}-{i}"))
            .find(|n| !taken(n))
            .unwrap()
    }
}

/// A texture's N64 TMEM bytes from its size and its manifest `n64` format
/// (RGBA5551 when undeclared; `None` for a palette or `auto`).
fn n64_tmem(manifest: Option<&Manifest>, logical: &str, width: u32, height: u32) -> Option<u32> {
    let formats = manifest.and_then(|m| match crate::textures::table(logical) {
        Ok(("fonts", name)) => m.fonts.get(name).map(|d| &d.formats),
        Ok((_, name)) => m.sprites.get(name).map(|d| &d.formats),
        Err(_) => None,
    });
    let format = formats
        .and_then(|f| f.get("n64").cloned())
        .unwrap_or_else(|| "RGBA5551".into());
    trino_scene::budget::tmem_bytes(width, height, &format)
}

/// Renders small model/material previews with the real renderer (offscreen,
/// read back once per asset change) for the Assets panel.
pub struct Thumbnailer {
    gpu: (wgpu::Device, wgpu::Queue),
    /// Made with the first picture: a renderer makes its pipelines, which
    /// opening a project would wait for.
    renderer: Option<Box<PcRenderer>>,
    sphere: ModelId,
}

pub const THUMB: u32 = 88;

impl Thumbnailer {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        Thumbnailer {
            gpu: (device, queue),
            renderer: None,
            sphere: ModelId(trino_core::asset_id("__editor/sphere")),
        }
    }

    fn renderer(&mut self) -> &mut PcRenderer {
        self.renderer.get_or_insert_with(|| {
            let (device, queue) = self.gpu.clone();
            let mut r = Box::new(PcRenderer::with_device(device, queue, SimProfile::Native));
            r.set_internal_size(THUMB, THUMB);
            let prim = Primitive {
                shape: pipeline::Shape::Sphere { radius: 1.0 },
                segments: 28,
                color: [255, 255, 255, 255],
                ..Primitive::default()
            };
            r.upload_mesh(self.sphere, prim.build().encode().expect("sphere bakes"));
            r
        })
    }

    fn render(
        &mut self,
        model: ModelId,
        center: Vec3,
        radius: f32,
        params: &ModelParams,
    ) -> egui::ColorImage {
        let r = self.renderer();
        r.begin_frame(Color::rgba(0, 0, 0, 0));
        let fov = 40f32.to_radians();
        let dist = radius / (fov * 0.5).sin() * 1.08;
        let dir = Vec3::new(0.62, 0.5, -0.6).normalized();
        r.set_camera(&Camera3 {
            eye: center + dir * dist,
            target: center,
            fov_y: fov,
            ..Camera3::DEFAULT
        });
        r.set_light(&DEFAULT_LIGHT);
        r.draw_model_matrix(model, &Mat34::IDENTITY, Material::VertexLit, params);
        r.end_frame();
        let px = r.read_offscreen();
        egui::ColorImage::from_rgba_unmultiplied([THUMB as usize, THUMB as usize], &px)
    }

    /// The palette a model is drawn with, if any (issue #367).
    fn dress(&mut self, tmdl: &[u8], project: &Project) {
        if let Some(id) = Mesh::from_tmdl(tmdl).ok().and_then(|m| m.surf_palette()) {
            project.upload_palettes(self.renderer(), &[id.0]);
        }
    }

    pub fn model(&mut self, m: &ModelAsset, project: &Project) -> egui::ColorImage {
        let id = ModelId(m.id);
        self.dress(&m.tmdl, project);
        self.renderer().upload_mesh(id, m.tmdl.to_vec());
        let c = Vec3::new(m.center[0], m.center[1], m.center[2]);
        let picture = self.render(id, c, m.radius.max(0.01), &ModelParams::DEFAULT);
        // (Kept, the meshes of every model looked at would add up.)
        self.renderer().remove_mesh(id);
        picture
    }

    /// Live preview of a placeholder being configured (Fake object dialog).
    pub fn primitive(&mut self, prim: &Primitive) -> egui::ColorImage {
        let id = ModelId(trino_core::asset_id("__editor/preview"));
        let Ok(blob) = prim.build().encode() else {
            return egui::ColorImage::new(
                [THUMB as usize, THUMB as usize],
                vec![egui::Color32::TRANSPARENT; (THUMB * THUMB) as usize],
            );
        };
        let (c, r) = Mesh::from_tmdl(&blob)
            .ok()
            .and_then(|m| m.bounds())
            .unwrap_or((Vec3::ZERO, 1.0));
        self.renderer().upload_mesh(id, blob);
        self.render(id, c, r.max(0.01), &ModelParams::DEFAULT)
    }

    /// A prefab (or any resolved entity tree) framed as one object.
    pub fn items(
        &mut self,
        items: &[trino_scene::DrawItem],
        project: &Project,
    ) -> egui::ColorImage {
        // A doorway's `stand_in` card is the game's, while its room is not
        // loaded: the picture is of what is there.
        let items: &Vec<_> = &items.iter().filter(|i| !i.stand_in()).collect();
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for item in items {
            let Some(m) = item
                .model
                .as_ref()
                .and_then(|(id, _)| project.model_by_id(*id))
            else {
                continue;
            };
            for i in 0..8 {
                let c = Vec3::new(
                    if i & 1 == 0 { m.min[0] } else { m.max[0] },
                    if i & 2 == 0 { m.min[1] } else { m.max[1] },
                    if i & 4 == 0 { m.min[2] } else { m.max[2] },
                );
                let p = item.matrix.transform_point(c);
                for (k, v) in [p.x, p.y, p.z].into_iter().enumerate() {
                    lo[k] = lo[k].min(v);
                    hi[k] = hi[k].max(v);
                }
            }
            self.dress(&m.tmdl, project);
            self.renderer().upload_mesh(ModelId(m.id), m.tmdl.to_vec());
        }
        if lo[0] > hi[0] {
            return egui::ColorImage::new(
                [THUMB as usize, THUMB as usize],
                vec![egui::Color32::TRANSPARENT; (THUMB * THUMB) as usize],
            );
        }
        let center = Vec3::new(
            (lo[0] + hi[0]) * 0.5,
            (lo[1] + hi[1]) * 0.5,
            (lo[2] + hi[2]) * 0.5,
        );
        let d = Vec3::new(hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]);
        let radius = (d.dot(d).sqrt() * 0.5).max(0.05);
        let r = self.renderer();
        r.begin_frame(Color::rgba(0, 0, 0, 0));
        let fov = 40f32.to_radians();
        let dist = radius / (fov * 0.5).sin() * 1.08;
        let dir = Vec3::new(0.62, 0.5, -0.6).normalized();
        r.set_camera(&Camera3 {
            eye: center + dir * dist,
            target: center,
            fov_y: fov,
            ..Camera3::DEFAULT
        });
        r.set_light(&DEFAULT_LIGHT);
        for item in items {
            if let Some((id, _)) = &item.model {
                let access = trino_core::scene::NodeAccess::NONE;
                item.draw_with(r, *id, &item.matrix, &item.params, &access);
            }
        }
        r.end_frame();
        let px = r.read_offscreen();
        for item in items {
            if let Some((id, _)) = &item.model {
                r.remove_mesh(*id);
            }
        }
        egui::ColorImage::from_rgba_unmultiplied([THUMB as usize, THUMB as usize], &px)
    }

    /// A surface palette's ball (`mesh` has its `SURF`), in its own tints.
    pub fn palette(
        &mut self,
        project: &Project,
        palette: u32,
        mesh: Vec<u8>,
        tints: [Color; 4],
    ) -> egui::ColorImage {
        let id = ModelId(trino_core::asset_id("__editor/palette"));
        let r = self.renderer();
        project.upload_palettes(r, &[palette]);
        r.upload_mesh(id, mesh);
        let params = ModelParams {
            palette: Some(tints),
            double_sided: true,
            ..ModelParams::DEFAULT
        };
        let picture = self.render(id, Vec3::ZERO, 1.0, &params);
        self.renderer().remove_mesh(id);
        picture
    }

    pub fn material(&mut self, params: &ModelParams) -> egui::ColorImage {
        self.render(self.sphere, Vec3::ZERO, 1.0, params)
    }
}

/// Any PNG (indexed, gray, RGB, RGBA) as RGBA8.
pub fn decode_png_rgba(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let file = std::fs::File::open(path).ok()?;
    let mut dec = png::Decoder::new(std::io::BufReader::new(file));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    let (w, h) = (info.width, info.height);
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => buf
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    Some((w, h, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A temp project with a sprite, a sound, a music track, a real model and
    /// a fake object, all copied from the engine's sample masters.
    fn sample_project() -> (tempfile::TempDir, Project) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let engine = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/shared");
        let shared = root.join("assets/shared");
        for (from, to) in [
            ("sprites/brick.png", "sprites/brick.png"),
            ("sounds/beep.wav", "sounds/beep.wav"),
            ("sounds/win.wav", "music/win.wav"),
            ("models/cube.glb", "models/cube.glb"),
        ] {
            std::fs::create_dir_all(shared.join(to).parent().unwrap()).unwrap();
            std::fs::copy(engine.join(from), shared.join(to)).unwrap();
        }
        std::fs::write(
            root.join("assets/manifest.toml"),
            "version = 1\n\n[sprites.brick]\nfile = \"sprites/brick.png\"\n\n\
             [sounds.beep]\nfile = \"sounds/beep.wav\"\n\n[music.win]\nfile = \"music/win.wav\"\n\n\
             [models.cube]\nfile = \"models/cube.glb\"\n",
        )
        .unwrap();
        let project = Project::new(root);
        project
            .create_proxy(
                "block",
                &Primitive {
                    shape: trino_asset_pipeline::Shape::Box {
                        size: [2.0, 1.0, 4.0],
                    },
                    ..Primitive::default()
                },
            )
            .unwrap();
        (dir, project)
    }

    #[test]
    fn bake_and_load_reads_every_asset_with_its_stats() {
        let (_dir, mut project) = sample_project();
        let log = project.bake_and_load();
        assert_eq!(
            log,
            vec![
                Ok("baked 5 asset(s)".to_string()),
                Ok("loaded 3 asset(s)".to_string())
            ]
        );
        assert_eq!(project.generation, 1);
        assert_eq!(project.sounds, vec!["sounds/beep".to_string()]);
        assert_eq!(project.music, vec!["music/win".to_string()]);
        let brick = &project.sprites["sprites/brick"];
        assert_eq!(brick.rgba.len() as u32, brick.width * brick.height * 4);

        // The fake object knows its parameters; its bounds match its size.
        let block = &project.models["models/block"];
        assert!(block.is_proxy());
        assert_eq!(block.source, "models/proxies/block.prim.ron");
        let size: Vec<f32> = (0..3).map(|k| block.max[k] - block.min[k]).collect();
        assert!(
            (size[0] - 2.0).abs() < 1e-4
                && (size[1] - 1.0).abs() < 1e-4
                && (size[2] - 4.0).abs() < 1e-4,
            "{size:?}"
        );
        assert_eq!(block.tris, 12, "a box is 12 triangles");
        let cube = &project.models["models/cube"];
        assert!(!cube.is_proxy());
        assert!(cube.verts > 0 && cube.tris > 0 && cube.radius > 0.0);
        assert_eq!(
            project.model_bounds()["models/block"],
            (block.min, block.max)
        );

        // Lookups by handle.
        assert_eq!(project.model_by_id(ModelId(cube.id)).unwrap().name, "cube");
        assert!(project.model_by_id(ModelId(1)).is_none());
        let mut found = project.logicals_for_ids(&[brick.id, block.id]);
        found.sort();
        assert_eq!(found, vec!["models/block", "sprites/brick"]);

        // Free names.
        assert_eq!(project.unique_model_name("tree"), "tree");
        assert_eq!(project.unique_model_name("block"), "block-2");

        // One put there by hand, or whose handle is another now.
        let mut other = project.models.remove("models/cube").unwrap();
        let was = std::mem::replace(&mut other.id, 1);
        other.name = "other".into();
        project.models.insert("models/other".into(), other);
        assert_eq!(project.model_by_id(ModelId(1)).unwrap().name, "other");
        assert!(project.model_by_id(ModelId(was)).is_none());
    }

    #[test]
    fn saving_a_fake_object_rebakes_it_in_place() {
        let (_dir, mut project) = sample_project();
        project.bake_and_load();
        let id = project.models["models/block"].id;
        let tall = Primitive {
            shape: trino_asset_pipeline::Shape::Box {
                size: [1.0, 6.0, 1.0],
            },
            ..Primitive::default()
        };
        let model = &project.models["models/block"];
        project.save_proxy(model, &tall).unwrap();
        let report = pipeline::bake_all(
            &project.assets_dir(),
            pipeline::Platform::Pc,
            &project.baked_dir(),
        )
        .unwrap();
        assert_eq!(
            report.changed_ids(),
            vec![id],
            "only the edited model rebakes"
        );
        assert_eq!(project.reload(Some(&[id])).unwrap(), 1);
        let block = &project.models["models/block"];
        assert_eq!(block.id, id, "same handle after the edit");
        assert!((block.max[1] - block.min[1] - 6.0).abs() < 1e-4);
        assert_eq!(block.proxy.as_ref(), Some(&tall));
        assert_eq!(
            project.sounds.len(),
            1,
            "a partial reload keeps the sound list"
        );

        // A model whose source vanished cannot be saved.
        let mut ghost = Project::new(project.root.clone());
        ghost.reload(None).unwrap();
        let mut m = ghost.models.remove("models/block").unwrap();
        m.source = "models/proxies/gone.prim.ron".into();
        assert!(ghost.save_proxy(&m, &tall).is_err());
        // An empty project fails to load instead of panicking.
        let empty = tempfile::tempdir().unwrap();
        let mut none = Project::new(empty.path().to_path_buf());
        let log = none.bake_and_load();
        assert!(log.iter().all(Result::is_err), "{log:?}");
    }

    #[test]
    fn create_proxy_writes_the_prim_and_the_manifest_entry_then_retargets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("assets/shared/models")).unwrap();
        std::fs::write(
            root.join("assets/manifest.toml"),
            "# keep me\nversion = 1\n",
        )
        .unwrap();
        let project = Project::new(root.clone());
        let prim = Primitive::default();
        assert!(project.create_proxy("Bad Name", &prim).is_err());
        let logical = project.create_proxy("crate", &prim).unwrap();
        assert_eq!(logical, "models/crate");
        let file = root.join("assets/shared/models/proxies/crate.prim.ron");
        assert_eq!(Primitive::load(&file).unwrap(), prim);
        let manifest = std::fs::read_to_string(root.join("assets/manifest.toml")).unwrap();
        assert!(manifest.starts_with("# keep me"), "comments preserved");
        assert!(
            project.create_proxy("crate", &prim).is_err(),
            "no duplicates"
        );

        // The whole loop the editor relies on: it bakes like any model...
        let report = pipeline::bake_all(
            &root.join("assets"),
            pipeline::Platform::Pc,
            &root.join("baked"),
        )
        .unwrap();
        assert_eq!(report.entries.len(), 1);

        // ...and swapping in real art keeps the logical path.
        assert!(
            project
                .retarget_model("crate", "models/missing.glb")
                .is_err()
        );
        std::fs::copy(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/shared/models/cube.glb"),
            root.join("assets/shared/models/crate.glb"),
        )
        .unwrap();
        project.retarget_model("crate", "models/crate.glb").unwrap();
        let m = Manifest::load(&root.join("assets/manifest.toml")).unwrap();
        assert_eq!(m.models["crate"].file, "models/crate.glb");
    }

    /// A refusal to declare an asset leaves neither its file nor a change.
    #[test]
    fn a_refused_import_leaves_no_file_behind() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("assets")).unwrap();
        let manifest = root.join("assets/manifest.toml");
        let source = root.join("rock.glb");
        std::fs::write(&source, b"glTF").unwrap();
        let project = Project::new(root.clone());
        let copied = root.join("assets/shared/models/imported/rock.glb");
        for (text, why) in [
            // (A header with a comment is a header.)
            (
                "version = 1\n\n[models.rock] # mine\nfile = \"a.glb\"\n",
                "already exists",
            ),
            // (A second definition of `models`, which only reading it shows.)
            ("version = 1\nmodels = {}\n", "would not load"),
        ] {
            std::fs::write(&manifest, text).unwrap();
            let said = project.import(&source).expect_err(why);
            assert!(said.contains(why), "{said}");
            assert_eq!(std::fs::read_to_string(&manifest).unwrap(), text);
            assert!(!copied.exists(), "{why}: nothing is left of the import");
            let said = project.create_proxy("rock", &Primitive::default());
            assert!(said.expect_err(why).contains(why));
            assert_eq!(std::fs::read_to_string(&manifest).unwrap(), text);
            let proxy = root.join("assets/shared/models/proxies/rock.prim.ron");
            assert!(!proxy.exists(), "{why}: nor of the placeholder");
        }
        std::fs::write(&manifest, "version = 1\n").unwrap();
        let (logical, rel) = project.import(&source).unwrap();
        assert_eq!(
            (logical.as_str(), rel.as_str()),
            ("models/rock", "models/imported/rock.glb")
        );
        assert!(copied.exists());
        let m = Manifest::load(&manifest).unwrap();
        assert_eq!(m.models["rock"].file, rel);
    }

    /// A project of an empty manifest, and the file an import of `rock.glb`
    /// makes, holding `there`.
    fn with_a_file_there(there: &[u8]) -> (tempfile::TempDir, Project, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let file = root.join("assets/shared/models/imported/rock.glb");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, there).unwrap();
        std::fs::write(root.join("assets/manifest.toml"), "version = 1\n").unwrap();
        (dir, Project::new(root), file)
    }

    /// The file dropped on the window may be the one the import would make.
    #[test]
    fn a_file_dropped_from_where_it_belongs_keeps_its_bytes() {
        let (dir, project, file) = with_a_file_there(b"glTF mine");
        project.import(&file).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"glTF mine");
        let manifest = dir.path().join("assets/manifest.toml");
        let m = Manifest::load(&manifest).unwrap();
        assert_eq!(m.models["rock"].file, "models/imported/rock.glb");
        // (The placeholder too: the same bytes are declared as they are.)
        let proxy = dir
            .path()
            .join("assets/shared/models/proxies/crate.prim.ron");
        std::fs::create_dir_all(proxy.parent().unwrap()).unwrap();
        std::fs::write(&proxy, Primitive::default().to_ron()).unwrap();
        project
            .create_proxy("crate", &Primitive::default())
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&proxy).unwrap(),
            Primitive::default().to_ron()
        );
    }

    #[test]
    fn another_file_of_a_name_that_is_taken_is_not_written_over() {
        let (dir, project, file) = with_a_file_there(b"glTF mine");
        let other = dir.path().join("rock.glb");
        std::fs::write(&other, b"glTF theirs").unwrap();
        let manifest = dir.path().join("assets/manifest.toml");
        let said = project.import(&other).expect_err("a file is there");
        assert!(said.contains("does not declare"), "{said}");
        assert!(said.contains("rock.glb"), "{said}");
        assert_eq!(std::fs::read(&file).unwrap(), b"glTF mine");
        let proxy = dir
            .path()
            .join("assets/shared/models/proxies/crate.prim.ron");
        std::fs::create_dir_all(proxy.parent().unwrap()).unwrap();
        std::fs::write(&proxy, "mine").unwrap();
        let said = project.create_proxy("crate", &Primitive::default());
        assert!(said.expect_err("a file").contains("does not declare"));
        assert_eq!(std::fs::read_to_string(&proxy).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(&manifest).unwrap(), "version = 1\n");
    }

    /// (A manifest that is a link to a file of the longest name there is: it
    /// reads and checks, and nothing can be written beside it.)
    #[cfg(unix)]
    #[test]
    fn a_manifest_that_cannot_be_written_takes_back_only_what_the_import_put() {
        let (dir, project, file) = with_a_file_there(b"glTF mine");
        let manifest = dir.path().join("assets/manifest.toml");
        let long = dir.path().join("m".repeat(255));
        std::fs::rename(&manifest, &long).unwrap();
        std::os::unix::fs::symlink(&long, &manifest).unwrap();
        project.import(&file).expect_err("no write");
        assert_eq!(std::fs::read(&file).unwrap(), b"glTF mine", "it was there");
        let other = dir.path().join("moss.glb");
        std::fs::write(&other, b"glTF").unwrap();
        project.import(&other).expect_err("no write");
        assert!(!file.with_file_name("moss.glb").exists(), "it was not");
    }

    /// An edit the bake could not read back is refused with what is wrong, and
    /// the manifest keeps its bytes.
    #[test]
    fn an_edit_that_would_not_load_leaves_the_manifest_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("assets")).unwrap();
        let text = "version = 1\n\n[sprites.hud]\nfile = \"sprites/hud.png\"\n";
        let manifest = root.join("assets/manifest.toml");
        std::fs::write(&manifest, text).unwrap();
        let project = Project::new(root);
        let said = project.set_sprite_icon("sprites/hud", Some("sprites/nowhere"));
        let said = said.expect_err("no such sprite");
        assert!(said.contains("would not load"), "{said}");
        assert_eq!(std::fs::read_to_string(&manifest).unwrap(), text);
    }
}
