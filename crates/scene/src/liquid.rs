//! A material's stylized liquid (`liquid:` in a material file, ADR 0073):
//! the serde mirror of `trino_core::Liquid`. A field left out keeps the
//! engine's calm water, so a file says only what it changes:
//!
//! ```ron
//! (
//!     version: 1,
//!     liquid: Some((
//!         mask: "sprites/cells",
//!         deep: (120, 20, 8),
//!         mid: (220, 70, 10),
//!         light: (255, 190, 60),
//!         speed: 0.1,
//!         glow: 0.8,
//!     )),
//! )
//! ```

use serde::{Deserialize, Serialize};
use trino_core::{Color, Liquid, LiquidPlane, SpriteId, Vec2};

/// Mirror of `trino_core::LiquidPlane`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LiquidPlaneDef {
    #[default]
    Uv,
    Ground,
    WallXy,
    WallZy,
}

impl LiquidPlaneDef {
    pub const ALL: [LiquidPlaneDef; 4] = [
        LiquidPlaneDef::Uv,
        LiquidPlaneDef::Ground,
        LiquidPlaneDef::WallXy,
        LiquidPlaneDef::WallZy,
    ];

    pub fn core(self) -> LiquidPlane {
        match self {
            LiquidPlaneDef::Uv => LiquidPlane::Uv,
            LiquidPlaneDef::Ground => LiquidPlane::Ground,
            LiquidPlaneDef::WallXy => LiquidPlane::WallXy,
            LiquidPlaneDef::WallZy => LiquidPlane::WallZy,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LiquidPlaneDef::Uv => "Model UVs",
            LiquidPlaneDef::Ground => "World ground (x, z)",
            LiquidPlaneDef::WallXy => "World wall (x, y)",
            LiquidPlaneDef::WallZy => "World wall (z, y)",
        }
    }
}

/// Mirror of `trino_core::LiquidRead`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct LiquidReadDef {
    pub scale: (f32, f32),
    pub flow: (f32, f32),
    pub offset: (f32, f32),
    pub swirl: f32,
}

impl Default for LiquidReadDef {
    fn default() -> Self {
        Self::of(&trino_core::LiquidRead::DEFAULT)
    }
}

impl LiquidReadDef {
    fn of(r: &trino_core::LiquidRead) -> Self {
        LiquidReadDef {
            scale: pair(r.scale),
            flow: pair(r.flow),
            offset: pair(r.offset),
            swirl: r.swirl,
        }
    }

    fn core(&self) -> trino_core::LiquidRead {
        trino_core::LiquidRead {
            scale: vec(self.scale),
            flow: vec(self.flow),
            offset: vec(self.offset),
            swirl: self.swirl,
        }
    }
}

/// Mirror of `trino_core::LiquidWave`. A field left out is the default
/// liquid's first wave's: a tenth of a crest per unit, along x, flat.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct LiquidWaveDef {
    pub direction: f32,
    pub crests: f32,
    pub turns: f32,
    pub height: f32,
}

impl Default for LiquidWaveDef {
    fn default() -> Self {
        Self::of(&Liquid::DEFAULT.waves[0])
    }
}

impl LiquidWaveDef {
    pub fn of(w: &trino_core::LiquidWave) -> Self {
        LiquidWaveDef {
            direction: w.direction,
            crests: w.crests,
            turns: w.turns,
            height: w.height,
        }
    }

    fn core(&self) -> trino_core::LiquidWave {
        trino_core::LiquidWave {
            direction: self.direction,
            crests: self.crests,
            turns: self.turns,
            height: self.height,
        }
    }
}

/// Mirror of `trino_core::Liquid` (its fields say what each number does).
/// A cut is `(at, width)`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct LiquidDef {
    /// Sprite logical path: R veins, G body, B streaks.
    pub mask: String,
    pub plane: LiquidPlaneDef,
    /// The mesh's vertex colors are foam, turbulence, speed and cut.
    pub painted: bool,
    pub repeat: f32,
    pub speed: f32,
    /// The surface's two, the streaks' and the one that says where streaks
    /// show.
    pub reads: [LiquidReadDef; trino_core::liquid::LIQUID_READS],
    pub swirl_amount: f32,
    pub swirl_churn: f32,
    pub swirl_waves: (f32, f32),
    pub swirl_rate: (f32, f32),
    pub deep: [u8; 3],
    pub mid: [u8; 3],
    pub light: [u8; 3],
    pub body: (f32, f32),
    pub veins: f32,
    pub churn: f32,
    pub mid_cut: (f32, f32),
    pub light_cut: (f32, f32),
    pub streaks: f32,
    pub streak_color: [u8; 3],
    pub streak_cut: (f32, f32),
    pub streak_gate: (f32, f32),
    pub foam_color: [u8; 3],
    pub foam_lines: f32,
    pub line_veins: f32,
    pub line_cut: (f32, f32),
    pub line_gate: (f32, f32),
    pub foam_edge: f32,
    pub edge_cut: (f32, f32),
    pub edge_ragged: (f32, f32),
    pub foam_rim: f32,
    pub rim_band: (f32, f32),
    pub rim_width: f32,
    pub rim_wobble: f32,
    pub foam_churn: f32,
    pub churn_cut: (f32, f32),
    pub churn_veins: (f32, f32),
    pub churn_self: f32,
    pub tear: (f32, f32),
    pub relief: f32,
    pub glow: f32,
    /// The swell's two.
    pub waves: [LiquidWaveDef; 2],
}

fn pair(v: Vec2) -> (f32, f32) {
    (v.x, v.y)
}

fn vec(v: (f32, f32)) -> Vec2 {
    Vec2::new(v.0, v.1)
}

fn cut(c: (f32, f32)) -> trino_core::Cut {
    trino_core::Cut::new(c.0, c.1)
}

impl Default for LiquidDef {
    fn default() -> Self {
        let l = Liquid::DEFAULT;
        let rgb = |c: Color| [c.r, c.g, c.b];
        let two = |v: [f32; 2]| (v[0], v[1]);
        let cut = |c: trino_core::Cut| (c.at, c.width);
        LiquidDef {
            mask: String::new(),
            plane: LiquidPlaneDef::Uv,
            painted: l.painted,
            repeat: l.repeat,
            speed: l.speed,
            reads: l.reads.each_ref().map(LiquidReadDef::of),
            swirl_amount: l.swirl.amount,
            swirl_churn: l.swirl.churn,
            swirl_waves: pair(l.swirl.waves),
            swirl_rate: pair(l.swirl.rate),
            deep: rgb(l.deep),
            mid: rgb(l.mid),
            light: rgb(l.light),
            body: two(l.body),
            veins: l.veins,
            churn: l.churn,
            mid_cut: cut(l.cuts[0]),
            light_cut: cut(l.cuts[1]),
            streaks: l.streaks.amount,
            streak_color: rgb(l.streaks.color),
            streak_cut: cut(l.streaks.cut),
            streak_gate: cut(l.streaks.gate),
            foam_color: rgb(l.foam.color),
            foam_lines: l.foam.lines,
            line_veins: l.foam.line_veins,
            line_cut: cut(l.foam.line_cut),
            line_gate: cut(l.foam.line_gate),
            foam_edge: l.foam.edge,
            edge_cut: cut(l.foam.edge_cut),
            edge_ragged: two(l.foam.edge_ragged),
            foam_rim: l.foam.rim,
            rim_band: two(l.foam.rim_band),
            rim_width: l.foam.rim_width,
            rim_wobble: l.foam.rim_wobble,
            foam_churn: l.foam.churn,
            churn_cut: cut(l.foam.churn_cut),
            churn_veins: two(l.foam.churn_veins),
            churn_self: l.foam.churn_self,
            tear: two(l.tear),
            relief: l.relief,
            glow: l.glow,
            waves: l.waves.each_ref().map(LiquidWaveDef::of),
        }
    }
}

/// A number of a [`LiquidDef`]: its name, itself and its range.
pub type LiquidValue<'a> = (String, &'a mut f32, (f32, f32));

impl LiquidDef {
    /// Weights, amounts and cuts.
    pub const SHARE: (f32, f32) = (0.0, 2.55);
    /// The reads' factors and the swirl.
    pub const FACTOR: (f32, f32) = (-32.767, 32.767);
    pub const REPEAT_RANGE: (f32, f32) = (0.001, 100.0);
    pub const SPEED_RANGE: (f32, f32) = (-100.0, 100.0);
    /// A wave's, up to what the core's steps hold.
    pub const DIRECTION_RANGE: (f32, f32) = (-1.0, 1.0);
    pub const CRESTS_RANGE: (f32, f32) = (0.0, 83.88);
    pub const TURNS_RANGE: (f32, f32) = (-8.388, 8.388);
    pub const HEIGHT_RANGE: (f32, f32) = (0.0, 3.276);

    /// Every number of it, in the file's order.
    pub fn values(&mut self) -> Vec<LiquidValue<'_>> {
        fn two<'a>(
            out: &mut Vec<LiquidValue<'a>>,
            name: &str,
            v: &'a mut (f32, f32),
            sub: [&str; 2],
            range: (f32, f32),
        ) {
            out.push((format!("{name}.{}", sub[0]), &mut v.0, range));
            out.push((format!("{name}.{}", sub[1]), &mut v.1, range));
        }
        const UV: [&str; 2] = ["u", "v"];
        const CUT: [&str; 2] = ["at", "width"];
        const READS: [&str; 2] = ["0", "1"];
        let (share, factor) = (Self::SHARE, Self::FACTOR);
        let mut out: Vec<LiquidValue> = vec![
            ("repeat".into(), &mut self.repeat, Self::REPEAT_RANGE),
            ("speed".into(), &mut self.speed, Self::SPEED_RANGE),
        ];
        for (i, r) in self.reads.iter_mut().enumerate() {
            two(
                &mut out,
                &format!("reads[{i}].scale"),
                &mut r.scale,
                UV,
                factor,
            );
            two(
                &mut out,
                &format!("reads[{i}].flow"),
                &mut r.flow,
                UV,
                factor,
            );
            two(
                &mut out,
                &format!("reads[{i}].offset"),
                &mut r.offset,
                UV,
                factor,
            );
            out.push((format!("reads[{i}].swirl"), &mut r.swirl, factor));
        }
        out.push(("swirl_amount".into(), &mut self.swirl_amount, factor));
        out.push(("swirl_churn".into(), &mut self.swirl_churn, factor));
        two(&mut out, "swirl_waves", &mut self.swirl_waves, UV, factor);
        two(&mut out, "swirl_rate", &mut self.swirl_rate, UV, factor);
        two(&mut out, "body", &mut self.body, READS, share);
        out.push(("veins".into(), &mut self.veins, share));
        out.push(("churn".into(), &mut self.churn, share));
        two(&mut out, "mid_cut", &mut self.mid_cut, CUT, share);
        two(&mut out, "light_cut", &mut self.light_cut, CUT, share);
        out.push(("streaks".into(), &mut self.streaks, share));
        two(&mut out, "streak_cut", &mut self.streak_cut, CUT, share);
        two(&mut out, "streak_gate", &mut self.streak_gate, CUT, share);
        out.push(("foam_lines".into(), &mut self.foam_lines, share));
        out.push(("line_veins".into(), &mut self.line_veins, share));
        two(&mut out, "line_cut", &mut self.line_cut, CUT, share);
        two(&mut out, "line_gate", &mut self.line_gate, CUT, share);
        out.push(("foam_edge".into(), &mut self.foam_edge, share));
        two(&mut out, "edge_cut", &mut self.edge_cut, CUT, share);
        let ragged = ["veins", "body"];
        two(
            &mut out,
            "edge_ragged",
            &mut self.edge_ragged,
            ragged,
            share,
        );
        out.push(("foam_rim".into(), &mut self.foam_rim, share));
        two(
            &mut out,
            "rim_band",
            &mut self.rim_band,
            ["from", "to"],
            share,
        );
        out.push(("rim_width".into(), &mut self.rim_width, share));
        out.push(("rim_wobble".into(), &mut self.rim_wobble, share));
        out.push(("foam_churn".into(), &mut self.foam_churn, share));
        two(&mut out, "churn_cut", &mut self.churn_cut, CUT, share);
        two(&mut out, "churn_veins", &mut self.churn_veins, READS, share);
        out.push(("churn_self".into(), &mut self.churn_self, share));
        two(&mut out, "tear", &mut self.tear, ["streaks", "body"], share);
        out.push(("relief".into(), &mut self.relief, share));
        out.push(("glow".into(), &mut self.glow, share));
        for (i, w) in self.waves.iter_mut().enumerate() {
            for (name, v, range) in [
                ("direction", &mut w.direction, Self::DIRECTION_RANGE),
                ("crests", &mut w.crests, Self::CRESTS_RANGE),
                ("turns", &mut w.turns, Self::TURNS_RANGE),
                ("height", &mut w.height, Self::HEIGHT_RANGE),
            ] {
                out.push((format!("waves[{i}].{name}"), v, range));
            }
        }
        out
    }

    /// What's out of range or can't show, if anything (`scene check`).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.mask.is_empty() {
            out.push("liquid without a mask: it is drawn plain, in its mean color".into());
        }
        for (name, v, (lo, hi)) in self.clone().values() {
            // (A NaN is in no range.)
            if !(lo..=hi).contains(v) {
                out.push(format!("liquid {name} {v} is outside {lo}..={hi}"));
            }
        }
        // Where the vertices say "whole" (or "gone") the mask moves the border
        // by half of `tear`'s sum at most, the body by its own sum less a half.
        let (body, tear) = (self.body.0 + self.body.1, self.tear.0 + self.tear.1);
        const PAST: f32 = 1e-4;
        if self.painted && tear > 1.0 + PAST {
            out.push(format!(
                "liquid tear adds up to {tear}: past 1 the mask makes holes where the vertices \
                 say whole and leaves bits where they say gone"
            ));
        } else if self.painted && self.tear.0 * 0.5 + (body - 0.5) * self.tear.1 > 0.5 + PAST {
            out.push(format!(
                "liquid body adds up to {body}: past 1 it takes `tear` with it, which leaves bits \
                 where the vertices say gone"
            ));
        }
        out
    }

    pub fn core(&self) -> Liquid {
        let rgb = |c: [u8; 3]| Color::rgb(c[0], c[1], c[2]);
        let two = |v: (f32, f32)| [v.0, v.1];
        Liquid {
            mask: if self.mask.is_empty() {
                SpriteId(0)
            } else {
                SpriteId::from_path(&self.mask)
            },
            plane: self.plane.core(),
            painted: self.painted,
            repeat: self.repeat,
            speed: self.speed,
            reads: self.reads.each_ref().map(LiquidReadDef::core),
            swirl: trino_core::LiquidSwirl {
                amount: self.swirl_amount,
                churn: self.swirl_churn,
                waves: vec(self.swirl_waves),
                rate: vec(self.swirl_rate),
            },
            deep: rgb(self.deep),
            mid: rgb(self.mid),
            light: rgb(self.light),
            body: two(self.body),
            veins: self.veins,
            churn: self.churn,
            cuts: [cut(self.mid_cut), cut(self.light_cut)],
            streaks: trino_core::LiquidStreaks {
                color: rgb(self.streak_color),
                amount: self.streaks,
                cut: cut(self.streak_cut),
                gate: cut(self.streak_gate),
            },
            foam: trino_core::LiquidFoam {
                color: rgb(self.foam_color),
                lines: self.foam_lines,
                line_veins: self.line_veins,
                line_cut: cut(self.line_cut),
                line_gate: cut(self.line_gate),
                edge: self.foam_edge,
                edge_cut: cut(self.edge_cut),
                edge_ragged: two(self.edge_ragged),
                rim: self.foam_rim,
                rim_band: two(self.rim_band),
                rim_width: self.rim_width,
                rim_wobble: self.rim_wobble,
                churn: self.foam_churn,
                churn_cut: cut(self.churn_cut),
                churn_veins: two(self.churn_veins),
                churn_self: self.churn_self,
            },
            tear: two(self.tear),
            relief: self.relief,
            glow: self.glow,
            waves: self.waves.each_ref().map(LiquidWaveDef::core),
        }
    }
}
