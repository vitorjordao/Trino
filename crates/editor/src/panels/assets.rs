//! Assets browser: models (real + fake objects), prefabs, materials,
//! sprites and audio as a searchable tile grid with rendered thumbnails.
//! Click to inspect, double-click to add to the scene (a prefab: to open
//! it, as in Unity), drag onto a view to
//! place it where you drop.
//!
//! Asset groups (issue #56): the chips above the grid filter it by group;
//! dropping a tile on a chip puts the asset in that group, and its context
//! menu toggles each group — the manifest's `groups` line, what `cargo
//! xtask assets group` writes. A tile outside boot shows its group.
//!
//! A project may have thousands of assets (ADR 0111): the list of a tab, its
//! folders and what the search leaves are kept while what they are made from
//! is the same ([`Listing`]), and only the rows of cards in view are laid out.

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use crate::app::{App, AssetSel, Cmd};
use crate::dialogs::Dialog;
use crate::groups::GroupDrag;
use crate::pictures::Picture;
use crate::theme::{self, c, icon};
use crate::viewport::AssetPayload;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AssetTab {
    Models,
    Prefabs,
    Materials,
    Sprites,
    Particles,
    Audio,
}

/// An asset of the list, but for its picture, which is looked up when its
/// card is drawn.
struct Tile {
    sel: Option<AssetSel>,
    /// The manifest asset it is (groups edit it); `None` for prefabs and
    /// materials, whose assets are what groups hold.
    logical: Option<String>,
    payload: Option<AssetPayload>,
    /// Its folders and its name: the logical path, without the tab's own
    /// first word.
    path: String,
    sub: String,
    glyph: &'static str,
    color: Color32,
    badge: Option<&'static str>,
}

/// What the grid lists, made again only when what it is made from changes.
#[derive(Default)]
pub struct Listing {
    /// What `all` and `tree` are made from: the tab, and the revisions of the
    /// project, the library and the particle effects.
    of: Option<(AssetTab, u64, u64, u64)>,
    all: Vec<Tile>,
    tree: Folder,
    /// What `shown` is made from: the search, the folder, the group chip and
    /// the manifest's revision.
    by: Option<(String, String, Option<String>, u64)>,
    /// The cards of the grid, in order: indices into `all`.
    shown: Vec<usize>,
    /// The card with the keyboard or with its menu open (an index into
    /// `all`): laid out wherever the grid is, or it would lose them.
    held: Option<usize>,
    /// What follows the pointer while a card is dragged, which outlives the
    /// card in view.
    carried: Option<String>,
    /// Where the grid was last drawn.
    #[cfg(test)]
    pub area: Option<Rect>,
}

const CARD: Vec2 = Vec2::new(104.0, 128.0);
/// Between two cards, across and down.
const GAP: f32 = 8.0;

/// The id of the card of the asset at `path` in `tab`, the same wherever the
/// grid puts it.
pub fn card_id(tab: AssetTab, path: &str) -> egui::Id {
    egui::Id::new(("asset-card", tab, path))
}

/// Below this width the tabs wrap and the search box gets its own row.
const ONE_ROW_WIDTH: f32 = 640.0;

pub fn ui(app: &mut App, ui: &mut egui::Ui) {
    let one_row = ui.available_width() >= ONE_ROW_WIDTH;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (tab, glyph, name, n) in [
            (
                AssetTab::Models,
                icon::CUBE,
                "Models",
                app.project.own_models().count(),
            ),
            (
                AssetTab::Prefabs,
                icon::PACKAGE,
                "Prefabs",
                app.lib.prefabs.len(),
            ),
            (
                AssetTab::Materials,
                icon::PALETTE,
                "Materials",
                app.lib.materials.len(),
            ),
            (
                AssetTab::Sprites,
                icon::IMAGE,
                "Sprites",
                app.project.sprites.len(),
            ),
            (
                AssetTab::Particles,
                icon::SPARKLE,
                "Particles",
                app.particles.len(),
            ),
            (
                AssetTab::Audio,
                icon::SPEAKER_HIGH,
                "Audio",
                app.project.sounds.len() + app.project.music.len(),
            ),
        ] {
            let on = app.assets_tab == tab;
            let text = RichText::new(format!("{glyph} {name} {n}")).color(if on {
                Color32::WHITE
            } else {
                c::TEXT_WEAK
            });
            let mut b = egui::Button::new(text).min_size(Vec2::new(0.0, 26.0));
            b = if on {
                b.fill(c::ACCENT_SOFT)
            } else {
                b.frame_when_inactive(false)
            };
            if ui.add(b).clicked() {
                app.assets_tab = tab;
            }
        }
        if one_row {
            ui.add_space(8.0);
            search_row(app, ui);
        }
    });
    if !one_row {
        ui.horizontal(|ui| search_row(app, ui));
    }
    groups_strip(app, ui);
    ui.add_space(4.0);
    grid(app, ui);
}

/// Two rows of group chips.
const CHIP_ROWS: f32 = 50.0;

/// The group bar, no taller than what leaves a row of cards to the grid: a
/// project of many groups has rows of chips, which scroll.
fn groups_strip(app: &mut App, ui: &mut egui::Ui) {
    let below = CARD.y + 4.0 + 2.0 * ui.spacing().item_spacing.y;
    let height = (ui.available_height() - below).max(CHIP_ROWS);
    egui::ScrollArea::vertical()
        .id_salt("asset-groups")
        .max_height(height)
        .min_scrolled_height(CHIP_ROWS)
        .auto_shrink([false, true])
        .show(ui, |ui| group_bar(app, ui));
}

/// The group chips: click to filter the grid, drop a tile to move the
/// asset there, and a field to declare a new group.
fn group_bar(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        ui.label(
            RichText::new(format!("{} Groups", icon::STACK))
                .size(11.5)
                .color(c::TEXT_FAINT),
        );
        let mut chips: Vec<(Option<String>, String)> = vec![(None, "All".into())];
        for g in &app.groups.names {
            chips.push((Some(g.clone()), format!("{g} {}", app.groups.count(g))));
        }
        for (group, text) in chips {
            let on = app.groups.filter == group;
            let dragging = group.is_some()
                && (egui::DragAndDrop::has_payload_of_type::<AssetPayload>(ui.ctx())
                    || egui::DragAndDrop::has_payload_of_type::<GroupDrag>(ui.ctx()));
            let mut b = egui::Button::new(RichText::new(&text).size(11.5).color(if on {
                Color32::WHITE
            } else {
                c::TEXT_WEAK
            }))
            .min_size(Vec2::new(0.0, 22.0))
            .corner_radius(CornerRadius::same(99));
            b = if on {
                b.fill(c::ACCENT_SOFT)
            } else if dragging {
                b.fill(c::BG3).stroke(Stroke::new(1.0, c::ACCENT))
            } else {
                b.frame_when_inactive(false)
            };
            let resp = ui.add(b);
            let resp = match &group {
                Some(g) => resp.on_hover_text(format!(
                    "Show `{g}`'s assets · drop an asset here to put it in `{g}`"
                )),
                None => resp.on_hover_text("Every asset"),
            };
            if resp.clicked() {
                app.groups.filter = group.clone();
            }
            let Some(g) = group else { continue };
            let dropped = crate::theme::dropped::<AssetPayload>(&resp)
                .and_then(|p| crate::groups::payload_logical(&p).map(String::from))
                .or_else(|| crate::theme::dropped::<GroupDrag>(&resp).map(|d| d.0.clone()));
            if let Some(logical) = dropped {
                app.cmds.push(Cmd::SetAssetGroups(logical, vec![g]));
            }
        }
        ui.add_space(4.0);
        let field = ui.add(
            egui::TextEdit::singleline(&mut app.groups.new_name)
                .hint_text("new group")
                .desired_width(84.0),
        );
        let name = app.groups.new_name.trim().to_string();
        let valid = trino_asset_pipeline::manifest::edit::valid_name(&name)
            && !app.groups.names.contains(&name);
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let add = ui
            .add_enabled(valid, egui::Button::new(icon::PLUS).small())
            .on_hover_text("Declare the group ([groups.<name>] in the manifest)")
            .on_disabled_hover_text("lowercase letters, digits, - and _; not taken");
        if valid && (add.clicked() || enter) {
            app.cmds.push(Cmd::AddGroup(name));
            app.groups.new_name.clear();
        }
    });
}

/// The search box and the tab's "new" button.
fn search_row(app: &mut App, ui: &mut egui::Ui) {
    {
        let w = (ui.available_width() - 40.0).max(100.0);
        ui.allocate_ui(Vec2::new(w, 26.0), |ui| {
            theme::search_box(ui, &mut app.assets_filter, "Search assets…");
        });
        let (tip, dialog) = match app.assets_tab {
            AssetTab::Models => (
                "New fake object (Shift+A)",
                Some(Dialog::fake_object(&app.project)),
            ),
            AssetTab::Materials => {
                let folder = app.assets_folders.get(&AssetTab::Materials);
                let folder = folder.map_or("", String::as_str);
                ("New material", Some(Dialog::new_material(folder)))
            }
            AssetTab::Particles => {
                if theme::named_icon_button(ui, icon::PLUS, "New particle effect").clicked() {
                    let mut n = 1;
                    while app.particles.contains_key(&format!("effect-{n}")) {
                        n += 1;
                    }
                    app.cmds.push(Cmd::NewParticles(format!("effect-{n}")));
                }
                ("", None)
            }
            _ => ("", None),
        };
        if let Some(d) = dialog
            && theme::icon_button(ui, icon::PLUS, tip).clicked()
        {
            app.cmds.push(Cmd::Open(d));
        }
    }
}

/// Every asset of the tab.
fn list(app: &App) -> Vec<Tile> {
    let mut tiles: Vec<Tile> = Vec::new();
    match app.assets_tab {
        AssetTab::Models => {
            for m in app.project.own_models() {
                tiles.push(Tile {
                    logical: Some(m.logical.clone()),
                    sel: Some(AssetSel::Model(m.logical.clone())),
                    payload: Some(AssetPayload::Model(m.logical.clone())),
                    path: m.name.clone(),
                    sub: format!("{} tris", m.tris),
                    glyph: if m.is_proxy() {
                        icon::GHOST
                    } else {
                        icon::CUBE
                    },
                    color: c::MODEL,
                    badge: if m.is_proxy() {
                        Some(icon::GHOST)
                    } else if m.joints > 0 {
                        Some(icon::FILM_STRIP)
                    } else {
                        None
                    },
                });
            }
        }
        AssetTab::Prefabs => {
            for (l, p) in &app.lib.prefabs {
                let mut parts = 0;
                count(&p.root, &mut parts);
                tiles.push(Tile {
                    logical: None,
                    sel: Some(AssetSel::Prefab(l.clone())),
                    payload: Some(AssetPayload::Prefab(l.clone())),
                    path: l.trim_start_matches("prefabs/").to_string(),
                    sub: format!("{parts} part(s)"),
                    glyph: icon::PACKAGE,
                    color: c::PREFAB,
                    badge: None,
                });
            }
        }
        AssetTab::Materials => {
            for (l, p) in &app.lib.surface_palettes {
                tiles.push(Tile {
                    logical: None,
                    sel: Some(AssetSel::Palette(l.clone())),
                    payload: None,
                    path: l.clone(),
                    sub: format!("{} surface(s)", p.entries.len()),
                    glyph: icon::SWATCHES,
                    color: c::MATERIAL,
                    badge: None,
                });
            }
            for (l, d) in &app.lib.materials {
                tiles.push(Tile {
                    logical: None,
                    sel: Some(AssetSel::Material(l.clone())),
                    payload: Some(AssetPayload::Material(l.clone())),
                    path: l.trim_start_matches("materials/").to_string(),
                    sub: format!("{:?}", d.shading),
                    glyph: icon::PALETTE,
                    color: c::MATERIAL,
                    badge: None,
                });
            }
        }
        AssetTab::Sprites => {
            for s in app.project.sprites.values() {
                tiles.push(Tile {
                    logical: Some(s.logical.clone()),
                    sel: Some(AssetSel::Sprite(s.logical.clone())),
                    payload: Some(AssetPayload::Sprite(s.logical.clone())),
                    path: s.logical.trim_start_matches("sprites/").to_string(),
                    sub: format!("{}×{}", s.width, s.height),
                    glyph: icon::IMAGE,
                    color: c::SPRITE,
                    badge: None,
                });
            }
        }
        AssetTab::Particles => {
            for (name, d) in app.particles.iter() {
                tiles.push(Tile {
                    logical: Some(format!("particles/{name}")),
                    sel: Some(AssetSel::Particles(name.clone())),
                    payload: Some(AssetPayload::Effect(format!("particles/{name}"))),
                    path: name.clone(),
                    sub: format!("max {}", d.max),
                    glyph: icon::SPARKLE,
                    color: c::TRIGGER,
                    badge: None,
                });
            }
        }
        AssetTab::Audio => {
            for (l, music) in app
                .project
                .sounds
                .iter()
                .map(|s| (s, false))
                .chain(app.project.music.iter().map(|s| (s, true)))
            {
                tiles.push(Tile {
                    logical: Some(l.clone()),
                    sel: Some(AssetSel::Audio(l.clone())),
                    payload: None,
                    path: l.clone(),
                    sub: if music {
                        "music".into()
                    } else {
                        "sound".into()
                    },
                    glyph: if music {
                        icon::MUSIC_NOTES
                    } else {
                        icon::SPEAKER_HIGH
                    },
                    color: c::ACCENT_TEXT,
                    badge: None,
                });
            }
        }
    }
    tiles
}

impl Listing {
    /// Make the tab's list and folders again if what they are made from
    /// changed.
    fn refresh(&mut self, app: &mut App) {
        // (Only these two tabs list what the library has: a color dragged in
        // a material does not make the others' again.)
        let lib = match app.assets_tab {
            AssetTab::Prefabs | AssetTab::Materials => app.lib.rev(),
            _ => 0,
        };
        let of = (
            app.assets_tab,
            app.project.generation,
            lib,
            app.particles.rev(),
        );
        if self.of == Some(of) {
            return;
        }
        #[cfg(test)]
        {
            app.tally.listed += 1;
        }
        // (The held card is one of another tab's list, or of an older one.)
        let held = self.held.take().and_then(|i| self.all.get(i));
        let held = held.map(|t| t.sel.clone());
        self.all = list(app);
        self.held = held.and_then(|sel| self.all.iter().position(|t| t.sel == sel));
        self.tree = Folder::of(self.all.iter().map(|t| t.path.as_str()));
        self.of = Some(of);
        self.by = None;
    }

    /// Choose the cards again if the search, the folder or the group changed.
    fn filter(&mut self, app: &mut App) {
        let tab = app.assets_tab;
        let folder = app.assets_folders.get(&tab).cloned().unwrap_or_default();
        let by = (
            app.assets_filter.to_lowercase(),
            folder,
            app.groups.filter.clone(),
            app.groups.rev(),
        );
        if self.by.as_ref() == Some(&by) {
            return;
        }
        #[cfg(test)]
        {
            app.tally.filtered += 1;
        }
        let (needle, folder, group, _) = &by;
        self.shown = (0..self.all.len())
            .filter(|&i| {
                let t = &self.all[i];
                let Some(name) = in_folder(&t.path, folder) else {
                    return false;
                };
                (needle.is_empty() || name.to_lowercase().contains(needle.as_str()))
                    && (group.is_none()
                        || t.logical.as_deref().is_some_and(|l| app.groups.shows(l)))
            })
            .collect();
        self.by = Some(by);
    }
}

/// What a card says of `name`, its path from the folder shown on. A sound's
/// folders are in the tree; the others have a name with theirs until one is
/// picked.
fn card_name(tab: AssetTab, name: &str) -> &str {
    match tab {
        AssetTab::Audio => name.rsplit('/').next().unwrap_or(name),
        _ => name,
    }
}

fn grid(app: &mut App, ui: &mut egui::Ui) {
    // (Taken out of the app, which the cards write to, and put back.)
    let mut listing = std::mem::take(&mut app.assets_listing);
    listed(app, ui, &mut listing);
    carried(ui, &mut listing);
    app.assets_listing = listing;
}

fn listed(app: &mut App, ui: &mut egui::Ui, listing: &mut Listing) {
    listing.refresh(app);
    let tab = app.assets_tab;
    // (A folder whose last file went away shows them all again.)
    if let Some(f) = app.assets_folders.get(&tab)
        && !listing.tree.has(f)
    {
        app.assets_folders.remove(&tab);
    }
    if !listing.tree.below.is_empty() {
        let width = 150.0f32.min(ui.available_width() * 0.4);
        egui::Panel::left("asset-folders")
            .default_size(width)
            .min_size(80.0)
            .max_size(ui.available_width() * 0.6)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                right: 6,
                ..egui::Margin::ZERO
            }))
            .show(ui, |ui| folders(app, ui, tab, &listing.tree));
    }
    listing.filter(app);

    if listing.shown.is_empty() {
        let (title, hint) = match (app.assets_tab, &app.groups.filter) {
            (AssetTab::Prefabs | AssetTab::Materials, Some(_)) => (
                "Not in groups",
                "Groups hold the models and sprites prefabs and materials use",
            ),
            (_, Some(_)) => (
                "Nothing in this group here",
                "Drop an asset on the group's chip, or pick All",
            ),
            _ => match app.assets_tab {
                AssetTab::Prefabs => (
                    "No prefabs",
                    "Right-click an entity › Create prefab from this",
                ),
                AssetTab::Materials => ("No materials", "Press + to create one"),
                AssetTab::Particles => ("No particle effects", "Press + to create one"),
                AssetTab::Models => (
                    "No models",
                    "Press + for a fake object, or add a .glb to the manifest",
                ),
                _ => ("Nothing here", "Declare assets in assets/manifest.toml"),
            },
        };
        theme::empty_state(ui, icon::FOLDER_OPEN, title, hint);
        return;
    }
    cards(app, ui, listing);
}

/// The grid: every card has its place, and the rows in view are laid out,
/// with one more on each side for the keyboard to step into, and the held
/// card's.
fn cards(app: &mut App, ui: &mut egui::Ui, listing: &mut Listing) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show_viewport(ui, |ui, view| {
            #[cfg(test)]
            {
                listing.area = Some(ui.clip_rect());
            }
            let cols = ((ui.available_width() + GAP) / (CARD.x + GAP))
                .floor()
                .max(1.0) as usize;
            let rows = listing.shown.len().div_ceil(cols);
            // (A row, the space under it and the layout's own.)
            let pitch = CARD.y + GAP + ui.spacing().item_spacing.y;
            ui.set_height(pitch * rows as f32);
            let area = ui.max_rect();

            let mut first = (view.min.y / pitch).floor().max(0.0) as usize;
            let mut end = (view.max.y / pitch).ceil() as usize + 1;
            if end > rows {
                first = rows.saturating_sub(end - first);
                end = rows;
            }
            let mut laid: Vec<usize> = (first.saturating_sub(1)..(end + 1).min(rows)).collect();
            let held = listing.held.take();
            if let Some(at) = held.and_then(|h| listing.shown.iter().position(|&i| i == h)) {
                let row = at / cols;
                laid.extend(row.saturating_sub(1)..(row + 2).min(rows));
                // (In order: the Tab key goes as the cards are laid out.)
                laid.sort_unstable();
                laid.dedup();
            }

            let tab = app.assets_tab;
            let folder = app.assets_folders.get(&tab).cloned().unwrap_or_default();
            for row in laid {
                let top = area.top() + row as f32 * pitch;
                let rect = Rect::from_min_size(
                    Pos2::new(area.left(), top),
                    Vec2::new(area.width(), CARD.y),
                );
                let salted = egui::UiBuilder::new().id_salt(("asset-row", row));
                ui.scope_builder(salted.max_rect(rect), |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = GAP;
                        let from = row * cols;
                        let to = (from + cols).min(listing.shown.len());
                        for at in from..to {
                            let i = listing.shown[at];
                            let t = &listing.all[i];
                            let name = in_folder(&t.path, &folder).unwrap_or(&t.path);
                            let did = tile(app, ui, t, card_name(tab, name));
                            if did.held {
                                listing.held = Some(i);
                            }
                            if did.carried.is_some() {
                                listing.carried = did.carried;
                            }
                        }
                    });
                });
            }
        });
}

/// The label that follows the pointer while a card is carried.
fn carried(ui: &mut egui::Ui, listing: &mut Listing) {
    let Some(what) = &listing.carried else {
        return;
    };
    if !egui::DragAndDrop::has_payload_of_type::<AssetPayload>(ui.ctx())
        || !ui.input(|i| i.pointer.any_down())
    {
        listing.carried = None;
        return;
    }
    if let Some(pos) = ui.ctx().pointer_interact_pos() {
        egui::Area::new(egui::Id::new("asset-carried"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pos + Vec2::new(12.0, 8.0))
            .interactable(false)
            .show(ui.ctx(), |ui| {
                theme::pill(ui, what, Color32::WHITE, c::ACCENT);
            });
    }
}

/// What `folder` holds of `path`: the rest of it. All of it for no folder.
fn in_folder<'a>(path: &'a str, folder: &str) -> Option<&'a str> {
    if folder.is_empty() {
        return Some(path);
    }
    path.strip_prefix(folder)?.strip_prefix('/')
}

/// The folders of a tab's logical paths, and how many assets are in each and
/// below it.
#[derive(Default, Debug, PartialEq)]
struct Folder {
    count: usize,
    below: std::collections::BTreeMap<String, Folder>,
}

impl Folder {
    /// Whether an asset is in `folder` or below it.
    fn has(&self, folder: &str) -> bool {
        folder
            .split('/')
            .try_fold(self, |at, name| at.below.get(name))
            .is_some()
    }

    fn of<'a>(paths: impl Iterator<Item = &'a str>) -> Folder {
        let mut root = Folder::default();
        for path in paths {
            root.count += 1;
            let mut at = &mut root;
            let mut names = path.split('/').peekable();
            while let Some(name) = names.next() {
                if names.peek().is_none() {
                    break; // the asset itself
                }
                at = at.below.entry(name.to_string()).or_default();
                at.count += 1;
            }
        }
        root
    }
}

/// The folder tree beside the grid (issue #336): a click shows that folder
/// alone.
fn folders(app: &mut App, ui: &mut egui::Ui, tab: AssetTab, tree: &Folder) {
    let now = app.assets_folders.get(&tab).cloned().unwrap_or_default();
    let mut to = None;
    egui::ScrollArea::vertical()
        .id_salt("asset-folders")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let all = format!("{}  All folders {}", icon::FOLDER_OPEN, tree.count);
            if folder_row(ui, now.is_empty(), all).clicked() {
                to = Some(String::new());
            }
            folder_rows(ui, tab, &now, "", tree, &mut to);
        });
    match to {
        Some(f) if f.is_empty() => {
            app.assets_folders.remove(&tab);
        }
        Some(f) => {
            app.assets_folders.insert(tab, f);
        }
        None => {}
    }
}

fn folder_rows(
    ui: &mut egui::Ui,
    tab: AssetTab,
    now: &str,
    at: &str,
    folder: &Folder,
    to: &mut Option<String>,
) {
    for (name, below) in &folder.below {
        let path = match at {
            "" => name.clone(),
            _ => format!("{at}/{name}"),
        };
        let text = format!("{}  {name} {}", icon::FOLDER, below.count);
        let row = |ui: &mut egui::Ui| {
            if folder_row(ui, now == path, text).clicked() {
                *to = Some(path.clone());
            }
        };
        if below.below.is_empty() {
            // (As far in as a folder with an arrow.)
            ui.horizontal(|ui| {
                ui.add_space(ui.spacing().indent);
                row(ui);
            });
            continue;
        }
        let id = ui.make_persistent_id(("asset-folder", tab, &path));
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
            .show_header(ui, row)
            .body(|ui| folder_rows(ui, tab, now, &path, below, to));
    }
}

fn folder_row(ui: &mut egui::Ui, on: bool, text: String) -> egui::Response {
    let text = RichText::new(text).size(12.0);
    ui.add(egui::Button::selectable(on, text).truncate())
}

fn count(e: &trino_scene::Entity, n: &mut usize) {
    *n += 1;
    for c in &e.children {
        count(c, n);
    }
}

/// What a card tells the grid.
struct Did {
    /// It has the keyboard, or its menu is open.
    held: bool,
    /// A drag began on it: what follows the pointer.
    carried: Option<String>,
}

/// Say the asset is shown with its picture, to have it made.
fn ask(app: &App, sel: Option<&AssetSel>) {
    let picture = match sel {
        Some(AssetSel::Model(l)) => Picture::Model(l.clone()),
        Some(AssetSel::Sprite(l)) => Picture::Sprite(l.clone()),
        Some(AssetSel::Prefab(l)) => Picture::Prefab(l.clone()),
        Some(AssetSel::Material(l)) => Picture::Material(l.clone()),
        Some(AssetSel::Particles(_) | AssetSel::Audio(_) | AssetSel::Palette(_)) | None => return,
    };
    app.wanted.want(picture);
}

/// The picture of an asset, when it has been made.
fn picture(app: &App, sel: &AssetSel) -> Option<egui::TextureId> {
    let made = match sel {
        AssetSel::Model(l) => app.project.models.get(l)?.thumb.as_ref(),
        AssetSel::Sprite(l) => app.project.sprites.get(l)?.thumb.as_ref(),
        AssetSel::Prefab(l) => app.prefab_thumbs.get(l).map(|(_, t)| t),
        AssetSel::Material(l) => app.material_thumbs.get(l).map(|(_, t)| t),
        AssetSel::Particles(_) | AssetSel::Audio(_) | AssetSel::Palette(_) => None,
    };
    made.map(egui::TextureHandle::id)
}

fn tile(app: &mut App, ui: &mut egui::Ui, t: &Tile, name: &str) -> Did {
    #[cfg(test)]
    {
        app.tally.cards += 1;
    }
    let size = CARD;
    let (_, rect) = ui.allocate_space(size);
    let id = card_id(app.assets_tab, &t.path);
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    // (The keyboard stepped on a card out of view: show it.)
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
    let selected = t.sel.is_some() && app.asset_sel == t.sel;
    let hov = ui.ctx().animate_bool_with_time(id, resp.hovered(), 0.12);
    let sel = ui
        .ctx()
        .animate_bool_with_time(id.with("s"), selected, 0.15);
    // (A card laid out out of view asks for nothing.)
    if ui.is_rect_visible(rect) {
        ask(app, t.sel.as_ref());
    }
    let painter = ui.painter().clone();
    let lift = hov * 2.0;
    let r = rect.translate(Vec2::new(0.0, -lift));
    painter.rect(
        r,
        CornerRadius::same(10),
        theme::mix(
            theme::mix(c::BG2.gamma_multiply(0.6), c::BG3, hov),
            c::ACCENT_SOFT,
            sel,
        ),
        Stroke::new(1.0, theme::mix(c::BORDER, c::ACCENT, sel.max(hov * 0.4))),
        egui::StrokeKind::Inside,
    );
    let img = Rect::from_min_size(
        r.min + Vec2::new(8.0, 8.0),
        Vec2::new(size.x - 16.0, size.x - 16.0),
    );
    painter.rect_filled(img, CornerRadius::same(7), c::BG0);
    match t.sel.as_ref().and_then(|s| picture(app, s)) {
        Some(tex) => {
            painter.image(
                tex,
                img.shrink(2.0),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            painter.text(
                img.center(),
                egui::Align2::CENTER_CENTER,
                t.glyph,
                egui::FontId::proportional(30.0),
                t.color.gamma_multiply(0.8),
            );
        }
    }
    // Outside boot: the group it loads with.
    let groups = t.logical.as_deref().map(|l| app.groups.of(l));
    if let Some(g) = groups
        .as_ref()
        .filter(|g| !g.iter().any(|x| x == trino_asset_pipeline::groups::BOOT))
    {
        let text = if g.len() > 1 {
            format!("{} +{}", g[0], g.len() - 1)
        } else {
            g[0].clone()
        };
        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(9.5), Color32::WHITE);
        let w = galley.size().x.min(img.width() - 12.0) + 8.0;
        let pill = Rect::from_min_size(img.left_top() + Vec2::new(4.0, 4.0), Vec2::new(w, 14.0));
        painter.rect_filled(pill, CornerRadius::same(99), c::ACCENT.gamma_multiply(0.85));
        painter.with_clip_rect(pill.shrink(1.0)).galley(
            pill.left_top() + Vec2::new(4.0, (14.0 - galley.size().y) * 0.5),
            galley,
            Color32::WHITE,
        );
    }
    if let Some(b) = t.badge {
        let p = img.right_top() + Vec2::new(-12.0, 12.0);
        painter.circle_filled(p, 10.0, c::BG1);
        painter.text(
            p,
            egui::Align2::CENTER_CENTER,
            b,
            egui::FontId::proportional(12.0),
            c::ACCENT_TEXT,
        );
    }
    let name_rect = Rect::from_min_size(
        Pos2::new(r.min.x + 6.0, img.max.y + 4.0),
        Vec2::new(size.x - 12.0, 18.0),
    );
    ui.put(
        name_rect,
        egui::Label::new(RichText::new(name).size(12.5).color(c::TEXT))
            .truncate()
            .selectable(false),
    );
    painter.text(
        Pos2::new(r.center().x, name_rect.max.y + 6.0),
        egui::Align2::CENTER_CENTER,
        &t.sub,
        egui::FontId::proportional(10.5),
        c::TEXT_FAINT,
    );

    // Unity opens a prefab on a double-click (Prefab Mode); anything else
    // a scene can hold is added to it. A material is on a model, not in the
    // scene.
    let prefab = match &t.sel {
        Some(AssetSel::Prefab(l)) => Some(l.clone()),
        _ => None,
    };
    let material = matches!(t.payload, Some(AssetPayload::Material(_)));
    let adds = t.payload.clone().filter(|_| !material);
    let resp = resp.on_hover_text(match (&t.payload, &prefab) {
        _ if material => format!("{name}\nDrag onto a surface · Alt: the whole model"),
        (_, Some(_)) => format!("{name}\nDouble-click to open · drag onto a view to place"),
        (Some(_), None) => format!("{name}\nDouble-click to add · drag onto a view to place"),
        (None, None) => name.to_string(),
    });
    if resp.clicked()
        && let Some(s) = &t.sel
    {
        app.cmds.push(Cmd::SelectAsset(s.clone()));
    }
    if resp.double_clicked() {
        if let Some(l) = prefab {
            app.cmds.push(Cmd::EditPrefab(l));
        } else if let Some(p) = &adds {
            app.cmds.push(Cmd::AddAsset(p.clone(), None));
        }
    }
    let mut carried = None;
    if resp.drag_started() {
        match (&t.payload, &t.logical) {
            (Some(p), _) => {
                carried = Some(format!("{} {}", t.glyph, p.label()));
                resp.dnd_set_drag_payload(p.clone());
            }
            // No scene to drop it in: a group chip still takes it.
            (None, Some(l)) => resp.dnd_set_drag_payload(GroupDrag(l.clone())),
            (None, None) => {}
        }
    }
    let sel = t.sel.clone();
    let logical = t.logical.clone();
    resp.context_menu(|ui| {
        if let (Some(l), Some(now)) = (&logical, &groups) {
            ui.menu_button(format!("{}  Groups", icon::STACK), |ui| {
                for g in app.groups.names.clone() {
                    let mut on = now.contains(&g);
                    if ui.checkbox(&mut on, &g).changed() {
                        let mut next: Vec<String> =
                            now.iter().filter(|x| **x != g).cloned().collect();
                        if on {
                            next.push(g.clone());
                        }
                        // Boot plus another group is boot: picking a
                        // group drops boot, and boot alone resets.
                        if on && g == trino_asset_pipeline::groups::BOOT {
                            next = Vec::new();
                        } else if on {
                            next.retain(|x| x != trino_asset_pipeline::groups::BOOT);
                        }
                        app.cmds.push(Cmd::SetAssetGroups(l.clone(), next));
                    }
                }
            });
        }
        if let Some(p) = &adds
            && ui.button(format!("{}  Add to scene", icon::PLUS)).clicked()
        {
            app.cmds.push(Cmd::AddAsset(p.clone(), None));
        }
        if let Some(AssetSel::Prefab(l)) = &sel
            && ui
                .button(format!("{}  Edit prefab", icon::PENCIL_SIMPLE))
                .clicked()
        {
            app.cmds.push(Cmd::EditPrefab(l.clone()));
        }
        if let Some(AssetSel::Prefab(l)) = &sel
            && ui
                .button(format!("{}  Create variant…", icon::GIT_BRANCH))
                .clicked()
        {
            let of = crate::app::VariantOf::Prefab(l.clone());
            app.cmds.push(Cmd::Open(Dialog::make_variant(of, l)));
        }
        if let Some(AssetSel::Material(l)) = &sel
            && ui.button(format!("{}  Duplicate", icon::COPY)).clicked()
        {
            let def = app.lib.materials.get(l).cloned().unwrap_or_default();
            app.cmds.push(Cmd::Open(Dialog::new_material_from(def)));
        }
        if let Some(s) = &sel {
            let path = match s {
                AssetSel::Model(l)
                | AssetSel::Material(l)
                | AssetSel::Prefab(l)
                | AssetSel::Sprite(l)
                | AssetSel::Audio(l)
                | AssetSel::Palette(l) => l.clone(),
                AssetSel::Particles(n) => format!("particles/{n}"),
            };
            if ui
                .button(format!("{}  Copy logical path", icon::COPY))
                .clicked()
            {
                ui.ctx().copy_text(path);
            }
        }
    });
    Did {
        held: resp.has_focus() || resp.context_menu_opened(),
        carried,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_follow_the_logical_paths() {
        let paths = ["wood", "props/bark", "props/metal/rust", "walls/brick"];
        let tree = Folder::of(paths.into_iter());
        assert_eq!(tree.count, 4);
        let below: Vec<_> = tree.below.iter().map(|(n, f)| (&**n, f.count)).collect();
        assert_eq!(below, [("props", 2), ("walls", 1)]);
        assert_eq!(tree.below["props"].below["metal"].count, 1);
        assert_eq!(Folder::of(["a", "b"].into_iter()).below.len(), 0);

        assert_eq!(in_folder("props/bark", ""), Some("props/bark"));
        assert_eq!(in_folder("props/bark", "props"), Some("bark"));
        assert_eq!(in_folder("props/metal/rust", "props/metal"), Some("rust"));
        // Not a folder that begins with the same letters.
        assert_eq!(in_folder("props-old/bark", "props"), None);
        assert_eq!(in_folder("props", "props"), None);
    }
}
