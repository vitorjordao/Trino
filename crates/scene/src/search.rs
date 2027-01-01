//! A search over the entities of a scene (issue #333, ADR 0110), as it is
//! typed: `crate tag:hazard kind:patrol has:light field:speed>3`.
//!
//! An entity is found when it has all of what is asked, in any order:
//!
//! | written | finds |
//! |---|---|
//! | `crate` | a name with "crate" in it |
//! | `tag:hazard` | the tag |
//! | `kind:patrol` | a block of props of that kind |
//! | `has:light` | the component: [`HAS`] |
//! | `field:speed` | a field of that key in a block of props |
//! | `field:speed>3` | and its value: `=` `!=` `<` `<=` `>` `>=` |
//!
//! Upper and lower case are the same. A `*` in a tag, a kind, a key or a value
//! is any text (`tag:enemy-*`). Quotes hold what has spaces or a sign of the
//! grammar in it: `"big crate"`, `tag:"two words"`, `"a:b"`. A field in a
//! structure is `field:eye.range`, an axis of a vector `field:offset.y>2`. A
//! list is found by any of its values, and a reference or an asset by its
//! whole path or the end of it (`field:to=gate` finds `yard/gate`).
//!
//! An instance has what the parts of its prefab have, beside what it has itself.

use std::collections::HashMap;

use crate::prefab::Around;
use crate::{Entity, Library, ModelComponent, PrefabInstance, PropField, PropValue, VisComponent};

/// What `has:` can ask for. (Nothing here, nor in the rest of the grammar, asks
/// where an entity is: what was found stands while entities only move.)
pub const HAS: [&str; 30] = [
    "model",
    "material",
    "lod",
    "sprite",
    "prefab",
    "collider",
    "sound",
    "cell",
    "portal",
    "shadow",
    "glow",
    "light",
    "character",
    "outline",
    "static",
    "proxy",
    "decal",
    "paint",
    "kit",
    "run",
    "loosen",
    "foliage",
    "ground",
    "animation",
    "effect",
    "camera",
    "props",
    "tags",
    "platforms",
    "children",
];

/// What was typed, read once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// In lower case, each somewhere in the name.
    words: Vec<String>,
    terms: Vec<Term>,
}

#[derive(Clone, Debug, PartialEq)]
enum Term {
    Tag(Glob),
    Kind(Glob),
    /// Which of [`HAS`].
    Has(&'static str),
    Field(Vec<Glob>, Option<(Op, Value)>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Is,
    Not,
    Less,
    AtMost,
    More,
    AtLeast,
}

/// (Longest first: `>=` is not `>` and a value `=3`.)
const OPS: [(&str, Op); 6] = [
    ("!=", Op::Not),
    ("<=", Op::AtMost),
    (">=", Op::AtLeast),
    ("=", Op::Is),
    ("<", Op::Less),
    (">", Op::More),
];

#[derive(Clone, Debug, PartialEq)]
struct Value {
    text: Glob,
    number: Option<f64>,
}

/// Text in lower case in which `*` is any text.
#[derive(Clone, Debug, PartialEq)]
struct Glob(Vec<String>);

impl Glob {
    fn new(s: &str) -> Glob {
        Glob(s.to_lowercase().split('*').map(str::to_string).collect())
    }

    /// Is it all of `text`?
    fn is(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        let [first, inner @ .., last] = &self.0[..] else {
            return self.0[0] == text;
        };
        let Some(mut rest) = text.strip_prefix(first.as_str()) else {
            return false;
        };
        for part in inner {
            let Some(at) = rest.find(part.as_str()) else {
                return false;
            };
            rest = &rest[at + part.len()..];
        }
        rest.ends_with(last.as_str())
    }

    /// Is it all of a path, or its end?
    fn ends(&self, path: &str) -> bool {
        let below = path.match_indices('/').map(|(i, _)| &path[i + 1..]);
        std::iter::once(path).chain(below).any(|p| self.is(p))
    }
}

/// A piece of what was typed between two spaces: its text, and which bytes of
/// it were in quotes.
struct Piece {
    text: String,
    quoted: Vec<bool>,
}

impl Piece {
    fn all(typed: &str) -> Vec<Piece> {
        let mut out = Vec::new();
        let mut inside = false;
        let mut now: Option<Piece> = None;
        for c in typed.chars() {
            if c.is_whitespace() && !inside {
                out.extend(now.take());
                continue;
            }
            let piece = now.get_or_insert(Piece {
                text: String::new(),
                quoted: Vec::new(),
            });
            if c == '"' {
                inside = !inside;
                continue;
            }
            piece.text.push(c);
            piece.quoted.resize(piece.text.len(), inside);
        }
        out.extend(now);
        out
    }

    /// Where `what` first is, out of quotes.
    fn find(&self, what: &str) -> Option<usize> {
        let mut places = self.text.match_indices(what).map(|(i, _)| i);
        places.find(|i| !self.quoted[*i])
    }
}

impl Query {
    /// Read what was typed; an error says what is wrong with it, for the
    /// person typing it.
    pub fn parse(typed: &str) -> Result<Query, String> {
        let mut q = Query::default();
        for piece in Piece::all(typed) {
            let Some(colon) = piece.find(":") else {
                // (`field:speed > 3` is three pieces, and two of them no name.)
                if let Some((sign, _)) = OPS.iter().find(|(s, _)| piece.find(s) == Some(0)) {
                    return Err(format!(
                        "`{sign}` compares a field, with no spaces: field:speed>3 (a name that \
                         starts with it goes in quotes)"
                    ));
                }
                if !piece.text.is_empty() {
                    q.words.push(piece.text.to_lowercase());
                }
                continue;
            };
            let (what, asked) = (&piece.text[..colon], &piece.text[colon + 1..]);
            let example = match what.to_lowercase().as_str() {
                "tag" => "tag:hazard",
                "kind" => "kind:patrol",
                "has" => "has:light",
                "field" => "field:speed>3",
                _ => {
                    return Err(format!(
                        "`{what}:` is none of tag:, kind:, has: and field: (a name with a \
                         colon goes in quotes)"
                    ));
                }
            };
            if asked.is_empty() {
                return Err(format!("{what}: what? Such as {example}"));
            }
            q.terms.push(match example.as_bytes()[0] {
                b't' => Term::Tag(Glob::new(asked)),
                b'k' => Term::Kind(Glob::new(asked)),
                b'h' => {
                    let known = HAS.into_iter().find(|h| asked.eq_ignore_ascii_case(h));
                    Term::Has(
                        known
                            .ok_or_else(|| format!("has:{asked} is none of {}", HAS.join(", ")))?,
                    )
                }
                _ => field(&piece, colon + 1)?,
            });
        }
        Ok(q)
    }

    /// Does it ask for nothing? (Then it finds everything.)
    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.terms.is_empty()
    }

    fn names(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.words.iter().all(|w| name.contains(w.as_str()))
    }

    fn asks(&self, e: &Entity) -> bool {
        self.terms.iter().all(|t| t.is_in(e))
    }
}

/// `field:` and what comes after it, from byte `from` of `piece`.
fn field(piece: &Piece, from: usize) -> Result<Term, String> {
    let ops = OPS
        .iter()
        .filter_map(|(s, op)| Some((piece.find(s)?, *s, *op)));
    // (The first sign; of two at one place the longer, which is listed before.)
    let first = ops.min_by_key(|(at, ..)| *at);
    let end = first.map_or(piece.text.len(), |(at, ..)| at);
    let path = &piece.text[from..end];
    if path.is_empty() || path.split('.').any(str::is_empty) {
        return Err("field: which? Such as field:speed>3".into());
    }
    let keys = path.split('.').map(Glob::new).collect();
    let Some((at, sign, op)) = first else {
        return Ok(Term::Field(keys, None));
    };
    let text = &piece.text[at + sign.len()..];
    let number = text.parse::<f64>().ok().filter(|n| n.is_finite());
    if text.is_empty() {
        return Err(format!("field:{path}{sign} what? Such as field:speed>3"));
    }
    if number.is_none() && !matches!(op, Op::Is | Op::Not) {
        return Err(format!(
            "field:{path}{sign}{text}: `{text}` is not a number"
        ));
    }
    let text = Glob::new(text);
    Ok(Term::Field(keys, Some((op, Value { text, number }))))
}

impl Term {
    fn is_in(&self, e: &Entity) -> bool {
        match self {
            Term::Tag(tag) => e.tags.iter().any(|t| tag.is(t)),
            Term::Kind(kind) => e.blocks().any(|p| kind.is(&p.kind)),
            Term::Has(what) => has(e, what),
            Term::Field(keys, asked) => {
                let mut fields = e.blocks().flat_map(|p| &p.fields);
                fields.any(|f| field_is(f, keys, asked.as_ref()))
            }
        }
    }
}

/// Does `e` have what `has:` calls `what`?
fn has(e: &Entity, what: &str) -> bool {
    // A new component does not compile until it is given a name, or said to be
    // none.
    let Entity {
        name: _,
        transform: _,
        visible: _,
        tags,
        sprite,
        model,
        prefab,
        collider,
        sound,
        vis,
        shadow,
        glow,
        light,
        character,
        outline,
        fixed,
        merge: _,
        proxy,
        decal,
        paint,
        auto_masks: _,
        kit,
        run,
        loosen,
        foliage,
        ground,
        anim_graph,
        particles,
        camera,
        props,
        blocks,
        platforms,
        children,
        part: _,
    } = e;
    let of_model = |f: fn(&ModelComponent) -> bool| model.as_ref().is_some_and(f);
    match what {
        "model" => model.is_some(),
        "material" => of_model(|m| m.material.is_some() || !m.materials.is_empty()),
        "lod" => of_model(|m| !m.lod.is_empty()),
        "sprite" => sprite.is_some(),
        "prefab" => prefab.is_some(),
        "collider" => collider.is_some(),
        "sound" => sound.is_some(),
        "cell" => matches!(vis, Some(VisComponent::Cell { .. })),
        "portal" => matches!(vis, Some(VisComponent::Portal { .. })),
        "shadow" => shadow.is_some(),
        "glow" => glow.is_some(),
        "light" => light.is_some(),
        "character" => character.is_some(),
        "outline" => outline.is_some(),
        "static" => *fixed == Some(true),
        "proxy" => proxy.is_some(),
        "decal" => decal.is_some(),
        "paint" => paint.is_some(),
        "kit" => kit.is_some(),
        "run" => run.is_some(),
        "loosen" => loosen.is_some(),
        "foliage" => foliage.is_some(),
        "ground" => ground.is_some(),
        "animation" => anim_graph.is_some() || of_model(|m| m.anim.is_some()),
        "effect" => particles.is_some(),
        "camera" => camera.is_some(),
        "props" => props.is_some() || !blocks.is_empty(),
        "tags" => !tags.is_empty(),
        "platforms" => !platforms.is_empty(),
        "children" => !children.is_empty(),
        _ => false,
    }
}

fn field_is(f: &PropField, keys: &[Glob], asked: Option<&(Op, Value)>) -> bool {
    let Some((first, rest)) = keys.split_first() else {
        return false;
    };
    if !first.is(&f.key) {
        return false;
    }
    if rest.is_empty() {
        return asked.is_none_or(|(op, v)| holds(&f.value, *op, v));
    }
    if let [axis] = rest
        && let Some(numbers) = along(&f.value, axis)
    {
        return asked.is_none_or(|(op, v)| compare(*op, numbers, |n| number(n, *op, v)));
    }
    let mut inside = f.value.groups().iter().flatten();
    inside.any(|f| field_is(f, rest, asked))
}

/// The numbers of a vector, or of each of a list, along `axis`.
fn along(value: &PropValue, axis: &Glob) -> Option<Vec<f32>> {
    let [at] = &axis.0[..] else { return None };
    let at = ["x", "y", "z"].iter().position(|a| a == at)?;
    match value {
        PropValue::Vec2(v) => v.get(at).map(|n| vec![*n]),
        PropValue::Vec3(v) => Some(vec![v[at]]),
        PropValue::Vec2s(l) => (at < 2).then(|| l.iter().map(|v| v[at]).collect()),
        PropValue::Vec3s(l) => Some(l.iter().map(|v| v[at]).collect()),
        _ => None,
    }
}

/// `op` over the values of a field: any of them, but for `!=`, which none may
/// be.
fn compare<T>(op: Op, values: impl IntoIterator<Item = T>, is: impl Fn(T) -> bool) -> bool {
    let mut values = values.into_iter();
    match op {
        Op::Not => !values.any(is),
        _ => values.any(is),
    }
}

/// (Equal for `!=` too: [`compare`] turns it over.)
fn ordered<T: PartialOrd>(a: T, op: Op, b: T) -> bool {
    match op {
        Op::Is | Op::Not => a == b,
        Op::Less => a < b,
        Op::AtMost => a <= b,
        Op::More => a > b,
        Op::AtLeast => a >= b,
    }
}

/// (`0.1` is asked of a number with the bits a file's `0.1` has.)
fn number(n: f32, op: Op, v: &Value) -> bool {
    v.number.is_some_and(|v| ordered(n, op, v as f32))
}

fn holds(value: &PropValue, op: Op, v: &Value) -> bool {
    let whole = |n: &i32| v.number.is_some_and(|v| ordered(f64::from(*n), op, v));
    let real = |n: &f32| number(*n, op, v);
    let text = matches!(op, Op::Is | Op::Not);
    let same = |s: &String| text && v.text.is(s);
    let path = |s: &String| text && v.text.ends(s);
    let yes = |b: &bool| text && v.text.is(if *b { "true" } else { "false" });
    match value {
        PropValue::I32(n) => compare(op, [n], whole),
        PropValue::I32s(l) => compare(op, l, whole),
        PropValue::F32(n) => compare(op, [n], real),
        PropValue::F32s(l) => compare(op, l, real),
        PropValue::Bool(b) => compare(op, [b], yes),
        PropValue::Bools(l) => compare(op, l, yes),
        PropValue::Text(s) | PropValue::Enum(s) => compare(op, [s], same),
        PropValue::Texts(l) | PropValue::Enums(l) | PropValue::Flags(l) => compare(op, l, same),
        PropValue::Asset(s) | PropValue::Entity(s) => compare(op, [s], path),
        PropValue::Assets(l) | PropValue::Entities(l) => compare(op, l, path),
        PropValue::Block(b) => compare(op, [&b.entity], path),
        PropValue::Blocks(l) => compare(op, l.iter().map(|b| &b.entity), path),
        // (A vector is asked by an axis, a structure by a field of it.)
        PropValue::Vec2(_)
        | PropValue::Vec3(_)
        | PropValue::Color(_)
        | PropValue::Vec2s(_)
        | PropValue::Vec3s(_)
        | PropValue::Colors(_)
        | PropValue::Curve(_)
        | PropValue::Struct(_)
        | PropValue::Structs(_) => false,
    }
}

/// A [`Query`] over many entities, in a library.
pub struct Search<'a> {
    query: &'a Query,
    lib: &'a Library,
    /// What the parts of a prefab have, in an instance that changes nothing.
    prefabs: HashMap<String, Parts>,
}

/// What of a query the parts of an instance have, any of them.
struct Parts {
    /// All of the words, in the name of one.
    named: bool,
    /// Each of the terms.
    terms: Vec<bool>,
}

impl<'a> Search<'a> {
    pub fn new(query: &'a Query, lib: &'a Library) -> Search<'a> {
        let prefabs = HashMap::new();
        Search {
            query,
            lib,
            prefabs,
        }
    }

    /// Is `e` one? (Itself: what is under it is asked for apart.)
    pub fn finds(&mut self, e: &Entity) -> bool {
        let named = self.query.names(&e.name);
        if named && self.query.asks(e) {
            return true;
        }
        // Words alone are of the rows there are.
        let Some(inst) = e.prefab.as_ref().filter(|_| !self.query.terms.is_empty()) else {
            return false;
        };
        let changed;
        let parts = if inst.overrides.is_empty() {
            if !self.prefabs.contains_key(&inst.path) {
                let parts = self.parts(inst);
                self.prefabs.insert(inst.path.clone(), parts);
            }
            &self.prefabs[&inst.path]
        } else {
            changed = self.parts(inst);
            &changed
        };
        let mut terms = self.query.terms.iter().zip(&parts.terms);
        (named || parts.named) && terms.all(|(t, in_part)| *in_part || t.is_in(e))
    }

    fn parts(&self, inst: &PrefabInstance) -> Parts {
        let mut parts = Parts {
            named: false,
            terms: vec![false; self.query.terms.len()],
        };
        let around = &mut Around::default();
        let look = |root: &Entity, around: &mut Around| self.look(root, around, &mut parts);
        self.lib.inside(inst, around, look);
        parts
    }

    /// What the part `e` of an instance has, and what is under it or in it.
    fn look(&self, e: &Entity, around: &mut Around, parts: &mut Parts) {
        parts.named |= self.query.names(&e.name);
        for (has, term) in parts.terms.iter_mut().zip(&self.query.terms) {
            *has = *has || term.is_in(e);
        }
        if let Some(inst) = &e.prefab {
            let look = |root: &Entity, around: &mut Around| self.look(root, around, parts);
            self.lib.inside(inst, around, look);
        }
        for c in &e.children {
            let out = around.go(around.file_of(c));
            self.look(c, around, parts);
            around.back(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BlockRef, LightComponent, Override, Prefab, PrefabInstance, PropsComponent, Scene,
    };

    fn block(kind: &str, fields: Vec<(&str, PropValue)>) -> PropsComponent {
        let mut p = PropsComponent::new(kind);
        let fields = fields.into_iter().map(|(k, v)| PropField::new(k, v));
        p.fields = fields.collect();
        p
    }

    /// `"Boar 1"` a patrol, `boar-2` one that is off beside a trigger, a lamp
    /// with a light under it, a `big crate`.
    fn scene() -> Scene {
        let mut one = Entity::new("Boar 1");
        one.tags = vec!["enemy-boar".into(), "Hazard".into()];
        let eye = vec![PropField::new("range", PropValue::F32(0.1))];
        one.set_blocks(vec![block(
            "patrol",
            vec![
                ("speed", PropValue::F32(3.5)),
                ("wait", PropValue::I32(2)),
                ("loops", PropValue::Bool(true)),
                ("offset", PropValue::Vec3([1.0, 2.0, -3.0])),
                ("eye", PropValue::Struct(eye)),
                ("points", PropValue::I32s(vec![1, 5, 9])),
                ("to", PropValue::Entity("yard/gate".into())),
                ("model", PropValue::Asset("models/boar".into())),
                ("mood", PropValue::Enum("Angry".into())),
                ("sees", PropValue::Flags(vec!["day".into(), "night".into()])),
                ("say", PropValue::Text("a = b".into())),
            ],
        )]);
        let mut two = Entity::new("boar-2");
        two.tags = vec!["enemy".into()];
        let at = BlockRef {
            entity: "yard/lever".into(),
            nth: 0,
        };
        two.set_blocks(vec![
            block("patrol", vec![("speed", PropValue::F32(2.0))]),
            block("trigger-in", vec![("by", PropValue::Block(at))]),
        ]);
        let mut lamp = Entity::new("lamp");
        let mut bulb = Entity::new("bulb");
        bulb.light = Some(LightComponent::default());
        lamp.children.push(bulb);
        let mut s = Scene::new("t");
        s.entities = vec![one, two, lamp, Entity::new("big crate")];
        s
    }

    fn found_in(s: &Scene, lib: &Library, typed: &str) -> Vec<String> {
        let query = Query::parse(typed).unwrap_or_else(|e| panic!("{typed}: {e}"));
        let mut search = Search::new(&query, lib);
        let mut out = Vec::new();
        s.walk(|_, e| out.extend(search.finds(e).then(|| e.name.clone())));
        out
    }

    fn found(typed: &str) -> String {
        found_in(&scene(), &Library::default(), typed).join(", ")
    }

    #[test]
    fn words_are_in_the_name() {
        let all = "Boar 1, boar-2, lamp, bulb, big crate";
        assert_eq!(found(""), all);
        assert_eq!(found("  \t "), all);
        assert!(Query::parse(" ").unwrap().is_empty());
        assert_eq!(found("BOAR"), "Boar 1, boar-2");
        assert_eq!(found("crate b"), "big crate", "any order");
        assert_eq!(found("\"b crate\""), "");
        assert_eq!(found("\"g crate\""), "big crate");
        assert_eq!(found("\"g cra"), "big crate", "while it is typed");
        assert_eq!(found("*"), "", "a star is itself in a name");
    }

    #[test]
    fn tags_and_kinds_are_whole() {
        assert_eq!(found("tag:hazard"), "Boar 1");
        assert_eq!(found("tag:enemy"), "boar-2");
        assert_eq!(found("tag:enemy*"), "Boar 1, boar-2");
        assert_eq!(found("tag:*-b*r"), "Boar 1");
        assert_eq!(found("tag:*-b*o*x"), "");
        assert_eq!(found("tag:*-bo"), "", "whole, to its end");
        assert_eq!(found("KIND:Patrol"), "Boar 1, boar-2");
        assert_eq!(found("kind:trigger"), "");
        assert_eq!(found("kind:trigger* 2 tag:enemy"), "boar-2");
        assert_eq!(found("kind:patrol kind:trigger-in"), "boar-2");
    }

    #[test]
    fn components_go_by_their_names() {
        assert_eq!(found("has:light"), "bulb");
        assert_eq!(found("has:Children"), "lamp");
        assert_eq!(found("has:props"), "Boar 1, boar-2");
        // Every name there is asks for something, and an empty entity has none.
        let bare = Entity::new("bare");
        for what in HAS {
            assert!(Query::parse(&format!("has:{what}")).is_ok());
            assert!(!has(&bare, what), "{what}");
        }
        let mut full = scene().entities[2].clone();
        full.model = Some(ModelComponent::new("models/lamp"));
        full.model.as_mut().unwrap().material = Some("materials/brass".into());
        full.tags.push("x".into());
        full.particles = Some(crate::ParticlesComponent::new("particles/smoke"));
        full.vis = Some(VisComponent::Portal {
            size: [1.0; 3],
            a: String::new(),
            b: String::new(),
            open: true,
            preload: 8.0,
            limit: 2.0,
            stand_in: false,
        });
        let some = HAS.into_iter().filter(|w| has(&full, w));
        let want = ["model", "material", "portal", "effect", "tags", "children"];
        assert_eq!(some.collect::<Vec<_>>(), want);
    }

    #[test]
    fn a_field_is_there_or_has_a_value() {
        let one = "Boar 1";
        assert_eq!(found("field:speed"), "Boar 1, boar-2");
        assert_eq!(found("field:Speed>3"), one);
        assert_eq!(found("field:speed>3.5"), "");
        assert_eq!(found("field:speed>=3.5"), one);
        assert_eq!(found("field:speed<3.5"), "boar-2");
        assert_eq!(found("field:speed<=2"), "boar-2");
        assert_eq!(found("field:speed=2"), "boar-2");
        assert_eq!(found("field:speed!=2"), one, "and not one without it");
        assert_eq!(found("field:wait=2.0"), one);
        assert_eq!(found("field:wait>1e0"), one);
        assert_eq!(found("field:loops=true"), one);
        assert_eq!(found("field:loops=no"), "");
        assert_eq!(found("field:spe*>1"), "Boar 1, boar-2");
        // As a file writes it, though no number of 32 bits is a tenth.
        assert_eq!(found("field:eye.range=0.1"), one);
        assert_eq!(found("field:eye.range"), one);
        assert_eq!(found("field:eye.color field:eye"), "");
        assert_eq!(found("field:offset.z<-2"), one);
        assert_eq!(found("field:offset.x!=1"), "");
        assert_eq!(found("field:offset.w"), "");
        assert_eq!(found("field:offset=1"), "", "by an axis");
        // A list by any of its values, and by none of them.
        assert_eq!(found("field:points=5"), one);
        assert_eq!(found("field:points>8"), one);
        assert_eq!(found("field:points!=5"), "");
        assert_eq!(found("field:points!=4"), one);
        assert_eq!(found("field:sees=night"), one);
        assert_eq!(found("field:mood=angry"), one);
        assert_eq!(found("field:mood>1"), "");
        assert_eq!(found("field:say=\"a = b\""), one);
        // By the end of the path.
        assert_eq!(found("field:to=gate"), one);
        assert_eq!(found("field:to=yard/gate"), one);
        assert_eq!(found("field:to=ate"), "");
        assert_eq!(found("field:model=boar"), one);
        assert_eq!(found("field:by=lever"), "boar-2");
    }

    #[test]
    fn what_is_wrong_is_said() {
        let wrong = |typed: &str| Query::parse(typed).unwrap_err();
        for (typed, says) in [
            ("tag:", "tag:hazard"),
            ("boar kind: x", "kind:patrol"),
            ("name:x", "`name:`"),
            ("a:b", "in quotes"),
            ("has:wings", "collider"),
            ("field:", "field:speed>3"),
            ("field:>3", "which?"),
            ("field:eye.", "which?"),
            ("field:speed>", "field:speed> what?"),
            ("field:speed>fast", "`fast` is not a number"),
            ("field:speed<nan", "not a number"),
            ("field:speed > 3", "`>` compares a field, with no spaces"),
            ("field:speed >=3", "`>=` compares"),
            ("=x", "in quotes"),
        ] {
            assert!(wrong(typed).contains(says), "{typed}: {}", wrong(typed));
        }
        assert_eq!(found("\"a:b\""), "");
        assert_eq!(found("\"tag:hazard\""), "", "a name, in quotes");
        assert_eq!(found("\">\""), "", "and so is a sign");
        assert_eq!(found("r=2"), "", "and one inside a name");
    }

    /// An instance is found by what its prefab's parts have, at any depth, as
    /// this instance changes them; a word alone is of the row's own name.
    #[test]
    fn an_instance_has_what_its_parts_have() {
        let mut lib = Library::default();
        let mut boar = Entity::new("boar");
        let mut mouth = Entity::new("mouth");
        mouth.tags = vec!["teeth".into()];
        let speed = vec![("speed", PropValue::F32(1.0))];
        mouth.set_blocks(vec![block("bite", speed)]);
        boar.children.push(mouth);
        lib.prefabs.insert("prefabs/boar".into(), Prefab::new(boar));
        let instance = |name: &str, of: &str| {
            let mut e = Entity::new(name);
            e.prefab = Some(PrefabInstance::new(of));
            e
        };
        let mut herd = Entity::new("herd");
        herd.children.push(instance("first", "prefabs/boar"));
        lib.prefabs.insert("prefabs/herd".into(), Prefab::new(herd));
        let mut fast = instance("fast", "prefabs/boar");
        let field = PropField::new("speed", PropValue::F32(9.0));
        fast.prefab.as_mut().unwrap().overrides.push(Override {
            target: "mouth".into(),
            props: vec![field],
            ..Default::default()
        });
        let mut s = Scene::new("t");
        s.entities = vec![
            instance("slow", "prefabs/boar"),
            fast,
            instance("group", "prefabs/herd"),
            instance("lost", "prefabs/none"),
            Entity::new("mouth"),
        ];
        let found = |typed: &str| found_in(&s, &lib, typed).join(", ");
        assert_eq!(found("kind:bite"), "slow, fast, group");
        assert_eq!(found("field:speed>5"), "fast");
        assert_eq!(found("tag:teeth low"), "slow", "the row's name");
        assert_eq!(found("tag:teeth mou"), "slow, fast, group", "the part's");
        assert_eq!(found("mouth"), "mouth");
        assert_eq!(found("kind:bite tag:none"), "");
    }

    /// What an instance adds to its prefab is looked into as a scene draws it:
    /// an instance of the same prefab there is not inside itself.
    #[test]
    fn what_an_instance_adds_is_looked_into() {
        let mut lib = Library::default();
        let mut rack = Entity::new("rack");
        rack.children.push(Entity::new("shelf"));
        lib.prefabs.insert("prefabs/rack".into(), Prefab::new(rack));
        let rack = |name: &str, more: Entity| {
            let mut e = Entity::new(name);
            let mut inst = PrefabInstance::new("prefabs/rack");
            inst.overrides.push(Override {
                target: "shelf".into(),
                added: vec![more],
                ..Default::default()
            });
            e.prefab = Some(inst);
            e
        };
        let mut jar = Entity::new("jar");
        jar.tags = vec!["glass".into()];
        let mut s = Scene::new("t");
        s.entities = vec![
            rack("one", jar.clone()),
            rack("two", rack("on it", rack("on that", jar))),
            rack("none", Entity::new("book")),
        ];
        let drawn = crate::resolve(&s, &lib, 0.0);
        assert!(drawn.warnings.is_empty(), "{:?}", drawn.warnings);
        assert_eq!(found_in(&s, &lib, "tag:glass").join(", "), "one, two");
    }

    /// All that is asked, some of it in the instance and some in its parts:
    /// what is typed says nothing of where the prefab ends.
    #[test]
    fn an_instance_and_its_parts_are_asked_together() {
        let mut lib = Library::default();
        let mut boar = Entity::new("boar");
        boar.set_blocks(vec![block("patrol", vec![("speed", PropValue::F32(1.0))])]);
        let mut mouth = Entity::new("mouth");
        mouth.tags = vec!["teeth".into()];
        boar.children.push(mouth);
        lib.prefabs.insert("prefabs/boar".into(), Prefab::new(boar));
        let instance = |name: &str, tag: &str| {
            let mut e = Entity::new(name);
            e.tags = vec![tag.into()];
            e.prefab = Some(PrefabInstance::new("prefabs/boar"));
            e
        };
        // (The same for one that has changes of its own, which is looked into
        // apart.)
        let mut changed = instance("changed", "hazard");
        let field = PropField::new("speed", PropValue::F32(9.0));
        changed.prefab.as_mut().unwrap().overrides.push(Override {
            target: String::new(),
            props: vec![field],
            ..Default::default()
        });
        let mut s = Scene::new("t");
        s.entities = vec![
            instance("calm", "still"),
            instance("wild", "hazard"),
            changed,
        ];
        let found = |typed: &str| found_in(&s, &lib, typed).join(", ");
        assert_eq!(found("tag:hazard kind:patrol"), "wild, changed");
        assert_eq!(found("has:prefab kind:patrol"), "calm, wild, changed");
        assert_eq!(found("tag:hazard field:speed>5"), "changed");
        assert_eq!(found("kind:patrol tag:teeth wild"), "wild", "of two parts");
        assert_eq!(found("tag:hazard kind:none"), "");
        assert_eq!(found("tag:still tag:hazard"), "");
    }

    /// A prefab that contains itself is a mistake the editor lives with: looked
    /// into once, though it holds itself eight times (that is 8^16 down to where
    /// prefabs are not resolved any more). A long chain of others ends there.
    #[test]
    fn a_prefab_in_itself_is_looked_into_once() {
        let mut lib = Library::default();
        let instance = |of: &str| {
            let mut e = Entity::new("in");
            e.prefab = Some(PrefabInstance::new(of));
            e
        };
        let mut add = |name: &str, of: Vec<Entity>, tag: &str| {
            let mut root = Entity::new("root");
            root.tags = vec![tag.into()];
            root.children = of;
            lib.prefabs.insert(name.into(), Prefab::new(root));
        };
        add("self", vec![instance("self"); 8], "mine");
        // By way of another, too.
        add("one", vec![instance("two"); 8], "first");
        add("two", vec![instance("one"); 8], "second");
        for i in 0..20 {
            let next = instance(&format!("c{}", i + 1));
            add(&format!("c{i}"), vec![next], &format!("t{i}"));
        }
        let mut s = Scene::new("t");
        s.entities = vec![instance("self"), instance("one"), instance("c0")];
        let at = |typed: &str| {
            let query = Query::parse(typed).unwrap();
            let mut search = Search::new(&query, &lib);
            let found = s.entities.iter().map(|e| search.finds(e));
            found.collect::<Vec<_>>()
        };
        assert_eq!(at("tag:mine"), [true, false, false]);
        assert_eq!(at("tag:second tag:first"), [false, true, false]);
        assert_eq!(at("tag:t15"), [false, false, true]);
        assert_eq!(at("tag:t16"), [false; 3], "deeper than is resolved");
    }

    /// Ten thousand instances ask the library once.
    #[test]
    fn a_prefab_is_looked_into_once() {
        let mut lib = Library::default();
        let mut part = Entity::new("part");
        part.tags = vec!["here".into()];
        lib.prefabs.insert("prefabs/p".into(), Prefab::new(part));
        let mut e = Entity::new("e");
        e.prefab = Some(PrefabInstance::new("prefabs/p"));
        let query = Query::parse("tag:here").unwrap();
        let mut search = Search::new(&query, &lib);
        assert!(search.finds(&e));
        // (The next one does not ask the library.)
        assert_eq!(search.prefabs.len(), 1);
        let known = search.prefabs.values_mut();
        known.for_each(|p| p.terms = vec![false]);
        assert!(!search.finds(&e));
    }
}
