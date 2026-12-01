# #346 Sketch pattern: Centered and Equal spacing

## The three questions

1. **What problem did they have?** Repeating sketch geometry by hand. Most of the tool exists
   since #388; of what they listed, "optional symmetric/centered placement" and "count and total
   angle (or angle between instances)" were missing.
2. **Does solving it serve cadrs?** Yes: sketching is under everything that gets designed.
3. **The best way, and is it what they asked?** What they asked, shaped as the part Pattern
   already has it: **Centered** per direction and **Equal spacing** for the angle, with the same
   names, the same strings and the same rule for an even count (one more on the far side). One
   concept in both tools rather than a second vocabulary for sketches.

## How

- `cadrs_sketch::pattern`: `Direction::centered`, `PatternKind::Circular::equal_spacing`. Neither
  is written while it is the usual (off, on), so documents saved before read and write the same.
- An instance is still named by its place in the grid from 0 (`PatternStep::i`, `j`). What
  changed is that the seed's own place is no longer always `(0, 0)`: `PatternKind::seed()` says
  which it is, and `PatternKind::offset(i, j)` gives the steps from it (negative before the seed).
  `transform` and the solver's `Patterned` residuals both go through `offset`.
- `cadrs_app::sketch_pattern`: the two checkboxes, in the draft, the dialog and its key.
- Scenario probes `sketch-min-x`, `sketch-max-x`, `sketch-min-y`, `sketch-max-y`.

## Left for later pieces (see PLAN.md)

Circular copies that keep the seed's orientation; a part's edge as a direction; Onshape's
circular sketch pattern arriving as a pattern.

## From review

- With Equal spacing cleared, an angle that brings an instance a whole turn round (the default
  360°, 4 × 120°) put copies exactly on the seed. `validate` now refuses a circular pattern whose
  instances would lie on each other, in either mode.
- Ticking or clearing Equal spacing restates the angle (span ↔ step), so the pattern on screen
  stays as it is and only what the number means changes (`Draft::set_equal_spacing`).
- Not done, and not asked: the part Pattern's circular Centered and flip have no twin in the
  sketch's Circular pattern.
