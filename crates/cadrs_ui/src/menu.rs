//! Dropdown menus (popover + menu items), modeled on gpui-component's `PopupMenu`
//! (`menu/popup_menu.rs`): items with an optional icon and shortcut, separators, disabled items,
//! and submenus marked with an arrow that open on hover.
//!
//! Open a menu with [`open_menu`], which spawns it below an anchor (usually the button that was
//! clicked) together with an invisible layer that closes it on any click outside. Choosing an
//! item triggers [`MenuAction`] on the item; it bubbles to the menu and the anchor, so observe it
//! on the anchor or globally.
//!
//! The keyboard (issue #229): while a menu is open, typing narrows it to the items whose label
//! has the typed text (shown in a row at its top), the arrows move a highlight through them,
//! Enter chooses the highlighted item (or the only one left), Arrow Right or Enter opens a
//! submenu and Arrow Left goes back (Escape too, in a submenu the keyboard opened), Escape clears
//! the typed text and then closes the menu. Submenus are searched too: an item stays while
//! anything in its submenu has the text, and its submenu opens narrowed by it.
//! Those keys are the menu's alone: [`menu_keys`] takes them out of the frame's input before
//! Bevy and the rest of the app read it, so no shortcut also fires ([`MenuKeys`] says when). A
//! menu takes the keys if it was opened by a click or a right-click; one that opened because the
//! pointer came over its button ([`HoverMenu`]) only once the pointer has been on one of its
//! items, so resting on a toolbar button costs no shortcut. Never while a text field has the
//! focus (Escape still closes the menu then, and is the menu's alone; the press that opens a
//! menu outside a field takes the focus from it, as any press there does), and never a chord
//! with Ctrl, Alt or the Super key (but AltGr typing a character is text).
//!
//! Context menus: mark an entity [`ContextMenuTarget`] and a right-click on it triggers
//! [`ContextMenuRequested`] with the pointer position. Answer it with [`open_context_menu`],
//! which opens a menu at that position; its invisible anchor entity receives the bubbling
//! [`MenuAction`], so put whatever the handler needs (such as the clicked row's id) on it.

use std::borrow::Cow;

use bevy::ecs::message::MessageCursor;
use bevy::ecs::spawn::SpawnWith;
use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input_focus::{InputFocus, InputFocusSystems};
use bevy::picking::hover::Hovered;
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::text::FontWeight;
use bevy::ui::InteractionDisabled;
use bevy::ui_widgets::popover::{Popover, PopoverAlign, PopoverPlacement, PopoverSide};
use bevy::ui_widgets::{Activate, Button as WidgetButton};

use crate::icon::icon;
use crate::style::{HoverLook, InheritFg, InitState, StateColors, VisualState, Visuals};
use crate::theme::Theme;
use crate::z;

pub struct MenuPlugin;

impl Plugin for MenuPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LastPointerButton>()
            .init_resource::<MenuInsets>()
            .init_resource::<MenuKeys>()
            .add_observer(record_pointer_button)
            .add_observer(on_item_activate)
            .add_observer(on_dismiss_press)
            .add_observer(on_secondary_click)
            .add_observer(hover_menu_button_clicked)
            .add_systems(
                Update,
                (
                    (pointer_moves_highlight, sync_menu_nav, update_submenus).chain(),
                    request_hover_menus,
                    close_hover_menus,
                ),
            )
            // Before anything reads the frame's keys: Bevy's `ButtonInput` (so it never has a
            // key the menu took) and the focused element's dispatch, which comes after that.
            .add_systems(
                PreUpdate,
                menu_keys
                    .before(bevy::input::InputSystems)
                    .before(InputFocusSystems::Dispatch),
            )
            .add_systems(
                PostUpdate,
                fit_menus_to_window.before(bevy::ui::UiSystems::Layout),
            );
    }
}

/// A menu's own height cap ([`Menu::max_height`]) and which way it opens, for
/// [`fit_menus_to_window`].
#[derive(Component, Debug, Clone, Copy)]
struct MenuFit {
    cap: Option<f32>,
    vertical: bool,
    /// Capped to the window already (it stays capped: see [`menu_cap`]).
    fitted: Option<f32>,
}

/// A menu's height cap: its own `cap` when that fits the `room`; else, when its `natural` height
/// doesn't fit (or it was capped before, `fitted`: a capped menu measures no taller than its cap,
/// so re-deciding from that would let it spring back every other frame), the room. `None`: no
/// cap. (Final part 4: the flip-flop moved the rows under a still pointer, so the hover lagged a
/// row behind.)
pub fn menu_cap(cap: Option<f32>, natural: f32, room: f32, fitted: Option<f32>) -> Option<f32> {
    let room = room.max(60.0);
    match cap {
        Some(c) if c <= room => Some(c),
        _ if fitted.is_some() || natural > room + 0.5 => Some(room),
        other => other,
    }
}

/// Margin (px) a menu keeps from the window's edges.
const WINDOW_MARGIN: f32 = 4.0;

/// Bands at the window's top and bottom that a long menu keeps clear of when it is capped (the
/// app's tab strip at the bottom).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct MenuInsets {
    pub top: f32,
    pub bottom: f32,
}

/// A menu taller than the room above or below its anchor (a 30-row instance menu near the
/// bottom of the window) is capped to the larger room and scrolls, so the popover finds a
/// placement inside the window instead of running off it or over the tab strip (Final part 3:
/// `course_asm_triad` 08, `course_asm_std_bulk_edit` 02).
fn fit_menus_to_window(
    windows: Query<&Window>,
    insets: Res<MenuInsets>,
    mut q: Query<(&mut MenuFit, &ChildOf, &ComputedNode, &mut Node), With<MenuPopup>>,
    q_parent: Query<(&ComputedNode, &UiGlobalTransform, Has<ContextMenuAnchor>)>,
    mut q_anchor: Query<&mut Node, (With<ContextMenuAnchor>, Without<MenuPopup>)>,
) {
    let Some(w) = windows.iter().next() else {
        return;
    };
    let h = w.height() - insets.bottom;
    for (mut fit, parent, computed, mut node) in &mut q {
        let Ok((pn, pt, context)) = q_parent.get(parent.parent()) else {
            continue;
        };
        let s = pn.inverse_scale_factor();
        let (top, bottom) = (
            pt.translation.y * s - pn.size().y * s / 2.0,
            pt.translation.y * s + pn.size().y * s / 2.0,
        );
        // The room on either side of the anchor (a submenu beside its item: from the item's top
        // or bottom to the far edge).
        let room = if fit.vertical {
            (h - WINDOW_MARGIN - bottom - 2.0).max(top - insets.top - WINDOW_MARGIN - 2.0)
        } else {
            // Beside the anchor: down from its top, or up from its bottom (a submenu near the
            // window's foot, as a tab folder's list is, opens upward; `Menu::build`'s
            // placements). (Final part 4: when submenus only opened downward, counting the
            // room above capped a menu that then fit on neither side and opened left, over the
            // triad, `course_asm_ex1_start` 07/09.)
            (h - WINDOW_MARGIN - top).max(bottom - insets.top - WINDOW_MARGIN)
        };
        let is = computed.inverse_scale_factor();
        let natural = (computed.content_size().y * is).max(computed.size().y * is);
        // Before the first layout the menu has no size yet: nothing to decide.
        if computed.size().y <= 0.0 {
            continue;
        }
        // A context menu (opened at a point) that fits the window but neither below nor above
        // the point moves up, whole, as Onshape's do, rather than scrolling its last rows out of sight (Final
        // part 4: a drawing view's Delete was scrolled away). Only a menu taller than the
        // window is capped.
        if context && fit.vertical && fit.fitted.is_none() {
            let height = fit.cap.map_or(natural, |c| natural.min(c));
            let below = h - WINDOW_MARGIN - bottom - 2.0;
            let above = top - insets.top - WINDOW_MARGIN - 2.0;
            let full = h - insets.top - 2.0 * WINDOW_MARGIN - 2.0;
            // (One that fits above opens there, flipped by the popover, as before.)
            if height > below + 0.5
                && height > above + 0.5
                && height <= full
                && let Ok(mut a) = q_anchor.get_mut(parent.parent())
                && let Val::Px(t) = a.top
            {
                a.top = Val::Px(t - (height - below).ceil());
                continue;
            }
        }
        let cap = menu_cap(fit.cap, natural, room, fit.fitted);
        // Only the window fit is sticky, not the menu's own cap.
        let fitted = cap.filter(|c| fit.cap != Some(*c));
        if fit.fitted != fitted {
            fit.fitted = fitted;
        }
        // Rounded, so sub-pixel changes in the room don't re-lay the menu out every frame.
        let cap = cap.map(|c| c.floor());
        let want = cap.map_or(Val::Auto, Val::Px);
        if node.max_height != want {
            node.max_height = want;
            node.overflow = if cap.is_some() {
                Overflow::scroll_y()
            } else {
                Overflow::DEFAULT
            };
        }
    }
}

/// The pointer button of the last press anywhere. Bevy's buttons activate on any button, so a
/// right-click on a [`ContextMenuTarget`] row also activates it; a handler that should only react
/// to left clicks checks this (P3.5: right-clicking a part row doesn't select the part).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastPointerButton(pub PointerButton);

impl Default for LastPointerButton {
    fn default() -> Self {
        Self(PointerButton::Primary)
    }
}

fn record_pointer_button(press: On<PointerPress>, mut last: ResMut<LastPointerButton>) {
    if last.0 != press.button {
        last.0 = press.button;
    }
}

/// A menu item was chosen. Targets the item entity and bubbles up through the menu to the anchor.
#[derive(EntityEvent, Clone, Debug)]
#[entity_event(propagate, auto_propagate)]
pub struct MenuAction {
    pub entity: Entity,
    /// The item's name (as given to [`MenuItem::new`]).
    pub item: String,
}

/// One row of a menu.
#[derive(Debug, Clone)]
pub enum MenuEntry {
    Item(MenuItem),
    Separator,
    /// A row that is not an action: who or what the menu is about (the account menu's
    /// identity).
    Header(MenuHeader),
}

/// A menu's header row: a title, a line under it and, with `avatar`, the title's avatar
/// before them.
#[derive(Debug, Clone)]
pub struct MenuHeader {
    pub title: String,
    pub subtitle: Option<String>,
    pub avatar: bool,
    /// The avatar's colour, rather than one picked from the title (a collaborator's).
    pub avatar_color: Option<Color>,
}

impl MenuHeader {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            avatar: false,
            avatar_color: None,
        }
    }

    pub fn subtitle(mut self, s: impl Into<String>) -> Self {
        self.subtitle = Some(s.into());
        self
    }

    pub fn avatar(mut self) -> Self {
        self.avatar = true;
        self
    }

    /// The avatar, in this colour.
    pub fn avatar_colored(mut self, c: Color) -> Self {
        self.avatar = true;
        self.avatar_color = Some(c);
        self
    }
}

impl From<MenuItem> for MenuEntry {
    fn from(i: MenuItem) -> Self {
        MenuEntry::Item(i)
    }
}

/// Builder for a menu item.
#[derive(Debug, Clone)]
pub struct MenuItem {
    name: Cow<'static, str>,
    label: String,
    icon: Option<Cow<'static, str>>,
    shortcut: Option<String>,
    disabled: bool,
    submenu: Option<Vec<MenuEntry>>,
    force: Option<VisualState>,
    checked: bool,
    tooltip: Option<String>,
    /// A colour dot in the icon column (a label's colour, P3E.2).
    dot: Option<Color>,
    /// A person's avatar in the icon column: their name and colour (a collaborator).
    avatar: Option<(String, Color)>,
    /// A picture in the icon column (an organization's logo).
    picture: Option<Handle<Image>>,
    /// Not built yet: left out of the menu (issue #13).
    planned: bool,
    /// A destructive action (Delete…): its label and icon in the danger colour.
    danger: bool,
    /// The icon in this colour (a folder on the active tab's path).
    icon_color: Option<Color>,
    /// A small button at the row's end with an action of its own: its name, icon and tooltip.
    action: Option<Box<(String, Cow<'static, str>, String)>>,
}

impl MenuItem {
    pub fn new(name: impl Into<Cow<'static, str>>, label: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            icon: None,
            shortcut: None,
            disabled: false,
            submenu: None,
            force: None,
            checked: false,
            tooltip: None,
            dot: None,
            avatar: None,
            picture: None,
            planned: false,
            danger: false,
            icon_color: None,
            action: None,
        }
    }

    /// A small button at the row's end (a × that deletes what the row names): picking it sends
    /// a [`MenuAction`] with `name`, not the row's.
    pub fn action(
        mut self,
        name: impl Into<String>,
        icon: impl Into<Cow<'static, str>>,
        tooltip: impl Into<String>,
    ) -> Self {
        self.action = Some(Box::new((name.into(), icon.into(), tooltip.into())));
        self
    }

    /// Shows a picture in the icon column (an organization's logo), instead of an icon or an
    /// avatar.
    pub fn picture(mut self, picture: Handle<Image>) -> Self {
        self.picture = Some(picture);
        self
    }

    /// A destructive action: its label and icon in the danger colour.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// The icon in this colour.
    pub fn icon_color(mut self, c: Color) -> Self {
        self.icon_color = Some(c);
        self
    }

    /// A feature not built yet: the menu leaves it out (issue #13: what does nothing isn't
    /// shown), but the code keeps its place for when it is.
    /// Replaces the label given to [`MenuItem::new`].
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    pub fn planned(mut self) -> Self {
        self.planned = true;
        self
    }

    /// Shows a person's avatar (their initials on their colour) in the icon column.
    pub fn avatar(mut self, user: impl Into<String>, c: Color) -> Self {
        self.avatar = Some((user.into(), c));
        self
    }

    /// Shows a colour dot in the icon column instead of an icon (a document label's colour).
    pub fn dot(mut self, c: Color) -> Self {
        self.dot = Some(c);
        self
    }

    /// A tooltip card beside the row (e.g. why a disabled item is disabled: "Needs drawings
    /// (P3C.1)"). Shown while the menu is open.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// Marks the current choice (gpui-component's `PopupMenu` `checked`): a check mark at the
    /// row's end and the selected highlight.
    pub fn checked(mut self, c: bool) -> Self {
        self.checked = c;
        self
    }

    pub fn icon(mut self, icon: impl Into<Cow<'static, str>>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn shortcut(mut self, s: impl Into<String>) -> Self {
        self.shortcut = Some(s.into());
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    /// The item's name (what its [`MenuAction`] says).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The text it shows.
    pub fn text(&self) -> &str {
        &self.label
    }

    /// Makes this item open a submenu (shown with an arrow).
    pub fn submenu(mut self, entries: Vec<MenuEntry>) -> Self {
        self.submenu = Some(entries);
        self
    }

    pub fn force_state(mut self, s: VisualState) -> Self {
        self.force = Some(s);
        self
    }
}

/// Builder for a menu popup.
#[derive(Debug, Clone)]
pub struct Menu {
    name: Cow<'static, str>,
    entries: Vec<MenuEntry>,
    min_width: f32,
    side: PopoverSide,
    /// Right-align the menu with its anchor (for anchors at the right edge of the window).
    align_end: bool,
    item_height: Option<f32>,
    icon_column: bool,
    look: ItemLook,
    /// The tallest the menu gets; longer lists scroll (a long instance list).
    max_height: Option<f32>,
    /// The space between the menu and its anchor.
    gap: f32,
    /// A submenu that opens upward from its item first (its menu opened upward).
    upward: bool,
    /// Opened with the keyboard: its first item starts highlighted.
    keyed: bool,
    /// The text it opens narrowed by (a submenu of a narrowed menu).
    filter: String,
}

/// How a menu's rows look.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ItemLook {
    icon_size: f32,
    /// Icons in the foreground colour instead of muted.
    strong_icons: bool,
    /// Shortcuts as keycap chips ("shift" "o") instead of text ("Shift+O").
    keycaps: bool,
    /// Labels in the medium weight (a select's list, which reads like its value).
    medium: bool,
}

impl Default for ItemLook {
    fn default() -> Self {
        Self {
            icon_size: 16.0,
            strong_icons: false,
            medium: false,
            keycaps: false,
        }
    }
}

impl Menu {
    /// The menu's entries, to show as another menu's submenu.
    pub fn into_entries(self) -> Vec<MenuEntry> {
        self.entries
    }

    pub fn new(name: impl Into<Cow<'static, str>>) -> Self {
        Self {
            name: name.into(),
            entries: Vec::new(),
            min_width: 136.0,
            side: PopoverSide::Bottom,
            align_end: false,
            item_height: None,
            icon_column: true,
            look: ItemLook::default(),
            max_height: None,
            gap: 2.0,
            upward: false,
            keyed: false,
            filter: String::new(),
        }
    }

    /// The space between the menu and its anchor (default 2 px): a menu over the tab bar keeps
    /// clear of the bar.
    pub fn gap(mut self, px: f32) -> Self {
        self.gap = px;
        self
    }

    /// A submenu opening upward from its item rather than down, unless there is no room (the
    /// submenus of a menu that opened upward, so they don't cover what it opened over).
    pub fn upward(mut self, up: bool) -> Self {
        self.upward = up;
        self
    }

    /// Caps the menu's height; a longer list scrolls.
    pub fn max_height(mut self, h: f32) -> Self {
        self.max_height = Some(h);
        self
    }

    /// Row height (default [`Theme::menu_item_height`]).
    pub fn item_height(mut self, h: f32) -> Self {
        self.item_height = Some(h);
        self
    }

    /// Plain text rows without the icon column (like Onshape's tab menu).
    /// Icon size (default 16 px).
    pub fn icon_size(mut self, px: f32) -> Self {
        self.look.icon_size = px;
        self
    }

    /// Draws icons in the foreground colour (the sketch Constraints ▾ menu,
    /// `reference/onshape/constraints/constraints-01.png`).
    pub fn strong_icons(mut self) -> Self {
        self.look.strong_icons = true;
        self
    }

    /// Shows shortcuts as keycap chips, one per key (`Shift+O` → `shift` `o`), like the search
    /// box hint.
    pub fn keycap_shortcuts(mut self) -> Self {
        self.look.keycaps = true;
        self
    }

    /// Labels in the medium weight, as a select's value (P3I.2 judge: the list read greyed).
    pub fn medium_text(mut self) -> Self {
        self.look.medium = true;
        self
    }

    pub fn text_only(mut self) -> Self {
        self.icon_column = false;
        self
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(MenuEntry::Item(item));
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(MenuEntry::Separator);
        self
    }

    pub fn header(mut self, header: MenuHeader) -> Self {
        self.entries.push(MenuEntry::Header(header));
        self
    }

    /// Adds an item, separator or header made elsewhere.
    pub fn entry(mut self, entry: MenuEntry) -> Self {
        self.entries.push(entry);
        self
    }

    pub fn entries(mut self, entries: Vec<MenuEntry>) -> Self {
        self.entries = entries;
        self
    }

    pub fn min_width(mut self, w: f32) -> Self {
        self.min_width = w;
        self
    }

    /// Lines the menu's right edge up with its anchor's (it opens toward the left).
    pub fn align_end(mut self) -> Self {
        self.align_end = true;
        self
    }

    /// Where the menu opens relative to its anchor (default below).
    pub fn side(mut self, side: PopoverSide) -> Self {
        self.side = side;
        self
    }

    pub fn build(self, theme: &Theme) -> impl Bundle {
        let theme = theme.clone();
        let align = if self.align_end {
            PopoverAlign::End
        } else {
            PopoverAlign::Start
        };
        let placements = match self.side {
            // A submenu: down from its item, else up from it when there's no room below (one
            // near the window's foot, as a tab folder's list is); up first in a menu that
            // opened upward.
            PopoverSide::Right => {
                let down = [
                    placement(PopoverSide::Right, PopoverAlign::Start, -2.0),
                    placement(PopoverSide::Left, PopoverAlign::Start, -2.0),
                ];
                let up = [
                    placement(PopoverSide::Right, PopoverAlign::End, -2.0),
                    placement(PopoverSide::Left, PopoverAlign::End, -2.0),
                ];
                if self.upward {
                    up.into_iter().chain(down).collect()
                } else {
                    down.into_iter().chain(up).collect()
                }
            }
            // Flipped to the other side, then to the other end, when it doesn't fit in the window
            // (a context menu opened at the viewport's right edge opens toward the left, P3B.1
            // judge).
            side => {
                let other = if self.align_end {
                    PopoverAlign::Start
                } else {
                    PopoverAlign::End
                };
                let gap = self.gap;
                vec![
                    placement(side, align, gap),
                    placement(side.mirror(), align, gap),
                    placement(side, other, gap),
                    placement(side.mirror(), other, gap),
                ]
            }
        };
        let entries = shown(self.entries);
        let item_height = self.item_height.unwrap_or(theme.menu_item_height);
        let icon_column = self.icon_column;
        let look = self.look;
        let max_height = self.max_height;
        let vertical = matches!(self.side, PopoverSide::Top | PopoverSide::Bottom);
        // Its submenus open upward too.
        let up = self.upward || matches!(self.side, PopoverSide::Top);
        // Onshape's menus indent icons 16 px (`screens/02`); the rows `item_bundle` makes too.
        let pad = if icon_column { theme.space[6] } else { 14.0 };
        (
            Name::new(self.name.into_owned()),
            MenuPopup,
            MenuNav {
                // (With text typed the first item that can be chosen is highlighted at once.)
                first: self.keyed || !self.filter.is_empty(),
                filter: self.filter,
                ..default()
            },
            MenuFit {
                cap: max_height,
                vertical,
                fitted: None,
            },
            // Wheel scrolling for a capped menu (`max_height`).
            bevy::ui_widgets::ScrollArea,
            // Over its anchor's scroll areas, not clipped by them (a select in a dialog body).
            OverrideClip,
            Node {
                position_type: PositionType::Absolute,
                // Laid out up and left from the anchor's bottom-right corner, so it never runs
                // past the anchor and makes a scroll area it sits in scrollable; the popover
                // then moves it to its place.
                right: Val::Px(0.0),
                bottom: Val::Px(0.0),
                flex_direction: FlexDirection::Column,
                max_height: max_height.map_or(Val::Auto, Val::Px),
                overflow: if max_height.is_some() {
                    Overflow::scroll_y()
                } else {
                    Overflow::DEFAULT
                },
                min_width: Val::Px(self.min_width),
                padding: UiRect::vertical(Val::Px(theme.space[2])),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: BorderRadius::all(Val::Px(theme.radius)),
                ..default()
            },
            Popover {
                positions: placements,
                window_margin: 4.0,
            },
            BackgroundColor(theme.popover),
            BorderColor::all(theme.border),
            BoxShadow::new(
                theme.shadow,
                Val::Px(0.0),
                Val::Px(2.0),
                Val::Px(0.0),
                Val::Px(8.0),
            ),
            GlobalZIndex(z::MENU),
            Children::spawn(SpawnWith(move |p: &mut ChildSpawner| {
                // What was typed to narrow the menu: hidden until the first character.
                p.spawn((
                    Name::new("menu-filter"),
                    MenuFilterRow,
                    Node {
                        display: Display::None,
                        flex_shrink: 0.0,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(theme.space[3]),
                        padding: UiRect::new(
                            Val::Px(pad),
                            Val::Px(theme.space[5]),
                            Val::Px(1.0),
                            Val::Px(theme.space[2] + 1.0),
                        ),
                        margin: UiRect::bottom(Val::Px(theme.space[2])),
                        border: UiRect::bottom(Val::Px(1.0)),
                        ..default()
                    },
                    BorderColor::all(theme.separator),
                    Pickable::IGNORE,
                ))
                .with_children(|row| {
                    row.spawn((
                        Name::new("menu-filter-icon"),
                        icon("search", 13.0, theme.muted_foreground),
                        Pickable::IGNORE,
                    ));
                    row.spawn((
                        Name::new("menu-filter-text"),
                        MenuFilterText,
                        theme.text("", theme.font_sm, FontWeight::MEDIUM, theme.foreground),
                        Pickable::IGNORE,
                    ));
                });
                for entry in entries {
                    match entry {
                        MenuEntry::Separator => {
                            p.spawn((
                                Name::new("menu-separator"),
                                MenuSeparator,
                                Node {
                                    height: Val::Px(1.0),
                                    flex_shrink: 0.0,
                                    margin: UiRect::vertical(Val::Px(theme.space[2])),
                                    ..default()
                                },
                                BackgroundColor(theme.separator),
                                Pickable::IGNORE,
                            ));
                        }
                        MenuEntry::Header(h) => {
                            p.spawn((header_bundle(&theme, h), MenuHeaderRow));
                        }
                        MenuEntry::Item(mut item) => {
                            let tip = item.tooltip.take();
                            let label = MenuItemLabel(item.label.clone());
                            let mut e = p.spawn(item_bundle(
                                &theme,
                                item,
                                item_height,
                                icon_column,
                                look,
                                up,
                            ));
                            e.insert(label);
                            if let Some(t) = tip {
                                e.insert(crate::tooltip::Tooltip::card(t));
                            }
                        }
                    }
                }
                // One quiet line when the typed text leaves no item.
                p.spawn((
                    Name::new("menu-no-match"),
                    MenuNoMatch,
                    theme.text(
                        crate::i18n::tr("ui-menu-no-match"),
                        theme.font_sm,
                        FontWeight::NORMAL,
                        theme.muted_foreground,
                    ),
                    Node {
                        display: Display::None,
                        flex_shrink: 0.0,
                        margin: UiRect::new(
                            Val::Px(pad),
                            Val::Px(theme.space[5]),
                            Val::Px(3.0),
                            Val::Px(3.0),
                        ),
                        ..default()
                    },
                    Pickable::IGNORE,
                ));
            })),
        )
    }
}

/// A header row: the avatar, then the title over the subtitle.
fn header_bundle(theme: &Theme, h: MenuHeader) -> impl Bundle {
    let t = theme.clone();
    (
        Name::new("menu-header"),
        Node {
            align_items: AlignItems::Center,
            column_gap: Val::Px(10.0),
            padding: UiRect::new(Val::Px(12.0), Val::Px(14.0), Val::Px(6.0), Val::Px(8.0)),
            ..default()
        },
        Children::spawn(SpawnWith(move |p: &mut ChildSpawner| {
            if h.avatar {
                let mut avatar =
                    crate::avatar::Avatar::new("menu-header-avatar", h.title.clone()).size(32.0);
                if let Some(c) = h.avatar_color {
                    avatar = avatar.color(c);
                }
                p.spawn((avatar.build(&t), Pickable::IGNORE));
            }
            p.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(2.0),
                    min_width: Val::Px(0.0),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|c| {
                c.spawn((
                    t.text(h.title, t.font_base, FontWeight::SEMIBOLD, t.foreground),
                    Pickable::IGNORE,
                ));
                if let Some(s) = h.subtitle {
                    c.spawn((
                        Name::new("menu-header-subtitle"),
                        t.text(s, t.font_sm, FontWeight::NORMAL, t.muted_foreground),
                        Pickable::IGNORE,
                    ));
                }
            });
        })),
    )
}

fn placement(side: PopoverSide, align: PopoverAlign, gap: f32) -> PopoverPlacement {
    PopoverPlacement { side, align, gap }
}

/// Marks a menu popup.
#[derive(Component, Debug, Clone, Copy, Default)]
#[require(MenuNav)]
pub struct MenuPopup;

/// The entries a menu shows: [planned](MenuItem::planned) items left out (and a submenu left
/// with none), with no separator first, last or twice in a row.
fn shown(entries: Vec<MenuEntry>) -> Vec<MenuEntry> {
    let mut out: Vec<MenuEntry> = Vec::with_capacity(entries.len());
    for e in entries {
        match e {
            MenuEntry::Item(i) if i.planned => {}
            MenuEntry::Item(mut i) => {
                if let Some(sub) = i.submenu.take() {
                    let sub = shown(sub);
                    if sub.is_empty() {
                        continue;
                    }
                    i.submenu = Some(sub);
                }
                out.push(MenuEntry::Item(i));
            }
            MenuEntry::Separator => {
                if matches!(out.last(), Some(MenuEntry::Item(_) | MenuEntry::Header(_))) {
                    out.push(MenuEntry::Separator);
                }
            }
            MenuEntry::Header(h) => out.push(MenuEntry::Header(h)),
        }
    }
    if matches!(out.last(), Some(MenuEntry::Separator)) {
        out.pop();
    }
    out
}

/// What a menu item says (its label, as shown).
#[derive(Component, Debug, Clone, PartialEq, Eq)]
pub struct MenuItemLabel(pub String);

/// Marks a menu item. Holds the submenu entries, if any.
#[derive(Component, Debug, Clone)]
pub struct MenuItemState {
    pub item: String,
    submenu: Option<Vec<MenuEntry>>,
    theme: Box<Theme>,
    /// Its menu opened upward: so does its submenu.
    up: bool,
    /// Its menu's row height, its submenu's too.
    height: f32,
}

/// The click-outside layer behind open menus.
#[derive(Component, Debug, Clone, Copy)]
pub struct MenuDismissLayer;

fn item_bundle(
    theme: &Theme,
    item: MenuItem,
    height: f32,
    icon_column: bool,
    look: ItemLook,
    up: bool,
) -> impl Bundle {
    let danger = item.danger && !item.disabled;
    let fg = if danger {
        theme.danger
    } else {
        theme.foreground
    };
    let muted = theme.subtle_foreground;
    let arrow = theme.muted_foreground;
    let icon_color = if danger {
        theme.danger
    } else if let Some(c) = item.icon_color.filter(|_| !item.disabled) {
        c
    } else if look.strong_icons && !item.disabled {
        // `#333`, as measured in `constraints/constraints-01.png`.
        Color::srgb_u8(0x33, 0x33, 0x33)
    } else {
        muted
    };
    let t = theme.clone();
    let font = theme.font(
        theme.font_base,
        if look.medium {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        },
    );
    let small = theme.font(theme.font_sm, FontWeight::NORMAL);
    let has_submenu = item.submenu.is_some();
    let MenuItem {
        name,
        label,
        icon: icon_name,
        shortcut,
        disabled,
        submenu,
        force,
        checked,
        tooltip: _,
        dot,
        avatar,
        picture,
        planned: _,
        danger: _,
        icon_color: _,
        action,
    } = item;
    let check_color = theme.primary;
    let check_name = format!("{name}-check");
    // Onshape's menus indent icons 16 px (`screens/02`).
    let pad = if icon_column { theme.space[6] } else { 14.0 };
    let avatar_theme = theme.clone();
    (
        Name::new(name.to_string()),
        MenuItemState {
            item: name.into_owned(),
            submenu,
            theme: Box::new(theme.clone()),
            up,
            height,
        },
        Node {
            height: Val::Px(height),
            // A capped menu scrolls; its rows keep their height (Final part 4: they squashed).
            flex_shrink: 0.0,
            padding: UiRect::new(Val::Px(pad), Val::Px(theme.space[5]), Val::ZERO, Val::ZERO),
            align_items: AlignItems::Center,
            column_gap: Val::Px(theme.space[4]),
            ..default()
        },
        WidgetButton,
        Hovered::default(),
        Visuals {
            background: StateColors::new(
                Color::NONE,
                theme.menu_hover,
                theme.list_active,
                Color::NONE,
            )
            .with_selected(theme.menu_hover),
            border: StateColors::all(Color::NONE),
            foreground: StateColors::new(fg, fg, fg, theme.disabled_foreground),
            focus_ring: theme.focus_ring,
        },
        // A checked row shows its tick, not the hover tint (it read as a second hovered row).
        InitState {
            disabled,
            selected: false,
            force,
        },
        Children::spawn(SpawnWith(move |p: &mut ChildSpawner| {
            // Reserve the icon column so labels line up, as Onshape does.
            match icon_name {
                _ if !icon_column => {}
                _ if picture.is_some() => {
                    let side = look.icon_size.max(18.0);
                    p.spawn((
                        Node {
                            width: Val::Px(side),
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_child((
                        Name::new("menu-item-picture"),
                        ImageNode::new(picture.unwrap_or_default()),
                        Node {
                            width: Val::Px(side),
                            height: Val::Px(side),
                            border_radius: BorderRadius::all(Val::Px(3.0)),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        crate::color_scheme::KeepFill,
                        Pickable::IGNORE,
                    ));
                }
                _ if avatar.is_some() => {
                    let (user, c) = avatar.unwrap_or_default();
                    p.spawn((
                        Node {
                            width: Val::Px(look.icon_size.max(18.0)),
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_child((
                        crate::avatar::Avatar::new("menu-item-avatar", user)
                            .size(18.0)
                            .color(c)
                            .build(&avatar_theme),
                        crate::color_scheme::KeepFill,
                        Pickable::IGNORE,
                    ));
                }
                _ if dot.is_some() => {
                    p.spawn((
                        Node {
                            width: Val::Px(look.icon_size),
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_child((
                        Node {
                            width: Val::Px(10.0),
                            height: Val::Px(10.0),
                            border_radius: BorderRadius::MAX,
                            ..default()
                        },
                        BackgroundColor(dot.unwrap_or(Color::NONE)),
                        crate::color_scheme::KeepFill,
                        Pickable::IGNORE,
                    ));
                }
                Some(n) => {
                    let mut e = p.spawn((icon(n, look.icon_size, icon_color), Pickable::IGNORE));
                    // A destructive item's icon wholly in its colour (its accent too).
                    if danger {
                        e.insert(crate::icon::SolidTint);
                    }
                }
                None => {
                    p.spawn((
                        Node {
                            width: Val::Px(look.icon_size),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                }
            }
            p.spawn((
                Text::new(label),
                font,
                TextColor(fg),
                TextLayout::no_wrap(),
                InheritFg,
                Pickable::IGNORE,
                Node {
                    flex_grow: 1.0,
                    ..default()
                },
            ));
            if let Some(s) = shortcut.as_ref().filter(|_| look.keycaps) {
                p.spawn((
                    Node {
                        column_gap: Val::Px(2.0),
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|k| {
                    for key in s.split('+') {
                        k.spawn(crate::toolbar::Kbd::new(key.to_lowercase()).build(&t));
                    }
                });
            } else if let Some(s) = shortcut {
                p.spawn((
                    Text::new(s),
                    small,
                    TextColor(muted),
                    TextLayout::no_wrap(),
                    Pickable::IGNORE,
                ));
            }
            if has_submenu {
                p.spawn((icon("chevron-right", 18.0, arrow), Pickable::IGNORE));
            }
            if checked {
                p.spawn((
                    Name::new(check_name),
                    icon("check", 14.0, check_color),
                    Pickable::IGNORE,
                ));
            }
            if let Some((name, icon_name, tooltip)) = action.map(|a| *a) {
                p.spawn((
                    crate::button::IconButton::new(name.clone(), icon_name)
                        .icon_size(14.0)
                        .tooltip(tooltip)
                        .build(&t),
                    bevy::ui_widgets::observe(move |ev: On<Activate>, mut commands: Commands| {
                        commands.trigger(MenuAction {
                            entity: ev.entity,
                            item: name.clone(),
                        });
                        commands.queue(close_all_menus);
                    }),
                ));
            }
        })),
    )
}

/// Opens `menu` (a [`Menu::build`] bundle) anchored to `anchor`, closing any other open menus.
/// Returns the menu entity.
pub fn open_menu(commands: &mut Commands, anchor: Entity, menu: impl Bundle) -> Entity {
    commands.queue(close_all_menus);
    let menu = commands.spawn(menu).insert(ChildOf(anchor)).id();
    // Show the anchor as "open" (selected) while its menu is up.
    commands.queue(move |world: &mut World| {
        if let Ok(mut e) = world.get_entity_mut(anchor)
            && !e.contains::<crate::style::Selected>()
        {
            e.insert((crate::style::Selected, MenuOpenAnchor));
        }
    });
    commands.spawn((
        Name::new("menu-dismiss-layer"),
        MenuDismissLayer,
        Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            ..default()
        },
        GlobalZIndex(z::MENU - 1),
    ));
    menu
}

/// Right-clicking this entity triggers [`ContextMenuRequested`] on it.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct ContextMenuTarget;

/// A [`ContextMenuTarget`] was right-clicked at `position` (logical px).
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct ContextMenuRequested {
    pub entity: Entity,
    pub position: Vec2,
}

/// The invisible anchor of a context menu; despawned with the menu.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct ContextMenuAnchor;

fn on_secondary_click(
    mut click: On<PointerClick>,
    q: Query<(), With<ContextMenuTarget>>,
    mut commands: Commands,
) {
    if click.button != PointerButton::Secondary || !q.contains(click.entity) {
        return;
    }
    click.propagate(false);
    commands.trigger(ContextMenuRequested {
        entity: click.entity,
        position: click.pointer.position,
    });
}

/// Opens `menu` (a [`Menu::build`] bundle) with its top-left corner at `position`, closing any
/// other open menu. Returns the anchor entity, which receives the menu's [`MenuAction`]s.
pub fn open_context_menu(commands: &mut Commands, position: Vec2, menu: impl Bundle) -> Entity {
    commands.queue(close_all_menus);
    let anchor = commands
        .spawn((
            Name::new("context-menu-anchor"),
            ContextMenuAnchor,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(position.x),
                top: Val::Px(position.y - 2.0),
                width: Val::Px(0.0),
                height: Val::Px(0.0),
                ..default()
            },
            GlobalZIndex(z::MENU),
            Pickable::IGNORE,
        ))
        .id();
    commands.spawn(menu).insert(ChildOf(anchor));
    commands.spawn((
        Name::new("menu-dismiss-layer"),
        MenuDismissLayer,
        Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            ..default()
        },
        GlobalZIndex(z::MENU - 1),
    ));
    anchor
}

/// A button whose menu opens as soon as the pointer comes over it, and closes when the pointer
/// leaves both: its click is free to do something else (a toolbar button that starts the tool
/// picked last, its menu listing the others). Observe [`HoverMenuRequested`] on the button and
/// open the menu with [`open_hover_menu`].
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct HoverMenu;

/// A [`HoverMenu`] button that does nothing but open its menu: a click (or the keyboard) opens
/// it too, and doesn't close it.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct HoverMenuOnly;

/// The pointer came over a [`HoverMenu`] button whose menu isn't open (or a [`HoverMenuOnly`]
/// one was clicked).
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct HoverMenuRequested {
    pub entity: Entity,
}

/// The anchor of a menu opened by hovering `button`, and for how many frames the pointer has
/// been off both.
#[derive(Component, Debug, Clone, Copy)]
pub struct HoverMenuAnchor {
    pub button: Entity,
    away: u8,
    /// The pointer has been on one of the menu's items: from then on the menu takes the keys
    /// ([`menu_keys`]). Until then it is open only because the pointer rests on its button, and
    /// the app's shortcuts stay the app's.
    engaged: bool,
}

/// How many frames the pointer may be off a hover menu and its button before the menu closes
/// (it crosses the gap between them, and cuts corners).
const HOVER_MENU_GRACE: u8 = 10;

/// Opens `menu` for the [`HoverMenu`] `button` at a window position (logical px), as
/// [`open_context_menu`] does but with nothing over the rest of the window: the button under
/// the pointer still takes its click. Returns the anchor, which gets the [`MenuAction`]s.
pub fn open_hover_menu(
    commands: &mut Commands,
    button: Entity,
    position: Vec2,
    menu: impl Bundle,
) -> Entity {
    commands.queue(close_all_menus);
    let anchor = commands
        .spawn((
            Name::new("hover-menu-anchor"),
            ContextMenuAnchor,
            HoverMenuAnchor {
                button,
                away: 0,
                engaged: false,
            },
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(position.x),
                top: Val::Px(position.y - 2.0),
                width: Val::Px(0.0),
                height: Val::Px(0.0),
                ..default()
            },
            GlobalZIndex(z::MENU),
            Pickable::IGNORE,
        ))
        .id();
    commands.spawn(menu).insert(ChildOf(anchor));
    anchor
}

/// A click on a [`HoverMenu`] button closes its menu: the click chose what the button does, and
/// the menu would stay in the pointer's way. It opens again when the pointer comes back. A
/// [`HoverMenuOnly`] button's click opens its menu instead, if it isn't open.
fn hover_menu_button_clicked(
    ev: On<Activate>,
    buttons: Query<Has<HoverMenuOnly>, With<HoverMenu>>,
    open: Query<&HoverMenuAnchor>,
    mut commands: Commands,
) {
    let Ok(only) = buttons.get(ev.entity) else {
        return;
    };
    let is_open = open.iter().any(|a| a.button == ev.entity);
    if only && !is_open {
        commands.trigger(HoverMenuRequested { entity: ev.entity });
    } else if !only && is_open {
        commands.queue(close_all_menus);
    }
}

#[allow(clippy::type_complexity)]
fn request_hover_menus(
    q: Query<(Entity, &Hovered, Has<InteractionDisabled>), (With<HoverMenu>, Changed<Hovered>)>,
    open: Query<&HoverMenuAnchor>,
    other: Query<(), With<MenuDismissLayer>>,
    mut commands: Commands,
) {
    for (entity, hovered, disabled) in &q {
        // (Another menu's layer is over the button while that menu is open.)
        if hovered.get()
            && !disabled
            && other.is_empty()
            && !open.iter().any(|a| a.button == entity)
        {
            commands.trigger(HoverMenuRequested { entity });
        }
    }
}

/// Closes a hover menu once the pointer has left it and its button, or a press lands elsewhere.
fn close_hover_menus(
    mut anchors: Query<(Entity, &mut HoverMenuAnchor)>,
    popups: Query<(Entity, &ChildOf), With<MenuPopup>>,
    nodes: Query<(&ComputedNode, &bevy::ui::UiGlobalTransform)>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    pointers: Query<(
        &bevy::picking::pointer::PointerId,
        &bevy::picking::pointer::PointerLocation,
    )>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    mut commands: Commands,
) {
    if anchors.is_empty() {
        return;
    }
    // The picking pointer, which scripted runs move too (the window's cursor they don't), in
    // physical px as the nodes are.
    let scale = windows.single().map_or(1.0, |w| w.scale_factor());
    let pointer = pointers
        .iter()
        .find(|(id, _)| id.is_mouse())
        .and_then(|(_, at)| at.location.as_ref())
        .map(|l| l.position * scale);
    // (A node not laid out yet has no size: the pointer counts as over it.)
    let over = |e: Entity, margin: f32| {
        nodes.get(e).is_ok_and(|(n, t)| {
            let half = n.size() / 2.0;
            half == Vec2::ZERO
                || pointer.is_some_and(|p| {
                    let d = (p - t.translation).abs();
                    d.x <= half.x + margin && d.y <= half.y + margin
                })
        })
    };
    let pressed = mouse.is_some_and(|m| m.get_just_pressed().next().is_some());
    for (anchor, mut state) in &mut anchors {
        let on_menu = popups
            .iter()
            .any(|(popup, parent)| parent.parent() == anchor && over(popup, 8.0));
        let on_button = over(state.button, 2.0);
        if on_menu || on_button {
            state.away = 0;
            continue;
        }
        state.away = state.away.saturating_add(1);
        if pressed || pointer.is_none() || state.away > HOVER_MENU_GRACE {
            commands.queue(close_all_menus);
        }
    }
}

/// Marks a menu anchor that is shown selected only because its menu is open.
#[derive(Component, Debug, Clone, Copy)]
pub struct MenuOpenAnchor;

/// Closes every open menu.
pub fn close_all_menus(world: &mut World) {
    let mut q_open = world.query_filtered::<Entity, With<MenuOpenAnchor>>();
    let open: Vec<Entity> = q_open.iter(world).collect();
    for e in open {
        world
            .entity_mut(e)
            .remove::<(crate::style::Selected, MenuOpenAnchor)>();
    }
    let mut q = world.query_filtered::<Entity, Or<(
        With<MenuPopup>,
        With<MenuDismissLayer>,
        With<ContextMenuAnchor>,
    )>>();
    let entities: Vec<Entity> = q.iter(world).collect();
    for e in entities {
        if let Ok(e) = world.get_entity_mut(e) {
            e.despawn();
        }
    }
}

/// True while any menu is open.
pub fn any_menu_open(q: &Query<(), With<MenuDismissLayer>>) -> bool {
    !q.is_empty()
}

fn on_dismiss_press(
    press: On<PointerPress>,
    q: Query<(), With<MenuDismissLayer>>,
    mut commands: Commands,
) {
    if q.contains(press.entity) {
        commands.queue(close_all_menus);
    }
}

fn on_item_activate(
    ev: On<Activate>,
    q_item: Query<(&MenuItemState, Has<InteractionDisabled>)>,
    mut commands: Commands,
) {
    let Ok((item, disabled)) = q_item.get(ev.entity) else {
        return;
    };
    if disabled || item.submenu.is_some() {
        return;
    }
    commands.trigger(MenuAction {
        entity: ev.entity,
        item: item.item.clone(),
    });
    commands.queue(close_all_menus);
}

/// A submenu is open while its item is hovered (hovering the submenu keeps the item hovered,
/// because the submenu is the item's child), or since the keyboard opened it ([`SubmenuKeyed`]).
/// Not while the keyboard's highlight is on another row, nor after the keyboard closed it, until
/// the pointer moves ([`SubmenuShut`]).
#[allow(clippy::type_complexity)]
fn update_submenus(
    mut commands: Commands,
    q_items: Query<(
        Entity,
        &MenuItemState,
        &Hovered,
        Option<&Children>,
        Has<InteractionDisabled>,
        Has<SubmenuKeyed>,
        Has<SubmenuShut>,
        Option<&HoverLook>,
    )>,
    q_popups: Query<&MenuNav, With<MenuPopup>>,
    q_parents: Query<&ChildOf>,
) {
    for (entity, item, hovered, children, disabled, keyed, shut, look) in &q_items {
        let Some(entries) = &item.submenu else {
            continue;
        };
        let open: Vec<Entity> = children
            .map(|c| c.iter().filter(|e| q_popups.contains(*e)).collect())
            .unwrap_or_default();
        let pointed = hovered.get() && !shut && look != Some(&HoverLook(false));
        let want = !disabled && (keyed || pointed);
        if want && open.is_empty() {
            let mut menu = Menu::new(format!("{}-submenu", item.item))
                .entries(entries.clone())
                .side(PopoverSide::Right)
                .upward(item.up)
                .item_height(item.height);
            menu.keyed = keyed;
            // Its menu is narrowed and something in here has the text: it opens narrowed by
            // the same text, so what was typed for is there (and highlighted). Else whole: the
            // item itself was what matched.
            if let Ok(nav) = q_parents
                .get(entity)
                .and_then(|parent| q_popups.get(parent.parent()))
                && !nav.filter.is_empty()
                && entries_match(entries, &nav.filter)
            {
                menu.filter.clone_from(&nav.filter);
            }
            commands
                .spawn(menu.build(&item.theme))
                .insert(ChildOf(entity));
        } else if !want {
            for e in open {
                commands.entity(e).try_despawn();
            }
        }
    }
}

// The keyboard in an open menu (issue #229): type to narrow, arrows to move, Enter to choose.

/// A menu's typed filter and its keyboard highlight. On every [`MenuPopup`].
#[derive(Component, Debug, Clone, Default, PartialEq)]
pub struct MenuNav {
    filter: String,
    highlight: Option<Entity>,
    /// Opened with the keyboard: the first item is highlighted once the rows are there.
    first: bool,
    /// The menu's own minimum width, while the typed text holds it at the width it had (so it
    /// doesn't narrow with its rows).
    unlocked: Option<Val>,
    scroll: Reveal,
}

impl MenuNav {
    /// What was typed to narrow the menu.
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// The item the keyboard highlights: the one Enter chooses.
    pub fn highlight(&self) -> Option<Entity> {
        self.highlight
    }
}

/// Where a capped menu scrolls to after a key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Reveal {
    #[default]
    Keep,
    Top,
    Highlight,
}

/// A separator line of a menu.
#[derive(Component, Debug, Clone, Copy)]
struct MenuSeparator;

/// A [`MenuHeader`]'s row.
#[derive(Component, Debug, Clone, Copy)]
struct MenuHeaderRow;

/// The row at a menu's top that shows the typed filter.
#[derive(Component, Debug, Clone, Copy)]
struct MenuFilterRow;

/// The typed filter's text, in the [`MenuFilterRow`].
#[derive(Component, Debug, Clone, Copy)]
struct MenuFilterText;

/// The line a menu shows when no item has the typed text.
#[derive(Component, Debug, Clone, Copy)]
struct MenuNoMatch;

/// On an item whose submenu the keyboard opened: it stays open though the pointer is elsewhere.
#[derive(Component, Debug, Clone, Copy)]
struct SubmenuKeyed;

/// On an item whose submenu the keyboard closed with the pointer still on it: it stays closed
/// until the pointer moves.
#[derive(Component, Debug, Clone, Copy)]
struct SubmenuShut;

/// Whether an open menu has the keyboard. While it does, [`menu_keys`] takes every key the menu
/// uses out of the frame's input ([`KeyboardInput`], and so `ButtonInput`) before Bevy's and the
/// app's systems read it, so a shortcut needs no check of its own; a system that reads the keyboard some other
/// way asks [`MenuKeys::active`] (or runs unless [`menu_has_keys`]).
#[derive(Resource, Debug, Default)]
pub struct MenuKeys {
    active: bool,
    /// Keys a menu took that are still down: their repeats stay the menu's after it closes
    /// (Enter held on an item must not also accept the dialog behind).
    held: Vec<KeyCode>,
    /// Frames still to draw after a key (the idle loop saw no input: the menu took it).
    wake: u8,
}

impl MenuKeys {
    /// An open menu takes the keys this frame.
    pub fn active(&self) -> bool {
        self.active
    }
}

/// Run condition: an open menu takes the keys ([`MenuKeys`]).
pub fn menu_has_keys(keys: Option<Res<MenuKeys>>) -> bool {
    keys.is_some_and(|k| k.active)
}

/// For a check (a scenario's probe): how many item rows the menu that has the keys (the deepest
/// open one) displays, and whether it displays its "No matches" line. `None` with no menu open.
pub fn keyed_menu_rows(world: &mut World) -> Option<(usize, bool)> {
    let mut q_popups = world.query_filtered::<(Entity, Option<&Children>), With<MenuPopup>>();
    let popups: Vec<(Entity, Vec<Entity>)> = q_popups
        .iter(world)
        .map(|(e, children)| (e, children.map(|c| c.iter().collect()).unwrap_or_default()))
        .collect();
    let depth = |popup: Entity| {
        let mut depth = 0;
        let mut e = popup;
        while let Some(parent) = world.get::<ChildOf>(e) {
            e = parent.parent();
            depth += usize::from(popups.iter().any(|(p, _)| *p == e));
        }
        depth
    };
    let (_, rows) = popups.iter().max_by_key(|(e, _)| depth(*e))?;
    let displayed = |e: &&Entity| {
        world
            .get::<Node>(**e)
            .is_some_and(|n| n.display != Display::None)
    };
    let items = rows
        .iter()
        .filter(|e| world.get::<MenuItemState>(**e).is_some())
        .filter(displayed)
        .count();
    let no_match = rows
        .iter()
        .filter(|e| world.get::<MenuNoMatch>(**e).is_some())
        .any(|e| displayed(&e));
    Some((items, no_match))
}

/// A row of a menu, as narrowing and the highlight see it.
#[derive(Debug, Clone, Copy)]
pub enum MenuRow<'a> {
    Item {
        label: &'a str,
        enabled: bool,
        /// What its submenu holds (nothing: no submenu).
        submenu: &'a [MenuEntry],
    },
    Separator,
    Header,
}

/// Whether an item of `entries` has the typed text `filter` in its label, or an item of one of
/// their submenus, however deep (a disabled item's submenu can't be opened: not searched).
pub fn entries_match(entries: &[MenuEntry], filter: &str) -> bool {
    entries_have(entries, &fold(filter))
}

/// [`entries_match`], with the text folded already.
fn entries_have(entries: &[MenuEntry], needle: &str) -> bool {
    entries.iter().any(|entry| match entry {
        MenuEntry::Item(i) if !i.planned => {
            fold(&i.label).contains(needle)
                || (!i.disabled
                    && i.submenu
                        .as_deref()
                        .is_some_and(|sub| entries_have(sub, needle)))
        }
        _ => false,
    })
}

/// `text` as narrowing compares it: lowercase, without accents (`é` as `e`, `ё` as `е`), by
/// character, so a label in any script matches what is typed.
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        // Combining marks (an accent typed or stored apart from its letter).
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(unaccent)
        .collect()
}

/// A lowercase letter without its accent: the Latin ones of the app's languages, and `ё`.
fn unaccent(c: char) -> char {
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĺ' | 'ļ' | 'ľ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' => 't',
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'ё' => 'е',
        c => c,
    }
}

/// Which rows a menu narrowed to `filter` shows: the items whose label has the typed text or
/// whose submenu has such an item ([`entries_match`]: a command in a submenu is found from the
/// menu's top), a header with an item under it (before the next header), and a separator with
/// something shown on both sides (one, however many rows went between). Everything, with nothing
/// typed.
pub fn rows_shown(rows: &[MenuRow], filter: &str) -> Vec<bool> {
    let needle = fold(filter);
    if needle.is_empty() {
        return vec![true; rows.len()];
    }
    let mut shown: Vec<bool> = rows
        .iter()
        .map(|row| match row {
            MenuRow::Item {
                label,
                enabled,
                submenu,
            } => fold(label).contains(&needle) || (*enabled && entries_have(submenu, &needle)),
            _ => false,
        })
        .collect();
    let mut header = None;
    for (i, row) in rows.iter().enumerate() {
        match row {
            MenuRow::Header => header = Some(i),
            MenuRow::Item { .. } if shown[i] => {
                if let Some(h) = header.take() {
                    shown[h] = true;
                }
            }
            _ => {}
        }
    }
    let (mut above, mut pending) = (false, None);
    for (i, row) in rows.iter().enumerate() {
        match row {
            MenuRow::Separator if above => pending = Some(i),
            MenuRow::Separator => {}
            _ if shown[i] => {
                if let Some(s) = pending.take() {
                    shown[s] = true;
                }
                above = true;
            }
            _ => {}
        }
    }
    shown
}

/// The rows Enter can choose: the shown, enabled items.
pub fn rows_choosable(rows: &[MenuRow], filter: &str) -> Vec<bool> {
    rows_shown(rows, filter)
        .into_iter()
        .zip(rows)
        .map(|(shown, row)| shown && matches!(row, MenuRow::Item { enabled: true, .. }))
        .collect()
}

/// A move of the keyboard highlight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightStep {
    Next,
    Previous,
    First,
    Last,
}

/// Where the highlight goes from `current` among the `choosable` rows: to the next or the
/// previous one, around the ends; with no highlight yet, Next starts at the first and Previous at
/// the last. `None` when no row can be chosen.
pub fn step_highlight(
    choosable: &[bool],
    current: Option<usize>,
    step: HighlightStep,
) -> Option<usize> {
    let n = choosable.len();
    let can = |i: &usize| choosable[*i];
    match (step, current.filter(|c| *c < n)) {
        (HighlightStep::First, _) | (HighlightStep::Next, None) => (0..n).find(can),
        (HighlightStep::Last, _) | (HighlightStep::Previous, None) => (0..n).rev().find(can),
        (HighlightStep::Next, Some(c)) => (c + 1..n).chain(0..=c).find(can),
        (HighlightStep::Previous, Some(c)) => (0..c).rev().chain((c..n).rev()).find(can),
    }
}

/// The row Enter chooses: the highlighted one, or with no highlight the only one that can be
/// chosen. `None` with several and no highlight, or none.
pub fn enter_choice(choosable: &[bool], highlight: Option<usize>) -> Option<usize> {
    if let Some(h) = highlight.filter(|h| choosable.get(*h) == Some(&true)) {
        return Some(h);
    }
    let mut rows = (0..choosable.len()).filter(|i| choosable[*i]);
    match (rows.next(), rows.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}

/// How many frames are drawn after a key the menu took.
const WAKE_FRAMES: u8 = 6;

type RowQuery<'w, 's> = Query<
    'w,
    's,
    (
        Option<(
            &'static MenuItemState,
            &'static MenuItemLabel,
            Has<InteractionDisabled>,
            Has<SubmenuKeyed>,
        )>,
        Has<MenuSeparator>,
        Has<MenuHeaderRow>,
    ),
>;

/// A popup's rows, top to bottom (not its filter row or its no-match line).
fn rows_of<'a>(children: &Children, q_rows: &'a RowQuery) -> Vec<(Entity, MenuRow<'a>)> {
    children
        .iter()
        .filter_map(|e| {
            let (item, separator, header) = q_rows.get(e).ok()?;
            let row = match item {
                Some((state, label, disabled, _)) => MenuRow::Item {
                    label: &label.0,
                    enabled: !disabled,
                    submenu: state.submenu.as_deref().unwrap_or_default(),
                },
                None if separator => MenuRow::Separator,
                None if header => MenuRow::Header,
                None => return None,
            };
            Some((e, row))
        })
        .collect()
}

/// The text a key press types, if it types any.
fn typed(k: &KeyboardInput) -> Option<&str> {
    let text = k.text.as_deref().or(match &k.logical_key {
        Key::Character(c) => Some(c.as_str()),
        Key::Space => Some(" "),
        _ => None,
    })?;
    (!text.is_empty() && !text.chars().any(char::is_control)).then_some(text)
}

/// The physical key of a press: what `ButtonInput` and the held keys go by. (Never what a key
/// is matched by: that follows the layout, as the logical key here does.)
fn physical(k: &KeyboardInput) -> KeyCode {
    let KeyboardInput { key_code, .. } = k;
    *key_code
}

/// The keys an open menu uses: those it acts on, the text that narrows it, and Delete and Tab,
/// which do nothing in a menu but must not act behind it.
fn menu_wants(k: &KeyboardInput) -> bool {
    matches!(
        k.logical_key,
        Key::Escape
            | Key::Enter
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::Home
            | Key::End
            | Key::Backspace
            | Key::Delete
            | Key::Tab
            | Key::Space
    ) || typed(k).is_some()
}

type PopupNavQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static mut MenuNav,
        Option<&'static Children>,
        &'static ChildOf,
    ),
    With<MenuPopup>,
>;

/// The keys that make a chord.
const MODIFIERS: [KeyCode; 6] = [
    KeyCode::ControlLeft,
    KeyCode::ControlRight,
    KeyCode::AltLeft,
    KeyCode::AltRight,
    KeyCode::SuperLeft,
    KeyCode::SuperRight,
];

/// Whether the press `k`, with the modifiers `down`, is a chord (the app's, not the menu's):
/// anything with Ctrl, the left Alt or Super. The right Alt is AltGr on many layouts, where it
/// types characters (@, €, {, accented letters): a press that types text with it is text, also
/// with Ctrl down, as Windows reports AltGr as Ctrl and Alt together.
fn is_chord(down: &[KeyCode], k: &KeyboardInput) -> bool {
    let has = |c: KeyCode| down.contains(&c);
    let ctrl = has(KeyCode::ControlLeft) || has(KeyCode::ControlRight);
    let other = has(KeyCode::AltLeft) || has(KeyCode::SuperLeft) || has(KeyCode::SuperRight);
    if !has(KeyCode::AltRight) {
        return ctrl || other;
    }
    let KeyboardInput { text, .. } = k;
    let text = text
        .as_deref()
        .is_some_and(|t| !t.is_empty() && !t.chars().any(char::is_control));
    other || !(text || (!ctrl && typed(k).is_some()))
}

/// Gives the frame's key presses to the open menu, if one has the keys ([`MenuKeys`]), and takes
/// them out of the frame's input, so nothing else acts on them. It runs before Bevy's own
/// keyboard system, so `ButtonInput` never has them either, and a key that passes is read once,
/// like any other. Chords with Ctrl, Alt or Super ([`is_chord`]), the modifiers themselves and
/// keys a menu has no use for (F1) pass. With a text field focused the menu only closes on
/// Escape, as it always did.
///
/// An Escape that closes a menu is always taken: what is behind the menu (a dialog, a tool, the
/// focused field) no longer sees a menu by the time it reads the keys, and would close too.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn menu_keys(
    mut cursor: Local<MessageCursor<KeyboardInput>>,
    messages: Option<ResMut<Messages<KeyboardInput>>>,
    // As the last frame left it: this frame's keys aren't in it yet.
    pressed: Option<Res<ButtonInput<KeyCode>>>,
    mut redraw: Option<ResMut<Messages<bevy::window::RequestRedraw>>>,
    mut state: ResMut<MenuKeys>,
    focus: Option<Res<InputFocus>>,
    q_fields: Query<(), With<crate::input::KeyboardField>>,
    q_layer: Query<(), With<MenuDismissLayer>>,
    q_hover: Query<&HoverMenuAnchor>,
    mut q_popups: PopupNavQuery,
    q_parents: Query<&ChildOf>,
    q_rows: RowQuery,
    mut commands: Commands,
) {
    let Some(mut messages) = messages else {
        return;
    };
    if state.wake > 0 {
        state.wake -= 1;
        if let Some(redraw) = redraw.as_mut() {
            redraw.write(bevy::window::RequestRedraw);
        }
    }
    let typing = focus
        .as_ref()
        .and_then(|f| f.get())
        .is_some_and(|e| q_fields.contains(e));
    // Opened by a click or a right-click (those have the layer that closes them), or a hover
    // menu the pointer has been in.
    let clicked_open = !q_layer.is_empty();
    let open = !q_popups.is_empty() && (clicked_open || q_hover.iter().any(|a| a.engaged));
    let active = open && !typing;
    if state.active != active {
        state.active = active;
    }
    let new: Vec<KeyboardInput> = cursor.read(&messages).cloned().collect();
    if new.is_empty() {
        return;
    }
    // The modifiers held: the last frame's, then as this frame's keys change them.
    let mut down: Vec<KeyCode> = MODIFIERS
        .into_iter()
        .filter(|c| pressed.as_ref().is_some_and(|p| p.pressed(*c)))
        .collect();
    let mut kept = Vec::with_capacity(new.len());
    let mut taken = Vec::new();
    let mut closed = false;
    for k in new {
        let code = physical(&k);
        if MODIFIERS.contains(&code) {
            down.retain(|c| *c != code);
            if k.state == ButtonState::Pressed {
                down.push(code);
            }
        }
        if k.state == ButtonState::Released {
            state.held.retain(|c| *c != code);
            kept.push(k);
            continue;
        }
        // A key the menu took, still down after the menu closed: its repeats aren't the app's.
        let repeated = k.repeat && state.held.contains(&code);
        if !k.repeat {
            state.held.retain(|c| *c != code);
        }
        if closed || (repeated && !active) {
            taken.push(k);
            continue;
        }
        if !active || is_chord(&down, &k) {
            // Escape closes a menu a click opened whatever else is so (a field has the focus,
            // a modifier is down), as it did before menus took keys.
            if clicked_open && k.logical_key == Key::Escape {
                commands.queue(close_all_menus);
                closed = true;
                state.held.push(code);
                taken.push(k);
            } else {
                kept.push(k);
            }
            continue;
        }
        if !menu_wants(&k) {
            kept.push(k);
            continue;
        }
        match menu_key(
            &k,
            clicked_open,
            &mut q_popups,
            &q_parents,
            &q_rows,
            &mut commands,
        ) {
            // (Escape in a menu the pointer opened: the app's, as it was.)
            KeyTaken::No => {
                kept.push(k);
                continue;
            }
            KeyTaken::Yes => {}
            KeyTaken::Closed => closed = true,
        }
        state.held.push(code);
        taken.push(k);
    }
    if taken.is_empty() {
        return;
    }
    // Only the keys that passed stay for the frame's readers, Bevy's `ButtonInput` among them
    // (the keys of the frames before were read by them already).
    messages.clear();
    for k in kept {
        messages.write(k);
    }
    cursor.clear(&messages);
    state.wake = WAKE_FRAMES;
}

/// What the menu did with a key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyTaken {
    /// Left to the app.
    No,
    Yes,
    /// And the menus closed with it (an item chosen, or Escape with nothing typed).
    Closed,
}

/// One key press in the menu that has the keys: the deepest open one.
///
/// Escape with nothing typed does what it did before menus took keys, so nothing a person or a
/// scenario relied on changes: it closes every menu opened by a click (`clicked_open`), whatever
/// submenu the pointer has open, and is the app's while a hover menu is open. Only a submenu the
/// keyboard opened goes back to its parent on it, as on Arrow Left.
fn menu_key(
    k: &KeyboardInput,
    clicked_open: bool,
    q_popups: &mut PopupNavQuery,
    q_parents: &Query<&ChildOf>,
    q_rows: &RowQuery,
    commands: &mut Commands,
) -> KeyTaken {
    let depth = |popup: Entity| {
        let mut depth = 0;
        let mut e = popup;
        while let Ok(parent) = q_parents.get(e) {
            e = parent.parent();
            depth += usize::from(q_popups.contains(e));
        }
        depth
    };
    let Some(popup) = q_popups.iter().map(|(e, ..)| e).max_by_key(|e| depth(*e)) else {
        return KeyTaken::No;
    };
    let Ok((_, mut nav, children, parent)) = q_popups.get_mut(popup) else {
        return KeyTaken::No;
    };
    // The item this menu is the submenu of, if it is one, and whether the keyboard opened it.
    let (owner, keyed) = match q_rows.get(parent.parent()) {
        Ok((Some((.., keyed)), ..)) => (Some(parent.parent()), keyed),
        _ => (None, false),
    };
    let rows = children.map(|c| rows_of(c, q_rows)).unwrap_or_default();
    let kinds: Vec<MenuRow> = rows.iter().map(|(_, row)| *row).collect();
    let can = rows_choosable(&kinds, &nav.filter);
    let at = nav
        .highlight
        .and_then(|h| rows.iter().position(|(e, _)| *e == h));
    let has_submenu = |i: usize| {
        q_rows
            .get(rows[i].0)
            .is_ok_and(|(item, ..)| item.is_some_and(|(state, ..)| state.submenu.is_some()))
    };
    let refilter = |nav: &mut MenuNav| {
        nav.highlight = if nav.filter.is_empty() {
            None
        } else {
            // "Type, Enter": the first item that can be chosen.
            let can = rows_choosable(&kinds, &nav.filter);
            can.iter().position(|c| *c).map(|i| rows[i].0)
        };
        nav.scroll = Reveal::Top;
    };
    let step = |nav: &mut Mut<MenuNav>, step: HighlightStep| {
        let to = step_highlight(&can, at, step).map(|i| rows[i].0);
        if nav.highlight != to {
            nav.highlight = to;
            nav.scroll = Reveal::Highlight;
        }
    };
    let mut open = None;
    let mut back = false;
    match &k.logical_key {
        Key::Escape if !nav.filter.is_empty() => {
            nav.filter.clear();
            refilter(&mut nav);
        }
        Key::Escape if keyed => back = true,
        Key::Escape if clicked_open => {
            commands.queue(close_all_menus);
            return KeyTaken::Closed;
        }
        Key::Escape => return KeyTaken::No,
        Key::ArrowLeft => back = owner.is_some(),
        Key::ArrowRight => open = at.filter(|i| can[*i] && has_submenu(*i)),
        Key::Enter => match enter_choice(&can, at) {
            Some(i) if has_submenu(i) => open = Some(i),
            // What a click on the item does: `on_item_activate` sends its action and closes.
            Some(i) => {
                commands.trigger(Activate { entity: rows[i].0 });
                return KeyTaken::Closed;
            }
            None => {}
        },
        Key::ArrowDown => step(&mut nav, HighlightStep::Next),
        Key::ArrowUp => step(&mut nav, HighlightStep::Previous),
        Key::Home => step(&mut nav, HighlightStep::First),
        Key::End => step(&mut nav, HighlightStep::Last),
        Key::Backspace => {
            if nav.filter.pop().is_some() {
                refilter(&mut nav);
            }
        }
        Key::Delete | Key::Tab => {}
        _ => {
            if let Some(text) = typed(k) {
                // (A menu's filter doesn't start with a space.)
                let text = if nav.filter.is_empty() {
                    text.trim_start()
                } else {
                    text
                };
                if !text.is_empty() {
                    nav.filter.push_str(text);
                    refilter(&mut nav);
                }
            }
        }
    }
    if let Some(i) = open {
        // The submenu opens (`update_submenus`) with its first item highlighted, and has the
        // keys from then on.
        let item = rows[i].0;
        if nav.highlight != Some(item) {
            nav.highlight = Some(item);
        }
        commands
            .entity(item)
            .try_remove::<SubmenuShut>()
            .try_insert(SubmenuKeyed);
    }
    if back && let Some(owner) = owner {
        // Back to the parent menu, on the item this one opened from.
        commands.entity(popup).try_despawn();
        commands
            .entity(owner)
            .try_remove::<SubmenuKeyed>()
            .try_insert(SubmenuShut);
        if let Ok(parent) = q_parents.get(owner)
            && let Ok((_, mut nav, ..)) = q_popups.get_mut(parent.parent())
        {
            nav.highlight = Some(owner);
            nav.scroll = Reveal::Highlight;
        }
    }
    KeyTaken::Yes
}

/// The pointer in an open menu: a hover menu takes the keys once the pointer has been on one of
/// its items, and in a menu with a keyboard highlight a pointer that moves onto another item
/// takes the highlight there (one highlight, not two). Only a pointer that moved: rows that slide
/// under a still pointer as the menu narrows don't take it.
#[allow(clippy::type_complexity)]
fn pointer_moves_highlight(
    // Where the pointer was, and for how many more frames it counts as having just moved.
    mut moved: Local<(Option<Vec2>, u8)>,
    pointers: Query<(
        &bevy::picking::pointer::PointerId,
        &bevy::picking::pointer::PointerLocation,
    )>,
    mut q_popups: Query<(&mut MenuNav, &Children), With<MenuPopup>>,
    q_items: Query<(&Hovered, Has<InteractionDisabled>, &Node), With<MenuItemState>>,
    q_shut: Query<Entity, With<SubmenuShut>>,
    mut q_hover: Query<&mut HoverMenuAnchor>,
    mut commands: Commands,
) {
    if q_popups.is_empty() {
        return;
    }
    if q_hover.iter().any(|a| !a.engaged) && q_items.iter().any(|(h, ..)| h.get()) {
        for mut anchor in &mut q_hover {
            anchor.engaged = true;
        }
    }
    let at = pointers
        .iter()
        .find(|(id, _)| id.is_mouse())
        .and_then(|(_, at)| at.location.as_ref())
        .map(|l| l.position);
    let (last, fresh) = &mut *moved;
    if at != *last {
        *last = at;
        // (The hover follows the pointer within a frame or two.)
        *fresh = 2;
    }
    if *fresh == 0 {
        return;
    }
    *fresh -= 1;
    for e in &q_shut {
        commands.entity(e).try_remove::<SubmenuShut>();
    }
    for (mut nav, children) in &mut q_popups {
        let Some(highlight) = nav.highlight else {
            continue;
        };
        let pointed = children.iter().find(|e| {
            *e != highlight
                && q_items.get(*e).is_ok_and(|(hovered, disabled, node)| {
                    hovered.get() && !disabled && node.display != Display::None
                })
        });
        if let Some(e) = pointed {
            nav.highlight = Some(e);
        }
    }
}

/// Shows a menu's [`MenuNav`]: the rows the typed text leaves, the text itself in the row at the
/// top, the line that says nothing matches, and the highlight, drawn as a hovered row is.
#[allow(clippy::type_complexity)]
fn sync_menu_nav(
    mut q_popups: Query<
        (
            &mut MenuNav,
            &Children,
            &mut Node,
            &ComputedNode,
            &UiGlobalTransform,
            &mut ScrollPosition,
        ),
        (With<MenuPopup>, Changed<MenuNav>),
    >,
    mut q_rows: Query<
        (
            &mut Node,
            Option<(
                &MenuItemLabel,
                &MenuItemState,
                Has<InteractionDisabled>,
                Option<&HoverLook>,
                Has<SubmenuKeyed>,
            )>,
            Has<MenuSeparator>,
            Has<MenuHeaderRow>,
            Has<MenuFilterRow>,
            Has<MenuNoMatch>,
            Option<&Children>,
        ),
        Without<MenuPopup>,
    >,
    mut q_text: Query<&mut Text, With<MenuFilterText>>,
    q_geometry: Query<(&ComputedNode, &UiGlobalTransform), Without<MenuPopup>>,
    mut commands: Commands,
) {
    for (mut nav, children, mut node, computed, transform, mut scroll) in &mut q_popups {
        // (Worked out first: the rows are changed below.)
        let (rows, shown, first, any) = {
            let rows: Vec<(Entity, MenuRow)> = children
                .iter()
                .filter_map(|e| {
                    let (_, item, separator, header, ..) = q_rows.get(e).ok()?;
                    let row = match item {
                        Some((label, state, disabled, ..)) => MenuRow::Item {
                            label: &label.0,
                            enabled: !disabled,
                            submenu: state.submenu.as_deref().unwrap_or_default(),
                        },
                        None if separator => MenuRow::Separator,
                        None if header => MenuRow::Header,
                        None => return None,
                    };
                    Some((e, row))
                })
                .collect();
            let kinds: Vec<MenuRow> = rows.iter().map(|(_, row)| *row).collect();
            let shown = rows_shown(&kinds, &nav.filter);
            let first = rows_choosable(&kinds, &nav.filter)
                .iter()
                .position(|c| *c)
                .map(|i| rows[i].0);
            let any = kinds
                .iter()
                .zip(&shown)
                .any(|(row, shown)| *shown && matches!(row, MenuRow::Item { .. }));
            let rows: Vec<Entity> = rows.into_iter().map(|(e, _)| e).collect();
            (rows, shown, first, any)
        };
        if nav.first {
            let nav = nav.bypass_change_detection();
            nav.first = false;
            if nav.highlight.is_none() {
                nav.highlight = first;
            }
        }
        for (e, show) in rows.iter().zip(&shown) {
            let Ok((mut row, item, ..)) = q_rows.get_mut(*e) else {
                continue;
            };
            let display = if *show { Display::Flex } else { Display::None };
            if row.display != display {
                row.display = display;
            }
            let Some((.., look, keyed)) = item else {
                continue;
            };
            // One highlight: the keyboard's row looks hovered, the row under the pointer doesn't.
            let want = nav.highlight.map(|h| HoverLook(h == *e));
            match want {
                Some(want) if look != Some(&want) => {
                    commands.entity(*e).try_insert(want);
                }
                None if look.is_some() => {
                    commands.entity(*e).try_remove::<HoverLook>();
                }
                _ => {}
            }
            if keyed && nav.highlight != Some(*e) {
                commands.entity(*e).try_remove::<SubmenuKeyed>();
            }
        }
        let typed = !nav.filter.is_empty();
        for e in children.iter() {
            let Ok((mut row, .., filter_row, no_match, kids)) = q_rows.get_mut(e) else {
                continue;
            };
            let show = match (filter_row, no_match) {
                (true, _) => typed,
                (_, true) => typed && !any,
                _ => continue,
            };
            let display = if show { Display::Flex } else { Display::None };
            if row.display != display {
                row.display = display;
            }
            for kid in kids.into_iter().flatten().filter(|_| filter_row) {
                if let Ok(mut text) = q_text.get_mut(*kid)
                    && text.0 != nav.filter
                {
                    text.0.clone_from(&nav.filter);
                }
            }
        }
        // The menu keeps the width it had while it is narrowed, so it doesn't jump about.
        if typed && nav.unlocked.is_none() {
            let width = computed.size().x * computed.inverse_scale_factor();
            if width > 0.0 {
                nav.bypass_change_detection().unlocked = Some(node.min_width);
                node.min_width = Val::Px(width);
            }
        } else if !typed && let Some(width) = nav.bypass_change_detection().unlocked.take() {
            node.min_width = width;
        }
        // A capped menu scrolls to its highlight; narrowed anew, back to its top.
        match std::mem::take(&mut nav.bypass_change_detection().scroll) {
            Reveal::Keep => {}
            Reveal::Top => {
                if scroll.0.y != 0.0 {
                    scroll.0.y = 0.0;
                }
            }
            Reveal::Highlight => {
                if let Some((item, at)) = nav.highlight.and_then(|h| q_geometry.get(h).ok()) {
                    let s = computed.inverse_scale_factor();
                    let (half, item_half) = (computed.size().y / 2.0, item.size().y / 2.0);
                    let above = (transform.translation.y - half) - (at.translation.y - item_half);
                    let below = (at.translation.y + item_half) - (transform.translation.y + half);
                    if above > 0.0 {
                        scroll.0.y = (scroll.0.y - above * s).max(0.0);
                    } else if below > 0.0 {
                        scroll.0.y += below * s;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {

    // Issue #13: planned items are left out, a submenu with only planned items goes, and the
    // separators left around them don't pile up.
    #[test]
    fn planned_items_are_left_out() {
        let names = |e: &[MenuEntry]| {
            e.iter()
                .map(|e| match e {
                    MenuEntry::Item(i) => i.name.to_string(),
                    MenuEntry::Separator => "-".into(),
                    MenuEntry::Header(h) => format!("# {}", h.title),
                })
                .collect::<Vec<_>>()
        };
        let entries = vec![
            MenuItem::new("rename", "Rename").into(),
            MenuEntry::Separator,
            MenuItem::new("print", "Print").planned().into(),
            MenuEntry::Separator,
            MenuItem::new("apps", "Apps")
                .submenu(vec![MenuItem::new("none", "None").planned().into()])
                .into(),
            MenuItem::new("export", "Export").into(),
            MenuEntry::Separator,
            MenuItem::new("comment", "Comment").planned().into(),
        ];
        assert_eq!(names(&shown(entries)), ["rename", "-", "export"]);
    }

    use super::{
        HighlightStep, Menu, MenuDismissLayer, MenuEntry, MenuItem, MenuKeys, MenuNav, MenuPlugin,
        MenuPopup, MenuRow, enter_choice, entries_match, fold, menu_cap, rows_choosable,
        rows_shown, shown, step_highlight,
    };
    use bevy::input::ButtonState;
    use bevy::input::keyboard::{Key, KeyboardInput};
    use bevy::input_focus::InputFocus;
    use bevy::prelude::*;

    fn item(label: &str) -> MenuRow<'_> {
        MenuRow::Item {
            label,
            enabled: true,
            submenu: &[],
        }
    }

    fn off(label: &str) -> MenuRow<'_> {
        MenuRow::Item {
            label,
            enabled: false,
            submenu: &[],
        }
    }

    /// The labels (`-` a separator, `#` a header) a filter leaves.
    fn left(rows: &[MenuRow], filter: &str) -> Vec<String> {
        rows.iter()
            .zip(rows_shown(rows, filter))
            .filter(|(_, shown)| *shown)
            .map(|(row, _)| match row {
                MenuRow::Item { label, .. } => label.to_string(),
                MenuRow::Separator => "-".into(),
                MenuRow::Header => "#".into(),
            })
            .collect()
    }

    // Issue #229: the typed text keeps the items whose label has it, whatever the case.
    #[test]
    fn typing_narrows_to_the_matching_items() {
        use MenuRow::Separator as Sep;
        let rows = [
            item("New sketch"),
            Sep,
            item("Hide Top plane"),
            item("Section view"),
            Sep,
            item("Normal to"),
            item("Zoom to fit"),
        ];
        assert_eq!(left(&rows, "").len(), rows.len());
        assert_eq!(left(&rows, "hid"), ["Hide Top plane"]);
        assert_eq!(left(&rows, "HID"), ["Hide Top plane"]);
        // In the middle of a label, and across its words.
        assert_eq!(left(&rows, "o f"), ["Zoom to fit"]);
        // Groups that keep an item keep one line between them, and no line first or last.
        assert_eq!(left(&rows, "s"), ["New sketch", "-", "Section view"]);
        assert_eq!(
            left(&rows, "t"),
            [
                "New sketch",
                "-",
                "Hide Top plane",
                "Section view",
                "-",
                "Normal to",
                "Zoom to fit"
            ]
        );
        // The last group gone: no line left hanging under the second.
        assert_eq!(left(&rows, "ne"), ["New sketch", "-", "Hide Top plane"]);
        assert_eq!(
            left(&rows, "o"),
            [
                "Hide Top plane",
                "Section view",
                "-",
                "Normal to",
                "Zoom to fit"
            ]
        );
        assert_eq!(left(&rows, "k"), ["New sketch"]);
        assert_eq!(left(&rows, "zz"), Vec::<String>::new());
    }

    #[test]
    fn a_narrowed_menu_keeps_one_line_between_distant_groups() {
        use MenuRow::Separator as Sep;
        let rows = [
            item("Rename"),
            Sep,
            item("Copy"),
            Sep,
            item("Paste"),
            Sep,
            item("Delete"),
        ];
        assert_eq!(left(&rows, "e"), ["Rename", "-", "Paste", "-", "Delete"]);
        assert_eq!(left(&rows, "re"), ["Rename"]);
        assert_eq!(left(&rows, "le"), ["Delete"]);
        // The group between gone, with its two lines: one line is left, not two.
        let rows = [item("Rename"), Sep, item("Copy"), Sep, item("Remove")];
        assert_eq!(left(&rows, "re"), ["Rename", "-", "Remove"]);
    }

    #[test]
    fn a_header_shows_only_over_an_item() {
        use MenuRow::{Header, Separator as Sep};
        let rows = [
            Header,
            Sep,
            item("Profile"),
            item("Sign out"),
            Header,
            item("Teams"),
        ];
        assert_eq!(left(&rows, "sign"), ["#", "-", "Sign out"]);
        assert_eq!(left(&rows, "team"), ["#", "Teams"]);
        assert_eq!(left(&rows, "zz"), Vec::<String>::new());
    }

    // Labels are translated: matched by character, in any script, accents or not.
    #[test]
    fn narrowing_matches_translated_labels() {
        let rows = [
            item("Скрыть плоскость «Сверху»"),
            item("Вид в разрезе"),
            item("平面を非表示"),
            item("새 스케치"),
            item("Sélection"),
            item("Ansicht ändern"),
            item("Ещё"),
        ];
        assert_eq!(left(&rows, "скрыть"), ["Скрыть плоскость «Сверху»"]);
        assert_eq!(left(&rows, "РАЗРЕЗ"), ["Вид в разрезе"]);
        assert_eq!(left(&rows, "非表示"), ["平面を非表示"]);
        assert_eq!(left(&rows, "스케"), ["새 스케치"]);
        assert_eq!(left(&rows, "selec"), ["Sélection"]);
        assert_eq!(left(&rows, "É"), ["Sélection", "Ansicht ändern"]);
        assert_eq!(left(&rows, "andern"), ["Ansicht ändern"]);
        assert_eq!(left(&rows, "еще"), ["Ещё"]);
        assert_eq!(fold("ÀÉÎõü Ž"), "aeiou z");
        // An accent stored apart from its letter.
        assert_eq!(fold("e\u{301}"), "e");
    }

    #[test]
    fn the_highlight_wraps_and_skips_what_cannot_be_chosen() {
        use HighlightStep::{First, Last, Next, Previous};
        let rows = [
            item("Rename"),
            MenuRow::Separator,
            off("Edit"),
            item("Copy"),
            item("Delete"),
        ];
        let can = rows_choosable(&rows, "");
        assert_eq!(can, [true, false, false, true, true]);
        assert_eq!(step_highlight(&can, None, Next), Some(0));
        assert_eq!(step_highlight(&can, Some(0), Next), Some(3));
        assert_eq!(step_highlight(&can, Some(3), Next), Some(4));
        assert_eq!(step_highlight(&can, Some(4), Next), Some(0));
        assert_eq!(step_highlight(&can, None, Previous), Some(4));
        assert_eq!(step_highlight(&can, Some(0), Previous), Some(4));
        assert_eq!(step_highlight(&can, Some(3), Previous), Some(0));
        assert_eq!(step_highlight(&can, Some(4), First), Some(0));
        assert_eq!(step_highlight(&can, Some(0), Last), Some(4));
        // Narrowed: only the rows left; the disabled one is never reached.
        let can = rows_choosable(&rows, "e");
        assert_eq!(can, [true, false, false, false, true]);
        assert_eq!(step_highlight(&can, Some(0), Next), Some(4));
        assert_eq!(step_highlight(&can, Some(4), Next), Some(0));
        let can = rows_choosable(&rows, "edit");
        assert_eq!(step_highlight(&can, None, Next), None);
        assert_eq!(step_highlight(&can, Some(2), Previous), None);
        // One row: it stays there.
        assert_eq!(step_highlight(&[true], Some(0), Next), Some(0));
        assert_eq!(step_highlight(&[], None, Next), None);
    }

    #[test]
    fn enter_chooses_the_highlight_or_the_only_item() {
        let rows = [item("Rename"), off("Edit"), item("Copy"), item("Delete")];
        let can = rows_choosable(&rows, "");
        assert_eq!(enter_choice(&can, Some(2)), Some(2));
        // Several and no highlight: none.
        assert_eq!(enter_choice(&can, None), None);
        // A disabled item is never chosen, highlighted or the only one left.
        assert_eq!(enter_choice(&can, Some(1)), None);
        assert_eq!(enter_choice(&rows_choosable(&rows, "edit"), None), None);
        assert_eq!(enter_choice(&rows_choosable(&rows, "edit"), Some(1)), None);
        // Narrowed to one: that one.
        assert_eq!(enter_choice(&rows_choosable(&rows, "cop"), None), Some(2));
        assert_eq!(enter_choice(&rows_choosable(&rows, "zz"), None), None);
    }

    fn key(app: &mut App, code: KeyCode, logical: Key, text: Option<&str>) {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            app.world_mut().write_message(KeyboardInput {
                key_code: code,
                logical_key: logical.clone(),
                state,
                text: text
                    .filter(|_| state == ButtonState::Pressed)
                    .map(Into::into),
                repeat: false,
                window: Entity::PLACEHOLDER,
            });
            app.update();
        }
    }

    fn letter(app: &mut App, code: KeyCode, c: &str) {
        key(app, code, Key::Character(c.into()), Some(c));
    }

    /// The key presses the rest of the app saw since the last call.
    #[derive(Resource, Default)]
    struct Seen(Vec<KeyCode>);

    fn see(
        mut keys: MessageReader<KeyboardInput>,
        pressed: Res<ButtonInput<KeyCode>>,
        mut seen: ResMut<Seen>,
    ) {
        for k in keys.read() {
            if k.state == ButtonState::Pressed {
                seen.0.push(super::physical(k));
            }
        }
        seen.0.extend(pressed.get_just_pressed().copied());
    }

    fn keyboard_app() -> App {
        let mut app = App::new();
        app.add_plugins((bevy::input::InputPlugin, MenuPlugin))
            .init_resource::<Seen>()
            .add_systems(Update, see);
        app
    }

    fn open(app: &mut App, clicked: bool) -> Entity {
        let theme = crate::theme::Theme::default();
        let menu = Menu::new("test-menu")
            .item(MenuItem::new("rename", "Rename"))
            .separator()
            .item(MenuItem::new("hide", "Hide Top plane"))
            .item(MenuItem::new("planes", "Hide all planes").disabled(true))
            .build(&theme);
        let anchor = app.world_mut().spawn(Node::default()).id();
        let popup = app.world_mut().spawn(menu).insert(ChildOf(anchor)).id();
        if clicked {
            app.world_mut().spawn(MenuDismissLayer);
        }
        app.update();
        popup
    }

    fn seen(app: &mut App) -> Vec<KeyCode> {
        std::mem::take(&mut app.world_mut().resource_mut::<Seen>().0)
    }

    // Issue #229: the keys an open menu takes reach nothing else, so no shortcut also fires.
    #[test]
    fn an_open_menu_takes_its_keys_from_the_app() {
        let mut app = keyboard_app();
        letter(&mut app, KeyCode::KeyP, "p");
        assert_eq!(seen(&mut app), [KeyCode::KeyP, KeyCode::KeyP]);
        let popup = open(&mut app, true);
        assert!(app.world().resource::<MenuKeys>().active());
        letter(&mut app, KeyCode::KeyP, "p");
        letter(&mut app, KeyCode::KeyL, "L");
        key(&mut app, KeyCode::ArrowDown, Key::ArrowDown, None);
        assert!(seen(&mut app).is_empty());
        let nav = app.world().get::<MenuNav>(popup).unwrap();
        assert_eq!(nav.filter(), "pL");
        // The first item with the text that can be chosen: not the disabled one.
        let highlight = nav.highlight().unwrap();
        assert_eq!(app.world().get::<Name>(highlight).unwrap().as_str(), "hide");
        // A chord is the app's.
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ControlLeft);
        letter(&mut app, KeyCode::KeyZ, "z");
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .release(KeyCode::ControlLeft);
        assert!(seen(&mut app).contains(&KeyCode::KeyZ));
        assert_eq!(app.world().get::<MenuNav>(popup).unwrap().filter(), "pL");
        // Escape clears the text, and only then closes the menu.
        key(&mut app, KeyCode::Escape, Key::Escape, None);
        assert_eq!(app.world().get::<MenuNav>(popup).unwrap().filter(), "");
        assert!(
            app.world()
                .get::<MenuNav>(popup)
                .unwrap()
                .highlight()
                .is_none()
        );
        key(&mut app, KeyCode::Escape, Key::Escape, None);
        assert!(app.world().get_entity(popup).is_err());
        assert!(seen(&mut app).is_empty());
        assert!(!app.world().resource::<MenuKeys>().active());
        letter(&mut app, KeyCode::KeyP, "p");
        assert_eq!(seen(&mut app), [KeyCode::KeyP, KeyCode::KeyP]);
    }

    /// The items chosen ([`super::MenuAction`]).
    #[derive(Resource, Default)]
    struct Chosen(Vec<String>);

    // Arrow Right or Enter opens a submenu and the keys act in it; Arrow Left goes back; Enter
    // on an item does what a click does.
    #[test]
    fn the_keys_work_a_submenu() {
        let mut app = keyboard_app();
        // (Once, where it starts: it goes on up through the menus to the anchor.)
        app.init_resource::<Chosen>().add_observer(
            |ev: On<super::MenuAction>, mut chosen: ResMut<Chosen>| {
                if ev.original_event_target() == ev.entity {
                    chosen.0.push(ev.item.clone());
                }
            },
        );
        let theme = crate::theme::Theme::default();
        let menu = Menu::new("test-menu")
            .item(MenuItem::new("rename", "Rename"))
            .item(MenuItem::new("select", "Select").submenu(vec![
                MenuItem::new("all", "Select all").into(),
                MenuItem::new("none", "Select none").into(),
            ]))
            .build(&theme);
        let anchor = app.world_mut().spawn(Node::default()).id();
        let root = app.world_mut().spawn(menu).insert(ChildOf(anchor)).id();
        app.world_mut().spawn(MenuDismissLayer);
        app.update();
        let popups = |app: &mut App| {
            let world = app.world_mut();
            let mut q = world.query_filtered::<Entity, With<MenuPopup>>();
            q.iter(world).collect::<Vec<_>>()
        };
        let highlight = |app: &App, popup: Entity| {
            let at = app.world().get::<MenuNav>(popup).unwrap().highlight()?;
            Some(app.world().get::<Name>(at).unwrap().to_string())
        };
        key(&mut app, KeyCode::ArrowDown, Key::ArrowDown, None);
        key(&mut app, KeyCode::ArrowDown, Key::ArrowDown, None);
        assert_eq!(highlight(&app, root).as_deref(), Some("select"));
        assert_eq!(popups(&mut app).len(), 1);
        key(&mut app, KeyCode::ArrowRight, Key::ArrowRight, None);
        let open = popups(&mut app);
        assert_eq!(open.len(), 2);
        let sub = *open.iter().find(|e| **e != root).unwrap();
        // Opened with the keyboard: its first item is highlighted, and the keys are its own.
        assert_eq!(highlight(&app, sub).as_deref(), Some("all"));
        key(&mut app, KeyCode::ArrowDown, Key::ArrowDown, None);
        assert_eq!(highlight(&app, sub).as_deref(), Some("none"));
        assert_eq!(highlight(&app, root).as_deref(), Some("select"));
        key(&mut app, KeyCode::ArrowLeft, Key::ArrowLeft, None);
        assert_eq!(popups(&mut app), [root]);
        assert_eq!(highlight(&app, root).as_deref(), Some("select"));
        // Escape goes back from a submenu the keyboard opened, too.
        key(&mut app, KeyCode::ArrowRight, Key::ArrowRight, None);
        assert_eq!(popups(&mut app).len(), 2);
        key(&mut app, KeyCode::Escape, Key::Escape, None);
        assert_eq!(popups(&mut app), [root]);
        // Enter opens it too, and then chooses in it.
        key(&mut app, KeyCode::Enter, Key::Enter, None);
        assert_eq!(popups(&mut app).len(), 2);
        assert!(app.world().resource::<Chosen>().0.is_empty());
        key(&mut app, KeyCode::Enter, Key::Enter, None);
        assert_eq!(app.world().resource::<Chosen>().0, ["all"]);
        assert!(popups(&mut app).is_empty());
        assert!(seen(&mut app).is_empty());
    }

    // From review: a command in a submenu is found from the menu's top. Its parent stays shown,
    // however deep the command is; a disabled parent's submenu can't be opened, so isn't searched.
    #[test]
    fn narrowing_searches_submenus() {
        let export: Vec<MenuEntry> = vec![
            MenuItem::new("step", "STEP").into(),
            MenuItem::new("more", "More formats")
                .submenu(vec![MenuItem::new("dxf", "Drawing exchange").into()])
                .into(),
        ];
        let locked: Vec<MenuEntry> = vec![MenuItem::new("secret", "Unreachable").into()];
        let rows = [
            item("Rename"),
            MenuRow::Separator,
            MenuRow::Item {
                label: "Export",
                enabled: true,
                submenu: &export,
            },
            MenuRow::Item {
                label: "Locked",
                enabled: false,
                submenu: &locked,
            },
        ];
        assert_eq!(left(&rows, "step"), ["Export"]);
        assert_eq!(left(&rows, "exchange"), ["Export"]);
        assert_eq!(left(&rows, "RE"), ["Rename", "-", "Export"]);
        assert_eq!(left(&rows, "unreach"), Vec::<String>::new());
        assert_eq!(left(&rows, "lock"), ["Locked"]);
        // The parent of a match can be chosen (Enter opens it); a disabled one never.
        assert_eq!(rows_choosable(&rows, "step"), [false, false, true, false]);
        assert!(entries_match(&export, "Exchange"));
        assert!(entries_match(&export, "form"));
        assert!(!entries_match(&export, "rename"));
        let off = vec![
            MenuItem::new("more", "More")
                .disabled(true)
                .submenu(export.clone())
                .into(),
        ];
        assert!(!entries_match(&off, "step"));
        assert!(entries_match(&off, "mor"));
    }

    // From review: typed text that only a submenu's item has leaves that submenu's item, which
    // Enter opens narrowed by the same text with the match highlighted; Enter again runs it.
    // Nothing nested runs from the top.
    #[test]
    fn typing_finds_a_command_in_a_submenu() {
        let mut app = keyboard_app();
        app.init_resource::<Chosen>().add_observer(
            |ev: On<super::MenuAction>, mut chosen: ResMut<Chosen>| {
                if ev.original_event_target() == ev.entity {
                    chosen.0.push(ev.item.clone());
                }
            },
        );
        let theme = crate::theme::Theme::default();
        let menu = Menu::new("test-menu")
            .item(MenuItem::new("rename", "Rename"))
            .item(MenuItem::new("select", "Select").submenu(vec![
                MenuItem::new("all", "Select all").into(),
                MenuItem::new("create", "Create selection").into(),
            ]))
            .build(&theme);
        let anchor = app.world_mut().spawn(Node::default()).id();
        let root = app.world_mut().spawn(menu).insert(ChildOf(anchor)).id();
        app.world_mut().spawn(MenuDismissLayer);
        app.update();
        assert_eq!(super::keyed_menu_rows(app.world_mut()), Some((2, false)));
        for c in ["c", "r", "e", "a"] {
            letter(&mut app, KeyCode::KeyC, c);
        }
        let name = |app: &App, e: Entity| app.world().get::<Name>(e).unwrap().to_string();
        let nav = app.world().get::<MenuNav>(root).unwrap().clone();
        assert_eq!(nav.filter(), "crea");
        assert_eq!(name(&app, nav.highlight().unwrap()), "select");
        assert_eq!(super::keyed_menu_rows(app.world_mut()), Some((1, false)));
        key(&mut app, KeyCode::Enter, Key::Enter, None);
        assert!(app.world().resource::<Chosen>().0.is_empty());
        let world = app.world_mut();
        let mut q = world.query_filtered::<Entity, With<MenuPopup>>();
        let open: Vec<Entity> = q.iter(world).collect();
        assert_eq!(open.len(), 2);
        let sub = *open.iter().find(|e| **e != root).unwrap();
        let nav = app.world().get::<MenuNav>(sub).unwrap().clone();
        assert_eq!(nav.filter(), "crea");
        assert_eq!(name(&app, nav.highlight().unwrap()), "create");
        // The probe counts the submenu's rows now: the one match.
        assert_eq!(super::keyed_menu_rows(app.world_mut()), Some((1, false)));
        key(&mut app, KeyCode::Enter, Key::Enter, None);
        assert_eq!(app.world().resource::<Chosen>().0, ["create"]);
        assert!(seen(&mut app).is_empty());
        // Text the item itself has, and nothing in its submenu: the submenu opens whole.
        let menu = Menu::new("test-menu")
            .item(MenuItem::new("rename", "Rename"))
            .item(
                MenuItem::new("view", "View").submenu(vec![MenuItem::new("front", "Front").into()]),
            )
            .build(&theme);
        let root = app.world_mut().spawn(menu).insert(ChildOf(anchor)).id();
        app.world_mut().spawn(MenuDismissLayer);
        app.update();
        letter(&mut app, KeyCode::KeyV, "v");
        key(&mut app, KeyCode::Enter, Key::Enter, None);
        let world = app.world_mut();
        let mut q = world.query_filtered::<(Entity, &MenuNav), With<MenuPopup>>();
        let sub = q.iter(world).find(|(e, _)| *e != root).unwrap().1;
        assert_eq!(sub.filter(), "");
    }

    // From review: a key that passes, in the same frame as a key the menu takes, is seen once
    // (it was read again a frame later when the menu wrote the frame's keys back after Bevy
    // had read them).
    #[test]
    fn a_passed_key_beside_a_taken_key_is_seen_once() {
        #[derive(Resource, Default)]
        struct Edges(Vec<KeyCode>, Vec<KeyCode>);
        let mut app = keyboard_app();
        app.init_resource::<Edges>().add_systems(
            Update,
            |pressed: Res<ButtonInput<KeyCode>>, mut edges: ResMut<Edges>| {
                edges.0.extend(pressed.get_just_pressed().copied());
                edges.1.extend(pressed.get_just_released().copied());
            },
        );
        let popup = open(&mut app, true);
        let message =
            |code: KeyCode, logical: Key, text: Option<&str>, state: ButtonState| KeyboardInput {
                key_code: code,
                logical_key: logical,
                state,
                text: text.map(Into::into),
                repeat: false,
                window: Entity::PLACEHOLDER,
            };
        // One frame: P (the menu's), and F1 pressed and released (the app's).
        let p = Key::Character("p".into());
        for m in [
            message(KeyCode::KeyP, p.clone(), Some("p"), ButtonState::Pressed),
            message(KeyCode::F1, Key::F1, None, ButtonState::Pressed),
            message(KeyCode::F1, Key::F1, None, ButtonState::Released),
            message(KeyCode::KeyP, p, None, ButtonState::Released),
        ] {
            app.world_mut().write_message(m);
        }
        for _ in 0..4 {
            app.update();
        }
        assert_eq!(app.world().get::<MenuNav>(popup).unwrap().filter(), "p");
        // The message once, and `ButtonInput`'s press once.
        assert_eq!(seen(&mut app), [KeyCode::F1, KeyCode::F1]);
        let edges = app.world().resource::<Edges>();
        assert_eq!(edges.0, [KeyCode::F1]);
        assert_eq!(edges.1, [KeyCode::F1]);
        assert!(
            !app.world()
                .resource::<ButtonInput<KeyCode>>()
                .pressed(KeyCode::KeyP)
        );
    }

    // From review: AltGr types characters on many layouts, and those narrow the menu; Ctrl, Super
    // and the left Alt make chords, which are the app's. Escape closes the menu with any of them.
    #[test]
    fn altgr_types_and_chords_pass() {
        let mut app = keyboard_app();
        let popup = open(&mut app, true);
        let hold = |app: &mut App, code: KeyCode, logical: Key, state: ButtonState| {
            app.world_mut().write_message(KeyboardInput {
                key_code: code,
                logical_key: logical,
                state,
                text: None,
                repeat: false,
                window: Entity::PLACEHOLDER,
            });
            app.update();
        };
        hold(
            &mut app,
            KeyCode::AltRight,
            Key::AltGraph,
            ButtonState::Pressed,
        );
        letter(&mut app, KeyCode::KeyQ, "@");
        letter(&mut app, KeyCode::KeyE, "€");
        // Windows reports AltGr as Ctrl and Alt together.
        hold(
            &mut app,
            KeyCode::ControlLeft,
            Key::Control,
            ButtonState::Pressed,
        );
        letter(&mut app, KeyCode::Digit7, "{");
        hold(
            &mut app,
            KeyCode::ControlLeft,
            Key::Control,
            ButtonState::Released,
        );
        // (Not a character: a chord.)
        key(&mut app, KeyCode::ArrowDown, Key::ArrowDown, None);
        hold(
            &mut app,
            KeyCode::AltRight,
            Key::AltGraph,
            ButtonState::Released,
        );
        assert_eq!(app.world().get::<MenuNav>(popup).unwrap().filter(), "@€{");
        let passed = seen(&mut app);
        assert!(passed.contains(&KeyCode::ArrowDown));
        assert!(!passed.contains(&KeyCode::KeyQ) && !passed.contains(&KeyCode::Digit7));
        for (code, logical) in [
            (KeyCode::AltLeft, Key::Alt),
            (KeyCode::SuperLeft, Key::Super),
            (KeyCode::ControlRight, Key::Control),
        ] {
            // In the frame the modifier goes down, too.
            app.world_mut().write_message(KeyboardInput {
                key_code: code,
                logical_key: logical.clone(),
                state: ButtonState::Pressed,
                text: None,
                repeat: false,
                window: Entity::PLACEHOLDER,
            });
            letter(&mut app, KeyCode::KeyS, "s");
            hold(&mut app, code, logical, ButtonState::Released);
            assert!(seen(&mut app).contains(&KeyCode::KeyS), "{code:?}");
        }
        assert_eq!(app.world().get::<MenuNav>(popup).unwrap().filter(), "@€{");
        // Ctrl+Escape closes the menu (text typed or not), and is the menu's.
        hold(
            &mut app,
            KeyCode::ControlLeft,
            Key::Control,
            ButtonState::Pressed,
        );
        seen(&mut app);
        key(&mut app, KeyCode::Escape, Key::Escape, None);
        assert!(app.world().get_entity(popup).is_err());
        assert!(seen(&mut app).is_empty());
    }

    // From review: with a text field focused the menu still closes on Escape, and that Escape is
    // the menu's: the field and the dialog behind would act on it too, the menu being gone by
    // the time they look.
    #[test]
    fn escape_that_closes_a_menu_reaches_nothing_else() {
        let mut app = keyboard_app();
        app.init_resource::<InputFocus>();
        let field = app.world_mut().spawn(crate::input::KeyboardField).id();
        let popup = open(&mut app, true);
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(field, bevy::input_focus::FocusCause::Pressed);
        // Typing is the field's.
        letter(&mut app, KeyCode::KeyP, "p");
        assert_eq!(seen(&mut app), [KeyCode::KeyP, KeyCode::KeyP]);
        assert_eq!(app.world().get::<MenuNav>(popup).unwrap().filter(), "");
        key(&mut app, KeyCode::Escape, Key::Escape, None);
        assert!(app.world().get_entity(popup).is_err());
        assert!(seen(&mut app).is_empty());
        // The next one is the field's again.
        key(&mut app, KeyCode::Escape, Key::Escape, None);
        assert_eq!(seen(&mut app), [KeyCode::Escape, KeyCode::Escape]);
    }

    // A menu that is open only because the pointer rests on its button leaves the keys alone.
    #[test]
    fn a_hover_menu_the_pointer_has_not_entered_takes_no_keys() {
        let mut app = keyboard_app();
        let popup = open(&mut app, false);
        let anchor = app
            .world_mut()
            .spawn(super::HoverMenuAnchor {
                button: Entity::PLACEHOLDER,
                away: 0,
                engaged: false,
            })
            .id();
        app.world_mut().entity_mut(popup).insert(ChildOf(anchor));
        app.update();
        letter(&mut app, KeyCode::KeyS, "s");
        assert_eq!(seen(&mut app), [KeyCode::KeyS, KeyCode::KeyS]);
        assert_eq!(app.world().get::<MenuNav>(popup).unwrap().filter(), "");
        // The pointer on one of its items: the menu's from then on.
        app.world_mut()
            .get_mut::<super::HoverMenuAnchor>(anchor)
            .unwrap()
            .engaged = true;
        letter(&mut app, KeyCode::KeyS, "s");
        assert!(seen(&mut app).is_empty());
        assert_eq!(app.world().get::<MenuNav>(popup).unwrap().filter(), "s");
        assert!(app.world().get::<MenuPopup>(popup).is_some());
    }

    #[test]
    fn a_long_menu_is_capped_and_stays_capped() {
        // 680 px of rows, 600 px of room: capped to the room.
        let first = menu_cap(None, 680.0, 600.0, None);
        assert_eq!(first, Some(600.0));
        // Capped, it measures no taller than the room: it must not spring back to its natural
        // height (the flip-flop that made the hover lag a row).
        assert_eq!(menu_cap(None, 598.0, 600.0, first), Some(600.0));
        // A short menu isn't capped; the menu's own cap wins when it fits.
        assert_eq!(menu_cap(None, 300.0, 600.0, None), None);
        assert_eq!(menu_cap(Some(250.0), 680.0, 600.0, None), Some(250.0));
        // Its own cap taller than the room: the room.
        assert_eq!(menu_cap(Some(900.0), 680.0, 600.0, None), Some(600.0));
    }
}
