//! The fields of the Inspector that name something else: an entity, a block,
//! an asset (issue #330). A list with a search box, a place to drop what is
//! dragged from the Hierarchy or the Assets panel, and a button that goes to
//! what is named.
//!
//! A scene may have ten thousand entities. Their names are worked out when a
//! list first opens and kept ([`Names`]) until the scene has others; what is
//! typed filters them once; only the rows in view are laid out.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{self, RichText};
use trino_core::Mat34;
use trino_scene::props::numbered;
use trino_scene::schema::PropsSchema;
use trino_scene::{BlockRef, DrawItem, PropsComponent, Resolved};

use crate::app::{AssetSel, Cmd};
use crate::groups::GroupDrag;
use crate::panels::hierarchy::RowDrag;
use crate::theme::{self, c, icon, several};
use crate::viewport::AssetPayload;

/// The options of a list: each one's text, and what it is.
pub type List<T> = Arc<Vec<(String, T)>>;

/// The entities and blocks of a scene that references can name: lists as long
/// as it, each made when one first opens and kept until an entity or a block
/// may be another one (then the app starts this anew).
pub struct Names {
    /// Another number than any other's.
    rev: u64,
    entities: OnceCell<List<()>>,
    /// By their kind.
    blocks: OnceCell<HashMap<String, List<BlockRef>>>,
}

impl Default for Names {
    fn default() -> Names {
        Names {
            rev: crate::changes::new_rev(),
            entities: OnceCell::new(),
            blocks: OnceCell::new(),
        }
    }
}

/// What the reference and asset pickers offer.
pub struct Choices<'a> {
    /// Logical paths (`models/boar`).
    pub assets: Vec<String>,
    pub scene: &'a Resolved,
    pub names: &'a Names,
    /// The root's name in a prefab's own document: references are relative
    /// to it there.
    pub prefab_root: Option<String>,
    /// What the buttons beside the fields ask the app for.
    pub asked: RefCell<Vec<Cmd>>,
    /// Where the entity is, for what is measured in the scene.
    pub place: Option<Mat34>,
}

impl Choices<'_> {
    /// The nodes a reference can name, as it names them (`gameplay/exit`,
    /// `./post`).
    fn nodes(&self) -> impl Iterator<Item = (String, &DrawItem)> {
        let nodes = self.scene.items.iter().filter(|i| i.exported());
        nodes.filter_map(move |i| match &self.prefab_root {
            None => Some((i.name.clone(), i)),
            Some(root) => match i.name.strip_prefix(root.as_str())? {
                "" => Some((".".to_string(), i)),
                rest => Some((format!(".{rest}"), i)),
            },
        })
    }

    pub fn entities(&self) -> List<()> {
        let all = self.names.entities.get_or_init(|| {
            #[cfg(test)]
            work::add(&work::NAMES);
            let mut names: Vec<String> = self.nodes().map(|(name, _)| name).collect();
            names.sort();
            names.dedup();
            plain(names)
        });
        all.clone()
    }

    /// The blocks of `kind` a reference can point at, in the scene's order.
    pub fn blocks(&self, kind: &str) -> List<BlockRef> {
        let all = self.names.blocks.get_or_init(|| {
            #[cfg(test)]
            work::add(&work::NAMES);
            let mut all = HashMap::<String, Vec<(String, BlockRef)>>::new();
            for (entity, item) in self.nodes() {
                for (nth, p) in numbered(item.blocks()) {
                    let entity = entity.clone();
                    let to = BlockRef { entity, nth };
                    let to = (block_text(&to), to);
                    match all.get_mut(&p.kind) {
                        Some(of_kind) => of_kind.push(to),
                        None => drop(all.insert(p.kind.clone(), vec![to])),
                    }
                }
            }
            all.into_iter().map(|(k, l)| (k, Arc::new(l))).collect()
        });
        all.get(kind).cloned().unwrap_or_default()
    }

    /// How a reference names the entity at `path`, a row of the Hierarchy; an
    /// error says why none can. (A name leads to the first entity that has
    /// it, so the second is out of reach.)
    pub fn name_of(&self, path: &[usize]) -> Result<String, String> {
        // (Of an instance's items, the first is the entity itself.)
        let own = self.nodes().find(|(_, i)| i.owner == path);
        let (name, _) = own.ok_or("a reference can't reach it: it is hidden, or left out")?;
        match self.owner_of(&name).as_deref() == Some(path) {
            true => Ok(name),
            false => Err(format!(
                "another entity is called `{name}` too, and a reference would lead to that \
                 one: give this one a name of its own"
            )),
        }
    }

    /// The entity of the scene that `name` is, or is a part of.
    pub fn owner_of(&self, name: &str) -> Option<Vec<usize>> {
        let mut nodes = self.nodes();
        nodes.find(|(n, _)| n == name).map(|(_, i)| i.owner.clone())
    }

    fn ask(&self, cmd: Cmd) {
        self.asked.borrow_mut().push(cmd);
    }
}

fn block_text(b: &BlockRef) -> String {
    match b.nth {
        _ if b.entity.is_empty() => String::new(),
        0 => b.entity.clone(),
        n => format!("{} #{}", b.entity, n + 1),
    }
}

/// From how many options a list has a search box: a project has over a hundred
/// kinds, a scene thousands of entities.
const SEARCH_FROM: usize = 16;

/// What closes a list of `n` options: a click in the search box does not.
pub fn closes(n: usize) -> egui::PopupCloseBehavior {
    if n >= SEARCH_FROM {
        egui::PopupCloseBehavior::CloseOnClickOutside
    } else {
        egui::PopupCloseBehavior::CloseOnClick
    }
}

/// What a list keeps while it is open: it is gone when it opens again.
#[derive(Clone)]
struct Kept<T> {
    /// The pass it was last drawn in.
    seen: u64,
    stamp: u64,
    what: T,
}

fn kept<T: Clone + Send + Sync + 'static>(ui: &egui::Ui, id: egui::Id) -> Option<Kept<T>> {
    let pass = ui.ctx().cumulative_pass_nr();
    let kept: Option<Kept<T>> = ui.data(|d| d.get_temp(id));
    kept.filter(|k| pass <= k.seen + 1)
}

fn keep<T: Clone + Send + Sync + 'static>(ui: &egui::Ui, id: egui::Id, stamp: u64, what: T) {
    let seen = ui.ctx().cumulative_pass_nr();
    ui.data_mut(|d| d.insert_temp(id, Kept { seen, stamp, what }));
}

/// The words typed over a list, and which options have them all.
#[derive(Clone, Default)]
struct Search {
    text: String,
    found: Arc<Vec<usize>>,
}

/// How many times the names of a scene were gone through, a list asked for its
/// options or filtered, a row laid out: the tests count it.
#[cfg(test)]
pub mod work {
    use std::cell::Cell;
    thread_local! {
        pub static NAMES: Cell<usize> = const { Cell::new(0) };
        pub static LISTS: Cell<usize> = const { Cell::new(0) };
        pub static FILTERS: Cell<usize> = const { Cell::new(0) };
        pub static ROWS: Cell<usize> = const { Cell::new(0) };
    }
    pub fn add(to: &'static std::thread::LocalKey<Cell<usize>>) {
        to.set(to.get() + 1);
    }
}

/// The options of a list: how many, a number that changes with them, and each
/// one's text and a word of help.
struct Options<'a> {
    n: usize,
    stamp: u64,
    text: &'a dyn Fn(usize) -> (&'a str, &'a str),
    /// A picture before the text.
    thumb: &'a dyn Fn(&str) -> Option<egui::TextureId>,
}

/// The options of a list that is open, `now` the chosen one; the one clicked,
/// which closes it. With many there is a search box, and only the rows in view
/// are laid out.
fn choose(ui: &mut egui::Ui, options: &Options, now: &str) -> Option<usize> {
    let clicked = std::cell::Cell::new(None);
    let row = |ui: &mut egui::Ui, i: usize| {
        #[cfg(test)]
        work::add(&work::ROWS);
        let (label, help) = (options.text)(i);
        let mut r = match (options.thumb)(label) {
            Some(tex) => {
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new((tex, egui::Vec2::splat(18.0))));
                    theme::option_response(ui, label == now, label)
                })
                .inner
            }
            None => theme::option_response(ui, label == now, label),
        };
        if !help.is_empty() {
            r = r.on_hover_text(help);
        }
        if r.clicked() {
            clicked.set(Some(i));
        }
    };
    let n = options.n;
    if n < SEARCH_FROM {
        (0..n).for_each(|i| row(ui, i));
    } else {
        // (A menu's rows are as wide as it lets them be: the whole window.)
        ui.set_width(300.0);
        let id = ui.id().with("search");
        let before = kept::<Search>(ui, id);
        let stamp = options.stamp.wrapping_mul(31).wrapping_add(n as u64);
        let opened = before.is_none();
        let same = before.as_ref().is_some_and(|k| k.stamp == stamp);
        let mut search = before.map(|k| k.what).unwrap_or_default();
        let r = {
            let had = search.text.clone();
            let r = theme::search_box(ui, &mut search.text, "Search...");
            if !same || had != search.text {
                #[cfg(test)]
                work::add(&work::FILTERS);
                let words = search.text.split_whitespace().map(str::to_lowercase);
                let words: Vec<String> = words.collect();
                let has = |i: &usize| {
                    let lower = (options.text)(*i).0.to_lowercase();
                    words.iter().all(|w| lower.contains(w))
                };
                search.found = Arc::new(match words.is_empty() {
                    true => (0..n).collect(),
                    false => (0..n).filter(has).collect(),
                });
            }
            r
        };
        if opened {
            r.request_focus();
        }
        r.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Search options")
        });
        let found = search.found.clone();
        // Enter takes the only one left, or the first.
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let first = found.first().copied();
            clicked.set(first.filter(|_| !search.text.is_empty()));
            if clicked.get().is_some() {
                several::wrote();
            }
        }
        if found.is_empty() {
            ui.weak("Nothing with that name");
        }
        let tall = ui.spacing().interact_size.y;
        let area = egui::ScrollArea::vertical().max_height(280.0);
        area.show_rows(ui, tall, found.len(), |ui, rows| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            rows.for_each(|i| row(ui, found[i]));
        });
        keep(ui, id, stamp, search);
    }
    let picked = clicked.get();
    if picked.is_some() {
        ui.close();
    }
    picked
}

/// The kinds of `schema` in a list that is open: the place of the one clicked.
pub fn choose_kind(ui: &mut egui::Ui, schema: &PropsSchema, now: &str) -> Option<usize> {
    let text = |i: usize| (schema.kinds[i].kind.as_str(), schema.kinds[i].help.as_str());
    let options = Options {
        n: schema.kinds.len(),
        stamp: 0,
        text: &text,
        thumb: &|_| None,
    };
    choose(ui, &options, now)
}

/// The menu of the kinds of `schema`: a new block of the one clicked.
pub fn kinds_menu(ui: &mut egui::Ui, schema: &PropsSchema) -> Option<PropsComponent> {
    let n = schema.kinds.len();
    let config = egui::containers::menu::MenuConfig::new().close_behavior(closes(n));
    let button =
        egui::containers::menu::SubMenuButton::new(format!("{}  Props", icon::LIST_BULLETS));
    let (_, open) = button
        .config(config)
        .ui(ui, |ui| choose_kind(ui, schema, ""));
    let i = open?.inner?;
    Some(schema.kinds[i].new_props())
}

/// A field that opens a list.
pub struct Combo<'a> {
    /// Its accessible name, and its id.
    pub name: &'a str,
    /// The option chosen, as its text is in the list.
    pub now: &'a str,
    /// What it shows instead of `now`.
    pub shown: Option<&'a str>,
    /// The option for none, when there may be none.
    pub none: Option<&'a str>,
    /// Another number when the options are others.
    pub stamp: u64,
    pub width: f32,
    pub thumb: &'a dyn Fn(&str) -> Option<egui::TextureId>,
}

impl<'a> Combo<'a> {
    pub fn new(name: &'a str, now: &'a str, width: f32) -> Combo<'a> {
        Combo {
            name,
            now,
            shown: None,
            none: None,
            stamp: 0,
            width,
            thumb: &|_| None,
        }
    }

    /// Draw it; `options` are worked out when it opens. What was picked
    /// (`Some(None)`: none), and where a drop on it is looked for.
    pub fn show<T: Clone + Send + Sync + 'static>(
        &self,
        ui: &mut egui::Ui,
        options: &dyn Fn() -> List<T>,
    ) -> (Option<Option<(String, T)>>, egui::Response) {
        let none = self.none.unwrap_or("(none)");
        let shown = match self.shown {
            Some(s) => s,
            None if self.now.is_empty() => none,
            None => self.now,
        };
        let width = self.width.max(40.0);
        let combo = egui::ComboBox::from_id_salt(self.name)
            .selected_text(several::shown(shown))
            .width(width)
            .truncate()
            .height(340.0)
            // (`choose` closes it; a click in its search box does not.)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        // (A long name is cut at the end of what the row has, not of `width`:
        // it would push the button after the field out of the panel.)
        let r = ui.scope(|ui| {
            ui.set_max_width(width);
            combo.show_ui(ui, |ui| {
                let id = ui.id().with("options");
                let before = kept::<List<T>>(ui, id);
                let all = match before.filter(|k| k.stamp == self.stamp) {
                    Some(k) => k.what,
                    None => {
                        #[cfg(test)]
                        work::add(&work::LISTS);
                        options()
                    }
                };
                keep(ui, id, self.stamp, all.clone());
                if self.none.is_some() && theme::option(ui, self.now.is_empty(), none) {
                    ui.close();
                    return Some(None);
                }
                let options = Options {
                    n: all.len(),
                    stamp: self.stamp,
                    text: &|i| (all[i].0.as_str(), ""),
                    thumb: self.thumb,
                };
                let i = choose(ui, &options, self.now)?;
                Some(Some(all[i].clone()))
            })
        });
        let r = r.inner;
        let label = || egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, self.name);
        r.response.widget_info(label);
        (r.inner.flatten(), r.response)
    }
}

/// The options of a list that are their own text.
pub fn plain(names: impl IntoIterator<Item = String>) -> List<()> {
    Arc::new(names.into_iter().map(|n| (n, ())).collect())
}

/// What of `T` is dropped on `resp`, which shows that it takes it, or in red
/// that it does not.
pub fn drop_on<T: std::any::Any + Send + Sync, R>(
    ui: &egui::Ui,
    resp: &egui::Response,
    takes: impl Fn(&T) -> Option<R>,
) -> Option<R> {
    let over = resp.dnd_hover_payload::<T>()?;
    let to = takes(&over);
    let color = if to.is_some() { c::ACCENT } else { c::ERROR };
    ui.painter().rect_stroke(
        resp.rect,
        egui::CornerRadius::same(theme::RADIUS),
        egui::Stroke::new(1.5, color),
        egui::StrokeKind::Outside,
    );
    let to = to?;
    theme::dropped::<T>(resp)?;
    several::wrote();
    Some(to)
}

/// What the entity of a row of the Hierarchy, dropped on `resp`, is there. One
/// that is not taken is refused with the reason `takes` gives.
fn row_dropped<R>(
    ui: &egui::Ui,
    resp: &egui::Response,
    choices: &Choices,
    takes: impl Fn(String) -> Result<R, String>,
) -> Option<R> {
    let takes = |d: &RowDrag| choices.name_of(&d.row).and_then(&takes);
    let taken = drop_on(ui, resp, |d| takes(d).ok());
    if taken.is_none()
        && let Some(d) = theme::dropped::<RowDrag>(resp)
        && let Err(why) = takes(&d)
    {
        choices.ask(Cmd::Warn(why));
    }
    taken
}

/// What an asset dragged from the Assets panel is called.
pub fn asset_dropped(
    ui: &egui::Ui,
    resp: &egui::Response,
    takes: impl Fn(&str) -> bool,
) -> Option<String> {
    let of = |name: &str| takes(name).then(|| name.to_string());
    let scene = drop_on(ui, resp, |p: &AssetPayload| of(p.label()));
    // (A sound or a track: a tile no view takes.)
    scene.or_else(|| drop_on(ui, resp, |p: &GroupDrag| of(&p.0)))
}

/// Which asset a logical path is, to show it.
fn asset_sel(path: &str) -> Option<AssetSel> {
    let p = path.to_string();
    Some(match path.split_once('/')?.0 {
        "models" => AssetSel::Model(p),
        "sprites" => AssetSel::Sprite(p),
        "materials" => AssetSel::Material(p),
        "prefabs" => AssetSel::Prefab(p),
        "sounds" | "music" => AssetSel::Audio(p),
        _ => return None,
    })
}

/// The width of a field that has a button after it.
pub fn beside(ui: &egui::Ui) -> f32 {
    ui.available_width() - 42.0
}

/// The button after a field that goes to what the field names.
fn go(ui: &mut egui::Ui, on: bool, glyph: &str, name: &str) -> bool {
    ui.add_enabled_ui(on && !several::mixed(), |ui| {
        theme::named_icon_button(ui, glyph, name).clicked()
    })
    .inner
}

/// An asset: one of `names`, picked, or dropped from the Assets panel.
/// `unset` is what the option for none is called, when there is one. The new
/// one.
pub fn asset(
    ui: &mut egui::Ui,
    now: &str,
    names: &dyn Fn() -> Vec<String>,
    name: &str,
    unset: Option<&str>,
    ask: &mut dyn FnMut(Cmd),
) -> Option<String> {
    let combo = Combo {
        none: unset,
        ..Combo::new(name, now, beside(ui))
    };
    let all = || Arc::new(names().into_iter().map(|n| (n.clone(), n)).collect());
    asset_combo(ui, &combo, now, &all, ask)
}

/// [`asset`], with a field of its own: the options are what each says and
/// the path it is, `now` the path chosen.
pub fn asset_combo(
    ui: &mut egui::Ui,
    combo: &Combo,
    now: &str,
    options: &dyn Fn() -> List<String>,
    ask: &mut dyn FnMut(Cmd),
) -> Option<String> {
    let (picked, resp) = combo.show(ui, options);
    // (Worked out while something is over the field.)
    let has = |p: &str| options().iter().any(|(_, path)| path == p);
    let picked = match picked {
        Some(p) => Some(p.map(|(_, path)| path).unwrap_or_default()),
        None => asset_dropped(ui, &resp, has),
    };
    let sel = asset_sel(now);
    let show = format!("Show asset of {}", combo.name);
    if go(ui, sel.is_some(), icon::ARROW_SQUARE_OUT, &show)
        && let Some(sel) = sel
    {
        ask(Cmd::SelectAsset(sel));
    }
    picked
}

/// The entity `path` of a drag from the Hierarchy goes to.
fn select_button(ui: &mut egui::Ui, to: &str, choices: &Choices, name: &str) {
    let name = format!("Select target of {name}");
    if go(ui, !to.is_empty(), icon::CROSSHAIR, &name) {
        choices.ask(match choices.owner_of(to) {
            Some(path) => Cmd::Select(Some(path)),
            None => Cmd::Warn(format!("no entity of the scene is called `{to}`")),
        });
    }
}

/// A reference to an entity, by name.
pub fn entity(ui: &mut egui::Ui, v: &mut String, choices: &Choices, name: &str) {
    let combo = Combo {
        none: Some("(none)"),
        stamp: choices.names.rev,
        ..Combo::new(name, v, beside(ui))
    };
    let (picked, resp) = combo.show(ui, &|| choices.entities());
    let dropped = row_dropped(ui, &resp, choices, Ok);
    select_button(ui, v, choices, name);
    if let Some(p) = picked {
        *v = p.map(|(n, ())| n).unwrap_or_default();
    }
    if let Some(n) = dropped {
        *v = n;
    }
}

/// A reference to a block of the kind `kind`.
pub fn block(ui: &mut egui::Ui, v: &mut BlockRef, kind: &str, choices: &Choices, name: &str) {
    let now = block_text(v);
    let combo = Combo {
        none: Some("(none)"),
        stamp: choices.names.rev,
        ..Combo::new(name, &now, beside(ui))
    };
    let (picked, resp) = combo.show(ui, &|| choices.blocks(kind));
    // (An entity dropped is its first block of the kind.)
    let dropped = row_dropped(ui, &resp, choices, |entity| {
        let mut blocks = choices.nodes().filter(|(n, _)| *n == entity);
        match blocks.any(|(_, i)| i.blocks().any(|p| p.kind == kind)) {
            true => Ok(BlockRef { entity, nth: 0 }),
            false => Err(format!("`{entity}` has no props `{kind}`")),
        }
    });
    select_button(ui, &v.entity, choices, name);
    if let Some(p) = picked {
        *v = p.map(|(_, to)| to).unwrap_or_default();
    }
    if let Some(to) = dropped {
        *v = to;
    }
}

/// One of a few names of the schema.
pub fn option_of(ui: &mut egui::Ui, v: &mut String, options: &[String], name: &str) {
    let combo = Combo::new(name, v, ui.available_width() - 8.0);
    let (picked, _) = combo.show(ui, &|| plain(options.iter().cloned()));
    if let Some(Some((n, ()))) = picked {
        *v = n;
    }
}

/// A list being put in another order: which list, and the place taken.
#[derive(Clone, Copy)]
struct Lifted {
    list: egui::Id,
    from: usize,
}

/// What is asked of an element of a list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Element {
    Remove,
    Duplicate,
    /// To the place it has in the list once it is there.
    Move(usize),
}

impl Element {
    /// Do it to the element `i`.
    pub fn apply<T: Clone>(self, items: &mut Vec<T>, i: usize) {
        if i >= items.len() {
            return;
        }
        match self {
            Element::Remove => {
                items.remove(i);
            }
            Element::Duplicate => items.insert(i + 1, items[i].clone()),
            Element::Move(to) => {
                let one = items.remove(i);
                items.insert(to.min(items.len()), one);
            }
        }
    }
}

/// The place an element taken from `from` has when it is dropped in the gap
/// before the element `gap`; `None` where it is already.
pub fn moved_to(from: usize, gap: usize) -> Option<usize> {
    let to = if gap > from { gap - 1 } else { gap };
    (to != from).then_some(to)
}

/// The handle of the `i`th of the `n` elements of the list `name`, at the
/// start of its row: dragged, the element goes to another place; clicked, it
/// has the same in words.
pub fn handle(
    ui: &mut egui::Ui,
    list: egui::Id,
    (i, n): (usize, usize),
    name: &str,
) -> Option<Element> {
    let text = RichText::new(format!("{} {i}", icon::DOTS_SIX_VERTICAL)).color(c::TEXT_WEAK);
    let button = egui::Button::new(text)
        .frame_when_inactive(false)
        .sense(egui::Sense::click_and_drag());
    let r = ui.add_sized([theme::label_width(ui), 22.0], button);
    let r = r.on_hover_text("Drag to another place\nClick for more");
    let r = r.on_hover_cursor(egui::CursorIcon::Grab);
    let called = format!("Element {i} of {name}");
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &called));
    if r.drag_started() {
        r.dnd_set_drag_payload(Lifted { list, from: i });
    }
    let mut asked = None;
    egui::Popup::menu(&r).show(|ui| {
        if ui.button("Duplicate").clicked() {
            asked = Some(Element::Duplicate);
        }
        if ui
            .add_enabled(i > 0, egui::Button::new("Move up"))
            .clicked()
        {
            asked = Some(Element::Move(i - 1));
        }
        if ui
            .add_enabled(i + 1 < n, egui::Button::new("Move down"))
            .clicked()
        {
            asked = Some(Element::Move(i + 1));
        }
        if ui.button("Remove").clicked() {
            asked = Some(Element::Remove);
        }
        // (A menu closes by itself for the mouse only.)
        if asked.is_some() {
            ui.close();
        }
    });
    asked
}

/// After the elements of a list, each in its rectangle: a line where the one
/// being dragged would go, and where it goes when it is let go of: the
/// element and its new place.
pub fn reorder(ui: &egui::Ui, list: egui::Id, rows: &[egui::Rect]) -> Option<(usize, Element)> {
    let lifted = egui::DragAndDrop::payload::<Lifted>(ui.ctx())?;
    if lifted.list != list || rows.is_empty() {
        return None;
    }
    let at = ui.ctx().pointer_interact_pos()?;
    let all = rows.iter().fold(egui::Rect::NOTHING, |a, r| a.union(*r));
    // (Beside the list too, on its way: not above it nor below.)
    let near = all.expand2(egui::vec2(400.0, 12.0)).contains(at);
    let gap = rows.iter().take_while(|r| at.y > r.center().y).count();
    let to = moved_to(lifted.from, gap).filter(|_| near);
    if to.is_some() {
        let y = match rows.get(gap) {
            Some(r) => r.top() - 1.0,
            None => all.bottom() + 1.0,
        };
        ui.painter()
            .hline(all.x_range(), y, egui::Stroke::new(2.0, c::ACCENT));
    }
    if ui.input(|i| i.pointer.any_released()) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        return to.map(|to| (lifted.from, Element::Move(to)));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::Entity;

    /// What a reference can name in a prefab's own document: its root is `.`,
    /// a part `./post`. A name two entities have leads to the first of them,
    /// and nobody is told it leads to the second.
    #[test]
    fn a_reference_is_offered_what_it_can_name() {
        let of = |entities: Vec<Entity>| {
            let mut scene = trino_scene::Scene::new("s");
            scene.entities = entities;
            trino_scene::resolve(&scene, &Default::default(), 0.0)
        };
        let choices = |scene, root: Option<&str>| Choices {
            assets: Vec::new(),
            scene,
            names: Box::leak(Box::default()),
            prefab_root: root.map(String::from),
            asked: Default::default(),
            place: None,
        };
        let mut lamp = Entity::new("lamp");
        lamp.children = vec![Entity::new("post")];
        let scene = of(vec![lamp.clone()]);
        let own = choices(&scene, Some("lamp"));
        let names = |c: &Choices| -> Vec<String> {
            c.entities().iter().map(|(name, _)| name.clone()).collect()
        };
        assert_eq!(names(&own), [".", "./post"]);
        assert_eq!(own.name_of(&[0]).unwrap(), ".");
        assert_eq!(own.name_of(&[0, 0]).unwrap(), "./post");
        assert_eq!(own.owner_of("."), Some(vec![0]));
        // (A name with a slash in it, before the part it hides.)
        let mut hidden = Entity::new("off");
        hidden.visible = false;
        let same = [Entity::new("a"), Entity::new("a"), Entity::new("lamp/post")];
        let mut all = same.to_vec();
        all.extend([lamp, hidden]);
        let scene = of(all);
        let c = choices(&scene, None);
        assert_eq!(names(&c), ["a", "lamp", "lamp/post"]);
        assert_eq!(c.name_of(&[0]).unwrap(), "a");
        assert_eq!(c.name_of(&[3]).unwrap(), "lamp");
        for path in [&[1][..], &[3, 0]] {
            let why = c.name_of(path).unwrap_err();
            assert!(why.contains("another entity is called"), "{path:?}: {why}");
        }
        assert!(c.name_of(&[4]).unwrap_err().contains("hidden"));
    }

    #[test]
    fn an_element_goes_to_the_gap_it_is_dropped_in() {
        let order = |from: usize, gap: usize| {
            let mut l = vec!['a', 'b', 'c', 'd'];
            if let Some(to) = moved_to(from, gap) {
                Element::Move(to).apply(&mut l, from);
            }
            l.into_iter().collect::<String>()
        };
        assert_eq!(order(0, 0), "abcd", "before itself");
        assert_eq!(order(0, 1), "abcd", "after itself");
        assert_eq!(order(0, 2), "bacd");
        assert_eq!(order(0, 4), "bcda", "after the last");
        assert_eq!(order(3, 0), "dabc", "before the first");
        assert_eq!(order(2, 1), "acbd");
        let mut l = vec![1, 2, 3];
        Element::Duplicate.apply(&mut l, 1);
        assert_eq!(l, [1, 2, 2, 3], "right after the one it is of");
        Element::Remove.apply(&mut l, 0);
        assert_eq!(l, [2, 2, 3]);
        Element::Remove.apply(&mut l, 9);
        assert_eq!(l, [2, 2, 3], "one that is not there");
    }
}
