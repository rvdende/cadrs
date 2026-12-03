# Computing on other computers (P2P compute)

*Experimental: both settings are feature flags, off unless you turn them on.*

A heavy Part Studio can take a while to rebuild on a laptop. With P2P compute, cadrs sends that
work to other computers running cadrs: a workstation under the desk, a colleague's computer, or
a few computers a team shares. The parts come back and show as if they were built locally.

Two flags in **Preferences › Feature flags** turn it on:

| Flag | On this computer | Under it |
| --- | --- | --- |
| **P2P Compute Use** | Rebuilds, exports and drawing views also go to the computers listed. | **Compute on**: their cadrs IDs. **Also compute here** (on by default). |
| **P2P Compute Provide** | This computer does the geometry work of the computers listed, while cadrs is online. | This computer's **cadrs ID**, to give the others. **Compute for**: their cadrs IDs. |

Both need cadrs online (the network button at the top). Both lists take up to 16 cadrs IDs,
separated by commas. The **Status** line shows which computers are connected, where the last
job was done, and how many computers this one is computing for.

## Setting it up

1. On the computer that will do the work, turn on **P2P Compute Provide** and copy its cadrs ID.
2. On your computer, turn on **P2P Compute Use**, paste that ID under **Compute on**, and copy
   your own cadrs ID (**Preferences › Collaboration**).
3. Back on the first computer, paste your ID under **Compute for**.

Two people who each want the other's help both turn on both flags and list each other.

## What happens to a rebuild

- **Each Part Studio has a home.** Every Part Studio goes to the same computer on the list, every
  time, and on every editor's machine: the choice comes from the Part Studio itself, not from who
  is asking. That computer keeps what it worked out, so the next edit there, or another editor's
  rebuild of the same Part Studio, starts from it. Part Studios with different homes rebuild at
  the same time.
- **Never slower than working alone.** With **Also compute here** on, your computer works on the
  same rebuild at the same moment, and the first answer is used. A quick edit finishes locally
  while the other computer is still reading it. A heavy one, or one the other computer has
  already built, comes back from there first. With it off, your computer rests. The work comes
  back to it when no computer on the list can take it.
- **Independent features are spread out.** Features that don't depend on each other (blind
  extrudes of their own sketches, side by side in the feature list) are computed in parallel.
  Some of them go to every computer on the list while your computer does the rest. A feature
  whose answer hasn't come by the time your computer has finished its own share is computed
  locally too, and the late answer is dropped.
- **Checked like local work.** What comes back from another computer goes through the same
  check as a result computed locally ahead of its turn: it is used only if nothing it read has
  changed since. A wrong or stale answer costs a recompute, never a wrong part.

## What crosses the network

Only what the other computer needs, and only once:

- **Features** go whole the first time. After that, only the edited ones go whole; the rest are
  sent as references.
- **For a feature computed elsewhere**, only the parts it touches go, with their bodies. Each
  body is sent once per connection. Only what the feature changed comes back.
- **Meshes** come back once per connection, and a pattern's copies come back as positions.
- Everything travels over cadrs's peer-to-peer connections, encrypted end to end. A computer
  computes only for the cadrs IDs it lists, and only while its flag is on: turning it off closes
  their connections.
- Both computers must be running the same cadrs release. They check this when they connect, and
  refuse to work together if their geometry could differ.

## For a team

- **Two people working on one document**, each building their part: both turn on both flags
  and list each other. Each Part Studio has its home on one of the two computers, so each
  person's edits are built where that Part Studio's results already are. Both computers race
  every job, so neither waits on the other.
- **A team spread across the world** (200 ms or more between computers): with **Also compute
  here** on, a quick edit is finished locally before the network could answer. Long rebuilds,
  and Part Studios someone else already built, are where the other computers win. Features
  that took less than about twice the time of a trip to the other computer stay local; cadrs
  measures that trip as it goes.
- **Many editors, many computers:** every editor lists the same computers. A Part Studio then
  has the same home for all of them, and that computer's saved results serve everyone.

## Limits

- The browser version can't use or provide P2P compute: it has no separate geometry process.
- Feature batches go out only for blind extrudes of their own sketches, in Part Studios without
  derived parts or sheet metal. Every other feature is computed where its whole rebuild is.
- Debugging aids: `CADRS_COMPUTE_WHOLE=0` keeps whole rebuilds local and sends out only
  feature batches. `CADRS_OFFLOAD_WAIT_MS=<ms>` waits that long for other computers' answers
  before computing those features locally. `CADRS_PROFILE=1` logs how many features of each
  batch came from other computers.
