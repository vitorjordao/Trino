//! Inspector › Overrides: what a prefab instance changes in its prefab, part
//! by part, each thing given to the prefab or taken back (issue #334, ADR
//! 0103). For a selected part, what is of that part.

use std::collections::{HashMap, HashSet};

use eframe::egui::{self, RichText};
use trino_scene::prefab::find_by_name_path_ref;
use trino_scene::{Change, Changed, Entity, Library, Override, PrefabInstance, PropField, Swap};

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
    let changes = inst.changes();
    if changes.is_empty() {
        return Vec::new();
    }
    // Looked up, not searched: an instance may change thousands of parts.
    let mut there = HashSet::from([String::new()]);
    name_paths(root, "", &mut there);
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut all: Vec<Listed> = Vec::new();
    for change in changes {
        let part = change.target.trim_matches('/').to_string();
        if !there.contains(&part) {
            continue;
        }
        match at.get(&part) {
            Some(i) => all[*i].changes.push(change),
            None => {
                at.insert(part.clone(), all.len());
                all.push(Listed {
                    part,
                    changes: vec![change],
                });
            }
        }
    }
    all
}

/// The name paths of what is under `e`, which is at `above`, as
/// [`find_by_name_path_ref`] finds them.
fn name_paths(e: &Entity, above: &str, out: &mut HashSet<String>) {
    for c in &e.children {
        let path = match above {
            "" => c.name.clone(),
            above => format!("{above}/{}", c.name),
        };
        // (The first of a name is the one a path finds.)
        if out.insert(path.clone()) {
            name_paths(c, &path, out);
        }
    }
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
        Changed::PaletteTint => {
            let list = |t: &[trino_scene::PaletteTintDef]| match t {
                [] => "the palette's".to_string(),
                t => t
                    .iter()
                    .map(|t| format!("{} {}", t.tint, t.color))
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            (
                list(model.map_or(&[][..], |m| &m.palette_tint)),
                list(&o.palette_tint),
            )
        }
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

/// Is the part `target` in what the instance shows? It may have taken it out.
fn is_there(inst: &PrefabInstance, target: &str) -> bool {
    let holds = |part: &str| {
        let under = target.strip_prefix(part);
        !part.is_empty() && under.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let mut gone = inst.overrides.iter().filter(|o| o.removed);
    !gone.any(|o| holds(o.target.trim_matches('/')))
}

/// The list for the instance `inst` at `path`, of the prefab with the tree
/// `root`; `only` one part, or all. Whether there is anything in it.
pub fn ui(
    ui: &mut egui::Ui,
    (inst, path): (&PrefabInstance, &[usize]),
    (lib, root): (&Library, &Entity),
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
            let hover = "Select it, to edit it in this instance";
            let r = ui.add_enabled(is_there(inst, part), link);
            // (The instance is worked out for a click, not for every frame.)
            if r.on_hover_text(hover).clicked()
                && let Ok((tree, _)) = lib.expand(inst)
                && let Some(at) = path_of(&tree, part)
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

#[cfg(test)]
mod tests {
    use super::*;
    use trino_scene::{ModelComponent, PropValue, PropsComponent, TransformOverride};

    fn lamp(on: bool) -> PropsComponent {
        PropsComponent {
            kind: "lamp".into(),
            fields: vec![PropField {
                key: "on".into(),
                value: PropValue::Bool(on),
            }],
            ..Default::default()
        }
    }

    fn root() -> Entity {
        let mut root = Entity::new("post");
        let mut arm = Entity::new("arm").with_model(ModelComponent::new("models/crate"));
        arm.props = Some(lamp(true));
        arm.transform.pos = [0.0, 1.25, 0.0];
        root.children = vec![arm, Entity::new("base")];
        root
    }

    fn of(target: &str, o: Override) -> Override {
        let target = target.into();
        Override { target, ..o }
    }

    #[test]
    fn the_list_is_by_part_and_leaves_out_what_the_prefab_lost() {
        let mut inst = PrefabInstance::new("prefabs/post");
        let hidden = || Override {
            visible: Some(false),
            ..Default::default()
        };
        let red = || Override {
            tint: Some([255, 0, 0, 255]),
            ..Default::default()
        };
        inst.overrides = vec![of("arm", hidden()), of("gone", red()), of("/arm/", red())];
        inst.overrides.push(of("", hidden()));
        let all = listed(&inst, &root());
        let names: Vec<_> = all.iter().map(|l| (&*l.part, l.changes.len())).collect();
        assert_eq!(names, [("arm", 2), ("", 1)]);
        assert_eq!(all[0].changes[1].at, 2, "it is the override's own number");
        assert_eq!((part_name(""), part_name("arm")), ("(root)", "arm"));
    }

    #[test]
    fn a_change_says_what_the_prefab_has_and_what_is_here() {
        let root = root();
        let arm = &root.children[0];
        let o = Override {
            tint: Some([255, 0, 16, 255]),
            visible: Some(false),
            props: lamp(false).fields,
            model: Some(Swap::Remove),
            transform: TransformOverride {
                pos: Some([0.0, 2.0, -0.125]),
                ..Default::default()
            },
            ..Default::default()
        };
        let say = |what: Changed| {
            let (was, now) = values(&o, arm, &what).unwrap();
            format!("{was} | {now}")
        };
        assert_eq!(say(Changed::Position), "0 1.25 0 | 0 2 -0.125");
        assert_eq!(say(Changed::Visible), "shown | hidden");
        assert_eq!(say(Changed::Tint), "#ffffffff | #ff0010ff");
        assert_eq!(say(Changed::Model), "models/crate | none");
        assert!(say(Changed::Prop("on".into())).ends_with("(false)"));
        assert_eq!(values(&o, arm, &Changed::Removed), None);
        assert_eq!(
            values(&o, arm, &Changed::Scale),
            None,
            "it says nothing of it"
        );
    }

    #[test]
    fn a_part_is_led_to_where_the_instance_shows_it() {
        let mut tree = root();
        tree.children.remove(0);
        assert_eq!(path_of(&tree, ""), Some(vec![]));
        assert_eq!(path_of(&tree, "base"), Some(vec![0]));
        assert_eq!(path_of(&tree, "arm"), None, "taken out here");
        let mut inst = PrefabInstance::new("prefabs/post");
        let removed = true;
        inst.overrides.push(of(
            "/arm",
            Override {
                removed,
                ..Default::default()
            },
        ));
        let there = ["", "base", "army", "arm", "arm/lamp"].map(|part| is_there(&inst, part));
        assert_eq!(there, [true, true, true, false, false]);
        inst.overrides[0].target = String::new();
        assert!(is_there(&inst, "arm"), "the root is not taken out");
    }

    #[test]
    fn a_long_text_is_cut_between_letters() {
        assert_eq!(cut("short".into()), "short");
        let cut = cut("é".repeat(60));
        assert_eq!((cut.chars().count(), cut.chars().last()), (41, Some('…')));
    }
}
