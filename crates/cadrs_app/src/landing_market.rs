//! The documents page's **Marketplace** panel, beside the documents: what others offer.
//!
//! - **Designs**: the public documents ([`super::public_panel`]), to open, star and fork.
//! - **Shops**: the organizations listed in the marketplace, a pane the social area fills
//!   (`cadrs_app_social`, through [`crate::social_area::SocialCalls::shops_pane`]).
//!
//! Names: `market-card`, `market-kind`, `market-designs`, `market-shops`.

use bevy::prelude::*;
use bevy::text::FontWeight;
use cadrs_ui::i18n::tr;
use cadrs_ui::prelude::*;
use cadrs_ui::{Segmented, SegmentedSelect};

use super::public_panel::{self, PublicPanel};
use crate::AppState;
use crate::social_area::ShopsPane;

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<Market>()
        .add_observer(on_kind)
        .add_systems(Update, show_pane.run_if(in_state(AppState::Landing)));
}

/// What the panel shows (kept while a document is open).
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct Market {
    /// Shops, instead of designs.
    pub shops: bool,
    pub search: String,
}

/// One of the panel's two bodies: the shops', or the designs'.
#[derive(Component)]
struct Pane {
    shops: bool,
}

fn pane_display(shown: bool) -> Display {
    if shown { Display::Flex } else { Display::None }
}

/// The panel, right of the documents. Without `social` (shops, quotes and orders are an
/// experimental feature, and an area above this crate: `cadrs_app_social`) it is the Public
/// documents panel alone; with it, `shops` fills the Shops pane.
pub(super) fn market_card(
    p: &mut ChildSpawnerCommands,
    t: &Theme,
    panel: &PublicPanel,
    market: &Market,
    shops: Option<ShopsPane>,
) {
    // (A build without the social area has no shops.)
    let social = shops.is_some();
    let shown = social && market.shops;
    p.spawn((
        Name::new("market-card"),
        Node {
            width: Val::Px(380.0),
            flex_shrink: 0.0,
            min_height: Val::Px(0.0),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(6.0),
            padding: UiRect::new(Val::Px(12.0), Val::Px(8.0), Val::Px(6.0), Val::Px(8.0)),
            ..cadrs_ui::glass::panel_node(t)
        },
        cadrs_ui::glass::panel(t),
        cadrs_ui::spring::Appear::fly_up().delay(0.1),
        cadrs_ui::responsive::HideBelow(800.0),
    ))
    .with_children(|card| {
        if !social {
            public_panel::public_card(card, t, panel);
            return;
        }
        card.spawn((
            Name::new("market-heading"),
            Node {
                flex_shrink: 0.0,
                height: Val::Px(30.0),
                align_items: AlignItems::Center,
                column_gap: Val::Px(8.0),
                padding: UiRect::left(Val::Px(4.0)),
                ..default()
            },
        ))
        .with_children(|h| {
            h.spawn(icon("marketplace", 16.0, t.muted_foreground));
            // As the documents' caption.
            h.spawn((
                Name::new("market-title"),
                t.text(
                    tr("market-title").to_uppercase(),
                    t.font_sm,
                    FontWeight::BOLD,
                    t.muted_foreground,
                ),
            ));
            h.spawn(Node {
                flex_grow: 1.0,
                ..default()
            });
            h.spawn(
                Segmented::new("market-kind")
                    .option(tr("market-designs"), None, tr("market-designs-tooltip"))
                    .option(tr("market-shops"), None, tr("market-shops-tooltip"))
                    .selected(usize::from(market.shops))
                    .size(24.0, 12.0)
                    .build(t),
            );
        });
        card.spawn((
            Name::new("market-designs"),
            Pane { shops: false },
            Node {
                flex_grow: 1.0,
                min_height: Val::Px(0.0),
                flex_direction: FlexDirection::Column,
                display: pane_display(!shown),
                ..default()
            },
        ))
        .with_children(|pane| public_panel::public_card(pane, t, panel));
        card.spawn((
            Name::new("market-shops"),
            Pane { shops: true },
            Node {
                flex_grow: 1.0,
                min_height: Val::Px(0.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(6.0),
                display: pane_display(shown),
                ..default()
            },
        ))
        .with_children(|pane| {
            if let Some(fill) = shops {
                fill(pane, t, market);
            }
        });
    });
}

fn on_kind(ev: On<SegmentedSelect>, q: Query<&Name>, mut market: ResMut<Market>) {
    if q.get(ev.entity).map(Name::as_str) == Ok("market-kind") {
        market.shops = ev.index == 1;
    }
}

fn show_pane(market: Res<Market>, mut panes: Query<(&Pane, &mut Node)>) {
    for (pane, mut node) in &mut panes {
        let display = pane_display(pane.shops == market.shops);
        if node.display != display {
            node.display = display;
        }
    }
}
