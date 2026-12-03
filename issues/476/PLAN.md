# #476 What the toolbar offers and MCP couldn't make: plan

#476 listed the toolbar's features that `add_feature` didn't know. Done:

- [x] Variable (and Image, `before`): #477
- [x] Every other feature type, sheet metal, Derived, Mate connector and Composite part
  included: #479
- [x] `list_feature_types`, the types and the fields each takes: #483
- [x] `get_variables`, `set_variable`, `delete_variable`, `add_variable_studio`: #481
- [x] Custom features: this pull request (below)
- [x] Rib normal to the sketch plane (the button, and `add_feature` type `Rib`): #484
- [x] A removed configuration input no longer bakes the readers of a Variable of its name
  (`#support_height + 4 mm` became `14.0 mm`): #485

Left:

## 1. Rib parallel to the sketch plane (a gusset)

The sketch line sits in the plane of the gusset; the rib fills the region between the line
and the part in that plane, thickened symmetrically across it.

- `RibFeature { curves, thickness(_expr), direction: Normal | Parallel, flip, extend_to_part,
  merge }` in `cadrs_core`, its own `FeatureKind`; today's normal rib becomes
  `direction: Normal`, built as now (a Thin, Up-to-next, Add extrude), and the `Rib` feature
  type and button move to it (a saved "Rib N" extrude stays an extrude).
- Parallel: extend the open curve's ends along their tangents until they hit the part's
  silhouette in the sketch plane (the section of the parts by the plane, from the kernel's
  plane section), close the region with the section's edges on the flip side, and extrude that
  region symmetrically by the thickness, Add.
- Its own icon (`cadrs_icons_gen`), dialog (curves, thickness, direction, flip), docs,
  `ExpectValue` scenario `rib_gusset` (an L bracket's gusset, volume checked).

## 2. Custom features

Onshape's are FeatureScript programs. cadrs has no feature language, and writing one is out
of scope. The first version needs none: **a Part Studio is the feature's definition**.

- [x] A Derived with `merge: Some(DerivedMerge { op, targets })` is a Custom feature: its
  copies of the defining Part Studio (in the configuration picked for it, at its locations)
  are then booleaned with `targets` as one feature (`rebuild/kernel_ops/derived.rs`), listed
  as "Custom feature N" with the custom-feature icon. It reuses all of Derived: workspace
  sources that follow, versions, configurations as the parameters, placement at mate
  connectors.
- [x] The **Add custom features** button opens the Derived dialog on one, with a **Merge with**
  section (Union, Subtract, Intersect; the parts, picked in the view).
- [x] MCP: `add_feature {"type":"Custom", "params": {"source": …, "merge": {"op":
  "Subtract", "targets": […]}, "configuration": …, "locations": …}}`.
- [x] Test: `derived::a_custom_feature_merges_its_copies_with_parts` (Subtract, Union,
  Intersect, the source edited).

Next, if wanted:

- Parts of the definition marked *Tool* merge and the others come in as new parts (today every
  copied part merges).
- A browser of the document's and the library's custom features that adds them to the
  toolbar's custom group, and a dialog that shows only the inputs.
- `list_feature_types` listing each custom feature of the document with its inputs.

Not planned: a scripting language (FeatureScript-like). If wanted later, a script source
goes beside the Part Studio one.
