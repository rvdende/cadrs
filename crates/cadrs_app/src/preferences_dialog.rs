//! The Preferences dialog (the app menu's **Preferences…**): the sections in a column on the left
//! (Interface; Input › Navigation; Design › Assembly; Connect › Collaboration, AI assistants), the
//! chosen section's settings on the right under folding headings, a search in the title bar
//! that lists the settings matching it from every section, and a footer with **Restore
//! Defaults** (the section's) on the left and **Cancel**, **Apply** and **OK** on the right.
//!
//! The dialog edits a draft ([`PrefsDialog`]). What can be seen at once (the color scheme, the UI
//! scale, the grid, the origin, the frame stats, vertical sync, the mouse) is previewed as it is
//! chosen; the rest (the language, the MCP server, public documents, the seed peers) waits for
//! Apply or OK. Apply keeps the draft (saved in `preferences.ron`) and leaves the dialog open;
//! OK keeps it and closes; Cancel, ✕ and Escape put back what was kept when the dialog opened,
//! or at the last Apply.

use std::collections::HashSet;

use bevy::prelude::*;
use bevy::text::{EditableText, FontWeight};
use bevy::ui::InteractionDisabled;
use bevy::ui_widgets::{Activate, observe};
use cadrs_core::import::SolidWorksImporter;
use cadrs_core::part_numbering::{MAX_DIGITS, NumberKind, NumberingScheme};
use cadrs_core::preferences::{
    ColorScheme, DisplayChoice, FrameStatsMode, GizmoStyle, GridStyle, IconStyle, IpList, Language,
    McpAccess, MousePreset, OriginStyle, PeerList, PeerListError, Preferences, SPACE_MOUSE_SPEEDS,
    ScrollDevice, SpaceMouseZoom, TOOLBAR_ROWS, ToolbarStyle, TouchpadSwipe, UI_SCALES, ViewAction,
};
use cadrs_ui::i18n::{tr, tr_with};
use cadrs_ui::{
    Button, Collapsible, CollapsibleToggled, Dialog, DialogClose, NumberField, NumberFieldCommit,
    NumberFieldEdit, NumberFieldState, Segmented, SegmentedSelect, Select, SelectChange,
    SelectState, SelectableText, SideNav, SideNavSelect, Switch, SwitchChange, TextInput, Theme,
    form_row,
};

use crate::preferences_ui::{LocalPreferences, from_ui, save, scheme_override, to_ui};
// The MCP server's port and endpoint (the AI assistants section). A page serves none and has
// no `mcp_button` (nor `cadrs_mcp`): its section isn't offered, so it never asks.
#[cfg(not(target_arch = "wasm32"))]
use crate::mcp_button::{endpoint as mcp_endpoint, parse_port as parse_mcp_port};
#[cfg(target_arch = "wasm32")]
fn parse_mcp_port(_: &str) -> Option<u16> {
    None
}
#[cfg(target_arch = "wasm32")]
fn mcp_endpoint(_: u16) -> String {
    String::new()
}
use crate::{AppState, DocumentStore};

pub(crate) fn plugin(app: &mut App) {
    app.add_observer(on_select)
        .add_observer(on_segment)
        .add_observer(on_switch)
        .add_observer(on_group_toggled)
        .add_observer(on_close)
        .add_observer(on_snap_commit)
        .add_systems(
            Update,
            (
                follow_texts,
                follow_compute_status.run_if(any_with_component::<PrefsDialog>),
            ),
        );
}

/// The width of the labels' column.
const LABEL_W: f32 = 170.0;
/// A note under a row: as wide as the page's rows.
const NOTE_W: f32 = 470.0;
/// The width of a select or a number.
const CONTROL_W: f32 = 240.0;

/// A section of the dialog, in the order the column lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Interface,
    Navigation,
    Assembly,
    Import,
    Collaboration,
    Assistants,
    FeatureFlags,
}

impl Section {
    const ALL: [Section; 7] = [
        Section::Interface,
        Section::Navigation,
        Section::Assembly,
        Section::Import,
        Section::Collaboration,
        Section::Assistants,
        Section::FeatureFlags,
    ];

    /// Its row's name: `pref-section-<slug>`.
    pub fn slug(self) -> &'static str {
        match self {
            Section::Interface => "interface",
            Section::Navigation => "navigation",
            Section::Assembly => "assembly",
            Section::Import => "import",
            Section::Collaboration => "collaboration",
            Section::Assistants => "assistants",
            Section::FeatureFlags => "feature-flags",
        }
    }

    fn title(self) -> String {
        tr(match self {
            Section::Interface => "preferences-interface",
            Section::Navigation => "preferences-navigation",
            Section::Assembly => "preferences-assembly",
            Section::Import => "preferences-import",
            Section::Collaboration => "shell-prefs-collab-heading",
            Section::Assistants => "shell-prefs-mcp-heading",
            Section::FeatureFlags => "preferences-feature-flags",
        })
    }

    fn about(self) -> String {
        tr(match self {
            Section::Interface => "preferences-interface-about",
            Section::Navigation => "preferences-navigation-about",
            Section::Assembly => "preferences-assembly-about",
            Section::Import => "preferences-import-about",
            Section::Collaboration => "preferences-collab-about",
            Section::Assistants => "preferences-assistants-about",
            Section::FeatureFlags => "preferences-feature-flags-about",
        })
    }

    fn icon(self) -> &'static str {
        match self {
            Section::Interface => "interface",
            Section::Navigation => "mouse",
            Section::Assembly => "assembly",
            Section::Import => "file-import",
            Section::Collaboration => "network",
            Section::Assistants => "assistant",
            Section::FeatureFlags => "feature-flags",
        }
    }

    /// The heading above it in the column, where a group starts.
    fn group(self) -> Option<&'static str> {
        match self {
            Section::Navigation => Some("preferences-group-input"),
            Section::Assembly => Some("preferences-group-design"),
            Section::Collaboration => Some("preferences-group-connect"),
            Section::FeatureFlags => Some("preferences-group-advanced"),
            _ => None,
        }
    }

    /// A page can't serve an MCP server.
    fn offered(self) -> bool {
        self != Section::Assistants || cfg!(not(target_arch = "wasm32"))
    }
}

/// The dialog's root: the draft and what Cancel goes back to.
#[derive(Component, Debug, Clone)]
pub struct PrefsDialog {
    pub section: Section,
    pub draft: Preferences,
    /// The preferences when the dialog opened, or at the last Apply.
    kept: Preferences,
    /// The fields' texts: seed peers, the MCP port, the rotation snap and its tolerance.
    seeds: String,
    kept_seeds: String,
    port: String,
    /// The addresses let in to the MCP server, as typed.
    allowed: String,
    /// The cadrs IDs computing for this machine, and those it computes for, as typed (P2P
    /// compute).
    compute_peers: String,
    compute_allowed: String,
    snap: String,
    tolerance: String,
    /// The part numbering scheme (#495; kept in a file of its own, not the preferences), its
    /// digits and next number as typed, and the scheme in force when opened or last applied.
    numbering: NumberingScheme,
    kept_numbering: NumberingScheme,
    digits: String,
    next: String,
    /// What the search field holds.
    query: String,
    /// The headings folded (by their catalog key).
    folded: HashSet<String>,
}

impl PrefsDialog {
    fn new(p: Preferences, seeds: String, numbering: NumberingScheme) -> Self {
        Self {
            section: Section::Interface,
            draft: p,
            kept: p,
            kept_seeds: seeds.clone(),
            seeds,
            port: p.mcp.port.to_string(),
            allowed: p.mcp.allowed.text(),
            compute_peers: p.compute.peers.text(),
            compute_allowed: p.compute.allowed.text(),
            snap: degrees(p.rotation_snap_degrees()),
            tolerance: degrees(p.rotation_snap_tolerance_degrees()),
            digits: numbering.digits.to_string(),
            next: numbering.next.to_string(),
            kept_numbering: numbering.clone(),
            numbering,
            query: String::new(),
            folded: HashSet::new(),
        }
    }

    /// Whether there is anything for Apply to keep.
    fn dirty(&self) -> bool {
        self.draft != self.kept
            || self.seeds != self.kept_seeds
            || self.port != self.kept.mcp.port.to_string()
            || (self.draft.mcp.access == McpAccess::Allowed
                && IpList::parse(&self.allowed).ok() != Some(self.kept.mcp.allowed))
            || PeerList::parse(&self.compute_peers).ok() != Some(self.kept.compute.peers)
            || PeerList::parse(&self.compute_allowed).ok() != Some(self.kept.compute.allowed)
            || parse_rotation_snap(&self.snap) != Some(self.kept.rotation_snap_degrees())
            || parse_rotation_snap(&self.tolerance)
                != Some(self.kept.rotation_snap_tolerance_degrees())
            || self.numbering_typed().as_ref() != Some(&self.kept_numbering)
    }

    /// The numbering scheme as typed; `None` while a field can't be kept.
    fn numbering_typed(&self) -> Option<NumberingScheme> {
        let digits = parse_digits(&self.digits)?;
        let next = parse_next(&self.next, self.kept_numbering.next)?;
        Some(NumberingScheme {
            digits,
            next,
            ..self.numbering.clone()
        })
    }

    /// What the next part and assembly would be numbered, as typed.
    fn numbering_example(&self) -> String {
        let s = NumberingScheme {
            digits: parse_digits(&self.digits).unwrap_or(self.numbering.digits),
            next: self.next.trim().parse().unwrap_or(self.numbering.next),
            ..self.numbering.clone()
        };
        tr_with(
            "preferences-part-numbers-example",
            &[
                ("part", &s.format(NumberKind::Part, s.next)),
                ("assembly", &s.format(NumberKind::Assembly, s.next)),
            ],
        )
    }

    /// Restore Defaults: the section's settings as they are for a new user.
    fn restore_section(&mut self) {
        let d = Preferences::default();
        let p = &mut self.draft;
        match self.section {
            Section::Interface => {
                p.color_scheme = d.color_scheme;
                p.ui_scale = d.ui_scale;
                p.toolbar_rows = d.toolbar_rows;
                p.toolbar_style = d.toolbar_style;
                p.language = d.language;
                p.grid = d.grid;
                p.origin = d.origin;
                p.gizmo = d.gizmo;
                p.icons = d.icons;
                p.frame_stats = d.frame_stats;
                p.display_quality = d.display_quality;
                p.vsync = d.vsync;
                p.profile_cpu = d.profile_cpu;
            }
            Section::Navigation => {
                p.mouse = d.mouse;
                p.keep_camera_up = d.keep_camera_up;
                p.orbit_about_pointer = d.orbit_about_pointer;
                p.invert_wheel_zoom = d.invert_wheel_zoom;
                p.touchpad_swipe = d.touchpad_swipe;
                p.scroll_device = d.scroll_device;
                p.sketch_view_normal = d.sketch_view_normal;
                p.space_mouse_zoom = d.space_mouse_zoom;
                p.space_mouse_speed = d.space_mouse_speed;
            }
            Section::Assembly => {
                self.snap = degrees(d.rotation_snap_degrees);
                self.tolerance = degrees(d.rotation_snap_tolerance_degrees);
                // The format; never the running number, which only goes on.
                let n = NumberingScheme::default();
                self.numbering.parts = n.parts;
                self.numbering.assemblies = n.assemblies;
                self.digits = n.digits.to_string();
            }
            Section::Import => p.solidworks_importer = d.solidworks_importer,
            Section::Collaboration => {
                p.autoconnect_p2p = d.autoconnect_p2p;
                p.public_documents = d.public_documents;
                self.seeds.clear();
            }
            Section::Assistants => {
                p.mcp = d.mcp;
                self.port = d.mcp.port.to_string();
                self.allowed = d.mcp.allowed.text();
            }
            Section::FeatureFlags => {
                p.feature_flags = d.feature_flags;
                p.compute = d.compute;
                self.compute_peers.clear();
                self.compute_allowed.clear();
            }
        }
    }
}

fn degrees(v: f64) -> String {
    format!("{v} deg")
}

/// The search field.
#[derive(Component)]
struct PrefsSearch;

/// The column of sections, made again as the section changes.
#[derive(Component)]
struct PrefsSidebar;

/// The settings of the section (or the search's), made again as they change.
#[derive(Component)]
struct PrefsPage;

/// A gesture row's text (its action).
#[derive(Component)]
struct GestureText(ViewAction);

/// The view actions: the row's name, its label's catalog key.
const ACTIONS: [(ViewAction, &str, &str); 4] = [
    (
        ViewAction::Rotate,
        "pref-mouse-rotate",
        "shell-prefs-rotate",
    ),
    (
        ViewAction::RotateTurntable,
        "pref-mouse-turntable",
        "shell-prefs-rotate-turntable",
    ),
    (ViewAction::Pan, "pref-mouse-pan", "shell-prefs-pan"),
    (ViewAction::Zoom, "pref-mouse-zoom", "shell-prefs-zoom"),
];

pub(crate) fn gesture_text(preset: MousePreset, action: ViewAction) -> String {
    let g = preset.gestures(action);
    if g.is_empty() {
        "—".into()
    } else {
        g.join(", ")
    }
}

// ---------------------------------------------------------------------------------------------
// Opening

/// Opens the Preferences dialog with the preferences in force (once: a second asks nothing).
pub fn open_preferences(world: &mut World) {
    open_preferences_at(world, Section::Interface);
}

/// Opens the Preferences dialog on a section (the AI assistants button's Preferences…).
pub fn open_preferences_at(world: &mut World, section: Section) {
    if world
        .query_filtered::<(), With<PrefsDialog>>()
        .iter(world)
        .next()
        .is_some()
    {
        return;
    }
    let prefs = world.resource::<LocalPreferences>().0;
    let seeds = world
        .get_resource::<crate::collab::public::Seeds>()
        .map(|s| s.0.join(", "))
        .unwrap_or_default();
    let numbering = world
        .get_resource::<crate::part_numbering::PartNumbering>()
        .map(|n| n.0.clone())
        .unwrap_or_default();
    let state = *world.resource::<State<AppState>>().get();
    let theme = world.resource::<Theme>().clone();
    let (ts, tb, tf) = (theme.clone(), theme.clone(), theme.clone());
    world.commands().spawn((
        Dialog::new("preferences-dialog")
            .title(tr("preferences"))
            .width(800.0)
            .height(620.0)
            .header(move |h| {
                h.spawn((
                    TextInput::new("pref-search")
                        .placeholder(tr("preferences-search"))
                        .leading_icon("search")
                        .cleanable()
                        .width(Val::Px(240.0))
                        .build(&ts),
                    PrefsSearch,
                ))
                .entry::<Node>()
                .and_modify(|mut n| n.margin = UiRect::right(Val::Px(ts.space[4])));
            })
            .sidebar(200.0, move |s| {
                s.spawn((
                    Name::new("pref-sections"),
                    PrefsSidebar,
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(2.0),
                        ..default()
                    },
                ));
            })
            .body(move |b| {
                b.spawn((
                    Name::new("pref-page"),
                    PrefsPage,
                    Node {
                        flex_direction: FlexDirection::Column,
                        width: Val::Percent(100.0),
                        // Clear of the scrollbar.
                        padding: UiRect::right(Val::Px(12.0)),
                        ..default()
                    },
                ));
            })
            .footer(move |f| footer(f, &tf))
            .build(&tb),
        PrefsDialog {
            section,
            ..PrefsDialog::new(prefs, seeds, numbering)
        },
        DespawnOnExit(state),
    ));
    world.flush();
    rebuild(world);
}

fn footer(f: &mut ChildSpawner, t: &Theme) {
    f.spawn((
        Button::new("pref-restore-defaults")
            .label(tr("preferences-restore-defaults"))
            .tooltip(tr("preferences-restore-defaults-tooltip"))
            .build(t),
        observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(|w: &mut World| {
                edit(w, PrefsDialog::restore_section);
                rebuild(w);
            });
        }),
    ));
    f.spawn(Node {
        flex_grow: 1.0,
        ..default()
    });
    f.spawn((
        Button::new("pref-cancel")
            .label(tr("common-cancel"))
            .build(t),
        observe(
            |_: On<Activate>, q: Query<Entity, With<PrefsDialog>>, mut commands: Commands| {
                for e in &q {
                    commands.trigger(DialogClose { entity: e });
                }
            },
        ),
    ));
    f.spawn((
        Button::new("pref-apply")
            .label(tr("common-apply"))
            .disabled(true)
            .build(t),
        observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(|w: &mut World| {
                apply(w);
            });
        }),
    ));
    f.spawn((
        Button::new("pref-ok")
            .label(tr("common-ok"))
            .primary()
            .build(t),
        observe(|_: On<Activate>, mut commands: Commands| commands.queue(ok)),
    ));
}

// ---------------------------------------------------------------------------------------------
// The pages

/// A row of a page.
struct Row {
    /// The control's name (the row is `<name>-row`).
    name: &'static str,
    label: String,
    /// More words the search finds it by.
    keywords: &'static str,
    control: Control,
    /// A note under it.
    note: Option<String>,
}

type SpawnBox = Box<dyn FnOnce(&mut ChildSpawner, &Theme) + Send + Sync>;

enum Control {
    /// Options as (label, key); the chosen one.
    Select(Vec<(String, Option<&'static str>)>, usize),
    Segmented(Vec<String>, usize),
    Switch(String, bool),
    /// A number field with its label (it lays out its own row).
    Number(String),
    /// Anything else, after the label.
    Custom(SpawnBox),
}

impl Row {
    fn new(name: &'static str, label: String, keywords: &'static str, control: Control) -> Self {
        Self {
            name,
            label,
            keywords,
            control,
            note: None,
        }
    }

    fn note(mut self, key: &str) -> Self {
        self.note = Some(tr(key));
        self
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.to_lowercase();
        self.label.to_lowercase().contains(&q)
            || self.keywords.contains(&q)
            || self
                .note
                .as_ref()
                .is_some_and(|n| n.to_lowercase().contains(&q))
    }
}

/// A heading of a page and its rows; the heading's catalog key names it.
struct Group {
    key: &'static str,
    rows: Vec<Row>,
}

/// What the pages show that isn't a preference.
struct Facts {
    cadrs_id: Option<String>,
    /// P2P compute's status ([`crate::compute::status`]).
    compute_status: String,
}

fn options<T: Copy + PartialEq>(all: &[T], label: impl Fn(T) -> String, now: T) -> Control {
    Control::Select(
        all.iter().map(|v| (label(*v), None)).collect(),
        all.iter().position(|v| *v == now).unwrap_or(0),
    )
}

fn space_mouse_zoom_label(z: SpaceMouseZoom) -> String {
    tr(match z {
        SpaceMouseZoom::UpDown => "preferences-space-mouse-zoom-up-down",
        SpaceMouseZoom::ForwardBackward => "preferences-space-mouse-zoom-forward-backward",
    })
}

fn groups(section: Section, s: &PrefsDialog, facts: &Facts) -> Vec<Group> {
    let p = &s.draft;
    match section {
        Section::Interface => {
            let scheme = [ColorScheme::System, ColorScheme::Light, ColorScheme::Dark];
            let scales = Control::Select(
                UI_SCALES
                    .iter()
                    .map(|&v| {
                        let label = if v == 100 {
                            tr("shell-prefs-ui-scale-default")
                        } else {
                            format!("{v}%")
                        };
                        (label, None)
                    })
                    .collect(),
                // A size between the presets (an older cadrs's) shows as the nearest below.
                UI_SCALES
                    .iter()
                    .rposition(|&v| v <= p.ui_scale)
                    .unwrap_or(0),
            );
            // Issue #178: each language by its own name, known by its code
            // (`pref-language-option-fr`). One not offered shows as English, as it reads.
            let offered: Vec<_> = cadrs_ui::i18n::offered().collect();
            let lang_at = offered
                .iter()
                .position(|(c, _)| *c == p.language.code())
                .or_else(|| offered.iter().position(|(c, _)| *c == "en"))
                .unwrap_or(0);
            let languages = Control::Select(
                offered
                    .iter()
                    .map(|(code, name)| (name.to_string(), Some(*code)))
                    .collect(),
                lang_at,
            );
            let mut display = vec![Row::new(
                "pref-frame-stats",
                tr("preferences-frame-stats"),
                "fps frame rate panel performance f12",
                options(FrameStatsMode::ALL, frame_stats_label, p.frame_stats),
            )];
            display.push(
                Row::new(
                    "pref-display-quality",
                    tr("preferences-display-quality"),
                    "display quality detail level lod draft performance large assembly fps",
                    options(DisplayChoice::ALL, display_quality_label, p.display_quality),
                )
                .note("preferences-display-quality-note"),
            );
            // A page presents as the browser does, and has no system times to show.
            if cfg!(not(target_arch = "wasm32")) {
                display.push(
                    Row::new(
                        "pref-vsync",
                        tr("preferences-display"),
                        "vsync vertical sync refresh",
                        Control::Switch(tr("shell-prefs-vsync"), p.vsync),
                    )
                    .note("shell-prefs-vsync-note"),
                );
                display.push(
                    Row::new(
                        "pref-profile-cpu",
                        tr("preferences-profiling"),
                        "time systems cpu profile",
                        Control::Switch(tr("shell-prefs-time-systems"), p.profile_cpu),
                    )
                    .note("shell-prefs-time-systems-note"),
                );
            }
            vec![
                Group {
                    key: "preferences-group-appearance",
                    rows: vec![
                        Row::new(
                            "pref-color-scheme",
                            tr("preferences-color-scheme"),
                            "theme dark light mode",
                            Control::Segmented(
                                scheme.iter().map(|c| scheme_label(*c)).collect(),
                                scheme
                                    .iter()
                                    .position(|c| *c == p.color_scheme)
                                    .unwrap_or(0),
                            ),
                        ),
                        Row::new(
                            "pref-icons",
                            tr("preferences-icons"),
                            "icons style coloured colored mono monochrome black white line",
                            options(IconStyle::ALL, icon_style_label, p.icons),
                        ),
                        Row::new(
                            "pref-ui-scale",
                            tr("preferences-ui-scale"),
                            "size zoom",
                            scales,
                        ),
                        Row::new(
                            "pref-toolbar-style",
                            tr("preferences-toolbar-style"),
                            "toolbar style buttons labels names text icons ribbon groups",
                            options(ToolbarStyle::ALL, toolbar_style_label, p.toolbar_style),
                        ),
                        Row::new(
                            "pref-toolbar-rows",
                            tr("preferences-toolbar-rows"),
                            "toolbar rows height lines tools buttons",
                            Control::Select(
                                TOOLBAR_ROWS.map(|n| (n.to_string(), None)).collect(),
                                usize::from(p.toolbar_row_count() - 1),
                            ),
                        ),
                        Row::new(
                            "pref-language",
                            tr("preferences-language"),
                            "language",
                            languages,
                        )
                        .note("preferences-language-note"),
                    ],
                },
                Group {
                    key: "preferences-group-grid",
                    rows: vec![
                        Row::new(
                            "pref-grid",
                            tr("preferences-grid"),
                            "grid lines crossed ground",
                            options(GridStyle::ALL, grid_label, p.grid),
                        ),
                        Row::new(
                            "pref-origin",
                            tr("preferences-origin"),
                            "origin axes dot triad",
                            options(OriginStyle::ALL, origin_label, p.origin),
                        ),
                        Row::new(
                            "pref-gizmo",
                            tr("preferences-gizmo"),
                            "navigation gizmo view cube ball sphere wire onshape orientation",
                            options(GizmoStyle::ALL, gizmo_label, p.gizmo),
                        ),
                    ],
                },
                Group {
                    key: "preferences-group-display",
                    rows: display,
                },
            ]
        }
        Section::Navigation => {
            let preset = p.mouse;
            let mut mouse = vec![Row::new(
                "pref-mouse-preset",
                tr("preferences-mouse-controls"),
                "mouse rotate pan zoom onshape solidworks inventor creo",
                options(MousePreset::ALL.as_slice(), |m| m.label().into(), preset),
            )];
            for (action, name, label) in ACTIONS {
                mouse.push(Row::new(
                    name,
                    tr(label),
                    "mouse gesture",
                    Control::Custom(Box::new(move |r, t| {
                        r.spawn((
                            Name::new(name),
                            GestureText(action),
                            t.text(
                                gesture_text(preset, action),
                                t.font_base,
                                FontWeight::NORMAL,
                                t.muted_foreground,
                            ),
                        ));
                    })),
                ));
            }
            mouse.push(
                Row::new(
                    "pref-invert-wheel-zoom",
                    tr("preferences-wheel-zoom"),
                    "mouse wheel scroll zoom invert reverse direction",
                    Control::Switch(tr("preferences-invert-wheel-zoom"), p.invert_wheel_zoom),
                )
                .note("preferences-invert-wheel-zoom-note"),
            );
            vec![
                Group {
                    key: "preferences-mouse-heading",
                    rows: mouse,
                },
                Group {
                    key: "preferences-group-view",
                    rows: vec![
                        Row::new(
                            "pref-keep-camera-up",
                            tr("preferences-camera"),
                            "keep camera up roll turntable",
                            Control::Switch(tr("view-menu-keep-up"), p.keep_camera_up),
                        )
                        .note("preferences-keep-up-note"),
                        Row::new(
                            "pref-orbit-about-pointer",
                            tr("preferences-rotate"),
                            "rotate orbit pivot point pointer cursor part turn about",
                            Control::Switch(
                                tr("preferences-orbit-about-pointer"),
                                p.orbit_about_pointer,
                            ),
                        )
                        .note("preferences-orbit-about-pointer-note"),
                        Row::new(
                            "pref-sketch-view-normal",
                            tr("preferences-sketch-view"),
                            "sketch view normal to plane auto rotate align",
                            Control::Switch(
                                tr("preferences-sketch-view-normal"),
                                p.sketch_view_normal,
                            ),
                        )
                        .note("preferences-sketch-view-normal-note"),
                    ],
                },
                // Issues #230, #305: two fingers on a touchpad, and which device scrolls.
                Group {
                    key: "preferences-touchpad-heading",
                    rows: vec![
                        Row::new(
                            "pref-touchpad-swipe",
                            tr("preferences-touchpad-swipe"),
                            "touchpad trackpad two finger swipe scroll rotate orbit pan zoom \
                             pinch gesture laptop",
                            options(TouchpadSwipe::ALL, touchpad_swipe_label, p.touchpad_swipe),
                        )
                        .note("preferences-touchpad-swipe-note"),
                        Row::new(
                            "pref-scroll-device",
                            tr("preferences-scroll-device"),
                            "touchpad trackpad mouse wheel scroll device automatic detect",
                            options(ScrollDevice::ALL, scroll_device_label, p.scroll_device),
                        )
                        .note("preferences-scroll-device-note"),
                    ],
                },
                // What fingers on a touch screen do: to read (and to find by a search).
                Group {
                    key: "preferences-touch-heading",
                    rows: [
                        ("pref-touch-one", "preferences-touch-one"),
                        ("pref-touch-two", "preferences-touch-two"),
                        ("pref-touch-hold", "preferences-touch-hold"),
                    ]
                    .into_iter()
                    .map(|(name, label)| {
                        Row::new(
                            name,
                            tr(label),
                            "touch screen finger tap drag pinch hold phone tablet gesture \
                             right click rotate pan zoom",
                            Control::Custom(Box::new(move |r, _| {
                                r.spawn((Name::new(name), Node::default()));
                            })),
                        )
                        .note(&format!("{label}-note"))
                    })
                    .collect(),
                },
                Group {
                    key: "preferences-space-mouse-heading",
                    rows: vec![
                        Row::new(
                            "pref-space-mouse-zoom",
                            tr("preferences-space-mouse-zoom"),
                            "spacemouse space mouse 3dconnexion zoom forward backward up down",
                            options(
                                SpaceMouseZoom::ALL,
                                space_mouse_zoom_label,
                                p.space_mouse_zoom,
                            ),
                        )
                        .note("preferences-space-mouse-zoom-note"),
                        Row::new(
                            "pref-space-mouse-speed",
                            tr("preferences-space-mouse-speed"),
                            "spacemouse space mouse 3dconnexion speed sensitivity",
                            Control::Select(
                                SPACE_MOUSE_SPEEDS
                                    .iter()
                                    .map(|&v| (format!("{v}%"), None))
                                    .collect(),
                                // A speed between the presets shows as the nearest below.
                                SPACE_MOUSE_SPEEDS
                                    .iter()
                                    .rposition(|&v| v <= p.space_mouse_speed)
                                    .unwrap_or(0),
                            ),
                        ),
                    ],
                },
            ]
        }
        Section::Assembly => vec![
            Group {
                key: "shell-prefs-assembly-heading",
                rows: vec![
                    Row::new(
                        "pref-rotation-snap",
                        tr("shell-prefs-rotation-snap"),
                        "rotation snap increment angle",
                        Control::Number(s.snap.clone()),
                    ),
                    Row::new(
                        "pref-rotation-snap-tolerance",
                        tr("shell-prefs-snap-tolerance"),
                        "rotation snap tolerance angle",
                        Control::Number(s.tolerance.clone()),
                    )
                    .note("shell-prefs-snap-hint"),
                ],
            },
            Group {
                key: "preferences-group-part-numbers",
                rows: {
                    let n = &s.numbering;
                    let text =
                        |name: &'static str, label: &str, keywords: &'static str, value: &str| {
                            let value = value.to_string();
                            Row::new(
                                name,
                                tr(label),
                                keywords,
                                Control::Custom(Box::new(move |r, t| {
                                    r.spawn(
                                        TextInput::new(name)
                                            .value(value)
                                            .width(Val::Px(CONTROL_W))
                                            .build(t),
                                    );
                                })),
                            )
                        };
                    let example = s.numbering_example();
                    vec![
                        text(
                            "pref-number-part-prefix",
                            "preferences-part-number-prefix",
                            "part number prefix",
                            &n.parts.prefix,
                        ),
                        text(
                            "pref-number-part-suffix",
                            "preferences-part-number-suffix",
                            "part number suffix",
                            &n.parts.suffix,
                        ),
                        text(
                            "pref-number-assembly-prefix",
                            "preferences-assembly-number-prefix",
                            "assembly part number prefix",
                            &n.assemblies.prefix,
                        ),
                        text(
                            "pref-number-assembly-suffix",
                            "preferences-assembly-number-suffix",
                            "assembly part number suffix",
                            &n.assemblies.suffix,
                        ),
                        Row::new(
                            "pref-number-digits",
                            tr("preferences-part-number-digits"),
                            "part number digits zero padding",
                            Control::Number(s.digits.clone()),
                        ),
                        Row::new(
                            "pref-number-next",
                            tr("preferences-part-number-next"),
                            "part number next running start root",
                            Control::Number(s.next.clone()),
                        )
                        .note("preferences-part-number-next-note"),
                        Row::new(
                            "pref-number-example",
                            tr("preferences-part-numbers-example-label"),
                            "part number example",
                            Control::Custom(Box::new(move |r, t| {
                                r.spawn((
                                    Name::new("pref-number-example"),
                                    t.text(example, t.font_base, FontWeight::NORMAL, t.foreground),
                                ));
                            })),
                        ),
                    ]
                },
            },
        ],
        Section::Import => vec![Group {
            key: "preferences-group-solidworks",
            rows: vec![
                Row::new(
                    "pref-solidworks-importer",
                    tr("preferences-solidworks-importer"),
                    "solidworks sldprt cadmpeg importer history",
                    options(
                        &SolidWorksImporter::ALL,
                        solidworks_label,
                        p.solidworks_importer,
                    ),
                )
                .note("preferences-solidworks-importer-note"),
            ],
        }],
        Section::Collaboration => {
            let id = facts.cadrs_id.clone();
            let seeds = s.seeds.clone();
            vec![
                Group {
                    key: "preferences-group-network",
                    rows: vec![
                        Row::new(
                            "pref-cadrs-id",
                            tr("shell-share-cadrs-id"),
                            "id identity peer",
                            Control::Custom(Box::new(move |r, t| match id {
                                Some(id) => {
                                    r.spawn(
                                        SelectableText::new("pref-cadrs-id")
                                            .value(id)
                                            .font(t.font_sm, FontWeight::NORMAL)
                                            .copy_button()
                                            .build(t),
                                    );
                                }
                                None => {
                                    r.spawn((
                                        Name::new("pref-cadrs-id"),
                                        t.text(
                                            tr("shell-prefs-id-while-online"),
                                            t.font_base,
                                            FontWeight::NORMAL,
                                            t.muted_foreground,
                                        ),
                                    ));
                                }
                            })),
                        ),
                        Row::new(
                            "pref-p2p-autoconnect",
                            tr("shell-prefs-p2p"),
                            "p2p network online connect start",
                            Control::Switch(tr("shell-network-autoconnect"), p.autoconnect_p2p),
                        )
                        .note("shell-prefs-collab-note"),
                    ],
                },
                Group {
                    key: "shell-prefs-public",
                    rows: vec![
                        Row::new(
                            "pref-public-documents",
                            tr("shell-prefs-public"),
                            "public documents publish",
                            Control::Switch(tr("shell-prefs-public-switch"), p.public_documents),
                        ),
                        Row::new(
                            "pref-public-seeds",
                            tr("shell-prefs-public-seeds"),
                            "seed peers public",
                            Control::Custom(Box::new(move |r, t| {
                                r.spawn(
                                    TextInput::new("pref-public-seeds")
                                        .placeholder(tr("shell-prefs-public-seeds-placeholder"))
                                        .value(seeds)
                                        .width(Val::Px(300.0))
                                        .build(t),
                                );
                            })),
                        ),
                    ],
                },
            ]
        }
        Section::Assistants => {
            let port = s.port.clone();
            let allowed = s.allowed.clone();
            let endpoint = parse_mcp_port(&port).map(mcp_endpoint).unwrap_or_default();
            vec![Group {
                key: "shell-prefs-mcp-server",
                rows: vec![
                    Row::new(
                        "pref-mcp-enabled",
                        tr("shell-prefs-mcp-server"),
                        "mcp ai assistant claude cursor server",
                        Control::Switch(tr("shell-prefs-enabled"), p.mcp.enabled),
                    ),
                    Row::new(
                        "pref-mcp-endpoint",
                        tr("shell-prefs-endpoint"),
                        "mcp endpoint url",
                        Control::Custom(Box::new(move |r, t| {
                            r.spawn((
                                Name::new("pref-mcp-endpoint"),
                                t.text(
                                    endpoint,
                                    t.font_base,
                                    FontWeight::NORMAL,
                                    t.muted_foreground,
                                ),
                            ));
                        })),
                    ),
                    Row::new(
                        "pref-mcp-port",
                        tr("shell-prefs-mcp-port"),
                        "mcp port",
                        Control::Custom(Box::new(move |r, t| mcp_port(r, t, port))),
                    )
                    .note("shell-prefs-mcp-note"),
                    Row::new(
                        "pref-mcp-access",
                        tr("shell-prefs-mcp-access"),
                        "mcp access local network allowed addresses ip whitelist open remote",
                        options(McpAccess::ALL, mcp_access_label, p.mcp.access),
                    )
                    .note("shell-prefs-mcp-access-note"),
                ]
                .into_iter()
                // The addresses are asked for only where they are used.
                .chain((p.mcp.access == McpAccess::Allowed).then(|| {
                    Row::new(
                        "pref-mcp-allowed",
                        tr("shell-prefs-mcp-allowed"),
                        "mcp allowed addresses ip whitelist",
                        Control::Custom(Box::new(move |r, t| {
                            r.spawn(
                                TextInput::new("pref-mcp-allowed")
                                    .value(allowed)
                                    .placeholder("192.168.1.20, 192.168.1.21")
                                    .width(Val::Px(260.0))
                                    .build(t),
                            );
                        })),
                    )
                    .note("shell-prefs-mcp-allowed-note")
                }))
                .collect(),
            }]
        }
        Section::FeatureFlags => {
            let (peers, allowed) = (s.compute_peers.clone(), s.compute_allowed.clone());
            let id = facts.cadrs_id.clone();
            let status = facts.compute_status.clone();
            let flags = p.feature_flags;
            let mut rows = vec![
                Row::new(
                    "pref-feature-social",
                    tr("preferences-feature-social"),
                    "experimental feature flag shops quotes orders organization marketplace contacts credits wallet chat devices",
                    Control::Switch(tr("preferences-feature-experimental"), p.feature_flags.social),
                )
                .note("preferences-feature-social-note"),
                Row::new(
                    "pref-feature-p2p-compute-use",
                    tr("preferences-feature-p2p-compute-use"),
                    "experimental feature flag p2p compute use peer workstation faster rebuild distributed offload",
                    Control::Switch(
                        tr("preferences-feature-experimental"),
                        flags.p2p_compute_use,
                    ),
                )
                .note("preferences-feature-p2p-compute-use-note"),
            ];
            // What each flag asks for, under it while it is on.
            if flags.p2p_compute_use {
                rows.push(
                    Row::new(
                        "pref-compute-peers",
                        tr("preferences-compute-peers"),
                        "compute on peers cadrs id workstation",
                        Control::Custom(Box::new(move |r, t| {
                            r.spawn(
                                TextInput::new("pref-compute-peers")
                                    .value(peers)
                                    .placeholder(tr("preferences-compute-ids-placeholder"))
                                    .width(Val::Px(300.0))
                                    .build(t),
                            );
                        })),
                    )
                    .note("preferences-compute-peers-note"),
                );
                rows.push(
                    Row::new(
                        "pref-compute-here-too",
                        tr("preferences-compute-here-too"),
                        "compute here too race local first answer",
                        Control::Switch(tr("shell-prefs-enabled"), p.compute.here_too),
                    )
                    .note("preferences-compute-here-too-note"),
                );
            }
            rows.push(
                Row::new(
                    "pref-feature-p2p-compute-provide",
                    tr("preferences-feature-p2p-compute-provide"),
                    "experimental feature flag p2p compute provide serve peers workstation share",
                    Control::Switch(
                        tr("preferences-feature-experimental"),
                        flags.p2p_compute_provide,
                    ),
                )
                .note("preferences-feature-p2p-compute-provide-note"),
            );
            if flags.p2p_compute_provide {
                rows.push(Row::new(
                    "pref-compute-own-id",
                    tr("shell-share-cadrs-id"),
                    "compute id identity peer",
                    Control::Custom(Box::new(move |r, t| match id {
                        Some(id) => {
                            r.spawn(
                                SelectableText::new("pref-compute-own-id")
                                    .value(id)
                                    .font(t.font_sm, FontWeight::NORMAL)
                                    .copy_button()
                                    .build(t),
                            );
                        }
                        None => {
                            r.spawn((
                                Name::new("pref-compute-own-id"),
                                t.text(
                                    tr("shell-prefs-id-while-online"),
                                    t.font_base,
                                    FontWeight::NORMAL,
                                    t.muted_foreground,
                                ),
                            ));
                        }
                    })),
                ));
                rows.push(
                    Row::new(
                        "pref-compute-allowed",
                        tr("preferences-compute-allowed"),
                        "compute for allowed peers cadrs id",
                        Control::Custom(Box::new(move |r, t| {
                            r.spawn(
                                TextInput::new("pref-compute-allowed")
                                    .value(allowed)
                                    .placeholder(tr("preferences-compute-ids-placeholder"))
                                    .width(Val::Px(300.0))
                                    .build(t),
                            );
                        })),
                    )
                    .note("preferences-compute-allowed-note"),
                );
            }
            if flags.p2p_compute_use || flags.p2p_compute_provide {
                rows.push(Row::new(
                    "pref-compute-status",
                    tr("preferences-compute-status"),
                    "compute status connected peers",
                    Control::Custom(Box::new(move |r, t| {
                        // (Wrapped, as a note: a reason can be long.)
                        r.spawn((
                            Name::new("pref-compute-status"),
                            t.text(status, t.font_sm, FontWeight::NORMAL, t.muted_foreground),
                            Node {
                                max_width: Val::Px(NOTE_W),
                                ..default()
                            },
                        ))
                        .insert(TextLayout::default());
                    })),
                ));
            }
            vec![Group {
                key: "preferences-group-features",
                rows,
            }]
        }
    }
}

/// The MCP port, and Reset to put the default back in the field.
fn mcp_port(r: &mut ChildSpawner, t: &Theme, port: String) {
    let default = cadrs_core::preferences::DEFAULT_MCP_PORT.to_string();
    r.spawn(
        TextInput::new("pref-mcp-port")
            .value(port)
            .width(Val::Px(90.0))
            .build(t),
    );
    r.spawn((
        Button::new("pref-mcp-port-reset")
            .label(tr("shell-prefs-mcp-port-reset"))
            .ghost()
            .small()
            .tooltip(tr_with(
                "shell-prefs-mcp-port-reset-tooltip",
                &[("port", &default)],
            ))
            .build(t),
        observe(move |_: On<Activate>, mut commands: Commands| {
            let default = default.clone();
            commands.queue(move |w: &mut World| {
                cadrs_ui::input::set_field_text(w, "pref-mcp-port-field", &default);
            });
        }),
    ));
}

fn scheme_label(c: ColorScheme) -> String {
    tr(match c {
        ColorScheme::System => "preferences-scheme-system",
        ColorScheme::Light => "ui-color-scheme-light",
        ColorScheme::Dark => "ui-color-scheme-dark",
    })
}

fn solidworks_label(i: SolidWorksImporter) -> String {
    tr(match i {
        SolidWorksImporter::Auto => "preferences-solidworks-auto",
        SolidWorksImporter::Builtin => "preferences-solidworks-builtin",
        SolidWorksImporter::Cadmpeg => "preferences-solidworks-cadmpeg",
    })
}

fn touchpad_swipe_label(s: TouchpadSwipe) -> String {
    tr(match s {
        TouchpadSwipe::Rotate => "preferences-touchpad-swipe-rotate",
        TouchpadSwipe::Pan => "preferences-touchpad-swipe-pan",
        TouchpadSwipe::Zoom => "preferences-touchpad-swipe-zoom",
    })
}

fn scroll_device_label(d: ScrollDevice) -> String {
    tr(match d {
        ScrollDevice::Automatic => "preferences-scroll-device-automatic",
        ScrollDevice::Wheel => "preferences-scroll-device-wheel",
        ScrollDevice::Touchpad => "preferences-scroll-device-touchpad",
    })
}

fn grid_label(g: GridStyle) -> String {
    tr(match g {
        GridStyle::Off => "preferences-grid-off",
        GridStyle::Crossed => "preferences-grid-crossed",
        GridStyle::Lines => "preferences-grid-lines",
    })
}

fn origin_label(o: OriginStyle) -> String {
    tr(match o {
        OriginStyle::Hidden => "preferences-origin-hidden",
        OriginStyle::Dot => "preferences-origin-dot",
        OriginStyle::Axes => "preferences-origin-axes",
    })
}

fn mcp_access_label(a: McpAccess) -> String {
    tr(match a {
        McpAccess::Local => "shell-prefs-mcp-access-local",
        McpAccess::Allowed => "shell-prefs-mcp-access-allowed",
        McpAccess::Open => "shell-prefs-mcp-access-open",
    })
}

fn gizmo_label(g: GizmoStyle) -> String {
    tr(match g {
        GizmoStyle::SphereXyz => "preferences-gizmo-sphere",
        GizmoStyle::Onshape => "preferences-gizmo-onshape",
        GizmoStyle::WireCube => "preferences-gizmo-wire-cube",
    })
}

fn toolbar_style_label(s: ToolbarStyle) -> String {
    tr(match s {
        ToolbarStyle::Buttons => "preferences-toolbar-style-buttons",
        ToolbarStyle::Labels => "preferences-toolbar-style-labels",
    })
}

fn icon_style_label(s: IconStyle) -> String {
    tr(match s {
        IconStyle::Coloured => "preferences-icons-coloured",
        IconStyle::Mono => "preferences-icons-mono",
    })
}

fn display_quality_label(c: DisplayChoice) -> String {
    tr(match c {
        DisplayChoice::Automatic => "preferences-display-quality-automatic",
        DisplayChoice::Draft => "preferences-display-quality-draft",
        DisplayChoice::Low => "preferences-display-quality-low",
        DisplayChoice::Medium => "preferences-display-quality-medium",
        DisplayChoice::Full => "preferences-display-quality-full",
    })
}

fn frame_stats_label(m: FrameStatsMode) -> String {
    tr(match m {
        FrameStatsMode::Off => "preferences-frame-stats-off",
        FrameStatsMode::Fps => "preferences-frame-stats-fps",
        FrameStatsMode::Details => "preferences-frame-stats-details",
    })
}

/// Makes the column and the page again from the draft: the section's settings, or with a
/// search, the settings that match it from every section.
fn rebuild(world: &mut World) {
    let mut q = world.query::<(Entity, &PrefsDialog)>();
    let Some((dialog, s)) = q.iter(world).next().map(|(e, s)| (e, s.clone())) else {
        return;
    };
    let theme = world.resource::<Theme>().clone();
    let facts = Facts {
        cadrs_id: cadrs_net::cadrs_id(world.get_resource::<cadrs_net::bevy_iroh::Iroh>()),
        compute_status: crate::compute::status(world, s.draft.feature_flags),
    };
    let sidebar = world
        .query_filtered::<Entity, With<PrefsSidebar>>()
        .iter(world)
        .next();
    let page = world
        .query_filtered::<Entity, With<PrefsPage>>()
        .iter(world)
        .next();
    let query = s.query.trim().to_string();
    if let Some(sidebar) = sidebar {
        world.entity_mut(sidebar).despawn_children();
        let offered: Vec<Section> = Section::ALL.into_iter().filter(|s| s.offered()).collect();
        let mut nav = SideNav::new("pref-section").selected(
            // None while a search's results are up.
            offered
                .iter()
                .position(|section| *section == s.section)
                .filter(|_| query.is_empty()),
        );
        for section in &offered {
            if let Some(group) = section.group() {
                nav = nav.group(tr(group));
            }
            nav = nav.item(section.slug(), section.icon(), section.title());
        }
        world.commands().entity(sidebar).with_child((
            nav.build(&theme),
            observe(|ev: On<SideNavSelect>, mut commands: Commands| {
                let Some(section) = Section::ALL.into_iter().find(|s| s.slug() == ev.key) else {
                    return;
                };
                commands.queue(move |w: &mut World| show_section(w, section));
            }),
        ));
    }
    let Some(page) = page else {
        world.flush();
        return;
    };
    world.entity_mut(page).despawn_children();
    // The page's headings: the section's, or each matching section's under its name.
    let mut shown: Vec<(String, &'static str, Vec<Row>)> = Vec::new();
    if query.is_empty() {
        for g in groups(s.section, &s, &facts) {
            shown.push((tr(g.key), g.key, g.rows));
        }
    } else {
        for section in Section::ALL.into_iter().filter(|s| s.offered()) {
            for g in groups(section, &s, &facts) {
                let rows: Vec<Row> = g.rows.into_iter().filter(|r| r.matches(&query)).collect();
                if !rows.is_empty() {
                    shown.push((format!("{} › {}", section.title(), tr(g.key)), g.key, rows));
                }
            }
        }
    }
    let t = theme.clone();
    let folded = s.folded.clone();
    let mut commands = world.commands();
    commands.entity(page).with_children(|p| {
        let (title, about) = if query.is_empty() {
            (s.section.title(), s.section.about())
        } else {
            (
                tr("preferences-search-results"),
                tr_with("preferences-search-about", &[("text", &query)]),
            )
        };
        p.spawn((
            Name::new("pref-page-title"),
            t.text(title, t.font_xl, FontWeight::SEMIBOLD, t.foreground),
        ));
        p.spawn((
            Name::new("pref-page-about"),
            t.text(about, t.font_base, FontWeight::NORMAL, t.muted_foreground),
            Node {
                margin: UiRect::new(Val::ZERO, Val::ZERO, Val::Px(2.0), Val::Px(14.0)),
                ..default()
            },
        ))
        // Wrapped: a long line would widen the page past the dialog.
        .insert(TextLayout::default());
        if shown.is_empty() {
            p.spawn((
                Name::new("pref-no-match"),
                t.text(
                    tr("preferences-no-match"),
                    t.font_base,
                    FontWeight::NORMAL,
                    t.muted_foreground,
                ),
            ));
        }
        for (heading, key, rows) in shown {
            let tc = t.clone();
            p.spawn(
                Collapsible::new(format!("pref-group-{key}"), heading)
                    .heading()
                    .open(!folded.contains(key))
                    .content(move |c| {
                        for row in rows {
                            spawn_row(c, &tc, row);
                        }
                    })
                    .build(&t),
            );
        }
    });
    world.flush();
    sync_apply(world, dialog);
}

fn spawn_row(c: &mut ChildSpawner, t: &Theme, row: Row) {
    let Row {
        name,
        label,
        control,
        note,
        ..
    } = row;
    match control {
        Control::Number(text) => {
            // As wide as a select beside its label.
            c.spawn(Node {
                width: Val::Px(LABEL_W + 12.0 + CONTROL_W),
                flex_direction: FlexDirection::Column,
                ..default()
            })
            .with_child(
                NumberField::new(name, label)
                    .text(text)
                    .label_width(LABEL_W + 12.0)
                    .label_size(t.font_base)
                    .build(t),
            );
        }
        control => {
            let tc = t.clone();
            c.spawn(form_row(t, format!("{name}-row"), label, LABEL_W))
                .with_children(move |r| match control {
                    Control::Select(options, at) => {
                        let mut select = Select::new(name);
                        for (label, key) in options {
                            select = match key {
                                Some(k) => select.keyed_option(k, label, true),
                                None => select.option(label, true),
                            };
                        }
                        // (A select grows to fill its row.)
                        r.spawn(Node {
                            width: Val::Px(CONTROL_W),
                            flex_shrink: 0.0,
                            ..default()
                        })
                        .with_child(select.selected(at).build(&tc));
                    }
                    Control::Segmented(options, at) => {
                        let mut seg = Segmented::new(name).size(24.0, 12.0);
                        for o in options {
                            seg = seg.option(o, None, "");
                        }
                        r.spawn(seg.selected(at).build(&tc));
                    }
                    Control::Switch(label, on) => {
                        r.spawn(Switch::new(name).label(label).on(on).build(&tc));
                    }
                    Control::Custom(f) => f(r, &tc),
                    Control::Number(_) => {}
                });
        }
    }
    if let Some(note) = note {
        c.spawn((
            Name::new(format!("{name}-note")),
            t.text(note, t.font_sm, FontWeight::NORMAL, t.muted_foreground),
            Node {
                max_width: Val::Px(NOTE_W),
                margin: UiRect::new(Val::Px(LABEL_W + 12.0), Val::ZERO, Val::ZERO, Val::Px(6.0)),
                ..default()
            },
        ))
        // Wrapped (the theme's text doesn't wrap).
        .insert(TextLayout::default());
    }
}

// ---------------------------------------------------------------------------------------------
// Editing

/// Changes the draft, previews what can be seen at once, and enables Apply when there is
/// something for it to keep.
fn edit(world: &mut World, f: impl FnOnce(&mut PrefsDialog)) {
    let mut q = world.query::<(Entity, &mut PrefsDialog)>();
    let Some((dialog, mut s)) = q.iter_mut(world).next() else {
        return;
    };
    f(&mut s);
    let draft = s.draft;
    let kept = s.kept;
    preview(world, &draft, &kept);
    sync_apply(world, dialog);
}

/// The settings that are seen at once (the preview), as in `draft`; the others as in `kept`.
fn previewed(base: Preferences, draft: &Preferences, kept: &Preferences) -> Preferences {
    Preferences {
        color_scheme: draft.color_scheme,
        ui_scale: draft.ui_scale,
        toolbar_rows: draft.toolbar_rows,
        toolbar_style: draft.toolbar_style,
        grid: draft.grid,
        origin: draft.origin,
        gizmo: draft.gizmo,
        icons: draft.icons,
        frame_stats: draft.frame_stats,
        display_quality: draft.display_quality,
        vsync: draft.vsync,
        mouse: draft.mouse,
        keep_camera_up: draft.keep_camera_up,
        orbit_about_pointer: draft.orbit_about_pointer,
        invert_wheel_zoom: draft.invert_wheel_zoom,
        touchpad_swipe: draft.touchpad_swipe,
        scroll_device: draft.scroll_device,
        sketch_view_normal: kept.sketch_view_normal,
        space_mouse_zoom: draft.space_mouse_zoom,
        space_mouse_speed: draft.space_mouse_speed,
        language: kept.language,
        profile_cpu: kept.profile_cpu,
        autoconnect_p2p: kept.autoconnect_p2p,
        public_documents: kept.public_documents,
        // An experimental feature starts (or stops) at Apply.
        feature_flags: kept.feature_flags,
        compute: kept.compute,
        mcp: kept.mcp,
        rotation_snap_degrees: kept.rotation_snap_degrees,
        rotation_snap_tolerance_degrees: kept.rotation_snap_tolerance_degrees,
        // Not the dialog's: what's new, the last slicer, the Fillet and Chamfer button's tool.
        ..base
    }
}

/// Every setting the dialog has, as in `p`.
fn kept_all(base: Preferences, p: &Preferences) -> Preferences {
    previewed(base, p, p)
}

fn preview(world: &mut World, draft: &Preferences, kept: &Preferences) {
    let now = world.resource::<LocalPreferences>().0;
    let want = previewed(now, draft, kept);
    set_in_force(world, now, want);
}

/// Puts `want` in force (and the color scheme with it), unless it already is.
fn set_in_force(world: &mut World, now: Preferences, want: Preferences) {
    if want != now {
        world.resource_mut::<LocalPreferences>().0 = want;
    }
    // The scheme the window is drawn in follows (`save_color_scheme` then sees nothing new).
    if scheme_override().is_none()
        && let Some(mut a) = world.get_resource_mut::<cadrs_ui::Appearance>()
        && from_ui(a.preference) != want.color_scheme
    {
        a.preference = to_ui(want.color_scheme);
    }
}

fn sync_apply(world: &mut World, dialog: Entity) {
    let dirty = world.get::<PrefsDialog>(dialog).is_some_and(|s| s.dirty());
    let mut q = world.query::<(Entity, &Name)>();
    let Some(apply) = q
        .iter(world)
        .find(|(_, n)| n.as_str() == "pref-apply")
        .map(|(e, _)| e)
    else {
        return;
    };
    let disabled = world.get::<InteractionDisabled>(apply).is_some();
    if dirty && disabled {
        world.entity_mut(apply).remove::<InteractionDisabled>();
    } else if !dirty && !disabled {
        world.entity_mut(apply).insert(InteractionDisabled);
    }
}

/// A select of the dialog was changed.
fn on_select(
    ev: On<SelectChange>,
    q: Query<(&Name, &SelectState)>,
    mut q_text: Query<(&GestureText, &mut Text)>,
    mut commands: Commands,
) {
    let Ok((name, state)) = q.get(ev.entity) else {
        return;
    };
    let i = ev.index;
    let key = state.keys.get(i).cloned().flatten();
    let change: Box<dyn FnOnce(&mut PrefsDialog) + Send + Sync> = match name.as_str() {
        "pref-ui-scale" => match UI_SCALES.get(i) {
            Some(&v) => Box::new(move |s| s.draft.ui_scale = v),
            None => return,
        },
        "pref-toolbar-style" => match ToolbarStyle::ALL.get(i) {
            Some(&v) => Box::new(move |s| s.draft.toolbar_style = v),
            None => return,
        },
        "pref-toolbar-rows" => match TOOLBAR_ROWS.clone().nth(i) {
            Some(v) => Box::new(move |s| s.draft.toolbar_rows = v),
            None => return,
        },
        "pref-language" => match key.as_deref().and_then(Language::from_code) {
            Some(l) => Box::new(move |s| s.draft.language = l),
            None => return,
        },
        "pref-solidworks-importer" => match SolidWorksImporter::ALL.get(i) {
            Some(&v) => Box::new(move |s| s.draft.solidworks_importer = v),
            None => return,
        },
        "pref-grid" => match GridStyle::ALL.get(i) {
            Some(&g) => Box::new(move |s| s.draft.grid = g),
            None => return,
        },
        "pref-origin" => match OriginStyle::ALL.get(i) {
            Some(&o) => Box::new(move |s| s.draft.origin = o),
            None => return,
        },
        "pref-mcp-access" => match McpAccess::ALL.get(i) {
            Some(&a) => Box::new(move |s| s.draft.mcp.access = a),
            None => return,
        },
        "pref-gizmo" => match GizmoStyle::ALL.get(i) {
            Some(&g) => Box::new(move |s| s.draft.gizmo = g),
            None => return,
        },
        "pref-icons" => match IconStyle::ALL.get(i) {
            Some(&v) => Box::new(move |s| s.draft.icons = v),
            None => return,
        },
        "pref-frame-stats" => match FrameStatsMode::ALL.get(i) {
            Some(&m) => Box::new(move |s| s.draft.frame_stats = m),
            None => return,
        },
        "pref-display-quality" => match DisplayChoice::ALL.get(i) {
            Some(&c) => Box::new(move |s| s.draft.display_quality = c),
            None => return,
        },
        "pref-touchpad-swipe" => match TouchpadSwipe::ALL.get(i) {
            Some(&v) => Box::new(move |s| s.draft.touchpad_swipe = v),
            None => return,
        },
        "pref-scroll-device" => match ScrollDevice::ALL.get(i) {
            Some(&v) => Box::new(move |s| s.draft.scroll_device = v),
            None => return,
        },
        "pref-space-mouse-zoom" => match SpaceMouseZoom::ALL.get(i) {
            Some(&z) => Box::new(move |s| s.draft.space_mouse_zoom = z),
            None => return,
        },
        "pref-space-mouse-speed" => match SPACE_MOUSE_SPEEDS.get(i) {
            Some(&v) => Box::new(move |s| s.draft.space_mouse_speed = v),
            None => return,
        },
        "pref-mouse-preset" => match MousePreset::ALL.get(i) {
            Some(&m) => {
                // Its gestures follow.
                for (g, mut t) in &mut q_text {
                    t.0 = gesture_text(m, g.0);
                }
                Box::new(move |s| s.draft.mouse = m)
            }
            None => return,
        },
        _ => return,
    };
    // (The MCP access shows or hides its addresses: the page is made again.)
    let remake = name.as_str() == "pref-mcp-access";
    commands.queue(move |w: &mut World| {
        edit(w, change);
        if remake {
            rebuild(w);
        }
    });
}

fn on_segment(ev: On<SegmentedSelect>, q: Query<&Name>, mut commands: Commands) {
    if q.get(ev.entity).map(Name::as_str) != Ok("pref-color-scheme") {
        return;
    }
    let scheme = match ev.index {
        1 => ColorScheme::Light,
        2 => ColorScheme::Dark,
        _ => ColorScheme::System,
    };
    commands.queue(move |w: &mut World| edit(w, |s| s.draft.color_scheme = scheme));
}

fn on_switch(ev: On<SwitchChange>, q: Query<&Name>, mut commands: Commands) {
    let Ok(name) = q.get(ev.entity) else {
        return;
    };
    let on = ev.on;
    let change: fn(&mut PrefsDialog, bool) = match name.as_str() {
        "pref-vsync" => |s, on| s.draft.vsync = on,
        "pref-profile-cpu" => |s, on| s.draft.profile_cpu = on,
        "pref-keep-camera-up" => |s, on| s.draft.keep_camera_up = on,
        "pref-orbit-about-pointer" => |s, on| s.draft.orbit_about_pointer = on,
        "pref-invert-wheel-zoom" => |s, on| s.draft.invert_wheel_zoom = on,
        "pref-sketch-view-normal" => |s, on| s.draft.sketch_view_normal = on,
        "pref-p2p-autoconnect" => |s, on| s.draft.autoconnect_p2p = on,
        "pref-public-documents" => |s, on| s.draft.public_documents = on,
        "pref-mcp-enabled" => |s, on| s.draft.mcp.enabled = on,
        "pref-feature-social" => |s, on| s.draft.feature_flags.social = on,
        "pref-feature-p2p-compute-use" => |s, on| s.draft.feature_flags.p2p_compute_use = on,
        "pref-feature-p2p-compute-provide" => {
            |s, on| s.draft.feature_flags.p2p_compute_provide = on
        }
        "pref-compute-here-too" => |s, on| s.draft.compute.here_too = on,
        _ => return,
    };
    // (The compute flags show what they ask for under them.)
    let rows_follow = name.as_str().starts_with("pref-feature-p2p-compute");
    commands.queue(move |w: &mut World| {
        edit(w, |s| change(s, on));
        if rows_follow {
            rebuild(w);
        }
    });
}

/// A heading folded or unfolded stays so as the page is made again.
fn on_group_toggled(
    ev: On<CollapsibleToggled>,
    q: Query<&Name>,
    mut dialogs: Query<&mut PrefsDialog>,
) {
    let Some(key) = q
        .get(ev.entity)
        .ok()
        .and_then(|n| n.as_str().strip_prefix("pref-group-"))
    else {
        return;
    };
    for mut s in &mut dialogs {
        if ev.open {
            s.folded.remove(key);
        } else {
            s.folded.insert(key.to_string());
        }
    }
}

/// P2P compute's status, as it changes, while the dialog shows it (a few times a second).
fn follow_compute_status(world: &mut World, mut last: Local<Option<web_time::Instant>>) {
    let now = web_time::Instant::now();
    if last.is_some_and(|at| now.duration_since(at) < std::time::Duration::from_millis(250)) {
        return;
    }
    *last = Some(now);
    let mut q = world.query::<(&Name, &Text)>();
    let Some(shown) = q
        .iter(world)
        .find(|(n, _)| n.as_str() == "pref-compute-status")
        .map(|(_, t)| t.0.clone())
    else {
        return;
    };
    let mut dialogs = world.query::<&PrefsDialog>();
    let Some(flags) = dialogs.iter(world).next().map(|s| s.draft.feature_flags) else {
        return;
    };
    let now = crate::compute::status(world, flags);
    if now != shown {
        let mut q = world.query::<(&Name, &mut Text)>();
        if let Some((_, mut t)) = q
            .iter_mut(world)
            .find(|(n, _)| n.as_str() == "pref-compute-status")
        {
            t.0 = now;
        }
    }
}

/// The texts typed: the search (the page follows), the seed peers, the MCP port (its endpoint
/// follows) and the rotation snap's fields.
fn follow_texts(
    fields: Query<(&Name, &EditableText), Changed<EditableText>>,
    numbers: Query<(&NumberFieldEdit, &EditableText), Changed<EditableText>>,
    names: Query<&Name>,
    dialogs: Query<&PrefsDialog>,
    mut labels: Query<(&Name, &mut Text)>,
    mut commands: Commands,
) {
    let Ok(s) = dialogs.single() else {
        return;
    };
    for (name, text) in &fields {
        let value = text.value().to_string();
        match name.as_str() {
            "pref-search-field" if value != s.query => {
                commands.queue(move |w: &mut World| {
                    edit(w, |s| s.query = value);
                    rebuild(w);
                });
            }
            "pref-public-seeds-field" if value != s.seeds => {
                commands.queue(move |w: &mut World| edit(w, |s| s.seeds = value));
            }
            "pref-mcp-port-field" if value != s.port => {
                if let Some(port) = parse_mcp_port(&value) {
                    let url = mcp_endpoint(port);
                    for (name, mut text) in &mut labels {
                        if name.as_str() == "pref-mcp-endpoint" && text.0 != url {
                            text.0 = url.clone();
                        }
                    }
                }
                commands.queue(move |w: &mut World| edit(w, |s| s.port = value));
            }
            "pref-mcp-allowed-field" if value != s.allowed => {
                commands.queue(move |w: &mut World| edit(w, |s| s.allowed = value));
            }
            "pref-compute-peers-field" if value != s.compute_peers => {
                commands.queue(move |w: &mut World| edit(w, |s| s.compute_peers = value));
            }
            "pref-compute-allowed-field" if value != s.compute_allowed => {
                commands.queue(move |w: &mut World| edit(w, |s| s.compute_allowed = value));
            }
            "pref-number-part-prefix-field" if value != s.numbering.parts.prefix => {
                commands.queue(move |w: &mut World| {
                    numbering_edit(w, |s| s.numbering.parts.prefix = value)
                });
            }
            "pref-number-part-suffix-field" if value != s.numbering.parts.suffix => {
                commands.queue(move |w: &mut World| {
                    numbering_edit(w, |s| s.numbering.parts.suffix = value)
                });
            }
            "pref-number-assembly-prefix-field" if value != s.numbering.assemblies.prefix => {
                commands.queue(move |w: &mut World| {
                    numbering_edit(w, |s| s.numbering.assemblies.prefix = value)
                });
            }
            "pref-number-assembly-suffix-field" if value != s.numbering.assemblies.suffix => {
                commands.queue(move |w: &mut World| {
                    numbering_edit(w, |s| s.numbering.assemblies.suffix = value)
                });
            }
            _ => {}
        }
    }
    for (edit_of, text) in &numbers {
        let value = text.value().to_string();
        match names.get(edit_of.0).map(Name::as_str) {
            Ok("pref-rotation-snap") if value != s.snap => {
                commands.queue(move |w: &mut World| edit(w, |s| s.snap = value));
            }
            Ok("pref-rotation-snap-tolerance") if value != s.tolerance => {
                commands.queue(move |w: &mut World| edit(w, |s| s.tolerance = value));
            }
            Ok("pref-number-digits") if value != s.digits => {
                commands.queue(move |w: &mut World| numbering_edit(w, |s| s.digits = value));
            }
            Ok("pref-number-next") if value != s.next => {
                commands.queue(move |w: &mut World| numbering_edit(w, |s| s.next = value));
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Apply, OK, Cancel

/// Apply: keeps the draft (saved), unless a field holds what it can't take, which shows its
/// section with the field in error. True when it was kept.
pub fn apply(world: &mut World) -> bool {
    let mut q = world.query::<(Entity, &PrefsDialog)>();
    let Some((dialog, s)) = q.iter(world).next().map(|(e, s)| (e, s.clone())) else {
        return false;
    };
    let snap = parse_rotation_snap(&s.snap);
    let tolerance = parse_rotation_snap(&s.tolerance).filter(|v| *v <= 90.0);
    if snap.is_none() || tolerance.is_none() {
        show_section(world, Section::Assembly);
        for (name, bad) in [
            ("pref-rotation-snap", snap.is_none()),
            ("pref-rotation-snap-tolerance", tolerance.is_none()),
        ] {
            let mut q = world.query::<(&Name, &mut NumberFieldState)>();
            if let Some((_, mut state)) = q.iter_mut(world).find(|(n, _)| n.as_str() == name) {
                state.error = bad;
            }
        }
        return false;
    }
    // The running number is the one in force now (a Generate since the dialog opened moved it).
    let in_force = world
        .get_resource::<crate::part_numbering::PartNumbering>()
        .map(|n| n.0.next)
        .unwrap_or(1);
    let digits = parse_digits(&s.digits);
    let next = parse_next(&s.next, s.kept_numbering.next);
    if digits.is_none() || next.is_none() {
        show_section(world, Section::Assembly);
        for (name, bad) in [
            ("pref-number-digits", digits.is_none()),
            ("pref-number-next", next.is_none()),
        ] {
            let mut q = world.query::<(&Name, &mut NumberFieldState)>();
            if let Some((_, mut state)) = q.iter_mut(world).find(|(n, _)| n.as_str() == name) {
                state.error = bad;
            }
        }
        return false;
    }
    let numbering = NumberingScheme {
        digits: digits.unwrap_or_default(),
        next: next.unwrap_or_default().max(in_force),
        ..s.numbering.clone()
    };
    crate::part_numbering::set(world, numbering.clone());
    let port = if cfg!(target_arch = "wasm32") {
        s.draft.mcp.port
    } else {
        match parse_mcp_port(&s.port) {
            Some(p) => p,
            None => {
                show_section(world, Section::Assistants);
                crate::linked::toast(
                    world,
                    tr_with("shell-mcp-port-invalid", &[("text", &s.port)]),
                );
                return false;
            }
        }
    };
    // The addresses let in: every one must be an address (a slip must not shut someone out, or
    // go unnoticed).
    let allowed = match IpList::parse(&s.allowed) {
        Ok(list) => list,
        // (Not asked for with another access: what was kept stays.)
        Err(_) if s.draft.mcp.access != McpAccess::Allowed => s.kept.mcp.allowed,
        Err(what) => {
            show_section(world, Section::Assistants);
            crate::linked::toast(
                world,
                tr_with("shell-mcp-allowed-invalid", &[("text", &what)]),
            );
            return false;
        }
    };
    // The cadrs IDs of P2P compute, the same way.
    // (Not asked for while its flag is off: what was kept stays.)
    let ids = |text: &str, used: bool, kept: PeerList| {
        let parsed = PeerList::parse(text).and_then(|list| {
            match list.iter().find(|id| !crate::compute::is_key(*id)) {
                Some(id) => Err(PeerListError::NotAnId(id.to_string())),
                None => Ok(list),
            }
        });
        match parsed {
            Ok(list) => Ok(list),
            Err(_) if !used => Ok(kept),
            Err(what) => Err(what),
        }
    };
    let lists = ids(
        &s.compute_peers,
        s.draft.feature_flags.p2p_compute_use,
        s.kept.compute.peers,
    )
    .and_then(|peers| {
        ids(
            &s.compute_allowed,
            s.draft.feature_flags.p2p_compute_provide,
            s.kept.compute.allowed,
        )
        .map(|allowed| (peers, allowed))
    });
    let (compute_peers, compute_allowed) = match lists {
        Ok(lists) => lists,
        Err(what) => {
            show_section(world, Section::FeatureFlags);
            let said = match what {
                PeerListError::NotAnId(text) => {
                    tr_with("preferences-compute-ids-invalid", &[("text", &text)])
                }
                PeerListError::TooMany => tr("preferences-compute-ids-too-many"),
            };
            crate::linked::toast(world, said);
            return false;
        }
    };
    let mut draft = s.draft;
    draft.compute.peers = compute_peers;
    draft.compute.allowed = compute_allowed;
    draft.mcp.allowed = allowed;
    draft.rotation_snap_degrees = snap.unwrap_or_default();
    draft.rotation_snap_tolerance_degrees = tolerance.unwrap_or_default();
    draft.mcp.port = port;
    let now = world.resource::<LocalPreferences>().0;
    set_in_force(world, now, kept_all(now, &draft));
    save(world);
    let seeds = crate::collab::public::Seeds::parse(&s.seeds);
    if world.get_resource::<crate::collab::public::Seeds>() != Some(&seeds) {
        if let Some(store) = world.get_resource::<DocumentStore>()
            && let Err(e) = seeds.save(store.0.root())
        {
            warn!("cannot keep the seed peers: {e}");
        }
        world.insert_resource(seeds);
    }
    if let Some(mut s) = world.get_mut::<PrefsDialog>(dialog) {
        s.draft = draft;
        s.kept = draft;
        s.kept_seeds = s.seeds.clone();
        s.port = port.to_string();
        s.allowed = allowed.text();
        s.compute_peers = compute_peers.text();
        s.compute_allowed = compute_allowed.text();
        s.snap = degrees(draft.rotation_snap_degrees);
        s.tolerance = degrees(draft.rotation_snap_tolerance_degrees);
        s.digits = numbering.digits.to_string();
        s.next = numbering.next.to_string();
        s.kept_numbering = numbering.clone();
        s.numbering = numbering;
    }
    sync_apply(world, dialog);
    true
}

/// OK: Apply, then close.
pub fn ok(world: &mut World) {
    if !apply(world) {
        return;
    }
    let mut q = world.query_filtered::<Entity, With<PrefsDialog>>();
    if let Some(dialog) = q.iter(world).next() {
        world.trigger(DialogClose { entity: dialog });
    }
}

fn show_section(world: &mut World, section: Section) {
    edit(world, |s| {
        s.section = section;
        s.query.clear();
    });
    cadrs_ui::input::set_field_text(world, "pref-search-field", "");
    rebuild(world);
}

/// Closing (Cancel, ✕, Escape, or OK after Apply): what was kept is put back in force.
fn on_close(ev: On<DialogClose>, q: Query<&PrefsDialog>, mut commands: Commands) {
    let Ok(s) = q.get(ev.entity) else {
        return;
    };
    let kept = s.kept;
    commands.queue(move |w: &mut World| {
        let now = w.resource::<LocalPreferences>().0;
        set_in_force(w, now, kept_all(now, &kept));
    });
}

/// A number field (the rotation snap's, the part numbering's) shows what was typed, in error
/// when it can't be kept.
fn on_snap_commit(
    ev: On<NumberFieldCommit>,
    mut fields: Query<(&Name, &mut NumberFieldState)>,
    dialog: Query<&PrefsDialog>,
) {
    let Ok((name, mut state)) = fields.get_mut(ev.entity) else {
        return;
    };
    let error = match name.as_str() {
        "pref-rotation-snap" => parse_rotation_snap(&ev.text).is_none(),
        "pref-rotation-snap-tolerance" => parse_rotation_snap(&ev.text)
            .filter(|v| *v <= 90.0)
            .is_none(),
        "pref-number-digits" => parse_digits(&ev.text).is_none(),
        "pref-number-next" => {
            let at_least = dialog.single().map(|s| s.kept_numbering.next).unwrap_or(1);
            parse_next(&ev.text, at_least).is_none()
        }
        _ => return,
    };
    state.text = ev.text.clone();
    state.error = error;
}

/// A part numbering field changed: the draft, and the example under the fields.
fn numbering_edit(world: &mut World, f: impl FnOnce(&mut PrefsDialog)) {
    edit(world, f);
    let mut q = world.query::<&PrefsDialog>();
    let Some(example) = q.iter(world).next().map(PrefsDialog::numbering_example) else {
        return;
    };
    let mut labels = world.query::<(&Name, &mut Text)>();
    for (name, mut text) in labels.iter_mut(world) {
        if name.as_str() == "pref-number-example" && text.0 != example {
            text.0 = example.clone();
        }
    }
}

/// The digits a part number is padded to: 0 to [`MAX_DIGITS`].
pub(crate) fn parse_digits(text: &str) -> Option<u8> {
    text.trim().parse().ok().filter(|d| *d <= MAX_DIGITS)
}

/// The next running number: a whole number, not below `at_least` (the one already reached), so
/// no number is given twice.
pub(crate) fn parse_next(text: &str, at_least: u64) -> Option<u64> {
    text.trim().parse().ok().filter(|n| *n >= at_least.max(1))
}

pub(crate) fn parse_rotation_snap(text: &str) -> Option<f64> {
    let value: f64 = text
        .trim()
        .trim_end_matches("deg")
        .trim_end_matches('°')
        .trim()
        .parse()
        .ok()?;
    (value.is_finite() && (0.0..=180.0).contains(&value)).then_some(value)
}

/// The documentation's preferences page ([`crate::docs_reference`]): every section of the
/// desktop app's dialog with its settings, their choices and what a new user starts with, and a
/// table of each mouse preset's gestures.
#[cfg(test)]
pub(crate) fn reference_markdown() -> String {
    use crate::docs_reference::{GENERATED, escape};
    let dialog = PrefsDialog::new(
        Preferences::default(),
        String::new(),
        NumberingScheme::default(),
    );
    let facts = Facts {
        cadrs_id: None,
        compute_status: String::new(),
    };
    let gesture_rows: Vec<&str> = ACTIONS.iter().map(|(_, name, _)| *name).collect();
    let mut out = String::from(GENERATED);
    out.push_str(
        "# Preferences\n\n\
         The app menu's **Preferences…** opens them. The search box at the top finds a setting \
         in any section, and **Restore Defaults** puts back the defaults of the section shown. \
         Preferences belong to your computer, not to a document. The browser version has no AI \
         assistants section, and no vertical sync or profiling settings.\n",
    );
    for section in Section::ALL.into_iter().filter(|s| s.offered()) {
        out.push_str(&format!(
            "\n## {}\n\n{}\n",
            escape(&section.title()),
            escape(&section.about())
        ));
        for group in groups(section, &dialog, &facts) {
            out.push_str(&format!("\n### {}\n\n", escape(&tr(group.key))));
            let mut gestures = false;
            for row in group.rows {
                if gesture_rows.contains(&row.name) {
                    gestures = true;
                    continue;
                }
                let label = escape(&row.label);
                let line = match &row.control {
                    Control::Select(options, at) => {
                        let names: Vec<_> = options.iter().map(|(o, _)| escape(o)).collect();
                        format!(
                            "- **{label}:** {}. Default: {}.",
                            names.join(" · "),
                            names[*at]
                        )
                    }
                    Control::Segmented(options, at) => {
                        let names: Vec<_> = options.iter().map(|o| escape(o)).collect();
                        format!(
                            "- **{label}:** {}. Default: {}.",
                            names.join(" · "),
                            names[*at]
                        )
                    }
                    Control::Switch(what, on) => format!(
                        "- **{label}:** {}, {} by default.",
                        escape(what),
                        if *on { "on" } else { "off" }
                    ),
                    Control::Number(value) => {
                        format!("- **{label}:** default {}.", escape(value))
                    }
                    Control::Custom(_) => format!("- **{label}**"),
                };
                out.push_str(&line);
                out.push('\n');
                if let Some(note) = &row.note {
                    for l in note.lines().filter(|l| !l.trim().is_empty()) {
                        out.push_str(&format!("\n  {}\n", escape(l.trim())));
                    }
                }
            }
            if gestures {
                out.push_str(&format!(
                    "\nWhat each choice of {} does with the mouse:\n\n| |",
                    escape(&tr("preferences-mouse-controls"))
                ));
                for preset in MousePreset::ALL {
                    out.push_str(&format!(" {} |", escape(preset.label())));
                }
                out.push_str("\n| --- |");
                out.push_str(&" --- |".repeat(MousePreset::ALL.len()));
                out.push('\n');
                for (action, _, label) in ACTIONS {
                    out.push_str(&format!("| {} |", escape(&tr(label))));
                    for preset in MousePreset::ALL {
                        out.push_str(&format!(" {} |", escape(&gesture_text(preset, action))));
                    }
                    out.push('\n');
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_ui::SwitchState;

    fn world() -> World {
        let mut world = World::new();
        world.init_resource::<LocalPreferences>();
        world.init_resource::<Theme>();
        world.insert_resource(State::new(AppState::Document));
        world.add_observer(on_close);
        world
    }

    /// Cancel (as ✕ and Escape): the dialog closes.
    fn cancel(world: &mut World) {
        let e = world
            .query_filtered::<Entity, With<PrefsDialog>>()
            .single(world)
            .unwrap();
        world.trigger(DialogClose { entity: e });
        world.flush();
        world.entity_mut(e).despawn();
    }

    fn named<C: Component>(world: &mut World, name: &str) -> Option<Entity> {
        let mut q = world.query_filtered::<(Entity, &Name), With<C>>();
        q.iter(world)
            .find(|(_, n)| n.as_str() == name)
            .map(|(e, _)| e)
    }

    fn dialog(world: &mut World) -> PrefsDialog {
        let mut q = world.query::<&PrefsDialog>();
        q.iter(world).next().unwrap().clone()
    }

    fn show(world: &mut World, section: Section) {
        edit(world, |s| s.section = section);
        rebuild(world);
    }

    /// The dialog opens on Interface with its settings; the other sections' come with theirs.
    #[test]
    fn the_sections_show_their_settings() {
        let mut world = world();
        open_preferences(&mut world);
        // Once.
        open_preferences(&mut world);
        assert_eq!(
            world
                .query_filtered::<(), With<PrefsDialog>>()
                .iter(&world)
                .count(),
            1
        );
        for name in [
            "pref-ui-scale",
            "pref-grid",
            "pref-origin",
            "pref-frame-stats",
        ] {
            assert!(named::<SelectState>(&mut world, name).is_some(), "{name}");
        }
        assert!(named::<SelectState>(&mut world, "pref-mouse-preset").is_none());
        show(&mut world, Section::Navigation);
        assert!(named::<SelectState>(&mut world, "pref-mouse-preset").is_some());
        assert!(named::<SelectState>(&mut world, "pref-grid").is_none());
        show(&mut world, Section::Assembly);
        let mut fields = world.query::<(&Name, &NumberFieldState)>();
        let (_, snap) = fields
            .iter(&world)
            .find(|(name, _)| name.as_str() == "pref-rotation-snap")
            .unwrap();
        assert_eq!(snap.text, "45 deg");
        let mut texts = world.query::<(&Name, &Text)>();
        let (_, hint) = texts
            .iter(&world)
            .find(|(name, _)| name.as_str() == "pref-rotation-snap-tolerance-note")
            .unwrap();
        assert!(hint.0.contains("Shift"));
    }

    /// What can be seen is previewed as it is chosen; Cancel puts it back, Apply keeps it.
    #[test]
    fn preview_cancel_and_apply() {
        let mut world = world();
        open_preferences(&mut world);
        edit(&mut world, |s| {
            s.draft.grid = GridStyle::Off;
            s.draft.language = Language::German;
        });
        let now = world.resource::<LocalPreferences>().0;
        assert_eq!(now.grid, GridStyle::Off, "previewed");
        assert_eq!(now.language, Language::English, "not until Apply");
        assert!(dialog(&mut world).dirty());
        cancel(&mut world);
        assert_eq!(
            world.resource::<LocalPreferences>().0.grid,
            GridStyle::Lines
        );

        open_preferences(&mut world);
        edit(&mut world, |s| s.draft.frame_stats = FrameStatsMode::Fps);
        assert!(apply(&mut world));
        assert!(!dialog(&mut world).dirty());
        cancel(&mut world);
        assert_eq!(
            world.resource::<LocalPreferences>().0.frame_stats,
            FrameStatsMode::Fps
        );
    }

    /// #377: the navigation gizmo's style and the icons' are previewed as they are chosen, put
    /// back by Cancel, kept by Apply and reset by Restore Defaults.
    #[test]
    fn the_gizmo_and_icon_styles_are_previewed_and_kept() {
        let mut world = world();
        let now = |world: &World| {
            let p = world.resource::<LocalPreferences>().0;
            (p.gizmo, p.icons)
        };
        open_preferences(&mut world);
        edit(&mut world, |s| {
            s.draft.gizmo = GizmoStyle::WireCube;
            s.draft.icons = IconStyle::Mono;
        });
        assert_eq!(now(&world), (GizmoStyle::WireCube, IconStyle::Mono));
        assert!(dialog(&mut world).dirty());
        cancel(&mut world);
        assert_eq!(now(&world), (GizmoStyle::SphereXyz, IconStyle::Coloured));

        open_preferences(&mut world);
        edit(&mut world, |s| {
            s.draft.gizmo = GizmoStyle::Onshape;
            s.draft.icons = IconStyle::Mono;
        });
        assert!(apply(&mut world));
        cancel(&mut world);
        assert_eq!(now(&world), (GizmoStyle::Onshape, IconStyle::Mono));

        open_preferences(&mut world);
        edit(&mut world, PrefsDialog::restore_section);
        assert!(apply(&mut world));
        assert_eq!(now(&world), (GizmoStyle::SphereXyz, IconStyle::Coloured));
    }

    /// Navigation › Touchpad (issues #230, #305): the swipe's action and the scrolling device
    /// are rows of the page, found by a search for "trackpad", previewed while the dialog is
    /// open, kept at Apply and put back by Restore Defaults there.
    #[test]
    fn the_touchpad_settings_are_previewed_kept_and_restored() {
        let mut world = world();
        let now = |world: &World| {
            let p = world.resource::<LocalPreferences>().0;
            (p.touchpad_swipe, p.scroll_device)
        };
        let defaults = (TouchpadSwipe::Rotate, ScrollDevice::Automatic);
        open_preferences(&mut world);
        show(&mut world, Section::Navigation);
        assert!(named::<SelectState>(&mut world, "pref-touchpad-swipe").is_some());
        assert!(named::<SelectState>(&mut world, "pref-scroll-device").is_some());
        // What a touch screen's fingers do is there to read.
        for row in ["pref-touch-one", "pref-touch-two", "pref-touch-hold"] {
            assert!(named::<Node>(&mut world, row).is_some(), "{row}");
        }
        show(&mut world, Section::Interface);
        assert!(named::<SelectState>(&mut world, "pref-touchpad-swipe").is_none());
        edit(&mut world, |s| s.query = "trackpad".into());
        rebuild(&mut world);
        assert!(named::<SelectState>(&mut world, "pref-touchpad-swipe").is_some());
        assert!(named::<SelectState>(&mut world, "pref-scroll-device").is_some());
        assert!(named::<SelectState>(&mut world, "pref-grid").is_none());
        edit(&mut world, |s| s.query.clear());

        edit(&mut world, |s| {
            s.draft.touchpad_swipe = TouchpadSwipe::Pan;
            s.draft.scroll_device = ScrollDevice::Touchpad;
        });
        assert_eq!(now(&world), (TouchpadSwipe::Pan, ScrollDevice::Touchpad));
        assert!(dialog(&mut world).dirty());
        cancel(&mut world);
        assert_eq!(now(&world), defaults);

        open_preferences(&mut world);
        edit(&mut world, |s| {
            s.draft.touchpad_swipe = TouchpadSwipe::Zoom;
            s.draft.scroll_device = ScrollDevice::Wheel;
        });
        assert!(apply(&mut world));
        cancel(&mut world);
        assert_eq!(now(&world), (TouchpadSwipe::Zoom, ScrollDevice::Wheel));

        // Restore Defaults on another page leaves them; on Navigation it puts them back.
        open_preferences(&mut world);
        edit(&mut world, PrefsDialog::restore_section);
        assert!(apply(&mut world));
        assert_eq!(now(&world), (TouchpadSwipe::Zoom, ScrollDevice::Wheel));
        edit(&mut world, |s| {
            s.section = Section::Navigation;
            s.restore_section();
        });
        assert!(apply(&mut world));
        assert_eq!(now(&world), defaults);
    }

    /// The MCP server's access: this computer only unless chosen otherwise; the addresses
    /// typed are kept at Apply, and a text that is no address keeps Apply from going through.
    #[test]
    fn the_mcp_access_and_its_addresses_are_kept_at_apply() {
        let mut world = world();
        let mcp = |world: &World| world.resource::<LocalPreferences>().0.mcp;
        assert_eq!(mcp(&world).access, McpAccess::Local);
        open_preferences(&mut world);
        edit(&mut world, |s| {
            s.draft.mcp.access = McpAccess::Allowed;
            s.allowed = "192.168.1.20, nope".into();
        });
        assert!(dialog(&mut world).dirty());
        assert!(!apply(&mut world), "not an address");
        assert_eq!(mcp(&world).access, McpAccess::Local);
        edit(&mut world, |s| s.allowed = "192.168.1.20 10.0.0.5".into());
        assert!(apply(&mut world));
        assert_eq!(mcp(&world).access, McpAccess::Allowed);
        assert_eq!(mcp(&world).allowed.text(), "192.168.1.20, 10.0.0.5");
        assert!(!dialog(&mut world).dirty());
        // Restore Defaults puts it back to this computer only, with no addresses.
        edit(&mut world, |s| {
            s.section = Section::Assistants;
            s.restore_section();
        });
        assert!(apply(&mut world));
        assert_eq!(mcp(&world).access, McpAccess::Local);
        assert_eq!(mcp(&world).allowed, IpList::default());
    }

    /// Restore Defaults resets the section shown, not the others.
    #[test]
    fn restore_defaults_resets_the_section() {
        let mut world = world();
        world.resource_mut::<LocalPreferences>().0.grid = GridStyle::Off;
        world.resource_mut::<LocalPreferences>().0.mouse = MousePreset::Creo;
        open_preferences(&mut world);
        edit(&mut world, PrefsDialog::restore_section);
        let s = dialog(&mut world);
        assert_eq!(s.draft.grid, GridStyle::Lines);
        assert_eq!(s.draft.mouse, MousePreset::Creo);
    }

    /// The search lists the settings that match from every section.
    #[test]
    fn search_finds_settings_in_every_section() {
        let mut world = world();
        open_preferences(&mut world);
        edit(&mut world, |s| s.query = "snap".into());
        rebuild(&mut world);
        assert!(named::<NumberFieldState>(&mut world, "pref-rotation-snap").is_some());
        assert!(named::<SelectState>(&mut world, "pref-grid").is_none());
        edit(&mut world, |s| s.query = "zzz".into());
        rebuild(&mut world);
        let mut texts = world.query::<&Name>();
        assert!(texts.iter(&world).any(|n| n.as_str() == "pref-no-match"));
    }

    /// Rotation snap fields are validated before anything is kept.
    #[test]
    fn rotation_snap_is_validated_before_saving() {
        assert_eq!(parse_rotation_snap("22.5 deg"), Some(22.5));
        assert_eq!(parse_rotation_snap("0°"), Some(0.0));
        assert_eq!(parse_rotation_snap("180"), Some(180.0));
        for text in ["-1", "181", "NaN", "inf", "", "abc"] {
            assert_eq!(parse_rotation_snap(text), None);
        }
        let mut world = world();
        open_preferences(&mut world);
        edit(&mut world, |s| {
            s.snap = "22.5".into();
            s.tolerance = "15".into();
        });
        assert!(apply(&mut world));
        let p = world.resource::<LocalPreferences>().0;
        assert_eq!(p.rotation_snap_degrees(), 22.5);
        assert_eq!(p.rotation_snap_tolerance_degrees(), 15.0);
        edit(&mut world, |s| {
            s.snap = "60".into();
            s.tolerance = "91".into();
        });
        assert!(!apply(&mut world));
        let p = world.resource::<LocalPreferences>().0;
        assert_eq!(p.rotation_snap_degrees(), 22.5, "nothing kept");
        assert_eq!(dialog(&mut world).section, Section::Assembly);
        let e = named::<NumberFieldState>(&mut world, "pref-rotation-snap-tolerance").unwrap();
        assert!(world.get::<NumberFieldState>(e).unwrap().error);
    }

    /// #495: the part numbering is set in the Assembly section, kept at Apply, shown by its
    /// example, and its running number can be raised but never lowered.
    #[test]
    fn part_numbering_is_set_and_never_goes_back() {
        assert_eq!(parse_digits("12"), Some(12));
        assert_eq!(parse_digits("13"), None);
        assert_eq!(parse_next("5", 7), None);
        assert_eq!(parse_next("7", 7), Some(7));
        assert_eq!(parse_next("0", 0), None);
        let mut world = world();
        world.init_resource::<crate::part_numbering::PartNumbering>();
        crate::part_numbering::given_up_to(&mut world, 40);
        open_preferences(&mut world);
        show(&mut world, Section::Assembly);
        for name in [
            "pref-number-part-prefix",
            "pref-number-assembly-suffix",
            "pref-number-digits",
            "pref-number-next",
            "pref-number-example",
        ] {
            assert!(named::<Name>(&mut world, name).is_some(), "{name}");
        }
        assert_eq!(dialog(&mut world).next, "40");
        numbering_edit(&mut world, |s| {
            s.numbering.parts.prefix = "P".into();
            s.numbering.assemblies.prefix = "ASM-".into();
            s.numbering.assemblies.suffix = "-A".into();
            s.digits = "4".into();
            s.next = "1000".into();
        });
        let e = named::<Text>(&mut world, "pref-number-example").unwrap();
        assert_eq!(
            world.get::<Text>(e).unwrap().0,
            tr_with(
                "preferences-part-numbers-example",
                &[("part", "P1000"), ("assembly", "ASM-1000-A")]
            )
        );
        assert!(apply(&mut world));
        let n = world
            .resource::<crate::part_numbering::PartNumbering>()
            .0
            .clone();
        assert_eq!(n.format(NumberKind::Part, n.next), "P1000");
        assert_eq!(n.format(NumberKind::Assembly, n.next), "ASM-1000-A");
        // Lower again: not kept.
        numbering_edit(&mut world, |s| s.next = "999".into());
        assert!(!apply(&mut world));
        assert_eq!(
            world
                .resource::<crate::part_numbering::PartNumbering>()
                .0
                .next,
            1000
        );
        let e = named::<NumberFieldState>(&mut world, "pref-number-next").unwrap();
        assert!(world.get::<NumberFieldState>(e).unwrap().error);
        // Restore Defaults puts back the format, not the running number.
        numbering_edit(&mut world, |s| {
            s.next = "1000".into();
            s.restore_section();
        });
        assert!(apply(&mut world));
        let n = world
            .resource::<crate::part_numbering::PartNumbering>()
            .0
            .clone();
        assert_eq!(n.format(NumberKind::Part, n.next), "PRT-001000");
    }

    /// Feature flags: off by default, said to be experimental, and on only from Apply.
    #[test]
    fn a_feature_flag_is_off_until_turned_on_and_applied() {
        let mut world = world();
        open_preferences(&mut world);
        show(&mut world, Section::FeatureFlags);
        let e = named::<SwitchState>(&mut world, "pref-feature-social").unwrap();
        assert!(!world.get::<SwitchState>(e).unwrap().on);
        let mut texts = world.query::<&Text>();
        assert!(texts.iter(&world).any(|t| t.0 == "Experimental"));
        edit(&mut world, |s| s.draft.feature_flags.social = true);
        assert!(!crate::feature_flags::social(&world), "not until Apply");
        assert!(apply(&mut world));
        assert!(crate::feature_flags::social(&world));
        edit(&mut world, |s| s.restore_section());
        assert!(apply(&mut world));
        assert!(!crate::feature_flags::social(&world));
    }

    /// Vertical sync: the switch shows it, and a change is previewed.
    #[test]
    fn vsync_switch_follows_and_previews() {
        let mut world = world();
        open_preferences(&mut world);
        let e = named::<SwitchState>(&mut world, "pref-vsync").unwrap();
        assert!(world.get::<SwitchState>(e).unwrap().on);
        edit(&mut world, |s| s.draft.vsync = false);
        assert!(!world.resource::<LocalPreferences>().0.vsync);
    }

    #[test]
    fn gesture_rows_read_like_the_table() {
        assert_eq!(
            gesture_text(MousePreset::Onshape, ViewAction::Rotate),
            "Right drag"
        );
        assert_eq!(
            gesture_text(MousePreset::Onshape, ViewAction::RotateTurntable),
            "Alt+Right drag"
        );
        assert_eq!(
            gesture_text(MousePreset::SolidWorks, ViewAction::RotateTurntable),
            "—"
        );
        assert_eq!(
            gesture_text(MousePreset::Onshape, ViewAction::Pan),
            "Middle drag, Ctrl+Right drag"
        );
        assert_eq!(
            gesture_text(MousePreset::SolidWorks, ViewAction::Zoom),
            "Scroll wheel, Shift+Middle drag"
        );
    }
}
