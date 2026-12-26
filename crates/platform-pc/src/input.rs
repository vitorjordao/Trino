//! Keyboard + mouse + gamepad input backend. Gamepads come through gilrs
//! with the `gamepad` feature (Xbox-style layout: A/B/X/Y = South/East/
//! West/North, L/R = bumpers or triggers, L2/R2 = triggers, L3/R3 = stick
//! clicks, both sticks, the analog triggers and the D-pad); every connected
//! pad is merged with the keyboard ([`PcInput::merge_pad`]).
//!
//! The mouse is the [`InputState::pointer`]: the host converts window
//! pixels to game pixels ([`crate::PcRenderer::window_to_game`]) and feeds
//! [`PcInput::handle_pointer`], [`PcInput::handle_mouse_button`] and
//! [`PcInput::handle_wheel`]. Left = `Primary`, right = `Secondary`,
//! middle = `Middle`.
//!
//! Default mapping (chosen to avoid key overlaps):
//!
//! | Trino     | Key         | Gamepad         |
//! |-----------|-------------|-----------------|
//! | A / B     | Z / X       | A / B           |
//! | X / Y     | C / V       | X / Y           |
//! | L / R     | Q / E       | LB, LT / RB, RT |
//! | L2 / R2   | (none)      | LT / RT         |
//! | L3 / R3   | (none)      | LS / RS         |
//! | Start     | Enter       | START, GUIDE    |
//! | Select    | Right Shift | BACK, LS        |
//! | D-pad     | Arrows      | D-pad           |
//! | Stick     | WASD        | Left stick      |
//!
//! `right_stick` is the pad's right stick; `triggers` the pad's analog
//! triggers, or 1.0 while a key bound to L2/R2 is held.
//!
//! The console buttons can be **rebound** (keyboard and gamepad separately):
//! [`Bindings`] holds the table, [`PcInput::apply`] starts a capture (the
//! next key or pad button pressed becomes the button's binding), and
//! [`bindings_to_text`] / [`bindings_from_text`] persist it (the runner
//! keeps `<save_name>.input`). The stick's WASD and the shortcut keys stay
//! fixed (see [`key_label`]).
//!
//! **Fingers** (`WindowEvent::Touch`, issue #199) are
//! [`InputState::touches`]; the oldest one down is also the pointer and
//! holds `Primary`, with [`InputState::pointer_source`] saying so, until the
//! mouse moves or clicks again. The window's size changing or the window
//! being hidden cancels them.
//!
//! **Focus**: a window that loses it (`WindowEvent::Focused(false)`) gets no
//! releases, so every key and mouse button is let go and every finger
//! cancelled ([`PcInput::release_all`]); pads keep reporting.
//!
//! Every key also sets its [`Key`] bit in [`InputState::keys`]
//! ([`keys_for`]: letters, digits, F1–F12, arrows, navigation, modifiers,
//! punctuation), so a game can offer PC shortcuts on top of the console
//! mapping. Bound keys set theirs too (Z sets `Key::Z` and presses A).

use std::hash::{DefaultHasher, Hash, Hasher};

use trino_core::{
    BindDevice, Button, DeviceKind, GamepadStatus, Input, InputInfo, InputState, Key, MAX_PLAYERS,
    PadFamily, PlayersInput, PointerButton, PointerLatch, Rumble, RumbleSupport, Seats, TouchPoint,
    TouchTracker, Vec2,
};
use winit::event::{
    ElementState, KeyEvent, MouseButton, MouseScrollDelta, Touch, TouchPhase, WindowEvent,
};
use winit::keyboard::{KeyCode, PhysicalKey};

/// The console buttons that can be rebound, in [`Bindings`] order (and the
/// order of a bindings file's lines).
pub const BINDABLE: [Button; 16] = Button::ALL;

/// How many buttons [`Bindings`] holds.
pub const BINDINGS: usize = BINDABLE.len();

/// A gamepad button (the standard Xbox-style layout gilrs reports).
/// Discriminants follow [`PadButton::ALL`] (bits of [`PadReading::held`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum PadButton {
    South,
    East,
    North,
    West,
    LeftTrigger,
    LeftTrigger2,
    RightTrigger,
    RightTrigger2,
    Select,
    Start,
    Mode,
    LeftThumb,
    RightThumb,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
}

impl PadButton {
    pub const ALL: [PadButton; 17] = [
        PadButton::South,
        PadButton::East,
        PadButton::North,
        PadButton::West,
        PadButton::LeftTrigger,
        PadButton::LeftTrigger2,
        PadButton::RightTrigger,
        PadButton::RightTrigger2,
        PadButton::Select,
        PadButton::Start,
        PadButton::Mode,
        PadButton::LeftThumb,
        PadButton::RightThumb,
        PadButton::DPadUp,
        PadButton::DPadDown,
        PadButton::DPadLeft,
        PadButton::DPadRight,
    ];

    /// The name printed on an Xbox-style pad (ASCII, short).
    pub fn label(self) -> &'static str {
        match self {
            PadButton::South => "A",
            PadButton::East => "B",
            PadButton::North => "Y",
            PadButton::West => "X",
            PadButton::LeftTrigger => "LB",
            PadButton::LeftTrigger2 => "LT",
            PadButton::RightTrigger => "RB",
            PadButton::RightTrigger2 => "RT",
            PadButton::Select => "BACK",
            PadButton::Start => "START",
            PadButton::Mode => "GUIDE",
            PadButton::LeftThumb => "LS",
            PadButton::RightThumb => "RS",
            PadButton::DPadUp => "DPAD UP",
            PadButton::DPadDown => "DPAD DOWN",
            PadButton::DPadLeft => "DPAD LEFT",
            PadButton::DPadRight => "DPAD RIGHT",
        }
    }

    /// The name in a bindings file.
    fn token(self) -> String {
        format!("{self:?}")
    }

    #[cfg(feature = "gamepad")]
    fn to_gilrs(self) -> gilrs::Button {
        use gilrs::Button as B;
        match self {
            PadButton::South => B::South,
            PadButton::East => B::East,
            PadButton::North => B::North,
            PadButton::West => B::West,
            PadButton::LeftTrigger => B::LeftTrigger,
            PadButton::LeftTrigger2 => B::LeftTrigger2,
            PadButton::RightTrigger => B::RightTrigger,
            PadButton::RightTrigger2 => B::RightTrigger2,
            PadButton::Select => B::Select,
            PadButton::Start => B::Start,
            PadButton::Mode => B::Mode,
            PadButton::LeftThumb => B::LeftThumb,
            PadButton::RightThumb => B::RightThumb,
            PadButton::DPadUp => B::DPadUp,
            PadButton::DPadDown => B::DPadDown,
            PadButton::DPadLeft => B::DPadLeft,
            PadButton::DPadRight => B::DPadRight,
        }
    }

    #[cfg(feature = "gamepad")]
    fn from_gilrs(b: gilrs::Button) -> Option<PadButton> {
        PadButton::ALL.into_iter().find(|p| p.to_gilrs() == b)
    }
}

/// The keys a binding may use, with their names (file and screen). Keys
/// with a fixed role are left out, so a rebind never makes one press do two
/// things: W/A/S/D (the stick), Escape (cancels a rebind), F1–F8, Delete,
/// Home, Page Up/Down, =/+, −, Ctrl, numpad 1–3/+/−, plus Super (the OS
/// takes it). Every key here also sets its own [`Key`] bit ([`keys_for`]).
const KEYS: &[(KeyCode, &str)] = &[
    (KeyCode::KeyB, "B"),
    (KeyCode::KeyC, "C"),
    (KeyCode::KeyE, "E"),
    (KeyCode::KeyF, "F"),
    (KeyCode::KeyG, "G"),
    (KeyCode::KeyH, "H"),
    (KeyCode::KeyI, "I"),
    (KeyCode::KeyJ, "J"),
    (KeyCode::KeyK, "K"),
    (KeyCode::KeyL, "L"),
    (KeyCode::KeyM, "M"),
    (KeyCode::KeyN, "N"),
    (KeyCode::KeyO, "O"),
    (KeyCode::KeyP, "P"),
    (KeyCode::KeyQ, "Q"),
    (KeyCode::KeyR, "R"),
    (KeyCode::KeyT, "T"),
    (KeyCode::KeyU, "U"),
    (KeyCode::KeyV, "V"),
    (KeyCode::KeyX, "X"),
    (KeyCode::KeyY, "Y"),
    (KeyCode::KeyZ, "Z"),
    (KeyCode::Digit0, "0"),
    (KeyCode::Digit1, "1"),
    (KeyCode::Digit2, "2"),
    (KeyCode::Digit3, "3"),
    (KeyCode::Digit4, "4"),
    (KeyCode::Digit5, "5"),
    (KeyCode::Digit6, "6"),
    (KeyCode::Digit7, "7"),
    (KeyCode::Digit8, "8"),
    (KeyCode::Digit9, "9"),
    (KeyCode::Space, "SPACE"),
    (KeyCode::Tab, "TAB"),
    (KeyCode::Backspace, "BACKSPACE"),
    (KeyCode::ArrowUp, "UP"),
    (KeyCode::ArrowDown, "DOWN"),
    (KeyCode::ArrowLeft, "LEFT"),
    (KeyCode::ArrowRight, "RIGHT"),
    (KeyCode::Enter, "ENTER"),
    (KeyCode::ShiftLeft, "LSHIFT"),
    (KeyCode::ShiftRight, "RSHIFT"),
    (KeyCode::AltLeft, "LALT"),
    (KeyCode::AltRight, "RALT"),
    (KeyCode::Insert, "INSERT"),
    (KeyCode::End, "END"),
    (KeyCode::Comma, ","),
    (KeyCode::Period, "."),
    (KeyCode::Slash, "/"),
    (KeyCode::Semicolon, ";"),
    (KeyCode::Quote, "'"),
    (KeyCode::BracketLeft, "["),
    (KeyCode::BracketRight, "]"),
    (KeyCode::Backslash, "\\"),
    (KeyCode::Backquote, "`"),
    (KeyCode::F9, "F9"),
    (KeyCode::F10, "F10"),
    (KeyCode::F11, "F11"),
    (KeyCode::F12, "F12"),
    (KeyCode::Numpad0, "NUM0"),
    (KeyCode::Numpad4, "NUM4"),
    (KeyCode::Numpad5, "NUM5"),
    (KeyCode::Numpad6, "NUM6"),
    (KeyCode::Numpad7, "NUM7"),
    (KeyCode::Numpad8, "NUM8"),
    (KeyCode::Numpad9, "NUM9"),
    (KeyCode::NumpadEnter, "NUMENTER"),
];

/// The [`Key`] bits a key sets (empty for keys without one). The numpad's
/// 1–3, Enter, + and − alias their main-row keys; the main row's `=` sets
/// both [`Key::Equal`] and [`Key::Plus`].
pub fn keys_for(code: KeyCode) -> &'static [Key] {
    use KeyCode as C;
    match code {
        C::Escape => &[Key::Escape],
        C::Enter | C::NumpadEnter => &[Key::Enter],
        C::Space => &[Key::Space],
        C::Tab => &[Key::Tab],
        C::Delete => &[Key::Delete],
        C::Backspace => &[Key::Backspace],
        C::Insert => &[Key::Insert],
        C::Home => &[Key::Home],
        C::End => &[Key::End],
        C::PageUp => &[Key::PageUp],
        C::PageDown => &[Key::PageDown],
        C::ArrowUp => &[Key::ArrowUp],
        C::ArrowDown => &[Key::ArrowDown],
        C::ArrowLeft => &[Key::ArrowLeft],
        C::ArrowRight => &[Key::ArrowRight],
        C::F1 => &[Key::F1],
        C::F2 => &[Key::F2],
        C::F3 => &[Key::F3],
        C::F4 => &[Key::F4],
        C::F5 => &[Key::F5],
        C::F6 => &[Key::F6],
        C::F7 => &[Key::F7],
        C::F8 => &[Key::F8],
        C::F9 => &[Key::F9],
        C::F10 => &[Key::F10],
        C::F11 => &[Key::F11],
        C::F12 => &[Key::F12],
        C::Digit0 => &[Key::Digit0],
        C::Digit1 | C::Numpad1 => &[Key::Digit1],
        C::Digit2 | C::Numpad2 => &[Key::Digit2],
        C::Digit3 | C::Numpad3 => &[Key::Digit3],
        C::Digit4 => &[Key::Digit4],
        C::Digit5 => &[Key::Digit5],
        C::Digit6 => &[Key::Digit6],
        C::Digit7 => &[Key::Digit7],
        C::Digit8 => &[Key::Digit8],
        C::Digit9 => &[Key::Digit9],
        C::KeyA => &[Key::A],
        C::KeyB => &[Key::B],
        C::KeyC => &[Key::C],
        C::KeyD => &[Key::D],
        C::KeyE => &[Key::E],
        C::KeyF => &[Key::F],
        C::KeyG => &[Key::G],
        C::KeyH => &[Key::H],
        C::KeyI => &[Key::I],
        C::KeyJ => &[Key::J],
        C::KeyK => &[Key::K],
        C::KeyL => &[Key::L],
        C::KeyM => &[Key::M],
        C::KeyN => &[Key::N],
        C::KeyO => &[Key::O],
        C::KeyP => &[Key::P],
        C::KeyQ => &[Key::Q],
        C::KeyR => &[Key::R],
        C::KeyS => &[Key::S],
        C::KeyT => &[Key::T],
        C::KeyU => &[Key::U],
        C::KeyV => &[Key::V],
        C::KeyW => &[Key::W],
        C::KeyX => &[Key::X],
        C::KeyY => &[Key::Y],
        C::KeyZ => &[Key::Z],
        C::Equal => &[Key::Equal, Key::Plus],
        C::NumpadAdd => &[Key::Plus],
        C::Minus | C::NumpadSubtract => &[Key::Minus],
        C::ShiftLeft | C::ShiftRight => &[Key::Shift],
        C::ControlLeft | C::ControlRight => &[Key::Ctrl],
        C::AltLeft | C::AltRight => &[Key::Alt],
        C::SuperLeft | C::SuperRight => &[Key::Super],
        C::BracketLeft => &[Key::BracketLeft],
        C::BracketRight => &[Key::BracketRight],
        C::Semicolon => &[Key::Semicolon],
        C::Quote => &[Key::Quote],
        C::Comma => &[Key::Comma],
        C::Period => &[Key::Period],
        C::Slash => &[Key::Slash],
        C::Backslash => &[Key::Backslash],
        C::Backquote => &[Key::Backquote],
        _ => &[],
    }
}

/// A key's name, if a binding may use it.
pub fn key_label(code: KeyCode) -> Option<&'static str> {
    KEYS.iter().find(|(k, _)| *k == code).map(|(_, n)| *n)
}

/// The key a binding to `key` uses ([`Platform::rebind_key`](trino_core::Platform::rebind_key)):
/// the first bindable key that sets `key`'s bit, so [`Key::Shift`] is the
/// left Shift. `None` for keys with a fixed role (WASD, Escape, F1–F8, …).
pub fn key_code_for(key: Key) -> Option<KeyCode> {
    KEYS.iter()
        .map(|(c, _)| *c)
        .find(|c| keys_for(*c).contains(&key))
}

fn key_from_label(name: &str) -> Option<KeyCode> {
    KEYS.iter().find(|(_, n)| *n == name).map(|(k, _)| *k)
}

/// Which key and which pad buttons press each console button
/// ([`BINDABLE`] order). A pad button may have a second binding (the
/// defaults put L and R on both the bumpers and the triggers).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Bindings {
    pub keys: [Option<KeyCode>; BINDINGS],
    pub pad: [[Option<PadButton>; 2]; BINDINGS],
}

impl Default for Bindings {
    fn default() -> Self {
        use PadButton as P;
        Bindings {
            keys: [
                Some(KeyCode::KeyZ),
                Some(KeyCode::KeyX),
                Some(KeyCode::KeyC),
                Some(KeyCode::KeyV),
                Some(KeyCode::KeyQ),
                Some(KeyCode::KeyE),
                Some(KeyCode::Enter),
                Some(KeyCode::ShiftRight),
                Some(KeyCode::ArrowUp),
                Some(KeyCode::ArrowDown),
                Some(KeyCode::ArrowLeft),
                Some(KeyCode::ArrowRight),
                // L2, R2, L3, R3: no key (every free key is someone's
                // shortcut); a player can bind them.
                None,
                None,
                None,
                None,
            ],
            pad: [
                [Some(P::South), None],
                [Some(P::East), None],
                [Some(P::West), None],
                [Some(P::North), None],
                [Some(P::LeftTrigger), Some(P::LeftTrigger2)],
                [Some(P::RightTrigger), Some(P::RightTrigger2)],
                [Some(P::Start), Some(P::Mode)],
                [Some(P::Select), Some(P::LeftThumb)],
                [Some(P::DPadUp), None],
                [Some(P::DPadDown), None],
                [Some(P::DPadLeft), None],
                [Some(P::DPadRight), None],
                // The triggers and stick clicks also keep pressing L, R and
                // Select, as they did before L2–R3 existed.
                [Some(P::LeftTrigger2), None],
                [Some(P::RightTrigger2), None],
                [Some(P::LeftThumb), None],
                [Some(P::RightThumb), None],
            ],
        }
    }
}

impl Bindings {
    fn slot(button: Button) -> usize {
        BINDABLE.iter().position(|b| *b == button).unwrap_or(0)
    }

    /// `button` on the keyboard is `code` from now on; no other button keeps
    /// it.
    pub fn bind_key(&mut self, button: Button, code: KeyCode) {
        for k in self.keys.iter_mut() {
            if *k == Some(code) {
                *k = None;
            }
        }
        self.keys[Self::slot(button)] = Some(code);
    }

    /// `button` on a gamepad is `pad` from now on (alone); no other button
    /// keeps it.
    pub fn bind_pad(&mut self, button: Button, pad: PadButton) {
        for slots in self.pad.iter_mut() {
            for p in slots.iter_mut() {
                if *p == Some(pad) {
                    *p = None;
                }
            }
        }
        self.pad[Self::slot(button)] = [Some(pad), None];
    }

    /// What `button` is bound to on `device`, for a screen ("Z", "LB/LT").
    pub fn label(&self, button: Button, device: BindDevice) -> Option<String> {
        let i = Self::slot(button);
        match device {
            BindDevice::Keyboard => self.keys[i].and_then(key_label).map(str::to_string),
            BindDevice::Gamepad => {
                let names: Vec<&str> = self.pad[i].iter().flatten().map(|p| p.label()).collect();
                (!names.is_empty()).then(|| names.join("/"))
            }
        }
    }
}

/// The bindings as text, one line per button: `A = Z | South LeftTrigger2`
/// (`-` for none). Files written before L2–R3 existed have only the first
/// twelve lines; [`bindings_from_text`] reads them unchanged.
pub fn bindings_to_text(b: &Bindings) -> String {
    let mut out = String::new();
    for (i, button) in BINDABLE.iter().enumerate() {
        let key = b.keys[i].and_then(key_label).unwrap_or("-");
        let pads: Vec<String> = b.pad[i].iter().flatten().map(|p| p.token()).collect();
        let pads = if pads.is_empty() {
            "-".to_string()
        } else {
            pads.join(" ")
        };
        out.push_str(&format!("{button:?} = {key} | {pads}\n"));
    }
    out
}

/// Parse [`bindings_to_text`]; unknown or broken lines keep the default.
///
/// A button without a line (an older file) keeps its defaults, except a
/// key or pad button the file gives to another button that didn't have it
/// by default: a binding the player moved is not handed back.
pub fn bindings_from_text(text: &str) -> Bindings {
    let mut b = Bindings::default();
    let mut seen = [false; BINDINGS];
    for line in text.lines() {
        let Some((name, rest)) = line.split_once('=') else {
            continue;
        };
        let Some(i) = BINDABLE
            .iter()
            .position(|x| format!("{x:?}") == name.trim())
        else {
            continue;
        };
        let Some((key, pads)) = rest.split_once('|') else {
            continue;
        };
        seen[i] = true;
        let key = key.trim();
        b.keys[i] = if key == "-" {
            None
        } else {
            key_from_label(key).or(b.keys[i])
        };
        let pads: Vec<PadButton> = pads
            .split_whitespace()
            .filter_map(|t| PadButton::ALL.into_iter().find(|p| p.token() == t))
            .collect();
        if pads.is_empty() && pads_is_dash(rest) {
            b.pad[i] = [None, None];
        } else if !pads.is_empty() {
            b.pad[i] = [pads.first().copied(), pads.get(1).copied()];
        }
    }
    // A default the file moved elsewhere stays with the button it went to.
    let (def, parsed) = (Bindings::default(), b);
    let moved_key = |k: KeyCode| {
        (0..BINDINGS).any(|j| seen[j] && parsed.keys[j] == Some(k) && def.keys[j] != Some(k))
    };
    let moved_pad = |p: PadButton| {
        (0..BINDINGS)
            .any(|j| seen[j] && parsed.pad[j].contains(&Some(p)) && !def.pad[j].contains(&Some(p)))
    };
    for i in (0..BINDINGS).filter(|i| !seen[*i]) {
        b.keys[i] = b.keys[i].filter(|k| !moved_key(*k));
        let mut kept = b.pad[i].into_iter().flatten().filter(|p| !moved_pad(*p));
        b.pad[i] = [kept.next(), kept.next()];
    }
    b
}

fn pads_is_dash(rest: &str) -> bool {
    rest.split_once('|').is_some_and(|(_, p)| p.trim() == "-")
}

/// Every player's bindings as text: player 1's lines as
/// [`bindings_to_text`] writes them (a single-player file is unchanged
/// apart from its first line), then, for each other player whose bindings
/// differ from the defaults, the same lines prefixed `P2 `, `P3 `, `P4 `.
/// The first line names the version (`# trino-input 2`); readers before
/// issue #67 skip it and the prefixed lines.
pub fn players_bindings_to_text(all: &[Bindings; MAX_PLAYERS]) -> String {
    let mut out = String::from("# trino-input 2\n");
    out.push_str(&bindings_to_text(&all[0]));
    for (p, b) in all.iter().enumerate().skip(1) {
        if *b == Bindings::default() {
            continue;
        }
        for line in bindings_to_text(b).lines() {
            out.push_str(&format!("P{} {line}\n", p + 1));
        }
    }
    out
}

/// Parse [`players_bindings_to_text`] (and every older file: unprefixed
/// lines are player 1's, a player without lines keeps the defaults).
pub fn players_bindings_from_text(text: &str) -> [Bindings; MAX_PLAYERS] {
    let mut per: [String; MAX_PLAYERS] = Default::default();
    for line in text.lines() {
        let t = line.trim_start();
        let player = t
            .strip_prefix('P')
            .and_then(|r| r.split_once(' '))
            .and_then(|(n, rest)| Some((n.parse::<usize>().ok()?, rest)))
            .filter(|(n, _)| (2..=MAX_PLAYERS).contains(n));
        match player {
            Some((n, rest)) => {
                per[n - 1].push_str(rest);
                per[n - 1].push('\n');
            }
            None => {
                per[0].push_str(line);
                per[0].push('\n');
            }
        }
    }
    core::array::from_fn(|p| bindings_from_text(&per[p]))
}

/// What the host asks of the input backend for the game
/// ([`trino_core::Platform::rebind`] and friends, through
/// [`crate::PcPlatform::take_input_request`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InputRequest {
    /// Player `.0`'s `button` on `device` takes the next press.
    Rebind(u8, Button, BindDevice),
    /// Player `.0`'s `button` is key `.2` from now on (no press needed).
    BindKey(u8, Button, KeyCode),
    Cancel,
    /// Every player's bindings back to the defaults.
    Reset,
}

#[derive(Default)]
pub struct PcInput {
    /// The keyboard and mouse: keys, WASD stick, pointer, wheel. Its bound
    /// buttons come from the held keys at each poll (its seat's bindings).
    state: InputState,
    /// Bindable keys held, in press order.
    held: Vec<KeyCode>,
    /// Keys pressed since the last poll: a press and release between two
    /// polls (a tap shorter than a frame) still reads as down for one poll
    /// (Bongo-Kart #183).
    tapped: Vec<KeyCode>,
    /// The mouse's buttons, latched the same way (issue #291), each place a
    /// pointer and its screen.
    mouse: PointerLatch<(Option<Vec2>, u8)>,
    /// What each player's motors were last sent (Bongo-Kart #180): the
    /// tests' view of a rumble, with or without a pad.
    rumble_sent: [Option<(Rumble, u32)>; MAX_PLAYERS],
    /// The force-feedback effect playing for each player.
    #[cfg(feature = "gamepad")]
    effects: Vec<(u8, gilrs::ff::Effect)>,
    // W, A, S, D held state for the digital stick.
    wasd: [bool; 4],
    /// Each player's bindings (issue #67): a device plays with its seat's.
    bindings: [Bindings; MAX_PLAYERS],
    capture: Option<(u8, Button, BindDevice)>,
    /// The bindings changed since [`PcInput::take_changed`] (persist them).
    changed: bool,
    /// The pad button that just completed a rebind: it presses nothing
    /// until released (else the game would see the press that bound it).
    held_after_bind: Option<PadButton>,
    /// The first connected pad as the pad layer names it ([`PcInput::note_pad`]).
    pad: Option<PadIdent>,
    /// The pads this frame, by the pad layer's own id: what
    /// [`feed_pads`](Self::feed_pads) was told.
    pads_now: Vec<FedPad>,
    /// The keyboard and the pads as devices with seats (issue #67).
    seats: Seats,
    /// The fingers on a touch screen, already in game pixels.
    touches: TouchTracker<TouchPoint>,
    /// The pointer and its button were last moved by a finger.
    from_touch: bool,
    /// The window's size as last told ([`PcInput::window_resized`]).
    window_size: Option<(u32, u32)>,
    /// Last real OS cursor position in physical window pixels (from
    /// `WindowEvent::CursorMoved`, cleared on `CursorLeft`).
    os_pointer_px: Option<(f64, f64)>,
    /// Last real OS cursor position mapped to `(game pixel, screen)` so
    /// unlocking immediately restores the real cursor position before the next
    /// mouse move (issue #221).
    os_pointer: Option<(Vec2, u8)>,
    /// Virtual pointer position in physical window pixels while locked.
    virtual_pointer_px: Option<(f64, f64)>,
    /// True while the host holds the cursor locked (`CursorMode::Locked`):
    /// `CursorMoved` does not move the virtual pointer and
    /// `DeviceEvent::MouseMotion` drives it without double-counting.
    cursor_locked: bool,
    /// A click or key press happened since the last cursor sync (retries a
    /// refused PC lock request on the next click, issue #221).
    cursor_gesture: bool,
    /// The window said it lost the keyboard.
    unfocused: bool,
    /// The focus was lost and the game hasn't been told yet.
    focus_lost: bool,
    #[cfg(feature = "gamepad")]
    gilrs: Option<gilrs::Gilrs>,
}

/// One pad as the pad layer (or a test, or the editor's split-input
/// simulator) reports it for a frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FedPad {
    /// The pad layer's id (stable while the pad stays connected).
    pub key: u32,
    pub reading: PadReading,
    pub family: Option<PadFamily>,
}

/// A connected pad's identity, copied out of the pad layer: its name and,
/// where the system reports them, its USB vendor and product ids.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct PadIdent {
    pub name: String,
    pub vendor: Option<u16>,
    pub product: Option<u16>,
}

impl PadIdent {
    /// Its family ([`PadFamily::detect`]: the ids where they name one,
    /// else the name, else generic).
    pub fn family(&self) -> PadFamily {
        let usb = self.vendor.zip(self.product);
        PadFamily::detect(&self.name, usb)
    }
}

impl PcInput {
    pub fn new() -> Self {
        #[cfg(feature = "gamepad")]
        {
            // No pad subsystem (headless CI, missing permissions): keyboard
            // and mouse still work.
            Self {
                gilrs: gilrs::Gilrs::new().ok(),
                ..Self::default()
            }
        }
        #[cfg(not(feature = "gamepad"))]
        Self::default()
    }

    /// Player 1's bindings.
    pub fn bindings(&self) -> &Bindings {
        &self.bindings[0]
    }

    /// Player `player`'s bindings (player 1's past [`MAX_PLAYERS`]).
    pub fn bindings_for(&self, player: u8) -> &Bindings {
        &self.bindings[(player as usize).min(MAX_PLAYERS - 1)]
    }

    /// Every player's bindings (what the runner persists).
    pub fn all_bindings(&self) -> &[Bindings; MAX_PLAYERS] {
        &self.bindings
    }

    /// Replace player 1's bindings (a saved file, at start-up). Keys held
    /// under the old ones are released.
    pub fn set_bindings(&mut self, b: Bindings) {
        self.bindings[0] = b;
        self.held.clear();
    }

    /// Replace every player's bindings (a saved file, at start-up).
    pub fn set_all_bindings(&mut self, all: [Bindings; MAX_PLAYERS]) {
        self.bindings = all;
        self.held.clear();
    }

    /// The keyboard and pads as devices with seats.
    pub fn seats(&self) -> &Seats {
        &self.seats
    }

    pub fn seats_mut(&mut self) -> &mut Seats {
        &mut self.seats
    }

    /// Start or stop a rebind, or reset (from [`crate::PcPlatform`]).
    pub fn apply(&mut self, req: InputRequest) {
        match req {
            InputRequest::Rebind(player, button, device) => {
                // A pad rebind needs a pad layer to hear the press.
                if device == BindDevice::Gamepad
                    && self.gamepad_status() == GamepadStatus::Unsupported
                {
                    return;
                }
                let player = player.min(MAX_PLAYERS as u8 - 1);
                self.capture = Some((player, button, device));
            }
            InputRequest::BindKey(player, button, code) => {
                let player = player.min(MAX_PLAYERS as u8 - 1);
                self.held.retain(|k| *k != code);
                self.bindings[player as usize].bind_key(button, code);
                self.changed = true;
            }
            InputRequest::Cancel => self.capture = None,
            InputRequest::Reset => {
                self.capture = None;
                self.set_all_bindings([Bindings::default(); MAX_PLAYERS]);
                self.changed = true;
            }
        }
    }

    /// Did the bindings change since the last call (time to save them)?
    pub fn take_changed(&mut self) -> bool {
        core::mem::take(&mut self.changed)
    }

    /// Gamepad support and connection, and a pending rebind.
    pub fn info(&self) -> InputInfo {
        InputInfo {
            gamepad: self.gamepad_status(),
            capturing: self.capture.map(|(_, b, d)| (b, d)),
        }
    }

    /// The player a pending rebind is for.
    pub fn capturing_player(&self) -> Option<u8> {
        self.capture.map(|(p, _, _)| p)
    }

    pub fn gamepad_status(&self) -> GamepadStatus {
        #[cfg(feature = "gamepad")]
        {
            match &self.gilrs {
                None => GamepadStatus::Unsupported,
                Some(g) if g.gamepads().next().is_some() => GamepadStatus::Connected,
                Some(_) if !self.pads_now.is_empty() => GamepadStatus::Connected,
                Some(_) => GamepadStatus::Disconnected,
            }
        }
        #[cfg(not(feature = "gamepad"))]
        if self.pads_now.is_empty() {
            GamepadStatus::Unsupported
        } else {
            GamepadStatus::Connected
        }
    }

    /// The first connected gamepad's name.
    pub fn gamepad_name(&self) -> Option<String> {
        if let Some(p) = &self.pad {
            return Some(p.name.clone());
        }
        #[cfg(feature = "gamepad")]
        {
            self.gilrs
                .as_ref()
                .and_then(|g| g.gamepads().next().map(|(_, p)| p.name().to_string()))
        }
        #[cfg(not(feature = "gamepad"))]
        None
    }

    /// The first connected gamepad's family (`None` without one), from what
    /// [`note_pad`](Self::note_pad) was told.
    pub fn gamepad_family(&self) -> Option<PadFamily> {
        self.pad.as_ref().map(PadIdent::family)
    }

    /// Play player `player`'s pads' motors (already scaled by the player's
    /// setting; [`Rumble::OFF`] or 0 ms stops them). Returns how many pads
    /// took it: 0 without the pad layer, a pad, or force feedback.
    pub fn rumble(&mut self, player: u8, r: Rumble, ms: u32) -> usize {
        let Some(slot) = self.rumble_sent.get_mut(player as usize) else {
            return 0;
        };
        *slot = Some((r, ms));
        #[cfg(feature = "gamepad")]
        {
            self.play_ff(player, r, ms)
        }
        #[cfg(not(feature = "gamepad"))]
        0
    }

    /// What player `player`'s motors were last sent, pad or not.
    pub fn rumble_sent(&self, player: u8) -> Option<(Rumble, u32)> {
        self.rumble_sent.get(player as usize).copied().flatten()
    }

    /// Whether player `player` has a pad that rumbles: `Unsupported` without
    /// the pad layer (the `gamepad` feature, a working gilrs).
    pub fn rumble_support(&self, player: u8) -> RumbleSupport {
        #[cfg(feature = "gamepad")]
        {
            let Some(g) = self.gilrs.as_ref() else {
                return RumbleSupport::Unsupported;
            };
            let ready = self
                .player_pads(player)
                .into_iter()
                .any(|id| g.connected_gamepad(id).is_some_and(|p| p.is_ff_supported()));
            if ready {
                RumbleSupport::Ready
            } else {
                RumbleSupport::Disconnected
            }
        }
        #[cfg(not(feature = "gamepad"))]
        {
            let _ = player;
            RumbleSupport::Unsupported
        }
    }

    /// The gilrs ids of the pads seated at `player`.
    #[cfg(feature = "gamepad")]
    fn player_pads(&self, player: u8) -> Vec<gilrs::GamepadId> {
        let Some(g) = self.gilrs.as_ref() else {
            return Vec::new();
        };
        g.gamepads()
            .filter(|(id, _)| {
                let key = usize::from(*id) as u32;
                self.seats.devices().iter().any(|d| {
                    d.kind == DeviceKind::Gamepad
                        && d.slot as u32 == key
                        && d.seat.unwrap_or(0) == player
                })
            })
            .map(|(id, _)| id)
            .collect()
    }

    /// One force-feedback effect per call on the player's pads: the strong
    /// (low-frequency) and weak motors for `ms`. The effect replaces the
    /// player's last one (dropping an effect stops it).
    #[cfg(feature = "gamepad")]
    fn play_ff(&mut self, player: u8, r: Rumble, ms: u32) -> usize {
        use gilrs::ff::{BaseEffect, BaseEffectType, EffectBuilder, Repeat, Replay, Ticks};
        let pads: Vec<_> = self
            .player_pads(player)
            .into_iter()
            .filter(|id| {
                self.gilrs
                    .as_ref()
                    .and_then(|g| g.connected_gamepad(*id))
                    .is_some_and(|p| p.is_ff_supported())
            })
            .collect();
        // Drop the player's last effect (that stops it).
        self.effects.retain(|(p, _)| *p != player);
        if pads.is_empty() || r.is_off() || ms == 0 {
            return 0;
        }
        let Some(g) = self.gilrs.as_mut() else {
            return 0;
        };
        let play = Replay {
            after: Ticks::from_ms(0),
            play_for: Ticks::from_ms(ms),
            with_delay: Ticks::from_ms(0),
        };
        let mag = |v: f32| (v.clamp(0.0, 1.0) * u16::MAX as f32) as u16;
        let effect = EffectBuilder::new()
            .add_effect(BaseEffect {
                kind: BaseEffectType::Strong {
                    magnitude: mag(r.low),
                },
                scheduling: play,
                envelope: Default::default(),
            })
            .add_effect(BaseEffect {
                kind: BaseEffectType::Weak {
                    magnitude: mag(r.high),
                },
                scheduling: play,
                envelope: Default::default(),
            })
            .repeat(Repeat::For(Ticks::from_ms(ms)))
            .gamepads(&pads)
            .finish(g);
        match effect {
            Ok(e) if e.play().is_ok() => {
                self.effects.push((player, e));
                pads.len()
            }
            _ => 0,
        }
    }

    /// The pad layer's first connected pad (`None`: none). The gilrs glue
    /// calls it every poll with copied values; a host without gilrs, or a
    /// test, calls it directly.
    pub fn note_pad(&mut self, pad: Option<PadIdent>) {
        self.pad = pad;
    }

    /// The pads connected this frame (the gilrs glue calls it before every
    /// poll; tests and the editor's split-input simulator call it
    /// directly). Each becomes a [`DeviceKind::Gamepad`] with its seat.
    pub fn feed_pads(&mut self, pads: &[FedPad]) {
        self.pads_now.clear();
        self.pads_now.extend_from_slice(pads);
        if let Some(h) = self.held_after_bind
            && !pads.iter().any(|p| p.reading.is_held(h))
        {
            self.held_after_bind = None;
        }
    }

    /// A pad button went down: completes a pending pad rebind (true), else
    /// nothing.
    pub fn pad_pressed(&mut self, pad: PadButton) -> bool {
        if let Some((player, button, BindDevice::Gamepad)) = self.capture {
            self.bindings[player as usize].bind_pad(button, pad);
            self.capture = None;
            self.changed = true;
            self.held_after_bind = Some(pad);
            return true;
        }
        false
    }

    /// Feed a winit keyboard event. `down` is true for press, false for
    /// release; key repeats should be filtered out by the caller. While a
    /// keyboard rebind waits, the next bindable key pressed becomes the
    /// binding (and does nothing else); Escape cancels any rebind.
    pub fn handle_key(&mut self, code: KeyCode, down: bool) {
        if down && self.capture.is_some() {
            if code == KeyCode::Escape {
                self.capture = None;
                return;
            }
            if let Some((player, button, BindDevice::Keyboard)) = self.capture
                && key_label(code).is_some()
            {
                self.held.retain(|k| *k != code);
                self.bindings[player as usize].bind_key(button, code);
                self.capture = None;
                self.changed = true;
                return;
            }
        }
        if down {
            self.cursor_gesture = true;
            if !self.held.contains(&code) {
                self.held.push(code);
            }
            if !self.tapped.contains(&code) {
                self.tapped.push(code);
            }
        } else {
            self.held.retain(|k| *k != code);
        }
        for k in keys_for(code) {
            self.state.set_key(*k, down);
        }
        match code {
            KeyCode::KeyW => self.wasd[0] = down,
            KeyCode::KeyA => self.wasd[1] = down,
            KeyCode::KeyS => self.wasd[2] = down,
            KeyCode::KeyD => self.wasd[3] = down,
            _ => {}
        }
        // Digital stick: Y-up positive, matching real console sticks.
        self.state.stick = Vec2::new(
            (self.wasd[3] as i8 - self.wasd[1] as i8) as f32,
            (self.wasd[0] as i8 - self.wasd[2] as i8) as f32,
        );
    }

    /// The keyboard's input with `bindings`: its keys, stick and pointer,
    /// the buttons its held keys are bound to, full triggers for keys on
    /// L2/R2.
    fn keyboard_state(&self, bindings: &Bindings) -> InputState {
        let mut state = self.state;
        // A key tapped since the last poll reads as down for this one.
        let mut wasd = self.wasd;
        for code in &self.tapped {
            for k in keys_for(*code) {
                state.set_key(*k, true);
            }
            match code {
                KeyCode::KeyW => wasd[0] = true,
                KeyCode::KeyA => wasd[1] = true,
                KeyCode::KeyS => wasd[2] = true,
                KeyCode::KeyD => wasd[3] = true,
                _ => {}
            }
        }
        if wasd != self.wasd {
            state.stick = Vec2::new(
                (wasd[3] as i8 - wasd[1] as i8) as f32,
                (wasd[0] as i8 - wasd[2] as i8) as f32,
            );
        }
        for (i, button) in BINDABLE.iter().enumerate() {
            if bindings.keys[i].is_some_and(|k| self.held.contains(&k) || self.tapped.contains(&k))
            {
                state.set(*button, true);
            }
        }
        // Keys bound to L2/R2 are fully pulled triggers.
        state.triggers = Vec2::new(
            state.is_down(Button::L2) as u8 as f32,
            state.is_down(Button::R2) as u8 as f32,
        );
        state
    }
}

impl PcInput {
    /// Feed any winit window event: keyboard (no repeats), cursor motion
    /// (mapped to game pixels through `renderer`), mouse buttons, wheel and
    /// touches. Returns true when the event was input.
    pub fn handle_window_event(
        &mut self,
        event: &WindowEvent,
        renderer: &crate::PcRenderer,
    ) -> bool {
        self.handle_window_event_in(
            event,
            |x, y| renderer.window_to_pointer(x, y),
            |x, y, screen| renderer.window_to_touch(x, y, screen),
        )
    }

    /// [`handle_window_event`](Self::handle_window_event) for a host that
    /// places the picture itself (and for tests, which have no window):
    /// `pointer` maps a window pixel to `(game pixel, screen)`, `finger` a
    /// finger's ([`PcRenderer::window_to_touch`](crate::PcRenderer::window_to_touch)).
    pub fn handle_window_event_in(
        &mut self,
        event: &WindowEvent,
        pointer: impl FnOnce(f64, f64) -> Option<(Vec2, u8)>,
        finger: impl FnOnce(f64, f64, Option<u8>) -> Option<TouchPoint>,
    ) -> bool {
        match event {
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(code),
                        state,
                        repeat: false,
                        ..
                    },
                ..
            } => self.handle_key(*code, *state == ElementState::Pressed),
            WindowEvent::CursorMoved { position, .. } => {
                let mapped = pointer(position.x, position.y);
                self.os_pointer_px = Some((position.x, position.y));
                self.os_pointer = mapped;
                if !self.cursor_locked {
                    match mapped {
                        Some((p, screen)) => self.handle_pointer_on(Some(p), screen),
                        None => self.handle_pointer(None),
                    }
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.os_pointer_px = None;
                self.os_pointer = None;
                if !self.cursor_locked {
                    self.handle_pointer(None);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.handle_mouse_button(*button, *state == ElementState::Pressed);
            }
            WindowEvent::MouseWheel { delta, .. } => self.handle_wheel(match delta {
                MouseScrollDelta::LineDelta(_, y) => *y,
                // Touchpads report pixels; ~40 px per notch.
                MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
            }),
            WindowEvent::Touch(t) => self.handle_touch(t, finger),
            WindowEvent::Focused(focused) => {
                self.unfocused = !focused;
                if !focused {
                    self.focus_lost = true;
                    self.set_cursor_locked(false);
                    self.release_all();
                }
                return false;
            }
            // A hidden window gets no releases.
            WindowEvent::Occluded(true) => {
                self.cancel_touches();
                return false;
            }
            WindowEvent::Resized(size) => {
                self.window_resized(size.width, size.height);
                return false;
            }
            _ => return false,
        }
        true
    }

    /// Feed a winit touch event. `map` turns window pixels into the game's
    /// ([`crate::PcRenderer::window_to_touch`]): `(x, y, screen)`, the
    /// screen being the one the finger landed on (`None` for a landing).
    pub fn handle_touch(
        &mut self,
        touch: &Touch,
        map: impl FnOnce(f64, f64, Option<u8>) -> Option<TouchPoint>,
    ) {
        // Fingers of two touch screens may share an id.
        let mut h = DefaultHasher::new();
        touch.device_id.hash(&mut h);
        touch.id.hash(&mut h);
        let key = h.finish();
        let (x, y) = (touch.location.x, touch.location.y);
        self.from_touch = true;
        match touch.phase {
            TouchPhase::Started => {
                if let Some(at) = map(x, y, None) {
                    self.touches.down(key, at);
                }
            }
            TouchPhase::Moved | TouchPhase::Ended => {
                let Some(last) = self.touches.sample(key) else {
                    return;
                };
                let at = map(x, y, Some(last.screen)).unwrap_or(last);
                if touch.phase == TouchPhase::Ended {
                    self.touches.up(key, at);
                } else {
                    self.touches.moved(key, at);
                }
            }
            TouchPhase::Cancelled => self.touches.cancel(key),
        }
    }

    /// Once a frame, for the game (`Platform::focused`): does the window
    /// have the keyboard? `true` until it says otherwise. A loss since the
    /// last call reads `false` once, even if the focus is already back.
    pub fn take_focused(&mut self) -> bool {
        !std::mem::take(&mut self.focus_lost) && !self.unfocused
    }

    /// Let go of every key and mouse button and cancel every finger, as a
    /// lost focus does. A key pressed since the last poll still reads once.
    /// Pads are not touched.
    pub fn release_all(&mut self) {
        self.held.clear();
        self.wasd = [false; 4];
        self.state.keys = Default::default();
        self.state.stick = Vec2::ZERO;
        // A held button is cancelled, not released, and so is a click the
        // game hasn't seen: no click.
        if self.mouse.cancel() {
            self.state.set_pointer_cancelled(true);
        }
        self.cancel_touches();
    }

    /// Has a finger landed since the start? winit can't say whether a touch
    /// screen exists, so this is how a PC knows.
    pub fn has_touch(&self) -> bool {
        self.touches.seen()
    }

    /// Every finger down ends as cancelled.
    pub fn cancel_touches(&mut self) {
        self.touches.cancel_all();
    }

    /// The window has this size now: a new one moves the picture under the
    /// fingers, so they are cancelled. Hosts call it on
    /// `WindowEvent::Resized`, which also comes without a change.
    pub fn window_resized(&mut self, width: u32, height: u32) {
        if self
            .window_size
            .replace((width, height))
            .is_some_and(|s| s != (width, height))
        {
            self.cancel_touches();
        }
    }

    /// Whether the host currently holds the cursor locked (`CursorMode::Locked`,
    /// issue #221). Locking seeds the virtual pointer from the last OS cursor
    /// position; unlocking immediately restores [`InputState::pointer`] to the
    /// real OS cursor position so a click before moving hits the right spot.
    pub fn set_cursor_locked(&mut self, locked: bool) {
        if self.cursor_locked == locked {
            return;
        }
        self.cursor_locked = locked;
        if locked {
            self.virtual_pointer_px = self.os_pointer_px;
        } else {
            self.virtual_pointer_px = None;
            match self.os_pointer {
                Some((p, screen)) => {
                    self.state.pointer = Some(p);
                    self.state.pointer_screen = screen;
                }
                None => {
                    self.state.pointer = None;
                    self.state.pointer_screen = 0;
                }
            }
        }
    }

    /// Whether [`PcInput`] is currently reading `DeviceEvent::MouseMotion`
    /// instead of `WindowEvent::CursorMoved`.
    pub fn is_cursor_locked(&self) -> bool {
        self.cursor_locked
    }

    /// Did a click or key press happen since the last cursor sync (retries a
    /// refused PC lock request on the next click, issue #221)?
    pub fn take_cursor_gesture(&mut self) -> bool {
        core::mem::take(&mut self.cursor_gesture)
    }

    /// Feed a winit `DeviceEvent::MouseMotion` delta while the cursor is
    /// locked (issue #221). Ignored while unlocked so `CursorMoved` is the
    /// sole source of pointer motion and deltas are never counted twice.
    pub fn handle_mouse_motion(&mut self, dx: f64, dy: f64, renderer: &crate::PcRenderer) -> bool {
        self.handle_mouse_motion_in(dx, dy, |x, y| renderer.window_to_pointer(x, y))
    }

    /// [`handle_mouse_motion`](Self::handle_mouse_motion) with a custom
    /// physical-pixel → `(game pixel, screen)` mapper (for window-less tests).
    pub fn handle_mouse_motion_in(
        &mut self,
        dx: f64,
        dy: f64,
        pointer: impl FnOnce(f64, f64) -> Option<(Vec2, u8)>,
    ) -> bool {
        if !self.cursor_locked || !dx.is_finite() || !dy.is_finite() {
            return false;
        }
        let (x, y) = match self.window_size {
            Some((w, h)) if w > 0 && h > 0 => {
                let (w, h) = (w as f64, h as f64);
                let (px, py) = self
                    .virtual_pointer_px
                    .or(self.os_pointer_px)
                    .unwrap_or((w / 2.0, h / 2.0));
                (
                    (px + dx).clamp(0.0, (w - 1.0).max(0.0)),
                    (py + dy).clamp(0.0, (h - 1.0).max(0.0)),
                )
            }
            _ => {
                let (px, py) = self
                    .virtual_pointer_px
                    .or(self.os_pointer_px)
                    .unwrap_or((0.0, 0.0));
                (px + dx, py + dy)
            }
        };
        self.virtual_pointer_px = Some((x, y));
        match pointer(x, y) {
            Some((p, screen)) => self.handle_pointer_on(Some(p), screen),
            None => self.handle_pointer(None),
        }
        true
    }

    /// Mouse moved: `pos` in game pixels, `None` outside the picture.
    pub fn handle_pointer(&mut self, pos: Option<Vec2>) {
        self.handle_pointer_on(pos, 0);
    }

    /// Mouse moved onto screen `screen` (1 = the simulated 3DS touch
    /// screen), `pos` in that screen's pixels.
    pub fn handle_pointer_on(&mut self, pos: Option<Vec2>, screen: u8) {
        // Leaving the picture is not the mouse taking the pointer back.
        if pos.is_some() {
            self.from_touch = false;
        }
        self.state.pointer = pos;
        self.state.pointer_screen = screen;
    }

    /// Feed a winit mouse button event.
    pub fn handle_mouse_button(&mut self, button: MouseButton, down: bool) {
        let b = match button {
            MouseButton::Left => PointerButton::Primary,
            MouseButton::Right => PointerButton::Secondary,
            MouseButton::Middle => PointerButton::Middle,
            _ => return,
        };
        self.from_touch = false;
        if down {
            self.cursor_gesture = true;
        }
        self.mouse.button(b, down, self.pointer_place());
    }

    fn pointer_place(&self) -> (Option<Vec2>, u8) {
        (self.state.pointer, self.state.pointer_screen)
    }

    /// Wheel motion in notches (positive = away from the user). Accumulates
    /// until the next [`Input::poll`].
    pub fn handle_wheel(&mut self, notches: f32) {
        self.state.wheel += notches;
    }
}

/// One gamepad's state for a frame, independent of gilrs: what
/// [`PcInput::merge_pad`] folds into [`InputState`] (and what tests build
/// without a device).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct PadReading {
    /// Held buttons: bit `p as u32` for each [`PadButton`] `p`.
    pub held: u32,
    /// Left stick, -1..=1 per axis, Y-up.
    pub left_stick: Vec2,
    /// Right stick, -1..=1 per axis, Y-up.
    pub right_stick: Vec2,
    /// Analog triggers, 0..=1: `x` = left (LT), `y` = right (RT).
    pub triggers: Vec2,
}

impl PadReading {
    /// `buttons` held and nothing else.
    pub fn of(buttons: impl IntoIterator<Item = PadButton>) -> PadReading {
        let mut r = PadReading::default();
        buttons.into_iter().for_each(|p| r.press(p));
        r
    }

    pub fn is_held(&self, p: PadButton) -> bool {
        self.held & (1 << p as u32) != 0
    }

    pub fn press(&mut self, p: PadButton) {
        self.held |= 1 << p as u32;
    }
}

/// A trigger's travel, 0..=1, from what gilrs reports: the trigger button's
/// analog value (SDL-mapped pads), its Z axis (raw pads, negative at rest
/// on some), whichever is larger. A trigger reported pressed with no
/// analog value (a digital trigger) reads 1.
pub fn trigger_value(pressed: bool, button_value: f32, z_axis: f32) -> f32 {
    let v = button_value.max(z_axis).clamp(0.0, 1.0);
    if pressed && v <= 0.0 { 1.0 } else { v }
}

/// A stick counts as "the pad was used" past this radius.
const PAD_DEADZONE: f32 = 0.25;

/// The stronger of two stick vectors (the keyboard's and a pad's, or two
/// pads'). Returns whether `pad` is past the deadzone.
fn fold_stick(into: &mut Vec2, pad: Vec2) -> bool {
    let len2 = |v: Vec2| v.x * v.x + v.y * v.y;
    if len2(pad) > len2(*into) {
        *into = pad;
    }
    len2(pad) > PAD_DEADZONE * PAD_DEADZONE
}

impl PcInput {
    /// Fold one gamepad into `state` with player 1's bindings, as
    /// [`Input::poll`] does for every pad on player 1: bound buttons are
    /// OR'ed in, the stronger stick wins (each of the two), triggers take
    /// the larger value. Sets [`InputState::pad`] when a button, a stick
    /// past the deadzone or a trigger past a quarter is used.
    pub fn merge_pad(&self, state: &mut InputState, pad: &PadReading) {
        self.merge_pad_with(&self.bindings[0], state, pad);
    }

    fn merge_pad_with(&self, bindings: &Bindings, state: &mut InputState, pad: &PadReading) {
        for (i, to) in BINDABLE.iter().enumerate() {
            for from in bindings.pad[i].iter().flatten() {
                if Some(*from) != self.held_after_bind && pad.is_held(*from) {
                    state.set(*to, true);
                    state.pad = true;
                }
            }
        }
        if fold_stick(&mut state.stick, pad.left_stick) {
            state.pad = true;
        }
        if fold_stick(&mut state.right_stick, pad.right_stick) {
            state.pad = true;
        }
        let t = Vec2::new(
            pad.triggers.x.clamp(0.0, 1.0),
            pad.triggers.y.clamp(0.0, 1.0),
        );
        if t.x > PAD_DEADZONE || t.y > PAD_DEADZONE {
            state.pad = true;
        }
        state.triggers = Vec2::new(state.triggers.x.max(t.x), state.triggers.y.max(t.y));
    }

    /// The bindings a device seated on `seat` plays with (player 1's when
    /// unseated, or for one player).
    fn seat_bindings(&self, seat: Option<u8>) -> &Bindings {
        match seat {
            Some(s) if self.seats.setup().max > 1 => self.bindings_for(s),
            _ => &self.bindings[0],
        }
    }
}

#[cfg(feature = "gamepad")]
impl PcInput {
    /// One gilrs pad as a [`PadReading`]. `tapped`: its buttons that went
    /// down since the last read, down in this one even if already let go.
    fn read_gilrs(pad: &gilrs::Gamepad<'_>, tapped: PadReading) -> PadReading {
        use gilrs::{Axis, Button as B};
        let mut r = tapped;
        for p in PadButton::ALL {
            if pad.is_pressed(p.to_gilrs()) {
                r.press(p);
            }
        }
        let value = |b: B| pad.button_data(b).map_or(0.0, |d| d.value());
        // gilrs sticks are Y-up, like InputState.
        r.left_stick = Vec2::new(pad.value(Axis::LeftStickX), pad.value(Axis::LeftStickY));
        r.right_stick = Vec2::new(pad.value(Axis::RightStickX), pad.value(Axis::RightStickY));
        r.triggers = Vec2::new(
            trigger_value(
                r.is_held(PadButton::LeftTrigger2),
                value(B::LeftTrigger2),
                pad.value(Axis::LeftZ),
            ),
            trigger_value(
                r.is_held(PadButton::RightTrigger2),
                value(B::RightTrigger2),
                pad.value(Axis::RightZ),
            ),
        );
        r
    }

    /// Read every connected gamepad ([`PcInput::feed_pads`]).
    fn read_pads(&mut self) {
        use gilrs::EventType;
        let mut pressed: Vec<(gilrs::GamepadId, PadButton)> = Vec::new();
        {
            let Some(g) = self.gilrs.as_mut() else { return };
            while let Some(ev) = g.next_event() {
                if let EventType::ButtonPressed(b, _) = ev.event
                    && let Some(p) = PadButton::from_gilrs(b)
                {
                    pressed.push((ev.id, p));
                }
            }
        }
        for (_, p) in &pressed {
            self.pad_pressed(*p);
        }
        let Some(g) = self.gilrs.as_ref() else { return };
        let fed: Vec<FedPad> = g
            .gamepads()
            .map(|(id, p)| FedPad {
                key: usize::from(id) as u32,
                reading: Self::read_gilrs(
                    &p,
                    PadReading::of(pressed.iter().filter(|(of, _)| *of == id).map(|(_, b)| *b)),
                ),
                family: Some(
                    PadIdent {
                        name: p.name().to_string(),
                        vendor: p.vendor_id(),
                        product: p.product_id(),
                    }
                    .family(),
                ),
            })
            .collect();
        let first = g.gamepads().next().map(|(_, p)| PadIdent {
            name: p.name().to_string(),
            vendor: p.vendor_id(),
            product: p.product_id(),
        });
        self.note_pad(first);
        // No pad on gilrs leaves what a test or the editor fed this frame.
        if !fed.is_empty() || self.pads_now.is_empty() {
            self.feed_pads(&fed);
        }
    }
}

impl Input for PcInput {
    fn poll(&mut self) -> InputState {
        self.poll_players().players[0]
    }

    /// The keyboard and every pad as devices, folded by seat (issue #67).
    /// With one player (the default) every device is player 0: the
    /// keyboard's state with each pad merged in, as before #67.
    fn poll_players(&mut self) -> PlayersInput {
        #[cfg(feature = "gamepad")]
        self.read_pads();
        self.seats.begin();
        // Each device is reported first to learn its seat (a new one is
        // seated then), then again with its input under that seat's
        // bindings.
        let kb_seat = self
            .seats
            .report(DeviceKind::Keyboard, 0, None, InputState::IDLE)
            .and_then(|id| self.seats.seat_of(id));
        let mut kb = self.keyboard_state(self.seat_bindings(kb_seat.or(Some(0))));
        let (buttons, place) = self.mouse.frame(self.pointer_place());
        kb.set_pointer_bits(kb.pointer_bits() | buttons);
        (kb.pointer, kb.pointer_screen) = place;
        // The screen's fingers are the keyboard-and-mouse device's.
        let finger = self.touches.frame_into(&mut kb, |at, _| at);
        if self.from_touch {
            kb.set_pointer_from_touch(finger);
            if self.touches.primary_cancelled() {
                kb.set_pointer_cancelled(true);
            }
        }
        self.seats.report(DeviceKind::Keyboard, 0, None, kb);
        let pads = core::mem::take(&mut self.pads_now);
        for p in &pads {
            let seat = self
                .seats
                .report(DeviceKind::Gamepad, p.key, p.family, InputState::IDLE)
                .and_then(|id| self.seats.seat_of(id));
            let mut state = InputState::IDLE;
            self.merge_pad_with(self.seat_bindings(seat), &mut state, &p.reading);
            self.seats
                .report(DeviceKind::Gamepad, p.key, p.family, state);
        }
        self.pads_now = pads;
        // The wheel is a per-frame delta and a cancelled press is told once;
        // everything else is held state.
        self.state.wheel = 0.0;
        self.state.set_pointer_cancelled(false);
        self.tapped.clear();
        *self.seats.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_map() {
        let mut input = PcInput::new();
        input.handle_key(KeyCode::KeyZ, true);
        input.handle_key(KeyCode::Enter, true);
        input.handle_key(KeyCode::ArrowLeft, true);
        let s = input.poll();
        assert!(s.is_down(Button::A));
        assert!(s.is_down(Button::Start));
        assert!(s.is_down(Button::DpadLeft));
        assert!(!s.is_down(Button::B));

        input.handle_key(KeyCode::KeyZ, false);
        assert!(!input.poll().is_down(Button::A));
    }

    #[test]
    fn wasd_builds_stick_vector() {
        let mut input = PcInput::new();
        input.handle_key(KeyCode::KeyD, true);
        input.handle_key(KeyCode::KeyW, true);
        assert_eq!(input.poll().stick, Vec2::new(1.0, 1.0));

        input.handle_key(KeyCode::KeyD, false);
        input.handle_key(KeyCode::KeyA, true);
        input.handle_key(KeyCode::KeyW, false);
        input.handle_key(KeyCode::KeyS, true);
        assert_eq!(input.poll().stick, Vec2::new(-1.0, -1.0));

        input.handle_key(KeyCode::KeyA, false);
        input.handle_key(KeyCode::KeyS, false);
        assert_eq!(input.poll().stick, Vec2::ZERO);
    }

    #[test]
    fn mouse_buttons_pointer_and_wheel() {
        let mut input = PcInput::new();
        input.handle_pointer(Some(Vec2::new(12.0, 34.0)));
        input.handle_mouse_button(MouseButton::Left, true);
        input.handle_mouse_button(MouseButton::Right, true);
        input.handle_wheel(1.0);
        input.handle_wheel(0.5);
        let s = input.poll();
        assert_eq!(s.pointer, Some(Vec2::new(12.0, 34.0)));
        assert!(s.pointer_down(PointerButton::Primary));
        assert!(s.pointer_down(PointerButton::Secondary));
        assert_eq!(s.wheel, 1.5);
        // The wheel resets per poll; buttons and position are held.
        let s = input.poll();
        assert_eq!(s.wheel, 0.0);
        assert!(s.pointer_down(PointerButton::Primary));
        input.handle_mouse_button(MouseButton::Left, false);
        input.handle_pointer(None);
        let s = input.poll();
        assert!(!s.pointer_down(PointerButton::Primary));
        assert_eq!(s.pointer, None);
    }

    /// Issue #291: move, press and release between two polls.
    #[test]
    fn a_click_shorter_than_a_poll_is_down_once_then_up() {
        const ALL: [(MouseButton, PointerButton); 3] = [
            (MouseButton::Left, PointerButton::Primary),
            (MouseButton::Right, PointerButton::Secondary),
            (MouseButton::Middle, PointerButton::Middle),
        ];
        let mut input = PcInput::new();
        let at = |x| Some(Vec2::new(x, 5.0));
        for (mouse, button) in ALL {
            input.handle_pointer_on(at(10.0), 1);
            input.handle_mouse_button(mouse, true);
            input.handle_mouse_button(mouse, false);
            // The hand moves on before the frame ends.
            input.handle_pointer(at(90.0));
            let s = input.poll();
            for (_, b) in ALL {
                assert_eq!(s.pointer_down(b), b == button, "{b:?}");
            }
            assert_eq!((s.pointer, s.pointer_screen), (at(10.0), 1));
            let up = input.poll();
            assert!(up.pointer_released(&s, button) && !up.pointer_cancelled());
            assert_eq!((up.pointer, up.pointer_screen), (at(10.0), 1));
            let after = input.poll();
            assert_eq!((after.pointer, after.pointer_screen), (at(90.0), 0));
            assert_eq!(after.pointer_bits(), 0);
        }
        // One that began and ended before a cursor left the window.
        input.handle_pointer(at(10.0));
        input.handle_mouse_button(MouseButton::Left, true);
        input.handle_mouse_button(MouseButton::Left, false);
        input.handle_pointer(None);
        assert_eq!(input.poll().pointer, at(10.0));
        assert_eq!(input.poll().pointer, at(10.0));
        assert_eq!(input.poll().pointer, None);
    }

    /// What `read_pads` feeds for a button pressed and let go between two
    /// reads. The tap that completes a rebind still presses nothing.
    /// (Without `poll`: a pad plugged into the machine would take its place.)
    #[test]
    fn a_pad_button_tapped_between_two_reads_is_held_once() {
        let mut input = PcInput::new();
        let read = |input: &mut PcInput, buttons: &[PadButton]| {
            let reading = PadReading::of(buttons.iter().copied());
            input.feed_pads(&[FedPad {
                key: 900,
                reading,
                family: None,
            }]);
            let mut s = InputState::IDLE;
            input.merge_pad(&mut s, &reading);
            s.button_bits()
        };
        input.capture = Some((0, Button::A, BindDevice::Gamepad));
        assert!(input.pad_pressed(PadButton::North));
        assert_eq!(read(&mut input, &[PadButton::North]), 0, "it binds");
        assert_eq!(read(&mut input, &[]), 0);
        assert!(!input.pad_pressed(PadButton::North));
        let down = read(&mut input, &[PadButton::North]);
        assert_ne!(down & (1 << Button::A as u32), 0);
        assert_eq!(read(&mut input, &[]), 0);
    }

    /// Issue #291: the focus lost with a click the game hasn't seen.
    #[test]
    fn a_lost_focus_cancels_a_click_nobody_saw() {
        let mut input = PcInput::new();
        input.handle_pointer(Some(Vec2::new(10.0, 5.0)));
        input.handle_mouse_button(MouseButton::Left, true);
        input.handle_mouse_button(MouseButton::Left, false);
        input.release_all();
        let s = input.poll();
        assert!(s.pointer_cancelled() && !s.pointer_down(PointerButton::Primary));
        for _ in 0..2 {
            assert_eq!(input.poll().pointer_bits(), 0);
        }
    }

    #[test]
    fn pc_keys_set_their_bits_too() {
        let mut input = PcInput::new();
        input.handle_key(KeyCode::Escape, true);
        input.handle_key(KeyCode::KeyW, true);
        input.handle_key(KeyCode::F3, true);
        input.handle_key(KeyCode::Numpad2, true);
        input.handle_key(KeyCode::Enter, true);
        let s = input.poll();
        assert!(s.key(Key::Escape) && s.key(Key::W) && s.key(Key::F3) && s.key(Key::Digit2));
        // Enter keeps its console button (Start) and gets its own bit.
        assert!(s.key(Key::Enter) && s.is_down(Button::Start));
        // W still drives the digital stick (console-style games).
        assert_eq!(s.stick, Vec2::new(0.0, 1.0));
        assert!(!s.pad);
        input.handle_key(KeyCode::Escape, false);
        assert!(!input.poll().key(Key::Escape));
    }

    /// gilrs' names and ids, as the glue copies them, to a family.
    #[test]
    fn pad_idents_detect_their_family() {
        let id = |name: &str, usb: Option<(u16, u16)>| PadIdent {
            name: name.into(),
            vendor: usb.map(|u| u.0),
            product: usb.map(|u| u.1),
        };
        let cases = [
            (
                id("Xbox 360 Controller", Some((0x045e, 0x028e))),
                PadFamily::Xbox,
            ),
            (
                id("Xbox Wireless Controller", Some((0x045e, 0x0b13))),
                PadFamily::Xbox,
            ),
            (
                id("DualSense Wireless Controller", Some((0x054c, 0x0ce6))),
                PadFamily::PlayStation,
            ),
            (
                id("PS4 Controller", Some((0x054c, 0x05c4))),
                PadFamily::PlayStation,
            ),
            (
                id("Wireless Controller", Some((0x054c, 0x09cc))),
                PadFamily::PlayStation,
            ),
            (
                id("Nintendo Switch Pro Controller", Some((0x057e, 0x2009))),
                PadFamily::Nintendo,
            ),
            (
                id("8BitDo SN30 Pro+", Some((0x2dc8, 0x6002))),
                PadFamily::EightBitDo,
            ),
            // XInput mode: Microsoft's ids win over the 8BitDo name.
            (id("8BitDo Pro 2", Some((0x045e, 0x028e))), PadFamily::Xbox),
            // No ids (some backends): the name decides.
            (
                id("Sony Interactive Entertainment Wireless Controller", None),
                PadFamily::PlayStation,
            ),
            (
                id("PowerA Xbox Series X Controller", Some((0x24c6, 0x581a))),
                PadFamily::Xbox,
            ),
            (
                id("Logitech Dual Action", Some((0x046d, 0xc216))),
                PadFamily::Generic,
            ),
            (id("USB Gamepad", None), PadFamily::Generic),
        ];
        for (ident, want) in cases {
            assert_eq!(ident.family(), want, "{ident:?}");
        }
        let mut input = PcInput::new();
        assert_eq!(input.gamepad_family(), None);
        input.note_pad(Some(id("Pro Controller", Some((0x057e, 0x2009)))));
        assert_eq!(input.gamepad_family(), Some(PadFamily::Nintendo));
        assert_eq!(input.gamepad_name().as_deref(), Some("Pro Controller"));
        input.note_pad(None);
        assert_eq!(input.gamepad_family(), None);
    }

    #[cfg(feature = "gamepad")]
    #[test]
    fn gilrs_buttons_map_one_to_one() {
        for (i, p) in PadButton::ALL.iter().enumerate() {
            assert_eq!(*p as usize, i, "PadButton::ALL is in discriminant order");
            assert_eq!(PadButton::from_gilrs(p.to_gilrs()), Some(*p));
        }
        assert_eq!(PadButton::from_gilrs(gilrs::Button::Unknown), None);
        // The issue's mapping: LT2/RT2 → L2/R2, thumbs → L3/R3.
        let b = Bindings::default();
        for (button, pad) in [
            (Button::L2, gilrs::Button::LeftTrigger2),
            (Button::R2, gilrs::Button::RightTrigger2),
            (Button::L3, gilrs::Button::LeftThumb),
            (Button::R3, gilrs::Button::RightThumb),
        ] {
            let p = PadButton::from_gilrs(pad).unwrap();
            assert_eq!(b.pad[Bindings::slot(button)], [Some(p), None]);
        }
    }

    #[test]
    fn pad_buttons_are_distinct_bits() {
        for (i, p) in PadButton::ALL.iter().enumerate() {
            assert_eq!(*p as usize, i);
            let mut r = PadReading::default();
            r.press(*p);
            assert_eq!(r.held, 1 << i);
            assert!(PadButton::ALL.iter().all(|o| r.is_held(*o) == (o == p)));
        }
    }

    #[test]
    fn opposite_keys_cancel() {
        let mut input = PcInput::new();
        input.handle_key(KeyCode::KeyA, true);
        input.handle_key(KeyCode::KeyD, true);
        assert_eq!(input.poll().stick.x, 0.0);
    }

    fn touch(input: &mut PcInput, phase: TouchPhase, id: u64, x: f64, y: f64) {
        let event = WindowEvent::Touch(Touch {
            device_id: winit::event::DeviceId::dummy(),
            phase,
            location: winit::dpi::PhysicalPosition::new(x, y),
            force: None,
            id,
        });
        // A 320x240 picture at the window's origin.
        assert!(input.handle_window_event_in(
            &event,
            |_, _| None,
            |x, y, _| {
                let position = Vec2::new(x as f32, y as f32);
                Some(TouchPoint {
                    position,
                    screen: 0,
                    inside: (0.0..320.0).contains(&position.x)
                        && (0.0..240.0).contains(&position.y),
                })
            }
        ));
    }

    fn fingers(s: &InputState) -> Vec<(u32, trino_core::TouchPhase)> {
        s.touches().iter().map(|t| (t.id, t.phase)).collect()
    }

    use trino_core::{PointerSource, TouchPhase as Phase};

    #[test]
    fn a_tap_between_two_polls_begins_then_ends() {
        let mut input = PcInput::new();
        assert!(!input.has_touch());
        touch(&mut input, TouchPhase::Started, 0, 5.0, 6.0);
        touch(&mut input, TouchPhase::Ended, 0, 5.0, 6.0);
        let s = input.poll();
        assert!(input.has_touch());
        assert_eq!(fingers(&s), [(1, Phase::Began)]);
        assert!(s.pointer_down(PointerButton::Primary));
        assert_eq!(s.pointer, Some(Vec2::new(5.0, 6.0)));
        let next = input.poll();
        assert_eq!(fingers(&next), [(1, Phase::Ended)]);
        assert!(next.pointer_released(&s, PointerButton::Primary));
        assert_eq!(next.pointer_source(), PointerSource::Touch);
        assert!(fingers(&input.poll()).is_empty());
        // The system reuses its name; the engine doesn't.
        touch(&mut input, TouchPhase::Started, 0, 5.0, 6.0);
        assert_eq!(fingers(&input.poll()), [(2, Phase::Began)]);
    }

    #[test]
    fn a_sixth_finger_takes_nobodys_place() {
        let mut input = PcInput::new();
        for id in 0..6 {
            touch(&mut input, TouchPhase::Started, id, id as f64, 0.0);
        }
        let s = input.poll();
        assert_eq!(s.touches().len(), 5);
        assert_eq!(s.touches()[4].position.x, 4.0);
        touch(&mut input, TouchPhase::Ended, 0, 0.0, 0.0);
        touch(&mut input, TouchPhase::Moved, 5, 50.0, 0.0);
        input.poll();
        let ids: Vec<u32> = input.poll().touches().iter().map(|t| t.id).collect();
        assert_eq!(ids, [2, 3, 4, 5]);
    }

    #[test]
    fn a_cancel_a_hidden_window_and_a_new_size_end_the_fingers() {
        let mut input = PcInput::new();
        input.window_resized(320, 240);
        touch(&mut input, TouchPhase::Started, 0, 5.0, 5.0);
        input.poll();
        touch(&mut input, TouchPhase::Cancelled, 0, 5.0, 5.0);
        let s = input.poll();
        assert_eq!(fingers(&s), [(1, Phase::Cancelled)]);
        assert!(!s.pointer_down(PointerButton::Primary));

        touch(&mut input, TouchPhase::Started, 0, 5.0, 5.0);
        input.poll();
        // The same size again is not a change (Wayland sends those).
        input.window_resized(320, 240);
        assert_eq!(fingers(&input.poll()), [(2, Phase::Stationary)]);
        input.window_resized(240, 320);
        assert_eq!(fingers(&input.poll()), [(2, Phase::Cancelled)]);

        touch(&mut input, TouchPhase::Started, 0, 5.0, 5.0);
        input.poll();
        let hidden = WindowEvent::Occluded(true);
        input.handle_window_event_in(&hidden, |_, _| None, |_, _, _| None);
        assert_eq!(fingers(&input.poll()), [(3, Phase::Cancelled)]);
        // Its late release changes nothing.
        touch(&mut input, TouchPhase::Ended, 0, 5.0, 5.0);
        assert!(fingers(&input.poll()).is_empty());
    }

    #[test]
    fn the_mouse_takes_the_pointer_back() {
        let mut input = PcInput::new();
        touch(&mut input, TouchPhase::Started, 0, 500.0, 5.0);
        let s = input.poll();
        // In the bars: a finger with a position outside, no pointer.
        assert_eq!(s.pointer, None);
        assert_eq!(s.touches()[0].position, Vec2::new(500.0, 5.0));
        touch(&mut input, TouchPhase::Ended, 0, 500.0, 5.0);
        input.poll();
        // The mouse leaving the window is not using it.
        input.handle_pointer(None);
        assert_eq!(input.poll().pointer_source(), PointerSource::Touch);
        input.handle_pointer(Some(Vec2::new(1.0, 2.0)));
        let s = input.poll();
        assert_eq!(s.pointer_source(), PointerSource::Mouse);
        assert_eq!(s.pointer, Some(Vec2::new(1.0, 2.0)));
        assert!(!s.pointer_down(PointerButton::Primary));
    }

    /// Issue #199: a window that loses the focus gets no releases.
    #[test]
    fn losing_the_focus_lets_go_of_everything_but_the_pad() {
        let mut input = PcInput::new();
        let send = |input: &mut PcInput, event: WindowEvent| {
            input.handle_window_event_in(&event, |_, _| None, |_, _, _| None);
        };
        assert!(input.take_focused());
        input.handle_key(KeyCode::KeyZ, true);
        input.handle_key(KeyCode::KeyD, true);
        input.handle_mouse_button(MouseButton::Right, true);
        touch(&mut input, TouchPhase::Started, 0, 5.0, 5.0);
        let held = input.poll();
        assert!(held.is_down(Button::A) && held.stick.x == 1.0);
        send(&mut input, WindowEvent::Focused(false));
        assert!(!input.take_focused());
        assert!(!input.take_focused(), "false until the focus is back");
        let s = input.poll();
        assert_eq!(s.button_bits(), 0);
        assert_eq!(s.stick, Vec2::ZERO);
        assert_eq!(s.keys, trino_core::KeySet::default());
        assert!(!s.pointer_down(PointerButton::Secondary));
        assert!(s.pointer_cancelled(), "the held button did not click");
        assert_eq!(fingers(&s), [(1, Phase::Cancelled)]);
        send(&mut input, WindowEvent::Focused(true));
        assert!(input.take_focused());
        let s = input.poll();
        assert_eq!(s.button_bits(), 0, "nothing comes back");
        assert_eq!(s.pointer_bits(), 0, "told once");
    }

    /// Issue #199: a focus that leaves and returns between two frames (or
    /// before the first) still reaches the game.
    #[test]
    fn a_focus_lost_between_two_frames_is_told_once() {
        let mut input = PcInput::new();
        let send = |input: &mut PcInput, focused: bool| {
            let event = WindowEvent::Focused(focused);
            input.handle_window_event_in(&event, |_, _| None, |_, _, _| None);
        };
        // Before the first frame.
        send(&mut input, false);
        send(&mut input, true);
        assert!(!input.take_focused());
        assert!(input.take_focused(), "once");
        // Between two frames, with nothing held: no click to cancel.
        send(&mut input, false);
        send(&mut input, true);
        assert!(!input.poll().pointer_cancelled());
        assert!(!input.take_focused());
        assert!(input.take_focused());
    }

    /// Issue #221 (B3): when locked, `DeviceEvent::MouseMotion` moves the
    /// virtual pointer in the exact same physical-pixel units as `CursorMoved`,
    /// without double-counting when the OS emits both events.
    #[test]
    fn locked_mouse_motion_matches_cursor_moved_units_without_double_counting() {
        // 2× upscale: 640×480 window showing a 320×240 picture.
        let map = |x: f64, y: f64| Some((Vec2::new((x / 2.0) as f32, (y / 2.0) as f32), 0));
        let cursor_moved = |x: f64, y: f64| WindowEvent::CursorMoved {
            device_id: winit::event::DeviceId::dummy(),
            position: winit::dpi::PhysicalPosition::new(x, y),
        };

        let mut input = PcInput::new();
        input.window_resized(640, 480);

        // Unlocked: CursorMoved moves pointer; MouseMotion is ignored so
        // motion is never double-counted.
        input.handle_window_event_in(&cursor_moved(100.0, 80.0), map, |_, _, _| None);
        assert!(!input.handle_mouse_motion_in(40.0, -20.0, map));
        assert_eq!(input.poll().pointer, Some(Vec2::new(50.0, 40.0)));

        // Move unlocked by (+20, -10) physical px → (+10, -5) game px.
        input.handle_window_event_in(&cursor_moved(120.0, 70.0), map, |_, _, _| None);
        let unlocked_after = input.poll().pointer.unwrap();
        assert_eq!(unlocked_after, Vec2::new(60.0, 35.0));

        // Lock cursor at (120, 70): MouseMotion by (+20, -10) must advance by
        // the exact same (+10, -5) game px, and simultaneous CursorMoved must
        // be ignored (no double-counting).
        input.set_cursor_locked(true);
        assert!(input.handle_mouse_motion_in(20.0, -10.0, map));
        input.handle_window_event_in(&cursor_moved(140.0, 60.0), map, |_, _, _| None);
        input.handle_window_event_in(&cursor_moved(0.0, 0.0), map, |_, _, _| None);
        assert_eq!(input.poll().pointer, Some(Vec2::new(70.0, 30.0)));

        // Virtual pointer clamps to window bounds [0..w-1, 0..h-1].
        assert!(input.handle_mouse_motion_in(10_000.0, -10_000.0, map));
        assert_eq!(input.poll().pointer, Some(Vec2::new(639.0 / 2.0, 0.0)));

        // Losing focus releases locked mode immediately so CursorMoved works again.
        input.handle_window_event_in(&WindowEvent::Focused(false), map, |_, _, _| None);
        assert!(!input.is_cursor_locked());
        assert!(!input.handle_mouse_motion_in(10.0, 10.0, map));
        input.handle_window_event_in(&cursor_moved(200.0, 100.0), map, |_, _, _| None);
        assert_eq!(input.poll().pointer, Some(Vec2::new(100.0, 50.0)));
    }

    /// Issue #221 (N4a): unlocking restores `InputState::pointer` to the real
    /// OS cursor position so an immediate click without moving the mouse hits
    /// the right menu button instead of the virtual pointer's last edge.
    #[test]
    fn unlock_restores_real_os_pointer_position_before_next_move() {
        let map = |x: f64, y: f64| Some((Vec2::new((x / 2.0) as f32, (y / 2.0) as f32), 0));
        let cursor_moved = |x: f64, y: f64| WindowEvent::CursorMoved {
            device_id: winit::event::DeviceId::dummy(),
            position: winit::dpi::PhysicalPosition::new(x, y),
        };

        let mut input = PcInput::new();
        input.window_resized(640, 480);

        // Real OS cursor rests at (100, 80) -> (50, 40) game px.
        input.handle_window_event_in(&cursor_moved(100.0, 80.0), map, |_, _, _| None);
        assert_eq!(input.poll().pointer, Some(Vec2::new(50.0, 40.0)));

        // Lock cursor and push virtual pointer to the right edge.
        input.set_cursor_locked(true);
        assert!(input.handle_mouse_motion_in(10_000.0, 10.0, map));
        assert_eq!(input.poll().pointer, Some(Vec2::new(639.0 / 2.0, 45.0)));

        // Unlock and click immediately without moving the mouse: pointer must
        // be back at the real OS position (50, 40), not (639/2, 45).
        input.set_cursor_locked(false);
        input.handle_mouse_button(MouseButton::Left, true);
        let s = input.poll();
        assert_eq!(s.pointer, Some(Vec2::new(50.0, 40.0)));
        assert!(s.pointer_down(PointerButton::Primary));
    }
}
