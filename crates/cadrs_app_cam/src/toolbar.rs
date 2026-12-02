//! The CAM Studio's toolbar: Insert, the create buttons (enabled as the studio allows),
//! Regenerate, Preview and Post.

use super::*;
use cadrs_ui::i18n::tr;

#[derive(Component, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Needs {
    Part,
    Job,
    Machine,
    Setup,
    Tool,
    Toolpath,
    Calculated,
    /// The active job's machine is an assembly of the document.
    MachineAssembly,
}

/// The toolbar of a CAM Studio tab.
pub fn toolbar(tb: &mut ChildSpawnerCommands, t: &Theme) {
    cadrs_app::document::feature_list_toggle(tb, t);
    // (`tip` is a catalog key.)
    let tool = |name: &'static str, icon: &'static str, tip: &'static str| {
        ToolButton::new(name, icon)
            .icon_size(20.0)
            .tooltip(tr(tip))
            .build(t)
    };
    tb.spawn((
        ToolButton::new("cam-tb-insert", "cam-insert")
            .icon_size(20.0)
            .dropdown(true)
            .tooltip(tr("cam-insert-tooltip"))
            .build(t),
        // Its menu opens as the pointer comes over it, or on a click.
        cadrs_ui::HoverMenu,
        cadrs_ui::HoverMenuOnly,
        observe(
            |ev: On<cadrs_ui::HoverMenuRequested>,
             q: Query<(&UiGlobalTransform, &ComputedNode)>,
             theme: Res<Theme>,
             mut commands: Commands| {
                let at = q
                    .get(ev.entity)
                    .map(|(tf, n)| {
                        let s = n.inverse_scale_factor();
                        Vec2::new(
                            (tf.translation.x - n.size().x / 2.0) * s,
                            (tf.translation.y + n.size().y / 2.0) * s + 2.0,
                        )
                    })
                    .unwrap_or(Vec2::new(60.0, 80.0));
                let menu = Menu::new("cam-insert-menu")
                    .min_width(190.0)
                    .item(MenuItem::new("cam-insert-part", tr("cam-insert-part")).icon("part"))
                    .item(
                        MenuItem::new("cam-insert-workholding", tr("cam-insert-workholding"))
                            .icon("cam-workholding"),
                    )
                    .item(
                        MenuItem::new("cam-insert-stock", tr("cam-insert-stock")).icon("cam-stock"),
                    );
                let anchor =
                    cadrs_ui::open_hover_menu(&mut commands, ev.entity, at, menu.build(&theme));
                commands
                    .entity(anchor)
                    .insert((InsertMenu, DespawnOnExit(AppState::Document)));
            },
        ),
    ));
    let button = |tb: &mut ChildSpawnerCommands,
                  name: &'static str,
                  icon: &'static str,
                  tip: &'static str,
                  needs: Needs,
                  run: fn(&mut World)| {
        tb.spawn((
            tool(name, icon, tip),
            needs,
            observe(move |_: On<Activate>, mut commands: Commands| {
                commands.queue(run);
            }),
        ));
    };
    button(
        tb,
        "cam-tb-job",
        "cam-job",
        "cam-create-job",
        Needs::Part,
        dialogs::create_job,
    );
    button(
        tb,
        "cam-tb-machine",
        "cam-machine",
        "cam-create-machine",
        Needs::Job,
        dialogs::create_machine,
    );
    button(
        tb,
        "cam-tb-setup",
        "cam-setup",
        "cam-create-setup",
        Needs::Machine,
        dialogs::create_setup,
    );
    button(
        tb,
        "cam-tb-tool",
        "cam-tool",
        "cam-create-tool",
        Needs::Setup,
        dialogs::create_tool,
    );
    button(
        tb,
        "cam-tb-toolpath",
        "cam-toolpath",
        "cam-create-toolpath",
        Needs::Tool,
        dialogs::create_toolpath,
    );
    button(
        tb,
        "cam-tb-workplane",
        "cam-work-plane",
        "cam-create-work-plane",
        Needs::Setup,
        dialogs::create_work_plane,
    );
    tb.spawn(toolbar_separator(t));
    button(
        tb,
        "cam-tb-regenerate",
        "cam-regenerate",
        "cam-regenerate-tooltip",
        Needs::Toolpath,
        regenerate_selection,
    );
    button(
        tb,
        "cam-tb-preview",
        "cam-preview",
        "cam-preview-tooltip",
        Needs::Calculated,
        preview::open_for_selection,
    );
    button(
        tb,
        "cam-tb-post",
        "cam-post",
        "cam-post-tooltip",
        Needs::Calculated,
        export::open_for_selection,
    );
    tb.spawn(toolbar_separator(t));
    tb.spawn((
        tool("cam-tb-stock", "cam-stock", "cam-show-hide-stock"),
        observe(|_: On<Activate>, mut ui: ResMut<CamUi>| {
            ui.show_stock = !ui.show_stock;
        }),
    ));
    // The job's machine in the view (a machine that is an assembly of the document).
    tb.spawn((
        tool(
            "cam-tb-machine-show",
            "cam-machine-show",
            "cam-show-hide-machine",
        ),
        Needs::MachineAssembly,
        observe(|_: On<Activate>, mut ui: ResMut<CamUi>| {
            ui.show_machine = !ui.show_machine;
        }),
    ));
    // Keep the machine still (lit) or the part, while a preview moves the machine.
    tb.spawn((
        tool(
            "cam-tb-machine-relative",
            "cam-machine-relative",
            "cam-machine-relative-tooltip",
        ),
        Needs::MachineAssembly,
        RelativeButton,
        observe(|_: On<Activate>, mut ui: ResMut<CamUi>| {
            ui.relative = match ui.relative {
                machine_view::Relative::Part => machine_view::Relative::Machine,
                machine_view::Relative::Machine => machine_view::Relative::Part,
            };
        }),
    ));
}

/// The toolbar's Relative to the machine button: lit while the view keeps the machine still.
#[derive(Component)]
pub(super) struct RelativeButton;

#[derive(Component)]
pub(super) struct InsertMenu;

pub(super) fn on_insert_menu_action(
    ev: On<MenuAction>,
    q: Query<(), (With<InsertMenu>, With<ContextMenuAnchor>)>,
    mut commands: Commands,
) {
    if !q.contains(ev.entity) {
        return;
    }
    let role = match ev.item.as_str() {
        "cam-insert-part" => cadrs_core::cam::Role::Part,
        "cam-insert-workholding" => cadrs_core::cam::Role::Workholding,
        "cam-insert-stock" => cadrs_core::cam::Role::Stock,
        _ => return,
    };
    commands.queue(move |w: &mut World| dialogs::insert_component(w, role));
}

/// Greys the toolbar's buttons until their step is possible.
pub(super) fn sync_toolbar(
    doc: Option<Res<ActiveDocument>>,
    computed: Res<Computed>,
    ui: Res<CamUi>,
    q: Query<(Entity, &Needs, Has<bevy::ui::InteractionDisabled>)>,
    q_relative: Query<(Entity, Has<cadrs_ui::style::Selected>), With<RelativeButton>>,
    mut commands: Commands,
) {
    let Some(doc) = doc else { return };
    let Some((_, cam)) = active_cam(&doc) else {
        return;
    };
    let job = cam.active();
    let target = target_setup(cam, &ui);
    let setup = target.and_then(|(s, _)| cam.setup(s));
    let has_tool = setup.is_some_and(|(_, s)| s.operations.iter().any(|o| o.tool().is_some()));
    let has_toolpath = job.is_some_and(|j| {
        j.setups
            .iter()
            .any(|s| s.operations.iter().any(|o| o.toolpath().is_some()))
    });
    let calculated = job.is_some_and(|j| {
        j.setups.iter().any(|s| {
            s.operations
                .iter()
                .any(|o| computed.current(o.id).is_some())
        })
    });
    for (e, needs, disabled) in &q {
        let on = match needs {
            Needs::Part => cam
                .components
                .iter()
                .any(|c| c.role == cadrs_core::cam::Role::Part),
            Needs::Job => job.is_some(),
            Needs::Machine => job.is_some_and(|j| j.machine.is_some()),
            Needs::Setup => setup.is_some(),
            Needs::Tool => has_tool,
            Needs::Toolpath => has_toolpath,
            Needs::Calculated => calculated,
            Needs::MachineAssembly => {
                job.is_some_and(|j| j.machine.is_some() && j.machine_source.is_some())
            }
        };
        if on && disabled {
            commands
                .entity(e)
                .try_remove::<bevy::ui::InteractionDisabled>();
        } else if !on && !disabled {
            commands.entity(e).try_insert(bevy::ui::InteractionDisabled);
        }
    }
    // Lit only with a machine from an assembly: without one the setting does nothing.
    let lit = ui.relative == machine_view::Relative::Machine
        && job.is_some_and(|j| j.machine.is_some() && j.machine_source.is_some());
    for (e, selected) in &q_relative {
        if lit && !selected {
            commands.entity(e).try_insert(cadrs_ui::style::Selected);
        } else if !lit && selected {
            commands.entity(e).try_remove::<cadrs_ui::style::Selected>();
        }
    }
}

/// Regenerate: the selected toolpaths (a setup or job: all of theirs), else every toolpath of
/// the active job that isn't up to date.
pub fn regenerate_selection(world: &mut World) {
    let Some((_, cam)) = active_cam_owned(world) else {
        return;
    };
    let sel = world.resource::<CamUi>().selected.clone();
    let mut ops = Vec::new();
    for id in &sel {
        match cam.find(*id) {
            Some(NodeRef::Operation(..)) => {
                if cam
                    .operation(*id)
                    .is_some_and(|(_, _, o)| o.toolpath().is_some())
                {
                    ops.push(*id);
                }
            }
            Some(NodeRef::Setup(j, s)) => ops.extend(toolpaths_of(&cam.jobs[j].setups[s])),
            Some(NodeRef::Job(j)) => {
                for s in &cam.jobs[j].setups {
                    ops.extend(toolpaths_of(s));
                }
            }
            _ => {}
        }
    }
    let c = world.resource::<Computed>();
    if ops.is_empty()
        && let Some(job) = cam.active()
    {
        for s in &job.setups {
            ops.extend(
                toolpaths_of(s)
                    .into_iter()
                    .filter(|o| !matches!(c.status(*o), Status::Done(_))),
            );
        }
    }
    world.resource_mut::<Computed>().request(ops);
}

pub(super) fn toolpaths_of(s: &cadrs_core::cam::Setup) -> Vec<CamId> {
    s.operations
        .iter()
        .filter(|o| !o.suppressed && o.toolpath().is_some())
        .map(|o| o.id)
        .collect()
}
