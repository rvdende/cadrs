# #446 Onshape import: gaps from importing 65 real documents

## The three questions

1. **What problem did they have?** Importing their own Onshape documents, 63 % of features come
   whole. The issue lists what is lost, by how many Part Studios it touches.
2. **Does solving it serve cadrs?** Yes: people arrive from Onshape, and a part that imports with
   the wrong shape can't be made.
3. **The best way?** Piece by piece, largest first, each checked against Onshape's own numbers.

## Pieces

- [x] Extrude with draft (31 Part Studios, the largest): imported, each end's own.
  - Onshape's draft leans **out** by default and in with "Opposite direction"; a cut drafts the
    same way; Symmetric drafts each half; the second end has a Draft of its own, none unless
    ticked. Measured on a test document made for it
    (`crates/cadrs_onshape/tests/fixtures/extrude_draft`): a r 10 x 10 mm cylinder at 5 degrees
    is 3424.46 mm3, 2874.75 opposite, 3141.59 plain. All eight of its parts import to Onshape's
    volume.
  - cadrs's draft leans **in** by default, the other way round. The owner: "we flip the imported
    value from onshape, so we dont break existing files for users". So cadrs's meaning stays
    and the importer turns the flip.
  - The second end: `ExtrudeFeature::second_draft` is the first end's (`AsFirst`, the default
    and what every extrude did before, so existing documents keep their shape), none, or its
    own. The dialog's row under Second end position shows the first end's until it is changed
    there (`fix/01`), then its own angle and flip (`fix/02`), or none (`fix/03`).
  - `fixtures/cnc_machines.cadrs` regenerated: only its four machine keys differ (a hash of the
    source's features, which gained a field).
- [ ] Variables as cadrs variables (10)
- [ ] Up to face past the face's edges (10), start offset to an entity (9), up to vertex (4)
- [ ] Full round fillet (5), linear feature pattern (2)
- [ ] Solid loft to a point or curve (4), Enclose (1), 3MF (2), composite parts (2)
- [ ] Kernel rebuild errors (fillet 21, extrude remove 10, a loft that hangs): need the
  reporter's test documents
- [ ] Sketches losing their link to model edges (44)
