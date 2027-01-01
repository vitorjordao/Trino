//! A door: what joins a portal's state to the hinge the game turns (issue
//! #377, ADR 0133).
//!
//! A closed door closes its portal, so the room behind it is neither seen nor
//! drawn. Asked to open, the door waits, still shut, until both of its rooms,
//! and those one open doorway beyond them, are loaded, for at most
//! [`limit`](Door::limit) seconds. The rooms start
//! loading before that, while the eye is within the portal's preload distance
//! ([`Cells::neighbors_near`](crate::vis::Cells::neighbors_near)).
//!
//! [`Door::update`] follows the loading of this machine, so when the door
//! moves differs from one machine to another: its amount, state and events are
//! presentation. A door a game simulates (a collider that follows the leaf,
//! anything in `Game::state_hash`) moves with [`Door::step`], which never
//! reads the groups, and asks [`Door::cover`] what to draw.
//!
//! Each frame: [`Door::update`], then
//! [`Cells::visible`](crate::vis::Cells::visible), then
//! [`CellGroups::stream_at`](crate::vis::CellGroups::stream_at).

use core::fmt::Write as _;

use crate::vis::{CellGroups, Cells, Level, MAX_CELLS};
use crate::{Platform, TextBuf};

/// A door as its scene describes it: the exported `DOORS`, and
/// [`BakedScene::doors`](crate::scene::BakedScene::doors).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DoorDef {
    /// The index of the portal's node among the scene's nodes.
    pub item: u32,
    /// The portal's index ([`Cells::portal`](crate::vis::Cells::portal)).
    pub portal: u8,
    /// How near the eye loads the room behind the shut door, in metres.
    pub preload: f32,
    /// How long an opening waits for the rooms, in seconds.
    pub limit: f32,
}

/// Where a door is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DoorState {
    Closed,
    /// Asked to open, and shut until its rooms are loaded.
    Waiting,
    Opening,
    Open,
    Closing,
}

/// What [`Door::update`] reports, once each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DoorEvent {
    None,
    /// It is fully open.
    Opened,
    /// It is shut: nothing is seen through it from this frame on.
    Closed,
    /// The rooms were not loaded within [`Door::limit`]: it opens anyway,
    /// [`covered`](Door::covered) until they are.
    TimedOut,
}

/// A door over one portal.
#[derive(Clone, Copy, Debug)]
pub struct Door {
    pub portal: u8,
    /// How much of the way it moves in a second (2.0: half a second).
    pub speed: f32,
    /// Seconds an opening waits for the rooms.
    pub limit: f32,
    state: DoorState,
    amount: f32,
    waited: f32,
    covered: bool,
}

impl Door {
    /// A door over `portal`, shut or `open`, that waits at most `limit`
    /// seconds for its rooms.
    pub const fn new(portal: u8, open: bool, limit: f32) -> Door {
        Door {
            portal,
            speed: 2.0,
            limit,
            state: if open {
                DoorState::Open
            } else {
                DoorState::Closed
            },
            amount: if open { 1.0 } else { 0.0 },
            waited: 0.0,
            covered: false,
        }
    }

    /// Ask it to open or to shut. Takes effect at the next
    /// [`update`](Door::update).
    pub fn ask(&mut self, open: bool) {
        self.state = match (open, self.state) {
            (true, DoorState::Closed) => {
                self.waited = 0.0;
                DoorState::Waiting
            }
            // Still ajar: its rooms are the ones it had.
            (true, DoorState::Closing) => DoorState::Opening,
            (false, DoorState::Waiting) => DoorState::Closed,
            (false, DoorState::Open | DoorState::Opening) => DoorState::Closing,
            (_, state) => state,
        };
    }

    /// Seconds it has waited for its rooms: part of what a game that moves it
    /// by [`step`](Door::step) puts in its `state_hash`.
    pub fn waited(&self) -> f32 {
        self.waited
    }

    pub fn state(&self) -> DoorState {
        self.state
    }

    /// 0 shut, 1 open.
    pub fn amount(&self) -> f32 {
        self.amount
    }

    /// The hinge's angle, between `closed` and `open` (any unit).
    pub fn angle(&self, closed: f32, open: f32) -> f32 {
        closed + (open - closed) * self.amount
    }

    /// It opened before its rooms were loaded: draw the portal's `stand_in`
    /// model (a black or lit plane) over the doorway.
    pub fn covered(&self) -> bool {
        self.covered
    }

    /// The cells of its portal, and those one open doorway beyond them.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn rooms(&self, level: Level<'_>) -> u64 {
        let mut rooms = 0u64;
        if let Some(p) = level.portal(self.portal) {
            for cell in [p.a, p.b] {
                if (cell as usize) < MAX_CELLS {
                    rooms |= 1u64 << cell;
                }
            }
        }
        rooms | level.beyond(rooms)
    }

    /// Open or shut by `dt` seconds.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn swing(&mut self, dt: f32, mut event: DoorEvent) -> DoorEvent {
        match self.state {
            DoorState::Opening => {
                self.amount += self.speed * dt;
                if self.amount >= 1.0 {
                    self.amount = 1.0;
                    // One event a frame: after a time out, `Opened` is the
                    // next one's.
                    if event == DoorEvent::None {
                        self.state = DoorState::Open;
                        event = DoorEvent::Opened;
                    }
                }
            }
            DoorState::Closing => {
                self.amount -= self.speed * dt;
                if self.amount <= 0.0 {
                    self.amount = 0.0;
                    self.state = DoorState::Closed;
                    self.covered = false;
                    event = DoorEvent::Closed;
                }
            }
            _ => {}
        }
        event
    }

    /// [`update`](Door::update) for a door the game simulates: asked to open
    /// it waits `delay` seconds, whatever is loaded, so the same asks at the
    /// same frames move it the same way on every machine. Nothing is covered
    /// and nothing times out; [`cover`](Door::cover) says what to draw.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn step<const C: usize>(&mut self, dt: f32, delay: f32, cells: &mut Cells<C>) -> DoorEvent {
        if self.state == DoorState::Waiting {
            self.waited += dt;
            if self.waited >= delay {
                self.state = DoorState::Opening;
            }
        }
        let event = self.swing(dt, DoorEvent::None);
        cells.set_open(self.portal, self.amount);
        event
    }

    /// Set [`covered`](Door::covered) for a door moved by
    /// [`step`](Door::step): open, and its rooms not loaded here. This is
    /// presentation, never hashed.
    pub fn cover<const C: usize, const G: usize, P: Platform + ?Sized>(
        &mut self,
        cells: &Cells<C>,
        groups: &CellGroups<G>,
        platform: &P,
    ) {
        let rooms = self.rooms(cells.level());
        self.covered = self.amount > 0.0 && groups.ready_cells(platform, rooms) != rooms;
    }

    /// [`update`](Door::update) every door of `doors`; `said(index, event)`
    /// is told each event. Doors on one portal (two leaves) leave it as open
    /// as the most open of them, where one by one the last would say.
    pub fn update_all<const C: usize, const G: usize, P: Platform + ?Sized>(
        doors: &mut [Door],
        dt: f32,
        cells: &mut Cells<C>,
        groups: &CellGroups<G>,
        platform: &P,
        mut said: impl FnMut(usize, DoorEvent),
    ) {
        for (i, door) in doors.iter_mut().enumerate() {
            let event = door.update(dt, cells, groups, platform);
            if event != DoorEvent::None {
                said(i, event);
            }
        }
        Door::widest(doors, cells);
    }

    /// Leave each portal of `doors` as open as the most open door on it
    /// (after stepping doors that share one).
    pub fn widest<const C: usize>(doors: &[Door], cells: &mut Cells<C>) {
        for door in doors {
            if door.amount > cells.open(door.portal) {
                cells.set_open(door.portal, door.amount);
            }
        }
    }

    /// Move it by `dt` seconds and write its portal's state into `cells`.
    /// `groups` are the level's streamed groups. Presentation only (the
    /// module docs).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn update<const C: usize, const G: usize, P: Platform + ?Sized>(
        &mut self,
        dt: f32,
        cells: &mut Cells<C>,
        groups: &CellGroups<G>,
        platform: &P,
    ) -> DoorEvent {
        let rooms = self.rooms(cells.level());
        let ready = groups.ready_cells(platform, rooms) == rooms;
        let event = self.advance(dt, ready);
        cells.set_open(self.portal, self.amount);
        if event == DoorEvent::TimedOut {
            let mut line = TextBuf::<96>::new();
            let _ = write!(
                line,
                "door: portal {} opens before its rooms are loaded",
                self.portal
            );
            platform.log(line.as_str());
        }
        event
    }

    /// [`update`](Door::update) where the platform is out of reach (a frame's
    /// drawing): `loaded` are the cells whose groups were `Ready` when it was
    /// last asked ([`CellGroups::ready_cells`](crate::vis::CellGroups::ready_cells)).
    pub fn update_loaded<const C: usize>(
        &mut self,
        dt: f32,
        cells: &mut Cells<C>,
        loaded: u64,
    ) -> DoorEvent {
        let rooms = self.rooms(cells.level());
        let event = self.advance(dt, loaded & rooms == rooms);
        cells.set_open(self.portal, self.amount);
        event
    }

    /// [`update`](Door::update), knowing whether its rooms are loaded.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn advance(&mut self, dt: f32, ready: bool) -> DoorEvent {
        let mut event = DoorEvent::None;
        if self.state == DoorState::Waiting {
            self.waited += dt;
            if ready {
                self.state = DoorState::Opening;
            } else if self.waited >= self.limit {
                self.state = DoorState::Opening;
                event = DoorEvent::TimedOut;
            }
        }
        let event = self.swing(dt, event);
        // (An open door's rooms may unload behind a player's back.)
        self.covered = self.amount > 0.0 && !ready;
        event
    }
}
