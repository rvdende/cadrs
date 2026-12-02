# #204 Default geometry visibility settings are not saved

## The three questions

1. **What problem did they have?** They hide a default plane, save, close and reopen, and the
   plane is back. They have to hide it again every time.
2. **Does solving it serve cadrs?** Yes. A document should come back as it was left, on this
   machine or a peer's. Hidden parts and sketches already do.
3. **The best way, and is it what they asked?** It is what they asked: the hidden planes become
   part of the Part Studio, set through an undoable command, as hidden parts are.

## What it reverses

`PlanesVisible` was documented as "a view setting, like Onshape's, not a document edit": one
setting for the whole app, lost when it closed, and shared by every document and tab. It is now
each Part Studio's own. Consequences:

- Hiding or showing a plane (its eye, P, Hide, the view's menu) is an undo step ("Plane visibility").
- Each Part Studio tab has its own; a new document shows all three.
- People working on a document together see the same planes hidden.
- In a document that can't be edited the change still works, as a view setting for the session.

Costs of making it a document edit, the same ones hiding a part or a sketch already has:

- P or an eye after an undo clears what could be redone.
- A plane hidden while a new sketch or feature dialog is open belongs to that step: cancelling
  the dialog shows the plane again, and undoing the feature does too.

If those weigh more than undo and sharing, the other design is a per-document setting that
skips the undo history; the history has no such kind of change today.

The origin's eye is unchanged: it toggles a saved preference (Preferences › Interface › Origin).

## How

- `cadrs_core`: `ElementKind::PartStudio::hidden_planes: [bool; 3]` (Top, Front, Right; not
  written while none is hidden, so existing documents read and write as before),
  `Element::hidden_planes()`, `commands::SetPlanesHidden`.
- `cadrs_app::viewport::sync_planes_with_document` keeps `PlanesVisible` and the document the
  same in both directions, so the places that change `PlanesVisible` stay as they were.
- `hide_key`: the planes go in the same undo step as the parts and sketches hidden with them.

## Tests

- `cadrs_core/tests/part_studio.rs`: the command undoes, redoes and survives save and load.
- `cadrs_app` `viewport::tests::hidden_planes_are_kept_by_the_part_studio`.
- Scenarios `plane_visibility_saved` and `plane_visibility_saved_relaunch` (a new app on the
  saved documents), run by `scenario_plane_visibility_saved`.
