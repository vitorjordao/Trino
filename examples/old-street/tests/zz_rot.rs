use old_street::{OldStreetGame, bot::Bot};
use trino_core::{Audio, Game, MusicId, SoundId, Vec2};

struct Silent;
impl Audio for Silent {
    fn play_sound(&mut self, _: SoundId) {}
    fn play_music(&mut self, _: MusicId, _: bool) {}
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, _: f32) {}
}

#[test]
fn how_often_the_view_turns() {
    let mut game = OldStreetGame::new(Vec2::new(320.0, 240.0));
    let mut bot = Bot::new();
    let grids = [0.0f32, 1024.0, 256.0, 128.0, 64.0, 32.0];
    let mut last = [[0u32; 3]; 6];
    let mut changed = [0u32; 6];
    let mut frames = 0;
    while !bot.done() && frames < 3600 {
        let input = bot.input(&game.sim);
        game.update(&input, &mut Silent, 1.0 / 60.0);
        let c = game.camera();
        for (i, g) in grids.iter().enumerate() {
            let q = |v: f32| if *g == 0.0 { v } else { (v * g).round() / g };
            let t = [q(c.target.x), q(c.target.y), q(c.target.z)];
            let o = [q(c.eye.x - c.target.x), q(c.eye.y - c.target.y), q(c.eye.z - c.target.z)];
            let f: [u32; 3] = core::array::from_fn(|k| {
                let eye = t[k] + o[k];
                if *g == 0.0 {
                    ([c.target.x, c.target.y, c.target.z][k] - [c.eye.x, c.eye.y, c.eye.z][k]).to_bits()
                } else {
                    (t[k] - eye).to_bits()
                }
            });
            if f != last[i] {
                changed[i] += 1;
            }
            last[i] = f;
        }
        frames += 1;
    }
    println!("frames={frames} grids={grids:?} changed={changed:?}");
}
