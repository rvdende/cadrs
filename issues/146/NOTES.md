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
   - lanes: each Part Studio has one home among the providers reached and, for a machine that
     provides too, itself (rendezvous hashing, the same on every editor's machine); with *Also
     compute here* it is raced with this machine, so a quick edit isn't held up by the network;
     a provider not reached is skipped until it answers again;
   - the shared cache: a provider's kernel processes for others share a snapshot store of
     their own (apart from the provider's own, which they only read), and a request restores
     the Part Studio's latest one (a second editor's request is answered from the first's);
   - feature batches: of the independent features a rebuild computes side by side, those this
     machine's threads can't start at once go to the providers, with only the parts each reads,
     bodies and imported files once per connection, and only the changes coming back, checked
     here as local results are; nothing waits for them;
   - two flags, off by default, with their lists and status in Preferences › Feature flags.

## Design notes

- **Security.** Only peers on a provider's own list get in: anyone else's connection is closed
  at once with the reason, before any thread or process starts; turning Provide off closes
  theirs. Both ends must have the same release and geometry fingerprint (`Hello`). A provider
  runs no code from the requester; it builds features, as it would a document. What a peer
  sends is bounded: message lengths aren't trusted (`read_msg` grows as bytes come), files must
  match their hash and are capped, bodies kept are capped (`KnownBodies::MAX`), and a peer has
  at most `STREAMS_PER_PEER` kernel processes (and `MAX_SERVED` in all). The requester trusts a
  provider's whole rebuilds (same build, so the same geometry): the docs say to list only
  computers you trust.
- **Correctness.** A feature computed ahead elsewhere is checked by `ahead_valid` like a local
  one; an answer that isn't valid any more is recomputed here. A provider's whole rebuild is
  refused when it failed for want of what only this machine has (a Derived feature, a kernel
  failing whole), and this machine's is used.
- **Speed.** Racing means the first answer wins: quick edits are done locally, heavy ones and
  ones a provider has built before come from there. A batch sends out only what this machine's
  threads can't start, and never waits: an answer not in when a thread reaches its feature is
  computed here. Features shorter than twice the measured round trip stay here; the trip is
  measured from every answer, late ones too. A provider's second lane keeps feature batches
  flowing while its first lane races a whole rebuild. Kernel processes for others run at a
  lower priority (`nice`), so a coworker's own editing stays first on their machine.

## Limits, on purpose

- No browser build (no kernel process there).
- Feature batches only for features `ahead_ok` allows (blind extrudes of their own sketches),
  and not in Part Studios with derived parts or sheet metal (their state is large and rarely
  worth the trip). Everything else goes whole.
- Named kernel tasks (a feature's stage, display levels, section caps, CAM models, interference
  checks, imports and file exports) run here: each is quick next to a rebuild, or reads this
  machine's files.
- A Stop reaches rebuilds and projections, so a lane that lost a race stops; an export has
  no stop in the kernel and runs to its end (a STEP export is rarely raced long).

## How it was tested

- `cargo test -r -p cadrs_net --test compute`: three nodes over real iroh with no relay. It
  covers a rebuild done on a workstation, the same as locally; a second editor's rebuild
  answered from the first's snapshot; racing; refusal by allow-list (the connection closed with
  the reason, nothing started); work coming home when a provider stops; two workstations each
  doing the Part Studios whose home they are; and feature batches computed by the workstations
  and taken, with a third peer listed that is never there and no edit waiting for it.
- `cargo test -r -p cadrs_core --lib`: features and bodies sent before go as references; an
  in-process stand-in peer, through the wire's encoding, gives the same parts as computing in
  order; a peer of another release or build is refused before a kernel process starts; a
  message's length isn't trusted; each Part Studio has one home, the same whichever machine
  asks, and a peer not reached is home to none.
- `cargo test -r -p cadrs_core --test kernel_process`: the kernel process still builds and
  survives a crash.
- `scenarios/p2p_compute_flags.ron`: the two flags in Preferences. The rows appear under them, a
  mistyped ID is refused, and the lists are kept. Screenshots are in `fix/`.
