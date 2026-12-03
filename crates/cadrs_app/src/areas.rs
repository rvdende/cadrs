//! Areas of the app that are crates of their own, above this one (issue #412): the CAM Studio
//! (`cadrs_app_cam`), the Drawing tab (`cadrs_app_drawing`, which also keeps
//! [`crate::drawing_area`] up to date), the PCB Studio (`cadrs_app_eda`), the social side
//! (`cadrs_app_social`), the Simulation panel, the Render Studio and the Variable Studio
//! (`cadrs_app_simulation`, `cadrs_app_render`, `cadrs_app_variable_studio`). An edit in an area
//! then rebuilds that crate and the link, not this one.
//!
//! This crate can't name what is above it, so an area's plugin registers here what the shared
//! part calls ([`RegisterArea`]): what its kind of tab shows ([`TabArea`]), its scenario steps
//! ([`Steps`]) and queries ([`Probe`]), and the MCP calls it answers. The `cadrs` binary adds
//! the areas' plugins after [`crate::CadrsAppPlugin`]. A build without an area (this crate's
//! own tests) shows its kind of tab with an empty toolbar and panel.

use bevy::prelude::*;
use cadrs_ui::Theme;

use crate::viewport::ActiveKind;

/// What an area shows on its kind of tab.
#[derive(Clone, Copy)]
pub struct TabArea {
    /// Fills the toolbar.
    pub toolbar: fn(&mut ChildSpawnerCommands, &Theme),
    /// The panel left of the view; `None` for a kind of tab that has none (its content is
    /// then left empty).
    pub panel: Option<TabPanel>,
}

/// An area's panel left of the view.
#[derive(Clone, Copy)]
pub struct TabPanel {
    /// Fills the panel.
    pub fill: fn(&mut ChildSpawnerCommands, &Theme),
    /// Its width, until it is dragged.
    pub width: f32,
}

/// An area's scenario steps (`Script("cam fit")`).
#[derive(Clone, Copy)]
pub struct Steps {
    /// True for a step that is the area's: by a first word (`cam …`), or any names it likes.
    pub mine: fn(&str) -> bool,
    /// Runs one, given the whole step's text. It runs where the shared part's own steps do
    /// (a command queued by `crate::script`), so steps keep their order.
    pub run: fn(&mut World, &str),
}

/// An area's answer to a scenario's `ExpectValue` query, given its first word and the rest:
/// `None` for a query that isn't its own.
pub type Probe = fn(&mut World, &str, Option<&str>) -> Option<Result<f64, String>>;

/// An area's answer to an MCP call: `None` for a call that isn't its own.
#[cfg(not(target_arch = "wasm32"))]
pub type McpCalls = fn(&mut World, &cadrs_mcp::Call) -> Option<Result<serde_json::Value, String>>;

/// What the areas registered.
#[derive(Resource, Default)]
pub struct Areas {
    tabs: Vec<(ActiveKind, TabArea)>,
    steps: Vec<Steps>,
    probes: Vec<Probe>,
    #[cfg(not(target_arch = "wasm32"))]
    mcp: Vec<McpCalls>,
}

impl Areas {
    /// The area of a kind of tab.
    pub fn tab(&self, kind: ActiveKind) -> Option<TabArea> {
        self.tabs.iter().find(|(k, _)| *k == kind).map(|(_, a)| *a)
    }

    /// What runs a scenario step, when it is an area's.
    pub fn step(&self, text: &str) -> Option<fn(&mut World, &str)> {
        self.steps.iter().find(|s| (s.mine)(text)).map(|s| s.run)
    }

    /// The `ExpectValue` queries' handlers, in the order registered.
    pub fn probes(&self) -> Vec<Probe> {
        self.probes.clone()
    }

    /// The MCP calls' handlers, in the order registered.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn mcp(&self) -> Vec<McpCalls> {
        self.mcp.clone()
    }
}

/// What an area's plugin registers.
pub trait RegisterArea {
    /// What a kind of tab shows.
    fn tab_area(&mut self, kind: ActiveKind, area: TabArea) -> &mut Self;
    /// The area's scenario steps.
    fn script_steps(&mut self, steps: Steps) -> &mut Self;
    /// The area's `ExpectValue` queries.
    fn script_probe(&mut self, probe: Probe) -> &mut Self;
    /// The MCP calls the area answers.
    #[cfg(not(target_arch = "wasm32"))]
    fn mcp_calls(&mut self, run: McpCalls) -> &mut Self;
}

impl RegisterArea for App {
    fn tab_area(&mut self, kind: ActiveKind, area: TabArea) -> &mut Self {
        let mut areas = self.world_mut().get_resource_or_init::<Areas>();
        areas.tabs.retain(|(k, _)| *k != kind);
        areas.tabs.push((kind, area));
        self
    }

    fn script_steps(&mut self, steps: Steps) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<Areas>()
            .steps
            .push(steps);
        self
    }

    fn script_probe(&mut self, probe: Probe) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<Areas>()
            .probes
            .push(probe);
        self
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn mcp_calls(&mut self, run: McpCalls) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<Areas>()
            .mcp
            .push(run);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nothing(_: &mut ChildSpawnerCommands, _: &Theme) {}

    fn mine(text: &str) -> bool {
        text.trim().starts_with("cam ")
    }

    fn run(world: &mut World, text: &str) {
        world.insert_resource(Ran(text.to_string()));
    }

    #[derive(Resource)]
    struct Ran(String);

    #[test]
    fn a_tab_kind_has_the_area_registered_for_it() {
        let mut app = App::new();
        app.tab_area(
            ActiveKind::CamStudio,
            TabArea {
                toolbar: nothing,
                panel: Some(TabPanel {
                    fill: nothing,
                    width: 290.0,
                }),
            },
        );
        let areas = app.world().resource::<Areas>();
        let cam = areas.tab(ActiveKind::CamStudio).expect("registered");
        assert_eq!(cam.panel.map(|p| p.width), Some(290.0));
        assert!(areas.tab(ActiveKind::Drawing).is_none());
    }

    #[test]
    fn a_step_goes_to_the_area_that_says_it_is_its_own() {
        let mut app = App::new();
        app.script_steps(Steps { mine, run });
        let found = app.world().resource::<Areas>().step(" cam select job 0");
        let run = found.expect("the cam area takes `cam …`");
        run(app.world_mut(), " cam select job 0");
        assert_eq!(app.world().resource::<Ran>().0, " cam select job 0");
        // Another word, and the word alone, are nobody's: the shared part's own steps
        // (`camera …`) still reach it.
        let areas = app.world().resource::<Areas>();
        assert!(areas.step("camera 1 2").is_none());
        assert!(areas.step("cam").is_none());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_mcp_call_is_answered_by_the_first_area_that_knows_it() {
        use cadrs_mcp::Call;
        fn not_mine(_: &mut World, _: &Call) -> Option<Result<serde_json::Value, String>> {
            None
        }
        fn document(_: &mut World, call: &Call) -> Option<Result<serde_json::Value, String>> {
            matches!(call, Call::GetDocument).then(|| Ok(serde_json::json!("mine")))
        }
        let mut app = App::new();
        app.mcp_calls(not_mine).mcp_calls(document);
        let handlers = app.world().resource::<Areas>().mcp();
        let answer = handlers
            .iter()
            .find_map(|run| run(app.world_mut(), &Call::GetDocument));
        assert_eq!(answer, Some(Ok(serde_json::json!("mine"))));
    }
}
