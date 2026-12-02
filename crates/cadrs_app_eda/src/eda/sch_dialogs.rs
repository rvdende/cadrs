//! The Schematic view's dialogs (GS7, GS9–GS12): the label's name, a symbol's fields (E),
//! footprint assignment, ERC, BOM.
//!
//! Names: `eda-label-dialog` (`eda-label-text`, `eda-label-ok`), `eda-props-dialog`
//! (`eda-props-<field>`, `eda-props-footprint-choose`: the footprint browser, `eda-props-ok`),
//! `eda-wire-dialog` (`eda-wire-default`, `eda-wire-swatch-<n>`, `eda-wire-hex`, `eda-wire-only`,
//! `eda-wire-ok`), `eda-assign-dialog`
//! (`eda-assign-sym-<ref>` rows, `eda-assign-fp-<slug>` candidates, the `eda-assign-by-symbol`,
//! `eda-assign-by-pins` checkboxes, `eda-assign-filter`, `eda-assign-ok`), `eda-erc-dialog`
//! (`eda-erc-run`, `eda-erc-list`, `eda-erc-summary`), `eda-bom-dialog` (`eda-bom-preview`,
//! `eda-bom-export`).

use bevy::prelude::*;
use bevy::text::FontWeight;
use bevy::ui_widgets::{Activate, observe};
use cadrs_eda::assign::{Filters, candidates};
use cadrs_eda::sch_edit as se;
use cadrs_eda::symbol::fields;
use cadrs_ui::checkbox::CheckboxState;
use cadrs_ui::i18n::{Translated, tr, tr_with};
use cadrs_ui::prelude::*;
use cadrs_ui::{Checkbox, Dialog};
use uuid::Uuid;

use super::schematic_tools::{Tool, set_tool};
use super::ui;
use cadrs_app::AppState;

#[derive(Component)]
pub struct EdaDialog;

fn close_all(w: &mut World) {
    let mut q = w.query_filtered::<Entity, With<EdaDialog>>();
    let es: Vec<Entity> = q.iter(w).collect();
    for e in es {
        w.entity_mut(e).despawn();
    }
}

/// A labelled row: the label (a catalog key, or a symbol field's name, shown as it is), then
/// `f` spawns the field.
fn row(p: &mut ChildSpawner, t: &Theme, label: &'static str, f: impl FnOnce(&mut ChildSpawner)) {
    p.spawn(Node {
        align_items: AlignItems::Center,
        column_gap: Val::Px(10.0),
        height: Val::Px(34.0),
        ..default()
    })
    .with_children(|r| {
        r.spawn((
            t.text(
                tr(label),
                t.font_base,
                FontWeight::MEDIUM,
                t.muted_foreground,
            ),
            Translated(label),
            Node {
                width: Val::Px(110.0),
                ..default()
            },
        ));
        f(r);
    });
}

fn text_row(p: &mut ChildSpawner, t: &Theme, label: &'static str, name: &'static str, value: &str) {
    let value = value.to_string();
    row(p, t, label, |r| {
        r.spawn(
            TextInput::new(name)
                .value(value)
                .width(Val::Px(300.0))
                .height(28.0)
                .build(t),
        );
    });
}

/// OK / Cancel; OK runs `ok`.
fn ok_cancel(f: &mut ChildSpawner, t: &Theme, ok_name: &'static str, ok: fn(&mut World)) {
    f.spawn((
        cadrs_ui::Button::new(ok_name)
            .label(tr("common-ok"))
            .primary()
            .build(t),
        observe(move |_: On<Activate>, mut commands: Commands| {
            commands.queue(ok);
        }),
    ));
    f.spawn((
        cadrs_ui::Button::new(format!("{ok_name}-cancel"))
            .label(tr("common-cancel"))
            .build(t),
        observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(close_all);
        }),
    ));
}

fn spawn_dialog(w: &mut World, d: Dialog) {
    let theme = w.resource::<Theme>().clone();
    w.spawn((
        d.build(&theme),
        EdaDialog,
        DespawnOnExit(AppState::Document),
    ));
}

// ---------------------------------------------------------------------------------------------
// Label

pub fn open_label(w: &mut World) {
    let t = w.resource::<Theme>().clone();
    let tf = t.clone();
    spawn_dialog(
        w,
        Dialog::new("eda-label-dialog")
            .title(tr("pcb-net-label"))
            .width(440.0)
            .body(move |b| text_row(b, &t, "pcb-sch-label", "eda-label-text", ""))
            .footer(move |f| ok_cancel(f, &tf, "eda-label-ok", accept_label)),
    );
}

fn accept_label(w: &mut World) {
    let text = ui::text_value(w, "eda-label-text").trim().to_string();
    close_all(w);
    if !text.is_empty() {
        set_tool(w, Tool::Label(text));
    }
}

/// Ctrl+L: a global label's name (it joins every sheet's net of that name).
pub fn open_global_label(w: &mut World) {
    let t = w.resource::<Theme>().clone();
    let tf = t.clone();
    spawn_dialog(
        w,
        Dialog::new("eda-glabel-dialog")
            .title(tr("pcb-global-label"))
            .width(440.0)
            .body(move |b| text_row(b, &t, "pcb-sch-label", "eda-glabel-text", ""))
            .footer(move |f| ok_cancel(f, &tf, "eda-glabel-ok", accept_global_label)),
    );
}

fn accept_global_label(w: &mut World) {
    let text = ui::text_value(w, "eda-glabel-text").trim().to_string();
    close_all(w);
    if !text.is_empty() {
        set_tool(w, Tool::GlobalLabel(text));
    }
}

/// T: a text note's words.
pub fn open_text(w: &mut World) {
    let t = w.resource::<Theme>().clone();
    let tf = t.clone();
    spawn_dialog(
        w,
        Dialog::new("eda-text-dialog")
            .title(tr("common-text"))
            .width(440.0)
            .body(move |b| text_row(b, &t, "common-text", "eda-text-text", ""))
            .footer(move |f| ok_cancel(f, &tf, "eda-text-ok", accept_text)),
    );
}

fn accept_text(w: &mut World) {
    let text = ui::text_value(w, "eda-text-text").trim().to_string();
    close_all(w);
    if !text.is_empty() {
        set_tool(w, Tool::Text(text));
    }
}

/// Ctrl+F: a symbol by its reference or value; found, it is selected and centred.
pub fn open_find(w: &mut World) {
    let t = w.resource::<Theme>().clone();
    let tf = t.clone();
    spawn_dialog(
        w,
        Dialog::new("eda-find-dialog")
            .title(tr("pcb-find"))
            .width(440.0)
            .body(move |b| text_row(b, &t, "pcb-find-reference-or-value", "eda-find-text", ""))
            .footer(move |f| ok_cancel(f, &tf, "eda-find-ok", accept_find)),
    );
}

fn accept_find(w: &mut World) {
    let text = ui::text_value(w, "eda-find-text").trim().to_lowercase();
    close_all(w);
    let Some((_, _, d)) = ui::current(w) else {
        return;
    };
    let sh = &d.schematic.sheets[0];
    let hit = sh
        .symbols
        .iter()
        .find(|s| s.reference().to_lowercase() == text)
        .or_else(|| {
            sh.symbols
                .iter()
                .find(|s| s.value().to_lowercase().contains(&text))
        })
        .map(|s| (s.id, s.placement.at));
    match hit {
        Some((id, at)) => {
            w.resource_mut::<super::schematic_tools::SchState>()
                .selection = vec![se::SchItem::Symbol(id)];
            let key = w.resource::<super::Eda2d>().0;
            if let Some(k) = key
                && let Some(v) = w.resource_mut::<super::EdaUi>().views.get_mut(&k)
            {
                v.0.center = [at.x as f64, at.y as f64];
                v.1 = false;
            }
        }
        None => ui::toast(w, &tr_with("pcb-find-nothing", &[("text", &text)])),
    }
}
// ---------------------------------------------------------------------------------------------
// Symbol properties (E)

#[derive(Resource, Default)]
struct PropsTarget(Option<Uuid>);

const PROP_FIELDS: [(&str, &str); 4] = [
    (fields::REFERENCE, "eda-props-reference"),
    (fields::VALUE, "eda-props-value"),
    (fields::FOOTPRINT, "eda-props-footprint"),
    (fields::DATASHEET, "eda-props-datasheet"),
];

pub fn open_properties(w: &mut World, symbol: Uuid) {
    let Some((_, _, d)) = ui::current(w) else {
        return;
    };
    let Some(s) = d
        .schematic
        .sheets
        .iter()
        .flat_map(|x| &x.symbols)
        .find(|x| x.id == symbol)
        .cloned()
    else {
        return;
    };
    // The footprint browser narrows to the symbol's footprint filters (C_* for a capacitor).
    let globs = d
        .schematic
        .symbol(&s.symbol)
        .map(|def| def.footprint_filters.clone())
        .unwrap_or_default();
    w.insert_resource(PropsTarget(Some(symbol)));
    let t = w.resource::<Theme>().clone();
    let tf = t.clone();
    let title = tr_with("pcb-sym-props-of", &[("reference", s.reference())]);
    spawn_dialog(
        w,
        Dialog::new("eda-props-dialog")
            .title(title)
            .width(520.0)
            .body(move |b| {
                for (name, field) in PROP_FIELDS {
                    let value = s.field(name).map_or("", |f| f.value()).to_string();
                    if name != fields::FOOTPRINT {
                        text_row(b, &t, name, field, &value);
                        continue;
                    }
                    let globs = globs.clone();
                    row(b, &t, name, |r| {
                        r.spawn(
                            TextInput::new(field)
                                .value(value)
                                .placeholder(tr("pcb-props-footprint-none"))
                                .width(Val::Px(250.0))
                                .height(28.0)
                                .build(&t),
                        );
                        r.spawn((
                            cadrs_ui::Button::new("eda-props-footprint-choose")
                                .label(tr("pcb-choose-ellipsis"))
                                .build(&t),
                            observe(move |_: On<Activate>, mut commands: Commands| {
                                let globs = globs.clone();
                                commands.queue(move |w: &mut World| {
                                    super::browser::open(
                                        w,
                                        super::browser::Kind::Footprints { globs },
                                        super::browser::Purpose::PropsFootprint,
                                    )
                                });
                            }),
                        ));
                    });
                }
            })
            .footer(move |f| ok_cancel(f, &tf, "eda-props-ok", accept_properties)),
    );
}

fn accept_properties(w: &mut World) {
    let Some(id) = w.get_resource::<PropsTarget>().and_then(|t| t.0) else {
        return;
    };
    let values: Vec<(&str, String)> = PROP_FIELDS
        .iter()
        .map(|(n, f)| (*n, ui::text_value(w, f)))
        .collect();
    close_all(w);
    ui::commit(w, "Edit symbol properties", |d| {
        for (name, v) in &values {
            let cur = d
                .schematic
                .sheets
                .iter()
                .flat_map(|s| &s.symbols)
                .find(|s| s.id == id)
                .and_then(|s| s.field(name))
                .map(|f| f.value().to_string());
            if cur.as_deref() != Some(v.as_str()) && !(cur.is_none() && v.is_empty()) {
                se::set_field(&mut d.schematic, id, name, v);
            }
        }
        Ok(())
    });
}

// ---------------------------------------------------------------------------------------------
// Wire colour (E or double-click on a wire)

/// The wire being coloured and the colour picked so far (`None`: the default).
#[derive(Resource, Clone)]
struct WireTarget {
    wire: Uuid,
    color: Option<cadrs_eda::graphics::Color>,
}

/// The wire dialog: its colour in the same editor as Edit appearance (the preset swatches, the
/// document's custom colours, the mixer, Hex and RGB; Default is the theme's wire colour), for
/// its whole run of connected wires unless "Only this wire".
pub fn open_wire(w: &mut World, wire: Uuid) {
    let Some((_, _, d)) = ui::current(w) else {
        return;
    };
    let Some(cur) = d.schematic.sheets[0]
        .wires
        .iter()
        .find(|x| x.id == wire)
        .map(|x| x.stroke.color)
    else {
        return;
    };
    let run = se::connected_wires(&d.schematic, 0, wire).len();
    let custom: Vec<[u8; 3]> = w
        .get_resource::<cadrs_app::ActiveDocument>()
        .map(|d| d.doc.custom_colors.iter().map(|c| c.rgb).collect())
        .unwrap_or_default();
    w.insert_resource(WireTarget { wire, color: cur });
    let shown = cur.map_or(theme_wire(), |c| [c.r, c.g, c.b, 255]);
    let t = w.resource::<Theme>().clone();
    let tf = t.clone();
    spawn_dialog(
        w,
        Dialog::new("eda-wire-dialog")
            .title(tr("pcb-wire-colour"))
            .width(300.0)
            .body(move |b| {
                b.spawn(
                    cadrs_ui::ColorEditor::new("eda-wire")
                        .presets(cadrs_core::appearance::SWATCHES.iter().map(|a| a.rgb))
                        .custom(custom.clone())
                        .color(shown)
                        .default_button()
                        .build(&t),
                );
                b.spawn((Node {
                    margin: UiRect::top(Val::Px(8.0)),
                    ..default()
                },))
                    .with_children(|r| {
                        r.spawn(
                            Checkbox::new("eda-wire-only")
                                .label(tr_with("pcb-wire-only", &[("count", &run.to_string())]))
                                .checked(false)
                                .build(&t),
                        );
                    });
            })
            .footer(move |f| ok_cancel(f, &tf, "eda-wire-ok", accept_wire)),
    );
}

/// The theme's wire colour (what Default shows).
fn theme_wire() -> [u8; 4] {
    cadrs_eda::render::SchematicTheme::default().wire
}

/// A colour picked in the wire dialog.
fn on_wire_color(ev: On<cadrs_ui::ColorEditorChange>, q: Query<&Name>, mut commands: Commands) {
    if !q
        .get(ev.entity)
        .is_ok_and(|n| n.as_str() == "eda-wire-editor")
    {
        return;
    }
    let [r, g, b, _] = ev.rgba;
    commands.queue(move |w: &mut World| {
        if let Some(mut t) = w.get_resource_mut::<WireTarget>() {
            t.color = Some(cadrs_eda::graphics::Color { r, g, b, a: 255 });
        }
    });
}

/// Default: the theme's wire colour.
fn on_wire_default(
    ev: On<cadrs_ui::ColorEditorDefault>,
    mut q: Query<(&Name, &mut cadrs_ui::ColorEditorState)>,
    mut commands: Commands,
) {
    let Ok((n, mut st)) = q.get_mut(ev.entity) else {
        return;
    };
    if n.as_str() != "eda-wire-editor" {
        return;
    }
    st.rgba = theme_wire();
    commands.queue(|w: &mut World| {
        if let Some(mut t) = w.get_resource_mut::<WireTarget>() {
            t.color = None;
        }
    });
}

fn accept_wire(w: &mut World) {
    let Some(t) = w.get_resource::<WireTarget>().cloned() else {
        return;
    };
    let color = t.color;
    let only = checkbox(w, "eda-wire-only");
    close_all(w);
    ui::commit(w, "Wire colour", |d| {
        let wires = if only {
            vec![t.wire]
        } else {
            se::connected_wires(&d.schematic, 0, t.wire)
        };
        se::set_wire_color(&mut d.schematic, 0, &wires, color);
        Ok(())
    });
}
// ---------------------------------------------------------------------------------------------
// Assign footprints (GS10)

#[derive(Resource, Default, Clone, PartialEq)]
pub struct AssignState {
    pub symbol: Option<Uuid>,
    shown: Option<(Option<Uuid>, bool, bool, String, u64)>,
}

#[derive(Component)]
struct AssignSymbols;

#[derive(Component)]
struct AssignCandidates;

#[derive(Component, Clone, Copy)]
struct AssignSymbolRow(Uuid);

#[derive(Component, Clone)]
struct AssignFootprintRow(String);

pub fn open_assign(w: &mut World) {
    w.insert_resource(AssignState::default());
    let t = w.resource::<Theme>().clone();
    let tf = t.clone();
    spawn_dialog(
        w,
        Dialog::new("eda-assign-dialog")
            .title(tr("pcb-sch-assign"))
            .width(860.0)
            .body(move |b| {
                b.spawn(Node {
                    column_gap: Val::Px(14.0),
                    align_items: AlignItems::Center,
                    ..default()
                })
                .with_children(|r| {
                    r.spawn(
                        Checkbox::new("eda-assign-by-symbol")
                            .label(tr("pcb-assign-by-symbol"))
                            .checked(true)
                            .build(&t),
                    );
                    r.spawn(
                        Checkbox::new("eda-assign-by-pins")
                            .label(tr("pcb-assign-by-pins"))
                            .checked(true)
                            .build(&t),
                    );
                    r.spawn(
                        TextInput::new("eda-assign-filter")
                            .placeholder(tr("pcb-assign-filter"))
                            .width(Val::Px(260.0))
                            .height(28.0)
                            .build(&t),
                    );
                });
                b.spawn(Node {
                    column_gap: Val::Px(10.0),
                    height: Val::Px(360.0),
                    margin: UiRect::top(Val::Px(8.0)),
                    ..default()
                })
                .with_children(|r| {
                    r.spawn((
                        Name::new("eda-assign-symbols"),
                        AssignSymbols,
                        Node {
                            width: Val::Px(330.0),
                            flex_shrink: 0.0,
                            flex_direction: FlexDirection::Column,
                            overflow: Overflow {
                                x: OverflowAxis::Clip,
                                y: OverflowAxis::Scroll,
                            },
                            ..default()
                        },
                    ));
                    r.spawn((
                        Name::new("eda-assign-candidates"),
                        AssignCandidates,
                        Node {
                            flex_grow: 1.0,
                            flex_direction: FlexDirection::Column,
                            overflow: Overflow {
                                x: OverflowAxis::Clip,
                                y: OverflowAxis::Scroll,
                            },
                            ..default()
                        },
                    ));
                });
            })
            .footer(move |f| {
                f.spawn((
                    cadrs_ui::Button::new("eda-assign-ok")
                        .label(tr("common-close"))
                        .primary()
                        .build(&tf),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(close_all);
                    }),
                ));
            }),
    );
}

fn checkbox(w: &mut World, name: &str) -> bool {
    let mut q = w.query::<(&Name, &CheckboxState)>();
    q.iter(w)
        .find(|(n, _)| n.as_str() == name)
        .is_some_and(|(_, s)| s.checked)
}

/// Rebuilds both lists when the selection, the filters or the design change.
fn refresh_assign(
    w: &mut World,
    q: &mut QueryState<Entity, With<AssignSymbols>>,
    q2: &mut QueryState<Entity, With<AssignCandidates>>,
) {
    let Some(syms) = q.iter(w).next() else { return };
    let Some(cands) = q2.iter(w).next() else {
        return;
    };
    let by_symbol = checkbox(w, "eda-assign-by-symbol");
    let by_pins = checkbox(w, "eda-assign-by-pins");
    let text = ui::text_value(w, "eda-assign-filter");
    let undo = w.resource::<cadrs_app::ActiveDocument>().history.undo_len() as u64;
    let state = w.resource::<AssignState>().clone();
    let key = (state.symbol, by_symbol, by_pins, text.clone(), undo);
    if state.shown.as_ref() == Some(&key) {
        return;
    }
    w.resource_mut::<AssignState>().shown = Some(key);
    let Some((_, _, d)) = ui::current(w) else {
        return;
    };
    let lib = ui::libraries(w);
    let theme = w.resource::<Theme>().clone();
    let mut parts: Vec<_> = d
        .schematic
        .sheets
        .iter()
        .flat_map(|s| &s.symbols)
        .filter(|s| !s.reference().starts_with('#'))
        .cloned()
        .collect();
    parts.sort_by_key(|s| cadrs_eda::connectivity::natural(s.reference()));
    let chosen = state.symbol.or(parts.first().map(|s| s.id));
    let found: Vec<(String, String)> = chosen
        .and_then(|id| parts.iter().find(|s| s.id == id))
        .map(|s| {
            candidates(
                &lib,
                &d.schematic,
                s,
                &Filters {
                    symbol_filters: by_symbol,
                    pin_count: by_pins,
                    library: None,
                    text: text.clone(),
                },
            )
            .into_iter()
            .take(200)
            .map(|f| (f.id.clone(), f.description.clone()))
            .collect()
        })
        .unwrap_or_default();
    let mut commands = w.commands();
    commands.entity(syms).despawn_children();
    commands.entity(syms).with_children(|l| {
        for s in &parts {
            let label = format!(
                "{} – {} : {}",
                s.reference(),
                s.value(),
                if s.footprint().is_empty() {
                    "—"
                } else {
                    s.footprint()
                }
            );
            l.spawn((
                ListItem::new(format!("eda-assign-sym-{}", s.reference()))
                    .label(label)
                    .height(24.0)
                    .selected(Some(s.id) == chosen)
                    .build(&theme),
                AssignSymbolRow(s.id),
            ));
        }
    });
    commands.entity(cands).despawn_children();
    commands.entity(cands).with_children(|l| {
        for (id, desc) in found {
            l.spawn((
                ListItem::new(format!("eda-assign-fp-{}", crate::pcb::slug(&id)))
                    .label(id.clone())
                    .detail(desc)
                    .height(24.0)
                    .build(&theme),
                AssignFootprintRow(id),
                cadrs_ui::DoubleClickable,
            ));
        }
    });
    w.flush();
}

fn on_assign_row(
    a: On<Activate>,
    q_sym: Query<&AssignSymbolRow>,
    mut state: Option<ResMut<AssignState>>,
) {
    if let (Ok(r), Some(state)) = (q_sym.get(a.entity), state.as_mut()) {
        state.symbol = Some(r.0);
    }
}

/// Double-click (or click) a footprint: it is assigned to the chosen symbol.
fn on_assign_footprint(
    a: On<cadrs_ui::DoubleClick>,
    q: Query<&AssignFootprintRow>,
    mut commands: Commands,
) {
    let Ok(r) = q.get(a.entity) else { return };
    let fp = r.0.clone();
    commands.queue(move |w: &mut World| {
        let Some((_, _, d)) = ui::current(w) else {
            return;
        };
        let mut parts: Vec<_> = d
            .schematic
            .sheets
            .iter()
            .flat_map(|s| &s.symbols)
            .filter(|s| !s.reference().starts_with('#'))
            .cloned()
            .collect();
        parts.sort_by_key(|s| cadrs_eda::connectivity::natural(s.reference()));
        let chosen = w
            .resource::<AssignState>()
            .symbol
            .or(parts.first().map(|s| s.id));
        let Some(id) = chosen else { return };
        let Some(r) = parts
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.reference().to_string())
        else {
            return;
        };
        ui::commit(w, "Assign footprint", |d| {
            cadrs_eda::assign::assign(&mut d.schematic, &r, &fp);
            Ok(())
        });
        // On to the next symbol without a footprint.
        let next = ui::current(w).and_then(|(_, _, d)| {
            let mut v: Vec<_> = d
                .schematic
                .sheets
                .iter()
                .flat_map(|s| &s.symbols)
                .filter(|s| !s.reference().starts_with('#') && s.footprint().is_empty())
                .cloned()
                .collect();
            v.sort_by_key(|s| cadrs_eda::connectivity::natural(s.reference()));
            v.first().map(|s| s.id)
        });
        if next.is_some() {
            w.resource_mut::<AssignState>().symbol = next;
        }
    });
}

// ---------------------------------------------------------------------------------------------
// ERC (GS11)

#[derive(Component)]
struct ErcList;

pub fn open_erc(w: &mut World) {
    let t = w.resource::<Theme>().clone();
    let tf = t.clone();
    spawn_dialog(
        w,
        Dialog::new("eda-erc-dialog")
            .title(tr("pcb-erc-title"))
            .width(620.0)
            .body(move |b| {
                b.spawn((
                    Name::new("eda-erc-summary"),
                    t.text("", t.font_base, FontWeight::MEDIUM, t.foreground),
                ));
                b.spawn((
                    Name::new("eda-erc-list"),
                    ErcList,
                    Node {
                        flex_direction: FlexDirection::Column,
                        height: Val::Px(300.0),
                        overflow: Overflow::scroll_y(),
                        margin: UiRect::top(Val::Px(8.0)),
                        ..default()
                    },
                ));
            })
            .footer(move |f| {
                f.spawn((
                    cadrs_ui::Button::new("eda-erc-run")
                        .label(tr("pcb-erc-run"))
                        .primary()
                        .build(&tf),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(run_erc);
                    }),
                ));
                f.spawn((
                    cadrs_ui::Button::new("eda-erc-close")
                        .label(tr("common-close"))
                        .build(&tf),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(close_all);
                    }),
                ));
            }),
    );
    run_erc(w);
}

fn run_erc(w: &mut World) {
    let Some((_, _, d)) = ui::current(w) else {
        return;
    };
    let vs = cadrs_eda::erc::check(&d.schematic);
    let errors = vs
        .iter()
        .filter(|v| v.severity() == cadrs_eda::erc::Severity::Error)
        .count();
    let warnings = vs.len() - errors;
    let summary = if vs.is_empty() {
        tr("pcb-erc-none")
    } else {
        tr_with(
            "pcb-erc-summary",
            &[
                ("count", &vs.len().to_string()),
                ("errors", &errors.to_string()),
                ("warnings", &warnings.to_string()),
            ],
        )
    };
    ui::set_label(w, "eda-erc-summary", &summary);
    let mut q = w.query_filtered::<Entity, With<ErcList>>();
    let Some(list) = q.iter(w).next() else { return };
    let t = w.resource::<Theme>().clone();
    let mut commands = w.commands();
    commands.entity(list).despawn_children();
    commands.entity(list).with_children(|l| {
        for (i, v) in vs.iter().enumerate() {
            let sev = if v.severity() == cadrs_eda::erc::Severity::Error {
                "pcb-error-message"
            } else {
                "pcb-warning-message"
            };
            l.spawn((
                Name::new(format!("eda-erc-{i}")),
                t.text(
                    tr_with(sev, &[("message", v.rule.message())]),
                    t.font_base,
                    FontWeight::SEMIBOLD,
                    t.foreground,
                ),
            ));
            for item in &v.items {
                l.spawn((
                    t.text(
                        format!("    {item}"),
                        t.font_sm,
                        FontWeight::NORMAL,
                        t.muted_foreground,
                    ),
                    Node {
                        margin: UiRect::left(Val::Px(14.0)),
                        ..default()
                    },
                ));
            }
        }
    });
    w.flush();
}

// ---------------------------------------------------------------------------------------------
// BOM (GS12)

pub fn open_bom(w: &mut World) {
    let Some((_, _, d)) = ui::current(w) else {
        return;
    };
    let rows = cadrs_eda::bom::rows(&d.schematic);
    let t = w.resource::<Theme>().clone();
    let tf = t.clone();
    spawn_dialog(
        w,
        Dialog::new("eda-bom-dialog")
            .title(tr("common-bill-of-materials"))
            .width(760.0)
            .body(move |b| {
                b.spawn((
                    Name::new("eda-bom-preview"),
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(2.0),
                        ..default()
                    },
                ))
                .with_children(|l| {
                    let head = [
                        "pcb-bom-reference",
                        "common-value",
                        "pcb-sym-footprint",
                        "pcb-bom-qty",
                        "pcb-bom-dnp",
                    ];
                    let widths = [120.0, 90.0, 430.0, 40.0, 40.0];
                    let line = |l: &mut ChildSpawner, cells: [String; 5], bold: bool| {
                        l.spawn(Node {
                            column_gap: Val::Px(6.0),
                            ..default()
                        })
                        .with_children(|r| {
                            for (c, w) in cells.into_iter().zip(widths) {
                                r.spawn((
                                    t.text(
                                        c,
                                        t.font_sm,
                                        if bold {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        },
                                        t.foreground,
                                    ),
                                    Node {
                                        width: Val::Px(w),
                                        ..default()
                                    },
                                ));
                            }
                        });
                    };
                    line(l, head.map(tr), true);
                    for r in &rows {
                        line(
                            l,
                            [
                                r.references.join(", "),
                                r.value.clone(),
                                r.footprint.clone(),
                                r.qty().to_string(),
                                if r.dnp {
                                    tr("pcb-bom-dnp")
                                } else {
                                    String::new()
                                },
                            ],
                            false,
                        );
                    }
                });
            })
            .footer(move |f| {
                f.spawn((
                    cadrs_ui::Button::new("eda-bom-export")
                        .label(tr("pcb-bom-export"))
                        .primary()
                        .build(&tf),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(|w: &mut World| {
                            let theme = w.resource::<Theme>().clone();
                            let dir = std::env::current_dir().unwrap_or_default();
                            let mut c = w.commands();
                            cadrs_ui::file_picker::open_folder_picker(
                                &mut c,
                                &theme,
                                "eda-bom-folder",
                                &tr("pcb-bom-export-to"),
                                "eda-bom",
                                dir,
                            );
                            w.flush();
                        });
                    }),
                ));
                f.spawn((
                    cadrs_ui::Button::new("eda-bom-close")
                        .label(tr("common-close"))
                        .build(&tf),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(close_all);
                    }),
                ));
            }),
    );
}

/// Writes the BOM CSV into `dir` as `<board>.csv`; returns the path.
pub fn export_bom(w: &mut World, dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let (el, b, d) = ui::current(w)?;
    let name = w
        .resource::<cadrs_app::ActiveDocument>()
        .doc
        .element(el)?
        .pcb()?
        .board(b)?
        .name()
        .to_string();
    let path = dir.join(format!("{}.csv", cadrs_idf::safe_file_name(&name)));
    match cadrs_fs::write(&path, cadrs_eda::bom::csv(&d.schematic)) {
        Ok(()) => {
            ui::toast(
                w,
                &tr_with("pcb-wrote", &[("path", &path.display().to_string())]),
            );
            Some(path)
        }
        Err(e) => {
            ui::toast(
                w,
                &tr_with(
                    "pcb-couldnt-write",
                    &[
                        ("name", &path.display().to_string()),
                        ("error", &e.to_string()),
                    ],
                ),
            );
            None
        }
    }
}

pub fn on_folder_picked(
    mut msgs: MessageReader<cadrs_ui::file_picker::FilePicked>,
    mut commands: Commands,
) {
    for m in msgs.read() {
        if m.tag == "eda-bom" {
            let p = m.path.clone();
            commands.queue(move |w: &mut World| {
                export_bom(w, &p);
            });
        }
    }
}

pub fn register(app: &mut App) {
    app.add_systems(
        Update,
        (refresh_assign, on_folder_picked).run_if(in_state(AppState::Document)),
    )
    .add_observer(on_assign_row)
    .add_observer(on_assign_footprint)
    .add_observer(on_wire_color)
    .add_observer(on_wire_default);
}

// ---------------------------------------------------------------------------------------------
// Plot: the sheet as SVG or PDF, the netlist as CSV

/// The sheet as a vector PDF page around what is drawn (lines and fills; text as strokes).
pub fn schematic_pdf(d: &cadrs_eda::Design, title: &str) -> Vec<u8> {
    use cadrs_drawing::export::{Item, Layer, Page, Pen, Shape};
    use cadrs_eda::units::to_mm;
    let list = cadrs_eda::render::schematic(
        &d.schematic,
        0,
        &cadrs_eda::render::SchematicTheme::default(),
        &cadrs_eda::render::Highlight::default(),
    );
    // The sheet is unbounded: the page is what is drawn, with its margin.
    let b = list.bounds.unwrap_or(cadrs_eda::units::Bounds {
        min: cadrs_eda::units::Pt::ZERO,
        max: cadrs_eda::units::Pt::mm(297.0, 210.0),
    });
    let (x0, y0) = (to_mm(b.min.x), to_mm(b.min.y));
    let mut page = Page {
        name: title.into(),
        width: to_mm(b.size().w),
        height: to_mm(b.size().h),
        items: vec![],
    };
    let mm2 = |p: &cadrs_eda::units::Pt| [to_mm(p.x) - x0, to_mm(p.y) - y0];
    for a in &list.areas {
        for t in a.tris.as_chunks::<3>().0 {
            let points = t
                .iter()
                .map(|q| [q[0] / 1e6 - x0, q[1] / 1e6 - y0])
                .collect();
            page.items.push(Item::Fill {
                points,
                color: [a.color[0], a.color[1], a.color[2]],
                layer: Layer::Visible,
            });
        }
    }
    for l in &list.lines {
        let mut pen = Pen::new(to_mm(l.width).max(0.15), Layer::Visible);
        pen.color = [l.color[0], l.color[1], l.color[2]];
        page.items.push(Item::Stroke(
            Shape::Polyline {
                points: l.pts.iter().map(mm2).collect(),
                closed: false,
            },
            pen,
        ));
    }
    cadrs_drawing::pdf::write_pdf(&[page], &cadrs_drawing::pdf::PdfOptions::default())
}

pub fn open_plot(w: &mut World) {
    let t = w.resource::<Theme>().clone();
    let tf = t.clone();
    spawn_dialog(
        w,
        Dialog::new("eda-splot-dialog")
            .title(tr("pcb-plot-schematic"))
            .width(560.0)
            .body(move |p| {
                text_row(p, &t, "pcb-plot-output-dir", "eda-splot-dir", "plots/");
                p.spawn((
                    Name::new("eda-splot-log"),
                    t.text("", t.font_sm, FontWeight::NORMAL, t.muted_foreground),
                    Node {
                        margin: UiRect::top(Val::Px(6.0)),
                        ..default()
                    },
                ));
            })
            .footer(move |f| {
                for (name, label, kind) in [
                    ("eda-splot-svg", "SVG", "svg"),
                    ("eda-splot-pdf", "PDF", "pdf"),
                    ("eda-splot-netlist", "pcb-plot-netlist", "net"),
                ] {
                    // (A label is a catalog key; SVG and PDF are shown as they are.)
                    f.spawn((
                        cadrs_ui::Button::new(name).label(tr(label)).build(&tf),
                        observe(move |_: On<Activate>, mut commands: Commands| {
                            commands.queue(move |w: &mut World| run_plot(w, kind));
                        }),
                    ));
                }
                f.spawn((
                    cadrs_ui::Button::new("eda-splot-close")
                        .label(tr("common-close"))
                        .build(&tf),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(close_all);
                    }),
                ));
            }),
    );
}

/// Writes the sheet as SVG or PDF, or the netlist, into `dir`; returns the file written.
pub fn plot_schematic_to(
    w: &mut World,
    dir: &std::path::Path,
    kind: &str,
) -> Result<std::path::PathBuf, String> {
    let (el, b, d) = ui::current(w).ok_or_else(|| tr("pcb-no-board"))?;
    let name = w
        .resource::<cadrs_app::ActiveDocument>()
        .doc
        .element(el)
        .and_then(|e| e.pcb())
        .and_then(|s| s.board(b))
        .map(|x| cadrs_idf::safe_file_name(x.name()))
        .unwrap_or_else(|| "schematic".into());
    cadrs_fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (file, bytes): (String, Vec<u8>) = match kind {
        "svg" => (
            format!("{name}.svg"),
            cadrs_eda::render::to_svg(&cadrs_eda::render::schematic(
                &d.schematic,
                0,
                &cadrs_eda::render::SchematicTheme::default(),
                &cadrs_eda::render::Highlight::default(),
            ))
            .into_bytes(),
        ),
        "pdf" => (format!("{name}.pdf"), schematic_pdf(&d, &name)),
        _ => (
            format!("{name}-netlist.csv"),
            cadrs_eda::connectivity::netlist_csv(&d.schematic).into_bytes(),
        ),
    };
    let path = dir.join(&file);
    cadrs_fs::write(&path, bytes).map_err(|e| format!("{file}: {e}"))?;
    Ok(path)
}

fn run_plot(w: &mut World, kind: &str) {
    let dir = ui::text_value(w, "eda-splot-dir");
    let dir = std::path::PathBuf::from(if dir.trim().is_empty() {
        "plots/".into()
    } else {
        dir
    });
    let msg = match plot_schematic_to(w, &dir, kind) {
        Ok(p) => tr_with("pcb-wrote", &[("path", &p.display().to_string())]),
        Err(e) => tr_with("pcb-error-message", &[("message", &e)]),
    };
    ui::set_label(w, "eda-splot-log", &msg);
}

// ---------------------------------------------------------------------------------------------
// Symbol fields table: every placed symbol's reference, value, footprint, LCSC part and DNP

#[derive(Resource, Default)]
struct FieldsTable(Vec<Uuid>);

pub fn open_fields_table(w: &mut World) {
    let Some((_, _, d)) = ui::current(w) else {
        return;
    };
    let mut rows: Vec<(Uuid, String, String, String, String, bool)> = d
        .schematic
        .sheets
        .iter()
        .flat_map(|s| &s.symbols)
        .filter(|s| !s.reference().starts_with('#'))
        .map(|s| {
            let lcsc = ["LCSC", "LCSC Part", "LCSC Part #"]
                .iter()
                .find_map(|n| s.field(n).map(|f| f.value().to_string()))
                .unwrap_or_default();
            (
                s.id,
                s.reference().to_string(),
                s.value().to_string(),
                s.footprint().to_string(),
                lcsc,
                s.dnp,
            )
        })
        .collect();
    rows.sort_by_key(|r| cadrs_eda::connectivity::natural(&r.1));
    w.insert_resource(FieldsTable(rows.iter().map(|r| r.0).collect()));
    let t = w.resource::<Theme>().clone();
    let tf = t.clone();
    spawn_dialog(
        w,
        Dialog::new("eda-fields-table")
            .title(tr("pcb-sym-fields"))
            .width(900.0)
            .body(move |p| {
                p.spawn(Node {
                    column_gap: Val::Px(6.0),
                    ..default()
                })
                .with_children(|h| {
                    for (label, wd) in [
                        ("pcb-bom-reference", 80.0),
                        ("common-value", 170.0),
                        ("pcb-sym-footprint", 380.0),
                        ("pcb-fields-lcsc", 110.0),
                        ("pcb-bom-dnp", 40.0),
                    ] {
                        h.spawn((
                            t.text(tr(label), t.font_sm, FontWeight::MEDIUM, t.muted_foreground),
                            Translated(label),
                            Node {
                                width: Val::Px(wd),
                                ..default()
                            },
                        ));
                    }
                });
                p.spawn(Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(2.0),
                    max_height: Val::Px(420.0),
                    overflow: Overflow::scroll_y(),
                    ..default()
                })
                .with_children(|l| {
                    for (i, (_, r, v, fp, lcsc, dnp)) in rows.into_iter().enumerate() {
                        l.spawn(Node {
                            column_gap: Val::Px(6.0),
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|row| {
                            row.spawn(
                                TextInput::new(format!("eda-fields-{i}-reference"))
                                    .value(r)
                                    .width(Val::Px(80.0))
                                    .height(24.0)
                                    .build(&t),
                            );
                            row.spawn(
                                TextInput::new(format!("eda-fields-{i}-value"))
                                    .value(v)
                                    .width(Val::Px(170.0))
                                    .height(24.0)
                                    .build(&t),
                            );
                            row.spawn(
                                TextInput::new(format!("eda-fields-{i}-footprint"))
                                    .value(fp)
                                    .width(Val::Px(380.0))
                                    .height(24.0)
                                    .build(&t),
                            );
                            row.spawn(
                                TextInput::new(format!("eda-fields-{i}-lcsc"))
                                    .value(lcsc)
                                    .width(Val::Px(110.0))
                                    .height(24.0)
                                    .build(&t),
                            );
                            row.spawn(
                                Checkbox::new(format!("eda-fields-{i}-dnp"))
                                    .checked(dnp)
                                    .build(&t),
                            );
                        });
                    }
                });
            })
            .footer(move |f| ok_cancel(f, &tf, "eda-fields-ok", accept_fields_table)),
    );
}

fn accept_fields_table(w: &mut World) {
    let ids = w
        .get_resource::<FieldsTable>()
        .map(|t| t.0.clone())
        .unwrap_or_default();
    let rows: Vec<(Uuid, String, String, String, String, bool)> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let field = |w: &mut World, n: &str| {
                ui::text_value(w, &format!("eda-fields-{i}-{n}"))
                    .trim()
                    .to_string()
            };
            let dnp = {
                let name = format!("eda-fields-{i}-dnp");
                let mut q = w.query::<(&Name, &CheckboxState)>();
                q.iter(w)
                    .find(|(n, _)| n.as_str() == name)
                    .is_some_and(|(_, s)| s.checked)
            };
            (
                *id,
                field(w, "reference"),
                field(w, "value"),
                field(w, "footprint"),
                field(w, "lcsc"),
                dnp,
            )
        })
        .collect();
    close_all(w);
    w.remove_resource::<FieldsTable>();
    ui::commit(w, "Edit symbol fields", |d| {
        for (id, r, v, fp, lcsc, dnp) in &rows {
            let s = &mut d.schematic;
            se::set_field(s, *id, fields::REFERENCE, r);
            se::set_field(s, *id, fields::VALUE, v);
            se::set_field(s, *id, fields::FOOTPRINT, fp);
            let has = s
                .sheets
                .iter()
                .flat_map(|x| &x.symbols)
                .find(|x| x.id == *id)
                .and_then(|x| {
                    ["LCSC", "LCSC Part", "LCSC Part #"]
                        .into_iter()
                        .find(|n| x.field(n).is_some())
                });
            if !lcsc.is_empty() || has.is_some() {
                se::set_field(s, *id, has.unwrap_or("LCSC Part"), lcsc);
            }
            if let Some(x) = s
                .sheets
                .iter_mut()
                .flat_map(|x| &mut x.symbols)
                .find(|x| x.id == *id)
            {
                x.dnp = *dnp;
            }
        }
        Ok(())
    });
}
