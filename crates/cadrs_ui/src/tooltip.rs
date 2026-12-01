//! Tooltips, modeled on gpui-component's `Tooltip` (which can carry a key binding) and styled
//! like Onshape's: a small light blue-grey label (`#d3dae4`, `#333` text, 2 px radius, 12 px
//! text) that appears below the hovered element after [`Theme::tooltip_delay`]. A shortcut is
//! shown after the text as keycaps (`Undo` `ctrl` `z`).
//!
//! - `Tooltip::new("Line (L)")` splits a trailing shortcut in parentheses into keycaps, so
//!   builders can keep writing tooltips the way they read.
//! - Pressing the element hides its tooltip until the pointer leaves it (as in GPUI).
//! - The delay starts over whenever the element under the pointer changes, including when the
//!   UI changes under a pointer that stays still (a toolbar rebuilt after a click).
//! - [`Tooltip::detail`] says more for a pointer that stays ([`Theme::tooltip_detail_delay`]):
//!   the label grows into a card with the tool's name, its shortcut and a few lines about it
//!   (a toolbar button's, from the documentation: [`crate::TooltipDetails`]). The card is a
//!   panel with a notch pointing at its element; it stays while the pointer is on it, and for
//!   a moment after the pointer left the element, so it can be reached and read.
//! - [`Tooltip::error`] explains why something failed (a feature-list row in error): white,
//!   with a red accent and dark text, left-aligned under its element and wrapped to the
//!   element's width, so it stays inside the panel the element is in.

use std::time::Duration;

use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::FontWeight;
use bevy::ui::{InteractionDisabled, Pressed, UiGlobalTransform, UiTransform, Val2};
use bevy::ui_widgets::{Activate, Button as WidgetButton, observe};

use crate::style::KeepHover;
use crate::theme::Theme;
use crate::z;

pub struct TooltipPlugin;

impl Plugin for TooltipPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TooltipState>()
            .add_systems(
                PostUpdate,
                (
                    detail_tool_menu_items,
                    detail_new_tool_tooltips,
                    update_tooltips,
                )
                    .chain()
                    .before(bevy::ui::UiSystems::Prepare),
            )
            .add_systems(
                PostUpdate,
                (keep_on_screen, place_notch)
                    .chain()
                    .after(bevy::ui::UiSystems::Layout),
            );
    }
}

/// The items of a menu that opened under a toolbar button ([`crate::menu::HoverMenu`]) are the
/// button's tools: each gets its tool's detail as a card beside the menu
/// ([`crate::button::TooltipDetails`], by the item's name and label), where the button's own
/// card can't be (the menu is there).
#[allow(clippy::type_complexity)]
fn detail_tool_menu_items(
    q_new: Query<
        (Entity, &Name, &crate::menu::MenuItemLabel),
        (Added<crate::menu::MenuItemLabel>, Without<Tooltip>),
    >,
    q_parents: Query<&ChildOf>,
    q_hover_menus: Query<&crate::menu::HoverMenuAnchor>,
    q_buttons: Query<(&Name, Option<&Tooltip>)>,
    details: Option<Res<crate::button::TooltipDetails>>,
    mut commands: Commands,
) {
    let Some(details) = details else {
        return;
    };
    for (e, name, label) in &q_new {
        let Some(menu) = q_parents
            .iter_ancestors(e)
            .find_map(|a| q_hover_menus.get(a).ok())
        else {
            continue;
        };
        // The item's own tool, else what is said of the button whose menu it is in (a menu of
        // one tool's ways: a drawing's dimensions).
        let own = (details.0)(name.as_str(), &label.0);
        let Some(detail) = own.or_else(|| {
            let (button, tooltip) = q_buttons.get(menu.button).ok()?;
            (details.0)(button.as_str(), tooltip.map_or("", |t| t.text.as_str()))
        }) else {
            continue;
        };
        let mut tooltip = Tooltip::new(label.0.clone()).detail(detail.text).aside();
        tooltip.link = detail.link;
        commands
            .entity(e)
            .try_insert((crate::button::ToolTooltip, tooltip));
    }
}

/// A tool button whose tooltip was replaced (a button that holds several tools names the last
/// used; a drawing's Update says whether it is out of date) gets the new tool's detail, as its
/// first tooltip did ([`crate::button::TooltipDetails`]).
#[allow(clippy::type_complexity)]
fn detail_new_tool_tooltips(
    mut q: Query<(&Name, &mut Tooltip), (Changed<Tooltip>, With<crate::button::ToolTooltip>)>,
    details: Option<Res<crate::button::TooltipDetails>>,
) {
    let Some(details) = details else {
        return;
    };
    for (name, mut tooltip) in &mut q {
        if tooltip.detail.is_some() || tooltip.style != TooltipStyle::Label {
            continue;
        }
        // (Only written where there is something to add: a write is a change.)
        if let Some(detail) = (details.0)(name.as_str(), &tooltip.text) {
            tooltip.detail = Some(detail.text);
            tooltip.link = detail.link;
        }
    }
}

/// Shows `text` (and `shortcut` as keycaps) in a tooltip while the entity is hovered.
#[derive(Component, Clone, Debug, PartialEq)]
#[require(Hovered)]
pub struct Tooltip {
    pub text: String,
    /// Keys like `Ctrl+Z` or `Shift+S`, shown as keycaps.
    pub shortcut: Option<String>,
    pub style: TooltipStyle,
    /// More about the element, shown under its label once the pointer has stayed on it
    /// ([`Tooltip::detail`]); a [`TooltipStyle::Label`]'s only.
    pub detail: Option<String>,
    /// Where more about the element is ([`Tooltip::link`]): the detail card's "?" opens it.
    pub link: Option<String>,
    /// For an element that says its own name already and has others under it (a menu's item):
    /// no label, and the detail card comes beside the element, not under it
    /// ([`Tooltip::aside`]).
    pub aside: bool,
}

/// The "?" of a tooltip's detail card was clicked: open this address (the app does, in the
/// user's browser).
#[derive(Event, Clone, Debug, PartialEq, Eq)]
pub struct TooltipLink(pub String);

/// How a tooltip looks and where it goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TooltipStyle {
    /// A small label centered below the element.
    #[default]
    Label,
    /// An error message: left-aligned below the element, wrapped to its width, white with a red
    /// accent.
    Error,
    /// An information card (a list row's details, several lines): dark like the labels, with a
    /// shadow, beside the element (to its right, top-aligned), so it doesn't cover the rows below.
    Card,
    /// A small label beside the element (to its right, centred on it), so it doesn't cover the
    /// rows below: a feature-list row's status ("Sketch 4 (Hidden) is not fully defined").
    Beside,
    /// An error message beside its element (to its right, top-aligned), so it covers neither
    /// the rows nor the section headers below: a dialog field's out-of-range value.
    ErrorBeside,
    /// A help card (P3.9: the feature filter's prefixes): white, left-aligned below the element.
    /// The first line of the text is its title; each later line is a row (not wrapped), and a
    /// tab splits a row into a bold term and its description.
    Help,
}

impl Tooltip {
    /// A tooltip; a trailing shortcut in parentheses ("Line (L)", "Undo (Ctrl+Z)") becomes its
    /// keycaps.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        match split_shortcut(&text) {
            Some((t, k)) => Self {
                text: t.to_string(),
                shortcut: Some(k.to_string()),
                style: TooltipStyle::Label,
                detail: None,
                link: None,
                aside: false,
            },
            None => Self {
                text,
                shortcut: None,
                style: TooltipStyle::Label,
                detail: None,
                link: None,
                aside: false,
            },
        }
    }

    /// An error message (see [`TooltipStyle::Error`]).
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            shortcut: None,
            style: TooltipStyle::Error,
            detail: None,
            link: None,
            aside: false,
        }
    }

    /// An error message beside its element (see [`TooltipStyle::ErrorBeside`]).
    pub fn error_beside(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            shortcut: None,
            style: TooltipStyle::ErrorBeside,
            detail: None,
            link: None,
            aside: false,
        }
    }

    /// An information card (see [`TooltipStyle::Card`]).
    pub fn card(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            shortcut: None,
            style: TooltipStyle::Card,
            detail: None,
            link: None,
            aside: false,
        }
    }

    /// A label beside its element (see [`TooltipStyle::Beside`]).
    pub fn beside(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            shortcut: None,
            style: TooltipStyle::Beside,
            detail: None,
            link: None,
            aside: false,
        }
    }

    /// A help card (see [`TooltipStyle::Help`]).
    pub fn help(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            shortcut: None,
            style: TooltipStyle::Help,
            detail: None,
            link: None,
            aside: false,
        }
    }

    /// More about the element, for a pointer that stays on it: paragraphs (a blank line between
    /// them) and `- ` list items, with `**bold**` terms, as the documentation writes them
    /// ([`detail_blocks`]). The label then grows into a card.
    pub fn detail(mut self, text: impl Into<String>) -> Self {
        let text = text.into();
        self.detail = (!text.trim().is_empty()).then_some(text);
        self
    }

    /// Where more about the element is (an address): the detail card gets a "?" that opens
    /// it ([`TooltipLink`]).
    pub fn link(mut self, url: impl Into<String>) -> Self {
        self.link = Some(url.into());
        self
    }

    /// Shows only the detail card, beside the element (see the `aside` field).
    pub fn aside(mut self) -> Self {
        self.aside = true;
        self
    }

    /// Whether `other` says the same on its label: the same text, keys and style. (A tool
    /// button's tooltip gets its detail after it is made, so a tooltip made anew to compare
    /// with the one in place never equals it.)
    pub fn says_the_same(&self, other: &Tooltip) -> bool {
        self.text == other.text && self.shortcut == other.shortcut && self.style == other.style
    }

    /// Sets the shortcut explicitly.
    pub fn shortcut(mut self, keys: impl Into<String>) -> Self {
        self.shortcut = Some(keys.into());
        self
    }

    /// The keycaps of the shortcut: `Shift+S` → `["shift", "s"]`.
    pub fn keycaps(&self) -> Vec<String> {
        self.shortcut.as_deref().map(keycaps).unwrap_or_default()
    }
}

/// The keycaps for a shortcut: `Ctrl+Shift+Z` → `ctrl`, `shift`, `z`; `Alt+C` → `alt`, `c`.
pub fn keycaps(shortcut: &str) -> Vec<String> {
    shortcut
        .split('+')
        .map(|k| match k.trim() {
            "Esc" | "Escape" => "escape".to_string(),
            "Del" | "Delete" => "delete".to_string(),
            k => k.to_lowercase(),
        })
        .filter(|k| !k.is_empty())
        .collect()
}

/// Splits "Line (L)" into ("Line", "L") when the parenthesized part looks like a shortcut.
fn split_shortcut(text: &str) -> Option<(&str, &str)> {
    let body = text.strip_suffix(')')?;
    let open = body.rfind(" (")?;
    let (label, keys) = (&body[..open], &body[open + 2..]);
    const NAMED: [&str; 16] = [
        "Ctrl",
        "Shift",
        "Alt",
        "Enter",
        "Esc",
        "Escape",
        "Delete",
        "Del",
        "Space",
        "Tab",
        "Backspace",
        "Up",
        "Down",
        "Left",
        "Right",
        "Cmd",
    ];
    let ok = !keys.is_empty()
        && keys.split('+').all(|k| {
            let k = k.trim();
            (k.chars().count() == 1 && !k.chars().any(char::is_whitespace))
                || NAMED.contains(&k)
                || (k.starts_with('F') && k[1..].parse::<u8>().is_ok())
        });
    ok.then_some((label, keys))
}

/// The tooltip bubble currently on screen.
#[derive(Component)]
pub struct TooltipBubble;

/// The left edge (logical px) of the element a label bubble belongs to: a bubble that would run
/// off the window's left edge lines up with it instead (P3C.7: the drawing Update button's tooltip
/// sat at x = 5, over the left rail).
#[derive(Component, Clone, Copy)]
struct TooltipOwnerLeft(f32);

/// The top edge (logical px) of the element a bubble belongs to: a bubble that would run off the
/// window's bottom goes above the element instead (the tab bar's tooltips, at the window's foot).
#[derive(Component, Clone, Copy)]
struct TooltipOwnerTop(f32);

#[derive(Resource, Default)]
struct TooltipState {
    owner: Option<Entity>,
    hovered_for: Duration,
    bubble: Option<Entity>,
    /// Pressed while hovered: no tooltip until the pointer leaves.
    suppressed: Option<Entity>,
    /// When a bubble was last on screen ([`Time::elapsed`]): for [`WARM`] after it, the next
    /// element's shows at once.
    shown_at: Option<Duration>,
    /// The bubble on screen is the card with the element's detail.
    detailed: bool,
    /// How long the pointer has been off the card's element (and off the card).
    left_for: Duration,
    /// The element kept looking hovered ([`KeepHover`]) while the pointer is away at its card.
    held: Option<Entity>,
}

/// A detail card stays this long after the pointer left its element: time to cross to the
/// card, which stays while the pointer is on it.
const LINGER: Duration = Duration::from_millis(350);

/// After a tooltip showed, the next element hovered within this long shows its own without the
/// delay (#377): reading along a toolbar doesn't wait at every button.
const WARM: Duration = Duration::from_millis(700);

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn update_tooltips(
    mut commands: Commands,
    mut state: ResMut<TooltipState>,
    time: Res<Time>,
    theme: Res<Theme>,
    q_owners: Query<(
        Entity,
        &Tooltip,
        &Hovered,
        Has<InteractionDisabled>,
        Has<Pressed>,
        &ComputedNode,
        &UiGlobalTransform,
    )>,
    q_menus: Query<(), With<crate::menu::MenuDismissLayer>>,
    q_menu_items: Query<(), With<crate::menu::MenuItemState>>,
    q_cards: Query<&Hovered, With<TooltipBubble>>,
    q_hover_menus: Query<&crate::menu::HoverMenuAnchor>,
    // (Not there in an app without a window: a test's.)
    mut redraw: Option<ResMut<Messages<bevy::window::RequestRedraw>>>,
) {
    let menus_open = !q_menus.is_empty();
    let hovered = q_owners
        .iter()
        // While a menu is open only its own items' tooltips show.
        .filter(|(e, ..)| !menus_open || q_menu_items.contains(*e))
        // A button whose menu opened under the pointer has that menu where its tooltip would
        // be: the menu's items say what the button's tools are ([`detail_tool_menu_items`]).
        .filter(|(e, ..)| !q_hover_menus.iter().any(|m| m.button == *e))
        .filter(|(_, _, h, ..)| h.get())
        // Prefer the smallest hovered element (the innermost one).
        .min_by(|a, b| {
            let area = |n: &ComputedNode| n.size().x * n.size().y;
            area(a.5).total_cmp(&area(b.5))
        });

    let owner = hovered.as_ref().map(|h| h.0);
    if state.bubble.is_some() {
        state.shown_at = Some(time.elapsed());
    }
    // A tooltip's times run on frames, and an app that sleeps while nothing happens gives few:
    // it asks for the next one while a label or a card is still to come for the element under
    // the pointer, and while a card the pointer left is still to go.
    let coming = hovered.as_ref().is_some_and(|h| {
        state.suppressed != Some(h.0)
            && (state.bubble.is_none()
                || (h.1.detail.is_some() && h.1.style == TooltipStyle::Label && !state.detailed))
    });
    let going = state.detailed && state.bubble.is_some() && owner != state.owner;
    if (coming || going)
        && let Some(redraw) = redraw.as_mut()
    {
        redraw.write(bevy::window::RequestRedraw);
    }
    // A detail card is something to read: it stays while the pointer is on it, and for a
    // moment after the pointer left its element for nothing else (the way to the card).
    let mut stays = false;
    if owner == state.owner {
        state.left_for = Duration::ZERO;
    } else if state.detailed
        && let Some(card) = state.bubble
    {
        if q_cards.get(card).is_ok_and(|h| h.get()) {
            state.left_for = Duration::ZERO;
            stays = true;
        } else {
            state.left_for += time.delta();
            stays = owner.is_none() && state.left_for < LINGER;
        }
    }
    // The card's element looks hovered for as long: the card is still its own.
    let held = state.owner.filter(|_| stays);
    if held != state.held {
        if let Some(e) = state.held {
            commands.entity(e).try_remove::<KeepHover>();
        }
        if let Some(e) = held {
            commands.entity(e).try_insert(KeepHover);
        }
        state.held = held;
    }
    if stays {
        return;
    }
    if owner != state.owner {
        if let Some(b) = state.bubble.take() {
            commands.entity(b).try_despawn();
        }
        state.left_for = Duration::ZERO;
        state.owner = owner;
        state.hovered_for = Duration::ZERO;
        state.suppressed = None;
        state.detailed = false;
    }
    let Some((e, tooltip, _, _, pressed, node, transform)) = hovered else {
        return;
    };
    if pressed {
        state.suppressed = Some(e);
    }
    if state.suppressed == Some(e) {
        if let Some(b) = state.bubble.take() {
            commands.entity(b).try_despawn();
        }
        return;
    }
    state.hovered_for += time.delta();
    let warm = state
        .shown_at
        .is_some_and(|at| time.elapsed().saturating_sub(at) < WARM);
    // The label first; its detail once the pointer has stayed (the label's bubble then makes
    // way for the card).
    // (Going down a menu, the next item's card comes at once after the last one's.)
    let due = state.hovered_for >= theme.tooltip_detail_delay || (tooltip.aside && warm);
    let detail = (tooltip.style == TooltipStyle::Label && due)
        .then_some(tooltip.detail.as_deref())
        .flatten();
    if state.bubble.is_some() && detail.is_some() && !state.detailed {
        if let Some(b) = state.bubble.take() {
            commands.entity(b).try_despawn();
        }
    } else if state.bubble.is_some()
        || (!warm && state.hovered_for < theme.tooltip_delay)
        // (No label for an element that needs none: its card or nothing.)
        || (tooltip.aside && detail.is_none())
    {
        return;
    }

    let scale = node.inverse_scale_factor();
    let center = transform.translation * scale;
    let size = node.size() * scale;
    let t = &*theme;
    let text = tooltip.text.clone();
    let caps = tooltip.keycaps();
    let link = tooltip.link.clone();
    if tooltip.style == TooltipStyle::Card {
        let bubble = commands
            .spawn((
                Name::new("tooltip"),
                TooltipBubble,
                TooltipOwnerTop(center.y - size.y / 2.0),
                CardOwnerLeft(center.x - size.x / 2.0),
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(center.x + size.x / 2.0 + 8.0),
                    top: Val::Px(center.y - size.y / 2.0),
                    max_width: Val::Px(LABEL_MAX_WIDTH),
                    padding: UiRect::new(Val::Px(9.0), Val::Px(9.0), Val::Px(6.0), Val::Px(6.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    border_radius: BorderRadius::all(Val::Px(t.radius_sm)),
                    ..default()
                },
                // One look with the label tooltips (dark), only beside its element and on several lines.
                BackgroundColor(t.tooltip_background),
                BorderColor::all(t.tooltip_background),
                BoxShadow::new(
                    Color::srgba(0.0, 0.0, 0.0, 0.22),
                    Val::Px(0.0),
                    Val::Px(2.0),
                    Val::Px(0.0),
                    Val::Px(8.0),
                ),
                GlobalZIndex(z::TOOLTIP),
                Pickable::IGNORE,
            ))
            .with_children(|b| {
                b.spawn((
                    Text::new(text),
                    t.font(t.font_sm, FontWeight::NORMAL),
                    TextColor(t.tooltip_foreground),
                    TextLayout::new(
                        bevy::text::Justify::Left,
                        bevy::text::LineBreak::WordBoundary,
                    ),
                    Pickable::IGNORE,
                ));
            })
            .id();
        state.bubble = Some(bubble);
        return;
    }
    if tooltip.style == TooltipStyle::Help {
        let (left, top) = (center.x - size.x / 2.0, center.y + size.y / 2.0 + 4.0);
        let mut lines = text.lines();
        let title = lines.next().unwrap_or_default().to_string();
        let rows: Vec<(String, String)> = lines
            .map(|l| match l.split_once('\t') {
                Some((a, b)) => (a.to_string(), b.to_string()),
                None => (String::new(), l.to_string()),
            })
            .collect();
        let ink = Color::srgb_u8(0x1f, 0x23, 0x28);
        let muted = t.muted_foreground;
        let bubble = commands
            .spawn((
                Name::new("tooltip"),
                TooltipBubble,
                TooltipOwnerTop(center.y - size.y / 2.0),
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(left),
                    top: Val::Px(top),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(3.0),
                    padding: UiRect::new(Val::Px(10.0), Val::Px(10.0), Val::Px(7.0), Val::Px(8.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    border_radius: BorderRadius::all(Val::Px(t.radius_sm)),
                    ..default()
                },
                BackgroundColor(Color::WHITE),
                BorderColor::all(Color::srgb_u8(0xc3, 0xca, 0xd4)),
                BoxShadow::new(
                    Color::srgba(0.0, 0.0, 0.0, 0.18),
                    Val::Px(0.0),
                    Val::Px(2.0),
                    Val::Px(0.0),
                    Val::Px(6.0),
                ),
                GlobalZIndex(z::TOOLTIP),
                Pickable::IGNORE,
            ))
            .with_children(|b| {
                b.spawn((
                    Text::new(title),
                    t.font(t.font_sm, FontWeight::BOLD),
                    TextColor(ink),
                    Node {
                        margin: UiRect::bottom(Val::Px(2.0)),
                        ..default()
                    },
                    Pickable::IGNORE,
                ));
                for (term, what) in rows {
                    b.spawn((
                        Node {
                            column_gap: Val::Px(8.0),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|r| {
                        r.spawn((
                            Text::new(term),
                            t.font(t.font_sm, FontWeight::SEMIBOLD),
                            TextColor(ink),
                            TextLayout::no_wrap(),
                            Node {
                                width: Val::Px(104.0),
                                flex_shrink: 0.0,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ));
                        r.spawn((
                            Text::new(what),
                            t.font(t.font_sm, FontWeight::NORMAL),
                            TextColor(muted),
                            TextLayout::no_wrap(),
                            Pickable::IGNORE,
                        ));
                    });
                }
            })
            .id();
        state.bubble = Some(bubble);
        return;
    }
    if matches!(
        tooltip.style,
        TooltipStyle::Error | TooltipStyle::ErrorBeside
    ) {
        // Left-aligned under the element, a little in from its left edge, and no wider. A small
        // element, such as an icon, gets a 220 px bubble below and to the right of it, clear of
        // the icon itself (gpui-component's tooltips sit offset from what they explain).
        let small = size.x < 40.0;
        let inset = 20.0f32.min(size.x / 4.0);
        let beside = tooltip.style == TooltipStyle::ErrorBeside;
        let (left, top) = if beside {
            (center.x + size.x / 2.0 + 8.0, center.y - size.y / 2.0)
        } else if small {
            (center.x + size.x / 2.0 + 6.0, center.y + size.y / 2.0 + 8.0)
        } else {
            (
                center.x - size.x / 2.0 + inset,
                center.y + size.y / 2.0 + 4.0,
            )
        };
        let width = if small || beside {
            220.0
        } else {
            (size.x - inset).max(120.0)
        };
        let bubble = commands
            .spawn((
                Name::new("tooltip"),
                TooltipBubble,
                TooltipOwnerTop(center.y - size.y / 2.0),
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(left),
                    top: Val::Px(top),
                    width: Val::Px(width),
                    padding: UiRect::new(Val::Px(8.0), Val::Px(8.0), Val::Px(5.0), Val::Px(5.0)),
                    border: UiRect::new(Val::Px(3.0), Val::Px(1.0), Val::Px(1.0), Val::Px(1.0)),
                    border_radius: BorderRadius::all(Val::Px(t.radius_sm)),
                    ..default()
                },
                BackgroundColor(Color::WHITE),
                BorderColor {
                    left: t.feature_error,
                    ..BorderColor::all(Color::srgb_u8(0xc3, 0xca, 0xd4))
                },
                BoxShadow::new(
                    Color::srgba(0.0, 0.0, 0.0, 0.18),
                    Val::Px(0.0),
                    Val::Px(2.0),
                    Val::Px(0.0),
                    Val::Px(6.0),
                ),
                GlobalZIndex(z::TOOLTIP),
                Pickable::IGNORE,
            ))
            .with_children(|b| {
                b.spawn((
                    Text::new(text),
                    t.font(t.font_sm, FontWeight::MEDIUM),
                    TextColor(Color::srgb_u8(0x1f, 0x23, 0x28)),
                    // Wrapped to the bubble's width (the element's).
                    TextLayout::new(
                        bevy::text::Justify::Left,
                        bevy::text::LineBreak::WordBoundary,
                    ),
                    Pickable::IGNORE,
                ));
            })
            .id();
        state.bubble = Some(bubble);
        return;
    }
    if let Some(detail) = detail {
        // The card: under the element, centred on it like the label it grew from; or beside
        // it (a menu's item: under it are the menu's other items).
        let blocks = detail_blocks(detail);
        let beside = tooltip.aside;
        let (card_left, card_top, shift) = if beside {
            (
                center.x + size.x / 2.0 + NOTCH_REACH + 5.0,
                center.y - size.y / 2.0 - 10.0,
                0.0,
            )
        } else {
            (center.x, center.y + size.y / 2.0 + NOTCH_REACH + 3.0, -50.0)
        };
        let bubble = commands
            .spawn((
                Name::new("tooltip"),
                TooltipBubble,
                TooltipOwnerLeft(center.x - size.x / 2.0),
                TooltipOwnerTop(center.y - size.y / 2.0),
                NotchOwner {
                    center: center.x,
                    top: center.y - size.y / 2.0,
                    side: beside.then_some(center.y),
                },
                // A panel of its own, not the labels' grey: white (dark in the dark scheme),
                // with a notch that points at its element.
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(card_left),
                    top: Val::Px(card_top),
                    width: Val::Px(DETAIL_WIDTH),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(5.0),
                    padding: UiRect::new(Val::Px(10.0), Val::Px(10.0), Val::Px(8.0), Val::Px(9.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    border_radius: BorderRadius::all(Val::Px(t.radius_sm + 3.0)),
                    ..default()
                },
                UiTransform::from_translation(Val2::new(Val::Percent(shift), Val::Px(0.0))),
                BackgroundColor(t.popover),
                BorderColor::all(t.border),
                BoxShadow::new(
                    Color::srgba(0.0, 0.0, 0.0, 0.22),
                    Val::Px(0.0),
                    Val::Px(2.0),
                    Val::Px(0.0),
                    Val::Px(8.0),
                ),
                GlobalZIndex(z::TOOLTIP),
                // (The pointer may rest on it: it stays while it does.)
                Hovered::default(),
            ))
            .with_children(|b| {
                // The notch: a square on its corner, half of it out over the panel's edge
                // ([`place_notch`] keeps it under the element).
                b.spawn((
                    Name::new("tooltip-notch"),
                    TooltipNotch,
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px((DETAIL_WIDTH - NOTCH) / 2.0 - 1.0),
                        top: Val::Px(-NOTCH / 2.0 - 1.0),
                        width: Val::Px(NOTCH),
                        height: Val::Px(NOTCH),
                        // (Its two edges outside the panel.)
                        border: UiRect {
                            left: Val::Px(1.0),
                            top: Val::Px(1.0),
                            ..default()
                        },
                        ..default()
                    },
                    UiTransform {
                        rotation: Rot2::degrees(45.0),
                        ..default()
                    },
                    BackgroundColor(t.popover),
                    BorderColor::all(t.border),
                    Pickable::IGNORE,
                ));
                b.spawn((
                    Name::new("tooltip-title"),
                    Node {
                        width: Val::Percent(100.0),
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(3.0),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|r| {
                    r.spawn((
                        t.text(text, t.font_base, FontWeight::BOLD, t.tooltip_foreground),
                        Node {
                            margin: UiRect::right(Val::Px(if caps.is_empty() { 0.0 } else { 4.0 })),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                    for cap in caps {
                        r.spawn((tooltip_keycap(t, cap), Pickable::IGNORE));
                    }
                    // The way to the rest of what the documentation says: a blue "?" at the
                    // card's corner.
                    if let Some(url) = link {
                        r.spawn((
                            Node {
                                flex_grow: 1.0,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ));
                        r.spawn((
                            Name::new("tooltip-help"),
                            crate::icon("help-filled", 17.0, t.link),
                            WidgetButton,
                            Hovered::default(),
                            observe(move |_: On<Activate>, mut commands: Commands| {
                                commands.trigger(TooltipLink(url.clone()));
                            }),
                        ));
                    }
                });
                // Where the app may show the tool at work ([`TooltipFigure`]); empty otherwise.
                b.spawn((
                    Name::new("tooltip-figure"),
                    TooltipFigure(e),
                    Node {
                        flex_direction: FlexDirection::Column,
                        ..default()
                    },
                    Pickable::IGNORE,
                ));
                for block in blocks {
                    let mut row = b.spawn((
                        Name::new("tooltip-detail"),
                        Node {
                            width: Val::Percent(100.0),
                            column_gap: Val::Px(5.0),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                    row.with_children(|r| {
                        if block.item {
                            r.spawn((
                                t.text("•", t.font_sm, FontWeight::NORMAL, t.tooltip_foreground),
                                Pickable::IGNORE,
                            ));
                        }
                        // One text of several runs (the bold terms), wrapped to the card: the
                        // first run is the text's own, the others its spans.
                        let weight = |bold| {
                            if bold {
                                FontWeight::BOLD
                            } else {
                                FontWeight::NORMAL
                            }
                        };
                        let mut runs = block.runs.into_iter();
                        let (first, first_bold) = runs.next().unwrap_or_default();
                        r.spawn((
                            Text::new(first),
                            t.font(t.font_sm, weight(first_bold)),
                            TextColor(t.tooltip_foreground),
                            TextLayout::new(
                                bevy::text::Justify::Left,
                                bevy::text::LineBreak::WordBoundary,
                            ),
                            // What the row has left beside the bullet (a text of no width
                            // of its own would wrap at every letter).
                            Node {
                                flex_grow: 1.0,
                                flex_basis: Val::Px(0.0),
                                min_width: Val::Px(0.0),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|spans| {
                            for (run, bold) in runs {
                                spans.spawn((
                                    TextSpan(run),
                                    t.font(t.font_sm, weight(bold)),
                                    TextColor(t.tooltip_foreground),
                                ));
                            }
                        });
                    });
                }
            })
            .id();
        state.bubble = Some(bubble);
        state.detailed = true;
        return;
    }
    // Below the element, centred; or beside it, centred on its height.
    let beside = tooltip.style == TooltipStyle::Beside;
    let (left, top, shift) = if beside {
        (
            center.x + size.x / 2.0 + 4.0,
            center.y,
            Val2::new(Val::Px(0.0), Val::Percent(-50.0)),
        )
    } else {
        (
            center.x,
            center.y + size.y / 2.0 + 6.0,
            Val2::new(Val::Percent(-50.0), Val::Px(0.0)),
        )
    };
    let bubble = commands
        .spawn((
            Name::new("tooltip"),
            TooltipBubble,
            TooltipOwnerLeft(center.x - size.x / 2.0),
            TooltipOwnerTop(center.y - size.y / 2.0),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(left),
                top: Val::Px(top),
                // A long text wraps instead of running off the window.
                max_width: Val::Px(LABEL_MAX_WIDTH),
                padding: UiRect::axes(Val::Px(7.0), Val::Px(4.0)),
                border_radius: BorderRadius::all(Val::Px(t.radius_sm)),
                align_items: AlignItems::Center,
                column_gap: Val::Px(3.0),
                ..default()
            },
            UiTransform::from_translation(shift),
            BackgroundColor(t.tooltip_background),
            GlobalZIndex(z::TOOLTIP),
            Pickable::IGNORE,
        ))
        .with_children(|b| {
            b.spawn((
                // (Not `Theme::text`, which sets a layout of its own, no wrap: two layouts in
                // one bundle is a panic, and every label tooltip was one.)
                Text::new(text),
                t.font(t.font_sm, FontWeight::NORMAL),
                TextColor(t.tooltip_foreground),
                TextLayout::new(
                    bevy::text::Justify::Left,
                    bevy::text::LineBreak::WordBoundary,
                ),
                Node {
                    margin: UiRect::right(Val::Px(if caps.is_empty() { 0.0 } else { 3.0 })),
                    // (May be narrower than its text: it wraps.)
                    flex_shrink: 1.0,
                    min_width: Val::Px(0.0),
                    ..default()
                },
                Pickable::IGNORE,
            ));
            for cap in caps {
                b.spawn((tooltip_keycap(t, cap), Pickable::IGNORE));
            }
        })
        .id();
    state.bubble = Some(bubble);
}

/// How wide a label tooltip grows before its text wraps (logical px).
pub const LABEL_MAX_WIDTH: f32 = 340.0;

/// How wide a tooltip's detail card is (logical px).
pub const DETAIL_WIDTH: f32 = 330.0;

/// The side of the square a detail card's notch is the corner of, and how far that corner
/// reaches out of the card (half the square's diagonal), logical px.
const NOTCH: f32 = 11.0;
const NOTCH_REACH: f32 = NOTCH * std::f32::consts::FRAC_1_SQRT_2;

/// The notch of a detail card: it points at the card's element.
#[derive(Component)]
struct TooltipNotch;

/// On a detail card: where the element it is of is (the middle of it across, and its top edge;
/// logical px), for the card's notch.
#[derive(Component, Clone, Copy)]
struct NotchOwner {
    center: f32,
    top: f32,
    /// The card is beside its element, whose middle is this far down: the notch is on the
    /// card's side.
    side: Option<f32>,
}

/// Keeps a detail card's notch pointing at its element: under the element's middle wherever
/// the card ended up sideways ([`keep_on_screen`] moves one off the window's edge), on the
/// card's top edge, or on its bottom edge when the card went above the element.
fn place_notch(
    q_cards: Query<(&ComputedNode, &UiGlobalTransform, &NotchOwner), With<TooltipBubble>>,
    mut q_notch: Query<(&mut Node, &mut UiTransform, &ChildOf), With<TooltipNotch>>,
) {
    for (mut node, mut turn, of) in &mut q_notch {
        let Ok((card, at, owner)) = q_cards.get(of.parent()) else {
            continue;
        };
        let s = card.inverse_scale_factor();
        let size = card.size() * s;
        if size.x <= 0.0 {
            continue;
        }
        let corner = at.translation * s - size / 2.0;
        // Clear of the card's rounded corners.
        let left = (owner.center - corner.x - NOTCH / 2.0 - 1.0)
            .clamp(8.0, (size.x - NOTCH - 10.0).max(8.0));
        let above = corner.y + size.y / 2.0 < owner.top;
        let (left, top, degrees) = match owner.side {
            // Beside its element: on the card's edge toward it, level with its middle.
            Some(middle) => {
                let top = (middle - corner.y - NOTCH / 2.0 - 1.0)
                    .clamp(8.0, (size.y - NOTCH - 10.0).max(8.0));
                if corner.x + size.x / 2.0 < owner.center {
                    (size.x - NOTCH / 2.0 - 2.0, top, 135.0)
                } else {
                    (-NOTCH / 2.0 - 1.0, top, 315.0)
                }
            }
            None if above => (left, size.y - NOTCH / 2.0 - 2.0, 225.0),
            None => (left, -NOTCH / 2.0 - 1.0, 45.0),
        };
        if node.left != Val::Px(left) {
            node.left = Val::Px(left);
        }
        if node.top != Val::Px(top) {
            node.top = Val::Px(top);
        }
        let want = Rot2::degrees(degrees);
        if turn.rotation != want {
            turn.rotation = want;
        }
    }
}

/// How wide the inside of a detail card is (logical px): what a [`TooltipFigure`] has.
pub const FIGURE_WIDTH: f32 = DETAIL_WIDTH - 20.0;

/// The place in a detail card, between the tool's name and what is written about it, for a
/// picture of the tool at work: an empty column the app fills (cadrs: a small view of the
/// tool's example, `cadrs_app::tool_demo`) when it has one for the element the card is of
/// (this entity, by its `Name`). It goes with the card.
#[derive(Component, Debug, Clone, Copy)]
pub struct TooltipFigure(pub Entity);

/// A block of a tooltip's detail: a paragraph, or a list item, as runs of text that are bold
/// or not.
#[derive(Debug, Clone, PartialEq)]
pub struct DetailBlock {
    /// A list item (drawn after a bullet).
    pub item: bool,
    pub runs: Vec<(String, bool)>,
}

/// A detail text ([`Tooltip::detail`]) as blocks: its paragraphs (lines up to a blank one, joined)
/// and its `- ` list items (with their continuation lines), each split at `**` into bold and
/// plain runs. The markup the documentation uses besides is taken off: a key in `<kbd>` is
/// bold, `` `code` `` plain, a `[link](to)` its text.
pub fn detail_blocks(text: &str) -> Vec<DetailBlock> {
    let mut blocks: Vec<(bool, String)> = Vec::new();
    let mut open = false;
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() {
            open = false;
        } else if let Some(item) = l.strip_prefix("- ") {
            blocks.push((true, item.to_string()));
            open = true;
        } else if open && let Some((_, last)) = blocks.last_mut() {
            last.push(' ');
            last.push_str(l);
        } else {
            blocks.push((false, l.to_string()));
            open = true;
        }
    }
    blocks
        .into_iter()
        .map(|(item, text)| DetailBlock {
            item,
            runs: runs(&plain(&text)),
        })
        .collect()
}

/// Documentation markup down to `**bold**`: keys bold, code and links their text.
fn plain(text: &str) -> String {
    let mut s = text
        .replace("<kbd>", "**")
        .replace("</kbd>", "**")
        .replace('`', "");
    // Keys joined by + read as one bold run ("**Shift**+**E**" → "**Shift+E**").
    s = s.replace("**+**", "+");
    // [text](to) → text.
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(open) = rest.find('[') {
        let Some(mid) = rest[open..].find("](") else {
            break;
        };
        let Some(close) = rest[open + mid..].find(')') else {
            break;
        };
        out.push_str(&rest[..open]);
        out.push_str(&rest[open + 1..open + mid]);
        rest = &rest[open + mid + close + 1..];
    }
    out.push_str(rest);
    out
}

/// A text split at its `**` marks into (run, bold).
fn runs(text: &str) -> Vec<(String, bool)> {
    text.split("**")
        .enumerate()
        .filter(|(_, run)| !run.is_empty())
        .map(|(i, run)| (run.to_string(), i % 2 == 1))
        .collect()
}

/// A card tooltip's element's left edge (where it goes when there is no room on the right).
#[derive(Component, Clone, Copy)]
struct CardOwnerLeft(f32);

/// A bubble that runs off the window's right edge moves left onto it (P3.6: the right-hand
/// panel strip's tooltips), and one that runs off its bottom goes above its element.
#[allow(clippy::type_complexity)]
fn keep_on_screen(
    windows: Query<&Window>,
    mut q: Query<
        (
            &mut Node,
            &ComputedNode,
            &UiGlobalTransform,
            Option<&TooltipOwnerLeft>,
            Option<&CardOwnerLeft>,
            Option<&TooltipOwnerTop>,
        ),
        With<TooltipBubble>,
    >,
) {
    let Some(w) = windows.iter().next() else {
        return;
    };
    let (width, height) = (w.width(), w.height());
    for (mut node, computed, t, owner_left, card, owner_top) in &mut q {
        let scale = computed.inverse_scale_factor();
        // Off the bottom: above the element when there's room there, else as low as fits; off
        // the top (a bubble beside an element at the top): down onto the window.
        let h = computed.size().y * scale;
        let top_now = t.translation.y * scale - h / 2.0;
        let want_top = if h <= 0.0 {
            top_now
        } else if top_now + h > height - 4.0 {
            match owner_top {
                Some(o) if o.0 - 6.0 - h >= 4.0 => o.0 - 6.0 - h,
                _ => (height - 4.0 - h).max(4.0),
            }
        } else {
            top_now.max(4.0)
        };
        if (want_top - top_now).abs() > 0.5
            && let Val::Px(top) = node.top
        {
            node.top = Val::Px(top + want_top - top_now);
        }
        let right = (t.translation.x + computed.size().x / 2.0) * scale;
        let over = right - (width - 4.0);
        // A card beside its element that runs off the right goes to the element's left, so it
        // never covers the element (a disabled menu item's reason).
        if let Some(c) = card
            && over > 0.5
            && computed.size().x > 0.0
        {
            let w = computed.size().x * scale;
            let left = (c.0 - 8.0 - w).max(4.0);
            if node.left != Val::Px(left) {
                node.left = Val::Px(left);
            }
            continue;
        }
        if over > 0.5
            && let Val::Px(left) = node.left
        {
            node.left = Val::Px(left - over);
        }
        // Nor past the left edge (a long tooltip under a button near it).
        let left_edge = (t.translation.x - computed.size().x / 2.0) * scale;
        // Lined up with its element's left edge when that is on screen, else at the edge.
        let under = match owner_left {
            Some(o) if left_edge < 4.0 && o.0 >= 4.0 => o.0 - left_edge,
            _ => 4.0 - left_edge,
        };
        if under > 0.5
            && over <= 0.5
            && let Val::Px(left) = node.left
        {
            node.left = Val::Px(left + under);
        }
    }
}

/// A keycap in a tooltip: lowercase key text in a small bordered box, a shade lighter than the
/// tooltip.
fn tooltip_keycap(t: &Theme, key: String) -> impl Bundle {
    (
        Name::new("tooltip-keycap"),
        Node {
            height: Val::Px(16.0),
            min_width: Val::Px(16.0),
            padding: UiRect::horizontal(Val::Px(3.0)),
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(2.0)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        },
        BackgroundColor(Color::srgb_u8(0xee, 0xf1, 0xf5)),
        BorderColor::all(Color::srgb_u8(0x8e, 0x99, 0xa8)),
        children![(
            t.text(key, 10.0, FontWeight::MEDIUM, t.tooltip_foreground),
            Pickable::IGNORE,
        )],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_split_into_keycaps() {
        let t = Tooltip::new("Undo (Ctrl+Z)");
        assert_eq!(t.text, "Undo");
        assert_eq!(t.keycaps(), ["ctrl", "z"]);
        assert_eq!(Tooltip::new("Point (Shift+S)").keycaps(), ["shift", "s"]);
        assert_eq!(Tooltip::new("Line (L)").keycaps(), ["l"]);
        // Not a shortcut: kept as text.
        let t = Tooltip::new("Linear pattern (beta)");
        assert_eq!(t.text, "Linear pattern (beta)");
        assert!(t.shortcut.is_none());
        assert!(Tooltip::new("Documents").shortcut.is_none());
        assert_eq!(
            Tooltip::new("Keyboard shortcuts")
                .shortcut("Shift+/")
                .keycaps(),
            ["shift", "/"]
        );
    }

    #[test]
    fn a_detail_is_paragraphs_and_items_of_bold_and_plain_runs() {
        let blocks = detail_blocks(
            "Extrude sweeps regions\nout of their **plane**.\n\n- **Depth**: how far\n  (press <kbd>Shift</kbd>+<kbd>E</kbd>).\n- See [the book](features/x.html) or `#width`.",
        );
        let run = |s: &str, bold| (s.to_string(), bold);
        assert_eq!(
            blocks,
            [
                DetailBlock {
                    item: false,
                    runs: vec![
                        run("Extrude sweeps regions out of their ", false),
                        run("plane", true),
                        run(".", false)
                    ],
                },
                DetailBlock {
                    item: true,
                    runs: vec![
                        run("Depth", true),
                        run(": how far (press ", false),
                        run("Shift+E", true),
                        run(").", false)
                    ],
                },
                DetailBlock {
                    item: true,
                    runs: vec![run("See the book or #width.", false)],
                },
            ]
        );
        assert!(Tooltip::new("Line (L)").detail("  ").detail.is_none());
    }
}
