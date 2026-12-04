//! Feature flags (Preferences › Feature flags): experimental work that is built and shipped,
//! but off for everyone unless they turn it on ([`FeatureFlags`]). A run can also turn a flag
//! on without saving it: `CADRS_FEATURE_FLAGS=social`, a scenario's
//! `feature_flags: ["social"]`, a test's [`RunFeatureFlags`].
//!
//! - **social**: shops, quotes and orders between people. Off, the account menu, the documents
//!   page's menu and the document menu don't offer them, the Marketplace panel is the Public
//!   documents panel, the social systems don't run, and letters from other people's cadrs are
//!   refused at once. Turned on, it all starts at once (no restart).
//! - **p2p_compute_use** (P2P Compute Use): rebuilds and the kernel's other work go to the peers
//!   listed under it too, while they can be reached; this machine's kernel otherwise
//!   ([`crate::compute`]).
//! - **p2p_compute_provide** (P2P Compute Provide): this machine does the kernel work of the
//!   peers listed under it, while cadrs is online ([`crate::compute`]).

use bevy::prelude::*;
use cadrs_core::preferences::FeatureFlags;

use crate::preferences_ui::LocalPreferences;

/// Flags on for this run only, besides the preferences' (never saved).
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct RunFeatureFlags(pub FeatureFlags);

impl RunFeatureFlags {
    /// The flags `CADRS_FEATURE_FLAGS` names (comma separated); an unknown name is warned of.
    pub fn from_env() -> Self {
        let names = std::env::var("CADRS_FEATURE_FLAGS").unwrap_or_default();
        let names: Vec<String> = names
            .split(',')
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .collect();
        Self::default().with(&names)
    }

    /// These and the flags called `names` on.
    pub fn with(mut self, names: &[String]) -> Self {
        for name in names {
            if !self.0.set(name, true) {
                warn!(
                    "no feature flag called {name:?} (there are {:?})",
                    FeatureFlags::NAMES
                );
            }
        }
        self
    }
}

/// The flags in force: the preferences' and this run's.
pub fn flags(world: &World) -> FeatureFlags {
    combined(
        world.get_resource::<LocalPreferences>(),
        world.get_resource::<RunFeatureFlags>(),
    )
}

fn combined(prefs: Option<&LocalPreferences>, run: Option<&RunFeatureFlags>) -> FeatureFlags {
    let p = prefs.map(|p| p.0.feature_flags).unwrap_or_default();
    let r = run.map(|r| r.0).unwrap_or_default();
    p.or(r)
}

/// Whether shops, quotes and orders are on.
pub fn social(world: &World) -> bool {
    flags(world).social
}

/// The flags in force, for a system.
#[derive(bevy::ecs::system::SystemParam)]
pub struct InForce<'w> {
    prefs: Option<Res<'w, LocalPreferences>>,
    run: Option<Res<'w, RunFeatureFlags>>,
}

impl InForce<'_> {
    pub fn all(&self) -> FeatureFlags {
        combined(self.prefs.as_deref(), self.run.as_deref())
    }

    pub fn social(&self) -> bool {
        self.all().social
    }
}

/// A run condition: shops, quotes and orders are on.
pub fn social_on(flags: InForce) -> bool {
    flags.social()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flag_is_on_from_the_preferences_or_the_run() {
        let mut world = World::new();
        assert!(!social(&world));
        world.insert_resource(LocalPreferences::default());
        assert!(!social(&world));
        world.insert_resource(RunFeatureFlags::default().with(&["social".into()]));
        assert!(social(&world));
        world.remove_resource::<RunFeatureFlags>();
        world
            .resource_mut::<LocalPreferences>()
            .0
            .feature_flags
            .social = true;
        assert!(social(&world));
        // The compute flags, each by itself.
        assert!(!flags(&world).p2p_compute_use && !flags(&world).p2p_compute_provide);
        world.insert_resource(RunFeatureFlags::default().with(&["p2p_compute_provide".into()]));
        assert!(flags(&world).p2p_compute_provide && !flags(&world).p2p_compute_use);
    }
}
