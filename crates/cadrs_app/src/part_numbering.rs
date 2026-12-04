//! The person's part numbering scheme in the app (issue #495, [`cadrs_core::part_numbering`]):
//! read from the store root at start, used by every **Generate** (the Properties dialog's, the
//! BOM's), moved on past each number given and kept at once, so a number is never given twice,
//! in this document or another, this run or a later one. Undo takes a number off its part but
//! doesn't give it back to the scheme.

use bevy::prelude::*;
use cadrs_core::part_numbering::NumberingScheme;
use cadrs_core::properties::{GenerateMissingPartNumbers, PropertyOwner};

use crate::DocumentStore;

/// The scheme in force.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct PartNumbering(pub NumberingScheme);

pub(crate) fn plugin(app: &mut App) {
    app.init_resource::<PartNumbering>()
        .add_systems(Startup, load);
}

fn load(store: Option<Res<DocumentStore>>, mut numbering: ResMut<PartNumbering>) {
    if let Some(store) = store {
        numbering.0 = NumberingScheme::load(store.0.root());
    }
}

/// Generate for `owners` (in the order to number them) with the scheme in force.
pub fn command(world: &World, owners: Vec<PropertyOwner>) -> GenerateMissingPartNumbers {
    GenerateMissingPartNumbers {
        owners,
        scheme: world
            .get_resource::<PartNumbering>()
            .map(|n| n.0.clone())
            .unwrap_or_default(),
    }
}

/// Sets the scheme (Preferences) and keeps it.
pub fn set(world: &mut World, scheme: NumberingScheme) {
    if world.get_resource::<PartNumbering>().map(|n| &n.0) == Some(&scheme) {
        return;
    }
    if let Some(store) = world.get_resource::<DocumentStore>()
        && let Err(e) = scheme.save(store.0.root())
    {
        warn!("cannot keep the part numbering: {e}");
    }
    world.insert_resource(PartNumbering(scheme));
}

/// The numbers up to `next` have been given: the scheme goes on from there (never back).
pub fn given_up_to(world: &mut World, next: u64) {
    let mut scheme = world
        .get_resource::<PartNumbering>()
        .map(|n| n.0.clone())
        .unwrap_or_default();
    if next > scheme.next {
        scheme.next = next;
        set(world, scheme);
    }
}

/// Generates the missing part numbers of `owners` in the active document, one undo step, and
/// moves the scheme on. The numbers given (none when every owner had one), or `None` if the
/// command failed.
pub fn generate(
    world: &mut World,
    owners: Vec<PropertyOwner>,
    run: impl FnOnce(&mut World, &GenerateMissingPartNumbers) -> bool,
) -> Option<Vec<(PropertyOwner, String)>> {
    let cmd = command(world, owners);
    let (plan, next) = {
        let doc = &world.get_resource::<crate::ActiveDocument>()?.doc;
        (cmd.plan(doc), cmd.next(doc))
    };
    if !run(world, &cmd) {
        return None;
    }
    given_up_to(world, next);
    Some(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scheme_only_goes_on() {
        let mut world = World::new();
        world.init_resource::<PartNumbering>();
        given_up_to(&mut world, 12);
        assert_eq!(world.resource::<PartNumbering>().0.next, 12);
        given_up_to(&mut world, 5);
        assert_eq!(world.resource::<PartNumbering>().0.next, 12);
    }

    /// Kept in the store root as soon as it moves, for the next run and the next document.
    #[test]
    fn the_scheme_is_kept_as_it_moves() {
        let dir = std::env::temp_dir().join(format!("cadrs-app-numbering-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut world = World::new();
        world.insert_resource(DocumentStore(cadrs_core::Store::new(dir.clone())));
        world.init_resource::<PartNumbering>();
        given_up_to(&mut world, 40);
        assert_eq!(NumberingScheme::load(&dir).next, 40);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
