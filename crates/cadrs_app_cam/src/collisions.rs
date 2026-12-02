//! What each toolpath runs into, shown on its row in the CAM tree as a toolpath that couldn't
//! be calculated is: red, with why. Once a studio's toolpaths are calculated, each setup's run
//! is simulated off the frame's thread as Verify does ([`program::collision_problems`]: the
//! tool or its holder in the workholding, a rapid into the stock, the holder meeting the
//! stock), and again whenever they change. (A program that collides isn't one to find out
//! about at the machine: the post asks before it writes one, [`super::export`].)

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError};

use bevy::prelude::*;
use cadrs_core::cam::{CamId, program};
use cadrs_core::ids::ElementId;
use cadrs_ui::i18n::tr_with;

use super::Computed;

/// Each operation's collisions, as message keys.
type Found = HashMap<CamId, Vec<&'static str>>;

/// A check under way: what it is for (the tab and the toolpaths' generation), and where its
/// result comes.
type Running = ((ElementId, u64), Mutex<Receiver<Found>>);

/// The collisions of the active CAM Studio's toolpaths.
#[derive(Resource, Default)]
pub struct Collisions {
    found: Found,
    /// What `found` was worked out for: the tab and the toolpaths' generation.
    checked: Option<(ElementId, u64)>,
    /// The check under way, and what for.
    running: Option<Running>,
}

impl Collisions {
    /// Why the operation `op` (named `name`) can't be run as it is, a line for each kind of
    /// collision; None when it runs clear (or hasn't been checked yet).
    pub fn problem(&self, op: CamId, name: &str) -> Option<String> {
        let kinds = self.found.get(&op)?;
        Some(
            kinds
                .iter()
                .map(|k| tr_with(k, &[("operation", name)]))
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }
}

/// Takes a finished check, and starts one where the toolpaths have changed since the last.
pub fn check(world: &mut World) {
    // A check finished.
    let got = world
        .resource_mut::<Collisions>()
        .running
        .take()
        .map(|(key, mut rx)| {
            let taken = rx.get_mut().map(|r| r.try_recv());
            match taken {
                Ok(Ok(found)) => Ok((key, found)),
                Ok(Err(TryRecvError::Empty)) => Err((key, rx)),
                // (The worker stopped: nothing known, and not tried again for these toolpaths.)
                _ => Ok((key, Found::default())),
            }
        });
    match got {
        Some(Ok((key, found))) => {
            let mut c = world.resource_mut::<Collisions>();
            (c.found, c.checked) = (found, Some(key));
        }
        Some(Err(still)) => {
            world.resource_mut::<Collisions>().running = Some(still);
            return;
        }
        None => {}
    }
    // (The studio is copied for the worker only once there is something to check: this runs
    // every frame.)
    let Some(element) = super::active_cam_id(world) else {
        return;
    };
    let computed = world.resource::<Computed>();
    if computed.busy() {
        return;
    }
    let key = (element, computed.generation);
    if world.resource::<Collisions>().checked == Some(key) {
        return;
    }
    let Some((_, cam)) = super::active_cam_owned(world) else {
        return;
    };
    let paths = computed.paths();
    let Some(parts) = cadrs_app::parts::studio_parts(world, element) else {
        return;
    };
    if paths.is_empty() {
        let mut c = world.resource_mut::<Collisions>();
        (c.found, c.checked) = (Found::default(), Some(key));
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let started = cadrs_core::background::spawn("cam-collisions", move || {
        let mut found = Found::default();
        for job in cam.jobs.iter().filter(|j| !j.suppressed) {
            for setup in job.setups.iter().filter(|s| !s.suppressed) {
                let Ok(run) = program::setup_run(&cam, job, setup, &parts, &paths, None) else {
                    continue;
                };
                for (k, what) in program::collision_problems(&cam, job, setup, &run, &parts, &paths)
                {
                    if let Some(o) = run.ops.get(k) {
                        found.entry(o.id).or_default().push(what);
                    }
                }
            }
        }
        let _ = tx.send(found);
    });
    if started.is_ok() {
        world.resource_mut::<Collisions>().running = Some((key, Mutex::new(rx)));
    }
}
