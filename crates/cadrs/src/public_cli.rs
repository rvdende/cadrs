//! Public documents ([`cadrs_net::public`]) from the command line, with no window:
//!
//! - `cadrs --public-list [--search <text>]` lists what is published: id, revision, when it was
//!   published (UTC), stars, name and owner. `--search` keeps the documents with the text in
//!   their name, description or owner's name.
//! - `cadrs --public-search <text> [--hops <n>] [--limit <n>]` searches the network: the query
//!   goes to the peers this one knows, and from each of them on to peers of theirs, `--hops`
//!   peers deep (4; [`cadrs_net::public::search`]). What is found is printed as it arrives:
//!   the document, how many hops away it was found and how many peers are said to keep it.
//!   Only peers with the second public protocol answer; the list above asks the first.
//! - `cadrs --public-download <id or name> [--out <file or folder>]` fetches a document's
//!   listed revision and writes it as a `.cadrs` file (the app's Export ▸ cadrs document), to
//!   open with `cadrs <file>` or import in the app. A document is named by its id, the start
//!   of its id, or its name.
//!
//! They ask the seeds (and `--peer <cadrs ID>`s) rather than join the public room: a command
//! that runs for seconds has nothing to say in it. The identity and what was
//! fetched live in `--data-dir`, else `CADRS_DATA_DIR`, else `public-cli` next to the app's
//! documents (`~/.local/share/cadrs/public-cli`), never the app's own, so it runs beside the
//! app as a peer of its own. `--wait <seconds>` is how long to wait for the seeds (15).

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use cadrs_core::collab::Snapshot;
use cadrs_core::{DocumentMeta, Store};
use cadrs_net::bevy_iroh::iroh::{EndpointAddr, EndpointId};
use cadrs_net::bevy_iroh::{Iroh, IrohTask};
use cadrs_net::public::{
    self, Catalog, Listing, PublicDoc, PublicEnabled, PublicPeers, RevisionFetch, Search, Shared,
};

/// How long to wait for the seeds' catalogs, unless `--wait` says.
const WAIT: f64 = 15.0;
/// How long a revision may take with nothing arriving.
const STALLED: f64 = 60.0;

enum Ask {
    List { search: Option<String> },
    Search { text: String, hops: u8, limit: u16 },
    Download { which: String, out: Option<PathBuf> },
}

pub struct Public {
    dir: PathBuf,
    peers: Vec<String>,
    wait: f64,
    ask: Ask,
}

/// `Some` when the arguments ask for the public documents.
pub fn parse(args: &[String]) -> Option<Result<Public, String>> {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let (list, search, download) = (
        has("--public-list"),
        has("--public-search"),
        has("--public-download"),
    );
    if !list && !search && !download {
        return None;
    }
    Some(parse_asked(args, list, search, download))
}

fn parse_asked(
    args: &[String],
    list: bool,
    searching: bool,
    download: bool,
) -> Result<Public, String> {
    if [list, searching, download].iter().filter(|x| **x).count() > 1 {
        return Err("one of --public-list, --public-search and --public-download".into());
    }
    let mut dir = std::env::var_os("CADRS_DATA_DIR").map(PathBuf::from);
    let (mut peers, mut wait) = (Vec::new(), WAIT);
    let (mut search, mut which, mut out) = (None, None, None);
    let (mut text, mut hops, mut limit) = (None, public::DEFAULT_HOPS, 20u16);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |what: &str| it.next().cloned().ok_or(format!("{a} needs {what}"));
        match a.as_str() {
            "--public-list" => {}
            "--public-download" => which = Some(value("a document's id or name")?),
            "--search" if list => search = Some(value("the text to look for")?),
            "--public-search" => text = Some(value("the text to look for")?),
            "--hops" if searching => {
                let v = value("a number of hops")?;
                hops = v
                    .parse()
                    .ok()
                    .filter(|h| (1..=public::MAX_HOPS).contains(h))
                    .ok_or(format!("--hops {v}: from 1 to {}", public::MAX_HOPS))?;
            }
            "--limit" if searching => {
                let v = value("a number of documents")?;
                limit = v
                    .parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or(format!("--limit {v}: not a number of documents"))?;
            }
            "--out" if download => out = Some(PathBuf::from(value("a file or a folder")?)),
            "--data-dir" => dir = Some(PathBuf::from(value("a folder")?)),
            "--wait" => {
                let v = value("a number of seconds")?;
                wait = v
                    .parse()
                    .ok()
                    .filter(|w: &f64| w.is_finite() && *w > 0.0)
                    .ok_or(format!("--wait {v}: not a number of seconds"))?;
            }
            "--peer" => {
                let p = value("a cadrs ID")?;
                if p.parse::<EndpointId>().is_err() {
                    return Err(format!("--peer {p}: not a cadrs ID"));
                }
                peers.push(p);
            }
            other => {
                let (what, own) = if list {
                    ("--public-list", "--search, ")
                } else if searching {
                    ("--public-search", "--hops, --limit, ")
                } else {
                    ("--public-download", "--out, ")
                };
                return Err(format!(
                    "{other}: {what} takes only {own}--data-dir, --peer and --wait"
                ));
            }
        }
    }
    let dir = dir
        .or_else(|| {
            Store::default_root().map(|r| r.parent().map_or(r.clone(), |p| p.join("public-cli")))
        })
        .ok_or("No data dir: give one with --data-dir")?;
    let ask = match (which, text) {
        (Some(which), _) => Ask::Download { which, out },
        (None, Some(text)) => Ask::Search { text, hops, limit },
        (None, None) => Ask::List { search },
    };
    Ok(Public {
        dir,
        peers,
        wait,
        ask,
    })
}

/// The command under way.
#[derive(Resource)]
struct Job {
    ask: Ask,
    dir: PathBuf,
    wait: f64,
    started: Option<f64>,
    /// Catalogs asked for, and how many came.
    catalogs: Vec<IrohTask<Result<Catalog, String>>>,
    answered: usize,
    errors: Vec<String>,
    /// The revision on its way, the bytes it had and when it last had more.
    fetch: Option<(RevisionFetch, Listing, u64, f64)>,
    /// The search under way, and how many documents it has found.
    search: Option<(Search, usize)>,
}

pub fn run(p: Public) -> AppExit {
    if let Err(e) = std::fs::create_dir_all(&p.dir) {
        eprintln!("cannot use {}: {e}", p.dir.display());
        return AppExit::from_code(2);
    }
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(Duration::from_secs_f64(
            1.0 / 30.0,
        ))),
        // The command's answer is its output: only what went wrong beside it.
        bevy::log::LogPlugin {
            level: bevy::log::Level::ERROR,
            ..default()
        },
    ));
    let shared = Shared::default();
    shared.open(p.dir.join("public"), public::unix_now());
    app.insert_resource(shared);
    // Not in the public room (see the module's notes): the seeds are asked directly.
    app.insert_resource(PublicEnabled(false))
        .insert_resource(PublicPeers(PublicPeers::seeds(&p.peers)));
    app.add_plugins(cadrs_net::NetPlugin {
        identity: Some(p.dir.join(cadrs_net::IDENTITY_FILE)),
        display_name: "cadrs".into(),
        relays: Default::default(),
        autostart: true,
    });
    if !app.world().contains_resource::<Iroh>() {
        eprintln!(
            "cannot go online: {}",
            app.world()
                .get_resource::<cadrs_net::bevy_iroh::StartError>()
                .map_or("unknown error", |e| e.0.as_str())
        );
        return AppExit::from_code(1);
    }
    app.insert_resource(Job {
        ask: p.ask,
        dir: p.dir,
        wait: p.wait,
        started: None,
        catalogs: Vec::new(),
        answered: 0,
        errors: Vec::new(),
        fetch: None,
        search: None,
    })
    .add_systems(Update, step);
    app.run()
}

fn step(world: &mut World) {
    let now = world
        .resource::<Time<bevy::time::Real>>()
        .elapsed_secs_f64();
    let shared = world.resource::<Shared>().clone();
    if matches!(world.resource::<Job>().ask, Ask::Search { .. }) {
        return step_search(world);
    }
    // First the catalogs: every seed's, and every peer's this command heard of before.
    if world.resource::<Job>().started.is_none() {
        let iroh = world.resource::<Iroh>();
        let me = iroh.id();
        let mut ask: Vec<EndpointAddr> = world.resource::<PublicPeers>().0.clone();
        for id in shared.lock().remembered() {
            if !ask.iter().any(|a| a.id == id) {
                ask.push(EndpointAddr::new(id));
            }
        }
        let mut seen = HashSet::new();
        let tasks: Vec<_> = ask
            .into_iter()
            .filter(|a| a.id != me && seen.insert(a.id))
            .map(|a| public::start_catalog(iroh, a))
            .collect();
        let mut job = world.resource_mut::<Job>();
        job.started = Some(now);
        job.catalogs = tasks;
    }
    let mut job = world.resource_mut::<Job>();
    let mut arrived = Vec::new();
    job.catalogs.retain_mut(|t| match t.try_take() {
        None => true,
        Some(r) => {
            arrived.push(r);
            false
        }
    });
    for r in arrived {
        match r {
            Ok(catalog) => {
                job.answered += 1;
                let mut state = shared.lock();
                if state
                    .directory
                    .merge(&catalog, public::unix_now())
                    .changed()
                {
                    state.changed();
                }
            }
            Err(why) => job.errors.push(why),
        }
    }
    let waited = now - job.started.unwrap_or(now);
    if job.fetch.is_none() && !job.catalogs.is_empty() && waited < job.wait {
        return;
    }
    if job.fetch.is_none() {
        // Nobody answered: what an earlier run heard is still worth showing, said as such.
        if job.answered == 0 {
            let why = job.errors.first().cloned().unwrap_or("no answer".into());
            if shared.lock().directory.is_empty() {
                eprintln!("No seed answered ({why}): nothing to show.");
                return exit(world, 1);
            }
            eprintln!("No seed answered ({why}): this is what was heard before.");
        }
        let docs = shared.lock().directory.docs("");
        match &world.resource::<Job>().ask {
            Ask::List { search } => {
                list(docs, search.as_deref());
                return exit(world, 0);
            }
            Ask::Search { .. } => unreachable!("searched in step_search"),
            Ask::Download { which, .. } => {
                let listing = match find(&docs, which) {
                    Ok(l) => l,
                    Err(why) => {
                        eprintln!("{why}");
                        return exit(world, 1);
                    }
                };
                match public::fetch(world, &listing.key()) {
                    Ok(f) => world.resource_mut::<Job>().fetch = Some((f, listing, 0, now)),
                    Err(why) => {
                        eprintln!("cannot fetch {}: {why}", listing.name);
                        return exit(world, 1);
                    }
                }
            }
        }
    }
    let mut job = world.resource_mut::<Job>();
    let Some((fetch, listing, had, at)) = job.fetch.as_mut() else {
        return;
    };
    let got = fetch.received();
    if got > *had {
        (*had, *at) = (got, now);
    }
    let result = match fetch.poll(&shared) {
        Some(r) => r,
        None if now - *at > STALLED => Err(format!("nothing arrived for {STALLED} s")),
        None => return,
    };
    let listing = listing.clone();
    let code = match result.and_then(|bytes| write(&job, &listing, &bytes)) {
        Ok(path) => {
            println!("{}", path.display());
            0
        }
        Err(why) => {
            eprintln!("cannot download {}: {why}", listing.name);
            1
        }
    };
    exit(world, code);
}

/// A search of the network: started once the peers to ask are known (a frame after the
/// start), then what it finds printed as it comes, until every peer asked has answered.
fn step_search(world: &mut World) {
    if world.resource::<Job>().search.is_none() {
        let Ask::Search { text, hops, limit } = &world.resource::<Job>().ask else {
            return;
        };
        let (text, hops, limit) = (text.clone(), *hops, *limit);
        // (The node's systems note the peers to ask in the first frame.)
        if world.resource::<Time>().elapsed_secs_f64() == 0.0 {
            return;
        }
        match public::search(world, &text, limit, hops) {
            Ok(s) => world.resource_mut::<Job>().search = Some((s, 0)),
            Err(why) => {
                eprintln!("cannot search: {why}");
                return exit(world, 1);
            }
        }
    }
    let mut job = world.resource_mut::<Job>();
    let Some((search, count)) = job.search.as_mut() else {
        return;
    };
    for f in search.poll() {
        *count += 1;
        let l = &f.listing;
        println!(
            "{}  rev {:<3} {}  ★{:<3} {}  ({})  {} hop(s), {} keeping it",
            l.document,
            l.revision,
            when(l.published),
            f.stars,
            l.name,
            if l.owner_name.is_empty() {
                &l.owner
            } else {
                &l.owner_name
            },
            f.hops,
            f.sources.len(),
        );
    }
    if search.finished() {
        let (found, reached) = (*count, search.reached());
        eprintln!("{found} found; {reached} peer(s) answered");
        if reached == 0 {
            eprintln!(
                "No peer answered the search: it needs peers with the second public \
                 protocol (cadrs --public-list asks the first)."
            );
        }
        exit(world, 0);
    }
}

fn exit(world: &mut World, code: u8) {
    world.write_message(AppExit::from_code(code));
}

fn when(t: i64) -> String {
    let t = cadrs_core::time::DateTime::from_timestamp(t, 0);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        t.year, t.month, t.day, t.hour, t.minute
    )
}

/// One line a document: id, revision, published, stars, name, owner.
fn line(d: &PublicDoc) -> String {
    let l = &d.listing;
    format!(
        "{}  rev {:<3} {}  ★{:<3} {}  ({})",
        l.document,
        l.revision,
        when(l.published),
        d.stars,
        l.name,
        if l.owner_name.is_empty() {
            &l.owner
        } else {
            &l.owner_name
        }
    )
}

fn list(mut docs: Vec<PublicDoc>, search: Option<&str>) {
    if let Some(text) = search {
        let text = text.to_lowercase();
        docs.retain(|d| {
            let l = &d.listing;
            [&l.name, &l.description, &l.owner_name]
                .iter()
                .any(|s| s.to_lowercase().contains(&text))
        });
    }
    // The newest first, as the documents page lists them.
    docs.sort_by_key(|d| std::cmp::Reverse(d.listing.published));
    println!("{} public document(s)", docs.len());
    for d in &docs {
        println!("{}", line(d));
    }
}

/// The document `which` names: by its id, else the start of its id, else its name, else a part
/// of its name. Several by one of these is an error that lists them.
fn find(docs: &[PublicDoc], which: &str) -> Result<Listing, String> {
    let want = which.to_lowercase();
    let id = |d: &PublicDoc| d.listing.document.to_string().to_lowercase();
    let name = |d: &PublicDoc| d.listing.name.to_lowercase();
    let by: [&dyn Fn(&PublicDoc) -> bool; 4] = [
        &|d| id(d) == want,
        &|d| id(d).starts_with(&want),
        &|d| name(d) == want,
        &|d| name(d).contains(&want),
    ];
    for matches in by {
        let found: Vec<&PublicDoc> = docs.iter().filter(|d| matches(d)).collect();
        match found.as_slice() {
            [] => {}
            [one] => return Ok(one.listing.clone()),
            many => {
                return Err(format!(
                    "{which}: {} public documents match, name one by its id:\n{}",
                    many.len(),
                    many.iter().map(|d| line(d)).collect::<Vec<_>>().join("\n")
                ));
            }
        }
    }
    Err(format!(
        "{which}: no public document has that id or name (cadrs --public-list lists them)"
    ))
}

/// The revision as a `.cadrs` file: at `--out` if it names a file, in it if it names a folder
/// (the working directory without one), under the document's name and never over a file there.
fn write(job: &Job, listing: &Listing, bytes: &[u8]) -> Result<PathBuf, String> {
    let Ask::Download { out, .. } = &job.ask else {
        return Err("not a download".into());
    };
    let doc = cadrs_core::collab::unpack::<Snapshot>(bytes)?.install()?;
    let mut meta = DocumentMeta::new(
        if listing.owner_name.is_empty() {
            &listing.owner
        } else {
            &listing.owner_name
        },
        listing.published,
    );
    meta.description = listing.description.clone();
    let named = |dir: &std::path::Path| {
        cadrs_core::export::unique_path_ext(
            dir,
            &cadrs_core::export::sanitize(&listing.name),
            "cadrs",
        )
    };
    let path = match out {
        Some(p) if p.is_dir() => named(p),
        Some(p) => p.clone(),
        None => named(std::path::Path::new(".")),
    };
    // (The document's imported files are in the cache now: the store is asked for none.)
    cadrs_core::native::export(&path, &doc, &meta, &Store::new(job.dir.join("documents")))?;
    Ok(path)
}
