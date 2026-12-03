//! Touchpads and touch screens: what a scroll and what fingers mean, in one place for every
//! view (issues #230, #305).
//!
//! **A scroll** ([`Scrolls::intent`]) comes from a mouse wheel or from two fingers on a
//! touchpad, and a view is moved differently by each: the wheel zooms; a two-finger swipe
//! rotates a 3D view (or pans it, [`Swipe`]), Shift with it does the other, Ctrl with it zooms.
//! A pinch arrives as Ctrl with a scroll in a browser and on Windows, with no key pressed, so
//! Ctrl is taken from what the window system says ([`ScrollState::ctrl`]), not from the keys.
//! Which device scrolled is told by the scroll's unit where the platform gives one (lines from
//! a wheel, pixels from a touchpad: macOS, Wayland); in a browser a wheel scrolls in pixels
//! too, and it is guessed from the scroll's size and from what came just before it
//! ([`ScrollState::note`]). [`ScrollDevice`] says it outright where the guess is wrong.
//!
//! **Fingers on a touch screen** ([`Fingers`]) are turned into what the app already
//! understands, the mouse pointer and [`ViewGesture`]s:
//! - a tap is a click; a second tap near the first lands on it (a double click);
//! - one finger dragged is, by what is under it ([`SwipeRole`], which the app says): a view
//!   rotated, a list scrolled, or the left button dragged (a sketch drawn in, a sheet);
//! - a finger held still, then dragged, is the left button dragged, wherever it is (a slider,
//!   a divider, a part); held still and lifted, a right-click (the context menu);
//! - two fingers pan the view under them and pinch it larger or smaller.
//!
//! Bevy's own touch pointers are turned off: nothing in the app listens to them, and a
//! button would be pressed twice.

use std::collections::VecDeque;

use bevy::ecs::system::SystemParam;
use bevy::input::gestures::PinchGesture;
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::picking::pointer::{
    Location, PointerAction, PointerButton, PointerId, PointerInput, PointerLocation,
};
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, RequestRedraw};

use crate::RenderSurface;

/// What a two-finger swipe on a touchpad does to a 3D view. A flat view (a sheet, a board, a
/// node graph) has nothing to rotate, and is panned where a 3D view is rotated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Swipe {
    /// Rotates the view; with Shift, pans it.
    #[default]
    Rotate,
    /// Pans the view; with Shift, rotates it.
    Pan,
    /// Zooms, as a mouse wheel does (what a swipe did before); with Shift, pans.
    Zoom,
}

/// Which device a scroll comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ScrollDevice {
    /// Told from the scroll itself: see the module's notes.
    #[default]
    Automatic,
    /// Every scroll is a mouse wheel's.
    Wheel,
    /// Every scroll is a touchpad's.
    Touchpad,
}

/// The preferences a scroll is read by. The app keeps it as its preferences say.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct GestureSettings {
    pub swipe: Swipe,
    pub device: ScrollDevice,
    /// Rolling the wheel toward the user zooms in.
    pub invert_wheel: bool,
}

/// What a scroll over a view asks of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScrollIntent {
    /// Zoom by wheel notches, toward the pointer: more than 0 zooms in.
    Wheel(f32),
    /// Zoom by this factor about the pointer: more than 1 zooms in.
    Zoom(f32),
    /// Move what is shown by this many logical pixels (x right, y down), with the fingers.
    Pan(Vec2),
    /// Rotate a 3D view as a rotate drag of this many logical pixels does. A flat view pans.
    Rotate(Vec2),
}

/// The logical pixels a line of scroll counts for where a touchpad scrolls in lines.
pub const LINE_PX: f32 = 40.0;

/// A touchpad's pixels of scroll to a wheel's notch, where a swipe zooms ([`Swipe::Zoom`]).
/// (As before there were gestures: the scroll's own pixels, not divided by the screen's
/// scale.)
pub const PX_PER_NOTCH: f32 = 40.0;

/// How much a pinch zooms: e to this, for each logical pixel of scroll that comes with Ctrl.
/// (A browser's pinch comes as a few pixels an event; this is what browsers themselves and
/// maps zoom by.)
pub const PINCH_PER_PX: f32 = 0.01;

/// A scroll this long after the one before it begins a new run of scrolls (seconds).
const RUN_GAP: f64 = 0.4;

/// In a browser, a first scroll of at least this many logical pixels is a wheel's notch (100
/// or 120 by default, a third of that where the system scrolls one line a notch); a finger
/// starting to move scrolls by a few.
const NOTCH_PX: f32 = 30.0;

/// What a line-scrolling mouse's notch comes to in a browser on macOS, which speeds it up in
/// multiples of this (as Mapbox GL tells a wheel there).
const MAC_NOTCH: f64 = 4.000244140625;

/// What is known about the scrolls coming in, besides each scroll itself.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct ScrollState {
    /// Ctrl and Shift, as the window system last said: a pinch on a touchpad comes as Ctrl with
    /// a scroll and no key pressed (a browser, Windows). The app keeps them.
    pub ctrl: bool,
    pub shift: bool,
    /// The window's physical pixels to a logical one: a touchpad's scroll is in physical pixels.
    pub scale: f32,
    /// Whether a scroll in pixels may be a wheel's, to be guessed: true in a browser.
    pub guess: bool,
    /// The run of scrolls going on is a touchpad's (guessed).
    touchpad: bool,
    /// When the last scroll came (seconds).
    last: Option<f64>,
    /// This frame's scrolls in pixels are a finger's on a touch screen, and in logical pixels
    /// (so that every scroll area, Bevy's too, goes as far as the finger does).
    pub from_touch: bool,
}

impl Default for ScrollState {
    fn default() -> Self {
        Self {
            ctrl: false,
            shift: false,
            scale: 1.0,
            guess: cfg!(target_arch = "wasm32"),
            touchpad: true,
            last: None,
            from_touch: false,
        }
    }
}

impl ScrollState {
    /// Takes note of a scroll as it comes from the window system (before it is anyone's to act
    /// on), at `now` seconds: where it must be guessed, whether this run of scrolls is a
    /// touchpad's.
    pub fn note(&mut self, now: f64, unit: MouseScrollUnit, x: f32, y: f32) {
        if !self.guess || unit != MouseScrollUnit::Pixel {
            return;
        }
        let (x, y) = (x / self.scale.max(1e-3), y / self.scale.max(1e-3));
        let fresh = self.last.is_none_or(|t| now - t > RUN_GAP);
        self.last = Some(now);
        // (Shift turns a wheel's scroll sideways in a browser.)
        let sideways = x != 0.0 && !self.shift;
        let size = if y != 0.0 { y.abs() } else { x.abs() };
        let notches = size as f64 / MAC_NOTCH;
        let mac_wheel = size > 0.0 && (notches - notches.round()).abs() * MAC_NOTCH < 5e-5;
        let like_a_wheel = !sideways && (mac_wheel || size >= NOTCH_PX);
        if fresh {
            self.touchpad = !like_a_wheel;
        } else if !like_a_wheel {
            // (A wheel doesn't come to scroll by a few pixels, or sideways; fingers that sped up
            // stay fingers.)
            self.touchpad = true;
        }
    }

    /// Whether a scroll in this unit is a touchpad's.
    fn touchpad(&self, device: ScrollDevice, unit: MouseScrollUnit) -> bool {
        match device {
            ScrollDevice::Wheel => false,
            ScrollDevice::Touchpad => true,
            ScrollDevice::Automatic => {
                unit == MouseScrollUnit::Pixel && (!self.guess || self.touchpad)
            }
        }
    }

    /// A scroll in logical pixels, what is scrolled going with it: a line is `line` of them, a
    /// touchpad's pixels are the screen's own, a finger's are logical already.
    pub fn pixels(&self, unit: MouseScrollUnit, x: f32, y: f32, line: f32) -> Vec2 {
        let k = match unit {
            MouseScrollUnit::Line => line,
            MouseScrollUnit::Pixel if self.from_touch => 1.0,
            MouseScrollUnit::Pixel => 1.0 / self.scale.max(1e-3),
        };
        Vec2::new(x, y) * k
    }

    /// What a scroll asks of the view it is over.
    pub fn intent(
        &self,
        settings: &GestureSettings,
        unit: MouseScrollUnit,
        x: f32,
        y: f32,
    ) -> ScrollIntent {
        let wheel =
            |lines: f32| ScrollIntent::Wheel(if settings.invert_wheel { -lines } else { lines });
        let by = self.pixels(unit, x, y, LINE_PX);
        // A finger on the screen: what is under it goes with it.
        if self.from_touch && unit == MouseScrollUnit::Pixel {
            return ScrollIntent::Pan(by);
        }
        if !self.touchpad(settings.device, unit) {
            return wheel(match unit {
                MouseScrollUnit::Line => y,
                MouseScrollUnit::Pixel => y / PX_PER_NOTCH,
            });
        }
        if self.ctrl {
            return ScrollIntent::Zoom((by.y * PINCH_PER_PX).exp());
        }
        match (settings.swipe, self.shift) {
            (Swipe::Rotate, false) | (Swipe::Pan, true) => ScrollIntent::Rotate(by),
            (Swipe::Pan, false) | (Swipe::Rotate | Swipe::Zoom, true) => ScrollIntent::Pan(by),
            (Swipe::Zoom, false) => wheel(match unit {
                MouseScrollUnit::Line => y,
                MouseScrollUnit::Pixel => y / PX_PER_NOTCH,
            }),
        }
    }
}

/// Reads a scroll for a view: `scrolls.intent(unit, x, y)` in a system or an observer.
#[derive(SystemParam)]
pub struct Scrolls<'w> {
    settings: Option<Res<'w, GestureSettings>>,
    state: Option<Res<'w, ScrollState>>,
}

impl Scrolls<'_> {
    /// What a scroll asks of the view it is over. (In an app without the gestures, a test's,
    /// a wheel is a wheel and a touchpad rotates.)
    pub fn intent(&self, unit: MouseScrollUnit, x: f32, y: f32) -> ScrollIntent {
        let settings = self.settings.as_deref().copied().unwrap_or_default();
        let state = self.state.as_deref().copied().unwrap_or_default();
        state.intent(&settings, unit, x, y)
    }

    /// This frame's scrolls are a finger's on a touch screen: it scrolls what is under it, and
    /// steps no value as a wheel does (a number field's, where a finger passing over it on its
    /// way down a dialog would change a dimension).
    pub fn finger(&self) -> bool {
        self.state.as_deref().is_some_and(|s| s.from_touch)
    }

    /// A scroll in logical pixels for a list: a wheel's line is `line` of them
    /// ([`ScrollState::pixels`]).
    pub fn pixels(&self, unit: MouseScrollUnit, x: f32, y: f32, line: f32) -> Vec2 {
        let state = self.state.as_deref().copied().unwrap_or_default();
        state.pixels(unit, x, y, line)
    }
}

/// Fingers moving a view: two on a touch screen (a pan and a pinch at once), one where one
/// rotates ([`SwipeRole::Navigate`]), a touchpad's pinch on macOS. The view under `at` acts on
/// it.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct ViewGesture {
    /// Where, in the window's logical pixels: what a zoom is about.
    pub at: Vec2,
    /// Move what is shown by this (logical pixels).
    pub pan: Vec2,
    /// Rotate a 3D view as a rotate drag of this many pixels does.
    pub rotate: Vec2,
    /// Zoom by this factor about `at` (1: none).
    pub zoom: f32,
}

impl ViewGesture {
    fn at(at: Vec2) -> Self {
        Self {
            at,
            pan: Vec2::ZERO,
            rotate: Vec2::ZERO,
            zoom: 1.0,
        }
    }
}

/// What one finger dragged does where the pointer is. The app says, each frame, for where the
/// pointer is: a finger's drag is read a frame or more after the finger lands, and the pointer
/// goes to where it lands.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SwipeRole {
    /// Scrolls what is under it (a list, a panel): the default, for all that isn't a view.
    #[default]
    Scroll,
    /// Rotates the view under it.
    Navigate,
    /// Is the left button dragged (a tool that draws, a sheet's items).
    Drag,
}

/// A finger moved less than this (logical pixels) hasn't been dragged: a tap, a hold.
pub const SLOP: f32 = 10.0;

/// A finger held still this long (seconds) is held: dragged from there it is the left button,
/// lifted it is a right-click.
pub const HOLD: f32 = 0.45;

/// A tap this soon (seconds) and this near (logical pixels) after another lands where that
/// one did: a finger doesn't come down twice on one pixel, and a double click asks for it.
pub const DOUBLE_TAP: (f32, f32) = (0.4, 24.0);

/// What the fingers come to, in order: the mouse pointer's moves and buttons, scrolls and
/// view gestures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Out {
    Move(Vec2),
    Press(Vec2, PointerButton),
    Release(Vec2, PointerButton),
    /// A scroll of this many logical pixels, at the first position.
    Scroll(Vec2, Vec2),
    /// Whatever is pressed is let go of without it counting (the touch was taken away).
    Cancel(Vec2),
    Gesture(ViewGesture),
    /// What follows is for the next frame: the app sees a pointer where it moved to, and a
    /// press, a frame before what comes next, as a mouse's come.
    Frame,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Phase {
    #[default]
    Idle,
    /// One finger down and not dragged yet.
    Down {
        finger: u64,
        start: Vec2,
        since: f32,
        held: bool,
    },
    /// One finger rotating a view or scrolling a list, from `start`.
    Swipe {
        finger: u64,
        navigate: bool,
        start: Vec2,
        at: Vec2,
    },
    /// The left button held by a finger.
    Drag { finger: u64 },
    /// Two fingers on a view.
    Pinch { centre: Vec2, spread: f32 },
    /// A gesture is over and fingers are still down: nothing until all are up.
    Spent,
}

/// The fingers on a touch screen, and what they are doing.
#[derive(Debug, Clone, Default)]
pub struct Fingers {
    /// Those down, in the order they landed.
    down: Vec<(u64, Vec2)>,
    phase: Phase,
    /// The last tap: when and where.
    last_tap: Option<(f32, Vec2)>,
}

impl Fingers {
    /// Whether a finger is down.
    pub fn any(&self) -> bool {
        !self.down.is_empty()
    }

    /// Whether a finger is held still long enough for what holding does ([`HOLD`]).
    pub fn held(&self) -> Option<Vec2> {
        match self.phase {
            Phase::Down {
                start, held: true, ..
            } => Some(start),
            _ => None,
        }
    }

    /// Where a finger landed that has done nothing yet: what is under it decides what dragging
    /// it does ([`SwipeRole`]).
    pub fn landed(&self) -> Option<Vec2> {
        match self.phase {
            Phase::Down { start, .. } => Some(start),
            _ => None,
        }
    }

    /// The two fingers of a pinch: their middle and how far apart they are.
    fn pair(&self) -> Option<(Vec2, f32)> {
        let (a, b) = (self.down.first()?.1, self.down.get(1)?.1);
        Some(((a + b) / 2.0, a.distance(b)))
    }

    /// Time passing with nothing moved: a finger down long enough becomes held.
    pub fn tick(&mut self, now: f32) {
        if let Phase::Down { since, held, .. } = &mut self.phase
            && !*held
            && now - *since >= HOLD
        {
            *held = true;
        }
    }

    /// A finger landed, moved, lifted or was taken away, at `now` seconds; `role` is what a
    /// finger's drag does where the pointer is. What it comes to goes to `out`.
    pub fn touch(
        &mut self,
        now: f32,
        phase: TouchPhase,
        id: u64,
        pos: Vec2,
        role: SwipeRole,
        out: &mut Vec<Out>,
    ) {
        self.tick(now);
        match phase {
            TouchPhase::Started => {
                self.down.retain(|(f, _)| *f != id);
                self.down.push((id, pos));
                match (self.down.len(), self.phase) {
                    (1, _) => {
                        let start = self
                            .last_tap
                            .filter(|(t, p)| {
                                now - *t <= DOUBLE_TAP.0 && p.distance(pos) <= DOUBLE_TAP.1
                            })
                            .map_or(pos, |(_, p)| p);
                        self.phase = Phase::Down {
                            finger: id,
                            start,
                            since: now,
                            held: false,
                        };
                        out.extend([Out::Move(start), Out::Frame]);
                    }
                    // A second finger before the first did anything else: the two move the
                    // view.
                    (2, Phase::Down { .. } | Phase::Swipe { .. }) => {
                        if let Some((centre, spread)) = self.pair() {
                            self.phase = Phase::Pinch { centre, spread };
                            out.push(Out::Move(centre));
                        }
                    }
                    // (A finger beside one that drags, a third on a pinch: not counted.)
                    (_, Phase::Drag { .. } | Phase::Pinch { .. }) => {}
                    _ => self.phase = Phase::Spent,
                }
            }
            TouchPhase::Moved => {
                let Some(slot) = self.down.iter_mut().find(|(f, _)| *f == id) else {
                    return;
                };
                slot.1 = pos;
                match self.phase {
                    Phase::Down {
                        finger,
                        start,
                        held,
                        ..
                    } if finger == id && pos.distance(start) > SLOP => {
                        if held || role == SwipeRole::Drag {
                            self.phase = Phase::Drag { finger };
                            out.extend([
                                Out::Press(start, PointerButton::Primary),
                                Out::Frame,
                                Out::Move(pos),
                            ]);
                        } else {
                            let navigate = role == SwipeRole::Navigate;
                            self.phase = Phase::Swipe {
                                finger,
                                navigate,
                                start,
                                at: pos,
                            };
                            out.push(swiped(navigate, start, pos - start));
                        }
                    }
                    Phase::Swipe {
                        finger,
                        navigate,
                        start,
                        at,
                    } if finger == id => {
                        self.phase = Phase::Swipe {
                            finger,
                            navigate,
                            start,
                            at: pos,
                        };
                        out.push(swiped(navigate, start, pos - at));
                    }
                    Phase::Drag { finger } if finger == id => out.push(Out::Move(pos)),
                    Phase::Pinch { centre, spread } => {
                        let Some((to, wide)) = self.pair() else {
                            return;
                        };
                        // (Fingers that touch have no distance to compare by.)
                        let zoom = if spread > 1.0 && wide > 1.0 {
                            wide / spread
                        } else {
                            1.0
                        };
                        self.phase = Phase::Pinch {
                            centre: to,
                            spread: wide,
                        };
                        if to != centre || zoom != 1.0 {
                            out.extend([
                                Out::Move(to),
                                Out::Gesture(ViewGesture {
                                    pan: to - centre,
                                    zoom,
                                    ..ViewGesture::at(to)
                                }),
                            ]);
                        }
                    }
                    _ => {}
                }
            }
            TouchPhase::Ended | TouchPhase::Canceled => {
                let was = self.down.len();
                self.down.retain(|(f, _)| *f != id);
                if self.down.len() == was {
                    return;
                }
                let ended = phase == TouchPhase::Ended;
                match self.phase {
                    Phase::Down {
                        finger,
                        start,
                        held,
                        ..
                    } if finger == id => {
                        if ended {
                            let button = if held {
                                self.last_tap = None;
                                PointerButton::Secondary
                            } else {
                                self.last_tap = Some((now, start));
                                PointerButton::Primary
                            };
                            out.extend([
                                Out::Press(start, button),
                                Out::Frame,
                                Out::Release(start, button),
                                Out::Frame,
                            ]);
                        }
                        self.phase = Phase::Idle;
                    }
                    Phase::Swipe { finger, .. } if finger == id => self.phase = Phase::Idle,
                    Phase::Drag { finger } if finger == id => {
                        out.extend([
                            Out::Move(pos),
                            if ended {
                                Out::Release(pos, PointerButton::Primary)
                            } else {
                                Out::Cancel(pos)
                            },
                            Out::Frame,
                        ]);
                        self.phase = Phase::Idle;
                    }
                    Phase::Pinch { .. } if self.down.len() < 2 => self.phase = Phase::Spent,
                    _ => {}
                }
                if self.down.is_empty() {
                    // (A finger that held the left button and is no longer among those down
                    // was let go of above; anything else ends here.)
                    if !matches!(self.phase, Phase::Idle) {
                        if let Phase::Drag { .. } = self.phase {
                            out.extend([Out::Cancel(pos), Out::Frame]);
                        }
                        self.phase = Phase::Idle;
                    }
                }
            }
        }
    }
}

fn swiped(navigate: bool, start: Vec2, by: Vec2) -> Out {
    if navigate {
        Out::Gesture(ViewGesture {
            rotate: by,
            ..ViewGesture::at(start)
        })
    } else {
        Out::Scroll(start, by)
    }
}

/// The fingers, and what they came to that is still to be given to the app (a frame's worth at
/// a time, [`Out::Frame`]).
#[derive(Resource, Debug, Default)]
pub struct Touching {
    pub fingers: Fingers,
    queue: VecDeque<Out>,
    /// Touches that came in the frame a finger landed, after it: read in the next.
    waiting: Vec<TouchInput>,
}

/// Where a finger is held still ([`HOLD`]), for the app to show: lifted there it is a
/// right-click, dragged from there the left button.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct TouchHeld(pub Option<Vec2>);

/// The gesture layer's systems, in `First`: what they read of the window system (the keys a
/// scroll comes with) is set before them.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GestureSystems;

pub struct GesturePlugin;

impl Plugin for GesturePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GestureSettings>()
            .init_resource::<ScrollState>()
            .init_resource::<SwipeRole>()
            .init_resource::<Touching>()
            .init_resource::<TouchHeld>()
            .add_message::<ViewGesture>()
            .add_message::<TouchInput>()
            .add_message::<MouseWheel>()
            .add_message::<PinchGesture>()
            .add_message::<PointerInput>()
            .add_message::<RequestRedraw>()
            // (Bevy's touch pointers: see the module's notes.)
            .insert_resource(bevy::picking::input::PointerInputSettings {
                is_touch_enabled: false,
                is_mouse_enabled: true,
            })
            .add_systems(
                First,
                (note_scrolls, touches).chain().in_set(GestureSystems),
            );
    }
}

/// Notes the scrolls coming in ([`ScrollState::note`]) and the window's scale.
fn note_scrolls(
    mut wheel: MessageReader<MouseWheel>,
    time: Res<Time<Real>>,
    q_window: Query<&Window, With<PrimaryWindow>>,
    mut state: ResMut<ScrollState>,
) {
    let scale = q_window.iter().next().map_or(1.0, |w| w.scale_factor());
    if state.scale != scale {
        state.scale = scale;
    }
    let now = time.elapsed_secs_f64();
    for ev in wheel.read() {
        let mut noted = *state;
        noted.note(now, ev.unit, ev.x, ev.y);
        if *state != noted {
            *state = noted;
        }
    }
}

/// Turns the fingers on a touch screen, and a touchpad's pinch where it comes as one, into
/// the mouse pointer's input and [`ViewGesture`]s.
#[allow(clippy::too_many_arguments)]
fn touches(
    mut inputs: MessageReader<TouchInput>,
    mut pinches: MessageReader<PinchGesture>,
    time: Res<Time<Real>>,
    role: Res<SwipeRole>,
    surface: Option<Res<RenderSurface>>,
    q_window: Query<Entity, With<PrimaryWindow>>,
    q_pointer: Query<(&PointerId, &PointerLocation)>,
    mut touching: ResMut<Touching>,
    mut state: ResMut<ScrollState>,
    mut held: ResMut<TouchHeld>,
    (mut pointer, mut gestures, mut redraw): (
        MessageWriter<PointerInput>,
        MessageWriter<ViewGesture>,
        MessageWriter<RequestRedraw>,
    ),
) {
    if state.from_touch {
        state.from_touch = false;
    }
    // A pinch on a touchpad (macOS gives it so): about where the pointer is.
    for PinchGesture(by) in pinches.read() {
        let at = q_pointer
            .iter()
            .find(|(id, _)| **id == PointerId::Mouse)
            .and_then(|(_, l)| l.location.as_ref().map(|l| l.position));
        if let Some(at) = at {
            gestures.write(ViewGesture {
                zoom: (1.0 + *by).max(0.1),
                ..ViewGesture::at(at)
            });
        }
    }
    let touching = touching.bypass_change_detection();
    let now = time.elapsed_secs();
    let mut out = Vec::new();
    let mut events: Vec<TouchInput> = touching.waiting.drain(..).collect();
    events.extend(inputs.read().cloned());
    let mut events = events.into_iter();
    for ev in events.by_ref() {
        let lands = ev.phase == TouchPhase::Started && !touching.fingers.any();
        touching
            .fingers
            .touch(now, ev.phase, ev.id, ev.position, *role, &mut out);
        // What a finger's drag does depends on what it landed on, which the app knows once
        // the pointer has been there for a frame: what the finger did next in the same frame
        // (a slow frame's worth of touches) waits for the next.
        if lands {
            break;
        }
    }
    touching.waiting.extend(events);
    touching.fingers.tick(now);
    touching.queue.extend(out);
    let now_held = TouchHeld(touching.fingers.held());
    if *held != now_held {
        *held = now_held;
    }
    // (A held finger is told by time alone, and what is queued is given a frame at a time:
    // frames must come though nothing moves.)
    if touching.fingers.any() || !touching.queue.is_empty() || !touching.waiting.is_empty() {
        redraw.write(RequestRedraw);
    }
    if touching.queue.is_empty() {
        return;
    }
    let target = surface
        .map(|s| s.target.clone())
        .unwrap_or_default()
        .normalize(q_window.iter().next());
    let Some(target) = target else {
        touching.queue.clear();
        return;
    };
    let at = |position: Vec2| Location {
        target: target.clone(),
        position,
    };
    let mut last = q_pointer
        .iter()
        .find(|(id, _)| **id == PointerId::Mouse)
        .and_then(|(_, l)| l.location.as_ref().map(|l| l.position));
    while let Some(next) = touching.queue.pop_front() {
        let (position, action) = match next {
            Out::Frame => break,
            Out::Gesture(g) => {
                gestures.write(g);
                continue;
            }
            Out::Move(p) => (
                p,
                PointerAction::Move {
                    delta: p - last.unwrap_or(p),
                },
            ),
            Out::Press(p, b) => (p, PointerAction::Press(b)),
            Out::Release(p, b) => (p, PointerAction::Release(b)),
            Out::Cancel(p) => (p, PointerAction::Cancel),
            Out::Scroll(p, by) => {
                // (In logical pixels, which `from_touch` tells those who read it.)
                state.from_touch = true;
                (
                    p,
                    PointerAction::Scroll {
                        unit: MouseScrollUnit::Pixel,
                        x: by.x,
                        y: by.y,
                        phase: TouchPhase::Moved,
                    },
                )
            }
        };
        last = Some(position);
        pointer.write(PointerInput::new(PointerId::Mouse, at(position), action));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MouseScrollUnit::{Line, Pixel};

    fn settings(swipe: Swipe, device: ScrollDevice) -> GestureSettings {
        GestureSettings {
            swipe,
            device,
            invert_wheel: false,
        }
    }

    /// A mouse wheel zooms whatever a swipe is set to do, and turns round when inverted.
    #[test]
    fn a_wheel_zooms() {
        let state = ScrollState {
            guess: false,
            ..default()
        };
        for swipe in [Swipe::Rotate, Swipe::Pan, Swipe::Zoom] {
            let s = settings(swipe, ScrollDevice::Automatic);
            assert_eq!(state.intent(&s, Line, 0.0, 2.0), ScrollIntent::Wheel(2.0));
            // (With Ctrl or Shift held too: they are a touchpad's.)
            let held = ScrollState {
                ctrl: true,
                shift: true,
                ..state
            };
            assert_eq!(held.intent(&s, Line, 0.0, -1.0), ScrollIntent::Wheel(-1.0));
        }
        let inverted = GestureSettings {
            invert_wheel: true,
            ..default()
        };
        assert_eq!(
            state.intent(&inverted, Line, 0.0, 2.0),
            ScrollIntent::Wheel(-2.0)
        );
    }

    /// Two fingers on a touchpad: rotate or pan as set, the other with Shift, zoom with Ctrl
    /// (a pinch), in logical pixels whatever the screen's scale.
    #[test]
    fn a_touchpad_swipe_rotates_pans_or_zooms() {
        let state = ScrollState {
            guess: false,
            scale: 2.0,
            ..default()
        };
        let shift = ScrollState {
            shift: true,
            ..state
        };
        let ctrl = ScrollState {
            ctrl: true,
            ..state
        };
        let by = Vec2::new(10.0, -20.0);
        let rotate = settings(Swipe::Rotate, ScrollDevice::Automatic);
        assert_eq!(
            state.intent(&rotate, Pixel, 20.0, -40.0),
            ScrollIntent::Rotate(by)
        );
        assert_eq!(
            shift.intent(&rotate, Pixel, 20.0, -40.0),
            ScrollIntent::Pan(by)
        );
        let pan = settings(Swipe::Pan, ScrollDevice::Automatic);
        assert_eq!(
            state.intent(&pan, Pixel, 20.0, -40.0),
            ScrollIntent::Pan(by)
        );
        assert_eq!(
            shift.intent(&pan, Pixel, 20.0, -40.0),
            ScrollIntent::Rotate(by)
        );
        // As before the gestures: a swipe zooms, by its own pixels.
        let zoom = settings(Swipe::Zoom, ScrollDevice::Automatic);
        assert_eq!(
            state.intent(&zoom, Pixel, 0.0, 80.0),
            ScrollIntent::Wheel(2.0)
        );
        assert_eq!(
            shift.intent(&zoom, Pixel, 20.0, -40.0),
            ScrollIntent::Pan(by)
        );
        // A pinch: fingers apart scroll up, and zoom in.
        for s in [rotate, pan, zoom] {
            let ScrollIntent::Zoom(f) = ctrl.intent(&s, Pixel, 0.0, 20.0) else {
                panic!("a pinch zooms");
            };
            assert!((f - (10.0 * PINCH_PER_PX).exp()).abs() < 1e-6 && f > 1.0);
            let ScrollIntent::Zoom(f) = ctrl.intent(&s, Pixel, 0.0, -20.0) else {
                panic!("a pinch zooms");
            };
            assert!(f < 1.0);
        }
    }

    /// The device said outright: a touchpad that scrolls in lines (X11, Windows), a wheel
    /// that scrolls in pixels.
    #[test]
    fn the_device_can_be_said() {
        let state = ScrollState {
            guess: false,
            ..default()
        };
        let touchpad = settings(Swipe::Rotate, ScrollDevice::Touchpad);
        assert_eq!(
            state.intent(&touchpad, Line, 0.5, -1.0),
            ScrollIntent::Rotate(Vec2::new(0.5, -1.0) * LINE_PX)
        );
        let wheel = settings(Swipe::Rotate, ScrollDevice::Wheel);
        assert_eq!(
            state.intent(&wheel, Pixel, 0.0, 80.0),
            ScrollIntent::Wheel(2.0)
        );
    }

    /// In a browser a wheel scrolls in pixels too: a notch is told from fingers by its size,
    /// and a run of scrolls stays what it began as.
    #[test]
    fn in_a_browser_a_wheel_is_told_from_fingers() {
        let s = GestureSettings::default();
        let web = || ScrollState {
            guess: true,
            ..default()
        };
        let reads = |state: &ScrollState, x: f32, y: f32| state.intent(&s, Pixel, x, y);
        // A wheel's notches (Chrome on Windows and Linux): zoom.
        let mut state = web();
        for (i, y) in [100.0, 100.0, -120.0, 33.4].into_iter().enumerate() {
            state.note(i as f64 * 0.05, Pixel, 0.0, y);
            assert!(
                matches!(reads(&state, 0.0, y), ScrollIntent::Wheel(_)),
                "{y}"
            );
        }
        // Fingers: a few pixels at a time, speeding up, and coasting after they lift.
        let mut state = web();
        for (i, y) in [1.0, 3.0, 9.0, 34.0, 80.0, 41.0, 6.0]
            .into_iter()
            .enumerate()
        {
            state.note(10.0 + i as f64 * 0.016, Pixel, 0.0, y);
            assert!(
                matches!(reads(&state, 0.0, y), ScrollIntent::Rotate(_)),
                "{y}"
            );
        }
        // After a pause, a notch is a wheel's again; and fingers again after that.
        state.note(12.0, Pixel, 0.0, -100.0);
        assert!(matches!(reads(&state, 0.0, -100.0), ScrollIntent::Wheel(_)));
        state.note(13.0, Pixel, 2.0, 0.0);
        assert!(matches!(reads(&state, 2.0, 0.0), ScrollIntent::Rotate(_)));
        // Sideways at all, it is fingers, however far.
        let mut state = web();
        state.note(0.0, Pixel, 45.0, 60.0);
        assert!(matches!(reads(&state, 45.0, 60.0), ScrollIntent::Rotate(_)));
        // A wheel with Shift scrolls sideways in a browser, and is still a wheel.
        let mut state = ScrollState {
            shift: true,
            ..web()
        };
        state.note(0.0, Pixel, 100.0, 0.0);
        assert!(matches!(reads(&state, 100.0, 0.0), ScrollIntent::Wheel(_)));
        // A line-scrolling mouse on macOS: small, in multiples of its own step; fingers there
        // scroll by whole pixels.
        let mut state = web();
        state.note(0.0, Pixel, 0.0, 4.000_244);
        assert!(matches!(
            reads(&state, 0.0, 4.000_244),
            ScrollIntent::Wheel(_)
        ));
        let three = -3.0 * 4.000_244_f32;
        state.note(0.05, Pixel, 0.0, three);
        assert!(matches!(reads(&state, 0.0, three), ScrollIntent::Wheel(_)));
        let mut state = web();
        state.note(0.0, Pixel, 0.0, 4.0);
        assert!(matches!(reads(&state, 0.0, 4.0), ScrollIntent::Rotate(_)));
        // On a screen of two pixels to one, the same notch.
        let mut state = ScrollState {
            scale: 2.0,
            ..web()
        };
        state.note(0.0, Pixel, 0.0, 200.0);
        assert!(matches!(reads(&state, 0.0, 200.0), ScrollIntent::Wheel(_)));
        state.note(5.0, Pixel, 0.0, 40.0);
        assert!(matches!(reads(&state, 0.0, 40.0), ScrollIntent::Rotate(_)));
        // A pinch there: Ctrl with a few pixels.
        let mut state = ScrollState {
            ctrl: true,
            ..web()
        };
        state.note(0.0, Pixel, 0.0, 3.5);
        assert!(matches!(reads(&state, 0.0, 3.5), ScrollIntent::Zoom(f) if f > 1.0));
        // Where the platform says which it is, nothing is guessed: pixels are fingers.
        let mut native = ScrollState {
            guess: false,
            ..default()
        };
        native.note(0.0, Pixel, 0.0, 100.0);
        assert!(matches!(
            reads(&native, 0.0, 100.0),
            ScrollIntent::Rotate(_)
        ));
    }

    const P: PointerButton = PointerButton::Primary;
    const S: PointerButton = PointerButton::Secondary;

    fn run(f: &mut Fingers, events: &[(f32, TouchPhase, u64, Vec2)], role: SwipeRole) -> Vec<Out> {
        let mut out = Vec::new();
        for (t, phase, id, pos) in events {
            f.touch(*t, *phase, *id, *pos, role, &mut out);
        }
        out
    }

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    use TouchPhase::{Canceled, Ended, Moved, Started};

    /// A tap is a click where the finger landed, the pointer there a frame before; a finger
    /// that wobbled a little still tapped.
    #[test]
    fn a_tap_is_a_click() {
        let mut f = Fingers::default();
        let out = run(
            &mut f,
            &[
                (0.0, Started, 1, v(100.0, 50.0)),
                (0.05, Moved, 1, v(103.0, 52.0)),
                (0.1, Ended, 1, v(103.0, 52.0)),
            ],
            SwipeRole::Navigate,
        );
        assert_eq!(
            out,
            [
                Out::Move(v(100.0, 50.0)),
                Out::Frame,
                Out::Press(v(100.0, 50.0), P),
                Out::Frame,
                Out::Release(v(100.0, 50.0), P),
                Out::Frame,
            ]
        );
        assert!(!f.any());
        // A second tap soon and near lands on the first: a double click.
        let out = run(
            &mut f,
            &[
                (0.3, Started, 2, v(112.0, 58.0)),
                (0.35, Ended, 2, v(112.0, 58.0)),
            ],
            SwipeRole::Navigate,
        );
        assert_eq!(out[0], Out::Move(v(100.0, 50.0)));
        assert_eq!(out[2], Out::Press(v(100.0, 50.0), P));
        // Later, or further away, it is a tap of its own.
        let out = run(
            &mut f,
            &[
                (2.0, Started, 3, v(104.0, 50.0)),
                (2.05, Ended, 3, v(104.0, 50.0)),
            ],
            SwipeRole::Navigate,
        );
        assert_eq!(out[0], Out::Move(v(104.0, 50.0)));
        let out = run(
            &mut f,
            &[
                (2.1, Started, 4, v(160.0, 50.0)),
                (2.15, Ended, 4, v(160.0, 50.0)),
            ],
            SwipeRole::Navigate,
        );
        assert_eq!(out[0], Out::Move(v(160.0, 50.0)));
    }

    /// One finger dragged: by what is under it, the view rotated, a list scrolled, or the left
    /// button dragged from where the finger landed.
    #[test]
    fn one_finger_dragged_does_what_is_under_it_asks() {
        let events = [
            (0.0, Started, 1, v(100.0, 100.0)),
            (0.05, Moved, 1, v(104.0, 100.0)),
            (0.1, Moved, 1, v(120.0, 105.0)),
            (0.15, Moved, 1, v(130.0, 90.0)),
            (0.2, Ended, 1, v(130.0, 90.0)),
        ];
        let start = v(100.0, 100.0);
        let rotated = |by: Vec2| {
            Out::Gesture(ViewGesture {
                rotate: by,
                ..ViewGesture::at(start)
            })
        };
        // Over a view: all of the finger's way rotates it, from where it landed.
        let out = run(&mut Fingers::default(), &events, SwipeRole::Navigate);
        assert_eq!(
            out,
            [
                Out::Move(start),
                Out::Frame,
                rotated(v(20.0, 5.0)),
                rotated(v(10.0, -15.0)),
            ]
        );
        // Over a list: scrolled where the finger landed, by the finger's way.
        let out = run(&mut Fingers::default(), &events, SwipeRole::Scroll);
        assert_eq!(
            out,
            [
                Out::Move(start),
                Out::Frame,
                Out::Scroll(start, v(20.0, 5.0)),
                Out::Scroll(start, v(10.0, -15.0)),
            ]
        );
        // Where a tool draws: the left button, pressed where the finger landed.
        let out = run(&mut Fingers::default(), &events, SwipeRole::Drag);
        assert_eq!(
            out,
            [
                Out::Move(start),
                Out::Frame,
                Out::Press(start, P),
                Out::Frame,
                Out::Move(v(120.0, 105.0)),
                Out::Move(v(130.0, 90.0)),
                Out::Move(v(130.0, 90.0)),
                Out::Release(v(130.0, 90.0), P),
                Out::Frame,
            ]
        );
    }

    /// A finger held still: lifted, a right-click; dragged, the left button, whatever a quick
    /// drag would have done there.
    #[test]
    fn a_held_finger_is_a_right_click_or_the_left_button() {
        let at = v(40.0, 40.0);
        let mut f = Fingers::default();
        let mut out = run(&mut f, &[(0.0, Started, 1, at)], SwipeRole::Navigate);
        assert_eq!(f.held(), None);
        f.tick(HOLD + 0.01);
        assert_eq!(f.held(), Some(at));
        out.extend(run(&mut f, &[(0.6, Ended, 1, at)], SwipeRole::Navigate));
        assert_eq!(
            out,
            [
                Out::Move(at),
                Out::Frame,
                Out::Press(at, S),
                Out::Frame,
                Out::Release(at, S),
                Out::Frame,
            ]
        );
        // (No tap to double: a tap after it is its own.)
        let out = run(
            &mut f,
            &[
                (0.7, Started, 2, v(44.0, 40.0)),
                (0.75, Ended, 2, v(44.0, 40.0)),
            ],
            SwipeRole::Navigate,
        );
        assert_eq!(out[0], Out::Move(v(44.0, 40.0)));

        let mut f = Fingers::default();
        let out = run(
            &mut f,
            &[
                (5.0, Started, 1, at),
                (5.0 + HOLD + 0.05, Moved, 1, v(80.0, 40.0)),
                (5.9, Moved, 1, v(90.0, 45.0)),
                (6.0, Ended, 1, v(90.0, 45.0)),
            ],
            SwipeRole::Navigate,
        );
        assert_eq!(
            out,
            [
                Out::Move(at),
                Out::Frame,
                Out::Press(at, P),
                Out::Frame,
                Out::Move(v(80.0, 40.0)),
                Out::Move(v(90.0, 45.0)),
                Out::Move(v(90.0, 45.0)),
                Out::Release(v(90.0, 45.0), P),
                Out::Frame,
            ]
        );
    }

    /// Two fingers pan by their middle and zoom by how far apart they come, about the middle;
    /// no click comes of them, nor of the finger left when one lifts.
    #[test]
    fn two_fingers_pan_and_pinch() {
        let mut f = Fingers::default();
        let out = run(
            &mut f,
            &[
                (0.0, Started, 1, v(100.0, 100.0)),
                (0.02, Started, 2, v(200.0, 100.0)),
                // Both to the right: a pan.
                (0.05, Moved, 1, v(110.0, 100.0)),
                (0.05, Moved, 2, v(210.0, 100.0)),
                // Apart: a zoom in, by 200 over 100.
                (0.1, Moved, 1, v(60.0, 100.0)),
                (0.1, Moved, 2, v(260.0, 100.0)),
                (0.2, Ended, 2, v(260.0, 100.0)),
                (0.25, Moved, 1, v(10.0, 10.0)),
                (0.3, Ended, 1, v(10.0, 10.0)),
            ],
            SwipeRole::Navigate,
        );
        let gestures: Vec<ViewGesture> = out
            .iter()
            .filter_map(|o| match o {
                Out::Gesture(g) => Some(*g),
                _ => None,
            })
            .collect();
        let pan: Vec2 = gestures.iter().map(|g| g.pan).sum();
        let zoom: f32 = gestures.iter().map(|g| g.zoom).product();
        assert_eq!(pan, v(10.0, 0.0));
        assert!((zoom - 2.0).abs() < 1e-5, "{zoom}");
        assert!(gestures.iter().all(|g| g.rotate == Vec2::ZERO));
        assert_eq!(gestures.last().unwrap().at, v(160.0, 100.0));
        assert!(
            !out.iter()
                .any(|o| matches!(o, Out::Press(..) | Out::Release(..) | Out::Scroll(..)))
        );
        assert!(!f.any());
        // And the fingers are done: the next is a tap.
        let out = run(
            &mut f,
            &[(1.0, Started, 3, v(5.0, 5.0)), (1.1, Ended, 3, v(5.0, 5.0))],
            SwipeRole::Navigate,
        );
        assert_eq!(out[2], Out::Press(v(5.0, 5.0), P));
    }

    /// A second finger while the first drags with the left button doesn't take the drag away,
    /// and a touch taken away lets go without a click.
    #[test]
    fn a_drag_keeps_its_finger_and_a_cancelled_touch_clicks_nothing() {
        let mut f = Fingers::default();
        let out = run(
            &mut f,
            &[
                (0.0, Started, 1, v(10.0, 10.0)),
                (0.1, Moved, 1, v(40.0, 10.0)),
                (0.2, Started, 2, v(200.0, 200.0)),
                (0.3, Moved, 2, v(220.0, 200.0)),
                (0.4, Moved, 1, v(60.0, 10.0)),
                (0.5, Ended, 2, v(220.0, 200.0)),
                (0.6, Canceled, 1, v(60.0, 10.0)),
            ],
            SwipeRole::Drag,
        );
        assert_eq!(
            out,
            [
                Out::Move(v(10.0, 10.0)),
                Out::Frame,
                Out::Press(v(10.0, 10.0), P),
                Out::Frame,
                Out::Move(v(40.0, 10.0)),
                Out::Move(v(60.0, 10.0)),
                Out::Move(v(60.0, 10.0)),
                Out::Cancel(v(60.0, 10.0)),
                Out::Frame,
            ]
        );
        assert!(!f.any());
        let out = run(
            &mut f,
            &[
                (1.0, Started, 1, v(10.0, 10.0)),
                (1.1, Canceled, 1, v(10.0, 10.0)),
            ],
            SwipeRole::Drag,
        );
        assert_eq!(out, [Out::Move(v(10.0, 10.0)), Out::Frame]);
    }
    /// A finger's scroll is in logical pixels already; a touchpad's is in the screen's own.
    #[test]
    fn a_fingers_scroll_goes_as_far_as_the_finger() {
        let mut state = ScrollState {
            scale: 2.0,
            guess: false,
            ..Default::default()
        };
        assert_eq!(state.pixels(Pixel, 0.0, -60.0, 24.0), v(0.0, -30.0));
        assert_eq!(state.pixels(Line, 0.0, -2.0, 24.0), v(0.0, -48.0));
        state.from_touch = true;
        assert_eq!(state.pixels(Pixel, 0.0, -60.0, 24.0), v(0.0, -60.0));
        // Over a view that reads scrolls (a node graph, a panel's view) it moves what is
        // under it, whatever a touchpad's swipe is set to do.
        for swipe in [Swipe::Rotate, Swipe::Pan, Swipe::Zoom] {
            let settings = settings(swipe, ScrollDevice::Wheel);
            assert_eq!(
                state.intent(&settings, Pixel, 12.0, -60.0),
                ScrollIntent::Pan(v(12.0, -60.0))
            );
        }
    }

    /// The pointer's input a frame of the gesture layer writes.
    fn frame(app: &mut App) -> Vec<PointerAction> {
        app.update();
        let out: Vec<_> = app
            .world_mut()
            .resource_mut::<Messages<PointerInput>>()
            .drain()
            .map(|p| p.action)
            .collect();
        out
    }

    fn touch(app: &mut App, phase: TouchPhase, x: f32) {
        let window = app
            .world_mut()
            .query_filtered::<Entity, With<PrimaryWindow>>()
            .single(app.world())
            .unwrap();
        app.world_mut().write_message(TouchInput {
            phase,
            position: v(x, 100.0),
            window,
            force: None,
            id: 7,
        });
    }

    /// What a finger does after it lands waits for the next frame, when the app has said
    /// what is under it: here a slow frame brings the landing and the moves together, the
    /// app then says "a drag is a tool's", and the moves are the left button's.
    #[test]
    fn what_a_finger_does_waits_for_what_it_landed_on() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, GesturePlugin));
        app.world_mut().spawn((Window::default(), PrimaryWindow));
        app.update();
        touch(&mut app, TouchPhase::Started, 100.0);
        touch(&mut app, TouchPhase::Moved, 130.0);
        touch(&mut app, TouchPhase::Moved, 160.0);
        // The frame it lands: the pointer goes there, and nothing else.
        let first = frame(&mut app);
        assert!(
            matches!(first[..], [PointerAction::Move { .. }]),
            "{first:?}"
        );
        assert_eq!(
            app.world().resource::<Touching>().fingers.landed(),
            Some(v(100.0, 100.0))
        );
        *app.world_mut().resource_mut::<SwipeRole>() = SwipeRole::Drag;
        let second = frame(&mut app);
        assert!(
            matches!(second[..], [PointerAction::Press(PointerButton::Primary)]),
            "{second:?}"
        );
        let third = frame(&mut app);
        assert!(
            matches!(
                third[..],
                [PointerAction::Move { .. }, PointerAction::Move { .. }]
            ),
            "{third:?}"
        );
        touch(&mut app, TouchPhase::Ended, 160.0);
        let last = frame(&mut app);
        assert!(
            matches!(
                last[..],
                [
                    PointerAction::Move { .. },
                    PointerAction::Release(PointerButton::Primary)
                ]
            ),
            "{last:?}"
        );
        assert!(!app.world().resource::<Touching>().fingers.any());
    }

    /// A finger dragged where a drag scrolls: scrolls in logical pixels, marked as a
    /// finger's, the way the finger goes.
    #[test]
    fn a_finger_scrolls_what_is_under_it() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, GesturePlugin));
        app.world_mut().spawn((Window::default(), PrimaryWindow));
        app.update();
        touch(&mut app, TouchPhase::Started, 100.0);
        frame(&mut app);
        touch(&mut app, TouchPhase::Moved, 70.0);
        let out = frame(&mut app);
        assert!(
            matches!(
                out[..],
                [PointerAction::Scroll {
                    unit: Pixel,
                    x: -30.0,
                    y: 0.0,
                    ..
                }]
            ),
            "{out:?}"
        );
        assert!(app.world().resource::<ScrollState>().from_touch);
        // The next frame's scrolls are whoever's they are again.
        frame(&mut app);
        assert!(!app.world().resource::<ScrollState>().from_touch);
    }
}
