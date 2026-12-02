//! The account menu's social entries (`cadrs_app::identity` draws the menu, and asks this area
//! for them: `cadrs_app::social_area::SocialCalls`): the user's organizations, the invitations
//! waiting, New organization…, the wallet, and linking devices.

use bevy::prelude::*;
use cadrs_ui::MenuItem;
use cadrs_ui::avatar::Avatar;
use cadrs_ui::i18n::{tr, tr_with};

/// The account menu's organizations, invitations, New organization… and the wallet.
pub(crate) fn entries(world: &mut World, mut menu: cadrs_ui::Menu) -> cadrs_ui::Menu {
    // The organizations and invitations it lists (one may have come back from the trash).
    crate::social::refresh_orgs(world);
    // The wallet's balance, for the next time the menu opens if not for this one.
    if let Some(me) = crate::credits::me(world)
        && world.contains_resource::<crate::credits::Credits>()
    {
        crate::credits::refresh(world, me);
    }
    // Their logos, as pictures (one whose picture isn't here shows its initials).
    let orgs = world.resource::<crate::social::Social>().orgs.clone();
    let logos: Vec<Option<Handle<Image>>> = orgs
        .iter()
        .map(|org| {
            let logo = org.logo?;
            world
                .contains_resource::<crate::org_logo::LogoImages>()
                .then(|| crate::org_logo::handle(world, &logo.thumb))
                .flatten()
        })
        .collect();
    let social = world.resource::<crate::social::Social>();
    for (i, org) in social.orgs.iter().enumerate() {
        let open = world
            .get_resource::<crate::organization::OpenOrg>()
            .is_some_and(|o| o.id == org.doc);
        let item = MenuItem::new(format!("org-open-{i}"), org.name.clone()).checked(open);
        menu = menu.item(match logos.get(i).cloned().flatten() {
            Some(logo) => item.picture(logo),
            None => item.avatar(org.name.clone(), Avatar::color_for(&org.name)),
        });
    }
    let invitations = world
        .get_resource::<crate::org_sync::Invitations>()
        .map(|i| i.0.clone())
        .unwrap_or_default();
    for (i, invitation) in invitations.iter().enumerate() {
        let from = invitation
            .inviter
            .and_then(|a| social.contacts.get(&a).map(|c| c.name.clone()));
        let label = match from {
            Some(from) => tr_with(
                "org-invitation-from",
                &[("name", &invitation.name), ("from", &from)],
            ),
            None => tr_with("org-invitation", &[("name", &invitation.name)]),
        };
        menu = menu.item(
            MenuItem::new(format!("org-invitation-{i}"), label)
                .icon("shop")
                .submenu(vec![
                    MenuItem::new(format!("org-join-{i}"), tr("org-invitation-join"))
                        .icon("check")
                        .into(),
                    MenuItem::new(format!("org-decline-{i}"), tr("org-invitation-decline"))
                        .icon("close")
                        .into(),
                ]),
        );
    }
    menu = menu
        .item(MenuItem::new("org-new", tr("org-new-ellipsis")).icon("shop"))
        .separator();
    // The wallet, with what is in it when the bank has said.
    let balance = crate::credits::me(world).and_then(|me| {
        world
            .get_resource::<crate::credits::Credits>()?
            .balance(&me)
    });
    let wallet = match balance {
        Some(balance) => tr_with(
            "wallet-menu-balance",
            &[("amount", &cadrs_credits::show(balance))],
        ),
        None => tr("wallet-menu"),
    };
    menu.item(MenuItem::new("wallet", wallet).icon("wallet"))
        .separator()
}

/// Carries out one of the account menu's social items; false for one that isn't.
pub(crate) fn action(world: &mut World, item: &str) -> bool {
    match item {
        "identity-link-device" => crate::pairing_ui::open_link(world),
        "identity-join-account" => crate::pairing_ui::open_join(world),
        "org-new" => crate::org_create::open(world),
        "wallet" => crate::wallet_ui::open(world),
        i => {
            let numbered =
                |prefix: &str| i.strip_prefix(prefix).and_then(|n| n.parse::<usize>().ok());
            if let Some(n) = numbered("org-open-") {
                let doc = world
                    .resource::<crate::social::Social>()
                    .orgs
                    .get(n)
                    .map(|o| o.doc);
                if let Some(doc) = doc {
                    crate::organization::open_by_id(world, doc);
                }
            } else if let Some(n) = numbered("org-join-").or(numbered("org-decline-")) {
                let log = world
                    .get_resource::<crate::org_sync::Invitations>()
                    .and_then(|inv| inv.0.get(n).map(|i| i.log));
                match log {
                    Some(log) if i.starts_with("org-join-") => {
                        if crate::org_sync::join(world, log) {
                            cadrs_app::linked::toast(world, tr("org-invitation-joined"));
                        }
                    }
                    Some(log) => crate::org_sync::decline(world, log),
                    None => {}
                }
            } else {
                return false;
            }
        }
    }
    true
}
