//! The smallest game that shows what `run`'s window loop does with a frame's
//! time and with the end of the game: `tests/window.rs` runs it under a
//! display and reads its lines. `window_loop <project folder> <last update>`.

use trino_core::{Audio, Color, Game, InputState, Platform, Renderer};

struct Loop {
    updates: u32,
    last: u32,
}

impl Game for Loop {
    fn update(&mut self, _: &InputState, _: &mut dyn Audio, _: f32) {}
    fn update_with(&mut self, p: &mut dyn Platform, _: &InputState, _: &mut dyn Audio, dt: f32) {
        self.updates += 1;
        println!("UPDATE {} {dt} {}", self.updates, p.frame_seconds(dt));
        // The next frame is a long one.
        std::thread::sleep(std::time::Duration::from_millis(200));
        if self.updates == self.last {
            p.request_quit();
        }
    }
    fn render(&mut self, r: &mut dyn Renderer) {
        r.begin_frame(Color::rgb(0, 0, 0));
        r.end_frame();
    }
    fn closing(&mut self, _: &mut dyn Platform) {
        println!("CLOSING {}", self.updates);
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let root = args.next().expect("a project folder");
    let last = args.next().map_or(3, |n| n.parse().expect("a number"));
    let mut config = trino_runner_pc::RunConfig::new("Window loop", root);
    config.max_dt = 1.0 / 3.0;
    trino_runner_pc::run(config, move |_| Loop { updates: 0, last });
}
