//! The app's side of touchpads and touch screens (`cadrs_ui::gesture`, issues #230 and #305):
//! the preferences a scroll is read by, Ctrl and Shift as the window system gives them (a
//! pinch on a touchpad comes as Ctrl with a scroll and no key pressed, in a browser and on
//! Windows), what one finger dragged on a touch screen does where it is, and the ring that
//! shows a finger is held.
//!
//! What a finger dragged does ([`cadrs_ui::gesture::SwipeRole`]):
//! - over the 3D view, it rotates it, as a touch screen's 3D views do everywhere;
//! - but where a drag is a tool's, it is the left button: a sketch being edited, a flat view
//!   (a drawing's sheet, a board, a schematic), the zoom window, a finger that lands on a
//!   handle made to be dragged (a manipulator arrow, the assembly's triad), and in an assembly
//!   one that lands on a part (which it drags);
//! - anywhere else it scrolls what is under it.
//!
//! A finger held still first is the left button anywhere (a dialog's arrow, a slider).

use bevy::ecs::message::{MessageCursor, Messages};
use bevy::picking::Pickable;
use bevy::picking::hover::HoverMap;
use bevy::prelude::*;
use cadrs_core::preferences::{ScrollDevice, TouchpadSwipe};
use cadrs_ui::gesture::{
    GestureSettings, GestureSystems, ScrollIntent, ScrollState, SwipeRole, TouchHeld, Touching,
};

use crate::camera::ViewState;
use crate::preferences_ui::LocalPreferences;
use crate::viewport::{ActiveKind, ViewportArea, ViewportRect, ViewportView};

pub struct GesturesPlugin;

impl Plugin for GesturesPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(First, window_modifiers.before(GestureSystems))
            .add_systems(Update, (apply_settings, show_held))
            // (At the frame's end: what the pointer is on, a handle that lit up under it, is
            // this frame's.)
            .add_systems(Last, swipe_role);
    }
}

/// The preferences in the gesture layer's own terms.
pub fn settings_of(p: &cadrs_core::preferences::Preferences) -> GestureSettings {
    GestureSettings {
        swipe: match p.touchpad_swipe {
            TouchpadSwipe::Rotate => cadrs_ui::gesture::Swipe::Rotate,
            TouchpadSwipe::Pan => cadrs_ui::gesture::Swipe::Pan,
            TouchpadSwipe::Zoom => cadrs_ui::gesture::Swipe::Zoom,
        },
        device: match p.scroll_device {
            ScrollDevice::Automatic => cadrs_ui::gesture::ScrollDevice::Automatic,
            ScrollDevice::Wheel => cadrs_ui::gesture::ScrollDevice::Wheel,
            ScrollDevice::Touchpad => cadrs_ui::gesture::ScrollDevice::Touchpad,
        },
        invert_wheel: p.invert_wheel_zoom,
    }
}

fn apply_settings(prefs: Res<LocalPreferences>, mut settings: ResMut<GestureSettings>) {
    let want = settings_of(&prefs.0);
    if *settings != want {
        *settings = want;
    }
}

/// Ctrl and Shift for the scrolls: the keys held, or what the window system says is held (a
/// pinch's Ctrl is no key's). Command counts as Ctrl: it is what zooms on a Mac.
fn window_modifiers(
    raw: Option<Res<Messages<bevy::winit::RawWinitWindowEvent>>>,
    mut read: Local<MessageCursor<bevy::winit::RawWinitWindowEvent>>,
    mut said: Local<(bool, bool)>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    mut state: ResMut<ScrollState>,
) {
    if let Some(raw) = raw {
        for ev in read.read(&raw) {
            if let winit::event::WindowEvent::ModifiersChanged(mods) = &ev.event {
                let m = mods.state();
                *said = (m.control_key() || m.super_key(), m.shift_key());
            }
        }
    }
    let held = |codes: [KeyCode; 2]| keys.as_ref().is_some_and(|k| k.any_pressed(codes));
    let ctrl = said.0
        || held([KeyCode::ControlLeft, KeyCode::ControlRight])
        || held([KeyCode::SuperLeft, KeyCode::SuperRight]);
    let shift = said.1 || held([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    if (state.ctrl, state.shift) != (ctrl, shift) {
        state.ctrl = ctrl;
        state.shift = shift;
    }
}

/// What one finger dragged does where it landed (the module's notes). Worked out while a
/// finger is down and has done nothing yet: the pointer is where it landed.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn swipe_role(
    touching: Res<Touching>,
    hover: Res<HoverMap>,
    q_area: Query<Entity, With<ViewportArea>>,
    kind: Option<Res<ActiveKind>>,
    eda2d: Option<Res<crate::eda_area::Eda2d>>,
    sketch: Option<Res<crate::sketch::SketchSession>>,
    zoom_window: Option<Res<crate::view_options::ZoomWindow>>,
    (parts, view, rect): (
        Option<Res<crate::parts::PartCache>>,
        Option<Res<ViewportView>>,
        Option<Res<ViewportRect>>,
    ),
    (q_arrows, triad): (
        Query<&crate::manipulator::Arrow3d>,
        Option<Res<crate::assembly::triad::Triad>>,
    ),
    mut role: ResMut<SwipeRole>,
) {
    let Some(at) = touching.fingers.landed() else {
        return;
    };
    let on_a_handle =
        || q_arrows.iter().any(|a| a.hot) || triad.as_ref().is_some_and(|t| t.hover.is_some());
    let over = crate::viewport::pointer_over_viewport(&hover, &q_area);
    let flat = kind.as_deref().is_some_and(|k| k.is_flat()) || eda2d.is_some_and(|e| e.flat());
    let on_a_part = || {
        let (Some(parts), Some(view), Some(rect)) = (&parts, &view, &rect) else {
            return false;
        };
        crate::parts::pick_scene(
            parts,
            &view.view,
            rect.offset(at),
            crate::assembly::pick_filter(),
        )
        .is_some_and(|p| p.part().is_some())
    };
    let want = if !over {
        SwipeRole::Scroll
    } else if flat
        || sketch.is_some()
        || zoom_window.is_some()
        || on_a_handle()
        || (kind.as_deref() == Some(&ActiveKind::Assembly) && on_a_part())
    {
        SwipeRole::Drag
    } else {
        SwipeRole::Navigate
    };
    if *role != want {
        *role = want;
    }
}

/// A view in a panel of its own (the repair dialog's, the sheet metal table's flat pattern)
/// scrolled: a wheel zooms it about the pointer; fingers on a touchpad rotate, pan or pinch it.
/// `cursor` is from the view's centre.
pub fn scroll_view(view: &mut ViewState, intent: ScrollIntent, cursor: Vec2) {
    match intent {
        ScrollIntent::Wheel(lines) => view.wheel(lines, cursor),
        ScrollIntent::Zoom(zoom) => view.zoom_at(zoom, cursor),
        ScrollIntent::Pan(by) => view.pan(by),
        ScrollIntent::Rotate(by) => view.orbit(by),
    }
}

/// The ring round a finger held still on a touch screen: lifted there it is a right-click,
/// dragged from there the left button.
#[derive(Component)]
struct HeldRing;

/// The ring's size (logical px): wider than the finger over it.
const RING: f32 = 72.0;

fn show_held(
    held: Res<TouchHeld>,
    theme: Option<Res<cadrs_ui::Theme>>,
    q_ring: Query<Entity, With<HeldRing>>,
    mut commands: Commands,
) {
    if !held.is_changed() {
        return;
    }
    for e in &q_ring {
        commands.entity(e).try_despawn();
    }
    let (Some(at), Some(theme)) = (held.0, theme) else {
        return;
    };
    commands.spawn((
        Name::new("touch-held"),
        HeldRing,
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(at.x - RING / 2.0),
            top: Val::Px(at.y - RING / 2.0),
            width: Val::Px(RING),
            height: Val::Px(RING),
            border: UiRect::all(Val::Px(3.0)),
            border_radius: BorderRadius::MAX,
            ..default()
        },
        BorderColor::all(theme.primary),
        GlobalZIndex(cadrs_ui::z::TOOLTIP),
        Pickable::IGNORE,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_core::preferences::Preferences;

    /// The preferences reach the gesture layer, each choice as itself.
    #[test]
    fn the_preferences_are_the_gesture_layers_settings() {
        let mut p = Preferences::default();
        assert_eq!(settings_of(&p), GestureSettings::default());
        p.touchpad_swipe = TouchpadSwipe::Pan;
        p.scroll_device = ScrollDevice::Touchpad;
        p.invert_wheel_zoom = true;
        let s = settings_of(&p);
        assert_eq!(s.swipe, cadrs_ui::gesture::Swipe::Pan);
        assert_eq!(s.device, cadrs_ui::gesture::ScrollDevice::Touchpad);
        assert!(s.invert_wheel);
        p.touchpad_swipe = TouchpadSwipe::Zoom;
        p.scroll_device = ScrollDevice::Wheel;
        let s = settings_of(&p);
        assert_eq!(s.swipe, cadrs_ui::gesture::Swipe::Zoom);
        assert_eq!(s.device, cadrs_ui::gesture::ScrollDevice::Wheel);
    }

    /// A view in a panel of its own: a wheel zooms, fingers pan, rotate and pinch.
    #[test]
    fn a_panels_view_is_scrolled_as_the_main_one() {
        let start = ViewState::default();
        let mut v = start;
        scroll_view(&mut v, ScrollIntent::Wheel(1.0), Vec2::ZERO);
        assert!(v.scale < start.scale);
        let mut v = start;
        scroll_view(&mut v, ScrollIntent::Zoom(2.0), Vec2::ZERO);
        assert!((v.scale - start.scale / 2.0).abs() < 1e-6);
        let mut v = start;
        scroll_view(&mut v, ScrollIntent::Pan(Vec2::new(30.0, 0.0)), Vec2::ZERO);
        assert!(v.focus != start.focus && v.rotation() == start.rotation());
        let mut v = start;
        scroll_view(
            &mut v,
            ScrollIntent::Rotate(Vec2::new(30.0, 0.0)),
            Vec2::ZERO,
        );
        assert!(v.rotation() != start.rotation());
    }
    /// The ring is there while a finger is held, where the finger is, and gone after.
    #[test]
    fn a_held_finger_has_its_ring() {
        let mut app = App::new();
        app.init_resource::<TouchHeld>()
            .init_resource::<cadrs_ui::Theme>()
            .add_systems(Update, show_held);
        let rings = |app: &mut App| {
            let mut q = app
                .world_mut()
                .query_filtered::<(&Name, &Node), With<HeldRing>>();
            q.iter(app.world())
                .map(|(n, node)| (n.to_string(), node.left, node.top))
                .collect::<Vec<_>>()
        };
        app.update();
        assert!(rings(&mut app).is_empty());
        app.world_mut().resource_mut::<TouchHeld>().0 = Some(Vec2::new(300.0, 200.0));
        app.update();
        let middle = RING / 2.0;
        assert_eq!(
            rings(&mut app),
            [(
                "touch-held".to_string(),
                Val::Px(300.0 - middle),
                Val::Px(200.0 - middle)
            )]
        );
        app.world_mut().resource_mut::<TouchHeld>().0 = None;
        app.update();
        assert!(rings(&mut app).is_empty());
    }
}
