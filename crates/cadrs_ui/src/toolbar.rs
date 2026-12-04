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
    lit: bool,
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
            lit: false,
        }
    }

    /// Selected, it is filled with the primary colour: a mode that is on, not a tool picked.
    pub fn lit(mut self, l: bool) -> Self {
        self.lit = l;
        self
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
            .with_selected(if self.lit {
                theme.primary.with_alpha(0.3)
            } else {
                theme.list_selected
            }),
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

/// On a [`ToolbarGrid`] with tabs: the [`ToolbarSection`] whose tools show, with
/// [`ToolbarLabels`]. A [`toolbar_tabs`] bar picks it.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct ToolbarTabs {
    pub active: usize,
}

/// A bar of tabs ([`toolbar_tabs`]) and the [`ToolbarGrid`] whose [`ToolbarTabs`] it sets.
#[derive(Component, Debug, Clone, Copy)]
pub struct ToolbarTabBar(pub Entity);

/// The line under a tab, shown under the active one.
#[derive(Component, Debug, Clone, Copy)]
struct ToolbarTabLine;

/// One of a bar's tabs: the [`ToolbarSection`] it shows, and its label.
#[derive(Component, Debug, Clone)]
struct ToolbarTabButton(usize, String);

/// The line that shows where a dragged tab would land.
#[derive(Component, Debug, Clone, Copy)]
struct ToolbarTabDrop;

/// A tab was renamed in place (on the bar): `index` is its [`ToolbarSection`].
#[derive(EntityEvent, Debug, Clone)]
pub struct ToolbarTabRenamed {
    pub entity: Entity,
    pub index: usize,
    pub name: String,
}

/// A tab was dragged along the bar (on the bar): tab `index` now comes before tab `before`,
/// or last.
#[derive(EntityEvent, Debug, Clone)]
pub struct ToolbarTabMoved {
    pub entity: Entity,
    pub index: usize,
    pub before: Option<usize>,
}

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

/// The tabs of the toolbar `grid`, a bar that goes over it: `tabs` are the [`ToolbarSection`]
/// each shows, its name and its label, `active` the section shown now. Each tab is a piece of
/// glass of its own, so what is behind shows between them. A tab is named `<name>-<tab>`; the
/// plus after them, `<name>-add`, is a [`crate::HoverMenu`] whose menu the app opens. The bar
/// shows with [`ToolbarLabels`].
pub fn toolbar_tabs(
    name: &str,
    grid: Entity,
    tabs: Vec<(usize, String, String)>,
    active: usize,
    theme: &Theme,
) -> impl Bundle {
    let visuals = Visuals {
        background: StateColors::all(Color::NONE),
        border: StateColors::all(Color::NONE),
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
    let accent = theme.primary;
    let key_font = theme.font(KEY_FONT, FontWeight::SEMIBOLD);
    let key_color = theme.muted_foreground;
    // Open at the bottom, where it meets the toolbar.
    let tab = Node {
        height: Val::Px(TAB_HEIGHT),
        padding: UiRect::horizontal(Val::Px(8.0)),
        column_gap: Val::Px(8.0),
        align_items: AlignItems::Center,
        border: UiRect::new(Val::Px(1.0), Val::Px(1.0), Val::Px(1.0), Val::ZERO),
        border_radius: BorderRadius::top(Val::Px(theme.radius_panel)),
        ..default()
    };
    let prefix = name.to_string();
    let add = crate::button::IconButton::new(format!("{prefix}-add"), "plus")
        .icon_size(14.0)
        .build(theme);
    (
        Name::new(prefix.clone()),
        ToolbarTabBar(grid),
        Node {
            display: Display::None,
            align_items: AlignItems::FlexEnd,
            column_gap: Val::Px(2.0),
            flex_shrink: 0.0,
            ..default()
        },
        Children::spawn(SpawnWith(move |p: &mut ChildSpawner| {
            for (place, (index, name, label)) in tabs.into_iter().enumerate() {
                // Shift+1 to Shift+9 pick the first nine ([`pick_toolbar_tab`]).
                let key = (place < 9).then(|| key_glyphs(&format!("Shift+{}", place + 1)));
                p.spawn((
                    Name::new(format!("{prefix}-{name}")),
                    ToolbarTabButton(index, label.clone()),
                    tab.clone(),
                    crate::glass::Glass::panel(),
                    WidgetButton,
                    Hovered::default(),
                    TabIndex(0),
                    visuals.clone(),
                    InitState {
                        selected: index == active,
                        ..default()
                    },
                    crate::ContextMenuTarget,
                    crate::InlineEdit::default(),
                ))
                .observe(pick_tab)
                .observe(tab_menu)
                .observe(tab_renamed)
                .observe(tab_dragged)
                .observe(tab_dropped)
                .with_children(|tab| {
                    tab.spawn((
                        Text::new(label),
                        font.clone(),
                        TextColor(fg),
                        TextLayout::no_wrap(),
                        InheritFg,
                        crate::InlineEditLabel,
                        Pickable::IGNORE,
                    ));
                    if let Some(key) = key {
                        tab.spawn((
                            Text::new(key),
                            key_font.clone(),
                            TextColor(key_color),
                            TextLayout::no_wrap(),
                            crate::inline_edit::InlineEditHide,
                            Pickable::IGNORE,
                        ));
                    }
                    tab.spawn((
                        ToolbarTabLine,
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            right: Val::Px(0.0),
                            bottom: Val::Px(0.0),
                            height: Val::Px(2.0),
                            display: if index == active {
                                Display::Flex
                            } else {
                                Display::None
                            },
                            ..default()
                        },
                        BackgroundColor(accent),
                        Pickable::IGNORE,
                    ));
                });
            }
            p.spawn((
                ToolbarTabDrop,
                Node {
                    position_type: PositionType::Absolute,
                    top: Val::Px(2.0),
                    bottom: Val::Px(0.0),
                    width: Val::Px(2.0),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(accent),
                Pickable::IGNORE,
            ));
            p.spawn((
                add,
                crate::glass::Glass::panel(),
                crate::HoverMenu,
                crate::HoverMenuOnly,
            ))
            .insert(Node {
                width: Val::Px(TAB_HEIGHT),
                justify_content: JustifyContent::Center,
                ..tab.clone()
            });
        })),
    )
}

fn pick_tab(
    ev: On<bevy::ui_widgets::Activate>,
    buttons: Query<(&ToolbarTabButton, &ChildOf, &Children)>,
    bars: Query<(&ToolbarTabBar, &Children)>,
    mut grids: Query<&mut ToolbarTabs>,
    mut lines: Query<&mut Node, With<ToolbarTabLine>>,
    mut commands: Commands,
) {
    let Ok((picked, parent, _)) = buttons.get(ev.entity) else {
        return;
    };
    let Ok((bar, tabs)) = bars.get(parent.parent()) else {
        return;
    };
    let Ok(mut state) = grids.get_mut(bar.0) else {
        return;
    };
    if state.active == picked.0 {
        return;
    }
    state.active = picked.0;
    for tab in tabs.iter() {
        let Ok((b, _, kids)) = buttons.get(tab) else {
            continue;
        };
        let on = b.0 == picked.0;
        if on {
            commands.entity(tab).insert(crate::Selected);
        } else {
            commands.entity(tab).remove::<crate::Selected>();
        }
        for kid in kids.iter() {
            if let Ok(mut line) = lines.get_mut(kid) {
                line.display = if on { Display::Flex } else { Display::None };
            }
        }
    }
    commands.trigger(ToolbarTabPicked {
        entity: parent.parent(),
        index: picked.0,
    });
}

/// Picks the `n`th tab (from 0) of the bar that shows, as a click on it would.
pub fn pick_toolbar_tab(world: &mut World, n: usize) {
    let mut bars = world.query_filtered::<(&Node, &Children), With<ToolbarTabBar>>();
    let mut tabs = world.query_filtered::<(), With<ToolbarTabButton>>();
    let tab = bars
        .iter(world)
        .filter(|(node, _)| node.display != Display::None)
        .find_map(|(_, children)| {
            children
                .iter()
                .filter(|c| tabs.get(world, *c).is_ok())
                .nth(n)
        });
    if let Some(entity) = tab {
        world.trigger(bevy::ui_widgets::Activate { entity });
    }
}

/// A right click on a tab: Rename, which edits its name in place.
fn tab_menu(
    ev: On<crate::ContextMenuRequested>,
    buttons: Query<&ToolbarTabButton>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    let Ok(button) = buttons.get(ev.entity) else {
        return;
    };
    let (tab, label) = (ev.entity, button.1.clone());
    let menu = crate::Menu::new("toolbar-tab-menu").min_width(140.0).item(
        crate::MenuItem::new("toolbar-tab-rename", crate::i18n::tr("common-rename")).icon("edit"),
    );
    let anchor = crate::open_context_menu(&mut commands, ev.position, menu.build(&theme));
    commands.entity(anchor).observe(
        move |ev: On<crate::MenuAction>, theme: Res<Theme>, mut commands: Commands| {
            if ev.item != "toolbar-tab-rename" {
                return;
            }
            let mut opts = crate::InlineEditOptions::new("toolbar-tab-name");
            opts.width = Val::Px(90.0);
            opts.height = TAB_HEIGHT - 4.0;
            opts.font_size = Some(theme.font_sm);
            opts.grow_to = Some(220.0);
            crate::begin_inline_edit(&mut commands, &theme, tab, label.clone(), opts);
        },
    );
}

fn tab_renamed(
    ev: On<crate::InlineEditCommit>,
    buttons: Query<(&ToolbarTabButton, &ChildOf)>,
    mut commands: Commands,
) {
    let Ok((button, bar)) = buttons.get(ev.entity) else {
        return;
    };
    let name = ev.value.trim();
    if !name.is_empty() && name != button.1 {
        commands.trigger(ToolbarTabRenamed {
            entity: bar.parent(),
            index: button.0,
            name: name.to_string(),
        });
    }
}

/// A tab's left and right edges in the window (logical px).
fn tab_span(node: &ComputedNode, at: &UiGlobalTransform) -> (f32, f32) {
    let s = node.inverse_scale_factor();
    let (x, half) = (at.translation.x * s, node.size().x * s / 2.0);
    (x - half, x + half)
}

/// Where a tab dragged by `distance` would land: the tab it would come before (none: last),
/// and the window x of the gap, unless that is where the tab is already.
fn tab_landing(
    dragged: Entity,
    distance: f32,
    tabs: &[(Entity, usize, (f32, f32))],
) -> Option<(Option<usize>, f32)> {
    let from = tabs.iter().position(|(e, ..)| *e == dragged)?;
    // (The pointer, had it taken the tab by its middle.)
    let x = (tabs[from].2.0 + tabs[from].2.1) / 2.0 + distance;
    let at = tabs.iter().position(|(_, _, (l, r))| x < (l + r) / 2.0);
    let to = at.unwrap_or(tabs.len());
    if to == from || to == from + 1 {
        return None;
    }
    Some(match at {
        Some(i) => (Some(tabs[i].1), tabs[i].2.0 - 1.0),
        None => (None, tabs.last()?.2.1 + 1.0),
    })
}

type TabSpans<'w, 's> = Query<
    'w,
    's,
    (
        &'static ToolbarTabButton,
        &'static ComputedNode,
        &'static UiGlobalTransform,
    ),
>;

fn spans_of(bar: &Children, tabs: &TabSpans) -> Vec<(Entity, usize, (f32, f32))> {
    bar.iter()
        .filter_map(|e| {
            let (button, node, at) = tabs.get(e).ok()?;
            Some((e, button.0, tab_span(node, at)))
        })
        .collect()
}

/// While a tab is dragged along its bar, a line shows where it would land.
fn tab_dragged(
    ev: On<PointerDrag>,
    parents: Query<&ChildOf, With<ToolbarTabButton>>,
    bars: Query<(&Children, &ComputedNode, &UiGlobalTransform), With<ToolbarTabBar>>,
    tabs: TabSpans,
    mut drops: Query<&mut Node, With<ToolbarTabDrop>>,
) {
    let Ok(parent) = parents.get(ev.entity) else {
        return;
    };
    let Ok((children, node, at)) = bars.get(parent.parent()) else {
        return;
    };
    let landing = tab_landing(ev.entity, ev.distance.x, &spans_of(children, &tabs));
    let left = tab_span(node, at).0;
    for child in children.iter() {
        if let Ok(mut drop) = drops.get_mut(child) {
            match landing {
                Some((_, x)) => {
                    drop.display = Display::Flex;
                    drop.left = Val::Px(x - left);
                }
                None => drop.display = Display::None,
            }
        }
    }
}

fn tab_dropped(
    ev: On<PointerDragEnd>,
    buttons: Query<(&ToolbarTabButton, &ChildOf)>,
    bars: Query<&Children, With<ToolbarTabBar>>,
    tabs: TabSpans,
    mut drops: Query<&mut Node, With<ToolbarTabDrop>>,
    mut commands: Commands,
) {
    let Ok((button, parent)) = buttons.get(ev.entity) else {
        return;
    };
    let Ok(children) = bars.get(parent.parent()) else {
        return;
    };
    for child in children.iter() {
        if let Ok(mut drop) = drops.get_mut(child) {
            drop.display = Display::None;
        }
    }
    let landing = tab_landing(ev.entity, ev.distance.x, &spans_of(children, &tabs));
    if let Some((before, _)) = landing {
        commands.trigger(ToolbarTabMoved {
            entity: parent.parent(),
            index: button.0,
            before,
        });
    }
}

/// A bar of tabs shows with [`ToolbarLabels`]: without them every tool shows.
pub(crate) fn show_tab_bars(
    labels: Res<ToolbarLabels>,
    mut bars: Query<&mut Node, With<ToolbarTabBar>>,
    added: Query<(), Added<ToolbarTabBar>>,
) {
    if !labels.is_changed() && added.is_empty() {
        return;
    }
    let want = if labels.0 {
        Display::Flex
    } else {
        Display::None
    };
    for mut node in &mut bars {
        if node.display != want {
            node.display = want;
        }
    }
}

/// Where the tools of tab `index` start in a [`ToolbarGrid`] with [`ToolbarTabs`]. Without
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
    mut grids: Query<(&mut Node, Option<&Children>, Option<&ToolbarTabs>), With<ToolbarGrid>>,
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
                Option<&ToolbarSection>,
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
    for (mut grid, children, tabs) in &mut grids {
        // The active tab, of a toolbar with labels that has tabs.
        let active = tabs.filter(|_| labels.0).map(|t| t.active);
        let template = if labels.0 {
            vec![
                RepeatedGridTrack::px(1, LABELLED_HEIGHT),
                RepeatedGridTrack::px(1, GROUP_HEIGHT),
            ]
        } else {
            RepeatedGridTrack::px(n, TOOL_ROW_HEIGHT)
        };
        if grid.grid_template_rows != template {
            grid.grid_template_rows = template;
        }
        let Some(children) = children else {
            continue;
        };
        // The tab whose tools these are.
        let mut section: Option<usize> = None;
        // With labels: the column the next tool goes in, and the group being filled (its
        // name, its first column, how many of its tools show, and may).
        let mut column: i16 = 1;
        let mut group: Option<(Entity, i16, usize, usize)> = None;
        let mut groups = Vec::new();
        for child in children.iter() {
            let Ok((
                mut node,
                section_start,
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
                want.grid_row = GridPlacement::start_span(1, 2);
                want.height = Val::Px(labelled_height - span.map_or(0.0, |s| s.inset));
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
                    want.grid_row = GridPlacement::start_span(1, 2);
                    want.height = Val::Px(labelled_height - span.inset);
                    if span.stack {
                        want.flex_direction = FlexDirection::Column;
                    }
                } else if last {
                    want.grid_row = GridPlacement::start_span(1, 2);
                    want.align_self = AlignSelf::End;
                } else {
                    want.grid_row = GridPlacement::start(1);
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
                    want.grid_row = GridPlacement::start(2);
                }
                _ => want.display = Display::None,
            }
            if *node != want {
                *node = want;
            }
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
