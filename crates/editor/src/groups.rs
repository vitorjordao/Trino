//! Asset groups and RAM in the editor (issue #56, ADR 0022): the manifest's
//! groups, which the Assets panel's chips filter by and take drops on, which
//! the scene settings' `requires` and a cell's groups pick from, and the
//! memory plans the Memory tab draws — the numbers `cargo xtask assets
//! report` prints, measured on a worker keyed on the manifest. Edits are
//! the same text lines `cargo xtask assets group` writes.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::{self, RichText};
use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::memory::{self, MemoryPlan};
use trino_core::HwTier;

/// The console tiers the Memory tab measures (the ones with a RAM ceiling),
/// in the order it shows them.
pub const TIERS: [(trino_asset_pipeline::Platform, HwTier); 4] = [
    (trino_asset_pipeline::Platform::N64, HwTier::Base),
    (trino_asset_pipeline::Platform::N64, HwTier::Expanded),
    (trino_asset_pipeline::Platform::N3ds, HwTier::Base),
    (trino_asset_pipeline::Platform::N3ds, HwTier::Expanded),
];

type Plans = Result<Vec<MemoryPlan>, String>;

pub struct Groups {
    /// Hash of the manifest text the rest was read from.
    key: u64,
    pub manifest: Option<Arc<Manifest>>,
    /// `boot` first, then the declared groups.
    pub names: Vec<String>,
    /// Each asset's groups, by logical path (`["boot"]` when it names none).
    of: BTreeMap<String, Vec<String>>,
    /// How many assets each group holds.
    counts: BTreeMap<String, usize>,
    /// The Assets panel's group chip (`None`: every asset).
    pub filter: Option<String>,
    /// The "New group" field.
    pub new_name: String,
    plans: Option<(u64, Plans)>,
    pending: Option<(u64, Receiver<Plans>)>,
    /// `assets check`'s scene problems, for (scene, library, manifest key).
    problems: Option<(crate::kept::Content, Vec<String>)>,
    problems_job: crate::later::Later<Vec<String>>,
}

impl Groups {
    /// `filter`: the `TRINO_EDITOR_ASSET_GROUP` hook's chip.
    pub fn new(filter: Option<String>) -> Self {
        Groups {
            key: 0,
            manifest: None,
            names: vec![trino_asset_pipeline::groups::BOOT.to_string()],
            of: BTreeMap::new(),
            counts: BTreeMap::new(),
            filter,
            new_name: String::new(),
            plans: None,
            pending: None,
            problems: None,
            problems_job: Default::default(),
        }
    }

    /// Follow the manifest (once a frame: an edit here, an agent's edit or
    /// `cargo xtask assets group` all show at once).
    pub fn sync(&mut self, manifest_path: &Path) {
        let text = std::fs::read_to_string(manifest_path).unwrap_or_default();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        let key = h.finish();
        if key == self.key {
            return;
        }
        self.key = key;
        // The last good manifest stays while a hand edit is half-typed.
        if let Ok(m) = Manifest::load(manifest_path) {
            self.names = m.group_names();
            self.of = m
                .logicals()
                .into_iter()
                .map(|l| {
                    let g = m.groups_of(&l);
                    (l, g)
                })
                .collect();
            self.counts.clear();
            for group in self.of.values().flatten() {
                *self.counts.entry(group.clone()).or_default() += 1;
            }
            self.manifest = Some(Arc::new(m));
        }
        if self
            .filter
            .as_ref()
            .is_some_and(|f| !self.names.contains(f))
        {
            self.filter = None;
        }
    }

    /// `logical`'s groups (`["boot"]` when it names none or is unknown).
    pub fn of(&self, logical: &str) -> Vec<String> {
        self.of
            .get(logical)
            .cloned()
            .unwrap_or_else(|| vec![trino_asset_pipeline::groups::BOOT.to_string()])
    }

    /// Whether `logical` shows under the current chip.
    pub fn shows(&self, logical: &str) -> bool {
        self.filter
            .as_ref()
            .is_none_or(|f| self.of(logical).contains(f))
    }

    /// How many assets `group` holds.
    pub fn count(&self, group: &str) -> usize {
        self.counts.get(group).copied().unwrap_or(0)
    }

    /// Another one for another manifest.
    pub fn rev(&self) -> u64 {
        self.key
    }

    /// The memory plans of [`TIERS`], measured on a worker when the
    /// manifest moved (`generation`: a rebake); the last ones stay shown
    /// meanwhile. `None` until the first measurement lands.
    pub fn plans(
        &mut self,
        ctx: &egui::Context,
        assets: &Path,
        generation: u64,
    ) -> Option<&Result<Vec<MemoryPlan>, String>> {
        let key = self.key ^ generation.rotate_left(32);
        let stale = self.plans.as_ref().is_none_or(|(k, _)| *k != key);
        let running = self.pending.as_ref().is_some_and(|(k, _)| *k == key);
        if stale && !running {
            let (tx, rx) = channel();
            let (assets, ctx2) = (assets.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                let plans = TIERS
                    .iter()
                    .map(|(p, t)| memory::plan(&assets, *p, *t))
                    .collect();
                let _ = tx.send(plans);
                ctx2.request_repaint();
            });
            self.pending = Some((key, rx));
        }
        if let Some((k, rx)) = &self.pending {
            match rx.try_recv() {
                Ok(p) => {
                    self.plans = Some((*k, p));
                    self.pending = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.pending = None,
            }
        }
        self.plans.as_ref().map(|(_, p)| p)
    }

    /// No thread works on the problems.
    #[cfg(test)]
    pub fn idle(&self) -> bool {
        self.problems_job.idle()
    }

    /// How often a panel asked for them.
    #[cfg(test)]
    pub fn asked(&self) -> u64 {
        self.problems_job.asked
    }

    /// What `cargo xtask assets check` says about `scene`'s groups
    /// (`trino_asset_pipeline::groups::scene_problems`), again only when
    /// the scene, the library or the manifest moved; a large scene's come
    /// from a thread.
    pub fn scene_problems(
        &mut self,
        ctx: &egui::Context,
        doc: &crate::doc::Doc,
        lib: &crate::changes::Noted<trino_scene::Library>,
    ) -> Vec<String> {
        use trino_asset_pipeline::groups::scene_problems;
        let key = (doc.rev(), lib.rev(), self.key);
        if self.problems_job.turn_to(doc.id()) {
            self.problems = None;
        }
        let have = self.problems.as_ref().map(|p| p.0);
        if let Some(m) = &self.manifest
            && doc.entities() > crate::later::IN_FRAME
        {
            let made = self.problems_job.frame(ctx, key, have, || {
                let (scene, lib, m) = (doc.whole().into_owned(), (**lib).clone(), m.clone());
                move || scene_problems(&scene, &lib, &m)
            });
            if made.is_some() {
                self.problems = made;
            }
        } else if have != Some(key) {
            let made = |m: &Arc<Manifest>| scene_problems(&doc.whole(), lib, m);
            self.problems = Some((key, self.manifest.as_ref().map_or_else(Vec::new, made)));
        }
        self.problems
            .as_ref()
            .map(|(_, p)| p.clone())
            .unwrap_or_default()
    }

    /// The last measured plans, when they measured (the Game view's HUD
    /// line; [`plans`](Self::plans) keeps them fresh).
    pub fn ready_plans(&self) -> Option<&[MemoryPlan]> {
        self.plans
            .as_ref()
            .and_then(|(_, p)| p.as_ref().ok())
            .map(Vec::as_slice)
    }

    /// Whether plans have landed and none is being measured (tests wait on
    /// it after the tab drew once).
    #[cfg(test)]
    pub fn measured(&self) -> bool {
        self.pending.is_none() && self.plans.is_some()
    }

    /// Whether a measurement is running (the tab says so).
    pub fn measuring(&self) -> bool {
        self.pending.is_some()
    }
}

/// The logical path an Assets tile edits groups of, for the payloads a
/// chip takes (prefabs have no groups: their parts' assets do).
pub fn payload_logical(p: &crate::viewport::AssetPayload) -> Option<&str> {
    match p {
        crate::viewport::AssetPayload::Model(l)
        | crate::viewport::AssetPayload::Sprite(l)
        | crate::viewport::AssetPayload::Effect(l) => Some(l),
        crate::viewport::AssetPayload::Prefab(_) | crate::viewport::AssetPayload::Material(_) => {
            None
        }
    }
}

/// What a tile without a scene payload (a sound, a track) carries while
/// dragged onto a group chip.
#[derive(Clone, Debug)]
pub struct GroupDrag(pub String);

/// One toggle chip per group of `names`, those in `picked` on, `fixed` ones
/// on and locked (boot in a scene's `requires`). The new list (in `names`'
/// order) when one was clicked.
pub fn toggles(
    ui: &mut egui::Ui,
    id: &str,
    names: &[String],
    picked: &[String],
    fixed: &[&str],
) -> Option<Vec<String>> {
    use crate::theme::{c, icon};
    let mut out = None;
    ui.horizontal_wrapped(|ui| {
        // Whole chips on the next line, never cut (a `theme::prop` row
        // truncates).
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
        for g in names {
            let locked = fixed.contains(&g.as_str());
            let on = locked || picked.contains(g);
            let text = RichText::new(if on {
                format!("{} {g}", icon::CHECK)
            } else {
                g.clone()
            })
            .size(11.5)
            .color(if on {
                egui::Color32::WHITE
            } else {
                c::TEXT_WEAK
            });
            let b = egui::Button::new(text)
                .corner_radius(egui::CornerRadius::same(99))
                .fill(if on { c::ACCENT_SOFT } else { c::BG2 });
            // Added straight to the wrapping row: a scope around each chip
            // (`push_id`) starts at the cursor whatever the chip's width, so
            // a row with more chips than fit ran past the panel.
            let resp = ui
                .add_enabled(!locked, b)
                .on_disabled_hover_text("always loaded");
            if resp.clicked() {
                let next = names
                    .iter()
                    .filter(|n| {
                        let was = fixed.contains(&n.as_str()) || picked.contains(n);
                        if *n == g { !was } else { was }
                    })
                    .cloned()
                    .collect();
                out = Some(next);
            }
        }
        // Named in the file but not declared: shown, to take off.
        for g in picked.iter().filter(|g| !names.contains(g)) {
            let resp = ui
                .push_id((id, g, "unknown"), |ui| {
                    ui.add(
                        egui::Button::new(
                            RichText::new(format!("{} {g}", icon::WARNING))
                                .size(11.5)
                                .color(c::WARN),
                        )
                        .corner_radius(egui::CornerRadius::same(99)),
                    )
                })
                .inner
                .on_hover_text("not declared in the manifest: click to remove");
            if resp.clicked() {
                out = Some(picked.iter().filter(|x| *x != g).cloned().collect());
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::Noted;
    use trino_scene::{Entity, Library, ModelComponent, Prefab, PrefabInstance, Scene};

    /// A prefab changed on disk changes the problems of a scene that places
    /// it, with no edit of the scene.
    #[test]
    fn the_problems_follow_the_library() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("manifest.toml");
        let text = "version = 1\n[groups.cave]\n[models.bat]\nfile = \"bat.glb\"\n\
                    groups = [\"cave\"]\n";
        std::fs::write(&file, text).unwrap();
        let mut groups = Groups::new(None);
        groups.sync(&file);
        assert!(groups.manifest.is_some());

        let mut scene = Scene::new("s");
        let mut placed = Entity::new("placed");
        placed.prefab = Some(PrefabInstance::new("prefabs/p"));
        scene.entities = vec![placed];
        let text = scene.to_ron();
        let doc = crate::doc::Doc::scene("scenes/s.scene.ron".into(), scene, text);
        let mut lib = Noted::new(Library::default());
        let empty = Prefab::new(Entity::new("P"));
        lib.prefabs.insert("prefabs/p".into(), empty.clone());
        let ctx = egui::Context::default();
        let none: [String; 0] = [];
        assert_eq!(groups.scene_problems(&ctx, &doc, &lib), none);

        let bat = Entity::new("P").with_model(ModelComponent::new("models/bat"));
        lib.prefabs.insert("prefabs/p".into(), Prefab::new(bat));
        let said = groups.scene_problems(&ctx, &doc, &lib);
        assert!(
            said.len() == 1 && said[0].contains("models/bat"),
            "{said:?}"
        );
        lib.prefabs.insert("prefabs/p".into(), empty);
        assert_eq!(groups.scene_problems(&ctx, &doc, &lib), none);
    }
}
