//! The "Rebuilding… 12 / 45" pill at the top of the 3D view: shown while a Part Studio rebuild
//! runs on the rebuild thread for longer than a moment (opening a big document, an edit early
//! in a long feature list), so the view isn't just empty or stale without a word. The count is
//! the part features done of those in the rebuild ([`cadrs_core::rebuild::progress`]); in an
//! Assembly tab, of all its source Part Studios' rebuilds ([`PartCache::assembly_progress`]).
//! After them, while a big scene's coarser meshes are still being made (what parts far off
//! are drawn with, [`crate::part_batches::PartBatches::meshing`]), it counts those.

use bevy::prelude::*;
use cadrs_ui::Theme;
use cadrs_ui::spinner::Spinner;

use crate::AppState;
use crate::parts::PartCache;

/// How long a rebuild runs before the pill shows (quick ones never flash it).
pub(crate) const SHOW_AFTER_SECS: f32 = 0.4;

pub struct RebuildIndicatorPlugin;

impl Plugin for RebuildIndicatorPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, sync_indicator.run_if(in_state(AppState::Document)));
    }
}

#[derive(Component)]
struct RebuildIndicator;

#[derive(Component)]
struct RebuildIndicatorText;

/// Spawns the (hidden) pill into the viewport area.
pub fn spawn_rebuild_indicator(p: &mut ChildSpawnerCommands, t: &Theme) {
    p.spawn((
        Name::new("rebuild-indicator"),
        RebuildIndicator,
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(t.space[3]),
            left: Val::Px(0.0),
            right: Val::Px(0.0),
            justify_content: JustifyContent::Center,
            display: Display::None,
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|row| {
        row.spawn((
            Node {
                align_items: AlignItems::Center,
                column_gap: Val::Px(t.space[2]),
                padding: UiRect::axes(Val::Px(t.space[3]), Val::Px(t.space[1])),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: BorderRadius::all(Val::Px(t.radius_lg)),
                ..default()
            },
            BackgroundColor(t.popover),
            BorderColor::all(t.border),
            Pickable::IGNORE,
        ))
        .with_children(|pill| {
            pill.spawn(
                Spinner::new("rebuild-indicator-spinner")
                    .size(14.0)
                    .thickness(2.0)
                    .build(t),
            );
            pill.spawn((
                Name::new("rebuild-indicator-text"),
                RebuildIndicatorText,
                t.text(
                    cadrs_ui::i18n::tr("view-rebuilding"),
                    t.font_sm,
                    FontWeight::NORMAL,
                    t.foreground,
                ),
                Pickable::IGNORE,
            ));
        });
    });
}

fn sync_indicator(
    cache: Res<PartCache>,
    batches: Option<Res<crate::part_batches::PartBatches>>,
    time: Res<Time<Real>>,
    mut since: Local<Option<f32>>,
    mut q: Query<&mut Node, With<RebuildIndicator>>,
    mut q_text: Query<&mut Text, With<RebuildIndicatorText>>,
) {
    let now = time.elapsed_secs();
    let meshing = batches
        .as_ref()
        .filter(|_| !cache.rebuilding)
        .and_then(|b| b.meshing());
    let show = if cache.rebuilding || meshing.is_some() {
        now - *since.get_or_insert(now) >= SHOW_AFTER_SECS
    } else {
        *since = None;
        false
    };
    let display = if show { Display::Flex } else { Display::None };
    for mut n in &mut q {
        if n.display != display {
            n.display = display;
        }
    }
    if show {
        // The coarser meshes' count; an assembly's: all its Part Studios' (each rebuild counts
        // from 1 on its own).
        let (done, total) = meshing.unwrap_or_else(|| {
            cache
                .assembly_progress
                .filter(|_| cache.assembly.is_some())
                .unwrap_or_else(cadrs_core::rebuild::progress)
        });
        let label = if total > 0 {
            cadrs_ui::i18n::tr_with(
                "view-rebuilding-progress",
                &[
                    ("done", &done.min(total).to_string()),
                    ("total", &total.to_string()),
                ],
            )
        } else {
            cadrs_ui::i18n::tr("view-rebuilding")
        };
        for mut text in &mut q_text {
            if text.0 != label {
                text.0 = label.clone();
            }
        }
    }
}
