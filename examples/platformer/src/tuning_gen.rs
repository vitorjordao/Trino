// @generated from `assets/shared/tuning/platformer.tuning.ron` by `cargo xtask tuning export`: edit that file, not this one.

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Walker {
    pub speed: f32,
    pub jump: f32,
}

impl Walker {
    #[allow(dead_code)]
    fn read(r: &mut trino_core::tuning::TuningReader<'static>) -> Option<Self> {
        Some(Walker {
            speed: r.f32()?,
            jump: r.f32()?,
        })
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct World {
    pub gravity: f32,
    pub max_fall: f32,
}

impl World {
    #[allow(dead_code)]
    fn read(r: &mut trino_core::tuning::TuningReader<'static>) -> Option<Self> {
        Some(World {
            gravity: r.f32()?,
            max_fall: r.f32()?,
        })
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pickup {
    pub reach: f32,
}

impl Pickup {
    #[allow(dead_code)]
    fn read(r: &mut trino_core::tuning::TuningReader<'static>) -> Option<Self> {
        Some(Pickup {
            reach: r.f32()?,
        })
    }
}

/// The tables of `assets/shared/tuning/platformer.tuning.ron`.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Platformer {
    pub hero: Walker,
    pub world: World,
    pub coin: Pickup,
    pub flag: Pickup,
}

impl trino_core::tuning::Tuning for Platformer {
    const NAME: &'static str = "tuning/platformer";
    const VERSION: u32 = 1;
    const SCHEMA: u32 = 0x3c2e090d;
    #[allow(clippy::approx_constant)]
    const BAKED: &'static Self = &Platformer {
        hero: Walker {
            speed: 100.0,
            jump: 250.0,
        },
        world: World {
            gravity: 600.0,
            max_fall: 300.0,
        },
        coin: Pickup {
            reach: 5.0,
        },
        flag: Pickup {
            reach: 7.0,
        },
    };

    fn read(r: &mut trino_core::tuning::TuningReader<'static>) -> Option<Self> {
        Some(Platformer {
            hero: Walker::read(r)?,
            world: World::read(r)?,
            coin: Pickup::read(r)?,
            flag: Pickup::read(r)?,
        })
    }
}

// Stops the build, naming the line, when the RON file is no longer this one.
#[allow(long_running_const_eval)]
const _: () = trino_core::tuning::fresh(
    include_bytes!("../../../assets/shared/tuning/platformer.tuning.ron"),
    "assets/shared/tuning/platformer.tuning.ron",
    &[
        0x2d0c9c17, 0x5c04951a, 0x4224bfd8, 0x627c2fdf, 0x79d0f7fa, 0xd0d12e8a,
        0xffd77678, 0x95d2c0f6, 0xf2727afb, 0xda221aed, 0x010d8ab9, 0xe757a0be,
        0xffd77678, 0x2c0c9a84,
    ],
);
