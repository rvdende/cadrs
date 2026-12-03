# #146 P2P compute: plan

Two feature flags (Preferences › Feature flags), both off by default:

- **P2P Compute Use**: this machine's kernel work goes to peers that compute for it.
- **P2P Compute Provide**: this machine computes for the peers it lists.

The aim is speed on very heavy documents. Work is split by what depends on what and spread
over this machine and many providers. Only what a provider lacks is sent, results come back as
fast as they can, and several people editing one document get their results from the same
providers.

## Pieces (one pull request)

- [x] **Transport.** An iroh protocol of its own (`cadrs/kernel/1`): encrypted, dialled by cadrs
  ID, refused unless the user's flag is on and the caller is on the allow-list. A greeting
  (`Hello`: the release and `CADRS_GEOMETRY_FINGERPRINT`) means both ends build the same
  geometry. The kernel-process protocol (`rebuild::process`) runs over it unchanged, through a
  loopback socket on each machine. Where no provider can be reached, refuses or is lost, the work
  goes to this machine's kernel and the provider is tried again later. A crash there doesn't
  poison a feature here.
- [x] **Only what is needed, once.**
  - Features already sent on a connection go as references (id and content hash).
  - Bodies sent for features computed elsewhere go once per connection (by hash).
  - The app's files (imports, pictures) go once per connection, as today.
  - Results: meshes once per connection, a pattern's copies as poses (as today); a feature
    computed elsewhere sends back only what it changed.
- [x] **Provider cache, shared.** A provider's kernels keep their results in a store of its own,
  keyed by content (feature chain key and geometry fingerprint), shared by all of its clients and
  kept across reconnects and restarts. Two editors of one document asking the same provider get
  the second answer from the first's work (also when their lists differ: the Part Studio's
  latest snapshot is the starting point).
- [x] **Several providers at once (lanes).** The kernel worker becomes lanes: this machine's
  kernel process, and one per connected provider. Each Part Studio is pinned to a lane by
  rendezvous hashing of a key that is the same on every editor's machine. Every editor then
  sends a studio to the same provider, and its cache stays warm. Studios rebuild side by side.
  Progress, partial parts and Stop are per rebuild, not one global.
- [x] **Feature batches spread out.** A rebuild already plans which features depend on which
  (`plan_ahead`) and computes the independent ones side by side (`compute_ahead`). Those batches
  go to the providers too, on a second lane each. A provider is sent the parts each feature
  touches, not the whole state, and their bodies only when it doesn't have them already (bodies
  by content hash). What comes back is checked and merged as a local fork's is.
- [x] Preferences, the status of where work goes, documentation, translations, tests (unit,
  two nodes over local iroh, the app's scenario), proof.
