//! A slim vertical scrollbar for a scroll area, like gpui-component's `Scrollbar`: a 5 px
//! rounded thumb over the content's right edge, with no track drawn and no steppers. Built on
//! Bevy's headless [`Scrollbar`] widget, so dragging the thumb and clicking the track work.
//!
//! The scrollbar hides itself while the content fits.

use bevy::prelude::*;
use bevy::ui::ScrollPosition;
use bevy::ui_widgets::{ControlOrientation, Scrollbar, ScrollbarThumb};

use crate::theme::Theme;

pub struct ScrollbarPlugin;

impl Plugin for ScrollbarPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            (hide_unneeded, sync_gutters).after(bevy::ui::UiSystems::Layout),
        )
        .add_observer(on_wheel)
        .add_observer(on_wheel_sideways)
        .add_observer(on_wheel_strip);
    }
}

/// A scrollbar spawned by [`vertical_scrollbar`] or [`horizontal_scrollbar`].
#[derive(Component, Debug, Clone, Copy)]
pub struct SlimScrollbar {
    pub target: Entity,
}

/// On a scroll area whose rows run to its right edge: while its content overflows (the
/// scrollbar shows), this much right padding (px) keeps the rows' ends clear of the scrollbar;
/// while it fits, none, so the rows keep their width.
#[derive(Component, Debug, Clone, Copy)]
pub struct ScrollGutter(pub f32);

fn sync_gutters(mut q: Query<(&ScrollGutter, &ComputedNode, &mut Node)>) {
    for (g, computed, mut node) in &mut q {
        let overflows = computed.content_size().y > computed.size().y + 0.5;
        let want = Val::Px(if overflows { g.0 } else { 0.0 });
        if node.padding.right != want {
            node.padding.right = want;
        }
    }
}

/// A scroll area (`overflow: scroll` on y) that the mouse wheel scrolls: the wheel over it or
/// anything in it moves its [`ScrollPosition`], within its content.
#[derive(Component, Debug, Clone, Copy, Default)]
#[require(ScrollPosition)]
pub struct WheelScroll;

fn on_wheel(
    mut ev: On<PointerScroll>,
    mut q: Query<(&ComputedNode, &mut ScrollPosition), With<WheelScroll>>,
    scrolls: crate::gesture::Scrolls,
) {
    let Ok((node, mut pos)) = q.get_mut(ev.entity) else {
        return;
    };
    ev.propagate(false);
    // (A touchpad's and a finger's scroll: the list goes as far as the fingers do, whatever
    // the screen's and the interface's scale.)
    let dy = scrolls.pixels(ev.unit, ev.x, ev.y, 24.0).y;
    let max = (node.content_size().y - node.size().y).max(0.0) * node.inverse_scale_factor();
    let y = (pos.y - dy).clamp(0.0, max);
    if pos.y != y {
        pos.y = y;
    }
}

/// A scroll area that scrolls sideways (`overflow: scroll` on x): a sideways wheel (a
/// trackpad's), or Shift with the wheel, over it moves its [`ScrollPosition`]; the plain wheel
/// goes on to what is around it (a list that scrolls down, a canvas that zooms).
#[derive(Component, Debug, Clone, Copy, Default)]
#[require(ScrollPosition)]
pub struct WheelScrollX;

fn on_wheel_sideways(
    mut ev: On<PointerScroll>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    mut q: Query<(&ComputedNode, &mut ScrollPosition), With<WheelScrollX>>,
    scrolls: crate::gesture::Scrolls,
) {
    let Ok((node, mut pos)) = q.get_mut(ev.entity) else {
        return;
    };
    let shift = keys.is_some_and(|k| k.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]));
    let d = if ev.x != 0.0 {
        ev.x
    } else if shift {
        ev.y
    } else {
        return;
    };
    ev.propagate(false);
    let dx = scrolls.pixels(ev.unit, d, 0.0, 24.0).x;
    let max = (node.content_size().x - node.size().x).max(0.0) * node.inverse_scale_factor();
    let x = (pos.x - dx).clamp(0.0, max);
    if pos.x != x {
        pos.x = x;
    }
}

/// A strip that scrolls sideways and has nothing in it that scrolls any other way (a toolbar
/// wider than its window): the wheel over it, either way, a touchpad's two fingers and a
/// finger dragged along it move its [`ScrollPosition`]. While its content fits, the scroll
/// goes on to what is around it.
#[derive(Component, Debug, Clone, Copy, Default)]
#[require(ScrollPosition)]
pub struct WheelScrollStrip;

fn on_wheel_strip(
    mut ev: On<PointerScroll>,
    mut q: Query<(&ComputedNode, &mut ScrollPosition), With<WheelScrollStrip>>,
    scrolls: crate::gesture::Scrolls,
) {
    let Ok((node, mut pos)) = q.get_mut(ev.entity) else {
        return;
    };
    let max = (node.content_size().x - node.size().x).max(0.0) * node.inverse_scale_factor();
    if max <= 0.0 {
        return;
    }
    ev.propagate(false);
    let by = scrolls.pixels(ev.unit, ev.x, ev.y, 24.0);
    // (A finger takes the strip the way it goes itself; a wheel has one way to turn.)
    let d = if by.x != 0.0 || scrolls.finger() {
        by.x
    } else {
        by.y
    };
    let x = (pos.x - d).clamp(0.0, max);
    if pos.x != x {
        pos.x = x;
    }
}

/// Marks a [`SlimScrollbar`] that scrolls sideways.
#[derive(Component, Debug, Clone, Copy)]
struct Horizontal;

/// A slim horizontal scrollbar for `target` (a node with `overflow: scroll` on x), positioned
/// absolutely along the bottom edge of its parent, over the content (a wide table in a narrow
/// panel). It hides while the content fits. Name it with `name`.
pub fn horizontal_scrollbar(name: &str, target: Entity) -> impl Bundle {
    (
        Name::new(name.to_string()),
        SlimScrollbar { target },
        Horizontal,
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(2.0),
            right: Val::Px(2.0),
            bottom: Val::Px(1.0),
            height: Val::Px(8.0),
            ..default()
        },
        Scrollbar::new(target, ControlOrientation::Horizontal, 24.0),
        children![(
            Name::new(format!("{name}-thumb")),
            ScrollbarThumb {
                border_radius: BorderRadius::all(Val::Px(3.0)),
                border: UiRect::ZERO,
            },
            BackgroundColor(Color::srgba_u8(0x80, 0x80, 0x80, 0xb0)),
        )],
    )
}

/// A vertical scrollbar for `target` (a node with `overflow: scroll_y` and `ScrollArea`),
/// positioned absolutely along the right edge of its parent. Name it with `name`.
pub fn vertical_scrollbar(theme: &Theme, name: &str, target: Entity) -> impl Bundle {
    (
        Name::new(name.to_string()),
        SlimScrollbar { target },
        // Clear of a rounded panel's corners.
        Node {
            position_type: PositionType::Absolute,
            right: Val::Px(2.0),
            top: Val::Px(6.0),
            bottom: Val::Px(6.0),
            width: Val::Px(8.0),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            ..default()
        },
        children![(
            Name::new(format!("{name}-track")),
            Node {
                flex_grow: 1.0,
                width: Val::Px(5.0),
                ..default()
            },
            Scrollbar::new(target, ControlOrientation::Vertical, 24.0),
            children![(
                Name::new(format!("{name}-thumb")),
                ScrollbarThumb {
                    border_radius: BorderRadius::all(Val::Px(2.5)),
                    border: UiRect::ZERO,
                },
                BackgroundColor(theme.scrollbar_thumb),
            )],
        )],
    )
}

fn hide_unneeded(
    mut q: Query<(&SlimScrollbar, Has<Horizontal>, &mut Visibility)>,
    q_target: Query<&ComputedNode>,
) {
    for (bar, horizontal, mut vis) in &mut q {
        let Ok(node) = q_target.get(bar.target) else {
            continue;
        };
        let overflows = if horizontal {
            node.content_size().x > node.size().x + 0.5
        } else {
            node.content_size().y > node.size().y + 0.5
        };
        vis.set_if_neq(if overflows {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}
