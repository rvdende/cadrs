# #267 Assembly drawings

Four reports. Checked against main on 2026-12-02:

1. **Section of an assembly has no hatch.** The assembly's section is never cut at all
   (`drawing_assembly::view_request` passes no cut; `rebuild::project_assembly` reads none).
   A feature of some size: cut the placed bodies, hatch per part, hide what the cut removed.
2. **Exploded and named views on a drawing.** Not there: the Insert view card's choice is a
   stub. Needs a field on the view and the assembly's poses taken from the exploded view.
3. **Editable title block, own templates.** The title block is one fixed layout, and its
   fields (checked by, company…) are only written when the drawing is made.
4. **A custom property changed in the assembly doesn't reach the drawing's BOM.** A bug, fixed:
   the hash that says an assembly's views and tables are out of date left out the parts'
   custom properties (and unit, category, mass override) and the assembly's Items, so the
   Update button stayed as it was and Update did nothing.

The three questions, for 4: the table showed old values with no way to refresh it; a drawing
that is wrong about what it lists is what cadrs must not be; the fix is to the hash, nothing
new to learn.
