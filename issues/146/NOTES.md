# #146 P2P compute: notes

## The three questions

1. **The problem.** A heavy document rebuilds slowly on the computer in front of you, while
   other computers nearby, or a teammate's, sit idle. The issue asks for kernel work to go to
   other peers. The user who owns cadrs's direction added: speed on very heavy documents, work
   split by dependency and spread over many providers, only what is needed sent and cached on
   the far side, results back fast, and good experiences both for two coworkers helping each
   other and for a team 200 ms apart.
2. **Does it fit.** Yes. It is peer to peer (no server, no account), it keeps documents with
   their people (a provider computes only what it is sent, for the IDs it lists), and it is
   built for the scale cadrs aims at: nothing in it assumes one machine or one editor.
3. **The way.** The kernel already runs in a process of its own with a message protocol. That
   protocol now also runs over an iroh connection to another peer's kernel process, so nearly
   everything the app does with its kernel can happen elsewhere unchanged. On top of that:
   - lanes: each Part Studio is pinned to one provider (rendezvous hashing, the same on every
     editor's machine), and raced with this machine so the network never makes work slower;
   - the shared cache: a provider's kernel processes share its snapshots, and a request
     restores the Part Studio's latest one (a second editor's request is answered from the
     first's);
   - feature batches: the independent features a rebuild computes side by side go partly to
     the providers, with only the parts each reads, bodies once per connection, and only the
     changes coming back, checked here as local results are;
   - two flags, off by default, with their lists and status in Preferences › Feature flags.

## Design notes

- **Security.** Only peers on a provider's own list get in; turning Provide off closes their
  connections. Both ends must have the same release and geometry fingerprint (`Hello`). A
  provider runs no code from the requester; it builds features, as it would a document.
- **Correctness.** A peer's whole rebuild is a whole answer (the same as here, by the
  fingerprint). A feature computed ahead elsewhere is checked by `ahead_valid` like a local one;
  an answer that isn't valid any more is recomputed here.
- **Speed.** Racing means the first answer wins: quick edits are done locally, heavy ones and
  ones a provider has built before come from there. Features shorter than twice the measured
  round trip stay here. A provider's second lane keeps feature batches flowing while its first
  lane races a whole rebuild.

## Limits, on purpose

- No browser build (no kernel process there).
- Feature batches only for features `ahead_ok` allows (blind extrudes of their own sketches),
  and not in Part Studios with derived parts or sheet metal (their state is large and rarely
  worth the trip). Everything else goes whole.
- A provider's kernel processes per caller are bounded (`MAX_SERVED`), and so are the bodies one
  keeps (`KnownBodies::MAX`, then it asks for them again).

## How it was tested

- `cargo test -r -p cadrs_net --test compute`: three nodes over real iroh with no relay. It
  covers a rebuild done on a workstation, the same as locally; a second editor's rebuild
  answered from the first's snapshot; racing; refusal by allow-list; work coming home when a
  provider stops; two workstations at once; and feature batches computed by the workstations
  and taken.
- `cargo test -r -p cadrs_core --lib`: features and bodies sent before go as references; an
  in-process stand-in peer, through the wire's encoding, gives the same parts as computing in
  order.
- `cargo test -r -p cadrs_core --test kernel_process`: the kernel process still builds and
  survives a crash.
- `scenarios/p2p_compute_flags.ron`: the two flags in Preferences. The rows appear under them, a
  mistyped ID is refused, and the lists are kept. Screenshots are in `fix/`.
