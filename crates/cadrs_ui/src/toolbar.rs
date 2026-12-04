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
    icon_size: f32,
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
            Children::spawn(SpawnWith(move |p: &mut ChildSpawner| {
                p.spawn((icon(icon_name, icon_size, fg), InheritFg, Pickable::IGNORE));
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

/// Lays the toolbars' tools out in [`ToolbarRows`] rows: when the number changes, and what
/// is new in a toolbar.
#[allow(clippy::type_complexity)]
pub(crate) fn sync_toolbar_rows(
    rows: Res<ToolbarRows>,
    mut grids: Query<&mut Node, With<ToolbarGrid>>,
    new_grids: Query<(), Added<ToolbarGrid>>,
    mut items: Query<
        (
            Ref<ChildOf>,
            &mut Node,
            Option<Ref<ToolbarSpan>>,
            Option<Ref<ToolbarLastRow>>,
        ),
        (
            Without<ToolbarGrid>,
            Or<(With<ToolbarSpan>, With<ToolbarLastRow>)>,
        ),
    >,
) {
    let all = rows.is_changed() || !new_grids.is_empty();
    let n = u16::from(rows.count());
    if all {
        for mut grid in &mut grids {
            grid.grid_template_rows = RepeatedGridTrack::px(n, TOOL_ROW_HEIGHT);
        }
    }
    for (parent, mut node, span, last) in &mut items {
        let new = parent.is_changed()
            || span.as_ref().is_some_and(|s| s.is_added())
            || last.as_ref().is_some_and(|l| l.is_added());
        if !(all || new) || !grids.contains(parent.parent()) {
            continue;
        }
        if let Some(span) = span {
            node.grid_row = GridPlacement::span(n);
            node.height = Val::Px(rows.height() - span.inset);
            if span.stack {
                node.flex_direction = if n > 1 {
                    FlexDirection::Column
                } else {
                    FlexDirection::Row
                };
            }
        } else {
            node.grid_row = GridPlacement::start(n as i16);
        }
    }
}

/// The thin vertical rule between toolbar groups (in a [`ToolbarGrid`], as tall as its rows).
pub fn toolbar_separator(theme: &Theme) -> impl Bundle {
    (
        Name::new("toolbar-separator"),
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
