# #476 What the toolbar offers and MCP couldn't make: plan

#476 listed the toolbar's features that `add_feature` didn't know. Done:

- [x] Variable (and Image, `before`): #477
- [x] Every other feature type, sheet metal, Derived, Mate connector and Composite part
  included: #479
- [x] `list_feature_types`, the types and the fields each takes: #483
- [x] `get_variables`, `set_variable`, `delete_variable`, `add_variable_studio`: #481
- [x] Rib normal to the sketch plane (the button, and `add_feature` type `Rib`): #484
- [x] A removed configuration input no longer bakes the readers of a Variable of its name
  (`#support_height + 4 mm` became `14.0 mm`): #485

Left, each its own pull request:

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
of scope. A first version that needs none: **a Part Studio is the feature's definition**.

- A Part Studio marked *Custom feature* (Part Studio menu › Make custom feature) defines one.
  Its configuration inputs are the feature's parameters (Length, Angle, Number, Checkbox,
  List: the configuration panel already types them); its mate connectors marked *Placement*
  are where it is placed; its parts marked *Tool* are what it adds to, or removes from, the
  part it is placed on (`op: Add | Remove | Intersect` per tool part); its other parts are new
  parts.
- `CustomFeature { source: SourceRef, copy, values: ConfigValues, at: Vec<ConnectorRef>,
  targets: Vec<PartId>, … }`: built as a Derived of the source in `values`, placed at each of
  `at`, then the tool parts booleaned into `targets`. It reuses `derived.rs` (copies, versions,
  configurations, placements) and the Boolean feature. A slot, a counterbored pocket, a
  mounting boss pattern: each is a small Part Studio with two or three inputs.
- The **Add custom features** button opens a browser of the document's and the library's
  custom-feature studios (the Derived dialog's source picker, filtered); picking one adds it
  to the toolbar's custom group, as Onshape's does. A feature dialog is generated from the
  inputs, as the configuration panel's rows already are.
- MCP: `add_feature {"type":"Custom","params":{"source":…,"values":{…},"at":[…]}}`, and
  `list_feature_types` lists each custom feature in the document with its inputs.
- Its own icon; docs (Part Studio › Custom features); a scenario that makes a slot feature
  and places it twice, volumes checked.

Not planned: a scripting language (FeatureScript-like) for custom features. If wanted later,
the `CustomFeature` above takes a `Script` source beside `PartStudio`.
