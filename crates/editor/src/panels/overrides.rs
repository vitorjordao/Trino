//! Inspector › Overrides: what a prefab instance changes in its prefab, part
//! by part, each thing given to the prefab or taken back (issue #334, ADR
//! 0103). For a selected part, what is of that part.

use eframe::egui::{self, RichText};
use trino_scene::prefab::find_by_name_path_ref;
use trino_scene::{Change, Changed, Entity, Override, PrefabInstance, PropField, Swap};

use crate::app::Cmd;
use crate::parts::PARTS;
use crate::theme::{self, c, icon};

/// What an instance changes in one part.
#[derive(Debug, PartialEq)]
pub struct Listed {
    /// Its name path in the prefab, `""` for the root.
    pub part: String,
    pub changes: Vec<Change>,
}

/// What `inst` changes, by part, in the order the parts are first said. What
/// is of no part the prefab with the tree `root` has is not here: nothing
/// comes of it ([`super::props::stale`] says so).
pub fn listed(inst: &PrefabInstance, root: &Entity) -> Vec<Listed> {
    let mut all: Vec<Listed> = Vec::new();
    for change in inst.changes() {
        let part = change.target.trim_matches('/').to_string();
        if find_by_name_path_ref(root, &part).is_none() {
            continue;
        }
        match all.iter_mut().find(|l| l.part == part) {
            Some(l) => l.changes.push(change),
            None => all.push(Listed {
                part,
                changes: vec![change],
            }),
        }
    }
    all
}

/// Three numbers as a person writes them.
fn three(v: [f32; 3]) -> String {
    let one = |v: f32| {
        let text = format!("{v:.3}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    v.map(one).join(" ")
}

fn cut(text: String) -> String {
    match text.char_indices().nth(40) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

/// What the prefab's `part` says of the thing `change` is about, and what the
/// override says instead. `None` where a word for it is not enough.
fn values(o: &Override, part: &Entity, change: &Changed) -> Option<(String, String)> {
    let field = |mine: &[PropField], theirs: Option<&trino_scene::PropsComponent>, key: &str| {
        let text = |f: &[PropField]| {
            let f = f.iter().rev().find(|f| f.key == key)?;
            Some(cut(ron::to_string(&f.value).ok()?))
        };
        let none = || "nothing".to_string();
        let was = theirs.and_then(|p| text(&p.fields)).unwrap_or_else(none);
        Some((was, text(mine)?))
    };
    let on = |on: bool| if on { "shown" } else { "hidden" }.to_string();
    let color = |[r, g, b, a]: [u8; 4]| format!("#{r:02x}{g:02x}{b:02x}{a:02x}");
    let model = part.model.as_ref();
    let t = &part.transform;
    let block = |kind: &str, nth: usize| part.blocks().filter(|p| p.kind == kind).nth(nth);
    Some(match change {
        Changed::Material => (
            model
                .and_then(|m| m.material.clone())
                .unwrap_or("none".into()),
            o.material.clone()?,
        ),
        Changed::Tint => (
            color(model.and_then(|m| m.tint).unwrap_or([255; 4])),
            color(o.tint?),
        ),
        Changed::Visible => (on(part.visible), on(o.visible?)),
        Changed::Position => (three(t.pos), three(o.transform.pos?)),
        Changed::Rotation => (three(t.rot), three(o.transform.over(*t).rot)),
        Changed::Scale => (three(t.scale), three(o.transform.scale?)),
        Changed::Model => {
            let path = |m: &trino_scene::ModelComponent| m.path.clone();
            let mine = match o.model.as_ref()? {
                Swap::Replace(m) => path(m),
                Swap::Remove => "none".into(),
            };
            (model.map(path).unwrap_or("none".into()), mine)
        }
        Changed::Prop(key) => field(&o.props, part.blocks().next(), key)?,
        Changed::Field { kind, nth, key } => {
            let mine = o.blocks.iter().find(|b| b.kind == *kind && b.nth == *nth)?;
            field(&mine.fields, block(kind, *nth), key)?
        }
        Changed::Enabled { kind, nth } => {
            let mine = o.blocks.iter().find(|b| b.kind == *kind && b.nth == *nth)?;
            let on = |on: bool| if on { "on" } else { "off" }.to_string();
            (on(block(kind, *nth)?.enabled), on(mine.enabled?))
        }
        _ => return None,
    })
}

/// The part `target` for a person.
pub fn part_name(target: &str) -> &str {
    match target {
        "" => "(root)",
        part => part,
    }
}

/// The path in `tree`, what the instance shows, of the part `target`.
fn path_of(tree: &Entity, target: &str) -> Option<Vec<usize>> {
    let mut at = tree;
    let step = |name: &str| {
        let i = at.children.iter().position(|c| c.name == name)?;
        at = &at.children[i];
        Some(i)
    };
    let names = target.split('/').filter(|n| !n.is_empty());
    names.map(step).collect()
}

/// The list for the instance `inst` at `path`, of the prefab with the tree
/// `root`; `only` one part, or all. Whether there is anything in it.
pub fn ui(
    ui: &mut egui::Ui,
    (inst, path): (&PrefabInstance, &[usize]),
    (root, tree): (&Entity, Option<&Entity>),
    only: Option<&str>,
    cmds: &mut Vec<Cmd>,
) -> bool {
    let mut all = listed(inst, root);
    all.retain(|l| only.is_none_or(|part| l.part == part));
    for Listed { part, changes } in &all {
        let name = part_name(part);
        if only.is_none() {
            let title = RichText::new(name).size(12.0).color(c::PREFAB);
            let link = egui::Label::new(title)
                .truncate()
                .sense(egui::Sense::click());
            let there = tree.and_then(|tree| path_of(tree, part));
            let hover = "Select it, to edit it in this instance";
            let r = ui.add_enabled(there.is_some(), link);
            if r.on_hover_text(hover).clicked()
                && let Some(at) = there
            {
                cmds.push(Cmd::Select(Some([path, &[PARTS], &at].concat())));
            }
        }
        for change in changes {
            row(ui, inst, (root, path), name, change, cmds);
        }
    }
    if only.is_none() && !inst.overrides.is_empty() {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let apply = ui
                .add_enabled(!all.is_empty(), {
                    egui::Button::new(format!("{} Apply all", icon::UPLOAD_SIMPLE))
                })
                .on_hover_text(
                    "Write all of these into the prefab itself: every instance gets them, \
                     and this one follows the prefab again. Ctrl+Z takes it back.",
                );
            if apply.clicked() {
                cmds.push(Cmd::ApplyOverrides(path.to_vec()));
            }
            let revert = ui
                .button(format!("{} Revert all", icon::ARROW_COUNTER_CLOCKWISE))
                .on_hover_text("This instance is what the prefab is again");
            if revert.clicked() {
                cmds.push(Cmd::RevertOverrides(vec![path.to_vec()]));
            }
        });
    }
    !all.is_empty()
}

fn row(
    ui: &mut egui::Ui,
    inst: &PrefabInstance,
    (root, path): (&Entity, &[usize]),
    name: &str,
    change: &Change,
    cmds: &mut Vec<Cmd>,
) {
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        let part = find_by_name_path_ref(root, &change.target);
        let o = inst.overrides.get(change.at);
        let values = part
            .zip(o)
            .and_then(|(part, o)| values(o, part, &change.what));
        let mut text = egui::text::LayoutJob::default();
        let mut add = |t: &str, color| {
            let font = egui::FontId::proportional(12.0);
            text.append(t, 0.0, egui::TextFormat::simple(font, color));
        };
        let what = change.what.to_string();
        add(&what, c::TEXT);
        if let Some((_, mine)) = &values {
            add(&format!("  {mine}"), c::TEXT_WEAK);
        }
        // (The two buttons have their place whatever the text.)
        let room = (ui.available_width() - 60.0).max(40.0);
        let r = theme::fixed_width(ui, room, |ui| ui.add(egui::Label::new(text).truncate()));
        if let Some((was, mine)) = values {
            r.on_hover_text(format!("{what}\nin the prefab: {was}\nhere: {mine}"));
        }
        let give = format!("Apply {what} of {name}");
        if theme::named_icon_button(ui, icon::UPLOAD_SIMPLE, &give).clicked() {
            cmds.push(Cmd::ApplyChange(path.to_vec(), change.clone()));
        }
        let back = format!("Revert {what} of {name}");
        if theme::named_icon_button(ui, icon::ARROW_COUNTER_CLOCKWISE, &back).clicked() {
            cmds.push(Cmd::RevertChange(path.to_vec(), change.clone()));
        }
    });
}
