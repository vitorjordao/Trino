//! The values of a block or a component on the clipboard (issue #330), as
//! text: `Light((kind: Point, ...))`, `Props((kind: "patrol", ...))`. A whole
//! entity is another text, the one a scene has.

use serde::{Deserialize, Serialize};
use trino_scene::schema::PropsSchema;
use trino_scene::{
    AnimGraphComponent, CameraComponent, CharacterComponent, ColliderComponent, Entity,
    GlowComponent, LightComponent, ModelComponent, OutlineComponent, ParticlesComponent,
    PrefabInstance, PropsComponent, ShadowComponent, SoundComponent, SpriteComponent, Transform,
    VisComponent,
};

use super::blocks::Which;

/// Whose values: a block of props, or a component by its key in the file
/// (`light`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Block(Which),
    Component(String),
}

impl Part {
    /// Its name in a sentence.
    pub fn label(&self) -> String {
        match self {
            Part::Block(which) => format!("props `{}`", which.label()),
            Part::Component(key) => key.replace('_', " "),
        }
    }
}

macro_rules! values {
    ($($Name:ident($ty:ty) $key:ident,)*) => {
        #[derive(Clone, Debug, Serialize, Deserialize)]
        enum Values {
            Props(PropsComponent),
            Transform(Transform),
            $($Name($ty),)*
        }

        impl Values {
            fn of(e: &Entity, part: &Part) -> Option<Values> {
                let key = match part {
                    Part::Block(which) => {
                        let p = which.place(e).and_then(|i| e.blocks().nth(i));
                        return p.cloned().map(Values::Props);
                    }
                    Part::Component(key) => key.as_str(),
                };
                if key == "transform" {
                    return Some(Values::Transform(e.transform));
                }
                $(if key == stringify!($key) {
                    return e.$key.clone().map(Values::$Name);
                })*
                None
            }

            /// What it is called in the Inspector.
            fn name(&self) -> String {
                match self {
                    Values::Props(p) => format!("props `{}`", p.kind),
                    Values::Transform(_) => "transform".into(),
                    $(Values::$Name(_) => stringify!($key).replace('_', " "),)*
                }
            }

            /// Give the values to `e`, which has the component; false when it
            /// has not.
            fn put(&self, e: &mut Entity) -> bool {
                match self {
                    Values::Props(_) => return false,
                    Values::Transform(t) => e.transform = *t,
                    $(Values::$Name(v) => match &mut e.$key {
                        Some(to) => to.clone_from(v),
                        None => return false,
                    },)*
                }
                true
            }
        }
    };
}

values! {
    Sprite(SpriteComponent) sprite,
    Model(ModelComponent) model,
    Prefab(PrefabInstance) prefab,
    Collider(ColliderComponent) collider,
    Sound(SoundComponent) sound,
    Vis(VisComponent) vis,
    Shadow(ShadowComponent) shadow,
    Glow(GlowComponent) glow,
    Light(LightComponent) light,
    Particles(ParticlesComponent) particles,
    Camera(CameraComponent) camera,
    Character(CharacterComponent) character,
    Outline(OutlineComponent) outline,
    AnimGraph(AnimGraphComponent) anim_graph,
}

/// The values of `part` of `e` as text.
pub fn copy(e: &Entity, part: &Part) -> Result<String, String> {
    let values = Values::of(e, part).ok_or("it is gone")?;
    // (The same text on every system: ron's own lines end in `\r\n` on Windows.)
    let config = ron::ser::PrettyConfig::default().new_line("\n");
    ron::ser::to_string_pretty(&values, config).map_err(|e| e.to_string())
}

/// What a paste did.
#[derive(Debug, Default, PartialEq)]
pub struct Pasted {
    /// How many entities it was done to, and how many have no such part.
    pub done: usize,
    pub left: usize,
    /// The fields the schema has no place for: they stayed as they were.
    pub refused: Vec<String>,
}

impl Pasted {
    /// In words.
    pub fn says(&self, part: &Part) -> String {
        let mut says = match self.done {
            1 => format!("pasted the values of {}", part.label()),
            n => format!("pasted the values of {} on {n} entities", part.label()),
        };
        if self.left > 0 {
            says += &format!("; {} selected have none", self.left);
        }
        if !self.refused.is_empty() {
            says += &format!("; the schema refuses {}", self.refused.join(", "));
        }
        says
    }
}

/// Give the values `text` has to `part` of each entity at `paths`; an error
/// says why it gives none.
pub fn paste(
    scene: &mut crate::changes::Tracked,
    paths: &[Vec<usize>],
    part: &Part,
    text: &str,
    schema: Option<&PropsSchema>,
) -> Result<Pasted, String> {
    let values: Values = ron::from_str(text)
        .map_err(|_| "the clipboard has no values of a component: copy them from one first")?;
    let mut to = Pasted::default();
    let edit = match (part, &values) {
        (Part::Block(which), Values::Props(p)) if p.kind == which.kind => {
            let known = schema.and_then(|s| s.kind(&p.kind));
            let fits =
                |f: &&trino_scene::PropField| known.is_none_or(|k| k.check_all(f).is_empty());
            let (fields, out): (Vec<_>, Vec<_>) = p.fields.iter().partition(fits);
            to.refused = out.into_iter().map(|f| f.key.clone()).collect();
            let fields = fields.into_iter().cloned().collect();
            Some(super::blocks::BlockEdit::Paste(which.clone(), fields))
        }
        (Part::Component(key), v) if v.is(key) => None,
        (part, v) => {
            return Err(format!(
                "the clipboard has the values of {}, and this is {}",
                v.name(),
                part.label()
            ));
        }
    };
    for path in paths {
        let Some(mut e) = scene.own(path) else {
            continue;
        };
        let done = match &edit {
            Some(edit) => edit.apply(&mut e, schema),
            None => values.put(&mut e),
        };
        *(if done { &mut to.done } else { &mut to.left }) += 1;
    }
    Ok(to)
}

impl Values {
    fn is(&self, key: &str) -> bool {
        !matches!(self, Values::Props(_)) && self.name() == key.replace('_', " ")
    }
}
