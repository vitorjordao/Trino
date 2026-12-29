//! Inspector › Props (issue #175, ADR 0092): the fields of an entity's kind
//! from the project's schema (`assets/props.schema.ron`), and what a prefab
//! instance changes in one of its parts.
//!
//! Showing a value never writes it: one the schema refuses stays as the file
//! has it, with a warning, until somebody edits it.

use std::cell::OnceCell;

use eframe::egui::{self, RichText};
use trino_core::Mat34;
use trino_scene::curve::{KeyDef, TangentDef, WrapDef};
use trino_scene::props::{block_label, numbered};
use trino_scene::schema::{FieldSchema, GizmoShape, PROPS_SCHEMA_FILE, PropsSchema};
use trino_scene::{
    BlockOverride, BlockRef, ColliderOverride, CurveProp, DrawItem, Entity, Library, Override,
    PrefabInstance, PropField, PropValue, PropsComponent,
};

use super::marks::{Marks, Row};
use super::pickers::{self, Element};
pub use super::pickers::{Choices, Names, kinds_menu};
use crate::app::Cmd;
use crate::multi::blocks::{BlockEdit, Which};
use crate::multi::clip::Part;
use crate::theme::{self, c, icon, several};
use crate::tools::prop_gizmo;

pub(crate) fn warn(ui: &mut egui::Ui, text: &str) {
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
        ui.ctx().accesskit_node_builder(r.id, |node| {
            node.set_label(name);
            if several::mixed() {
                node.clear_numeric_value();
                node.set_value(several::DASH);
            }
        });
    } else {
        let speed = if N::INTEGRAL { 0.1 } else { 0.02 };
        let drag = theme::drag(v).speed(speed).range(range).suffix(suffix);
        named(ui.add(drag), name);
    }
}

/// Two or three numbers, each a field of its own.
fn vector(ui: &mut egui::Ui, v: &mut [f32], f: &FieldSchema, name: &str, at: Row) {
    ui.spacing_mut().item_spacing.x = 3.0;
    ui.spacing_mut().button_padding.x = 2.0;
    let w = ((ui.available_width() - 4.0) / v.len() as f32 - 3.0).max(26.0);
    let (lo, hi) = limits(f, f64::from(f32::MIN), f64::from(f32::MAX));
    for (i, (x, axis)) in v.iter_mut().zip(["X", "Y", "Z"]).enumerate() {
        let drag = theme::drag(x)
            .speed(0.05)
            .range(lo as f32..=hi as f32)
            .max_decimals(if w < 52.0 { 1 } else { 3 });
        at.index(i, name).edit(ui, |ui| {
            named(ui.add_sized([w, 22.0], drag), &format!("{name} {axis}"));
        });
    }
}

/// A list, an element per row: its handle, its remove button, its value.
fn list<T: Clone>(
    ui: &mut egui::Ui,
    items: &mut Vec<T>,
    new: T,
    path: &str,
    at: Row,
    mut edit: impl FnMut(&mut egui::Ui, &mut T, &str, Row),
) {
    let id = ui.id().with(("list", path));
    let n = items.len();
    let (mut asked, mut places) = (None, Vec::with_capacity(n));
    for (i, x) in items.iter_mut().enumerate() {
        let element = format!("Prop {path} {i}");
        let here = at.index(i, &element);
        let mut ask = |a| asked = Some((i, a));
        let r = ui.push_id(i, |ui| {
            let mut lifted = None;
            let handle = |ui: &mut egui::Ui| lifted = pickers::handle(ui, id, (i, n), path);
            let mut gone = false;
            theme::prop_with(ui, handle, |ui| {
                let remove = format!("Remove {element}");
                gone = theme::named_icon_button(ui, icon::X, &remove).clicked();
                here.edit(ui, |ui| edit(ui, x, &element, here));
            });
            if let Some(a) = lifted.or(gone.then_some(Element::Remove)) {
                ask(a);
            }
        });
        places.push(r.response.rect);
    }
    if let Some((i, a)) = asked.or_else(|| pickers::reorder(ui, id, &places)) {
        a.apply(items, i);
    }
    theme::prop(ui, "", |ui| {
        if ui
            .small_button(format!("{} Add to {path}", icon::PLUS))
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
        .selected_text(several::shown(shown))
        .width(w)
        .truncate()
        .show_ui(ui, |ui| {
            for (x, label) in all {
                if theme::option(ui, x == v, *label) {
                    *v = *x;
                }
            }
        })
        .response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name));
}

/// A list of structures: the fields of each, and its place.
fn structures(
    ui: &mut egui::Ui,
    l: &mut Vec<Vec<PropField>>,
    f: &FieldSchema,
    path: &str,
    choices: &Choices,
    row: Row,
) {
    let id = ui.id().with(("list", path));
    let n = l.len();
    let (mut asked, mut places) = (None, Vec::with_capacity(n));
    for (i, group) in l.iter_mut().enumerate() {
        let at = format!("{path} {i}");
        let r = ui.push_id(i, |ui| {
            let mut lifted = None;
            let handle = |ui: &mut egui::Ui| lifted = pickers::handle(ui, id, (i, n), path);
            theme::prop_with(ui, handle, |ui| {
                let mut button = |glyph, what: &str, ask| {
                    if theme::named_icon_button(ui, glyph, &format!("{what} Prop {at}")).clicked() {
                        asked = Some((i, ask));
                    }
                };
                button(icon::X, "Remove", Element::Remove);
                button(icon::COPY_SIMPLE, "Duplicate", Element::Duplicate);
                if i > 0 {
                    button(icon::ARROW_UP, "Move up", Element::Move(i - 1));
                }
                if i + 1 < n {
                    button(icon::ARROW_DOWN, "Move down", Element::Move(i + 1));
                }
            });
            if let Some(a) = lifted {
                asked = Some((i, a));
            }
            ui.indent("fields", |ui| {
                let here = row.index(i, &at);
                rows(ui, group, &f.fields, &at, choices, here, &|_| Vec::new())
            });
        });
        places.push(r.response.rect);
    }
    if let Some((i, a)) = asked.or_else(|| pickers::reorder(ui, id, &places)) {
        a.apply(l, i);
    }
    theme::prop(ui, "", |ui| {
        if ui
            .small_button(format!("{} Add to {path}", icon::PLUS))
            .clicked()
        {
            l.push(f.new_group());
        }
        if n > 0 && {
            let r = ui.small_button("Clear");
            let name = format!("Clear {path}");
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
            r.clicked()
        } {
            l.clear();
        }
    });
}

/// A curve as a table of its keys, with its shape above.
fn curve(ui: &mut egui::Ui, v: &mut CurveProp, path: &str, at: Row) {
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
    let before = name("before");
    at.field("pre", &before).prop(ui, "  before", |ui| {
        pick(ui, &mut v.pre, &WRAPS, &before, 90.0)
    });
    let after = name("after");
    at.field("post", &after).prop(ui, "  after", |ui| {
        pick(ui, &mut v.post, &WRAPS, &after, 90.0)
    });
    let mut gone = None;
    let many = v.keys.len() > 1;
    for (i, k) in v.keys.iter_mut().enumerate() {
        let name = |what: &str| format!("Prop {path} {i} {what}");
        let key = at.field("keys", path).index(i, path);
        ui.push_id(i, |ui| {
            theme::prop(ui, &format!("  key {i}"), |ui| {
                // (Two numbers and the button.)
                let rest = 32.0 + 2.0 * ui.spacing().item_spacing.x;
                let w = ((ui.available_width() - rest) / 2.0).max(24.0);
                for (x, what) in [(&mut k.time, "time"), (&mut k.value, "value")] {
                    let drag = theme::drag(x).speed(0.02).max_decimals(3);
                    key.field(what, path).edit(ui, |ui| {
                        named(ui.add_sized([w, 22.0], drag), &name(what)).on_hover_text(what);
                    });
                }
                if many
                    && theme::named_icon_button(ui, icon::X, &format!("Remove key {i} of {path}"))
                        .clicked()
                {
                    gone = Some(i);
                }
            });
            for (t, label, what, field) in [
                (&mut k.in_tangent, "  in", "in", "in_tangent"),
                (&mut k.out, "  out", "out", "out"),
            ] {
                let called = name(what);
                key.field(field, &called).prop(ui, label, |ui| {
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
fn value(
    ui: &mut egui::Ui,
    v: &mut PropValue,
    f: &FieldSchema,
    path: &str,
    choices: &Choices,
    at: Row,
) {
    use PropValue::*;
    let key = f.key.as_str();
    // (The row's label is the key: the widget's own name tells them apart.)
    let name = format!("Prop {path}");
    let name = name.as_str();
    let row = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
        ui.push_id(key, |ui| {
            at.prop(ui, key, |ui| add(ui));
        });
    };
    let title = |ui: &mut egui::Ui, n: usize| {
        at.prop(ui, key, |ui| {
            ui.label(RichText::new(format!("{n} in the list")).color(c::TEXT_FAINT));
        });
        let (shorter, of) = (at.shorter(), at.others());
        if shorter > 0 {
            let says = match (shorter, of) {
                (1, 1) => "Fewer in the other one: an edit of what it lacks is not its".into(),
                _ => format!(
                    "Fewer in {shorter} of the {of} others: an edit of what they lack is not theirs"
                ),
            };
            let says = RichText::new(says).size(11.5).color(c::ACCENT_TEXT);
            ui.add(egui::Label::new(says).wrap());
        }
    };
    let text = |ui: &mut egui::Ui, s: &mut String, name: &str| {
        let w = ui.available_width() - 4.0;
        let r = theme::text(ui, s, w);
        let name = name.to_string();
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, &name));
    };
    let assets = || choices.assets.clone();
    let asset = |ui: &mut egui::Ui, x: &mut String, name: &str| {
        let mut ask = |cmd| choices.asked.borrow_mut().push(cmd);
        if let Some(to) = pickers::asset(ui, x, &assets, name, None, &mut ask) {
            *x = to;
        }
    };
    match v {
        I32(x) => row(ui, &mut |ui| number(ui, x, f, name, true)),
        F32(x) => row(ui, &mut |ui| number(ui, x, f, name, true)),
        Bool(x) => row(ui, &mut |ui| {
            let r = theme::check(ui, x, "");
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Checkbox, true, name));
        }),
        Text(x) => row(ui, &mut |ui| text(ui, x, name)),
        Vec2(x) => row(ui, &mut |ui| vector(ui, x, f, name, at)),
        Vec3(x) => row(ui, &mut |ui| vector(ui, x, f, name, at)),
        Color(x) => row(ui, &mut |ui| {
            theme::color_rgba(ui, x);
        }),
        Asset(x) => row(ui, &mut |ui| asset(ui, x, name)),
        Entity(x) => row(ui, &mut |ui| pickers::entity(ui, x, choices, name)),
        Enum(x) => row(ui, &mut |ui| pickers::option_of(ui, x, &f.options, name)),
        Flags(x) => row(ui, &mut |ui| {
            ui.horizontal_wrapped(|ui| {
                for o in &f.options {
                    let mut on = x.contains(o);
                    let r = at
                        .field(o, name)
                        .edit(ui, |ui| theme::check(ui, &mut on, o));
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
            at.prop(ui, key, |_| {});
            ui.push_id(key, |ui| {
                ui.indent("fields", |ui| {
                    rows(ui, x, &f.fields, path, choices, at, &|_| Vec::new())
                });
            });
        }
        Block(x) => row(ui, &mut |ui| pickers::block(ui, x, &f.block, choices, name)),
        Curve(x) => {
            at.prop(ui, key, |ui| {
                let n = x.keys.len();
                ui.label(RichText::new(format!("{n} keys")).color(c::TEXT_FAINT));
            });
            ui.push_id(key, |ui| curve(ui, x, path, at));
        }
        Enums(x) => {
            title(ui, x.len());
            let first = f.options.first().cloned().unwrap_or_default();
            list(ui, x, first, path, at, |ui, x, n, _| {
                pickers::option_of(ui, x, &f.options, n)
            });
        }
        Blocks(x) => {
            title(ui, x.len());
            list(ui, x, BlockRef::default(), path, at, |ui, x, n, _| {
                pickers::block(ui, x, &f.block, choices, n)
            });
        }
        Structs(x) => {
            title(ui, x.len());
            ui.push_id(key, |ui| structures(ui, x, f, path, choices, at));
        }
        I32s(x) => {
            title(ui, x.len());
            list(ui, x, 0, path, at, |ui, x, n, _| number(ui, x, f, n, false));
        }
        F32s(x) => {
            title(ui, x.len());
            list(ui, x, 0.0, path, at, |ui, x, n, _| {
                number(ui, x, f, n, false)
            });
        }
        Bools(x) => {
            title(ui, x.len());
            list(ui, x, false, path, at, |ui, x, _, _| {
                theme::check(ui, x, "");
            });
        }
        Texts(x) => {
            title(ui, x.len());
            list(ui, x, String::new(), path, at, |ui, x, n, _| text(ui, x, n));
        }
        Vec2s(x) => {
            title(ui, x.len());
            list(ui, x, [0.0; 2], path, at, |ui, x, n, at| {
                vector(ui, x, f, n, at)
            });
        }
        Vec3s(x) => {
            title(ui, x.len());
            list(ui, x, [0.0; 3], path, at, |ui, x, n, at| {
                vector(ui, x, f, n, at)
            });
        }
        Colors(x) => {
            title(ui, x.len());
            list(ui, x, [255; 4], path, at, |ui, x, _, _| {
                theme::color_rgba(ui, x);
            });
        }
        Assets(x) => {
            title(ui, x.len());
            let first = choices.assets.first().cloned().unwrap_or_default();
            list(ui, x, first, path, at, |ui, x, n, _| asset(ui, x, n));
        }
        Entities(x) => {
            title(ui, x.len());
            list(ui, x, String::new(), path, at, |ui, x, n, _| {
                pickers::entity(ui, x, choices, n)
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
/// is wrong with one (a structure's are said with it); `row` is of what has them.
fn rows(
    ui: &mut egui::Ui,
    have: &mut Vec<PropField>,
    want: &[FieldSchema],
    path: &str,
    choices: &Choices,
    row: Row,
    check: &dyn Fn(&PropField) -> Vec<String>,
) {
    let top = path.is_empty();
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
            let name = format!("Prop {path}");
            let here = row.field(&f.key, &name);
            ui.scope(|ui| value(ui, &mut field.value, f, &path, choices, here))
                .response
                .on_hover_text(hint(f));
            // (What a list or a structure holds has no gizmo of its own.)
            if top {
                lengths(ui, f, &have[at].value, have, choices.place);
            }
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

/// An entity's blocks of props, a section each, in the order the game reads
/// them, and what is asked of one ([`BlockEdit`]). Without a schema their
/// values are shown as the file has them.
pub fn blocks(
    ui: &mut egui::Ui,
    e: &mut Entity,
    schema: Option<&PropsSchema>,
    choices: &Choices,
    marks: &Marks,
) -> Option<BlockEdit> {
    let all: Vec<Which> = numbered(e.blocks())
        .map(|(nth, p)| Which::new(&p.kind, nth))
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
        let label = all[i].label();
        let title = format!("Props ({label}{off})");
        theme::component(ui, &id, icon::LIST_BULLETS, c::PROPS, &title, |ui| {
            let row = marks.block(all[i].at(), &label);
            row.who_has(ui);
            if let Some(ask) = component(ui, p, schema, choices, (i, &all), row) {
                asked = Some(ask);
            }
        });
    }
    asked
}

/// One block, the `at.0`th of `at.1`.
fn component(
    ui: &mut egui::Ui,
    p: &mut PropsComponent,
    schema: Option<&PropsSchema>,
    choices: &Choices,
    at: (usize, &[Which]),
    row: Row,
) -> Option<BlockEdit> {
    let kind = match schema {
        Some(schema) => {
            let kind = with_schema(ui, p, schema, choices, row);
            kind.map(|k| BlockEdit::Kind(at.1[at.0].clone(), k))
        }
        None => {
            let kind = egui::Label::new(p.kind.as_str()).truncate();
            theme::prop(ui, "Kind", |ui| ui.add(kind));
            for f in &p.fields {
                as_written(ui, f);
            }
            let why = format!("To edit the values, describe the kind in {PROPS_SCHEMA_FILE}");
            let why = RichText::new(why).size(11.5).color(c::TEXT_FAINT);
            ui.add(egui::Label::new(why).wrap());
            None
        }
    };
    buttons(ui, p, at, row).or(kind)
}

/// A block's kind and fields, as the schema has them; the kind it is to be.
fn with_schema(
    ui: &mut egui::Ui,
    p: &mut PropsComponent,
    schema: &PropsSchema,
    choices: &Choices,
    row: Row,
) -> Option<String> {
    let mut to = None;
    theme::prop(ui, "Kind", |ui| {
        egui::ComboBox::from_id_salt("props-kind")
            .selected_text(p.kind.as_str())
            .truncate()
            .height(340.0)
            .close_behavior(pickers::closes(schema.kinds.len()))
            .show_ui(ui, |ui| {
                let k = pickers::choose_kind(ui, schema, &p.kind);
                to = k.map(|i| &schema.kinds[i].kind).filter(|k| **k != p.kind);
            })
            .response
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Props kind")
            });
    });
    match schema.kind(&p.kind) {
        Some(k) => {
            if !k.help.is_empty() {
                let help = RichText::new(&k.help).size(11.5).color(c::TEXT_FAINT);
                ui.add(egui::Label::new(help).wrap());
            }
            let fields = row.field("fields", "");
            rows(ui, &mut p.fields, &k.fields, "", choices, fields, &|f| {
                k.check_all(f)
            });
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
    to.cloned()
}

/// On or off, up, down and out, its values taken elsewhere and back to the
/// defaults: what any block has.
fn buttons(
    ui: &mut egui::Ui,
    p: &mut PropsComponent,
    (i, all): (usize, &[Which]),
    row: Row,
) -> Option<BlockEdit> {
    let mut ask = None;
    let this = &all[i];
    let label = this.label();
    ui.horizontal_wrapped(|ui| {
        let on = row.field("enabled", &label);
        let r = on.edit(ui, |ui| theme::check(ui, &mut p.enabled, "Enabled"));
        let r = r.on_hover_text("The game reads a block that is off too, and that it is off");
        let name = format!("Enable {label}");
        let on = p.enabled;
        r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, &name));
        let mut button = |glyph, name: String| theme::named_icon_button(ui, glyph, &name).clicked();
        if i > 0 && button(icon::ARROW_UP, format!("Move {label} up")) {
            ask = Some(BlockEdit::Swap(all[i - 1].clone(), this.clone()));
        }
        if i + 1 < all.len() && button(icon::ARROW_DOWN, format!("Move {label} down")) {
            ask = Some(BlockEdit::Swap(this.clone(), all[i + 1].clone()));
        }
        if button(icon::COPY, format!("Copy the values of {label}")) {
            row.ask(Cmd::CopyValues(Part::Block(this.clone())));
        }
        if button(icon::CLIPBOARD_TEXT, format!("Paste values on {label}")) {
            row.ask(Cmd::PasteValues(Part::Block(this.clone())));
        }
        if row.resets()
            && button(
                icon::ARROW_COUNTER_CLOCKWISE,
                format!("Reset {label} to its defaults"),
            )
        {
            row.ask_reset();
        }
        let remove = RichText::new(format!("{} Remove", icon::TRASH)).color(c::ERROR);
        let r = ui.small_button(remove);
        let name = format!("Remove {label}");
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
        if r.clicked() {
            ask = Some(BlockEdit::Remove(this.clone()));
        }
    });
    ask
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
        let none = Marks::none();
        super::inspector::rotation_row(ui, none.row(""), "rotation", &mut now, &o.target);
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
        let none = Marks::none();
        crate::panels::inspector::shadow_fields(ui, sh, e.model.is_some(), has_box, &none);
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
            &Marks::none(),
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
                Some(s) => {
                    let none = Marks::none();
                    value(ui, &mut field.value, s, &f.key, parts.choices, none.row(""))
                }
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
            asked: Default::default(),
            place: None,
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
}
