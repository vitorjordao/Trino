//! The blocks of props of several entities (issue #330): their fields go as
//! any other's; what is done to a block itself ([`BlockEdit`]) is done to the
//! same one of each entity, the `nth` of its kind.

use trino_scene::props::{block_label, numbered};
use trino_scene::schema::{FieldSchema, KindSchema, PropsSchema};
use trino_scene::{Entity, PropField, PropValue, PropsComponent};

use super::fields::{At, Fields};

/// One block of an entity: the `nth` of its kind, from 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Which {
    pub kind: String,
    pub nth: usize,
}

impl Which {
    pub fn new(kind: impl Into<String>, nth: usize) -> Which {
        Which {
            kind: kind.into(),
            nth,
        }
    }

    pub fn at(&self) -> At {
        block_at(&self.kind, self.nth)
    }

    /// Its place among the blocks of `e`.
    pub fn place(&self, e: &Entity) -> Option<usize> {
        numbered(e.blocks()).position(|(nth, p)| nth == self.nth && p.kind == self.kind)
    }

    pub fn label(&self) -> String {
        block_label(&self.kind, self.nth)
    }
}

pub fn block_at(kind: &str, nth: usize) -> At {
    At::of("blocks").field(kind).index(nth)
}

/// The place of the fields of the block at `block`; `enabled` is beside them.
pub fn fields_at(block: At) -> At {
    block.field("fields")
}

/// The blocks of `e`, each with which one it is.
pub fn each(e: &Entity) -> impl Iterator<Item = (Which, &PropsComponent)> {
    numbered(e.blocks()).map(|(nth, p)| (Which::new(&p.kind, nth), p))
}

/// [`super::write`] for the blocks: the fields, not which blocks there are.
/// ("Give it to all", [`At::has`] in `said`, is for those that lack it.)
pub fn write(was: &Entity, now: &Entity, to: &mut Entity, said: &[At]) {
    for (which, n) in each(now) {
        let at = which.at();
        let Some(i) = which.place(to) else {
            if said.contains(&at.has()) {
                BlockEdit::Add(n.clone()).apply(to, None);
            }
            continue;
        };
        let w = which.place(was).and_then(|i| was.blocks().nth(i));
        let w = w.unwrap_or(n);
        if w == n && said.is_empty() {
            continue;
        }
        let t = to.blocks_mut().nth(i).expect("its place");
        if said.contains(&at) {
            (t.enabled, t.fields) = (n.enabled, n.fields.clone());
        }
        Fields::write(
            &w.enabled,
            &n.enabled,
            &mut t.enabled,
            at.field("enabled"),
            said,
        );
        Fields::write(&w.fields, &n.fields, &mut t.fields, fields_at(at), said);
    }
}

pub fn differ(a: &Entity, b: &Entity, out: &mut dyn FnMut(At)) {
    for (which, x) in each(a) {
        let at = which.at();
        match which.place(b).and_then(|i| b.blocks().nth(i)) {
            None => out(at.has()),
            Some(y) => {
                let on = Fields::differ(&x.enabled, &y.enabled, at.field("enabled"), out);
                if on | Fields::differ(&x.fields, &y.fields, fields_at(at), out) {
                    out(at);
                }
            }
        }
    }
}

/// The fields of the blocks of `e` that are not the schema's defaults.
pub fn changed(e: &Entity, schema: &PropsSchema, out: &mut dyn FnMut(At)) {
    for (which, p) in each(e) {
        let Some(kind) = schema.kind(&p.kind) else {
            continue;
        };
        let at = fields_at(which.at());
        if fields_changed(&p.fields, &kind.fields, at, out) {
            out(which.at());
        }
    }
}

fn fields_changed(
    have: &[PropField],
    want: &[FieldSchema],
    at: At,
    out: &mut dyn FnMut(At),
) -> bool {
    let mut any = false;
    for f in want {
        let Some(x) = have.iter().find(|x| x.key == f.key) else {
            continue;
        };
        let at = at.field(&f.key);
        let new = f.new_value();
        match (&x.value, &new) {
            // One of a list is held to what a new one of it has: the list's
            // own default does not say.
            (PropValue::Structs(l), PropValue::Structs(default)) => {
                if l != default {
                    any = true;
                    out(at);
                }
                for (i, group) in l.iter().enumerate() {
                    fields_changed(group, &f.fields, at.index(i), out);
                }
            }
            (v, new) => any |= PropValue::differ(v, new, at, out),
        }
    }
    any
}

/// The fields of the blocks of `e` that have a default, and the blocks that
/// have one of those: what [`reset`] can put back.
pub fn resets(e: &Entity, schema: &PropsSchema, out: &mut dyn FnMut(At)) {
    fn fields(have: &[PropField], want: &[FieldSchema], at: At, out: &mut dyn FnMut(At)) {
        for f in want {
            let Some(x) = have.iter().find(|x| x.key == f.key) else {
                continue;
            };
            let at = at.field(&f.key);
            out(at);
            match &x.value {
                PropValue::Struct(group) => fields(group, &f.fields, at, out),
                PropValue::Structs(l) => {
                    for (i, group) in l.iter().enumerate() {
                        fields(group, &f.fields, at.index(i), out);
                    }
                }
                _ => {}
            }
        }
    }
    for (which, p) in each(e) {
        if let Some(kind) = schema.kind(&p.kind) {
            out(which.at());
            fields(&p.fields, &kind.fields, fields_at(which.at()), out);
        }
    }
}

/// Put the fields `said` of the blocks of `e` back to the schema's defaults.
pub fn reset(e: &mut Entity, schema: &PropsSchema, said: &[At]) {
    let all: Vec<At> = each(e).map(|(which, _)| which.at()).collect();
    for (at, p) in all.into_iter().zip(e.blocks_mut()) {
        let Some(kind) = schema.kind(&p.kind) else {
            continue;
        };
        if said.contains(&at) {
            p.fields = kind.new_props().fields;
        }
        fields_reset(&mut p.fields, &kind.fields, fields_at(at), said);
    }
}

fn fields_reset(have: &mut [PropField], want: &[FieldSchema], at: At, said: &[At]) {
    for f in want {
        let Some(x) = have.iter_mut().find(|x| x.key == f.key) else {
            continue;
        };
        let at = at.field(&f.key);
        match &mut x.value {
            PropValue::Structs(l) if matches!(f.default, PropValue::Structs(_)) => {
                for (i, group) in l.iter_mut().enumerate() {
                    fields_reset(group, &f.fields, at.index(i), said);
                }
                if said.contains(&at) {
                    x.value = f.new_value();
                }
            }
            v => {
                let new = f.new_value();
                PropValue::write(&new, &new, v, at, said);
            }
        }
    }
}

/// What is done to a block, not to a field of it.
#[derive(Clone, Debug, PartialEq)]
pub enum BlockEdit {
    /// One more, for the entities that have fewer of its kind.
    Add(PropsComponent),
    Remove(Which),
    /// The first is right before the second: they change places. Where they
    /// are not so (they may be already as this leaves them) nothing moves.
    Swap(Which, Which),
    /// Another kind, keeping the values that mean the same there.
    Kind(Which, String),
    /// These values for the fields of a block of their kind.
    Paste(Which, Vec<PropField>),
}

impl BlockEdit {
    /// Why an entity may stay as it was.
    pub fn why(&self) -> String {
        match self {
            BlockEdit::Add(p) => format!("they have that `{}` already", p.kind),
            BlockEdit::Swap(a, b) => {
                format!("`{}` is not right before `{}` there", a.label(), b.label())
            }
            BlockEdit::Remove(w) | BlockEdit::Kind(w, _) | BlockEdit::Paste(w, _) => {
                format!("they have no `{}`", w.label())
            }
        }
    }

    /// Do it to `e`; false when `e` has nothing to do it to.
    pub fn apply(&self, e: &mut Entity, schema: Option<&PropsSchema>) -> bool {
        let mut all: Vec<PropsComponent> = e.blocks().cloned().collect();
        match self {
            BlockEdit::Add(p) => all.push(p.clone()),
            BlockEdit::Remove(which) => {
                let Some(i) = which.place(e) else {
                    return false;
                };
                all.remove(i);
            }
            BlockEdit::Swap(a, b) => {
                let (Some(i), Some(j)) = (a.place(e), b.place(e)) else {
                    return false;
                };
                if i + 1 != j {
                    return false;
                }
                all.swap(i, j);
            }
            BlockEdit::Kind(which, to) => {
                let new = schema.and_then(|s| Some((s, s.kind(to)?)));
                let (Some(i), Some((schema, new))) = (which.place(e), new) else {
                    return false;
                };
                all[i] = with_kind(&all[i], schema.kind(&which.kind), new);
            }
            BlockEdit::Paste(which, fields) => {
                let Some(i) = which.place(e) else {
                    return false;
                };
                for f in fields {
                    match all[i].fields.iter_mut().find(|x| x.key == f.key) {
                        Some(x) => x.value.clone_from(&f.value),
                        None => all[i].fields.push(f.clone()),
                    }
                }
            }
        }
        e.set_blocks(all);
        true
    }

    /// Do it to the active entity (the first of `paths`) and to the others
    /// that have the block; how many were left out.
    pub fn apply_all(
        &self,
        scene: &mut crate::changes::Tracked,
        paths: &[Vec<usize>],
        schema: Option<&PropsSchema>,
    ) -> usize {
        // A new one is the active entity's nth of its kind: who has as many
        // keeps the one there.
        let of_kind = |e: &Entity, p: &PropsComponent| {
            let same = e.blocks().filter(|b| b.kind == p.kind);
            same.count()
        };
        let had = match (self, paths.first().and_then(|p| scene.get(p))) {
            (BlockEdit::Add(p), Some(e)) => of_kind(e, p),
            _ => 0,
        };
        let mut left = 0;
        for path in paths {
            let Some(mut e) = scene.own(path) else {
                continue;
            };
            let has = matches!(self, BlockEdit::Add(p) if of_kind(&e, p) > had);
            left += usize::from(has || !self.apply(&mut e, schema));
        }
        left
    }
}

/// `p`, of the kind `old`, as another one: its fields, with the values that
/// mean the same there. One that is off stays off.
pub fn with_kind(p: &PropsComponent, old: Option<&KindSchema>, k: &KindSchema) -> PropsComponent {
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
