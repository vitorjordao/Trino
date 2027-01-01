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
//! Each frame: [`Door::update`], then
//! [`Cells::visible`](crate::vis::Cells::visible), then
//! [`CellGroups::stream_at`](crate::vis::CellGroups::stream_at).

use core::fmt::Write as _;

use crate::vis::{CellGroups, Cells, MAX_CELLS};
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

    /// Move it by `dt` seconds and write its portal's state into `cells`.
    /// `groups` are the level's streamed groups.
    pub fn update<const C: usize, const G: usize, P: Platform + ?Sized>(
        &mut self,
        dt: f32,
        cells: &mut Cells<C>,
        groups: &CellGroups<G>,
        platform: &P,
    ) -> DoorEvent {
        let mut rooms = 0u64;
        if let Some(p) = cells.portal(self.portal) {
            for cell in [p.a, p.b] {
                if (cell as usize) < MAX_CELLS {
                    rooms |= 1u64 << cell;
                }
            }
        }
        // (And the rooms seen through them: an inner doorway that is open.)
        let rooms = rooms | cells.beyond(rooms);
        let ready = groups.ready_cells(platform, rooms) == rooms;
        if ready {
            self.covered = false;
        }
        let mut event = DoorEvent::None;
        if self.state == DoorState::Waiting {
            self.waited += dt;
            if ready {
                self.state = DoorState::Opening;
            } else if self.waited >= self.limit {
                self.state = DoorState::Opening;
                self.covered = true;
                event = DoorEvent::TimedOut;
                let mut line = TextBuf::<96>::new();
                let _ = write!(
                    line,
                    "door: portal {} opens before its rooms are loaded",
                    self.portal
                );
                platform.log(line.as_str());
            }
        }
        match self.state {
            DoorState::Opening => {
                self.amount += self.speed * dt;
                if self.amount >= 1.0 {
                    self.amount = 1.0;
                    self.state = DoorState::Open;
                    if event == DoorEvent::None {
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
        cells.set_open(self.portal, self.amount);
        event
    }
}
