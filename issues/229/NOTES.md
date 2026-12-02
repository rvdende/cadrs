# #229 Allow typing to narrow down context menu and enter to select item

## The three questions

1. **What problem did they have?** Long context menus are slow to scan, and a menu can't be
   used from the keyboard at all: only Escape does anything.
2. **Does solving it serve cadrs?** Yes. Menus grow with every feature; typing a few letters
   scales where scanning doesn't, and it adds no control or setting.
3. **The best way, and is it what they asked?** What they asked, done in the shared menu
   (`cadrs_ui::menu`) so every menu gets it, not only the viewport's context menu. Written fresh;
   the author's fork was a reference for behaviour only.

## Checked first (2026-12-01)

Main's menus react only to Escape (`close_on_escape`). Nothing refers to the issue but two
unrelated merged pull requests; no pull request, open or closed, and no branch on origin changes
`crates/cadrs_ui/src/menu.rs` beyond main.

## What was built

All of it is in the shared menu, `crates/cadrs_ui/src/menu.rs`, so every menu made with `Menu`
has it (context menus, feature-list and tab menus, toolbar menus, selects):

- Typing narrows the menu that has the keys (the deepest open one) to the items whose label has
  the typed text: compared by character, lowercase, accents dropped (`fold`), no fuzzy matching.
  The text shows in a row at the menu's top (`menu-filter`); `menu-no-match` says "No matches"
  (`ui-menu-no-match`, new in the twelve catalogs: no general string existed). Separators and
  headers left with nothing between or under them hide (`rows_shown`). The menu keeps its width
  while narrowed.
- Arrow Down/Up, Home, End move a highlight through the shown, enabled items, around the ends
  (`step_highlight`). With text typed the first such item is highlighted at once. Enter chooses
  the highlight, or the only item left (`enter_choice`), by triggering the item's `Activate`:
  the path a click takes. Enter or Arrow Right opens a submenu, Arrow Left or Escape goes back.
  Backspace takes a character back; Escape clears the text, then closes the menu.
- Escape with nothing typed is as it was, so nothing that relied on it changes (three scenarios
  did: `course_td_tab_folders`, `course_insp_suppress_by_variable`, `course_mic_ex2_slide`): it
  closes every menu a click opened, whatever submenu the pointer has open, and stays the app's
  while a hover menu is open. Only a submenu the keyboard opened goes back to its parent on it.
- One highlight: the highlighted row is drawn as a hovered one and the row under a still pointer
  is not (`style::HoverLook`); a pointer that moves onto another item takes the highlight there.

## Which menus take the keys, and how shortcuts are kept off

- A menu opened by a click or a right-click (it has the dismiss layer) takes the keys. A hover
  menu (open because the pointer came over a toolbar button) takes them only once the pointer
  has been on one of its items (`HoverMenuAnchor::engaged`): resting on a button costs no
  shortcut. Never while a text field (`KeyboardField`) has the focus (Escape still closes the
  menu then, as before), and never a chord with Ctrl, Alt or Super, which stays the app's.
- One gate rather than a check in each of the seventy-odd systems that read keys: `menu_keys`
  runs in `PreUpdate` after Bevy's input systems and before the focus dispatch, and takes the
  keys the menu uses out of the frame's input (the `KeyboardInput` messages and `ButtonInput`'s
  pressed keys), so nothing after it sees them. A key held past the menu's closing stays taken
  until it is released. `cadrs_ui::MenuKeys::active()` and the run condition
  `cadrs_ui::menu_has_keys` say when, for a system that reads the keyboard some other way.

## Not done

- A capped (scrolling) menu's filter row scrolls with its rows: arrowing far down a long
  narrowed list scrolls the typed text out of sight.
- Text composed with an input method (Japanese, Chinese, Korean) doesn't reach the filter: only
  key presses that type text do.
- A hover menu a click opened (`HoverMenuOnly`) follows the hover rule: keys once the pointer is
  on an item.

## Tests

- `cadrs_ui` `menu::tests`: narrowing (case, separators, headers, Russian, Japanese, Korean,
  accents), the highlight's wrap and skipping, Enter's choice, and two with an app: an open
  menu's keys reach nothing else, a hover menu not entered takes none.
- `scenarios/menu_type_to_narrow.ron` (`scenario_menu_type_to_narrow`); probes `menus-open`,
  `menu-typed`, and `hover-look` now knows the keyboard highlight. Pictures in `fix/`.
