//! Inspector › Props (issue #175, ADR 0092): the fields of an entity's kind
//! from the project's schema (`assets/props.schema.ron`), and what a prefab
//! instance changes in one of its parts.
//!
//! Showing a value never writes it: one the schema refuses stays as the file
//! has it, with a warning, until somebody edits it.

use eframe::egui::{self, RichText};
use trino_core::Mat34;
use trino_scene::schema::{FieldSchema, GizmoShape, KindSchema, PropsSchema};
use trino_scene::{
    ColliderOverride, DrawItem, Entity, Override, PrefabInstance, PropField, PropValue,
    PropsComponent, Resolved,
};

use crate::theme::{self, c, icon};
use crate::tools::prop_gizmo;

/// What the reference and asset pickers offer.
#[derive(Default)]
pub struct Choices {
    /// Name paths as a prop writes them (`gameplay/exit`, `./post`).
    pub entities: Vec<String>,
    /// Logical paths (`models/boar`).
    pub assets: Vec<String>,
}

/// The references an entity of `resolved` can write. In a prefab's own
/// document they are relative to its root.
pub fn entity_choices(resolved: &Resolved, prefab_root: Option<&str>) -> Vec<String> {
    let nodes = resolved.items.iter().filter(|i| i.exported());
    let mut names: Vec<String> = match prefab_root {
        None => nodes.map(|i| i.name.clone()).collect(),
        Some(root) => nodes
            .filter_map(|i| match i.name.strip_prefix(root)? {
                "" => Some(".".to_string()),
                rest => Some(format!(".{rest}")),
            })
            .collect(),
    };
    names.sort();
    names.dedup();
    names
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

fn picker(ui: &mut egui::Ui, v: &mut String, options: &[String], name: &str, unset: bool) {
    let shown = if v.is_empty() { "(none)" } else { v.as_str() }.to_string();
    let w = ui.available_width() - 8.0;
    let r = egui::ComboBox::from_id_salt(name)
        .selected_text(shown)
        .width(w.max(40.0))
        .truncate()
        .show_ui(ui, |ui| {
            if unset && ui.selectable_label(v.is_empty(), "(none)").clicked() {
                v.clear();
            }
            for o in options {
                if ui.selectable_label(v == o, o).clicked() {
                    v.clone_from(o);
                }
            }
        })
        .response;
    let name = name.to_string();
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, &name));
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

/// The widgets of one value whose type is the schema's.
fn value(ui: &mut egui::Ui, v: &mut PropValue, f: &FieldSchema, choices: &Choices) {
    use PropValue::*;
    let key = f.key.as_str();
    // (The row's label is the key: the widget's own name tells them apart.)
    let name = format!("Prop {key}");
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
        Asset(x) => row(ui, &mut |ui| picker(ui, x, &choices.assets, name, false)),
        Entity(x) => row(ui, &mut |ui| picker(ui, x, &choices.entities, name, true)),
        I32s(x) => {
            title(ui, x.len());
            list(ui, x, 0, key, |ui, x, n| number(ui, x, f, n, false));
        }
        F32s(x) => {
            title(ui, x.len());
            list(ui, x, 0.0, key, |ui, x, n| number(ui, x, f, n, false));
        }
        Bools(x) => {
            title(ui, x.len());
            list(ui, x, false, key, |ui, x, _| {
                ui.checkbox(x, "");
            });
        }
        Texts(x) => {
            title(ui, x.len());
            list(ui, x, String::new(), key, text);
        }
        Vec2s(x) => {
            title(ui, x.len());
            list(ui, x, [0.0; 2], key, |ui, x, n| vector(ui, x, f, n));
        }
        Vec3s(x) => {
            title(ui, x.len());
            list(ui, x, [0.0; 3], key, |ui, x, n| vector(ui, x, f, n));
        }
        Colors(x) => {
            title(ui, x.len());
            list(ui, x, [255; 4], key, |ui, x, _| {
                theme::color_rgba(ui, x);
            });
        }
        Assets(x) => {
            title(ui, x.len());
            let first = choices.assets.first().cloned().unwrap_or_default();
            list(ui, x, first, key, |ui, x, n| {
                picker(ui, x, &choices.assets, n, false)
            });
        }
        Entities(x) => {
            title(ui, x.len());
            list(ui, x, String::new(), key, |ui, x, n| {
                picker(ui, x, &choices.entities, n, true)
            });
        }
    }
}

/// Under the points of a path: how long it is, and from each point to the
/// next, as the Scene view draws it (issue #338). `at` is where its entity is
/// in the view, which only a gizmo that takes its scale needs.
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
    let at = if g.scaled { at } else { Some(Mat34::IDENTITY) };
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

/// The rows of `p`: the schema's fields in its order, then what the file has
/// and the schema doesn't.
fn fields(
    ui: &mut egui::Ui,
    p: &mut PropsComponent,
    kind: &KindSchema,
    choices: &Choices,
    place: Option<Mat34>,
) {
    for f in &kind.fields {
        let Some(at) = p.fields.iter().position(|x| x.key == f.key) else {
            theme::prop(ui, &f.key, |ui| {
                if ui
                    .small_button(format!("{} Set {}", icon::PLUS, f.key))
                    .on_hover_text(hint(f))
                    .clicked()
                {
                    p.fields.push(PropField::new(&f.key, f.default.clone()));
                }
                ui.label(RichText::new("not in the file").color(c::TEXT_FAINT));
            });
            continue;
        };
        let field = &mut p.fields[at];
        if field.value.ty() == f.ty() {
            ui.scope(|ui| value(ui, &mut field.value, f, choices))
                .response
                .on_hover_text(hint(f));
            lengths(ui, f, &p.fields[at].value, &p.fields, place);
        } else {
            as_written(ui, field);
            if ui
                .small_button(format!("Set {} to its default", f.key))
                .clicked()
            {
                field.value = f.default.clone();
            }
        }
        if let Some(w) = kind.check(&p.fields[at]) {
            warn(ui, &w);
        }
    }
    let mut gone = None;
    for (i, f) in p.fields.iter().enumerate() {
        if kind.field(&f.key).is_none() {
            as_written(ui, f);
            warn(ui, &kind.check(f).unwrap_or_default());
            if ui.small_button(format!("Remove {}", f.key)).clicked() {
                gone = Some(i);
            }
        }
    }
    if let Some(i) = gone {
        p.fields.remove(i);
    }
}

/// An entity's Props component; `place` is where the entity is in the view.
/// Returns true to remove it.
pub fn component(
    ui: &mut egui::Ui,
    p: &mut PropsComponent,
    schema: &PropsSchema,
    choices: &Choices,
    place: Option<Mat34>,
) -> bool {
    let mut to = None;
    theme::prop(ui, "Kind", |ui| {
        egui::ComboBox::from_id_salt("props-kind")
            .selected_text(p.kind.as_str())
            .truncate()
            .show_ui(ui, |ui| {
                for k in &schema.kinds {
                    let same = k.kind == p.kind;
                    if ui.selectable_label(same, &k.kind).clicked() && !same {
                        to = Some(k);
                    }
                }
            })
            .response
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Props kind")
            });
    });
    if let Some(k) = to {
        *p = with_kind(p, k);
    }
    match schema.kind(&p.kind) {
        Some(k) => {
            if !k.help.is_empty() {
                let help = RichText::new(&k.help).size(11.5).color(c::TEXT_FAINT);
                ui.add(egui::Label::new(help).wrap());
            }
            fields(ui, p, k, choices, place);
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
    ui.small_button(RichText::new(format!("{} Remove", icon::TRASH)).color(c::ERROR))
        .clicked()
}

/// `p` as another kind: its fields, with the values that carry over.
fn with_kind(p: &PropsComponent, k: &KindSchema) -> PropsComponent {
    let mut new = k.new_props();
    for f in &mut new.fields {
        if let Some(v) = p.get(&f.key).filter(|v| v.ty() == f.value.ty()) {
            f.value = v.clone();
        }
    }
    new
}

/// What the override editor needs from the project.
pub struct Parts<'a> {
    pub schema: Option<&'a PropsSchema>,
    pub choices: &'a Choices,
    pub collider: crate::panels::inspector::ColliderChoices<'a>,
    /// What the instance has in the view.
    pub items: &'a [DrawItem],
    /// The name of its root there (`post/turret`).
    pub root: String,
}

impl Parts<'_> {
    /// Where the part `target` is in the view.
    fn place(&self, target: &str) -> Option<Mat34> {
        let is = |name: &str| match name.strip_prefix(self.root.as_str()) {
            Some("") => target.is_empty(),
            Some(rest) => !target.is_empty() && rest.strip_prefix('/') == Some(target),
            None => false,
        };
        self.items.iter().find(|i| is(&i.name)).map(|i| i.matrix)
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
    // Props by key: the ones the part has.
    let kind = e.props.as_ref().and_then(|p| parts.schema?.kind(&p.kind));
    for f in e.props.iter().flat_map(|p| &p.fields) {
        let at = o.props.iter().position(|x| x.key == f.key);
        match (own(ui, at.is_some(), &format!("Own {}", f.key)), at) {
            (Some(true), None) => o.props.push(f.clone()),
            (Some(false), Some(i)) => {
                o.props.remove(i);
            }
            _ => {}
        }
        let Some(mine) = o.props.iter_mut().find(|x| x.key == f.key) else {
            continue;
        };
        match kind.and_then(|k| k.field(&f.key)) {
            Some(s) if s.ty() == mine.value.ty() => {
                value(ui, &mut mine.value, s, parts.choices);
                if s.gizmo
                    .as_ref()
                    .is_some_and(|g| g.shape == GizmoShape::Path)
                {
                    // (The part's block as the game reads it: with what the
                    // instance changes.)
                    let read = |x: &PropField| {
                        let own = o.props.iter().find(|y| y.key == x.key);
                        own.unwrap_or(x).clone()
                    };
                    let block = e.props.iter().flat_map(|p| &p.fields);
                    let block: Vec<PropField> = block.map(read).collect();
                    let v = block.iter().find(|x| x.key == f.key).map(|x| &x.value);
                    if let Some(v) = v {
                        lengths(ui, s, v, &block, parts.place(&o.target));
                    }
                }
            }
            _ => as_written(ui, mine),
        }
        let mine = o.props.iter().find(|x| x.key == f.key);
        if let Some(w) = mine.and_then(|m| kind?.check(m)) {
            warn(ui, &w);
        }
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
    use super::*;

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
        let old = PropsComponent::new("a")
            .with("speed", PropValue::F32(7.0))
            .with("size", PropValue::F32(7.0))
            .with("gone", PropValue::Bool(true));
        let new = with_kind(&old, schema.kind("b").unwrap());
        assert_eq!(
            new,
            PropsComponent::new("b")
                .with("speed", PropValue::F32(7.0))
                .with("size", PropValue::I32(2))
                .with("new", PropValue::Bool(true))
        );
    }
}
