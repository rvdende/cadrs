# #330 Drawing scales

Three asks.

1. **Own scale for views and the sheet** (only the list could be picked). Done: a box under
   each of the three scale lists (Insert view, view Properties, sheet Properties) takes any
   ratio, typed. The lists stay as they were, so nothing moved. The model already held any
   ratio (`Scale::parse`).
2. **Views follow the sheet's scale by default, with an override.** Not done. Today it runs
   the other way: the sheet takes its first view's scale, and projected views follow their
   parent. Turning it round is a change to the view model (a "from the sheet" state),
   `SetSheetProps` rescaling the views, and what existing drawings read as.
3. **A new view is always 1:1.** Not done: on an empty sheet it should start at the standard
   scale that fits (as Create Drawing's four views do, `view::four_views`). Also in
   issues/318/PLAN.md.

The three questions, for 1: a scale between the standard ones couldn't be had at all; drawings
are made at whatever scale fits the sheet; a typed box beside the list rather than replacing
the list, which eleven scenarios and people's habits go through.
