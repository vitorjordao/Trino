//! [`trino_core::Input`] from browser events: keyboard (`KeyboardEvent.code`,
//! the PC's bindings — [`crate::keys`]), mouse with Pointer Lock, touch,
//! and gamepads polled once a frame (the Gamepad API has no events for
//! buttons).
//!
//! Positions arrive in CSS pixels relative to the canvas; the runtime turns
//! them into the canvas's device pixels and the renderer into game pixels
//! (`PcRenderer::window_to_pointer`, the same letterboxed integer upscale
//! the PC window uses). Under Pointer Lock the cursor is hidden and the
//! mouse moves a virtual pointer by its deltas, clamped to the canvas.
//!
//! **Fingers** (`TouchEvent`, issue #199) are [`InputState::touches`]; the
//! oldest one down is also the pointer and holds `Primary`, with
//! [`InputState::pointer_source`] saying so, until the mouse moves or
//! clicks again. `blur`, a hidden page, a rotated screen and a canvas that
//! changes size cancel them.
//!
//! **Focus**: the page's `blur`, or being hidden, lets go of every key,
//! mouse button and finger ([`WebInput::focused`] is then `false`).

use std::cell::RefCell;
use std::rc::Rc;

use trino_core::{
    Button, DeviceKind, GamepadStatus, Input, InputState, PadFamily, PlayersInput, PointerButton,
    PointerLatch, Rumble, RumbleSupport, Seats, TouchPoint, TouchTracker, Vec2,
};

use crate::platform::KeyRequest;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{HtmlCanvasElement, KeyboardEvent, MouseEvent, TouchEvent, WheelEvent};

use crate::keys::{Keyboard, PadReading, is_game_key, merge_pad};

/// What the event handlers write and [`WebInput::poll`] reads.
#[derive(Default)]
pub(crate) struct Shared {
    keyboard: Keyboard,
    /// The pointer in the canvas's device pixels, `None` off the canvas.
    pub(crate) pointer_px: Option<(f64, f64)>,
    /// The mouse's buttons, a click shorter than a frame included (issue
    /// #291); each place is a `pointer_px`.
    mouse: PointerLatch<Option<(f64, f64)>>,
    /// A held button was let go of by the page, not the player: no click.
    cancelled_press: bool,
    wheel: f32,
    /// The fingers, in the canvas's device pixels.
    touches: TouchTracker<Vec2>,
    /// The pointer and its button were last moved by a finger.
    from_touch: bool,
    /// The page lost the keyboard: its window's `blur`, or hidden.
    unfocused: bool,
    /// It was lost and the game hasn't been told yet (no frame runs while
    /// the page is hidden, and the focus is often back before the next).
    focus_lost: bool,
    /// Pending `pointerlockchange` states (`true` = locked to canvas,
    /// `false` = unlocked) since the last frame (issue #221).
    pointer_lock_events: Vec<bool>,
    /// A `pointerlockerror` or rejected `requestPointerLock()` promise since
    /// the last frame (issue #221).
    pointer_lock_denied: bool,
    /// A gesture happened (the runtime resumes audio on it).
    pub(crate) gesture: bool,
    /// A gesture happened since the last cursor sync (retries a denied
    /// `Locked` request on the next click or key, issue #221).
    cursor_gesture: bool,
    /// The page clock (µs) at the last gesture: what `open_url`'s freshness
    /// rule reads ([`crate::gesture`]).
    pub(crate) gesture_at_us: Option<u64>,
    /// The canvas's device-pixel size (Pointer Lock's virtual cursor stays
    /// inside it) and its device-pixel ratio.
    pub(crate) canvas_px: (f64, f64),
    pub(crate) dpr: f64,
}

impl Shared {
    /// Let go of every key and mouse button and cancel every finger: their
    /// releases go elsewhere.
    fn release_all(&mut self) {
        self.keyboard.release_all();
        self.cancelled_press |= self.mouse.cancel();
        self.touches.cancel_all();
    }

    fn lose_focus(&mut self) {
        self.unfocused = true;
        self.focus_lost = true;
    }

    /// A click, key or tap just happened.
    fn mark_gesture(&mut self) {
        self.gesture = true;
        self.cursor_gesture = true;
        self.gesture_at_us = page_micros();
    }
}

/// The page clock in microseconds (`performance.now()`), the one
/// `Platform::now_micros` reads.
fn page_micros() -> Option<u64> {
    let ms = web_sys::window()?.performance()?.now();
    Some((ms * 1000.0) as u64)
}

pub struct WebInput {
    pub(crate) shared: Rc<RefCell<Shared>>,
    /// This frame's pointer in game pixels and its buttons
    /// ([`WebInput::frame_pointer`]).
    pointer: Option<(Vec2, u8)>,
    buttons: u8,
    /// This frame's fingers in game pixels, and the one that is the pointer
    /// ([`WebInput::frame_touches`]).
    fingers: InputState,
    finger: Option<TouchPoint>,
    /// This frame cancelled the finger that was the pointer.
    finger_cancelled: bool,
    pad_status: GamepadStatus,
    pad_name: Option<String>,
    pad_family: Option<PadFamily>,
    /// The keyboard and each pad as devices with seats (issue #67).
    pub(crate) seats: Seats,
    /// Reusable rejection handler for Promise-returning `requestPointerLock()`
    /// calls so denials are never unhandled rejections (issue #221).
    on_lock_reject: Closure<dyn FnMut(JsValue)>,
    _listeners: Vec<Listener>,
}

/// An event listener kept alive for the page's life.
struct Listener {
    _closure: Box<dyn std::any::Any>,
}

/// Restore a canvas's cursor to visible and release Pointer Lock if held.
pub(crate) fn restore_canvas_cursor(canvas: &HtmlCanvasElement) {
    if locked_to(canvas)
        && let Some(d) = web_sys::window().and_then(|w| w.document())
    {
        d.exit_pointer_lock();
    }
    let _ = canvas.style().set_property("cursor", "");
}

/// Is the pointer locked to `canvas`?
pub(crate) fn locked_to(canvas: &HtmlCanvasElement) -> bool {
    let target: &JsValue = canvas.as_ref();
    web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.pointer_lock_element())
        .is_some_and(|el| AsRef::<JsValue>::as_ref(&el) == target)
}

fn listen<E: JsCast + wasm_bindgen::convert::FromWasmAbi + 'static>(
    target: &web_sys::EventTarget,
    event: &str,
    passive: bool,
    f: impl FnMut(E) + 'static,
) -> Listener {
    let closure = Closure::<dyn FnMut(E)>::new(f);
    let opts = web_sys::AddEventListenerOptions::new();
    opts.set_passive(passive);
    let _ = target.add_event_listener_with_callback_and_add_event_listener_options(
        event,
        closure.as_ref().unchecked_ref(),
        &opts,
    );
    Listener {
        _closure: Box::new(closure),
    }
}

impl WebInput {
    /// Listen on `canvas` (pointer, touch, wheel) and the window (keys, so
    /// they work without clicking the canvas first; focus loss).
    pub fn attach(canvas: &HtmlCanvasElement) -> Self {
        let shared = Rc::new(RefCell::new(Shared {
            dpr: 1.0,
            ..Shared::default()
        }));
        let window: web_sys::EventTarget = web_sys::window().expect("a window").into();
        let canvas_t: &web_sys::EventTarget = canvas.as_ref();
        let mut listeners = Vec::new();

        let s = shared.clone();
        listeners.push(listen(
            &window,
            "keydown",
            false,
            move |e: KeyboardEvent| {
                let code = e.code();
                // Ctrl/Cmd shortcuts (reload, devtools, copy) stay the browser's.
                if is_game_key(&code) && !e.ctrl_key() && !e.meta_key() {
                    e.prevent_default();
                }
                let mut s = s.borrow_mut();
                s.mark_gesture();
                if !e.repeat() {
                    s.keyboard.key(&code, true);
                }
            },
        ));
        let s = shared.clone();
        listeners.push(listen(&window, "keyup", false, move |e: KeyboardEvent| {
            if is_game_key(&e.code()) {
                e.prevent_default();
            }
            s.borrow_mut().keyboard.key(&e.code(), false);
        }));
        // Any click on the page (the audio banner, the toolbar) is a
        // gesture that may unlock audio.
        let s = shared.clone();
        listeners.push(listen(
            &window,
            "pointerdown",
            true,
            move |_: web_sys::PointerEvent| {
                s.borrow_mut().mark_gesture();
            },
        ));
        // `blur` and `focus` don't bubble, and these listeners don't capture:
        // they hear the window's own, not an element's.
        let s = shared.clone();
        let c = canvas.clone();
        listeners.push(listen(
            &window,
            "blur",
            true,
            move |_: web_sys::FocusEvent| {
                let mut s = s.borrow_mut();
                s.release_all();
                s.lose_focus();
                restore_canvas_cursor(&c);
            },
        ));
        let s = shared.clone();
        listeners.push(listen(
            &window,
            "focus",
            true,
            move |_: web_sys::FocusEvent| s.borrow_mut().unfocused = false,
        ));
        // A hidden page gets no releases, and a turned screen moves the
        // picture under the fingers.
        if let Some(document) = web_sys::window().and_then(|w| w.document()) {
            shared.borrow_mut().unfocused = !document.has_focus().unwrap_or(true);
            // Firefox in an iframe gets the focus back on the document alone.
            let s = shared.clone();
            listeners.push(listen(
                document.as_ref(),
                "focus",
                true,
                move |_: web_sys::FocusEvent| s.borrow_mut().unfocused = false,
            ));
            let s = shared.clone();
            let c = canvas.clone();
            let d = document.clone();
            listeners.push(listen(
                document.as_ref(),
                "pointerlockchange",
                true,
                move |_: web_sys::Event| {
                    let locked = locked_to(&c);
                    let mut s = s.borrow_mut();
                    // If focus was lost while a lock request was in flight,
                    // release it immediately even while rAF is paused (B4).
                    if locked && s.unfocused {
                        d.exit_pointer_lock();
                    }
                    // Do NOT clear `canvas.style.cursor` here: `HostedCursor`
                    // decides visibility on `pointerlockchange` so `Locked` ->
                    // `Hidden` keeps `cursor: none` (B1).
                    if s.pointer_lock_events.len() < 16 {
                        s.pointer_lock_events.push(locked);
                    }
                },
            ));
            let s = shared.clone();
            listeners.push(listen(
                document.as_ref(),
                "pointerlockerror",
                true,
                move |_: web_sys::Event| {
                    s.borrow_mut().pointer_lock_denied = true;
                },
            ));
            let s = shared.clone();
            let d = document.clone();
            let c = canvas.clone();
            listeners.push(listen(
                &document.into(),
                "visibilitychange",
                true,
                move |_: web_sys::Event| {
                    let mut s = s.borrow_mut();
                    if d.visibility_state() == web_sys::VisibilityState::Hidden {
                        s.release_all();
                        s.lose_focus();
                        restore_canvas_cursor(&c);
                    } else {
                        s.unfocused = !d.has_focus().unwrap_or(true);
                    }
                },
            ));
        }
        let s = shared.clone();
        listeners.push(listen(
            &window,
            "orientationchange",
            true,
            move |_: web_sys::Event| s.borrow_mut().touches.cancel_all(),
        ));

        let s = shared.clone();
        let c = canvas.clone();
        listeners.push(listen(canvas_t, "mousemove", true, move |e: MouseEvent| {
            let mut s = s.borrow_mut();
            let locked = locked_to(&c);
            if locked {
                // A virtual cursor moved by the deltas, inside the canvas.
                let (x, y) = s
                    .pointer_px
                    .unwrap_or((s.canvas_px.0 / 2.0, s.canvas_px.1 / 2.0));
                let dpr = s.dpr;
                s.pointer_px = Some((
                    (x + e.movement_x() as f64 * dpr).clamp(0.0, s.canvas_px.0 - 1.0),
                    (y + e.movement_y() as f64 * dpr).clamp(0.0, s.canvas_px.1 - 1.0),
                ));
            } else {
                s.pointer_px = Some((e.offset_x() as f64 * s.dpr, e.offset_y() as f64 * s.dpr));
            }
            s.from_touch = false;
        }));
        let s = shared.clone();
        let c = canvas.clone();
        listeners.push(listen(
            canvas_t,
            "mouseleave",
            true,
            move |_: MouseEvent| {
                let locked = locked_to(&c);
                if !locked {
                    s.borrow_mut().pointer_px = None;
                }
            },
        ));
        for (event, down) in [("mousedown", true), ("mouseup", false)] {
            let s = shared.clone();
            let c = canvas.clone();
            listeners.push(listen(canvas_t, event, false, move |e: MouseEvent| {
                if down {
                    // Keys go to the game after a click on it.
                    let _ = c.focus();
                }
                let mut s = s.borrow_mut();
                s.mark_gesture();
                if let Some(button) = match e.button() {
                    0 => Some(PointerButton::Primary),
                    2 => Some(PointerButton::Secondary),
                    1 => Some(PointerButton::Middle),
                    _ => None,
                } {
                    let at = s.pointer_px;
                    s.mouse.button(button, down, at);
                    s.from_touch = false;
                }
            }));
        }
        listeners.push(listen(canvas_t, "contextmenu", false, |e: MouseEvent| {
            // The right button is a game button.
            e.prevent_default();
        }));
        let s = shared.clone();
        listeners.push(listen(canvas_t, "wheel", false, move |e: WheelEvent| {
            e.prevent_default();
            // Lines are notches; pixels (touchpads) ~40 a notch; pages 3.
            let notches = match e.delta_mode() {
                WheelEvent::DOM_DELTA_LINE => -e.delta_y(),
                WheelEvent::DOM_DELTA_PAGE => -e.delta_y() * 3.0,
                _ => -e.delta_y() / 40.0,
            };
            s.borrow_mut().wheel += notches as f32;
        }));

        // Touch (every finger, issue #199). Not passive: preventDefault
        // stops the page from scrolling or zooming under the game, and the
        // browser from sending mouse events for the same finger.
        for event in ["touchstart", "touchmove", "touchend", "touchcancel"] {
            let s = shared.clone();
            let c = canvas.clone();
            listeners.push(listen(canvas_t, event, false, move |e: TouchEvent| {
                e.prevent_default();
                // The prevented tap would have focused the game's frame.
                // Before the borrow: `focus` events arrive inside the call.
                if event == "touchstart" {
                    let _ = c.focus();
                }
                let mut s = s.borrow_mut();
                s.mark_gesture();
                s.from_touch = true;
                let rect = c.get_bounding_client_rect();
                let changed = e.changed_touches();
                for i in 0..changed.length() {
                    let Some(t) = changed.get(i) else {
                        continue;
                    };
                    let key = t.identifier() as u64;
                    let at = Vec2::new(
                        ((t.client_x() as f64 - rect.left()) * s.dpr) as f32,
                        ((t.client_y() as f64 - rect.top()) * s.dpr) as f32,
                    );
                    match event {
                        "touchstart" => s.touches.down(key, at),
                        "touchmove" => s.touches.moved(key, at),
                        "touchend" => s.touches.up(key, at),
                        _ => s.touches.cancel(key),
                    }
                }
                // A finger the browser no longer lists is gone, whether or
                // not its release reached us.
                let all = e.touches();
                s.touches.retain(|key| {
                    (0..all.length())
                        .filter_map(|i| all.get(i))
                        .any(|t| t.identifier() as u64 == key)
                });
            }));
        }

        let s = shared.clone();
        let on_lock_reject = Closure::<dyn FnMut(JsValue)>::new(move |_: JsValue| {
            s.borrow_mut().pointer_lock_denied = true;
        });

        WebInput {
            shared,
            pointer: None,
            buttons: 0,
            fingers: InputState::IDLE,
            finger: None,
            finger_cancelled: false,
            pad_status: GamepadStatus::Disconnected,
            pad_name: None,
            pad_family: None,
            seats: Seats::new(),
            on_lock_reject,
            _listeners: listeners,
        }
    }

    /// Take this frame's mouse, `map` turning the canvas's device pixels into
    /// the game's. Once a frame, before [`Input::poll_players`].
    pub(crate) fn frame_pointer(&mut self, map: impl FnOnce(f64, f64) -> Option<(Vec2, u8)>) {
        let mut s = self.shared.borrow_mut();
        let now = s.pointer_px;
        let (buttons, px) = s.mouse.frame(now);
        self.buttons = buttons;
        self.pointer = px.and_then(|(x, y)| map(x, y));
    }

    /// Take this frame's fingers, `map` turning the canvas's device pixels
    /// into the game's (`(x, y, screen)`, the screen being the one the
    /// finger landed on). Once a frame, before [`Input::poll_players`].
    pub(crate) fn frame_touches(
        &mut self,
        mut map: impl FnMut(Vec2, Option<u8>) -> Option<TouchPoint>,
    ) {
        self.fingers = InputState::IDLE;
        let touches = &mut self.shared.borrow_mut().touches;
        self.finger = touches.frame_into(&mut self.fingers, |at, screen| {
            let p = map(at, *screen).unwrap_or_default();
            *screen = Some(p.screen);
            p
        });
        self.finger_cancelled = touches.primary_cancelled();
    }

    /// Every finger down ends as cancelled.
    pub(crate) fn cancel_touches(&mut self) {
        self.shared.borrow_mut().touches.cancel_all();
    }

    /// Has a finger landed on the canvas since the start?
    pub fn has_touch(&self) -> bool {
        self.shared.borrow().touches.seen()
    }

    /// Once a frame, for the game (`Platform::focused`): does the page have
    /// the keyboard? A loss since the last call reads `false` once, even if
    /// the focus is already back.
    pub fn take_focused(&mut self) -> bool {
        let mut s = self.shared.borrow_mut();
        !std::mem::take(&mut s.focus_lost) && !s.unfocused
    }

    /// Did a click, key or touch happen since the last call?
    pub fn take_gesture(&mut self) -> bool {
        std::mem::take(&mut self.shared.borrow_mut().gesture)
    }

    /// Pending `pointerlockchange` states (`true` = locked to canvas,
    /// `false` = unlocked) since the last call.
    pub fn take_pointer_lock_events(&mut self) -> Vec<bool> {
        std::mem::take(&mut self.shared.borrow_mut().pointer_lock_events)
    }

    /// Did the browser refuse Pointer Lock (`pointerlockerror` or rejected
    /// promise) since the last call?
    pub fn take_pointer_lock_denied(&mut self) -> bool {
        std::mem::take(&mut self.shared.borrow_mut().pointer_lock_denied)
    }

    /// Did a user click, key press or touch happen since the last cursor sync?
    pub fn take_cursor_gesture(&mut self) -> bool {
        std::mem::take(&mut self.shared.borrow_mut().cursor_gesture)
    }

    /// Request Pointer Lock on `canvas`, attaching the reusable rejection
    /// handler when the browser returns a Promise so denied requests (e.g.
    /// without a user gesture) are never unhandled and feed `on_lock_denied`.
    pub(crate) fn request_pointer_lock(&self, canvas: &HtmlCanvasElement) {
        let Ok(func) = js_sys::Reflect::get(canvas, &"requestPointerLock".into()) else {
            self.shared.borrow_mut().pointer_lock_denied = true;
            return;
        };
        let Ok(func) = func.dyn_into::<js_sys::Function>() else {
            self.shared.borrow_mut().pointer_lock_denied = true;
            return;
        };
        match func.call0(canvas) {
            Ok(val) => {
                if let Ok(promise) = val.dyn_into::<js_sys::Promise>() {
                    let _ = promise.catch(&self.on_lock_reject);
                }
            }
            Err(_) => {
                self.shared.borrow_mut().pointer_lock_denied = true;
            }
        }
    }

    /// The gamepads: none seen yet, or connected.
    pub fn gamepad_status(&self) -> GamepadStatus {
        self.pad_status
    }

    pub fn gamepad_name(&self) -> Option<String> {
        self.pad_name.clone()
    }

    /// The first connected pad's family, from its `Gamepad.id`
    /// ([`crate::keys::pad_family`]).
    pub fn gamepad_family(&self) -> Option<PadFamily> {
        self.pad_family
    }

    /// Every connected pad in the standard mapping, with its
    /// `Gamepad.index` and family.
    fn read_pads(&mut self) -> Vec<(u32, PadFamily, PadReading)> {
        let Some(nav) = web_sys::window().map(|w| w.navigator()) else {
            return Vec::new();
        };
        let Ok(list) = nav.get_gamepads() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        self.pad_name = None;
        self.pad_family = None;
        for pad in list.iter() {
            let Ok(pad) = pad.dyn_into::<web_sys::Gamepad>() else {
                continue;
            };
            if !pad.connected() {
                continue;
            }
            let id = pad.id();
            let family = crate::keys::pad_family(&id);
            if self.pad_name.is_none() {
                self.pad_family = Some(family);
                self.pad_name = Some(id);
            }
            let buttons = pad
                .buttons()
                .iter()
                .map(|b| {
                    b.dyn_into::<web_sys::GamepadButton>()
                        .map_or((false, 0.0), |b| (b.pressed(), b.value() as f32))
                })
                .collect();
            let axes = pad
                .axes()
                .iter()
                .map(|a| a.as_f64().unwrap_or(0.0) as f32)
                .collect();
            out.push((pad.index(), family, PadReading { buttons, axes }));
        }
        self.pad_status = if out.is_empty() {
            GamepadStatus::Disconnected
        } else {
            GamepadStatus::Connected
        };
        out
    }
}

/// Rumble and key bindings (Bongo-Kart #180, #183).
impl WebInput {
    /// Apply a rebind the game asked for to the keyboard.
    pub(crate) fn apply_key_request(&mut self, r: KeyRequest) {
        let mut s = self.shared.borrow_mut();
        match r {
            KeyRequest::Capture(b) => s.keyboard.capture(Some(b)),
            KeyRequest::Bind(b, code) => {
                s.keyboard.bind(b, code);
            }
            KeyRequest::Cancel => s.keyboard.capture(None),
            KeyRequest::Reset => s.keyboard.reset(),
        }
    }

    /// The keyboard's labels and the button a rebind waits for.
    pub(crate) fn key_bindings(&self) -> ([Option<&'static str>; 16], Option<Button>) {
        let s = self.shared.borrow();
        (s.keyboard.bindings.labels(), s.keyboard.capturing())
    }

    /// The bindings as text when they changed since the last call.
    pub(crate) fn take_bindings_change(&mut self) -> Option<String> {
        let mut s = self.shared.borrow_mut();
        s.keyboard
            .take_changed()
            .then(|| s.keyboard.bindings.to_text())
    }

    /// Bindings stored by an earlier visit.
    pub(crate) fn load_bindings(&mut self, text: &str) {
        self.shared.borrow_mut().keyboard.bindings = crate::keys::WebBindings::from_text(text);
    }

    /// The connected pads seated at `player` (`Gamepad.index` is the
    /// device's slot).
    fn player_pads(&self, player: u8) -> Vec<web_sys::Gamepad> {
        let Some(list) = web_sys::window().and_then(|w| w.navigator().get_gamepads().ok()) else {
            return Vec::new();
        };
        list.iter()
            .filter_map(|p| p.dyn_into::<web_sys::Gamepad>().ok())
            .filter(|p| p.connected())
            .filter(|p| {
                self.seats.devices().iter().any(|d| {
                    d.kind == DeviceKind::Gamepad
                        && d.slot as u32 == p.index()
                        && d.seat.unwrap_or(0) == player
                })
            })
            .collect()
    }

    /// Whether player `player` has a pad with a `vibrationActuator` (Chrome,
    /// Edge, Safari; Firefox has none in the standard API).
    pub(crate) fn rumble_support(&self, player: u8) -> RumbleSupport {
        let has_api = web_sys::window().is_some_and(|w| {
            js_sys::Reflect::has(&w.navigator(), &"getGamepads".into()).unwrap_or(false)
        });
        if !has_api {
            return RumbleSupport::Unsupported;
        }
        if self
            .player_pads(player)
            .iter()
            .any(|p| actuator(p).is_some())
        {
            RumbleSupport::Ready
        } else {
            RumbleSupport::Disconnected
        }
    }

    /// Play (or stop) player `player`'s pads' motors: `dual-rumble` with the
    /// strong motor at `low` and the weak one at `high`. Returns how many
    /// pads took it.
    pub(crate) fn rumble(&self, player: u8, r: Rumble, ms: u32) -> usize {
        let mut n = 0;
        for pad in self.player_pads(player) {
            if let Some(a) = actuator(&pad) {
                play_rumble(&a, r, ms);
                n += 1;
            }
        }
        n
    }
}

/// A pad's `vibrationActuator`, where the browser has one.
fn actuator(pad: &web_sys::Gamepad) -> Option<js_sys::Object> {
    let a = js_sys::Reflect::get(pad, &"vibrationActuator".into()).ok()?;
    if a.is_undefined() || a.is_null() {
        return None;
    }
    a.dyn_into::<js_sys::Object>().ok()
}

fn play_rumble(a: &js_sys::Object, r: Rumble, ms: u32) {
    let method = |name: &str| {
        js_sys::Reflect::get(a, &name.into())
            .ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
    };
    let promise = if r.is_off() || ms == 0 {
        method("reset").map(|f| f.call0(a))
    } else {
        let params = js_sys::Object::new();
        let set = |k: &str, v: f64| {
            let _ = js_sys::Reflect::set(&params, &k.into(), &v.into());
        };
        set("startDelay", 0.0);
        set("duration", ms as f64);
        set("strongMagnitude", r.low.clamp(0.0, 1.0) as f64);
        set("weakMagnitude", r.high.clamp(0.0, 1.0) as f64);
        method("playEffect").map(|f| f.call2(a, &"dual-rumble".into(), &params))
    };
    // A pad that refuses rejects the promise: swallow it (nothing to do).
    if let Some(Ok(p)) = promise
        && let Ok(p) = p.dyn_into::<js_sys::Promise>()
    {
        IGNORE.with(|f| {
            let _ = p.catch(f);
        });
    }
}

thread_local! {
    /// One no-op rejection handler for every rumble promise.
    static IGNORE: Closure<dyn FnMut(JsValue)> = Closure::new(|_: JsValue| {});
}

impl Input for WebInput {
    fn poll(&mut self) -> InputState {
        self.poll_players().players[0]
    }

    /// The keyboard and every pad as devices, folded by seat (issue #67;
    /// one player by default: everything is player 0, as before).
    fn poll_players(&mut self) -> PlayersInput {
        let pads = self.read_pads();
        let keyboard = self.keyboard_state();
        self.seats.begin();
        self.seats.report(DeviceKind::Keyboard, 0, None, keyboard);
        for (index, family, pad) in &pads {
            let mut state = InputState::IDLE;
            merge_pad(&mut state, pad);
            self.seats
                .report(DeviceKind::Gamepad, *index, Some(*family), state);
        }
        *self.seats.finish()
    }
}

impl WebInput {
    /// The keyboard and mouse as one device.
    fn keyboard_state(&mut self) -> InputState {
        let mut s = self.shared.borrow_mut();
        let mut state = s.keyboard.state();
        state.set_pointer_bits(self.buttons);
        state.wheel = std::mem::take(&mut s.wheel);
        if let Some((p, screen)) = self.pointer {
            state.pointer = Some(p);
            state.pointer_screen = screen;
        }
        for t in self.fingers.touches() {
            state.push_touch(*t);
        }
        if s.from_touch {
            state.set_pointer_from_touch(self.finger);
            if self.finger_cancelled {
                state.set_pointer_cancelled(true);
            }
        }
        if std::mem::take(&mut s.cancelled_press) {
            state.set_pointer_cancelled(true);
        }
        // Keys bound to L2/R2 are fully pulled triggers (none by default).
        state.triggers = Vec2::new(
            state.is_down(trino_core::Button::L2) as u8 as f32,
            state.is_down(trino_core::Button::R2) as u8 as f32,
        );
        state
    }
}
