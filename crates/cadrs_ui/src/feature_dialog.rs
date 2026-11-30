//! Feature dialogs, like Onshape's ("Sketch 1", "Extrude 1"; `reference/onshape/screens/07`,
//! `08c`, `22`): a small non-modal card floating at the top left of the viewport. The header
//! has the feature name (bold, dark red while the feature is invalid), a green ✓ that accepts
//! (pale green and disabled while invalid) and a red ✕ that cancels. The body holds the
//! feature's parameters (selection fields, checkboxes, …) and an optional footer row of small
//! icon buttons on the right.
//!
//! The ✓ and ✕ are named `<name>-accept` and `<name>-cancel`; clicking them triggers
//! [`FeatureDialogAccept`] or [`FeatureDialogCancel`] on the dialog. Enter and Escape are left to
//! the app, because what Escape does depends on the active tool. Update the title and validity
//! through [`FeatureDialogState`].

use std::borrow::Cow;

use bevy::ecs::spawn::SpawnWith;
use bevy::prelude::*;
use bevy::text::FontWeight;
use bevy::ui::InteractionDisabled;
use bevy::ui_widgets::{Activate, observe};

use crate::button::{Button, visuals_for};
use crate::style::StateColors;
use crate::theme::Theme;

pub struct FeatureDialogPlugin;

impl Plugin for FeatureDialogPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(on_dialog_look)
            .add_observer(on_plain_mark)
            .add_systems(
                PostUpdate,
                (sync_feature_dialogs, fit_feature_dialogs).before(bevy::ui::UiSystems::Prepare),
            );
    }
}

/// The dialog's title and whether the feature can be accepted.
#[derive(Component, Debug, Clone, PartialEq, Eq)]
pub struct FeatureDialogState {
    pub title: String,
    pub valid: bool,
    /// The feature has errors but can still be accepted (a sketch with conflicting
    /// constraints): the title is red, the ✓ stays enabled.
    pub error: bool,
}

/// The ✓ was clicked. Targets the dialog.
#[derive(EntityEvent, Debug, Clone, Copy)]
pub struct FeatureDialogAccept {
    pub entity: Entity,
}

/// The ✕ was clicked. Targets the dialog.
#[derive(EntityEvent, Debug, Clone, Copy)]
pub struct FeatureDialogCancel {
    pub entity: Entity,
}

#[derive(Component, Debug, Clone, Copy)]
struct DialogTitle(Entity);

#[derive(Component, Debug, Clone, Copy)]
struct AcceptButton(Entity);

#[derive(Component, Debug, Clone, Copy)]
struct CancelButton(Entity);

type SpawnFn = Box<dyn FnOnce(&mut ChildSpawner) + Send + Sync>;

/// How the dialog is drawn: floating glass (the default), or embedded in a node graph (opaque,
/// laid out in place). Turned into components when it is added ([`on_dialog_look`]).
#[derive(Component, Debug, Clone)]
struct DialogLook {
    embedded: bool,
    rim: Color,
    fill: Color,
    shadow: BoxShadow,
}

/// Whether a dialog is a plain panel: made [`PlainPanel`] when it is added.
#[derive(Component, Debug, Clone, Copy)]
struct PlainMark(bool);

fn on_plain_mark(ev: On<Add<PlainMark>>, q: Query<&PlainMark>, mut commands: Commands) {
    if q.get(ev.entity).is_ok_and(|m| m.0) {
        commands.entity(ev.entity).insert(PlainPanel);
    }
}

/// Makes an embedded dialog float again (taken out of a node graph's node, back over the
/// view): frosted glass, the panels' shadow, absolutely placed above the view.
pub fn unembed(commands: &mut Commands, dialog: Entity, t: &Theme) {
    commands.entity(dialog).remove::<BackgroundColor>().insert((
        crate::glass::Glass::panel().material(crate::glass::GlassMaterial::Frosted),
        crate::glass::panel_shadow(t),
        GlobalZIndex(crate::z::DIALOG - 10),
    ));
}

/// Floating: frosted glass with the panels' shadow, above the view. Embedded: an opaque card.
fn on_dialog_look(ev: On<Add<DialogLook>>, q: Query<&DialogLook>, mut commands: Commands) {
    let Ok(l) = q.get(ev.entity) else { return };
    let mut e = commands.entity(ev.entity);
    if l.embedded {
        e.insert((BackgroundColor(l.fill), BorderColor::all(l.rim)));
    } else {
        e.insert((
            crate::glass::Glass::panel().material(crate::glass::GlassMaterial::Frosted),
            l.shadow.clone(),
            GlobalZIndex(crate::z::DIALOG - 10),
        ));
    }
}

/// Makes a floating dialog embedded (moved into a node graph's node): opaque, laid out in
/// place, no shadow or layer of its own.
pub fn embed(commands: &mut Commands, dialog: Entity, t: &Theme) {
    commands
        .entity(dialog)
        .remove::<(crate::glass::Glass, GlobalZIndex, BoxShadow)>()
        .insert((BackgroundColor(t.floating), BorderColor::all(t.glass_rim)));
}

/// A panel that isn't a feature (Mass properties): its title stays black whatever `valid` says.
#[derive(Component, Debug, Clone, Copy)]
struct PlainTitle;

/// On a dialog that isn't a feature's (Mass properties, Measure): a node graph doesn't take it
/// into a feature's node.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct PlainPanel;

/// Builder for a feature dialog.
pub struct FeatureDialog {
    name: Cow<'static, str>,
    title: String,
    valid: bool,
    width: f32,
    body_padding: UiRect,
    body: Option<SpawnFn>,
    footer: Option<SpawnFn>,
    plain_title: bool,
    no_accept: bool,
    fit_height: bool,
    embedded: bool,
    no_buttons: bool,
    header_color: Option<Color>,
    icon: Option<Cow<'static, str>>,
    kind: Option<String>,
}

impl FeatureDialog {
    pub fn new(name: impl Into<Cow<'static, str>>) -> Self {
        Self {
            name: name.into(),
            title: String::new(),
            valid: true,
            width: 236.0,
            body_padding: UiRect::new(Val::Px(6.0), Val::Px(6.0), Val::Px(6.0), Val::ZERO),
            body: None,
            footer: None,
            plain_title: false,
            no_accept: false,
            fit_height: false,
            embedded: false,
            no_buttons: false,
            header_color: None,
            icon: None,
            kind: None,
        }
    }

    /// An icon before the title (a node's: its feature's kind).
    pub fn icon(mut self, name: impl Into<Cow<'static, str>>) -> Self {
        self.icon = Some(name.into());
        self
    }

    /// What the dialog is a kind of ("Extrude"), shown muted before the title unless the title
    /// starts with it (a feature renamed "Make cap" shows "Extrude Make cap", "Extrude 1" just
    /// that).
    pub fn kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }

    /// Laid out where it is put (a node of a node graph, [`crate::node_graph`]) rather than
    /// floating at the view's top left: opaque, without the floating panel's shadow and layer.
    pub fn embedded(mut self) -> Self {
        self.embedded = true;
        self
    }

    /// A copy shown for looks (a node of a feature not being edited): embedded, without the
    /// ✓ and ✕.
    pub fn static_copy(mut self) -> Self {
        self.embedded = true;
        self.no_buttons = true;
        self
    }

    /// Tints the header (a node graph's category colour, as Blender's node headers).
    pub fn header_color(mut self, c: Color) -> Self {
        self.header_color = Some(c);
        self
    }

    /// The body has scrolling parts of its own: nodes with `flex_shrink: 1.0`, `min_height: 0`
    /// and `overflow: scroll_y` take up what the view it floats in can't show, the rest of the
    /// body staying in view. Without this the whole body scrolls (#342). Either way the dialog
    /// is no taller than its parent, and its header and footer stay in view.
    pub fn fit_height(mut self) -> Self {
        self.fit_height = true;
        self
    }

    /// Only the ✕ in the header, no ✓ (a panel that acts through its own buttons, such as
    /// Create selection, `ex4-step15.png`).
    pub fn no_accept(mut self) -> Self {
        self.no_accept = true;
        self
    }

    /// The title stays black (a panel such as Mass properties, not a feature).
    pub fn plain_title(mut self) -> Self {
        self.plain_title = true;
        self
    }

    pub fn title(mut self, t: impl Into<String>) -> Self {
        self.title = t.into();
        self
    }

    /// False shows the title in red and disables the ✓.
    pub fn valid(mut self, v: bool) -> Self {
        self.valid = v;
        self
    }

    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }

    /// The padding around the parameters (default 2 px left, 3 px right, 5 px top). Dialogs
    /// with tab rows under the header use none and pad their other rows themselves.
    pub fn body_padding(mut self, p: UiRect) -> Self {
        self.body_padding = p;
        self
    }

    /// Spawns the parameters (laid out in a column).
    pub fn body(mut self, f: impl FnOnce(&mut ChildSpawner) + Send + Sync + 'static) -> Self {
        self.body = Some(Box::new(f));
        self
    }

    /// Spawns the footer's icon buttons (right-aligned).
    pub fn footer(mut self, f: impl FnOnce(&mut ChildSpawner) + Send + Sync + 'static) -> Self {
        self.footer = Some(Box::new(f));
        self
    }

    pub fn build(self, theme: &Theme) -> impl Bundle {
        let t = theme.clone();
        let FeatureDialog {
            name,
            title,
            valid,
            width,
            body_padding,
            body,
            footer,
            plain_title,
            no_accept,
            fit_height,
            embedded,
            no_buttons,
            header_color,
            icon,
            kind,
        } = self;
        // (The kind is left out when the title says it already.)
        let kind = kind.filter(|k| !title.starts_with(k.as_str()));
        let accept_name = format!("{name}-accept");
        let cancel_name = format!("{name}-cancel");
        let title_name = format!("{name}-title");
        let scrollbar_name = format!("{name}-scrollbar");
        (
            Name::new(name.into_owned()),
            FeatureDialogState {
                title: title.clone(),
                valid,
                error: false,
            },
            // A floating glass panel at the view's top left, like the panels around it.
            Node {
                position_type: if embedded {
                    PositionType::Relative
                } else {
                    PositionType::Absolute
                },
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Px(width),
                max_height: if fit_height {
                    Val::Percent(100.0)
                } else {
                    Val::Auto
                },
                flex_direction: FlexDirection::Column,
                border: UiRect::all(Val::Px(1.0)),
                border_radius: BorderRadius::all(Val::Px(t.radius_panel)),
                overflow: Overflow::clip(),
                ..default()
            },
            PlainMark(plain_title),
            DialogLook {
                embedded,
                rim: t.glass_rim,
                fill: t.floating,
                shadow: crate::glass::panel_shadow(&t),
            },
            Children::spawn(SpawnWith(move |p: &mut ChildSpawner| {
                let dialog = p.target_entity();
                // Header: title, ✓, ✕.
                p.spawn((
                    Node {
                        height: Val::Px(30.0),
                        flex_shrink: 0.0,
                        padding: UiRect::new(Val::Px(8.0), Val::Px(2.0), Val::ZERO, Val::ZERO),
                        align_items: AlignItems::Center,
                        border: UiRect::bottom(Val::Px(1.0)),
                        ..default()
                    },
                    BorderColor::all(t.separator),
                    BackgroundColor(header_color.unwrap_or(Color::NONE)),
                ))
                .with_children(|h| {
                    let color = if valid || plain_title {
                        t.foreground
                    } else {
                        t.feature_error
                    };
                    if let Some(icon) = icon {
                        h.spawn(crate::icon::icon_in(
                            icon,
                            14.0,
                            t.foreground,
                            Node {
                                margin: UiRect::right(Val::Px(6.0)),
                                ..default()
                            },
                        ));
                    }
                    // A long title (a hole's callout, P3.6) ends in "…" before the ✓.
                    h.spawn(Node {
                        flex_grow: 1.0,
                        flex_shrink: 1.0,
                        min_width: Val::Px(0.0),
                        overflow: Overflow::clip(),
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(5.0),
                        ..default()
                    })
                    .with_children(|clip| {
                        if let Some(kind) = kind {
                            clip.spawn((
                                t.text(kind, t.font_sm, FontWeight::MEDIUM, t.muted_foreground),
                                Node {
                                    flex_shrink: 0.0,
                                    ..default()
                                },
                            ))
                            .insert(TextLayout::no_wrap());
                        }
                        let mut title_entity = clip.spawn((
                            Name::new(title_name),
                            DialogTitle(dialog),
                            t.text(title, t.font_base, FontWeight::BOLD, color),
                            crate::ellipsis::Ellipsis::node(),
                            crate::ellipsis::Ellipsis::default(),
                        ));
                        title_entity.insert(TextLayout::no_wrap());
                        if plain_title {
                            title_entity.insert(PlainTitle);
                        }
                    });
                    let accept = accept_visuals(&t);
                    if no_buttons {
                        return;
                    }
                    if !no_accept {
                        h.spawn((
                            AcceptButton(dialog),
                            Button::new(accept_name)
                                .icon("check-bold")
                                .icon_size(16.0)
                                .tooltip(crate::i18n::tr("ui-feature-dialog-accept"))
                                .disabled(!valid)
                                .build(&t),
                            observe(
                                |a: On<Activate>,
                                 q: Query<&AcceptButton>,
                                 mut commands: Commands| {
                                    if let Ok(b) = q.get(a.entity) {
                                        commands.trigger(FeatureDialogAccept { entity: b.0 });
                                    }
                                },
                            ),
                        ))
                        .insert((
                            accept,
                            Node {
                                width: Val::Px(26.0),
                                height: Val::Px(26.0),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                ..default()
                            },
                        ));
                    }
                    let mut cancel = visuals_for(&t, crate::ButtonVariant::Ghost);
                    cancel.foreground = StateColors::all(t.cancel);
                    h.spawn((
                        CancelButton(dialog),
                        Button::new(cancel_name)
                            .icon("x-bold")
                            .icon_size(16.0)
                            .tooltip(crate::i18n::tr("ui-feature-dialog-cancel"))
                            .build(&t),
                        observe(
                            |a: On<Activate>, q: Query<&CancelButton>, mut commands: Commands| {
                                if let Ok(b) = q.get(a.entity) {
                                    commands.trigger(FeatureDialogCancel { entity: b.0 });
                                }
                            },
                        ),
                    ))
                    .insert((
                        cancel,
                        Node {
                            width: Val::Px(24.0),
                            height: Val::Px(26.0),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            ..default()
                        },
                    ));
                });
                // Body.
                if fit_height {
                    // Its own scrolling parts take up what doesn't fit.
                    p.spawn(Node {
                        flex_direction: FlexDirection::Column,
                        flex_shrink: 1.0,
                        min_height: Val::Px(0.0),
                        padding: body_padding,
                        ..default()
                    })
                    .with_children(|b| {
                        if let Some(f) = body {
                            f(b);
                        }
                    });
                } else {
                    // #342: a body taller than the view scrolls, by the wheel or the scrollbar
                    // over its frame's right edge ([`fit_feature_dialogs`] caps the dialog).
                    p.spawn(Node {
                        flex_direction: FlexDirection::Column,
                        flex_shrink: 1.0,
                        min_height: Val::Px(0.0),
                        ..default()
                    })
                    .with_children(|frame| {
                        let scroll = frame
                            .spawn((
                                FeatureDialogScroll(dialog),
                                crate::scrollbar::ScrollGutter(8.0),
                                ScrollPosition::default(),
                                Node {
                                    flex_direction: FlexDirection::Column,
                                    flex_shrink: 1.0,
                                    min_height: Val::Px(0.0),
                                    overflow: Overflow::scroll_y(),
                                    ..default()
                                },
                            ))
                            .with_children(|s| {
                                // At its full height (its rows would shrink to fit, not scroll).
                                s.spawn(Node {
                                    flex_direction: FlexDirection::Column,
                                    flex_shrink: 0.0,
                                    padding: body_padding,
                                    ..default()
                                })
                                .with_children(|b| {
                                    if let Some(f) = body {
                                        f(b);
                                    }
                                });
                            })
                            .id();
                        frame.spawn(crate::scrollbar::vertical_scrollbar(
                            &t,
                            &scrollbar_name,
                            scroll,
                        ));
                    });
                }
                // Footer.
                p.spawn(Node {
                    height: Val::Px(26.0),
                    flex_shrink: 0.0,
                    padding: UiRect::horizontal(Val::Px(4.0)),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::FlexEnd,
                    column_gap: Val::Px(6.0),
                    ..default()
                })
                .with_children(|f| {
                    if let Some(footer) = footer {
                        footer(f);
                    }
                });
            })),
        )
    }
}

/// The scrolling body of a feature dialog (the dialog's entity).
#[derive(Component, Debug, Clone, Copy)]
struct FeatureDialogScroll(Entity);

/// A dialog's header (30) and footer (26) with a few rows of body: a parent shorter than this
/// isn't the view a dialog floats in, and doesn't cap it.
const LEAST_VIEW: f32 = 120.0;

/// #342: a floating dialog is no taller than the view it floats in (its parent), so a body
/// that doesn't fit scrolls instead of running past the view's bottom edge, where its last
/// rows and the footer couldn't be reached. An embedded one (a node graph's node) is laid out
/// at its full height, and the wheel over it goes on to the graph.
fn fit_feature_dialogs(
    q_scroll: Query<(Entity, &FeatureDialogScroll, Has<crate::WheelScroll>)>,
    mut q_dialog: Query<(&mut Node, &ChildOf), With<FeatureDialogState>>,
    q_parent: Query<&ComputedNode>,
    mut commands: Commands,
) {
    for (scroll, of, wheel) in &q_scroll {
        let Ok((mut node, parent)) = q_dialog.get_mut(of.0) else {
            continue;
        };
        let floating = node.position_type == PositionType::Absolute;
        let view = q_parent
            .get(parent.parent())
            .map_or(0.0, |c| c.size().y * c.inverse_scale_factor());
        let top = match node.top {
            Val::Px(y) => y,
            _ => 0.0,
        };
        let want = if floating && view - top >= LEAST_VIEW {
            Val::Px((view - top).floor())
        } else {
            Val::Auto
        };
        if node.max_height != want {
            node.max_height = want;
        }
        if floating != wheel {
            let mut e = commands.entity(scroll);
            if floating {
                e.insert(crate::WheelScroll);
            } else {
                e.remove::<crate::WheelScroll>();
            }
        }
    }
}

fn accept_visuals(t: &Theme) -> crate::Visuals {
    crate::Visuals {
        background: StateColors::new(
            t.accept,
            t.accept.darker(0.04),
            t.accept.darker(0.08),
            t.accept_disabled,
        ),
        border: StateColors::all(Color::NONE),
        foreground: StateColors::all(Color::WHITE),
        focus_ring: t.focus_ring,
    }
}

#[allow(clippy::type_complexity)]
fn sync_feature_dialogs(
    theme: Res<Theme>,
    q: Query<(Entity, &FeatureDialogState), Changed<FeatureDialogState>>,
    mut q_title: Query<(
        &DialogTitle,
        &mut Text,
        &mut TextColor,
        Has<PlainTitle>,
        Option<&crate::symbols::SymbolSource>,
        Option<&crate::ellipsis::Ellipsis>,
    )>,
    q_accept: Query<(Entity, &AcceptButton, Has<InteractionDisabled>)>,
    mut commands: Commands,
) {
    for (e, s) in &q {
        for (title, mut text, mut color, plain, source, cut) in &mut q_title {
            if title.0 != e {
                continue;
            }
            // A callout's title is split into spans (its symbols), and a long one is cut off
            // ("…"): compare the whole string.
            let shown = match cut {
                Some(c) if !c.full.is_empty() => &c.full,
                _ => source.map_or(&text.0, |src| &src.0),
            };
            if *shown != s.title {
                text.0 = s.title.clone();
            }
            let c = if plain || (s.valid && !s.error) {
                theme.foreground
            } else {
                theme.feature_error
            };
            color.set_if_neq(TextColor(c));
        }
        for (b, accept, disabled) in &q_accept {
            if accept.0 != e {
                continue;
            }
            if s.valid && disabled {
                commands.entity(b).try_remove::<InteractionDisabled>();
            } else if !s.valid && !disabled {
                commands.entity(b).try_insert(InteractionDisabled);
            }
        }
    }
}
