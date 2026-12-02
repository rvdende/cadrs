//! What the shared part opens in the social side (accounts, organizations, shops, quotes,
//! credits; behind the `social` feature flag), an area above it (`cadrs_app_social`, issue
//! #412): [`SocialCalls`], which the area registers. A build without the area (this crate's own
//! tests) shows no shops and opens nothing; the account menu then has no organizations.

use bevy::prelude::*;
use cadrs_core::DocumentFile;
use cadrs_ui::prelude::*;

use crate::landing::Market;

/// Fills the start page's Marketplace panel's Shops pane.
pub type ShopsPane = fn(&mut ChildSpawnerCommands, &Theme, &Market);

/// The social area's calls, as the rest of the app makes them.
#[derive(Resource, Clone, Copy)]
pub struct SocialCalls {
    /// The account menu's organizations, invitations, New organization… and the wallet (the
    /// lists brought up to date first).
    pub account_entries: fn(&mut World, cadrs_ui::Menu) -> cadrs_ui::Menu,
    /// Carries out an item of the account menu that is the area's (`org-…`, `wallet`,
    /// `identity-link-device`, `identity-join-account`); false for one that isn't.
    pub account_action: fn(&mut World, &str) -> bool,
    /// Request a quote (the document menu's).
    pub request_quote: fn(&mut World),
    /// The quote requests this user sent.
    pub open_requests: fn(&mut World),
    /// Add a contact.
    pub add_contact: fn(&mut World),
    /// Find a shop (its map).
    pub find_shop: fn(&mut World),
    /// The public chat.
    pub public_chat: fn(&mut World),
    /// Opens an organization's document.
    pub open_organization: fn(&mut World, &DocumentFile),
    /// The start page's Shops.
    pub shops_pane: ShopsPane,
}

/// The area's calls, if it is there.
pub fn calls(world: &World) -> Option<SocialCalls> {
    world.get_resource::<SocialCalls>().copied()
}

/// Runs one of the area's calls that takes nothing but the world, if the area is there.
pub fn run(world: &mut World, call: fn(&SocialCalls) -> fn(&mut World)) {
    if let Some(c) = calls(world) {
        call(&c)(world);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_the_area_nothing_opens() {
        let mut world = World::new();
        run(&mut world, |c| c.request_quote);
        assert!(calls(&world).is_none());
    }
}
