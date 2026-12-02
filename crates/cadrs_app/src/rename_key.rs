//! **Shift+N** in a Part Studio (#377): renames the one selected feature, sketch or part in
//! place, in its row of the feature list or the Parts list, as the rows' own Rename does.

use bevy::input::ButtonState;
use bevy::input::keyboard::KeyboardInput;
use bevy::prelude::*;
use cadrs_ui::ShortcutKey;

use crate::viewport::{Pick, Selection};

pub struct RenameKeyPlugin;

impl Plugin for RenameKeyPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, rename_key);
    }
}

/// Shift+N (no other modifier, no field typed in, no dialog, not while sketching) in a Part
/// Studio. While a board's layout is edited in the view the keys are the view's (normal to the
/// board from below).
#[allow(clippy::too_many_arguments)]
fn rename_key(
    mut keys: MessageReader<KeyboardInput>,
    focus: Res<bevy::input_focus::InputFocus>,
    q_fields: Query<(), With<cadrs_ui::KeyboardField>>,
    q_dialogs: Query<(), With<cadrs_ui::DialogRoot>>,
    kind: Res<crate::viewport::ActiveKind>,
    sketch: Option<Res<crate::sketch::SketchSession>>,
    eda2d: Res<crate::eda_area::Eda2d>,
    buttons: Res<ButtonInput<KeyCode>>,
    selection: Res<Selection>,
    mut commands: Commands,
) {
    for k in keys.read() {
        if k.state != ButtonState::Pressed || k.shortcut_code() != KeyCode::KeyN {
            continue;
        }
        let shift = buttons.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        let other = buttons.any_pressed([
            KeyCode::AltLeft,
            KeyCode::AltRight,
            KeyCode::ControlLeft,
            KeyCode::ControlRight,
            KeyCode::SuperLeft,
            KeyCode::SuperRight,
        ]);
        if !shift
            || other
            || focus.get().is_some_and(|e| q_fields.contains(e))
            || !q_dialogs.is_empty()
            || sketch.is_some()
            || eda2d.plane().is_some()
            || *kind != crate::viewport::ActiveKind::PartStudio
        {
            continue;
        }
        match target(&selection.0) {
            Some(Pick::Feature(id)) => {
                commands.queue(move |world: &mut World| crate::document::rename_feature(world, id))
            }
            Some(Pick::Part(id)) => {
                commands.queue(move |world: &mut World| crate::parts_list::rename_part(world, id))
            }
            _ => {}
        }
    }
}

/// What Shift+N renames: the selection's one feature (a sketch is one) or one part. With more
/// selected, or faces and edges, there is no one name to edit.
fn target(picks: &[Pick]) -> Option<Pick> {
    match picks {
        [p @ (Pick::Feature(_) | Pick::Part(_))] => Some(*p),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_core::{FeatureId, PartId};

    #[test]
    fn one_feature_or_part_is_renamed() {
        let f = Pick::Feature(FeatureId::new());
        let feature = FeatureId::new();
        let p = Pick::Part(PartId { feature, index: 0 });
        assert_eq!(target(&[f]), Some(f));
        assert_eq!(target(&[p]), Some(p));
        assert_eq!(target(&[f, p]), None);
        assert_eq!(target(&[]), None);
    }
}
