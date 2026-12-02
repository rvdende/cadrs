//! Areas of the app that are crates of their own, above this one (issue #412): the CAM Studio
//! (`cadrs_app_cam`), and others as they are split out. An edit in an area then rebuilds that
//! crate and the link, not this one.
//!
//! This crate can't name what is above it, so an area's plugin registers here what the shared
//! part calls ([`RegisterArea`]): what its kind of tab shows ([`TabArea`]), its scenario steps,
//! and the MCP calls it answers. The `cadrs` binary adds the areas' plugins after
//! [`crate::CadrsAppPlugin`]. A build without an area (this crate's own tests) shows its kind of
//! tab with an empty toolbar and panel.

use bevy::prelude::*;
use cadrs_ui::Theme;

use crate::viewport::ActiveKind;

/// What an area shows on its kind of tab.
#[derive(Clone, Copy)]
pub struct TabArea {
    /// Fills the toolbar.
    pub toolbar: fn(&mut ChildSpawnerCommands, &Theme),
    /// Fills the panel left of the view.
    pub panel: fn(&mut ChildSpawnerCommands, &Theme),
    /// The panel's width, until it is dragged.
    pub panel_width: f32,
}

/// A scenario step of an area: the rest of the step's text, after the area's word.
pub type Step = fn(&mut World, &str);

/// An area's answer to an MCP call: `None` for a call that isn't its own.
#[cfg(not(target_arch = "wasm32"))]
pub type McpCalls = fn(&mut World, &cadrs_mcp::Call) -> Option<Result<serde_json::Value, String>>;

/// What the areas registered.
#[derive(Resource, Default)]
pub struct Areas {
    tabs: Vec<(ActiveKind, TabArea)>,
    steps: Vec<(&'static str, Step)>,
    #[cfg(not(target_arch = "wasm32"))]
    mcp: Vec<McpCalls>,
}

impl Areas {
    /// The area of a kind of tab.
    pub fn tab(&self, kind: ActiveKind) -> Option<TabArea> {
        self.tabs.iter().find(|(k, _)| *k == kind).map(|(_, a)| *a)
    }

    /// The area whose word a scenario step starts with (`cam fit`: `cam`), and the rest of the
    /// step.
    pub fn step<'a>(&self, text: &'a str) -> Option<(Step, &'a str)> {
        let (word, rest) = text.trim().split_once(' ')?;
        self.steps
            .iter()
            .find(|(w, _)| *w == word)
            .map(|(_, run)| (*run, rest))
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
    /// The scenario steps that start with `word` (`cam`: `cam select job 0`).
    fn script_steps(&mut self, word: &'static str, run: Step) -> &mut Self;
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

    fn script_steps(&mut self, word: &'static str, run: Step) -> &mut Self {
        let mut areas = self.world_mut().get_resource_or_init::<Areas>();
        areas.steps.retain(|(w, _)| *w != word);
        areas.steps.push((word, run));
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

    fn step(world: &mut World, rest: &str) {
        world.insert_resource(Ran(rest.to_string()));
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
                panel: nothing,
                panel_width: 290.0,
            },
        );
        let areas = app.world().resource::<Areas>();
        assert_eq!(
            areas.tab(ActiveKind::CamStudio).map(|a| a.panel_width),
            Some(290.0)
        );
        assert!(areas.tab(ActiveKind::Drawing).is_none());
    }

    #[test]
    fn a_step_goes_to_the_area_of_its_first_word() {
        let mut app = App::new();
        app.script_steps("cam", step);
        let found = app.world().resource::<Areas>().step(" cam select job 0");
        let (run, rest) = found.expect("the cam area takes `cam …`");
        assert_eq!(rest, "select job 0");
        run(app.world_mut(), rest);
        assert_eq!(app.world().resource::<Ran>().0, "select job 0");
        // Another word, and the word alone, are nobody's.
        let areas = app.world().resource::<Areas>();
        assert!(areas.step("camera 1 2").is_none());
        assert!(areas.step("cam").is_none());
    }
}
