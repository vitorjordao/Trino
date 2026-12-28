//! The PC side of the play link (`trino_core::play_link`, ADR 0100): the
//! variables and the control file the editor and a running game share, and
//! [`HostedPlayLink`], what [`PcPlatform`](crate::PcPlatform) hands the game.
//!
//! The editor writes with this module and the runner reads with it, so the
//! two cannot disagree. The contract as a page: `docs/PLAY_FROM_EDITOR.md`.

use std::cell::Cell;
use std::collections::VecDeque;
use std::path::Path;

use trino_core::play_link::STEP_SECONDS;
use trino_core::{PlayLink, PlayStart, StartPoint, Vec3};

/// The scene's logical path (`scenes/harbor`).
pub const SCENE: &str = "TRINO_PLAY_SCENE";
/// The scene's file, from the project's folder (`scenes/harbor.scene.ron`).
pub const FILE: &str = "TRINO_PLAY_FILE";
/// The start point, `x,y,z`.
pub const AT: &str = "TRINO_PLAY_AT";
/// The way to face there, degrees about Y (an entity's `rot`; 0 faces +Z).
pub const YAW: &str = "TRINO_PLAY_YAW";
/// The entity the point was taken from (`town/gate/door`).
pub const ENTITY: &str = "TRINO_PLAY_ENTITY";
/// The file with the editor's Pause and Step ([`Control`]).
pub const CONTROL: &str = "TRINO_PLAY_CONTROL";
/// Every variable of the link.
pub const VARS: [&str; 6] = [SCENE, FILE, AT, YAW, ENTITY, CONTROL];

/// The line a game's host prints on stdout when the game first asks for the
/// link's clock: the editor offers Pause and Step from then on.
pub const CONTROLS_LINE: &str = "TRINO_PLAY_CONTROLS: pause step";

/// How a scene's file ends.
pub const SCENE_SUFFIX: &str = ".scene.ron";

/// What a run is asked to open, as it travels in the environment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayRequest {
    pub scene: String,
    pub file: String,
    pub at: Option<StartPoint>,
    pub entity: Option<String>,
}

impl PlayRequest {
    /// The logical path of the scene in `file` when no manifest entry names
    /// it: the path without `.scene.ron`.
    pub fn logical_of(file: &str) -> &str {
        file.strip_suffix(SCENE_SUFFIX).unwrap_or(file)
    }

    /// The variables that ask for this.
    pub fn vars(&self) -> Vec<(&'static str, String)> {
        let mut v = vec![(SCENE, self.scene.clone()), (FILE, self.file.clone())];
        if let Some(p) = self.at {
            v.push((AT, format!("{},{},{}", p.pos.x, p.pos.y, p.pos.z)));
            v.push((YAW, format!("{}", p.yaw.to_degrees())));
        }
        if let Some(e) = &self.entity {
            v.push((ENTITY, e.clone()));
        }
        v
    }

    /// Reads the variables through `var` (the environment in a run). A scene
    /// or its file is enough, so a person can type one of them; the other is
    /// taken from it. `Ok(None)`: the run asks for no scene. `Err`: a point
    /// that is not one, with the scene still asked for.
    pub fn from_vars(
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<PlayRequest>, (PlayRequest, String)> {
        let var = |k: &str| var(k).filter(|v| !v.trim().is_empty());
        let (scene, file) = match (var(SCENE), var(FILE)) {
            (None, None) => return Ok(None),
            (Some(s), Some(f)) => (s, f),
            (Some(s), None) => {
                let f = format!("{s}{SCENE_SUFFIX}");
                (s, f)
            }
            (None, Some(f)) => (Self::logical_of(&f).to_string(), f),
        };
        let mut request = PlayRequest {
            scene,
            file,
            at: None,
            entity: var(ENTITY),
        };
        let number = |s: &str| s.trim().parse::<f32>().ok().filter(|v| v.is_finite());
        let Some(at) = var(AT) else {
            return Ok(Some(request));
        };
        let pos: Option<Vec<f32>> = at.split(',').map(number).collect();
        let Some(&[x, y, z]) = pos.as_deref() else {
            return Err((
                request,
                format!("{AT}=`{at}`: three numbers, x,y,z (starting where the scene does)"),
            ));
        };
        let mut point = StartPoint {
            pos: Vec3::new(x, y, z),
            yaw: 0.0,
        };
        let mut bad = None;
        if let Some(yaw) = var(YAW) {
            match number(&yaw) {
                Some(d) => point.yaw = d.to_radians(),
                None => bad = Some(format!("{YAW}=`{yaw}`: a number of degrees (facing +Z)")),
            }
        }
        request.at = Some(point);
        match bad {
            Some(e) => Err((request, e)),
            None => Ok(Some(request)),
        }
    }
}

/// What the control file says: two lines, `pause 0|1` and `step N`, where `N`
/// counts every Step since the run started (a game takes the ones it has not
/// taken yet, so a Step is never lost and never taken twice).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Control {
    pub paused: bool,
    pub steps: u32,
}

impl Control {
    pub fn to_text(self) -> String {
        format!("pause {}\nstep {}\n", self.paused as u8, self.steps)
    }

    /// `None` for anything but the two lines: the reader keeps what it had.
    pub fn parse(text: &str) -> Option<Control> {
        let mut paused = None;
        let mut steps = None;
        for line in text.lines() {
            match line.split_once(' ')? {
                ("pause", "0") => paused = Some(false),
                ("pause", "1") => paused = Some(true),
                ("step", n) => steps = Some(n.trim().parse().ok()?),
                _ => return None,
            }
        }
        Some(Control {
            paused: paused?,
            steps: steps?,
        })
    }

    /// Writes the file whole: a game that reads at the same moment sees the
    /// old text or the new one.
    pub fn write(self, file: &Path) -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let part = file.with_extension("part");
        std::fs::write(&part, self.to_text())?;
        std::fs::rename(&part, file)
    }

    pub fn read(file: &Path) -> Option<Control> {
        Control::parse(&std::fs::read_to_string(file).ok()?)
    }
}

/// The changes kept for a game that does not ask for them: a branch switched
/// under a running game touches thousands of files.
const MAX_CHANGES: usize = 1024;

/// What the link's clock answers in the update being run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Turn {
    #[default]
    Run,
    Step,
    Hold,
}

/// The link as a host keeps it: the host fills it between frames, the game
/// reads it through [`PlayLink`].
#[derive(Debug, Default)]
pub struct HostedPlayLink {
    request: Option<PlayRequest>,
    changes: VecDeque<String>,
    /// The change handed out last ([`PlayLink::next_change`] lends it).
    given: String,
    control: Control,
    /// Steps asked for and not taken yet.
    due: u32,
    turn: Turn,
    /// The game asked for the clock: ever, and in this update.
    asked_clock: bool,
    asked_now: bool,
    /// The game read what it was asked to open.
    asked_start: Cell<bool>,
}

impl HostedPlayLink {
    pub fn new(request: Option<PlayRequest>) -> HostedPlayLink {
        HostedPlayLink {
            request,
            ..HostedPlayLink::default()
        }
    }

    pub fn request(&self) -> Option<&PlayRequest> {
        self.request.as_ref()
    }

    /// `file` (from the project's folder, `/` between folders) changed. One
    /// that still waits for the game is not queued twice.
    pub fn push_change(&mut self, file: impl Into<String>) {
        let file = file.into();
        if self.changes.contains(&file) {
            return;
        }
        if self.changes.len() >= MAX_CHANGES {
            self.changes.pop_front();
        }
        self.changes.push_back(file);
    }

    /// What the editor asks now. Steps count from the start of the run;
    /// letting the game run drops the ones it had not taken.
    pub fn set_control(&mut self, control: Control) {
        let new = control.steps.saturating_sub(self.control.steps);
        self.due = if control.paused { self.due + new } else { 0 };
        self.control = control;
    }

    pub fn paused(&self) -> bool {
        self.control.paused
    }

    /// Call before each update: it decides what the clock answers in it.
    pub fn begin_update(&mut self) {
        self.asked_now = false;
        self.turn = match (self.control.paused, self.due) {
            (false, _) => Turn::Run,
            (true, 0) => Turn::Hold,
            (true, _) => {
                self.due -= 1;
                Turn::Step
            }
        };
    }

    /// What the last update simulated of its `dt`: what the clock told it, or
    /// `dt` when it did not ask. `None`: nothing, so a record of the run
    /// leaves the frame out.
    pub fn simulated(&self, dt: f32) -> Option<f32> {
        if self.asked_now {
            self.answer(dt)
        } else {
            Some(dt)
        }
    }

    fn answer(&self, dt: f32) -> Option<f32> {
        match self.turn {
            Turn::Run => Some(dt),
            Turn::Step => Some(STEP_SECONDS),
            Turn::Hold => None,
        }
    }

    /// The game has read [`PlayLink::start`].
    pub fn read_start(&self) -> bool {
        self.asked_start.get()
    }

    /// The game has asked for the clock: it takes Pause and Step.
    pub fn takes_controls(&self) -> bool {
        self.asked_clock
    }
}

impl PlayLink for HostedPlayLink {
    fn start(&self) -> Option<PlayStart<'_>> {
        self.asked_start.set(true);
        let r = self.request.as_ref()?;
        Some(PlayStart {
            scene: &r.scene,
            file: &r.file,
            at: r.at,
            entity: r.entity.as_deref(),
        })
    }

    fn next_change(&mut self) -> Option<&str> {
        self.given = self.changes.pop_front()?;
        Some(&self.given)
    }

    fn clock(&mut self, dt: f32) -> Option<f32> {
        self.asked_clock = true;
        self.asked_now = true;
        self.answer(dt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(vars: &[(&str, &str)]) -> Result<Option<PlayRequest>, (PlayRequest, String)> {
        PlayRequest::from_vars(|k| {
            vars.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
    }

    /// What the editor writes is what the game reads, to the last bit of the
    /// position.
    #[test]
    fn a_request_round_trips_through_the_environment() {
        let full = PlayRequest {
            scene: "scenes/harbor".into(),
            file: "scenes/world 1/harbor.scene.ron".into(),
            at: Some(StartPoint {
                pos: Vec3::new(0.1, -12.345_679, 1.0e-7),
                yaw: 1.25,
            }),
            entity: Some("town/gate, old/door".into()),
        };
        let vars = full.vars();
        let back = read(
            &vars
                .iter()
                .map(|(k, v)| (*k, v.as_str()))
                .collect::<Vec<_>>(),
        );
        let back = back.unwrap().unwrap();
        assert_eq!(back.at.unwrap().pos, full.at.unwrap().pos);
        assert!((back.at.unwrap().yaw - 1.25).abs() < 1e-6);
        assert_eq!((&back.scene, &back.file), (&full.scene, &full.file));
        assert_eq!(back.entity, full.entity);
        // No point and no entity: their variables are not there.
        let plain = PlayRequest {
            at: None,
            entity: None,
            ..full
        };
        assert_eq!(plain.vars().len(), 2);
        assert_eq!(read(&[]), Ok(None));
        assert_eq!(read(&[(AT, "1,2,3")]), Ok(None), "a point in no scene");
    }

    /// One of the two names is enough; a bad point is said, and the scene is
    /// still opened.
    #[test]
    fn a_person_can_type_one_name_and_a_bad_point_is_said() {
        let by_file = read(&[(FILE, "docs/old/pier.scene.ron")]).unwrap().unwrap();
        assert_eq!(by_file.scene, "docs/old/pier");
        let by_scene = read(&[(SCENE, "scenes/pier")]).unwrap().unwrap();
        assert_eq!(by_scene.file, "scenes/pier.scene.ron");
        for bad in ["1,2", "1,2,3,4", "a,b,c", "1,NaN,2", "1,,2"] {
            let (r, e) = read(&[(SCENE, "scenes/pier"), (AT, bad)]).unwrap_err();
            assert_eq!((r.scene.as_str(), r.at), ("scenes/pier", None), "{bad}");
            assert!(e.contains(AT) && e.contains(bad), "{e}");
        }
        let (r, e) = read(&[(SCENE, "s"), (AT, " 1, 2 ,3 "), (YAW, "north")]).unwrap_err();
        assert_eq!(r.at.unwrap().pos, Vec3::new(1.0, 2.0, 3.0));
        assert!(e.contains(YAW), "{e}");
    }

    #[test]
    fn the_control_file_is_read_whole_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a/control.txt");
        let c = Control {
            paused: true,
            steps: 12,
        };
        c.write(&file).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "pause 1\nstep 12\n"
        );
        assert_eq!(Control::read(&file), Some(c));
        assert_eq!(std::fs::read_dir(dir.path().join("a")).unwrap().count(), 1);
        for torn in [
            "",
            "pause 1\n",
            "pause 1\nst",
            "pause 2\nstep 1\n",
            "step 1\n",
        ] {
            assert_eq!(Control::parse(torn), None, "{torn:?}");
        }
        assert_eq!(Control::read(&dir.path().join("none")), None);
    }

    /// Pause holds, one Step is one update of a sixtieth, a second call in the
    /// same update answers the same, and running again drops what was due.
    #[test]
    fn the_clock_runs_holds_and_steps() {
        let mut l = HostedPlayLink::new(None);
        assert!(!l.takes_controls());
        let update = |l: &mut HostedPlayLink| {
            l.begin_update();
            let a = l.clock(0.02);
            assert_eq!(l.clock(0.02), a, "the same all through one update");
            a
        };
        assert_eq!(update(&mut l), Some(0.02));
        assert!(l.takes_controls());
        let control = |paused, steps| Control { paused, steps };
        l.set_control(control(true, 0));
        assert_eq!((update(&mut l), update(&mut l)), (None, None));
        // Two Steps written between two frames: two updates, then it holds.
        l.set_control(control(true, 2));
        l.set_control(control(true, 2));
        assert_eq!(update(&mut l), Some(STEP_SECONDS));
        assert_eq!(update(&mut l), Some(STEP_SECONDS));
        assert_eq!(update(&mut l), None);
        l.set_control(control(true, 5));
        assert_eq!(update(&mut l), Some(STEP_SECONDS));
        l.set_control(control(false, 5));
        assert_eq!(update(&mut l), Some(0.02));
        l.set_control(control(true, 5));
        assert_eq!(update(&mut l), None, "the two left were dropped");
        // What a record of the run writes: a held update is no frame.
        assert_eq!(l.simulated(0.02), None);
        l.set_control(control(true, 6));
        update(&mut l);
        assert_eq!(l.simulated(0.02), Some(STEP_SECONDS));
        l.begin_update();
        assert_eq!(l.simulated(0.02), Some(0.02), "an update that did not ask");
    }

    /// A game that never asks for the clock is never told to wait, and the
    /// Steps it can't take are not kept for later.
    #[test]
    fn a_game_that_never_asks_runs_on() {
        let mut l = HostedPlayLink::new(Some(PlayRequest::default()));
        l.set_control(Control {
            paused: true,
            steps: 3,
        });
        for _ in 0..4 {
            l.begin_update();
            assert_eq!(l.simulated(0.02), Some(0.02));
        }
        assert!(!l.takes_controls() && !l.read_start());
        assert!(l.start().is_some() && l.read_start());
        for _ in 0..3 {
            l.begin_update();
            assert_eq!(l.clock(0.02), None, "held from its first question on");
        }
    }

    #[test]
    fn changes_come_once_oldest_first_and_never_pile_up() {
        let mut l = HostedPlayLink::new(None);
        assert_eq!(l.next_change(), None);
        for f in [
            "scenes/a.scene.ron",
            "prefabs/b.prefab.ron",
            "scenes/a.scene.ron",
        ] {
            l.push_change(f);
        }
        assert_eq!(l.next_change(), Some("scenes/a.scene.ron"));
        // Handed out already: a new save of it is a new change.
        l.push_change("scenes/a.scene.ron");
        assert_eq!(l.next_change(), Some("prefabs/b.prefab.ron"));
        assert_eq!(l.next_change(), Some("scenes/a.scene.ron"));
        assert_eq!(l.next_change(), None);
        for i in 0..MAX_CHANGES + 5 {
            l.push_change(format!("f{i}"));
        }
        assert_eq!(l.next_change(), Some("f5"), "the oldest are let go");
    }
}
