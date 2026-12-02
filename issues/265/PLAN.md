# #265 Component library & drawing auto exports: plan

The issue holds three requests.

- [x] The view turns normal to the sketch plane when a sketch starts, with a preference to turn
  it off (#313).
- [x] A library of your own components: a folder or a label of the documents page is a location
  in the Insert dialog's Other documents browser (there since P3G.1; now documented as a
  component library).
- [x] Bought-in parts, one at a time, from any supplier's file: **Import file…** in the Other
  documents browser (the assembly's Insert, a drawing's Insert view, the Derived dialog) makes
  the file a document of the library, in the folder or with the label being browsed, with its
  first version, opened ready to insert (#418).
- [ ] States for a drawing or a model (editing, for checking, for approval, released), and
  exports made when one is released (PDFs of the drawings, DXFs of the sheet metal flats).
  **Waiting for a decision**: see NOTES.md.

Not planned:

- A button that opens one supplier's web site. A file from any supplier comes in the same way,
  and cadrs stays free of ties to a commercial service. Bulk copies of a supplier's catalogue
  can't be in the repository (their terms).
