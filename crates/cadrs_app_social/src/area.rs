//! What the app's shared part opens in the social side, registered with it
//! (`cadrs_app::social_area`, `cadrs_app::areas`).

use bevy::prelude::*;
use cadrs_app::areas::{RegisterArea, Steps};
use cadrs_app::social_area::SocialCalls;

pub(crate) fn register(app: &mut App) {
    app.script_steps(Steps {
        mine: |text| text.starts_with("org "),
        run: |world, text| {
            if let Some(rest) = text.strip_prefix("org ") {
                crate::org_script::script(world, rest.trim());
            }
        },
    })
    .insert_resource(SocialCalls {
        account_entries: crate::account::entries,
        account_action: crate::account::action,
        request_quote: crate::request_quote::open,
        open_requests: crate::request_quote::open_requests,
        add_contact: crate::request_quote::open_add_contact,
        find_shop: crate::find_shop::open,
        public_chat: crate::public_chat_ui::show,
        open_organization: crate::organization::open,
        shops_pane: crate::market::shops_pane,
    });
}
