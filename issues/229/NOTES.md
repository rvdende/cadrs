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
  runs in `PreUpdate` before Bevy's input systems (so before the focus dispatch too), and takes
  the keys the menu uses out of the frame's `KeyboardInput` messages, so nothing after it sees
  them and `ButtonInput` never has them. A key held past the menu's closing stays taken until
  it is released. `cadrs_ui::MenuKeys::active()` and the run condition
  `cadrs_ui::menu_has_keys` say when, for a system that reads the keyboard some other way.

## From review (2026-12-02)

1. **Scenario checks that passed for the wrong reason.** `ExpectText` finds the text of rows
   that are not displayed (`Display::None` leaves `InheritedVisibility` alone). New probes
   count what is displayed in the menu that has the keys: `menu-rows-shown`,
   `menu-no-match-shown` (`cadrs_ui::menu::keyed_menu_rows`). The scenario checks the whole
   count, 1 after "hid", 0 rows and the no-match line after "pzz", the whole count after Escape.
2. **Submenus are searched.** An item stays while its own label or anything in its submenu,
   however deep, has the text (`entries_match`; a disabled item's submenu isn't searched). Its
   submenu opens narrowed by the same text when something in it matches (whole when only the
   item's own label did), the first match highlighted: type, Enter, Enter. Nothing nested runs
   from the top. Unit tests `narrowing_searches_submenus`, `typing_finds_a_command_in_a_submenu`;
   scenario: "crea" in the empty space's menu finds Select › Create selection….
3. **Kept keys were read twice by Bevy.** `menu_keys` ran after `keyboard_input_system` and
   wrote the kept keys back with new ids, so a passed key in a frame with a taken key was
   pressed (and released) again a frame later. It now runs before `InputSystems`: Bevy reads
   only what passed, and `ButtonInput` is no longer reset. The chord state is the last frame's
   `ButtonInput` plus this frame's modifier messages, in order. The harness injects keys in
   `First`, before it. Test `a_passed_key_beside_a_taken_key_is_seen_once`.
4. **Escape that closes a menu is taken**, also with a text field focused: the dialog
   (`dialog::close_on_escape`), the tool (`extrude`) and the field no longer see a menu by
   `Update`, and closed or cancelled on the same press. Test
   `escape_that_closes_a_menu_reaches_nothing_else`.
5. **Chords.** Escape with Ctrl, Alt or Super closes a click-opened menu again. The right Alt
   is AltGr on many layouts: a press that types text with it down narrows the menu (also with
   Ctrl down, as Windows reports AltGr as Ctrl+Alt); Ctrl, Super and left-Alt chords stay the
   app's. A right-Alt chord that types a character on a layout without AltGr goes to the menu
   too. Test `altgr_types_and_chords_pass`.
6. **A right-click in the view with a number field focused: did not hold.** The press itself
   clears the field's focus (Bevy's `click_to_focus` asks for the focus on every press, any
   button, and it is cleared at the window when nothing focusable is under it), so the menu
   has the keys and the field commits what was typed. The scenario now covers it: the Plane
   dialog's offset field with "30" typed, a right-click in the view, "zoom" typed: the menu is
   narrowed and the field says 30 mm; two Escapes close the menu and leave the dialog. (Checked
   without any change to the focus: it passes.)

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
  `menu-typed`, `menu-rows-shown`, `menu-no-match-shown`, and `hover-look` now knows the keyboard highlight. Pictures in `fix/`.
