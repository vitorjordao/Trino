//! Putting one part's socket on another's: the same math the editor snaps
//! with and the stress scene builds with.

use trino_core::math3d::{atan2, sqrt};
use trino_core::{Mat34, Vec3};

use super::geom::{PartGeom, Socket, Tri};

/// A socket whose facing is nearer the horizontal than this is a side one.
const LEVEL: f32 = 0.7;

/// A turn about Y and a move: how a part is placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// Cosine and sine of the yaw (+Z turns toward +X).
    pub cos: f32,
    pub sin: f32,
    pub at: Vec3,
}

impl Default for Placement {
    fn default() -> Self {
        Placement {
            cos: 1.0,
            sin: 0.0,
            at: Vec3::ZERO,
        }
    }
}

impl Placement {
    pub fn at(at: Vec3) -> Placement {
        Placement {
            at,
            ..Placement::default()
        }
    }

    pub fn dir(&self, d: Vec3) -> Vec3 {
        Vec3::new(
            self.cos * d.x + self.sin * d.z,
            d.y,
            -self.sin * d.x + self.cos * d.z,
        )
    }

    pub fn point(&self, p: Vec3) -> Vec3 {
        self.dir(p) + self.at
    }

    pub fn tri(&self, t: &Tri) -> Tri {
        Tri(t.0.map(|p| self.point(p)))
    }

    pub fn socket(&self, s: &Socket) -> Socket {
        Socket {
            kind: s.kind.clone(),
            name: s.name.clone(),
            pos: self.point(s.pos),
            facing: self.dir(s.facing),
        }
    }

    /// The yaw in degrees, to a thousandth.
    pub fn yaw_degrees(&self) -> f32 {
        let deg = atan2(self.sin, self.cos).to_degrees();
        let deg = (deg * 1000.0).round() / 1000.0;
        // (-180 and 180 are one turn: write one of them.)
        if deg == -180.0 { 180.0 } else { deg + 0.0 }
    }

    pub fn matrix(&self) -> Mat34 {
        let mut m = Mat34::IDENTITY;
        m.m[0] = [self.cos, 0.0, self.sin, self.at.x];
        m.m[2] = [-self.sin, 0.0, self.cos, self.at.z];
        m.m[1][3] = self.at.y;
        m
    }
}

/// Is it a side socket (facing level), as opposed to a top or a bottom one?
pub fn is_side(s: &Socket) -> bool {
    s.facing.y.abs() < LEVEL
}

/// Where a part with socket `b` (in its own space) goes so that `b` meets
/// `a` (in the world), facing it. Side sockets are turned about Y; a top and
/// a bottom one are not turned. `None` when a side meets a top or bottom, or
/// two tops.
pub fn mate(a: &Socket, b: &Socket) -> Option<Placement> {
    let mut p = Placement::default();
    match (is_side(a), is_side(b)) {
        (true, true) => {
            let flat = |x: f32, z: f32| {
                let len = sqrt(x * x + z * z);
                (x / len, z / len)
            };
            let (ux, uz) = flat(b.facing.x, b.facing.z);
            let (wx, wz) = flat(-a.facing.x, -a.facing.z);
            p.cos = clean(ux * wx + uz * wz);
            p.sin = clean(uz * wx - ux * wz);
        }
        (false, false) if a.facing.y * b.facing.y < 0.0 => {}
        _ => return None,
    }
    p.at = a.pos - p.dir(b.pos);
    Some(p)
}

/// A cosine or sine that is all but exact is exact: a quarter turn stays one
/// however often it is chained.
fn clean(v: f32) -> f32 {
    for exact in [-1.0, 0.0, 1.0] {
        if (v - exact).abs() < 1e-5 {
            return exact;
        }
    }
    v
}

/// `geom` placed.
pub fn placed(geom: &PartGeom, p: &Placement) -> PartGeom {
    let tris: Vec<Tri> = geom.tris.iter().map(|t| p.tri(t)).collect();
    let (mut min, mut max) = (
        Vec3::new(f32::MAX, f32::MAX, f32::MAX),
        Vec3::new(f32::MIN, f32::MIN, f32::MIN),
    );
    for v in tris.iter().flat_map(|t| t.0) {
        min = Vec3::new(min.x.min(v.x), min.y.min(v.y), min.z.min(v.z));
        max = Vec3::new(max.x.max(v.x), max.y.max(v.y), max.z.max(v.z));
    }
    PartGeom {
        tris,
        sockets: geom.sockets.iter().map(|s| p.socket(s)).collect(),
        min,
        max,
        ..geom.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn socket(pos: [f32; 3], facing: [f32; 3]) -> Socket {
        Socket {
            kind: "side".into(),
            name: "snap.side".into(),
            pos: Vec3::new(pos[0], pos[1], pos[2]),
            facing: Vec3::new(facing[0], facing[1], facing[2]),
        }
    }

    #[test]
    fn side_sockets_meet_face_to_face() {
        let a = socket([1.5, 0.0, 0.0], [1.0, 0.0, 0.0]);
        // A corner's socket that faces +Z must turn to face -X.
        let b = socket([0.0, 0.0, 1.5], [0.0, 0.0, 1.0]);
        let p = mate(&a, &b).unwrap();
        let placed = p.socket(&b);
        assert_eq!(placed.pos, a.pos);
        assert_eq!(placed.facing, Vec3::new(-1.0, 0.0, 0.0));
        assert_eq!(p.yaw_degrees(), -90.0);
        // Already facing each other: only a move.
        let c = socket([-1.5, 0.0, 0.0], [-1.0, 0.0, 0.0]);
        let q = mate(&a, &c).unwrap();
        assert_eq!((q.cos, q.sin), (1.0, 0.0));
        assert_eq!(q.at, Vec3::new(3.0, 0.0, 0.0));
    }

    #[test]
    fn tops_meet_bottoms_and_nothing_else() {
        let top = socket([0.0, 3.0, 0.0], [0.0, 1.0, 0.0]);
        let bottom = socket([0.0, 0.0, 0.0], [0.0, -1.0, 0.0]);
        let side = socket([1.5, 0.0, 0.0], [1.0, 0.0, 0.0]);
        let p = mate(&top, &bottom).unwrap();
        assert_eq!(p.at, Vec3::new(0.0, 3.0, 0.0));
        assert!(mate(&top, &top).is_none());
        assert!(mate(&top, &side).is_none());
    }
}
