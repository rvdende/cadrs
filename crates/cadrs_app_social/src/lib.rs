//! The social side of the app, behind the `social` feature flag: the account linked across
//! devices, organizations and their pages, shops in the marketplace, quotes and orders,
//! credits and the wallet, chat. A crate above the app's shared part, `cadrs_app` (issue
//! #412): an edit here rebuilds this crate and the link, not `cadrs_app`. The shared part can't
//! name this crate: what it opens here is registered with it ([`area`],
//! `cadrs_app::social_area`). The `cadrs` binary adds [`SocialAreaPlugin`].
//!
//! The modules the two-app tests (`tests/social_flow.rs`, `tests/credits_flow.rs`) drive are
//! public; the rest are the area's own.

mod account;
mod area;
mod chat_ui;
pub mod credits;
mod find_shop;
mod market;
mod org_create;
pub mod org_logo;
mod org_profile;
mod org_quality;
mod org_script;
pub mod org_sync;
mod org_tabs;
pub mod organization;
pub mod pairing_ui;
pub mod public_chat_ui;
pub mod request_quote;
pub mod social;
pub mod wallet_ui;

use bevy::prelude::*;

/// The social side's plugins, and what it registers with the shared part.
pub struct SocialAreaPlugin;

impl Plugin for SocialAreaPlugin {
    fn build(&self, app: &mut App) {
        area::register(app);
        market::plugin(app);
        app.add_plugins((
            organization::OrganizationPlugin,
            social::SocialPlugin,
            credits::CreditsPlugin,
            wallet_ui::WalletUiPlugin,
            org_sync::OrgSyncPlugin,
            public_chat_ui::PublicChatPlugin,
        ));
    }
}
