//! Playing from the editor (`trino_core::play_link`, `docs/PLAY_FROM_EDITOR.md`):
//! the game opens on the scene the editor has open, at the point asked for,
//! draws a scene again when it is saved, and takes Pause and Step.
//!
//! Only where there is an editor: a console's build and the Web's leave the
//! module out, and a shipped game has no link.

use trino_core::foliage::{FOLI_TAG, foli_ids};
use trino_core::math3d::atan2;
use trino_core::{BakedScene, BlobId, Platform, StartPoint, Vec3};

use crate::ShowcaseGame;

/// The scene `showcase_gen.rs` was exported from: what the game plays when
/// nobody asks for another.
const OWN_SCENE: &str = "scenes/showcase";

/// What the link said, and the scene's bytes as last drawn.
pub(crate) struct Follow {
    asked: bool,
    scene: BlobId,
    own: bool,
    bytes: Option<&'static [u8]>,
    /// The scene shown, and its blobs of plants (issue #374).
    pub(crate) plants: Option<(BakedScene, PlantBlobs)>,
}

/// The areas of plants a played scene draws.
const PLANTS: usize = 8;

/// The blobs of those areas, once the platform has them.
type PlantBlobs = [Option<(BlobId, &'static [u8])>; PLANTS];

impl Follow {
    pub(crate) const NEW: Follow = Follow {
        asked: false,
        scene: BlobId::from_path(OWN_SCENE),
        own: true,
        bytes: None,
        plants: None,
    };
}

impl ShowcaseGame {
    /// Do what the editor asks, at the start of an update. Returns the time
    /// the update simulates: `None` while the editor holds the game.
    pub(crate) fn follow_editor(&mut self, platform: &mut dyn Platform, dt: f32) -> Option<f32> {
        let Some(link) = platform.play_link() else {
            return Some(dt); // Nobody started this run: play as always.
        };
        let mut open = None;
        let first = !self.follow.asked;
        if first {
            self.follow.asked = true;
            if let Some(start) = link.start() {
                self.follow.scene = BlobId::from_path(start.scene);
                self.follow.own = start.scene == OWN_SCENE;
                open = Some((start.at, start.scene.to_string()));
            }
        }
        // Whatever changed, the scene's bytes say whether it matters here.
        let mut saved = false;
        while link.next_change().is_some() {
            saved = true;
        }
        let step = link.clock(dt);

        let bytes = platform.blob(self.follow.scene);
        if let Some((at, name)) = open {
            if self.show(bytes) {
                if let Some(at) = at {
                    self.start_at(at);
                }
                let p = self.pos;
                platform.log(&format!(
                    "playing {name} from {:.2}, {:.2}, {:.2}",
                    p.x, p.y, p.z
                ));
            } else {
                platform.log(&format!("{name} can't be played: starting as always"));
            }
        } else if first {
            // The game's own start; its scene is followed from here on.
            self.follow.bytes = bytes;
            let baked = bytes.and_then(|b| BakedScene::parse(b).ok());
            self.follow.plants = baked.map(|b| (b, [None; PLANTS]));
        } else if saved && bytes != self.follow.bytes && self.reshow(bytes) {
            platform.log("the scene was saved: playing the new one");
        }
        self.keep_plants(platform);
        step
    }

    /// Fetch the blobs of the shown scene's plants: `render` has no platform.
    fn keep_plants(&mut self, platform: &mut dyn Platform) {
        let Some((scene, blobs)) = &mut self.follow.plants else {
            return;
        };
        let ids = scene.chunk(FOLI_TAG).and_then(foli_ids);
        let mut ids = ids.into_iter().flatten().map(BlobId);
        for slot in blobs {
            *slot = ids
                .next()
                .and_then(|id| platform.blob(id).map(|bytes| (id, bytes)));
        }
    }

    /// Play the scene in `bytes` from its beginning. False (and nothing
    /// changed) when they are no scene.
    fn show(&mut self, bytes: Option<&'static [u8]>) -> bool {
        let Some(baked) = bytes.and_then(|b| BakedScene::parse(b).ok()) else {
            return false;
        };
        self.follow.bytes = bytes;
        self.follow.plants = Some((baked, [None; PLANTS]));
        // A baked scene says nothing of these; the game's own has them in
        // its exported code.
        let look = (
            self.ao,
            self.linear_light,
            self.linear_blend,
            self.stereo,
            self.post,
        );
        self.reset_from_scene(
            baked.nodes(),
            baked.props_section(),
            baked.camera(),
            baked.light(),
            baked.clear(),
            self.screen(),
        );
        self.set_shadows(baked.shadows(), baked.receivers());
        self.set_lights(baked.lights());
        if self.follow.own {
            (
                self.ao,
                self.linear_light,
                self.linear_blend,
                self.stereo,
                self.post,
            ) = look;
        }
        true
    }

    /// [`show`](Self::show) with the player left where they are, looking the
    /// way they did.
    fn reshow(&mut self, bytes: Option<&'static [u8]>) -> bool {
        let half = self.hero_half();
        let feet = self.pos - Vec3::new(0.0, half.y, 0.0);
        let (vel, facing, time) = (self.vel, self.facing, self.time);
        let orbit = (self.yaw, self.pitch, self.dist);
        let (look, prev) = (self.look, self.prev);
        if !self.show(bytes) {
            return false;
        }
        self.teleport_hero(feet);
        (self.vel, self.facing, self.time) = (vel, facing, time);
        (self.yaw, self.pitch, self.dist) = orbit;
        (self.look, self.prev) = (look, prev);
        // The robots' graphs start with the scene's clock, which goes on.
        if let Some(g) = self.robot_graph.graph() {
            self.start_robots(&g);
        }
        true
    }

    /// Stand at `at`, facing its way, with the camera behind.
    fn start_at(&mut self, at: StartPoint) {
        self.teleport_hero(at.pos);
        self.facing = at.yaw;
        let f = at.forward();
        self.yaw = atan2(-f.x, f.z);
    }
}
