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
   - lanes: each Part Studio has one home among the providers reached (rendezvous hashing, the
     same on every editor's machine); with *Also compute here* it is raced with this machine, so
     a quick edit isn't held up by the network; without it, this machine starts too when the
     home hasn't answered by a deadline; a provider not reached is skipped until it answers
     again. Two coworkers who list each other each ask the other for every Part Studio and race
     their own: the one a coworker edits comes from their machine, which has it ready;
   - the shared cache: a provider's kernel processes for others share a snapshot store of
     their own (apart from the provider's own, which they only read), and a request restores
     the Part Studio's latest one (a second editor's request is answered from the first's);
   - split by dependency: a rebuild computes side by side the features that don't depend on
     each other (blind extrudes, Booleans, Transforms moving parts); each waits only for the
     ones before it that change or make a part it reads, or can reach near its body
     (`plan_ahead`), and every result is checked against what it read before it is used;
   - feature batches: of those, the ones this machine's threads can't start at once go to the
     providers, with only the parts each reads,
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
  one; an answer that isn't valid any more is recomputed here. A provider's rebuild is refused
  when a Derived feature failed there (its source may be another of this person's documents),
  and a failed export or drawing view, or its kernel failing, is no answer: this machine's is
  used. Exports and drawing views with a Derived feature, and assemblies' drawing views, stay
  here. The geometry fingerprint names the target (Linux and Windows builds made on one host
  don't pass for each other).
- **Speed.** Racing means the first answer wins: quick edits are done locally, heavy ones and
  ones a provider has built before come from there. A batch sends out only what this machine's
  threads can't start, and never waits: an answer not in when a thread reaches its feature is
  computed here. Features shorter than twice the measured round trip stay here; the trip is
  measured from every answer, late ones too. A provider's second lane keeps feature batches
  flowing while its first lane races a whole rebuild. Kernel processes for others run at a
  lower priority (`nice`, Unix), so a coworker's own editing stays first on their machine.
  Features sent out go without the meshes of the parts they read. An edit restores the
  Part Studio's latest snapshot only into a session that has nothing of it.
  - A peer's win stops the peer lanes, not this machine's: it finishes (so the tasks only it
    does find the Part Studio built) unless a newer job comes; then a job a peer already
    answered stops.
  - A thread waits for a sent feature's answer when it should come before the thread could
    build it (by the trip and what it took last time), at most ~⅝ of building it.
  - The trip is measured in the app from every answer and sent to the kernel process when it
    moves by a quarter (an answer after the rebuild's reply no longer reaches that process).
  - A provider's served kernel sends no parts for a stopped rebuild (a loser's meshes aren't
    downloaded or decoded).
  - The shared mesh cache is found by mesh size (O(1) per mesh, not a scan of thousands).
- **Coworkers.** With Provide on and someone allowed, a machine's own kernel writes its
  snapshot 200 ms after a rebuild (not 3 s idle), so a peer's request for what was just built
  there finds it.
- **Full rebuild.** `rebuild::clear_cache` tells peers' kernel processes (`Configure`'s
  `cleared_ms_ago`): their session starts afresh, and their `ServedStore` reads no snapshot
  made before it.
- **Crashes.** A feature that crashed any lane's kernel is told to every connection
  (`CRASHED_ON`), so a provider isn't made to crash on it at every edit.
- **Trust.** A peer's kernel can't make this machine send work on (`Event::Offload` from a
  peer is ignored).
- **Fourth review.** A provider saves its own work soon only while a requester is connected,
  and doesn't rewrite a snapshot it wrote lately (`BlobStore::has`); a rebuild or batch answer
  the Stop reached as it finished isn't sent; a race with no peer uses the job's own stop (no
  extra stop latency with P2P off); a cache clear is a counter (a slow link can't repeat one);
  a Transform whose moved parts share an operation with parts not sent stays here; a peer's
  answer counts as one only once taken.

## Limits, on purpose

- No browser build (no kernel process there).
- Feature batches only for features `reuse_ok` allows (blind extrudes of their own sketches,
  Booleans, Transforms moving parts), and not in Part Studios with derived parts or sheet
  metal (their state is large and rarely worth the trip). Everything else goes whole.
- Named kernel tasks (a feature's stage, display levels, section caps, CAM models, interference
  checks, imports and file exports) run here: each reads this machine's session or files. When
  a provider's rebuild was used, the first of them rebuilds the Part Studio here.
- Patterns, fillets, chamfers and shells go with their whole rebuild: they pick faces and
  edges, and `ahead_valid` can't yet tell from a picked face whether an earlier feature in the
  run changed it (they need the faces' owners checked, #146's next step).
- Each requester has kernel processes of its own on a provider; they share its snapshots, not
  a session. Two editors asking for the same edit at once compute it twice there. Its limits
  are fixed (4 per requester, 12 in all, 15 idle minutes), not scaled to its memory.
- Compute works only between the same build on the same kind of system (the geometry
  fingerprint names the target): Linux, Windows and the two Macs can't compute for each other,
  as their floating-point results may differ. Deterministic geometry across targets would end
  that.
- Features and files a provider was sent are known per connection: after a reconnect (a list
  changed, the network dropped, 15 idle minutes) they are sent again, and each of a peer's two
  lanes sends its own. A lasting content-addressed store on the provider would end that.
- A Stop reaches rebuilds and projections, so a lane that lost a race stops; an export has
  no stop in the kernel and runs to its end (a STEP export is rarely raced long).

## How much faster

The network test builds twelve perforated plates (a 120 mm square with 144 holes each, none
reading another) on a laptop and two workstations, each given one thread, on one 12-thread
machine over local iroh:

| | Time |
| --- | --- |
| Here alone | 6.44 s |
| With two workstations (7 of 12 plates computed there) | 3.19 s |

Each machine has one thread, so this shows the work spreading, not a faster machine. A real
workstation with more cores than the laptop gains more.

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
