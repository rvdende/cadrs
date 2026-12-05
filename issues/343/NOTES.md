# Issue #343: custom machines in the CAM catalogue

## The three questions

1. **What problem did they have, apart from the fix they suggest?** A machine set up once (a
   Haas TM-1P: its travel, rates and post settings) had to be set up again in every document:
   the catalogue is a function in `cadrs_cam::machine`, and a job only keeps a copy of the
   machine it was given. They also want to hand a machine to someone else.
2. **Does solving it serve what cadrs is?** Yes. The catalogue's machines are generic on
   purpose; a shop's own machine is data the user owns, like the library parts and the tool
   library, which are already files. The machine modelled as an assembly
   (`fixtures/cnc_machines.cadrs`, the Machine Builder) answers a different need: its axes and
   collisions. Its controller still starts from a catalogue machine, so it gains from this too.
3. **The best way in cadrs, and is that what they asked for?** What they asked: machines as
   files outside the source. JSON, as the tool library's export is (`cadrs-cam-tool-library`),
   one machine a file so one can be handed over. The app writes them (Save to my machines), so
   nobody has to write one by hand; a hand-written file may be short, the rest filled in from
   its controller's usual settings.

## What was built

- `Machine::to_json` / `from_json` (`cadrs_cam::machine`): `"format": "cadrs-cam-machine"`,
  `"version": 1`, then the machine's fields. A file is laid over a plain machine of its `kind`
  and `dialect`, so `builder`, `model`, `dialect` and `travel` are enough; the result is
  checked (`Machine::check`).
- `cadrs_app::user_machines`: the folder (`$CADRS_USER_MACHINES`, else
  `<data dir>/cadrs/machines`; a scenario's or headless run's own `machines/`; `/cadrs/machines`
  in the browser), read at start and when the Machine dialog opens; `catalogue()` is the built-in machines then the user's.
  The Machine dialog's list, the Machine Builder's controller list and MCP's `set_cam_machine`
  / `set_machine` (`catalogue_machine`) use it.
- Machine dialog: **Builder** and **Model** fields (a machine could not be named before),
  **Save to my machines**, and **Remove from my machines** for a saved one. A machine whose
  name isn't in the list (renamed, or from another computer) is listed first as itself, where
  the list used to show the first catalogue machine as chosen.
- A built-in machine's name can't be saved over; a saved machine of the same name is replaced.
- Texts in the twelve languages; `docs/src/features/cam-studio.md`.

## Tests

- `cadrs_cam`: `machine::tests` (every catalogue machine reads back; a short file is a whole
  machine; what is no machine says why).
- `cadrs_app`: `user_machines::tests` (a folder read, with a broken file; save, replace, reload,
  remove; file names).
- `cadrs_app_cam`: `dialogs::tests::a_machine_saved_to_my_machines_is_listed`.
- Scenario `cam_my_machines` (and its test, which reads the file written).

## Left out

- No file chooser to import a machine: a file is copied into the folder (read when the app
  starts and each time the Machine dialog opens).
- A machine from an assembly is saved without its axes (they belong to that document).
