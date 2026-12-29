//! Inspector › Props (issue #175, ADR 0092): the fields of an entity's kind
//! from the project's schema (`assets/props.schema.ron`), and what a prefab
//! instance changes in one of its parts.
//!
//! Showing a value never writes it: one the schema refuses stays as the file
//! has it, with a warning, until somebody edits it.

use std::cell::OnceCell;
use std::collections::HashMap;

use eframe::egui::{self, RichText};
use trino_core::Mat34;
use trino_scene::curve::{KeyDef, TangentDef, WrapDef};
use trino_scene::props::{block_label, numbered};
use trino_scene::schema::{FieldSchema, GizmoShape, KindSchema, PROPS_SCHEMA_FILE, PropsSchema};
use trino_scene::{
    BlockOverride, BlockRef, ColliderOverride, CurveProp, DrawItem, Entity, Library, Override,
    PrefabInstance, PropField, PropValue, PropsComponent, Resolved,
};

use crate::theme::{self, c, icon};
use crate::tools::prop_gizmo;

/// What the pickers of references offer: lists as long as the scene, each
/// made when one first opens and kept until an entity or a block may be
/// another one (then the app starts this anew).
#[derive(Default)]
pub struct Names {
    entities: OnceCell<Vec<String>>,
    /// By their kind.
    blocks: OnceCell<HashMap<String, Blocks>>,
}

/// The blocks of a kind in the scene's order, and what each is called.
type Blocks = (Vec<BlockRef>, Vec<String>);

/// What the reference and asset pickers offer. The scene's names are worked
/// out while a list is open and not at every frame: there may be ten thousand
/// entities with several blocks each.
pub struct Choices<'a> {
    /// Logical paths (`models/boar`).
    pub assets: Vec<String>,
    pub scene: &'a Resolved,
    pub names: &'a Names,
    /// The root's name in a prefab's own document: references are relative
    /// to it there.
    pub prefab_root: Option<String>,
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

    pub fn entities(&self) -> &[String] {
        self.names.entities.get_or_init(|| {
            let mut names: Vec<String> = self.nodes().map(|(name, _)| name).collect();
            names.sort();
            names.dedup();
            names
        })
    }

    /// The blocks of `kind` a reference can point at, in the scene's order,
    /// and what each is called.
    pub fn blocks(&self, kind: &str) -> (&[BlockRef], &[String]) {
        let all = self.names.blocks.get_or_init(|| {
            let mut all = HashMap::<String, Blocks>::new();
            for (entity, item) in self.nodes() {
                for (nth, p) in numbered(item.blocks()) {
                    let entity = entity.clone();
                    let block = BlockRef { entity, nth };
                    if !all.contains_key(&p.kind) {
                        all.insert(p.kind.clone(), Default::default());
                    }
                    if let Some((blocks, texts)) = all.get_mut(&p.kind) {
                        texts.push(called(&block));
                        blocks.push(block);
                    }
                }
            }
            all
        });
        all.get(kind).map_or((&[], &[]), |(b, t)| (b, t))
    }
}

/// What a list of blocks calls one: its entity, and which of its kind there.
fn called(b: &BlockRef) -> String {
    match b.nth {
        _ if b.entity.is_empty() => String::new(),
        0 => b.entity.clone(),
        n => format!("{} #{}", b.entity, n + 1),
    }
}

pub(super) fn warn(ui: &mut egui::Ui, text: &str) {
    let text = RichText::new(format!("{} {text}", icon::WARNING));
    ui.add(egui::Label::new(text.size(11.5).color(c::WARN)).wrap());
}

/// Name a widget for the accessibility tree.
fn named(r: egui::Response, name: &str) -> egui::Response {
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, name));
    r
}

/// The limits of a field as the range of a widget over `lo..=hi`.
fn limits(f: &FieldSchema, lo: f64, hi: f64) -> (f64, f64) {
    (f.min.unwrap_or(lo).max(lo), f.max.unwrap_or(hi).min(hi))
}

/// One number: a slider when both limits are there and it has room, else a
/// field to drag or type in.
fn number<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    v: &mut N,
    f: &FieldSchema,
    name: &str,
    slider: bool,
) {
    let (lo, hi) = limits(f, N::MIN.to_f64(), N::MAX.to_f64());
    let range = N::from_f64(lo)..=N::from_f64(hi);
    let suffix = if f.unit.is_empty() {
        String::new()
    } else {
        format!(" {}", f.unit)
    };
    // The number's box grows with the unit; the track takes what is left.
    let number_box = 46.0 + 8.0 * suffix.chars().count() as f32;
    let track = ui.available_width() - number_box - ui.spacing().item_spacing.x;
    if slider && f.min.is_some() && f.max.is_some() && track >= 30.0 {
        ui.spacing_mut().slider_width = track.min(120.0);
        let r = ui.add(theme::slider(v, range).suffix(suffix));
        // (Its number box is a widget of its own inside `r`'s rectangle, so
        // only the name is set, not the bounds.)
        ui.ctx()
            .accesskit_node_builder(r.id, |node| node.set_label(name));
    } else {
        let speed = if N::INTEGRAL { 0.1 } else { 0.02 };
        let drag = theme::drag(v).speed(speed).range(range).suffix(suffix);
        named(ui.add(drag), name);
    }
}

fn vector(ui: &mut egui::Ui, v: &mut [f32], f: &FieldSchema, name: &str) {
    ui.spacing_mut().item_spacing.x = 3.0;
    ui.spacing_mut().button_padding.x = 2.0;
    let w = ((ui.available_width() - 4.0) / v.len() as f32 - 3.0).max(26.0);
    let (lo, hi) = limits(f, f64::from(f32::MIN), f64::from(f32::MAX));
    for (x, axis) in v.iter_mut().zip(["X", "Y", "Z"]) {
        let drag = theme::drag(x)
            .speed(0.05)
            .range(lo as f32..=hi as f32)
            .max_decimals(if w < 52.0 { 1 } else { 3 });
        named(ui.add_sized([w, 22.0], drag), &format!("{name} {axis}"));
    }
}

/// From how many options a list has a search box: a project has over a hundred
/// kinds, a scene thousands of entities.
const SEARCH_FROM: usize = 16;

/// What closes a list of `n` options: a click in the search box does not.
fn closes(n: usize) -> egui::PopupCloseBehavior {
    if n >= SEARCH_FROM {
        egui::PopupCloseBehavior::CloseOnClickOutside
    } else {
        egui::PopupCloseBehavior::CloseOnClick
    }
}

/// The options `0..n` of a list that is open, each its text and a word of
/// help, `now` the chosen one; the one clicked, which closes it. With many
/// there is a search box, and only the rows in view are laid out.
fn choose<'a>(
    ui: &mut egui::Ui,
    n: usize,
    option: impl Fn(usize) -> (&'a str, &'a str),
    now: &str,
) -> Option<usize> {
    let mut picked = None;
    let mut row = |ui: &mut egui::Ui, i: usize| {
        let (label, help) = option(i);
        let mut r = ui.selectable_label(label == now, label);
        if !help.is_empty() {
            r = r.on_hover_text(help);
        }
        if r.clicked() {
            picked = Some(i);
        }
    };
    if n < SEARCH_FROM {
        (0..n).for_each(|i| row(ui, i));
    } else {
        // (A menu's rows are as wide as it lets them be: the whole window.)
        ui.set_width(300.0);
        let id = ui.id().with("search");
        // (Kept while the list is open: the words of the last time are gone.)
        let pass = ui.ctx().cumulative_pass_nr();
        let kept: Option<(String, u64)> = ui.data(|d| d.get_temp(id));
        let kept = kept.filter(|(_, last)| pass <= last + 1);
        let opened = kept.is_none();
        let mut text = kept.map_or(String::new(), |(text, _)| text);
        let r = theme::search_box(ui, &mut text, "Search...");
        if opened {
            r.request_focus();
        }
        r.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Search options")
        });
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        let has = |i: &usize| {
            // (Nothing is made of ten thousand names nobody searches.)
            words.is_empty() || {
                let lower = option(*i).0.to_lowercase();
                words.iter().all(|w| lower.contains(w))
            }
        };
        let found: Vec<usize> = (0..n).filter(has).collect();
        if found.is_empty() {
            ui.weak("Nothing with that name");
        }
        let tall = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().max_height(280.0).show_rows(
            ui,
            tall,
            found.len(),
            |ui, rows| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                rows.for_each(|i| row(ui, found[i]));
            },
        );
        ui.data_mut(|d| d.insert_temp(id, (text, pass)));
    }
    if picked.is_some() {
        ui.close();
    }
    picked
}

fn kind_option(schema: &PropsSchema, i: usize) -> (&str, &str) {
    (&schema.kinds[i].kind, &schema.kinds[i].help)
}

/// The menu of the kinds of `schema`: a new block of the one clicked.
pub fn kinds_menu(ui: &mut egui::Ui, schema: &PropsSchema) -> Option<PropsComponent> {
    let n = schema.kinds.len();
    let config = egui::containers::menu::MenuConfig::new().close_behavior(closes(n));
    let button =
        egui::containers::menu::SubMenuButton::new(format!("{}  Props", icon::LIST_BULLETS));
    let (_, open) = button
        .config(config)
        .ui(ui, |ui| choose(ui, n, |i| kind_option(schema, i), ""));
    let i = open?.inner?;
    Some(schema.kinds[i].new_props())
}

/// A list that opens under `now`, its `options` worked out while it is open:
/// the place and the text of the one picked, or no one for "(none)", which is
/// there when `unset`.
fn combo<'a>(
    ui: &mut egui::Ui,
    now: &str,
    options: &dyn Fn() -> &'a [String],
    name: &str,
    unset: bool,
) -> Option<Option<(usize, String)>> {
    let w = ui.available_width() - 8.0;
    let r = egui::ComboBox::from_id_salt(name)
        .selected_text(if now.is_empty() { "(none)" } else { now })
        .width(w.max(40.0))
        .truncate()
        .height(340.0)
        // (`choose` closes it; a click in its search box does not.)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            let options = options();
            if unset && ui.selectable_label(now.is_empty(), "(none)").clicked() {
                ui.close();
                return Some(None);
            }
            let i = choose(ui, options.len(), |i| (options[i].as_str(), ""), now)?;
            Some(Some((i, options[i].clone())))
        });
    let label = || egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name);
    r.response.widget_info(label);
    r.inner?
}

fn picker<'a>(
    ui: &mut egui::Ui,
    v: &mut String,
    options: &dyn Fn() -> &'a [String],
    name: &str,
    unset: bool,
) {
    if let Some(picked) = combo(ui, v, options, name, unset) {
        *v = picked.map(|(_, text)| text).unwrap_or_default();
    }
}

/// A list, an element per row, each with its remove button.
fn list<T: Clone>(
    ui: &mut egui::Ui,
    items: &mut Vec<T>,
    new: T,
    name: &str,
    mut edit: impl FnMut(&mut egui::Ui, &mut T, &str),
) {
    let mut gone = None;
    for (i, x) in items.iter_mut().enumerate() {
        let element = format!("Prop {name} {i}");
        ui.push_id(i, |ui| {
            theme::prop(ui, &format!("  {i}"), |ui| {
                let remove = format!("Remove {element}");
                if theme::named_icon_button(ui, icon::X, &remove).clicked() {
                    gone = Some(i);
                }
                edit(ui, x, &element);
            });
        });
    }
    if let Some(i) = gone {
        items.remove(i);
    }
    theme::prop(ui, "", |ui| {
        if ui
            .small_button(format!("{} Add to {name}", icon::PLUS))
            .clicked()
        {
            items.push(items.last().cloned().unwrap_or(new));
        }
    });
}

/// A combo box of an enumeration `T`.
fn pick<T: PartialEq + Copy>(ui: &mut egui::Ui, v: &mut T, all: &[(T, &str)], name: &str, w: f32) {
    let shown = all.iter().find(|(x, _)| x == v).map_or("Slope", |x| x.1);
    egui::ComboBox::from_id_salt(name)
        .selected_text(shown)
        .width(w)
        .truncate()
        .show_ui(ui, |ui| {
            for (x, label) in all {
                if ui.selectable_label(x == v, *label).clicked() {
                    *v = *x;
                }
            }
        })
        .response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name));
}

/// A reference to a block of the kind `kind`.
fn block_ref(ui: &mut egui::Ui, v: &mut BlockRef, kind: &str, choices: &Choices, name: &str) {
    let options = || choices.blocks(kind).1;
    if let Some(picked) = combo(ui, &called(v), &options, name, true) {
        let to = picked.map(|(i, _)| choices.blocks(kind).0[i].clone());
        *v = to.unwrap_or_default();
    }
}

/// A list of structures: the fields of each, and its place.
fn structures(
    ui: &mut egui::Ui,
    l: &mut Vec<Vec<PropField>>,
    f: &FieldSchema,
    path: &str,
    choices: &Choices,
) {
    let n = l.len();
    let mut asked = None;
    for (i, group) in l.iter_mut().enumerate() {
        let at = format!("{path} {i}");
        ui.push_id(i, |ui| {
            theme::prop(ui, &format!("  {i}"), |ui| {
                let mut button = |glyph, what: &str, ask| {
                    if theme::named_icon_button(ui, glyph, &format!("{what} Prop {at}")).clicked() {
                        asked = Some((i, ask));
                    }
                };
                button(icon::X, "Remove", Ask::Remove);
                if i > 0 {
                    button(icon::ARROW_UP, "Move up", Ask::Move(i - 1));
                }
                if i + 1 < n {
                    button(icon::ARROW_DOWN, "Move down", Ask::Move(i + 1));
                }
            });
            ui.indent("fields", |ui| {
                rows(ui, group, &f.fields, &at, choices, &|_| Vec::new(), None)
            });
        });
    }
    if let Some((i, ask)) = asked {
        let group = l.remove(i);
        if let Ask::Move(to) = ask {
            l.insert(to, group);
        }
    }
    theme::prop(ui, "", |ui| {
        if ui
            .small_button(format!("{} Add to {path}", icon::PLUS))
            .clicked()
        {
            l.push(f.new_group());
        }
        if n > 0 && ui.small_button(format!("Clear {path}")).clicked() {
            l.clear();
        }
    });
}

/// A curve as a table of its keys, with its shape above.
fn curve(ui: &mut egui::Ui, v: &mut CurveProp, path: &str) {
    const WRAPS: [(WrapDef, &str); 3] = [
        (WrapDef::Clamp, "Clamp"),
        (WrapDef::Loop, "Loop"),
        (WrapDef::PingPong, "PingPong"),
    ];
    const TANGENTS: [(TangentDef, &str); 4] = [
        (TangentDef::Auto, "Auto"),
        (TangentDef::Flat, "Flat"),
        (TangentDef::Linear, "Linear"),
        (TangentDef::Step, "Step"),
    ];
    let name = |what: &str| format!("Prop {path} {what}");
    match v.keys() {
        Ok(keys) => {
            let c = trino_core::Curve::new(&keys, v.pre.into(), v.post.into());
            let (from, to) = c.span();
            let at = |i: usize| from + (to - from) * i as f32 / 64.0;
            let ys: Vec<f32> = (0..=64).map(|i| c.evaluate(at(i))).collect();
            let low = ys.iter().copied().fold(f32::INFINITY, f32::min);
            let high = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let size = egui::vec2(ui.available_width() - 4.0, 44.0);
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            ui.painter().rect_filled(rect, 3.0, c::BG2);
            let tall = (high - low).max(f32::MIN_POSITIVE);
            let spot = |(i, y): (usize, &f32)| {
                let x = rect.left() + rect.width() * i as f32 / 64.0;
                egui::pos2(
                    x,
                    rect.bottom() - 3.0 - (y - low) / tall * (rect.height() - 6.0),
                )
            };
            let line: Vec<egui::Pos2> = ys.iter().enumerate().map(spot).collect();
            ui.painter().line(line, egui::Stroke::new(1.5, c::PROPS));
        }
        Err(e) => warn(ui, &format!("props `{path}`: {e}")),
    }
    theme::prop(ui, "  before", |ui| {
        pick(ui, &mut v.pre, &WRAPS, &name("before"), 90.0)
    });
    theme::prop(ui, "  after", |ui| {
        pick(ui, &mut v.post, &WRAPS, &name("after"), 90.0)
    });
    let mut gone = None;
    let many = v.keys.len() > 1;
    for (i, k) in v.keys.iter_mut().enumerate() {
        let name = |what: &str| format!("Prop {path} {i} {what}");
        ui.push_id(i, |ui| {
            theme::prop(ui, &format!("  key {i}"), |ui| {
                // (Two numbers and the button.)
                let rest = 32.0 + 2.0 * ui.spacing().item_spacing.x;
                let w = ((ui.available_width() - rest) / 2.0).max(24.0);
                for (x, what) in [(&mut k.time, "time"), (&mut k.value, "value")] {
                    let drag = theme::drag(x).speed(0.02).max_decimals(3);
                    named(ui.add_sized([w, 22.0], drag), &name(what)).on_hover_text(what);
                }
                if many
                    && theme::named_icon_button(ui, icon::X, &format!("Remove key {i} of {path}"))
                        .clicked()
                {
                    gone = Some(i);
                }
            });
            for (t, label, what) in [
                (&mut k.in_tangent, "  in", "in"),
                (&mut k.out, "  out", "out"),
            ] {
                theme::prop(ui, label, |ui| {
                    // (A slope is a number of its own, beside the choice.)
                    let slope = match *t {
                        TangentDef::Slope(s) => s,
                        _ => 0.0,
                    };
                    let mut all = TANGENTS.to_vec();
                    all.push((TangentDef::Slope(slope), "Slope"));
                    pick(ui, t, &all, &name(what), 70.0);
                    if let TangentDef::Slope(s) = t {
                        named(
                            ui.add(theme::drag(s).speed(0.02)),
                            &name(&format!("{what} slope")),
                        );
                    }
                });
            }
        });
    }
    if let Some(i) = gone {
        v.keys.remove(i);
    }
    theme::prop(ui, "", |ui| {
        if ui
            .small_button(format!("{} Add a key to {path}", icon::PLUS))
            .clicked()
        {
            let last = v.keys.last();
            v.keys.push(KeyDef {
                time: last.map_or(0.0, |k| k.time + 1.0),
                value: last.map_or(0.0, |k| k.value),
                in_tangent: TangentDef::Auto,
                out: TangentDef::Auto,
            });
        }
    });
}

/// Turn the flag `o` of `options` on or off in `have`: those of the schema in
/// its order, whatever was clicked first, then the ones it does not have.
fn set_flag(have: &mut Vec<String>, options: &[String], o: &str, on: bool) {
    let was = std::mem::take(have);
    let is = |p: &&String| if *p == o { on } else { was.contains(p) };
    *have = options.iter().filter(is).cloned().collect();
    have.extend(was.into_iter().filter(|p| !options.contains(p)));
}

/// The widgets of one value whose type is the schema's. `path` is its key,
/// after those of the structures it is in (`stops 2 wait`).
fn value(ui: &mut egui::Ui, v: &mut PropValue, f: &FieldSchema, path: &str, choices: &Choices) {
    use PropValue::*;
    let key = f.key.as_str();
    // (The row's label is the key: the widget's own name tells them apart.)
    let name = format!("Prop {path}");
    let name = name.as_str();
    let row = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
        ui.push_id(key, |ui| {
            theme::prop(ui, key, |ui| add(ui));
        });
    };
    let title = |ui: &mut egui::Ui, n: usize| {
        theme::prop(ui, key, |ui| {
            ui.label(RichText::new(format!("{n} in the list")).color(c::TEXT_FAINT));
        });
    };
    let text = |ui: &mut egui::Ui, s: &mut String, name: &str| {
        let w = ui.available_width() - 4.0;
        let r = ui.add(egui::TextEdit::singleline(s).desired_width(w));
        let name = name.to_string();
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, &name));
    };
    match v {
        I32(x) => row(ui, &mut |ui| number(ui, x, f, name, true)),
        F32(x) => row(ui, &mut |ui| number(ui, x, f, name, true)),
        Bool(x) => row(ui, &mut |ui| {
            let r = ui.checkbox(x, "");
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Checkbox, true, name));
        }),
        Text(x) => row(ui, &mut |ui| text(ui, x, name)),
        Vec2(x) => row(ui, &mut |ui| vector(ui, x, f, name)),
        Vec3(x) => row(ui, &mut |ui| vector(ui, x, f, name)),
        Color(x) => row(ui, &mut |ui| {
            theme::color_rgba(ui, x);
        }),
        Asset(x) => row(ui, &mut |ui| {
            picker(ui, x, &|| &choices.assets, name, false)
        }),
        Entity(x) => row(ui, &mut |ui| {
            picker(ui, x, &|| choices.entities(), name, true)
        }),
        Enum(x) => row(ui, &mut |ui| picker(ui, x, &|| &f.options, name, false)),
        Flags(x) => row(ui, &mut |ui| {
            ui.horizontal_wrapped(|ui| {
                for o in &f.options {
                    let mut on = x.contains(o);
                    let r = ui.checkbox(&mut on, o);
                    if r.changed() {
                        set_flag(x, &f.options, o, on);
                    }
                    let label = format!("{name} {o}");
                    r.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, &label)
                    });
                }
                // (What the file has and the schema doesn't goes when asked.)
                x.retain(|o| {
                    f.options.contains(o)
                        || !ui.small_button(format!("Remove {o} from {path}")).clicked()
                });
            });
        }),
        Struct(x) => {
            theme::prop(ui, key, |_| {});
            ui.push_id(key, |ui| {
                ui.indent("fields", |ui| {
                    rows(ui, x, &f.fields, path, choices, &|_| Vec::new(), None)
                });
            });
        }
        Block(x) => row(ui, &mut |ui| block_ref(ui, x, &f.block, choices, name)),
        Curve(x) => {
            theme::prop(ui, key, |ui| {
                let n = x.keys.len();
                ui.label(RichText::new(format!("{n} keys")).color(c::TEXT_FAINT));
            });
            ui.push_id(key, |ui| curve(ui, x, path));
        }
        Enums(x) => {
            title(ui, x.len());
            let first = f.options.first().cloned().unwrap_or_default();
            list(ui, x, first, path, |ui, x, n| {
                picker(ui, x, &|| &f.options, n, false)
            });
        }
        Blocks(x) => {
            title(ui, x.len());
            list(ui, x, BlockRef::default(), path, |ui, x, n| {
                block_ref(ui, x, &f.block, choices, n)
            });
        }
        Structs(x) => {
            title(ui, x.len());
            ui.push_id(key, |ui| structures(ui, x, f, path, choices));
        }
        I32s(x) => {
            title(ui, x.len());
            list(ui, x, 0, path, |ui, x, n| number(ui, x, f, n, false));
        }
        F32s(x) => {
            title(ui, x.len());
            list(ui, x, 0.0, path, |ui, x, n| number(ui, x, f, n, false));
        }
        Bools(x) => {
            title(ui, x.len());
            list(ui, x, false, path, |ui, x, _| {
                ui.checkbox(x, "");
            });
        }
        Texts(x) => {
            title(ui, x.len());
            list(ui, x, String::new(), path, text);
        }
        Vec2s(x) => {
            title(ui, x.len());
            list(ui, x, [0.0; 2], path, |ui, x, n| vector(ui, x, f, n));
        }
        Vec3s(x) => {
            title(ui, x.len());
            list(ui, x, [0.0; 3], path, |ui, x, n| vector(ui, x, f, n));
        }
        Colors(x) => {
            title(ui, x.len());
            list(ui, x, [255; 4], path, |ui, x, _| {
                theme::color_rgba(ui, x);
            });
        }
        Assets(x) => {
            title(ui, x.len());
            let first = choices.assets.first().cloned().unwrap_or_default();
            list(ui, x, first, path, |ui, x, n| {
                picker(ui, x, &|| &choices.assets, n, false)
            });
        }
        Entities(x) => {
            title(ui, x.len());
            list(ui, x, String::new(), path, |ui, x, n| {
                picker(ui, x, &|| choices.entities(), n, true)
            });
        }
    }
}

/// Under the points of a path: how long it is, and from each point to the
/// next, as the Scene view draws it (issue #338): in the world, `at` being
/// where its entity is. (Without the entity's scale too: under a parent that
/// stretches it, a turned entity's axes are not square to each other.)
fn lengths(
    ui: &mut egui::Ui,
    f: &FieldSchema,
    v: &PropValue,
    block: &[PropField],
    at: Option<Mat34>,
) {
    let (Some(g), PropValue::Vec3s(points)) = (&f.gizmo, v) else {
        return;
    };
    let Some(at) = at.filter(|_| g.shape == GizmoShape::Path) else {
        return;
    };
    let path = prop_gizmo::path(g, points, block, &at);
    let count = path.segments();
    if count == 0 {
        return;
    }
    theme::prop(ui, "  Length", |ui| {
        ui.label(format!("{:.2} m", path.length()))
            .on_hover_text(format!("Length of {} along the way", f.key));
    });
    if count > 1 {
        let each = |s: usize| {
            let to = (s + 1) % points.len();
            format!("{s}\u{2013}{to}: {:.2} m", path.segment_length(s))
        };
        let each: Vec<String> = (0..count).map(each).collect();
        let text = RichText::new(each.join(", ")).size(11.5);
        ui.add(egui::Label::new(text.color(c::TEXT_FAINT)).wrap());
    }
}

/// A value the schema has no widget for, as the file writes it.
fn as_written(ui: &mut egui::Ui, f: &PropField) {
    let text = ron::to_string(&f.value).unwrap_or_default();
    theme::prop(ui, &f.key, |ui| {
        ui.add(egui::Label::new(RichText::new(text).monospace().size(11.5)).truncate());
    });
}

fn hint(f: &FieldSchema) -> String {
    let mut lines = Vec::new();
    if !f.help.is_empty() {
        lines.push(f.help.clone());
    }
    lines.push(match f.range_text() {
        Some(r) => format!("{}: {} ({r})", f.key, f.ty().label()),
        None => format!("{}: {}", f.key, f.ty().label()),
    });
    lines.join("\n")
}

/// The rows of the fields `have` of a block or a structure: the schema's in
/// its order, then what the file has and the schema doesn't. `check` says what
/// is wrong with one (a structure's are said with it), `place` where the
/// entity of a block is.
fn rows(
    ui: &mut egui::Ui,
    have: &mut Vec<PropField>,
    want: &[FieldSchema],
    path: &str,
    choices: &Choices,
    check: &dyn Fn(&PropField) -> Vec<String>,
    place: Option<Mat34>,
) {
    let inner = |key: &str| match path {
        "" => key.to_string(),
        path => format!("{path} {key}"),
    };
    for f in want {
        let path = inner(&f.key);
        let Some(at) = have.iter().position(|x| x.key == f.key) else {
            theme::prop(ui, &f.key, |ui| {
                if ui
                    .small_button(format!("{} Set {path}", icon::PLUS))
                    .on_hover_text(hint(f))
                    .clicked()
                {
                    have.push(PropField::new(&f.key, f.new_value()));
                }
                ui.label(RichText::new("not in the file").color(c::TEXT_FAINT));
            });
            continue;
        };
        let field = &mut have[at];
        if field.value.ty() == f.ty() {
            ui.scope(|ui| value(ui, &mut field.value, f, &path, choices))
                .response
                .on_hover_text(hint(f));
            lengths(ui, f, &have[at].value, have, place);
        } else {
            as_written(ui, field);
            if ui
                .small_button(format!("Set {path} to its default"))
                .clicked()
            {
                field.value = f.new_value();
            }
        }
        for w in check(&have[at]) {
            warn(ui, &w);
        }
    }
    let mut gone = None;
    for (i, f) in have.iter().enumerate() {
        if !want.iter().any(|w| w.key == f.key) {
            as_written(ui, f);
            for w in check(f) {
                warn(ui, &w);
            }
            if ui
                .small_button(format!("Remove {}", inner(&f.key)))
                .clicked()
            {
                gone = Some(i);
            }
        }
    }
    if let Some(i) = gone {
        have.remove(i);
    }
}

/// What the buttons of a block ask for.
#[derive(Clone, Copy)]
enum Ask {
    Remove,
    /// To this position.
    Move(usize),
}

/// An entity's blocks of props, a section each, in the order the game reads
/// them. Without a schema their values are shown as the file has them.
/// `place` is where the entity is.
pub fn blocks(
    ui: &mut egui::Ui,
    e: &mut Entity,
    schema: Option<&PropsSchema>,
    choices: &Choices,
    place: Option<Mat34>,
) {
    let labels: Vec<String> = numbered(e.blocks())
        .map(|(nth, p)| block_label(&p.kind, nth))
        .collect();
    let mut asked = None;
    for (i, p) in e.blocks_mut().enumerate() {
        // (The first keeps the name the section always had: whether it is
        // open is remembered by it.)
        let id = match i {
            0 => "c-props".to_string(),
            i => format!("c-props-{i}"),
        };
        let off = if p.enabled { "" } else { ", off" };
        let title = format!("Props ({}{off})", labels[i]);
        theme::component(ui, &id, icon::LIST_BULLETS, c::PROPS, &title, |ui| {
            let at = (i, labels.len());
            if let Some(ask) = component(ui, p, schema, choices, &labels[i], at, place) {
                asked = Some((i, ask));
            }
        });
    }
    if let Some((i, ask)) = asked {
        let mut blocks: Vec<_> = e.blocks().cloned().collect();
        let block = blocks.remove(i);
        if let Ask::Move(to) = ask {
            blocks.insert(to, block);
        }
        e.set_blocks(blocks);
    }
}

/// One block, the `at.0`th of `at.1`.
fn component(
    ui: &mut egui::Ui,
    p: &mut PropsComponent,
    schema: Option<&PropsSchema>,
    choices: &Choices,
    label: &str,
    at: (usize, usize),
    place: Option<Mat34>,
) -> Option<Ask> {
    match schema {
        Some(schema) => with_schema(ui, p, schema, choices, place),
        None => {
            let kind = egui::Label::new(p.kind.as_str()).truncate();
            theme::prop(ui, "Kind", |ui| ui.add(kind));
            for f in &p.fields {
                as_written(ui, f);
            }
            let why = format!("To edit the values, describe the kind in {PROPS_SCHEMA_FILE}");
            let why = RichText::new(why).size(11.5).color(c::TEXT_FAINT);
            ui.add(egui::Label::new(why).wrap());
        }
    }
    buttons(ui, p, label, at)
}

/// A block's kind and fields, as the schema has them.
fn with_schema(
    ui: &mut egui::Ui,
    p: &mut PropsComponent,
    schema: &PropsSchema,
    choices: &Choices,
    place: Option<Mat34>,
) {
    let mut to = None;
    theme::prop(ui, "Kind", |ui| {
        egui::ComboBox::from_id_salt("props-kind")
            .selected_text(p.kind.as_str())
            .truncate()
            .height(340.0)
            .close_behavior(closes(schema.kinds.len()))
            .show_ui(ui, |ui| {
                let n = schema.kinds.len();
                let k = choose(ui, n, |i| kind_option(schema, i), &p.kind);
                to = k.map(|i| &schema.kinds[i]).filter(|k| k.kind != p.kind);
            })
            .response
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Props kind")
            });
    });
    if let Some(k) = to {
        *p = with_kind(p, schema.kind(&p.kind), k);
    }
    match schema.kind(&p.kind) {
        Some(k) => {
            if !k.help.is_empty() {
                let help = RichText::new(&k.help).size(11.5).color(c::TEXT_FAINT);
                ui.add(egui::Label::new(help).wrap());
            }
            let check = |f: &PropField| k.check_all(f);
            rows(ui, &mut p.fields, &k.fields, "", choices, &check, place);
        }
        None => {
            for w in schema.check(p) {
                warn(ui, &w);
            }
            for f in &p.fields {
                as_written(ui, f);
            }
        }
    }
}

/// On or off, up, down and out: what any block has.
fn buttons(
    ui: &mut egui::Ui,
    p: &mut PropsComponent,
    label: &str,
    at: (usize, usize),
) -> Option<Ask> {
    let mut ask = None;
    ui.horizontal_wrapped(|ui| {
        let r = ui
            .checkbox(&mut p.enabled, "Enabled")
            .on_hover_text("The game reads a block that is off too, and that it is off");
        let name = format!("Enable {label}");
        let on = p.enabled;
        r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, &name));
        let (i, n) = at;
        if i > 0
            && theme::named_icon_button(ui, icon::ARROW_UP, &format!("Move {label} up")).clicked()
        {
            ask = Some(Ask::Move(i - 1));
        }
        if i + 1 < n
            && theme::named_icon_button(ui, icon::ARROW_DOWN, &format!("Move {label} down"))
                .clicked()
        {
            ask = Some(Ask::Move(i + 1));
        }
        let remove = RichText::new(format!("{} Remove", icon::TRASH)).color(c::ERROR);
        let r = ui.small_button(remove);
        if n > 1 {
            let name = format!("Remove {label}");
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
        }
        if r.clicked() {
            ask = Some(Ask::Remove);
        }
    });
    ask
}

/// `p`, of the kind `old`, as another one: its fields, with the values that
/// mean the same there. One that is off stays off.
fn with_kind(p: &PropsComponent, old: Option<&KindSchema>, k: &KindSchema) -> PropsComponent {
    let mut new = k.new_props();
    new.enabled = p.enabled;
    for f in &mut new.fields {
        let same = |v: &&PropValue| {
            let field = PropField::new(f.key.as_str(), (*v).clone());
            // (A reference names no kind: that is the schema's.)
            let refers =
                |(_, v): (_, &PropValue)| matches!(v, PropValue::Block(_) | PropValue::Blocks(_));
            let points_at = |k: Option<&KindSchema>| {
                k.and_then(|k| k.field(&f.key))
                    .map(|f| (f.block.clone(), f.fields.clone()))
            };
            v.ty() == f.value.ty()
                && k.check_all(&field).is_empty()
                && (!field.leaves().into_iter().any(refers) || points_at(old) == points_at(Some(k)))
        };
        if let Some(v) = p.get(&f.key).filter(same) {
            f.value = v.clone();
        }
    }
    new
}

/// What the override editor needs from the project.
pub struct Parts<'a> {
    pub schema: Option<&'a PropsSchema>,
    pub choices: &'a Choices<'a>,
    pub collider: crate::panels::inspector::ColliderChoices<'a>,
    /// What the instance has in the view.
    pub items: &'a [DrawItem],
    /// The name of its root there (`post/turret`).
    pub root: String,
    /// Where the instance is, and what it is: for the parts that are hidden,
    /// which the view does not have.
    pub at: Option<Mat34>,
    pub lib: &'a Library,
    pub inst: PrefabInstance,
    /// Its parts as it has them, worked out for the first hidden one asked for.
    pub tree: OnceCell<Option<Entity>>,
}

impl Parts<'_> {
    /// Where the part `target` is, or would be if it were not hidden.
    fn place(&self, target: &str) -> Option<Mat34> {
        let is = |name: &str| match name.strip_prefix(self.root.as_str()) {
            Some("") => target.is_empty(),
            Some(rest) => !target.is_empty() && rest.strip_prefix('/') == Some(target),
            None => false,
        };
        let shown = self.items.iter().find(|i| is(&i.name));
        shown.map(|i| i.matrix).or_else(|| {
            let own = || self.lib.expand(&self.inst).ok().map(|(own, _)| own);
            let mut part = self.tree.get_or_init(own).as_ref()?;
            let mut at = self.at?.mul(&part.transform.matrix());
            for name in target.split('/').filter(|n| !n.is_empty()) {
                part = part.children.iter().find(|c| c.name == name)?;
                at = at.mul(&part.transform.matrix());
            }
            Some(at)
        })
    }
}

/// A row that says whether the instance has its own value of something.
fn own(ui: &mut egui::Ui, on: bool, label: &str) -> Option<bool> {
    let mut now = on;
    ui.checkbox(&mut now, label).changed().then_some(now)
}

/// What the instance changes in the part `e` beside the material, the tint
/// and `visible`: its place, its props by key, its shadow and its collider.
pub fn part_overrides(ui: &mut egui::Ui, e: &Entity, o: &mut Override, parts: &Parts) {
    // Its place, each of the three on its own.
    let t = &mut o.transform;
    let base = &e.transform;
    let place = |ui: &mut egui::Ui, slot: &mut Option<[f32; 3]>, label: &str, from, speed| {
        if let Some(on) = own(ui, slot.is_some(), label) {
            *slot = on.then_some(from);
        }
        if let Some(v) = slot {
            theme::vec3_row(ui, &label["Own ".len()..], v, speed, "");
        }
    };
    place(ui, &mut t.pos, "Own position", base.pos, 0.05);
    // (Its two forms are one override.)
    let turned = t.rot.is_some() || t.quat.is_some();
    match own(ui, turned, "Own rotation") {
        Some(true) => t.set_rotation(base),
        Some(false) => (t.rot, t.quat) = (None, None),
        None => {}
    }
    if t.rot.is_some() || t.quat.is_some() {
        let shown = t.over(*base);
        let mut now = shown;
        super::inspector::rotation_row(ui, "rotation", &mut now, &o.target);
        if now != shown {
            t.set_rotation(&now);
        }
    }
    place(ui, &mut t.scale, "Own scale", base.scale, 0.01);
    // Props by key: the ones the part has, block by block.
    let many = e.blocks().count() > 1;
    for (i, (nth, p)) in numbered(e.blocks()).enumerate() {
        block_overrides(ui, p, (i, nth, many), o, parts);
    }
    if let Some(on) = own(ui, o.shadow.is_some(), "Own shadow") {
        o.shadow = on.then(|| e.shadow.unwrap_or_default());
    }
    if let Some(sh) = &mut o.shadow {
        let has_box = e.collider.is_some() || e.model.is_some();
        crate::panels::inspector::shadow_fields(ui, sh, e.model.is_some(), has_box);
    }
    theme::prop(ui, "Collider", |ui| {
        let shown = match &o.collider {
            None => "The prefab's",
            Some(ColliderOverride::Replace(_)) => "Its own",
            Some(ColliderOverride::Remove) => "None",
        };
        egui::ComboBox::from_id_salt("own-collider")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(o.collider.is_none(), "The prefab's")
                    .clicked()
                {
                    o.collider = None;
                }
                let replaced = matches!(o.collider, Some(ColliderOverride::Replace(_)));
                if ui.selectable_label(replaced, "Its own").clicked() && !replaced {
                    let from = e.collider.clone().unwrap_or_default();
                    o.collider = Some(ColliderOverride::Replace(from));
                }
                let removed = matches!(o.collider, Some(ColliderOverride::Remove));
                if e.collider.is_some() && ui.selectable_label(removed, "None").clicked() {
                    o.collider = Some(ColliderOverride::Remove);
                }
            })
            .response
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Own collider")
            });
    });
    if let Some(ColliderOverride::Replace(col)) = &mut o.collider {
        let mut scale = e.transform.scale;
        if let Some(s) = o.transform.scale {
            scale = s;
        }
        crate::panels::inspector::collider_fields(
            ui,
            col,
            e.model.is_some(),
            scale,
            &parts.collider,
        );
    }
}

/// What the instance changes in the block `p` of a part: its `at.0`th, the
/// `at.1`th of its kind, `at.2` when the part has others. The only block's
/// fields are the override's `props`; with several each has its own list, and
/// `props` a file already has, which is the first block's, moves there when
/// somebody changes that block.
fn block_overrides(
    ui: &mut egui::Ui,
    p: &PropsComponent,
    at: (usize, usize, bool),
    o: &mut Override,
    parts: &Parts,
) {
    let (i, nth, many) = at;
    let kind = parts.schema.and_then(|s| s.kind(&p.kind));
    let label = block_label(&p.kind, nth);
    let mine = |b: &BlockOverride| b.kind == p.kind && b.nth == nth;
    let of = if many {
        format!("{label} ")
    } else {
        String::new()
    };
    // Its entry in the override, made when asked for.
    let entry = |o: &mut Override| {
        o.blocks.iter().position(mine).unwrap_or_else(|| {
            o.blocks.push(BlockOverride {
                kind: p.kind.clone(),
                nth,
                ..BlockOverride::default()
            });
            o.blocks.len() - 1
        })
    };
    let tidy = |o: &mut Override| o.blocks.retain(|b| !mine(b) || !b.is_empty());
    let before = (many && i == 0 && !o.props.is_empty()).then(|| o.clone());
    ui.push_id(("own-block", i), |ui| {
        if many {
            ui.label(RichText::new(&label).size(12.0).color(c::PROPS));
        }
        let has = |o: &Override| o.blocks.iter().find(|b| mine(b)).and_then(|b| b.enabled);
        if many || has(o).is_some() {
            if let Some(on) = own(ui, has(o).is_some(), &format!("Own {of}enabled")) {
                let k = entry(o);
                o.blocks[k].enabled = on.then_some(p.enabled);
                tidy(o);
            }
            if let Some(b) = o.blocks.iter_mut().find(|b| mine(b))
                && let Some(on) = &mut b.enabled
            {
                ui.checkbox(on, format!("Enable {label} here"));
            }
        }
        for f in &p.fields {
            let place = |fields: &[PropField]| fields.iter().position(|x| x.key == f.key);
            let in_props = (i == 0).then(|| place(&o.props)).flatten();
            let in_block = o.blocks.iter().position(mine);
            let in_block = in_block.and_then(|k| Some((k, place(&o.blocks[k].fields)?)));
            let on = in_props.is_some() || in_block.is_some();
            match own(ui, on, &format!("Own {of}{}", f.key)) {
                Some(true) if many => {
                    let k = entry(o);
                    o.blocks[k].fields.push(f.clone());
                }
                Some(true) => o.props.push(f.clone()),
                Some(false) => {
                    if let Some(at) = in_props {
                        o.props.remove(at);
                    }
                    if let Some((k, at)) = in_block {
                        o.blocks[k].fields.remove(at);
                        tidy(o);
                    }
                }
                None => {}
            }
            // (The one that wins: a block's own list is applied last.)
            let own_fields = o
                .blocks
                .iter_mut()
                .filter(|b| mine(b))
                .flat_map(|b| &mut b.fields);
            let first = o.props.iter_mut().filter(|_| i == 0);
            let Some(field) = own_fields.chain(first).find(|x| x.key == f.key) else {
                continue;
            };
            let of = kind.and_then(|k| k.field(&f.key));
            let of = of.filter(|s| s.ty() == field.value.ty());
            match of {
                Some(s) => value(ui, &mut field.value, s, &f.key, parts.choices),
                None => as_written(ui, field),
            }
            let wrong = kind.map_or(Vec::new(), |k| k.check_all(field));
            if let Some(s) = of.filter(|s| s.gizmo.is_some()) {
                // (The block as the game reads it: with all the instance
                // changes there.)
                let read = |x: &PropField| {
                    let own = o.fields_of(i == 0, &p.kind, nth);
                    own.filter(|y| y.key == x.key).last().unwrap_or(x).clone()
                };
                let block: Vec<PropField> = p.fields.iter().map(read).collect();
                if let Some(now) = block.iter().find(|x| x.key == f.key) {
                    lengths(ui, s, &now.value, &block, parts.place(&o.target));
                }
            }
            for w in wrong {
                warn(ui, &w);
            }
        }
    });
    if before.is_some_and(|b| b != *o) && !o.props.is_empty() {
        let k = entry(o);
        let mut fields = std::mem::take(&mut o.props);
        let own = &mut o.blocks[k].fields;
        fields.retain(|f| own.iter().all(|x| x.key != f.key));
        own.splice(0..0, fields);
    }
}

/// How many things an override changes that [`part_overrides`] shows.
pub fn count(o: &Override) -> usize {
    let t = &o.transform;
    let turned = t.rot.is_some() || t.quat.is_some();
    [t.pos.is_some(), turned, t.scale.is_some()]
        .into_iter()
        .chain([o.shadow.is_some(), o.collider.is_some()])
        .filter(|on| *on)
        .count()
        + o.props.len()
        + o.blocks
            .iter()
            .map(|b| b.fields.len() + usize::from(b.enabled.is_some()))
            .sum::<usize>()
}

/// The overrides of `inst` that change nothing: no part has their name, or
/// the part lacks what they change. Each can be removed.
pub fn stale(ui: &mut egui::Ui, root: &Entity, inst: &mut PrefabInstance) {
    let mut gone = None;
    for (i, o) in inst.overrides.iter().enumerate() {
        let part = trino_scene::prefab::find_by_name_path_ref(root, &o.target);
        let problems = match part {
            None => vec![format!("`{}` is not in the prefab any more", o.target)],
            Some(_) => o.problems(root),
        };
        for p in &problems {
            warn(ui, p);
        }
        if !problems.is_empty()
            && ui
                .small_button(format!("Remove the override of {}", o.target))
                .clicked()
        {
            gone = Some(i);
        }
    }
    if let Some(i) = gone {
        inst.overrides.remove(i);
    }
}

#[cfg(test)]
mod tests {
    use trino_core::Vec3;

    use super::*;

    /// The whole prefab is copied for a hidden part alone: an instance's
    /// Inspector is drawn on every frame.
    #[test]
    fn only_a_hidden_part_makes_the_instances_tree() {
        let mut root = Entity::new("post");
        for (name, x) in [("seen", 1.0), ("unseen", 2.0)] {
            let mut part = Entity::new(name);
            part.transform.pos = [x, 0.0, 0.0];
            part.visible = name == "seen";
            root.children.push(part);
        }
        let mut lib = Library::default();
        let prefab = trino_scene::Prefab::new(root);
        lib.prefabs.insert("prefabs/post".into(), prefab);
        let inst = PrefabInstance::new("prefabs/post");
        let mut e = Entity::new("e");
        e.prefab = Some(inst.clone());
        let mut scene = trino_scene::Scene::new("s");
        scene.entities.push(e);
        let resolved = trino_scene::resolve(&scene, &lib, 0.0);
        let choices = Choices {
            assets: Vec::new(),
            scene: &resolved,
            names: &Names::default(),
            prefab_root: None,
        };
        let parts = Parts {
            schema: None,
            choices: &choices,
            collider: crate::panels::inspector::ColliderChoices {
                models: &[],
                layers: &[],
                path: None,
            },
            items: &resolved.items,
            root: "e/post".into(),
            at: Some(Mat34::IDENTITY),
            lib: &lib,
            inst,
            tree: OnceCell::new(),
        };
        let x = |part: &str| parts.place(part).map(|at| at.transform_point(Vec3::ZERO).x);
        assert_eq!(x("seen"), Some(1.0));
        assert!(parts.tree.get().is_none(), "the view had it");
        assert_eq!(x("unseen"), Some(2.0));
        assert!(parts.tree.get().is_some());
        assert_eq!(x("none"), None);
    }

    #[test]
    fn another_kind_keeps_the_values_that_fit() {
        let schema = PropsSchema::from_ron(
            r#"(version: 1, kinds: [(kind: "b", fields: [
                (key: "speed", default: F32(1.0)),
                (key: "size", default: I32(2)),
                (key: "new", default: Bool(true)),
            ])])"#,
        )
        .unwrap();
        let mut old = PropsComponent::new("a")
            .with("speed", PropValue::F32(7.0))
            .with("size", PropValue::F32(7.0))
            .with("gone", PropValue::Bool(true));
        old.enabled = false;
        let mut new = with_kind(&old, None, schema.kind("b").unwrap());
        assert!(!std::mem::replace(&mut new.enabled, true), "still off");
        assert_eq!(
            new,
            PropsComponent::new("b")
                .with("speed", PropValue::F32(7.0))
                .with("size", PropValue::I32(2))
                .with("new", PropValue::Bool(true))
        );
    }

    /// A name the other kind has no option for, a number out of its range and
    /// a reference to a block of another kind mean nothing there.
    #[test]
    fn another_kind_takes_no_value_that_means_something_else() {
        let kind = |name: &str, options: &str, door: &str, max: f32| {
            format!(
                r#"(kind: "{name}", fields: [
                    (key: "mode", default: Enum("walk"), options: [{options}]),
                    (key: "opens", default: Block((entity: "")), block: "{door}"),
                    (key: "steps", default: Structs([]), fields: [
                        (key: "to", default: Block((entity: "")), block: "{door}")]),
                    (key: "speed", default: F32(1.0), max: {max:?}),
                ])"#
            )
        };
        let schema = PropsSchema::from_ron(&format!(
            r#"(version: 1, kinds: [{}, {}, {}, (kind: "door", fields: []), (kind: "bell", fields: [])])"#,
            kind("a", r#""walk", "run""#, "door", 9.0),
            kind("like", r#""run", "walk""#, "door", 9.0),
            kind("other", r#""walk", "swim""#, "bell", 5.0),
        ))
        .unwrap();
        let at = BlockRef {
            entity: "gate".into(),
            nth: 1,
        };
        let to = PropField::new("to", PropValue::Block(at.clone()));
        let old = PropsComponent::new("a")
            .with("mode", PropValue::Enum("run".into()))
            .with("opens", PropValue::Block(at))
            .with("steps", PropValue::Structs(vec![vec![to]]))
            .with("speed", PropValue::F32(7.0));
        let as_kind = |k: &str| with_kind(&old, schema.kind("a"), schema.kind(k).unwrap());
        assert_eq!(as_kind("like").fields, old.fields);
        let other = schema.kind("other").unwrap();
        assert_eq!(as_kind("other"), other.new_props());
    }
}
