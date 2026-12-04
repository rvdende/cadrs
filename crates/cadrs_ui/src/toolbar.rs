//! Toolbar pieces, modeled on Onshape's feature toolbar and gpui-component's `Button` in
//! toolbar use: [`ToolButton`] (an icon, with a small triangle in its corner for tools with a
//! menu of variants, so it is no wider than the others),
//! [`toolbar_separator`] (the thin rule between groups) and [`Kbd`] (a keycap, as in
//! "Search tools… alt c").
//!
//! Tool buttons trigger `bevy::ui_widgets::Activate` like every other button.

use std::borrow::Cow;

use bevy::ecs::spawn::SpawnWith;
use bevy::input_focus::tab_navigation::TabIndex;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::FontWeight;
use bevy::ui_widgets::Button as WidgetButton;

use crate::button::ButtonTooltip;
use crate::icon::icon;
use crate::style::{InheritFg, InitState, StateColors, VisualState, Visuals};
use crate::theme::Theme;

/// Builder for a toolbar button: a 20 px icon in a 28 px square, or a wider button when it has a
/// label (like "✎ Sketch").
#[derive(Debug, Clone)]
pub struct ToolButton {
    name: Cow<'static, str>,
    icon: Cow<'static, str>,
    label: Option<String>,
    dropdown: bool,
    disabled: bool,
    selected: bool,
    force: Option<VisualState>,
    tooltip: Option<String>,
    caption: Option<String>,
    shortcut: Option<String>,
    icon_size: f32,
}

/// What a [`ToolButton`] is called under its icon ([`ToolbarLabels`]) and in its group's menu
/// ([`toolbar_group`]), and its shortcut there.
#[derive(Component, Debug, Clone, Default)]
pub struct ToolFace {
    pub label: String,
    pub shortcut: Option<String>,
    /// Its padding as an icon alone.
    pad: f32,
}

/// A [`ToolButton`]'s label under its icon, shown with [`ToolbarLabels`].
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct ToolCaption;

/// A [`ToolButton`]'s shortcut in its corner, shown with [`ToolbarLabels`].
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct ToolKey;

/// The size of a [`ToolKey`]'s text.
const KEY_FONT: f32 = 10.0;

/// A shortcut as keys say it: "Shift+E" is ⇧E, "Ctrl+Alt+C" ⌃⌥C.
pub fn key_glyphs(shortcut: &str) -> String {
    shortcut
        .split('+')
        .map(|key| match key.trim() {
            "Shift" => "⇧".to_string(),
            "Ctrl" => "⌃".to_string(),
            "Alt" => "⌥".to_string(),
            "Cmd" | "Meta" => "⌘".to_string(),
            k => k.to_uppercase(),
        })
        .collect()
}

impl ToolFace {
    /// Names the tool anew, from a text as a tooltip has it ("Fillet (Shift+F)").
    pub fn set(&mut self, text: &str) {
        let (label, shortcut) = face_of(text);
        self.label = label;
        self.shortcut = shortcut;
    }
}

/// "Extrude (Shift+E)" is Extrude, with the shortcut Shift+E; "Import (a STEP file)" is Import.
fn face_of(text: &str) -> (String, Option<String>) {
    match text.split_once(" (") {
        Some((label, rest)) => {
            let inside = rest.trim_end_matches(')');
            let shortcut = (!inside.contains(' ')).then(|| inside.to_string());
            (label.to_string(), shortcut)
        }
        None => (text.to_string(), None),
    }
}

impl ToolButton {
    pub fn new(name: impl Into<Cow<'static, str>>, icon: impl Into<Cow<'static, str>>) -> Self {
        Self {
            name: name.into(),
            icon: icon.into(),
            label: None,
            dropdown: false,
            disabled: false,
            selected: false,
            force: None,
            tooltip: None,
            caption: None,
            shortcut: None,
            icon_size: 24.0,
        }
    }

    /// A text label after the icon (Onshape shows one only on Sketch and Insert).
    pub fn label(mut self, l: impl Into<String>) -> Self {
        self.label = Some(l.into());
        self
    }

    /// Marks the button's lower right corner with a small triangle, for tools with a menu of
    /// variants.
    pub fn dropdown(mut self, d: bool) -> Self {
        self.dropdown = d;
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }

    pub fn force_state(mut self, s: VisualState) -> Self {
        self.force = Some(s);
        self
    }

    pub fn tooltip(mut self, t: impl Into<String>) -> Self {
        self.tooltip = Some(t.into());
        self
    }

    /// What the tool is called under its icon and in its group's menu, where its tooltip says
    /// more than its name (or it has none).
    pub fn caption(mut self, c: impl Into<String>) -> Self {
        self.caption = Some(c.into());
        self
    }

    /// The tool's shortcut ("Shift+S"), for a button whose tooltip or caption doesn't say it.
    pub fn shortcut(mut self, s: impl Into<String>) -> Self {
        self.shortcut = Some(s.into());
        self
    }

    pub fn icon_size(mut self, px: f32) -> Self {
        self.icon_size = px;
        self
    }

    pub fn build(self, theme: &Theme) -> impl Bundle {
        let visuals = Visuals {
            background: StateColors::new(
                Color::NONE,
                theme.ghost_hover,
                theme.ghost_active,
                Color::NONE,
            )
            .with_selected(theme.list_selected),
            border: StateColors::all(Color::NONE),
            foreground: StateColors::new(
                theme.tool_foreground,
                theme.foreground,
                theme.foreground,
                theme.tool_disabled_foreground,
            )
            .with_selected(theme.link),
            focus_ring: theme.focus_ring,
        };
        let fg = visuals.foreground.normal;
        let icon_name = self.icon;
        let icon_size = self.icon_size;
        let dropdown = self.dropdown;
        let label = self.label.clone();
        // The caret gets its own name so scenarios can open the dropdown without coordinates.
        let caret_name = format!("{}-caret", self.name);
        // Onshape's text tool buttons (Sketch, Insert) are semibold (`screens/05a`).
        let font = theme.font(theme.font_base, FontWeight::SEMIBOLD);
        let pad = if label.is_some() { 6.0 } else { 0.0 };
        let (tip_label, shortcut) = self.tooltip.as_deref().map(face_of).unwrap_or_default();
        // (A caption may be a tooltip's text too.)
        let (label_text, shortcut) = match self.caption.as_deref().map(face_of) {
            Some((l, s)) => (l, s.or(shortcut)),
            None => (label.clone().unwrap_or(tip_label), shortcut),
        };
        let shortcut = self.shortcut.or(shortcut);
        let key = shortcut.as_deref().map(key_glyphs);
        let key_font = theme.font(KEY_FONT, FontWeight::SEMIBOLD);
        let key_color = theme.muted_foreground;
        let face = ToolFace {
            label: label_text,
            shortcut,
            pad,
        };
        // (A button with a label of its own has it under its icon already.)
        let caption = label.is_none().then(|| face.label.clone());
        let caption_font = theme.font(theme.font_xs, FontWeight::MEDIUM);
        (
            Name::new(self.name.into_owned()),
            Node {
                height: Val::Px(32.0),
                min_width: Val::Px(32.0),
                padding: UiRect::horizontal(Val::Px(pad)),
                border_radius: BorderRadius::all(Val::Px(theme.radius)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                column_gap: Val::Px(if label.is_some() { 5.0 } else { 3.0 }),
                flex_shrink: 0.0,
                ..default()
            },
            WidgetButton,
            Hovered::default(),
            TabIndex(0),
            visuals,
            InitState {
                disabled: self.disabled,
                selected: self.selected,
                force: self.force,
            },
            crate::button::ToolTooltip,
            ButtonTooltip(self.tooltip),
            face,
            Children::spawn(SpawnWith(move |p: &mut ChildSpawner| {
                p.spawn((icon(icon_name, icon_size, fg), InheritFg, Pickable::IGNORE));
                // Its shortcut in its upper right corner, as a keyboard's keys say it (⇧E),
                // shown with [`ToolbarLabels`].
                if let Some(key) = key {
                    p.spawn((
                        Text::new(key),
                        key_font,
                        TextColor(key_color),
                        TextLayout::no_wrap(),
                        ToolKey,
                        Node {
                            position_type: PositionType::Absolute,
                            top: Val::Px(1.0),
                            right: Val::Px(3.0),
                            display: Display::None,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                }
                if let Some(c) = caption {
                    p.spawn((
                        Text::new(c),
                        caption_font,
                        TextColor(fg),
                        TextLayout::no_wrap(),
                        ToolCaption,
                        Node {
                            display: Display::None,
                            ..default()
                        },
                        InheritFg,
                        Pickable::IGNORE,
                    ));
                }
                if let Some(l) = label {
                    p.spawn((
                        Text::new(l),
                        font,
                        TextColor(fg),
                        TextLayout::no_wrap(),
                        InheritFg,
                        Pickable::IGNORE,
                    ));
                }
                if dropdown {
                    p.spawn((
                        Name::new(caret_name),
                        crate::icon::icon_in(
                            "dropdown-corner",
                            6.0,
                            fg,
                            Node {
                                position_type: PositionType::Absolute,
                                right: Val::Px(3.0),
                                bottom: Val::Px(3.0),
                                ..default()
                            },
                        ),
                        InheritFg,
                        Pickable::IGNORE,
                    ));
                }
            })),
        )
    }
}

/// A tool button's height, which is a toolbar row's.
pub const TOOL_ROW_HEIGHT: f32 = 32.0;
/// The gap between a toolbar's rows.
pub const TOOL_ROW_GAP: f32 = 2.0;

/// How many rows of tools the toolbars have (1 to 5; the app sets it from the preference).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolbarRows(pub u8);

impl Default for ToolbarRows {
    fn default() -> Self {
        Self(2)
    }
}

impl ToolbarRows {
    fn count(self) -> u8 {
        self.0.clamp(1, 5)
    }

    /// The height of the rows together.
    pub fn height(self) -> f32 {
        let n = f32::from(self.count());
        n * TOOL_ROW_HEIGHT + (n - 1.0) * TOOL_ROW_GAP
    }
}

/// A toolbar's tools ([`toolbar_grid`]): [`ToolbarRows`] rows, filled a column at a time, so
/// the tools keep their order from left to right however many rows there are.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct ToolbarGrid;

/// A [`ToolbarGrid`]'s child as tall as all its rows, less `inset`: a separator, which so
/// also ends the column before it, or a button that stands apart (Sketch).
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct ToolbarSpan {
    pub inset: f32,
    /// Its icon above its label while there is more than one row.
    pub stack: bool,
}

/// A [`ToolbarGrid`]'s child that sits in the last row, with nothing above it.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct ToolbarLastRow;

/// The node of a toolbar's tools: spawn it with [`ToolbarGrid`].
pub fn toolbar_grid(rows: ToolbarRows) -> Node {
    Node {
        display: Display::Grid,
        grid_auto_flow: GridAutoFlow::Column,
        grid_template_rows: RepeatedGridTrack::px(u16::from(rows.count()), TOOL_ROW_HEIGHT),
        row_gap: Val::Px(TOOL_ROW_GAP),
        column_gap: Val::Px(3.0),
        align_items: AlignItems::Center,
        justify_items: JustifyItems::Center,
        flex_shrink: 0.0,
        ..default()
    }
}

/// Whether the toolbars' tools have their names under them (the app sets it from the
/// preference): then a group shows its first tools, large, over the group's name, which opens
/// a menu of them all ([`toolbar_group`]); [`ToolbarRows`] is for the tools without names.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolbarLabels(pub bool);

impl Default for ToolbarLabels {
    fn default() -> Self {
        Self(true)
    }
}

/// The rule between a toolbar's groups ([`toolbar_separator`]).
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct ToolbarSeparator;

/// A group's name under its tools ([`toolbar_group`]), and how many of the group's tools show
/// with [`ToolbarLabels`]: the others are in its menu.
#[derive(Component, Debug, Clone, Copy)]
pub struct ToolbarGroup {
    pub featured: usize,
}

/// On a [`ToolButton`] with a menu of tools (a [`crate::HoverMenuOnly`] one, or Fillet's): the
/// menu, whose tools its group's menu lists in the button's place (one list, by name, no
/// submenus), so the button needn't show with [`ToolbarLabels`]. An item picked there comes to the button as a [`ToolMenuPick`]; the
/// button's own menu should send the same.
#[derive(Component, Clone, Copy)]
pub struct ToolSubmenu(pub fn() -> crate::Menu);

/// An item of a tool's menu was picked ([`ToolSubmenu`]): `item` is its name.
#[derive(EntityEvent, Debug, Clone)]
pub struct ToolMenuPick {
    pub entity: Entity,
    pub item: String,
}

/// A tool not shown with [`ToolbarLabels`]: past its group's first, in the group's menu.
#[derive(Component, Debug, Clone, Copy, Default)]
pub(crate) struct ToolbarCollapsed;

/// A tool with its name under it, and a group's name.
const LABELLED_HEIGHT: f32 = 50.0;
const GROUP_HEIGHT: f32 = 20.0;
/// The row of tabs over them ([`toolbar_tabs`]).
const TAB_HEIGHT: f32 = 22.0;

/// A toolbar's tabs ([`toolbar_tabs`]), shown with [`ToolbarLabels`] over the tools: the tools
/// after a [`ToolbarSection`] show while its tab is the active one.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct ToolbarTabs {
    pub active: usize,
}

/// One of a [`ToolbarTabs`]' tabs.
#[derive(Component, Debug, Clone, Copy)]
struct ToolbarTabButton(usize);

/// Where a tab's tools start in a [`ToolbarGrid`] ([`toolbar_section`]): those up to the next
/// section are the tab's.
#[derive(Component, Debug, Clone, Copy)]
pub struct ToolbarSection(pub usize);

/// A tab of a [`ToolbarTabs`] was picked (on the tabs).
#[derive(EntityEvent, Debug, Clone)]
pub struct ToolbarTabPicked {
    pub entity: Entity,
    pub index: usize,
}

/// The tabs of a toolbar, a [`ToolbarGrid`]'s child before its [`toolbar_section`]s: `tabs` are
/// the [`ToolbarSection`] each shows, its name and its label, `active` the section shown first.
/// A tab is named `<name>-<tab>`; the + after them, `<name>-add`, is a [`crate::HoverMenu`]
/// whose menu the app opens. Tools before the tabs in the grid stay whatever the tab.
pub fn toolbar_tabs(
    name: &str,
    tabs: Vec<(usize, String, String)>,
    active: usize,
    theme: &Theme,
) -> impl Bundle {
    // A tab is its name over a line, which shows in the accent under the active one.
    let visuals = Visuals {
        background: StateColors::new(
            Color::NONE,
            theme.ghost_hover,
            theme.ghost_active,
            Color::NONE,
        )
        .with_selected(Color::NONE),
        border: StateColors::all(Color::NONE).with_selected(theme.primary),
        foreground: StateColors::new(
            theme.muted_foreground,
            theme.foreground,
            theme.foreground,
            theme.tool_disabled_foreground,
        )
        .with_selected(theme.foreground),
        focus_ring: theme.focus_ring,
    };
    let fg = visuals.foreground.normal;
    let font = theme.font(theme.font_sm, FontWeight::SEMIBOLD);
    let radius = theme.radius;
    let prefix = name.to_string();
    let add = crate::button::IconButton::new(format!("{prefix}-add"), "plus")
        .icon_size(14.0)
        .build(theme);
    (
        Name::new(prefix.clone()),
        ToolbarTabs { active },
        Node {
            display: Display::None,
            height: Val::Px(TAB_HEIGHT),
            justify_self: JustifySelf::Start,
            align_items: AlignItems::Center,
            column_gap: Val::Px(2.0),
            ..default()
        },
        Children::spawn(SpawnWith(move |p: &mut ChildSpawner| {
            for (index, tab, label) in tabs {
                p.spawn((
                    Name::new(format!("{prefix}-{tab}")),
                    ToolbarTabButton(index),
                    Node {
                        height: Val::Px(TAB_HEIGHT),
                        padding: UiRect::horizontal(Val::Px(10.0)),
                        align_items: AlignItems::Center,
                        border: UiRect::bottom(Val::Px(2.0)),
                        border_radius: BorderRadius::top(Val::Px(radius)),
                        ..default()
                    },
                    WidgetButton,
                    Hovered::default(),
                    TabIndex(0),
                    visuals.clone(),
                    InitState {
                        selected: index == active,
                        ..default()
                    },
                    bevy::ui_widgets::observe(pick_tab),
                    children![(
                        Text::new(label),
                        font.clone(),
                        TextColor(fg),
                        TextLayout::no_wrap(),
                        InheritFg,
                        Pickable::IGNORE,
                    )],
                ));
            }
            p.spawn((add, crate::HoverMenu, crate::HoverMenuOnly))
                .insert(Node {
                    width: Val::Px(TAB_HEIGHT - 2.0),
                    height: Val::Px(TAB_HEIGHT - 2.0),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    border_radius: BorderRadius::all(Val::Px(radius)),
                    ..default()
                });
        })),
    )
}

fn pick_tab(
    ev: On<bevy::ui_widgets::Activate>,
    buttons: Query<(&ToolbarTabButton, &ChildOf)>,
    mut bars: Query<(&mut ToolbarTabs, &Children)>,
    mut commands: Commands,
) {
    let Ok((picked, parent)) = buttons.get(ev.entity) else {
        return;
    };
    let Ok((mut bar, children)) = bars.get_mut(parent.parent()) else {
        return;
    };
    if bar.active == picked.0 {
        return;
    }
    bar.active = picked.0;
    for child in children.iter() {
        if let Ok((b, _)) = buttons.get(child) {
            if b.0 == picked.0 {
                commands.entity(child).insert(crate::Selected);
            } else {
                commands.entity(child).remove::<crate::Selected>();
            }
        }
    }
    commands.trigger(ToolbarTabPicked {
        entity: parent.parent(),
        index: picked.0,
    });
}

/// Where the tools of tab `index` start in a [`ToolbarGrid`] with [`toolbar_tabs`]. Without
/// labels there are no tabs, and it is the rule between one tab's tools and the next's.
pub fn toolbar_section(index: usize, theme: &Theme) -> impl Bundle {
    (toolbar_separator(theme), ToolbarSection(index))
}

/// The name of the group of tools that follow it in a [`ToolbarGrid`], up to the next
/// separator. It shows with [`ToolbarLabels`], under the group, and opens a menu of all the
/// group's tools: an item there does what the tool's button does.
pub fn toolbar_group(
    name: impl Into<Cow<'static, str>>,
    label: impl Into<String>,
    featured: usize,
    theme: &Theme,
) -> impl Bundle {
    let visuals = Visuals {
        background: StateColors::new(
            Color::NONE,
            theme.ghost_hover,
            theme.ghost_active,
            Color::NONE,
        ),
        border: StateColors::all(Color::NONE),
        foreground: StateColors::new(
            theme.muted_foreground,
            theme.foreground,
            theme.foreground,
            theme.tool_disabled_foreground,
        ),
        focus_ring: theme.focus_ring,
    };
    let fg = visuals.foreground.normal;
    let font = theme.font(theme.font_xs, FontWeight::MEDIUM);
    let label = label.into();
    (
        Name::new(name.into().into_owned()),
        ToolbarGroup { featured },
        Node {
            display: Display::None,
            height: Val::Px(GROUP_HEIGHT),
            justify_self: JustifySelf::Stretch,
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            column_gap: Val::Px(3.0),
            padding: UiRect::horizontal(Val::Px(4.0)),
            border_radius: BorderRadius::all(Val::Px(theme.radius)),
            ..default()
        },
        WidgetButton,
        Hovered::default(),
        TabIndex(0),
        visuals,
        InitState::default(),
        // Its menu opens as the pointer comes over it, or on a click.
        crate::HoverMenu,
        crate::HoverMenuOnly,
        Children::spawn(SpawnWith(move |p: &mut ChildSpawner| {
            p.spawn((
                Text::new(label),
                font,
                TextColor(fg),
                TextLayout::no_wrap(),
                InheritFg,
                Pickable::IGNORE,
            ));
            p.spawn((icon("chevron-down", 12.0, fg), InheritFg, Pickable::IGNORE));
        })),
        bevy::ui_widgets::observe(open_group_menu),
    )
}

/// What ends a group's tools: the next separator or group.
type GroupEnd = Or<(With<ToolbarSeparator>, With<ToolbarGroup>)>;

/// A tool as a group's menu lists it.
type GroupTool<'a> = (
    &'a ToolFace,
    &'a Node,
    Has<ToolbarCollapsed>,
    Has<crate::HoverMenuOnly>,
    Option<&'a ToolSubmenu>,
);

/// The tools of the group named by `caption`: the [`ToolButton`]s after it up to the next
/// separator or group (one inside a plain node counts, as a button with a ▾ beside it). Not
/// one that only opens a menu the group's can't show ([`ToolSubmenu`]): it always shows.
fn group_tools(
    caption: Entity,
    parents: &Query<&ChildOf>,
    children: &Query<&Children>,
    ends: &Query<(), GroupEnd>,
    faces: &Query<GroupTool>,
) -> Vec<Entity> {
    let Ok(siblings) = parents.get(caption).and_then(|p| children.get(p.parent())) else {
        return Vec::new();
    };
    let listed = |e: Entity| {
        faces.get(e).is_ok_and(|(_, n, collapsed, only, submenu)| {
            (collapsed || n.display != Display::None) && (!only || submenu.is_some())
        })
    };
    siblings
        .iter()
        .skip_while(|e| *e != caption)
        .skip(1)
        .take_while(|e| !ends.contains(*e))
        .filter_map(|e| {
            if faces.contains(e) {
                return listed(e).then_some(e);
            }
            children.get(e).ok()?.iter().find(|c| listed(*c))
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn open_group_menu(
    ev: On<crate::HoverMenuRequested>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    ends: Query<(), GroupEnd>,
    faces: Query<GroupTool>,
    icons: Query<&crate::Icon>,
    disabled: Query<(), With<bevy::ui::InteractionDisabled>>,
    q: Query<(&ComputedNode, &UiGlobalTransform)>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    let tools = group_tools(ev.entity, &parents, &children, &ends, &faces);
    if tools.is_empty() {
        return;
    }
    // Every tool of the group, by name: a tool with a menu of its own (Thicken's Fill and
    // Helix, Fillet's Chamfer) has its tools listed instead, all in this one list.
    let mut items: Vec<crate::MenuItem> = Vec::new();
    // The items of the tools' own menus, and whose they are.
    let mut picks: Vec<(String, Entity)> = Vec::new();
    for (i, tool) in tools.iter().enumerate() {
        let Ok((face, .., submenu)) = faces.get(*tool) else {
            continue;
        };
        if let Some(submenu) = submenu {
            let off = disabled.contains(*tool);
            for entry in (submenu.0)().into_entries() {
                if let crate::MenuEntry::Item(mut item) = entry {
                    picks.push((item.name().to_string(), *tool));
                    // "Fillet (Shift+F)" (a tooltip's text) is Fillet, with its shortcut.
                    let (label, shortcut) = face_of(item.text());
                    item = item.label(label);
                    if let Some(s) = shortcut {
                        item = item.shortcut(s);
                    }
                    items.push(if off { item.disabled(true) } else { item });
                }
            }
            continue;
        }
        let mut item = crate::MenuItem::new(format!("toolbar-group-menu-{i}"), face.label.clone())
            .disabled(disabled.contains(*tool));
        // The tool's icon as it is now (a button that shows the tool picked last).
        if let Some(icon) = children
            .get(*tool)
            .ok()
            .and_then(|c| c.iter().find_map(|c| icons.get(c).ok()))
        {
            item = item.icon(icon.name.clone());
        }
        if let Some(s) = &face.shortcut {
            item = item.shortcut(s.clone());
        }
        items.push(item);
    }
    // In alphabetical order, as the language spells them (case aside).
    items.sort_by_cached_key(|item| item.text().to_lowercase());
    let menu = items.into_iter().fold(
        crate::Menu::new("toolbar-group-menu").min_width(190.0),
        crate::Menu::item,
    );
    // Under the group's name, from its left end.
    let at = q.get(ev.entity).map_or(Vec2::ZERO, |(n, t)| {
        let s = n.inverse_scale_factor();
        let size = n.size() * s;
        t.translation * s + Vec2::new(-size.x / 2.0, size.y / 2.0 + 2.0)
    });
    let anchor = crate::open_hover_menu(&mut commands, ev.entity, at, menu.build(&theme));
    commands
        .entity(anchor)
        .observe(move |ev: On<crate::MenuAction>, mut commands: Commands| {
            if let Some((_, entity)) = picks.iter().find(|(item, _)| *item == ev.item) {
                commands.trigger(ToolMenuPick {
                    entity: *entity,
                    item: ev.item.clone(),
                });
                return;
            }
            let tool = ev
                .item
                .strip_prefix("toolbar-group-menu-")
                .and_then(|i| i.parse::<usize>().ok())
                .and_then(|i| tools.get(i).copied());
            if let Some(entity) = tool {
                commands.trigger(bevy::ui_widgets::Activate { entity });
            }
        });
}

/// Lays the toolbars' tools out: in [`ToolbarRows`] rows a column at a time, or with
/// [`ToolbarLabels`] in one row of named tools over their groups' names. Again when either
/// changes, and when a toolbar's tools do (new ones, one shown or hidden).
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn layout_toolbars(
    rows: Res<ToolbarRows>,
    labels: Res<ToolbarLabels>,
    mut grids: Query<(&mut Node, Option<&Children>), With<ToolbarGrid>>,
    new_grids: Query<
        (),
        (
            With<ToolbarGrid>,
            Or<(Added<ToolbarGrid>, Changed<Children>)>,
        ),
    >,
    // (One or the other: both read the tools' nodes.)
    mut tools: ParamSet<(
        Query<
            &ChildOf,
            (
                Changed<Node>,
                Without<ToolbarGrid>,
                Without<ToolCaption>,
                Without<ToolKey>,
            ),
        >,
        Query<
            (
                &mut Node,
                (Has<ToolbarTabs>, Option<&ToolbarSection>),
                Option<&ToolbarSpan>,
                Has<ToolbarLastRow>,
                Has<ToolbarSeparator>,
                Option<&ToolbarGroup>,
                Has<ToolbarCollapsed>,
                // (It only opens a menu, and one its group's menu can't show: never hidden.)
                (Has<crate::HoverMenuOnly>, Has<ToolSubmenu>),
                Option<&ToolFace>,
                Option<&Children>,
                Option<&mut Visuals>,
            ),
            (Without<ToolbarGrid>, Without<ToolCaption>, Without<ToolKey>),
        >,
    )>,
    // A tool's name under its icon, and its shortcut in its corner.
    mut captions: Query<
        (&mut Node, Has<ToolKey>),
        (Or<(With<ToolCaption>, With<ToolKey>)>, Without<ToolbarGrid>),
    >,
    tabs: Query<&ToolbarTabs>,
    changed_tabs: Query<(), Changed<ToolbarTabs>>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    let dirty = rows.is_changed()
        || labels.is_changed()
        || !changed_tabs.is_empty()
        || theme.is_changed()
        || !new_grids.is_empty()
        || tools.p0().iter().any(|p| grids.contains(p.parent()));
    if !dirty {
        return;
    }
    let mut items = tools.p1();
    let n = u16::from(rows.count());
    let labelled_height = LABELLED_HEIGHT + TOOL_ROW_GAP + GROUP_HEIGHT;
    for (mut grid, children) in &mut grids {
        // The active tab, of a toolbar with labels that has tabs: they are its first row.
        let active = children
            .into_iter()
            .flatten()
            .find_map(|c| tabs.get(*c).ok())
            .filter(|_| labels.0)
            .map(|t| t.active);
        let top: i16 = if active.is_some() { 2 } else { 1 };
        let template = if labels.0 {
            let mut rows = vec![
                RepeatedGridTrack::px(1, LABELLED_HEIGHT),
                RepeatedGridTrack::px(1, GROUP_HEIGHT),
            ];
            if active.is_some() {
                rows.insert(0, RepeatedGridTrack::px(1, TAB_HEIGHT));
            }
            rows
        } else {
            RepeatedGridTrack::px(n, TOOL_ROW_HEIGHT)
        };
        if grid.grid_template_rows != template {
            grid.grid_template_rows = template;
        }
        let Some(children) = children else {
            continue;
        };
        // The tab whose tools these are, and the tabs with the column they start in.
        let mut section: Option<usize> = None;
        let mut tabs_at: Option<(Entity, i16)> = None;
        // With labels: the column the next tool goes in, and the group being filled (its
        // name, its first column, how many of its tools show, and may).
        let mut column: i16 = 1;
        let mut group: Option<(Entity, i16, usize, usize)> = None;
        let mut groups = Vec::new();
        for child in children.iter() {
            let Ok((
                mut node,
                (is_tabs, section_start),
                span,
                last,
                separator,
                caption,
                collapsed,
                menu,
                face,
                kids,
                visuals,
            )) = items.get_mut(child)
            else {
                continue;
            };
            let stays = menu.0 && !menu.1;
            let mut want = node.clone();
            let mut show_caption = false;
            if is_tabs {
                tabs_at = Some((child, column));
                continue;
            }
            if let Some(start) = section_start {
                groups.extend(group.take());
                section = Some(start.0);
                // With labels the tabs say where a tab's tools start; without, a rule does.
                want.display = if labels.0 || start.0 == 0 {
                    Display::None
                } else {
                    Display::Flex
                };
                if labels.0 {
                    if *node != want {
                        *node = want;
                    }
                    continue;
                }
            }
            // (Another tab's: not shown.)
            let off_tab = active.is_some_and(|a| section.is_some_and(|s| s != a));
            // What stands before the tabs is as tall as the tabs and the tools together.
            let (row, row_span, taller) = if active.is_some() && tabs_at.is_none() {
                (1, 3, TAB_HEIGHT + TOOL_ROW_GAP)
            } else {
                (top, 2, 0.0)
            };
            if let Some(caption) = caption {
                if !off_tab {
                    groups.extend(group.replace((child, column, 0, caption.featured)));
                }
                continue;
            }
            // (Hidden by someone else: not a tool now.)
            let hidden = node.display == Display::None && !collapsed;
            if !labels.0 {
                if collapsed {
                    want.display = Display::Flex;
                    commands.entity(child).remove::<ToolbarCollapsed>();
                }
                want.grid_column = GridPlacement::default();
                want.align_self = AlignSelf::Auto;
                if let Some(span) = span {
                    want.grid_row = GridPlacement::span(n);
                    want.height = Val::Px(rows.height() - span.inset);
                    if span.stack {
                        want.flex_direction = if n > 1 {
                            FlexDirection::Column
                        } else {
                            FlexDirection::Row
                        };
                    }
                } else if last {
                    want.grid_row = GridPlacement::start(n as i16);
                } else {
                    want.grid_row = GridPlacement::default();
                    if let Some(face) = face {
                        want.flex_direction = FlexDirection::Row;
                        want.height = Val::Px(TOOL_ROW_HEIGHT);
                        want.min_width = Val::Px(TOOL_ROW_HEIGHT);
                        want.padding = UiRect::horizontal(Val::Px(face.pad));
                        want.row_gap = Val::ZERO;
                    }
                }
            } else if off_tab {
                if node.display != Display::None {
                    node.display = Display::None;
                    commands.entity(child).insert(ToolbarCollapsed);
                }
                continue;
            } else if hidden {
                continue;
            } else if separator {
                groups.extend(group.take());
                if collapsed {
                    want.display = Display::Flex;
                    commands.entity(child).remove::<ToolbarCollapsed>();
                }
                want.grid_column = GridPlacement::start(column);
                want.grid_row = GridPlacement::start_span(row, row_span);
                want.height = Val::Px(labelled_height + taller - span.map_or(0.0, |s| s.inset));
                column += 1;
            } else {
                let past = group.is_some_and(|(_, _, shown, featured)| shown >= featured);
                if past && face.is_some() && !stays {
                    if !collapsed {
                        node.display = Display::None;
                        commands.entity(child).insert(ToolbarCollapsed);
                    }
                    continue;
                }
                if collapsed {
                    want.display = Display::Flex;
                    commands.entity(child).remove::<ToolbarCollapsed>();
                }
                want.grid_column = GridPlacement::start(column);
                if let Some(span) = span {
                    want.grid_row = GridPlacement::start_span(row, row_span);
                    want.height = Val::Px(labelled_height + taller - span.inset);
                    if span.stack {
                        want.flex_direction = FlexDirection::Column;
                    }
                } else if last {
                    want.grid_row = GridPlacement::start_span(row, row_span);
                    want.align_self = AlignSelf::End;
                } else {
                    want.grid_row = GridPlacement::start(top);
                    if face.is_some() {
                        want.flex_direction = FlexDirection::Column;
                        want.height = Val::Px(LABELLED_HEIGHT);
                        // (Room for the shortcut beside the icon.)
                        want.min_width = Val::Px(56.0);
                        want.padding = UiRect::horizontal(Val::Px(6.0));
                        want.row_gap = Val::Px(2.0);
                        show_caption = true;
                    }
                }
                column += 1;
                if let Some(g) = &mut group {
                    g.2 += 1;
                }
            }
            // With labels a tool is a key of its own: a faint fill and rim, and its shortcut
            // in its corner.
            let keyed = labels.0 && face.is_some();
            let rim = Val::Px(if keyed { 1.0 } else { 0.0 });
            if face.is_some() && want.border != UiRect::all(rim) {
                want.border = UiRect::all(rim);
            }
            if *node != want {
                *node = want;
            }
            if let (Some(mut v), Some(_)) = (visuals, face) {
                let (fill, rim) = if keyed {
                    (
                        theme
                            .ghost_hover
                            .with_alpha(theme.ghost_hover.alpha() * 0.45),
                        theme.border,
                    )
                } else {
                    (Color::NONE, Color::NONE)
                };
                let mut colors = v.clone();
                colors.background.normal = fill;
                colors.background.disabled = fill;
                colors.border = StateColors::all(rim);
                if *v != colors {
                    *v = colors;
                }
            }
            let show = |key: bool| {
                if if key { keyed } else { show_caption } {
                    Display::Flex
                } else {
                    Display::None
                }
            };
            for kid in kids.into_iter().flatten() {
                if let Ok((mut c, key)) = captions.get_mut(*kid)
                    && c.display != show(key)
                {
                    c.display = show(key);
                }
            }
        }
        groups.extend(group);
        // The groups' names: under their tools with labels, else not shown.
        for child in children.iter() {
            let Ok((mut node, .., Some(_), _, _, _, _, _)) = items.get_mut(child) else {
                continue;
            };
            let mut want = node.clone();
            match groups.iter().find(|g| g.0 == child) {
                Some((_, start, shown, _)) if labels.0 && *shown > 0 => {
                    want.display = Display::Flex;
                    want.grid_column = GridPlacement::start_span(*start, *shown as u16);
                    want.grid_row = GridPlacement::start(top + 1);
                }
                _ => want.display = Display::None,
            }
            if *node != want {
                *node = want;
            }
        }
        // The tabs, over their tools: from the column they are in to a last, empty one that
        // takes what the tabs are wider than a tab's tools by (else the tools spread out).
        let columns = match tabs_at {
            Some((bar, first)) if active.is_some() => {
                if let Ok((mut node, ..)) = items.get_mut(bar) {
                    let mut want = node.clone();
                    want.display = Display::Flex;
                    want.grid_row = GridPlacement::start(1);
                    want.grid_column =
                        GridPlacement::start_span(first, (column - first + 1).max(1) as u16);
                    if *node != want {
                        *node = want;
                    }
                }
                vec![
                    RepeatedGridTrack::auto((column - 1).max(1) as u16),
                    RepeatedGridTrack::flex(1, 1.0),
                ]
            }
            Some((bar, _)) => {
                if let Ok((mut node, ..)) = items.get_mut(bar)
                    && node.display != Display::None
                {
                    node.display = Display::None;
                }
                Vec::new()
            }
            None => Vec::new(),
        };
        if grid.grid_template_columns != columns {
            grid.grid_template_columns = columns;
        }
    }
}

/// The thin vertical rule between toolbar groups (in a [`ToolbarGrid`], as tall as its rows).
pub fn toolbar_separator(theme: &Theme) -> impl Bundle {
    (
        Name::new("toolbar-separator"),
        ToolbarSeparator,
        ToolbarSpan {
            inset: 6.0,
            stack: false,
        },
        Node {
            width: Val::Px(1.0),
            height: Val::Px(26.0),
            margin: UiRect::horizontal(Val::Px(4.0)),
            flex_shrink: 0.0,
            ..default()
        },
        BackgroundColor(theme.toolbar_separator),
        Pickable::IGNORE,
    )
}

/// A keycap, like gpui-component's `Kbd`: small text in a bordered box.
pub struct Kbd {
    text: String,
}

impl Kbd {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    pub fn build(self, theme: &Theme) -> impl Bundle {
        (
            Node {
                height: Val::Px(14.0),
                padding: UiRect::horizontal(Val::Px(3.0)),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: BorderRadius::all(Val::Px(2.0)),
                align_items: AlignItems::Center,
                flex_shrink: 0.0,
                ..default()
            },
            BorderColor::all(theme.kbd_border),
            BackgroundColor(theme.background),
            Pickable::IGNORE,
            children![(
                theme.text(self.text, 10.0, FontWeight::NORMAL, theme.muted_foreground),
                Pickable::IGNORE,
            )],
        )
    }
}
