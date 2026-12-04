//! Local preferences (P3E.3, TD6.2, D2.2): what this user prefers on this machine, kept beside
//! the documents in `<store root>/preferences.ron` rather than in any document. So far the
//! **3D view mouse controls**: which mouse gestures rotate, pan and zoom the view, as one of the
//! presets Onshape offers ([`MousePreset`]). Part Studio and Assembly viewports read the
//! rotate, pan and zoom gestures; a drawing sheet has no rotate, so its rotate gestures pan it
//! ([`MousePreset::sheet_action`]), as Onshape's do (D2.2: right- or middle-drag pans).
//!
//! The wheel zooms in every preset (rolling away zooms in, unless `invert_wheel_zoom`).
//!
//! The **color scheme** ([`ColorScheme`]): light, dark, or whatever the system uses.
//!
//! The **MCP server** ([`McpPreferences`]): whether AI assistants may drive the app over
//! the Model Context Protocol, and on which loopback port.
//!
//! And whether cadrs goes online for sharing as soon as it starts
//! ([`Preferences::autoconnect_p2p`]: off unless the user turns it on, but on in a browser,
//! where the page is how people try cadrs, public documents among it).

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The file the preferences live in, in the document store's root.
pub const PREFERENCES_FILE: &str = "preferences.ron";

/// A mouse button that can drive the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

impl MouseButton {
    pub fn label(self) -> &'static str {
        match self {
            MouseButton::Left => "Left",
            MouseButton::Right => "Right",
            MouseButton::Middle => "Middle",
        }
    }
}

/// The modifier keys held during a drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Modifiers {
    pub const NONE: Modifiers = Modifiers {
        shift: false,
        ctrl: false,
        alt: false,
    };
    pub const SHIFT: Modifiers = Modifiers {
        shift: true,
        ctrl: false,
        alt: false,
    };
    pub const CTRL: Modifiers = Modifiers {
        shift: false,
        ctrl: true,
        alt: false,
    };
    pub const ALT: Modifiers = Modifiers {
        shift: false,
        ctrl: false,
        alt: true,
    };

    /// True if every key `self` names is held in `held`.
    fn held_in(self, held: Modifiers) -> bool {
        (!self.shift || held.shift) && (!self.ctrl || held.ctrl) && (!self.alt || held.alt)
    }

    fn count(self) -> usize {
        self.shift as usize + self.ctrl as usize + self.alt as usize
    }

    /// "Ctrl+", "Shift+", "" …
    fn prefix(self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s += "Ctrl+";
        }
        if self.shift {
            s += "Shift+";
        }
        if self.alt {
            s += "Alt+";
        }
        s
    }
}

/// What a drag does to the 3D view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewAction {
    /// Free rotation about the screen axes.
    Rotate,
    /// Rotation that keeps Z up (Onshape's Alt+right-drag).
    RotateTurntable,
    Pan,
    /// A vertical drag zooms (up zooms in) about where it started.
    Zoom,
}

impl ViewAction {
    pub fn label(self) -> &'static str {
        match self {
            ViewAction::Rotate => "Rotate",
            ViewAction::RotateTurntable => "Rotate without roll",
            ViewAction::Pan => "Pan",
            ViewAction::Zoom => "Zoom",
        }
    }
}

/// What a drag does to a drawing sheet (it has no rotate).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SheetAction {
    Pan,
    Zoom,
}

/// One binding: a button with modifiers held does an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub button: MouseButton,
    pub modifiers: Modifiers,
    pub action: ViewAction,
}

const fn bind(button: MouseButton, modifiers: Modifiers, action: ViewAction) -> Binding {
    Binding {
        button,
        modifiers,
        action,
    }
}

use MouseButton::{Middle, Right};
use ViewAction::{Pan, Rotate, RotateTurntable, Zoom};

const ONSHAPE: &[Binding] = &[
    bind(Right, Modifiers::NONE, Rotate),
    bind(Right, Modifiers::ALT, RotateTurntable),
    bind(Middle, Modifiers::NONE, Pan),
    bind(Right, Modifiers::CTRL, Pan),
    bind(Middle, Modifiers::SHIFT, Zoom),
];
const SOLIDWORKS: &[Binding] = &[
    bind(Middle, Modifiers::NONE, Rotate),
    bind(Middle, Modifiers::CTRL, Pan),
    bind(Middle, Modifiers::SHIFT, Zoom),
];
const INVENTOR: &[Binding] = &[
    bind(Middle, Modifiers::SHIFT, Rotate),
    bind(Middle, Modifiers::NONE, Pan),
    bind(Middle, Modifiers::CTRL, Zoom),
];
const CREO: &[Binding] = &[
    bind(Middle, Modifiers::NONE, Rotate),
    bind(Middle, Modifiers::SHIFT, Pan),
    bind(Middle, Modifiers::CTRL, Zoom),
];

/// The 3D view mouse controls: a preset like Onshape's (My account → Preferences → 3D view
/// mouse controls).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MousePreset {
    /// Right-drag rotates (Alt: without roll), middle- or Ctrl+right-drag pans,
    /// Shift+middle-drag zooms.
    #[default]
    Onshape,
    /// Middle-drag rotates, Ctrl+middle pans, Shift+middle zooms.
    SolidWorks,
    /// Shift+middle-drag rotates, middle pans, Ctrl+middle zooms.
    Inventor,
    /// Middle-drag rotates, Shift+middle pans, Ctrl+middle zooms.
    Creo,
}

impl MousePreset {
    pub const ALL: [MousePreset; 4] = [
        MousePreset::Onshape,
        MousePreset::SolidWorks,
        MousePreset::Inventor,
        MousePreset::Creo,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MousePreset::Onshape => "Onshape",
            MousePreset::SolidWorks => "SolidWorks",
            MousePreset::Inventor => "Inventor",
            MousePreset::Creo => "Creo",
        }
    }

    /// The preset's bindings.
    pub fn bindings(self) -> &'static [Binding] {
        match self {
            MousePreset::Onshape => ONSHAPE,
            MousePreset::SolidWorks => SOLIDWORKS,
            MousePreset::Inventor => INVENTOR,
            MousePreset::Creo => CREO,
        }
    }

    /// What a drag with `button` and `held` modifiers does: the binding of that button whose
    /// modifiers are all held, the one with the most modifiers winning (so Ctrl+right pans in
    /// Onshape while right rotates). `None`: the drag does nothing to the view.
    pub fn action(self, button: MouseButton, held: Modifiers) -> Option<ViewAction> {
        self.bindings()
            .iter()
            .filter(|b| b.button == button && b.modifiers.held_in(held))
            .max_by_key(|b| b.modifiers.count())
            .map(|b| b.action)
    }

    /// True if a press of `button` can start a view drag (with some modifiers).
    pub fn navigates_with(self, button: MouseButton) -> bool {
        self.bindings().iter().any(|b| b.button == button)
    }

    /// What a drag does on a drawing sheet: its rotate and pan gestures pan, its zoom gestures
    /// zoom.
    pub fn sheet_action(self, button: MouseButton, held: Modifiers) -> Option<SheetAction> {
        Some(match self.action(button, held)? {
            Rotate | RotateTurntable | Pan => SheetAction::Pan,
            Zoom => SheetAction::Zoom,
        })
    }

    /// How an action is done, for the preferences: "Right drag", "Ctrl+Middle drag", …, with
    /// "Scroll wheel" for zoom.
    pub fn gestures(self, action: ViewAction) -> Vec<String> {
        let mut out: Vec<String> = self
            .bindings()
            .iter()
            .filter(|b| b.action == action)
            .map(|b| format!("{}{} drag", b.modifiers.prefix(), b.button.label()))
            .collect();
        if action == Zoom {
            out.insert(0, "Scroll wheel".into());
        }
        out
    }
}

/// The MCP server (Model Context Protocol, `cadrs_mcp`): off unless turned on; when on, the app
/// serves `http://127.0.0.1:<port>/mcp` for AI assistants, on this machine only unless
/// [`McpPreferences::access`] lets others in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPreferences {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_mcp_port")]
    pub port: u16,
    /// Who may call the server ([`McpAccess`]): this computer only, unless changed.
    #[serde(default)]
    pub access: McpAccess,
    /// The addresses let in besides this computer, with [`McpAccess::Allowed`].
    #[serde(default)]
    pub allowed: IpList,
}

/// Up to [`IpList::MAX`] IP addresses, saved as their texts (`["192.168.1.20", "fd00::7"]`).
/// (A fixed number, so the preferences stay a plain value to copy.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IpList([Option<std::net::IpAddr>; IpList::MAX]);

impl IpList {
    /// How many addresses a list holds.
    pub const MAX: usize = 16;

    /// The addresses of a text: separated by commas, spaces or new lines, each one once. Says
    /// which piece is not an address, or that there are too many.
    pub fn parse(text: &str) -> Result<IpList, String> {
        let mut list = IpList::default();
        let mut n = 0;
        for piece in text
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .filter(|p| !p.is_empty())
        {
            let ip: std::net::IpAddr = piece.parse().map_err(|_| piece.to_string())?;
            if list.iter().any(|known| known == ip) {
                continue;
            }
            if n == Self::MAX {
                return Err(format!("more than {}", Self::MAX));
            }
            list.0[n] = Some(ip);
            n += 1;
        }
        Ok(list)
    }

    pub fn iter(&self) -> impl Iterator<Item = std::net::IpAddr> + '_ {
        self.0.iter().flatten().copied()
    }

    /// The addresses, separated by commas: what [`IpList::parse`] reads.
    pub fn text(&self) -> String {
        self.iter()
            .map(|ip| ip.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl Serialize for IpList {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter().map(|ip| ip.to_string()))
    }
}

impl<'de> Deserialize<'de> for IpList {
    /// (A text that is no address, from a hand-edited file, is left out; the others kept.)
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let texts = Vec::<String>::deserialize(d)?;
        let mut list = IpList::default();
        let ips = texts.iter().filter_map(|t| t.parse().ok());
        for (slot, ip) in list.0.iter_mut().zip(ips) {
            *slot = Some(ip);
        }
        Ok(list)
    }
}

/// `cadrs_mcp::DEFAULT_PORT` (this crate doesn't depend on the server).
pub const DEFAULT_MCP_PORT: u16 = 7680;

fn default_mcp_port() -> u16 {
    DEFAULT_MCP_PORT
}

impl Default for McpPreferences {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_MCP_PORT,
            access: McpAccess::default(),
            allowed: IpList::default(),
        }
    }
}

/// The interface's color scheme (the top bar's light / dark / system toggle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ColorScheme {
    /// Light or dark as the system is.
    #[default]
    System,
    Light,
    Dark,
}

/// A choice saved by its code, so that a code this cadrs doesn't know (a newer one's) reads as
/// the default instead of making the whole file unreadable (which would reset every preference).
macro_rules! coded_choice {
    ($ty:ident { $($variant:ident => $code:literal),+ $(,)? }) => {
        impl $ty {
            pub const ALL: &'static [$ty] = &[$($ty::$variant),+];

            /// Its code, as saved.
            pub fn code(self) -> &'static str {
                match self {
                    $($ty::$variant => $code),+
                }
            }

            /// The choice with this code, if there is one.
            pub fn from_code(code: &str) -> Option<$ty> {
                $ty::ALL.iter().copied().find(|c| c.code() == code)
            }
        }

        impl Serialize for $ty {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.code())
            }
        }

        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let code = String::deserialize(d)?;
                Ok($ty::from_code(&code).unwrap_or_default())
            }
        }
    };
}

/// How the ground grid under the 3D view looks (Preferences › Interface › Grid).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GridStyle {
    /// No grid.
    Off,
    /// A faint line on every step and a small cross on every fifth line (the schematic's).
    Crossed,
    /// A faint line on every step and a stronger one on every tenth.
    #[default]
    Lines,
}

coded_choice!(GridStyle {
    Off => "off",
    Crossed => "crossed",
    Lines => "lines",
});

/// What two fingers swiped on a touchpad do to a 3D view (Preferences › Navigation ›
/// Touchpad, issue #230). A flat view (a drawing's sheet, a board, a node graph) is panned
/// where a 3D view is rotated. A pinch, or Ctrl with the swipe, always zooms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TouchpadSwipe {
    /// Rotates the view; with Shift, pans it.
    #[default]
    Rotate,
    /// Pans the view; with Shift, rotates it.
    Pan,
    /// Zooms, as the mouse wheel does (what a swipe did before there were gestures); with
    /// Shift, pans.
    Zoom,
}

coded_choice!(TouchpadSwipe {
    Rotate => "rotate",
    Pan => "pan",
    Zoom => "zoom",
});

/// Which device scrolls (Preferences › Navigation › Touchpad): a mouse wheel zooms, a
/// touchpad's two fingers do what [`TouchpadSwipe`] says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ScrollDevice {
    /// Told from the scroll: a wheel scrolls in lines and a touchpad in pixels where the system
    /// says so (macOS, Wayland); in a browser, by how far each scroll goes. Where a touchpad
    /// scrolls in lines as a wheel does (X11, Windows) it is taken for a wheel.
    #[default]
    Automatic,
    /// Every scroll is a mouse wheel's.
    Wheel,
    /// Every scroll is a touchpad's.
    Touchpad,
}

coded_choice!(ScrollDevice {
    Automatic => "automatic",
    Wheel => "wheel",
    Touchpad => "touchpad",
});

/// Who may call the MCP server while it is on (Preferences › AI assistants › Access).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum McpAccess {
    /// Programs on this computer only: the server listens on the loopback address alone, and
    /// refuses a request a web page of another site sent.
    #[default]
    Local,
    /// This computer and the addresses listed ([`McpPreferences::allowed`]): the server listens
    /// on every network address and refuses callers from any other.
    Allowed,
    /// Anyone who can reach this computer: the server listens on every network address and
    /// refuses no one.
    Open,
}

coded_choice!(McpAccess {
    Local => "local",
    Allowed => "allowed",
    Open => "open",
});

/// Which way of moving a SpaceMouse's cap zooms (Preferences › Navigation › SpaceMouse); the
/// other of the two moves the view up and down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SpaceMouseZoom {
    /// Pulling the cap up and pushing it down.
    #[default]
    UpDown,
    /// Moving the cap forward (away from you) and backward.
    ForwardBackward,
}

coded_choice!(SpaceMouseZoom {
    UpDown => "up-down",
    ForwardBackward => "forward-backward",
});

/// How the origin is drawn in the 3D view (Preferences › Interface › Origin; the eye on the
/// feature list's Origin row hides and shows it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OriginStyle {
    /// Not drawn, and not picked in the view (the feature list's row still picks it).
    Hidden,
    /// A small bullseye, Onshape's.
    #[default]
    Dot,
    /// Short red, green and blue lines along X, Y and Z.
    Axes,
}

coded_choice!(OriginStyle {
    Hidden => "hidden",
    Dot => "dot",
    Axes => "axes",
});

/// What the navigation gizmo at the 3D view's bottom right looks like (Preferences › Interface ›
/// Navigation gizmo). Every style turns the view the same way: a click on a face, knob or
/// corner, a drag, and the arrows on the ring round it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GizmoStyle {
    /// A glass ball with the X, Y and Z axes running to knobs on its surface.
    #[default]
    SphereXyz,
    /// A cube with its faces named (Front, Top, Right…) and an axis triad at its corner, as
    /// Onshape's.
    Onshape,
    /// A see-through cube drawn by its glowing edges, its faces named.
    WireCube,
}

coded_choice!(GizmoStyle {
    SphereXyz => "sphere-xyz",
    Onshape => "onshape",
    WireCube => "wire-cube",
});

/// The tool of the toolbar's Fillet and Chamfer button: the one picked last from its menu, which
/// its click starts and whose icon it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EdgeTool {
    #[default]
    Fillet,
    Chamfer,
}

coded_choice!(EdgeTool {
    Fillet => "fillet",
    Chamfer => "chamfer",
});

/// How the icons of tools and features are drawn (Preferences › Interface › Icons).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum IconStyle {
    /// Shaded drawings in several colours, a tool family's own colour on what it makes.
    #[default]
    Coloured,
    /// Plain line drawings in one colour.
    Mono,
}

coded_choice!(IconStyle {
    Coloured => "coloured",
    Mono => "mono",
});

/// How the toolbar shows its tools (Preferences › Interface › Toolbar style).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToolbarStyle {
    /// Icons alone, in rows ([`Preferences::toolbar_rows`]).
    Buttons,
    /// Each group's first tools with their names under them, over the group's name, which
    /// opens a menu of all the group's tools.
    #[default]
    Labels,
}

coded_choice!(ToolbarStyle {
    Buttons => "buttons",
    Labels => "labels",
});

/// What the frame-stats panel at the 3D view's bottom left shows (Preferences › Interface).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FrameStatsMode {
    /// Nothing.
    #[default]
    Off,
    /// The frame rate line alone.
    Fps,
    /// The frame rate and where the frame's time goes.
    Details,
}

coded_choice!(FrameStatsMode {
    Off => "off",
    Fps => "fps",
    Details => "details",
});

/// How finely the parts of a big scene are drawn (Preferences › Interface › Display
/// quality): [`crate::display::DisplaySetting`] as a choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DisplayChoice {
    /// By each part's size on screen, coarser while the view is slow.
    #[default]
    Automatic,
    Draft,
    Low,
    Medium,
    /// Every part as a Part Studio shows it.
    Full,
}

coded_choice!(DisplayChoice {
    Automatic => "automatic",
    Draft => "draft",
    Low => "low",
    Medium => "medium",
    Full => "full",
});

impl DisplayChoice {
    pub fn setting(self) -> crate::display::DisplaySetting {
        use crate::display::{DisplayQuality, DisplaySetting};
        match self {
            Self::Automatic => DisplaySetting::Automatic,
            Self::Draft => DisplaySetting::Fixed(DisplayQuality::Draft),
            Self::Low => DisplaySetting::Fixed(DisplayQuality::Low),
            Self::Medium => DisplaySetting::Fixed(DisplayQuality::Medium),
            Self::Full => DisplaySetting::Fixed(DisplayQuality::Full),
        }
    }
}

/// The local preferences.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Preferences {
    #[serde(default)]
    pub mouse: MousePreset,
    /// Which importer reads SolidWorks parts ([`crate::import::SolidWorksImporter`]).
    #[serde(default)]
    pub solidworks_importer: crate::import::SolidWorksImporter,
    #[serde(default)]
    pub mcp: McpPreferences,
    /// Assembly rotation stops in degrees; zero disables snapping.
    #[serde(default = "default_rotation_snap_degrees")]
    pub rotation_snap_degrees: f64,
    /// Maximum angular distance from a rotation stop, in degrees.
    #[serde(default = "default_rotation_snap_tolerance_degrees")]
    pub rotation_snap_tolerance_degrees: f64,
    /// How large the interface is drawn, in percent of the display's own scale (issue #12).
    #[serde(default = "default_ui_scale")]
    pub ui_scale: u16,
    /// How many rows of tools the toolbar has ([`TOOLBAR_ROWS`]).
    #[serde(default = "default_toolbar_rows")]
    pub toolbar_rows: u8,
    /// Whether the toolbar's tools have their names under them ([`ToolbarStyle`]).
    #[serde(default)]
    pub toolbar_style: ToolbarStyle,
    #[serde(default)]
    pub color_scheme: ColorScheme,
    /// The last edition of the app's "What's new" notice the user has seen.
    #[serde(default)]
    pub whats_new_seen: u32,
    /// Go online for sharing and collaboration (peer to peer, through iroh's relays) as soon
    /// as cadrs starts. Off, cadrs stays off the network until the user connects (issue #148).
    /// Off by default in the app, on in a browser (the page, and the site's embed).
    #[serde(default = "default_autoconnect")]
    pub autoconnect_p2p: bool,
    /// While online, take part in the public documents room (`cadrs_net::public`): find the
    /// documents others published, and help others find them. On unless the user turns it off.
    #[serde(default = "default_true")]
    pub public_documents: bool,
    /// Time every system and schedule, for the frame panel's details and
    /// `get_frame_stats`. It costs about a fifth of each frame, so it's off unless wanted, and
    /// takes effect at the next start (`cadrs_app::frame_profile::CpuProfiling`).
    #[serde(default)]
    pub profile_cpu: bool,
    /// Vertical sync: frames wait for the display's refresh (on by default). Off, they are drawn
    /// as fast as they are made, which shows what a frame really costs but uses more power.
    #[serde(default = "default_vsync")]
    pub vsync: bool,
    /// The interface's language (issue #178; `cadrs_ui::i18n`). One this cadrs doesn't know (a
    /// newer one's) reads as English, the other preferences kept.
    #[serde(default)]
    pub language: Language,
    /// The slicer parts were last sent to ([`crate::slicer::Slicer::id`]): listed first.
    #[serde(default)]
    pub last_slicer: Option<u8>,
    /// Keep the camera up (issue #97): the rotate drag turns about the vertical (world Z) and
    /// tilts, without rolling the view, and so do the arrow keys and the view cube's arrows.
    /// Off, the drag turns freely about the screen (Onshape's), and the no-roll turn is on the
    /// other gesture.
    #[serde(default)]
    pub keep_camera_up: bool,
    /// A rotate drag that starts on a part turns about the point on it under the pointer, which
    /// stays where it is on screen; one that starts over empty space turns about the view's
    /// focus. The selection Zoom to selection framed stays what the view turns about, either way.
    /// On unless the user turns it off.
    #[serde(default = "default_true")]
    pub orbit_about_pointer: bool,
    /// Turn the view normal to the sketch plane when a sketch starts (once it has its plane) and
    /// when one is opened for editing, as `N` does (issue #265, like SolidWorks's "Auto-rotate
    /// view normal to sketch plane"). Off, the view stays where it is, as in Onshape.
    #[serde(default)]
    pub sketch_view_normal: bool,
    /// Invert the wheel's zoom: rolling the wheel toward you zooms in. Off (the default),
    /// rolling it away from you zooms in. Every view the wheel zooms follows it.
    #[serde(default)]
    pub invert_wheel_zoom: bool,
    /// What two fingers swiped on a touchpad do to a 3D view ([`TouchpadSwipe`]).
    #[serde(default)]
    pub touchpad_swipe: TouchpadSwipe,
    /// Which device scrolls, where it can't be told ([`ScrollDevice`]).
    #[serde(default)]
    pub scroll_device: ScrollDevice,
    /// Sketch points snap to the 3D view's grid (its step follows the zoom) where nothing else
    /// snaps (issue #140). Off unless the user turns it on.
    #[serde(default)]
    pub snap_to_grid: bool,
    /// The ground grid's look, or none ([`GridStyle`]).
    #[serde(default)]
    pub grid: GridStyle,
    /// What the frame-stats panel shows ([`FrameStatsMode`]); nothing unless asked for.
    #[serde(default)]
    pub frame_stats: FrameStatsMode,
    /// How finely the parts of a big scene are drawn ([`DisplayChoice`]).
    #[serde(default)]
    pub display_quality: DisplayChoice,
    /// How the origin is drawn ([`OriginStyle`]).
    #[serde(default)]
    pub origin: OriginStyle,
    /// Which way of moving a SpaceMouse's cap zooms ([`SpaceMouseZoom`]).
    #[serde(default)]
    pub space_mouse_zoom: SpaceMouseZoom,
    /// A SpaceMouse's speed, pan, zoom and turn alike, in percent of the default (one of
    /// [`SPACE_MOUSE_SPEEDS`]).
    #[serde(default = "default_space_mouse_speed")]
    pub space_mouse_speed: u16,
    /// What the navigation gizmo looks like ([`GizmoStyle`]).
    #[serde(default)]
    pub gizmo: GizmoStyle,
    /// How tool and feature icons are drawn ([`IconStyle`]).
    #[serde(default)]
    pub icons: IconStyle,
    /// The tool the toolbar's Fillet and Chamfer button starts ([`EdgeTool`]).
    #[serde(default)]
    pub edge_tool: EdgeTool,
    /// Experimental work, each flag off unless the user turns it on (Preferences › Feature
    /// flags).
    #[serde(default)]
    pub feature_flags: FeatureFlags,
    /// Kernel work on another peer, and for others (the P2P compute flags, issue #146).
    #[serde(default)]
    pub compute: ComputePreferences,
}

/// Feature flags: experimental work, off for everyone unless they opt in, so it can ship before
/// it is finished. A run can turn them on without saving with `CADRS_FEATURE_FLAGS=<name>,…`
/// (a scenario with its `feature_flags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FeatureFlags {
    /// Shops, quotes and orders between people: organizations, requests for quotes, the
    /// marketplace's shops, contacts, linked devices, credits and the public chat.
    #[serde(default)]
    pub social: bool,
    /// P2P Compute Use: rebuilds and the other kernel work go to a peer of
    /// [`ComputePreferences::peers`], while one can be reached (this machine's kernel otherwise).
    #[serde(default)]
    pub p2p_compute_use: bool,
    /// P2P Compute Provide: this machine does the kernel work of the peers in
    /// [`ComputePreferences::allowed`], while cadrs runs and is online.
    #[serde(default)]
    pub p2p_compute_provide: bool,
}

impl FeatureFlags {
    /// Every flag's name, as `CADRS_FEATURE_FLAGS` and a scenario's `feature_flags` give it.
    pub const NAMES: [&'static str; 3] = ["social", "p2p_compute_use", "p2p_compute_provide"];

    /// Turns the flag called `name` on or off; `false` when there is no such flag.
    pub fn set(&mut self, name: &str, on: bool) -> bool {
        match name.trim() {
            "social" => self.social = on,
            "p2p_compute_use" => self.p2p_compute_use = on,
            "p2p_compute_provide" => self.p2p_compute_provide = on,
            _ => return false,
        }
        true
    }

    /// The flags on in `self` or in `other`.
    pub fn or(self, other: FeatureFlags) -> FeatureFlags {
        FeatureFlags {
            social: self.social || other.social,
            p2p_compute_use: self.p2p_compute_use || other.p2p_compute_use,
            p2p_compute_provide: self.p2p_compute_provide || other.p2p_compute_provide,
        }
    }
}

/// Where kernel work goes besides this machine (issue #146), with the P2P compute flags
/// ([`FeatureFlags::p2p_compute_use`], [`FeatureFlags::p2p_compute_provide`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputePreferences {
    /// While peers compute for this machine, it computes each job too and the first answer is
    /// taken (never slower than working alone); off, it leaves the work to them and computes
    /// only what they can't.
    #[serde(default = "default_true")]
    pub here_too: bool,
    /// The peers whose kernels this machine uses (their cadrs IDs): each Part Studio has its
    /// home on one of them (the same on every machine listing the same peers), and the features
    /// a rebuild computes side by side are spread over them all.
    #[serde(default)]
    pub peers: PeerList,
    /// The peers this machine computes for (their cadrs IDs). Nobody else is served.
    #[serde(default)]
    pub allowed: PeerList,
}

impl Default for ComputePreferences {
    fn default() -> Self {
        Self {
            here_too: true,
            peers: PeerList::default(),
            allowed: PeerList::default(),
        }
    }
}

/// A peer's cadrs ID: its node's public key, written as 64 hexadecimal digits (as iroh writes
/// it; this crate doesn't depend on iroh, which checks that it is a key).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PeerId(pub [u8; 32]);

impl PeerId {
    /// The ID in `text` (64 hexadecimal digits, spaces around it ignored).
    pub fn parse(text: &str) -> Option<PeerId> {
        let t = text.trim().as_bytes();
        if t.len() != 64 {
            return None;
        }
        let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        let mut out = [0u8; 32];
        for (i, pair) in t.chunks(2).enumerate() {
            out[i] = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        Some(PeerId(out))
    }

    /// The first ten digits, for a short mention.
    pub fn short(&self) -> String {
        self.to_string()[..10].to_string()
    }
}

impl std::fmt::Display for PeerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl Serialize for PeerId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PeerId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        PeerId::parse(&text).ok_or_else(|| serde::de::Error::custom("not a cadrs ID"))
    }
}

/// Up to [`PeerList::MAX`] cadrs IDs, saved as their texts. (A fixed number, so the preferences
/// stay a plain value to copy, as [`IpList`].)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PeerList([Option<PeerId>; PeerList::MAX]);

/// Why a text isn't a [`PeerList`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerListError {
    /// This piece of it isn't a cadrs ID.
    NotAnId(String),
    /// It names more than [`PeerList::MAX`].
    TooMany,
}

impl PeerList {
    /// How many IDs a list holds.
    pub const MAX: usize = 16;

    /// The IDs of a text: separated by commas, spaces or new lines, each one once. Says which
    /// piece is not a cadrs ID, or that there are too many.
    pub fn parse(text: &str) -> Result<PeerList, PeerListError> {
        let mut list = PeerList::default();
        let mut n = 0;
        for piece in text
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .filter(|p| !p.is_empty())
        {
            let id =
                PeerId::parse(piece).ok_or_else(|| PeerListError::NotAnId(piece.to_string()))?;
            if list.contains(&id) {
                continue;
            }
            if n == Self::MAX {
                return Err(PeerListError::TooMany);
            }
            list.0[n] = Some(id);
            n += 1;
        }
        Ok(list)
    }

    pub fn iter(&self) -> impl Iterator<Item = PeerId> + '_ {
        self.0.iter().flatten().copied()
    }

    pub fn contains(&self, id: &PeerId) -> bool {
        self.iter().any(|known| known == *id)
    }

    /// The IDs, separated by commas: what [`PeerList::parse`] reads.
    pub fn text(&self) -> String {
        self.iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl Serialize for PeerList {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter().map(|id| id.to_string()))
    }
}

impl<'de> Deserialize<'de> for PeerList {
    /// (A text that is no cadrs ID, from a hand-edited file, is left out; the others kept.)
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let texts = Vec::<String>::deserialize(d)?;
        let mut list = PeerList::default();
        let ids = texts.iter().filter_map(|t| PeerId::parse(t));
        for (slot, id) in list.0.iter_mut().zip(ids) {
            *slot = Some(id);
        }
        Ok(list)
    }
}

/// A language cadrs's interface has a catalog for (`cadrs_ui::i18n::LANGUAGES`, in the same
/// order), saved as its code (`"pt-BR"`); a code this cadrs doesn't know (a newer one's) reads as
/// English, the other preferences kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    Afrikaans,
    German,
    #[default]
    English,
    Spanish,
    French,
    Italian,
    Dutch,
    PortugueseBrazil,
    Russian,
    Japanese,
    ChineseSimplified,
    Korean,
}

impl Serialize for Language {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.code())
    }
}

impl<'de> Deserialize<'de> for Language {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let code = String::deserialize(d)?;
        Ok(Language::from_code(&code).unwrap_or_default())
    }
}

impl Language {
    pub const ALL: [Language; 12] = [
        Language::Afrikaans,
        Language::German,
        Language::English,
        Language::Spanish,
        Language::French,
        Language::Italian,
        Language::Dutch,
        Language::PortugueseBrazil,
        Language::Russian,
        Language::Japanese,
        Language::ChineseSimplified,
        Language::Korean,
    ];

    /// The language with this code (BCP 47), if cadrs has it.
    pub fn from_code(code: &str) -> Option<Language> {
        Language::ALL.into_iter().find(|l| l.code() == code)
    }

    /// Its code (BCP 47), the catalog's file name.
    pub fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::German => "de",
            Language::French => "fr",
            Language::Spanish => "es",
            Language::Italian => "it",
            Language::Dutch => "nl",
            Language::PortugueseBrazil => "pt-BR",
            Language::Russian => "ru",
            Language::Afrikaans => "af",
            Language::ChineseSimplified => "zh-CN",
            Language::Japanese => "ja",
            Language::Korean => "ko",
        }
    }
}

fn default_true() -> bool {
    true
}

/// Online at start in a browser only.
fn default_autoconnect() -> bool {
    cfg!(target_arch = "wasm32")
}

fn default_vsync() -> bool {
    true
}

fn default_rotation_snap_degrees() -> f64 {
    45.0
}
fn default_rotation_snap_tolerance_degrees() -> f64 {
    10.0
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            solidworks_importer: Default::default(),
            mouse: MousePreset::default(),
            mcp: McpPreferences::default(),
            rotation_snap_degrees: default_rotation_snap_degrees(),
            rotation_snap_tolerance_degrees: default_rotation_snap_tolerance_degrees(),
            ui_scale: 100,
            toolbar_rows: default_toolbar_rows(),
            toolbar_style: ToolbarStyle::default(),
            color_scheme: ColorScheme::default(),
            whats_new_seen: 0,
            autoconnect_p2p: default_autoconnect(),
            public_documents: true,
            profile_cpu: false,
            vsync: true,
            language: Language::English,
            last_slicer: None,
            keep_camera_up: false,
            orbit_about_pointer: true,
            sketch_view_normal: false,
            invert_wheel_zoom: false,
            touchpad_swipe: TouchpadSwipe::default(),
            scroll_device: ScrollDevice::default(),
            snap_to_grid: false,
            grid: GridStyle::default(),
            frame_stats: FrameStatsMode::default(),
            display_quality: DisplayChoice::default(),
            origin: OriginStyle::default(),
            space_mouse_zoom: SpaceMouseZoom::default(),
            space_mouse_speed: default_space_mouse_speed(),
            gizmo: GizmoStyle::default(),
            icons: IconStyle::default(),
            edge_tool: EdgeTool::default(),
            feature_flags: FeatureFlags::default(),
            compute: ComputePreferences::default(),
        }
    }
}

/// The SpaceMouse speeds offered (percent of the default).
pub const SPACE_MOUSE_SPEEDS: [u16; 7] = [25, 50, 75, 100, 150, 200, 300];

fn default_space_mouse_speed() -> u16 {
    100
}

/// The interface sizes offered (percent).
pub const UI_SCALES: [u16; 8] = [75, 90, 100, 110, 125, 150, 175, 200];

fn default_ui_scale() -> u16 {
    100
}

/// The numbers of toolbar rows offered.
pub const TOOLBAR_ROWS: std::ops::RangeInclusive<u8> = 1..=5;

fn default_toolbar_rows() -> u8 {
    2
}

impl Preferences {
    /// The wheel's zoom steps from `lines` rolled (> 0 away from the user): > 0 zooms in.
    /// Rolling away zooms in, unless [`Preferences::invert_wheel_zoom`] is on.
    pub fn wheel_zoom(&self, lines: f32) -> f32 {
        if self.invert_wheel_zoom {
            -lines
        } else {
            lines
        }
    }

    /// The SpaceMouse's speed as a factor (1 is the default), kept within the speeds offered.
    pub fn space_mouse_speed_factor(&self) -> f32 {
        f32::from(self.space_mouse_speed.clamp(
            SPACE_MOUSE_SPEEDS[0],
            SPACE_MOUSE_SPEEDS[SPACE_MOUSE_SPEEDS.len() - 1],
        )) / 100.0
    }

    /// The toolbar's rows, kept within the numbers offered.
    pub fn toolbar_row_count(&self) -> u8 {
        self.toolbar_rows
            .clamp(*TOOLBAR_ROWS.start(), *TOOLBAR_ROWS.end())
    }

    /// The interface's scale as a factor (1 is the display's own), kept within the sizes offered.
    pub fn ui_scale_factor(&self) -> f32 {
        f32::from(
            self.ui_scale
                .clamp(UI_SCALES[0], UI_SCALES[UI_SCALES.len() - 1]),
        ) / 100.0
    }
}

impl Preferences {
    pub fn rotation_snap_tolerance_degrees(&self) -> f64 {
        if self.rotation_snap_tolerance_degrees.is_finite()
            && (0.0..=90.0).contains(&self.rotation_snap_tolerance_degrees)
        {
            self.rotation_snap_tolerance_degrees
        } else {
            default_rotation_snap_tolerance_degrees()
        }
    }
    pub fn rotation_snap_degrees(&self) -> f64 {
        if self.rotation_snap_degrees.is_finite()
            && (0.0..=180.0).contains(&self.rotation_snap_degrees)
        {
            self.rotation_snap_degrees
        } else {
            default_rotation_snap_degrees()
        }
    }
    /// The preferences file in a store root.
    pub fn path(root: &Path) -> PathBuf {
        root.join(PREFERENCES_FILE)
    }

    /// Reads the preferences from a store root; the defaults when there is no file or it can't
    /// be read.
    pub fn load(root: &Path) -> Self {
        cadrs_fs::read_to_string(Self::path(root))
            .ok()
            .and_then(|s| ron::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Writes the preferences into a store root.
    pub fn save(&self, root: &Path) -> io::Result<()> {
        let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(io::Error::other)?;
        cadrs_fs::create_dir_all(root)?;
        let path = Self::path(root);
        let tmp = path.with_extension("tmp");
        cadrs_fs::write(&tmp, text)?;
        cadrs_fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MouseButton::Left;

    #[test]
    fn the_wheel_zoom_turns_round_when_inverted() {
        let mut p = Preferences::default();
        // Away from the user (> 0) zooms in by default.
        assert_eq!(p.wheel_zoom(2.0), 2.0);
        p.invert_wheel_zoom = true;
        assert_eq!(p.wheel_zoom(2.0), -2.0);
        assert_eq!(p.wheel_zoom(-0.5), 0.5);
        // A file from before the setting reads with it off.
        let old: Preferences = ron::from_str("(mouse: Onshape)").unwrap();
        assert!(!old.invert_wheel_zoom);
    }

    /// A file from before the touchpad's settings, and one from a newer cadrs with a choice
    /// this one doesn't know, read with the defaults and nothing else lost.
    #[test]
    fn the_touchpad_settings_default_to_rotate_and_automatic() {
        let old: Preferences = ron::from_str("(mouse: SolidWorks)").unwrap();
        assert_eq!(old.touchpad_swipe, TouchpadSwipe::Rotate);
        assert_eq!(old.scroll_device, ScrollDevice::Automatic);
        let newer: Preferences = ron::from_str(
            "(mouse: SolidWorks, touchpad_swipe: \"roll\", scroll_device: \"touchpad\")",
        )
        .unwrap();
        assert_eq!(newer.touchpad_swipe, TouchpadSwipe::Rotate);
        assert_eq!(newer.scroll_device, ScrollDevice::Touchpad);
        assert_eq!(newer.mouse, MousePreset::SolidWorks);
        for swipe in TouchpadSwipe::ALL {
            assert_eq!(TouchpadSwipe::from_code(swipe.code()), Some(*swipe));
        }
    }

    #[test]
    fn experimental_features_are_off_unless_turned_on() {
        let p = Preferences::default();
        assert!(!p.feature_flags.social);
        // A file from before feature flags reads with them all off.
        let old: Preferences = ron::from_str("(mouse: Onshape)").unwrap();
        assert_eq!(old.feature_flags, FeatureFlags::default());
        let mut f = FeatureFlags::default();
        for name in FeatureFlags::NAMES {
            assert!(f.set(name, true), "{name}");
        }
        assert!(f.social);
        assert!(!f.set("nonsense", true));
        // Kept in preferences.ron.
        let mut p = Preferences::default();
        p.feature_flags.social = true;
        let back: Preferences = ron::from_str(&ron::to_string(&p).unwrap()).unwrap();
        assert!(back.feature_flags.social);
    }

    #[test]
    fn the_mapping_table() {
        let none = Modifiers::NONE;
        let (shift, ctrl, alt) = (Modifiers::SHIFT, Modifiers::CTRL, Modifiers::ALT);
        let p = MousePreset::Onshape;
        assert_eq!(p.action(Right, none), Some(Rotate));
        assert_eq!(p.action(Right, alt), Some(RotateTurntable));
        assert_eq!(p.action(Right, ctrl), Some(Pan));
        assert_eq!(p.action(Middle, none), Some(Pan));
        assert_eq!(p.action(Middle, shift), Some(Zoom));
        // Shift adds nothing to a right drag: it still rotates.
        assert_eq!(p.action(Right, shift), Some(Rotate));
        assert_eq!(p.action(Left, none), None);

        let p = MousePreset::SolidWorks;
        assert_eq!(p.action(Middle, none), Some(Rotate));
        assert_eq!(p.action(Middle, ctrl), Some(Pan));
        assert_eq!(p.action(Middle, shift), Some(Zoom));
        assert_eq!(p.action(Right, none), None);
        assert!(!p.navigates_with(Right));

        let p = MousePreset::Inventor;
        assert_eq!(p.action(Middle, none), Some(Pan));
        assert_eq!(p.action(Middle, shift), Some(Rotate));
        assert_eq!(p.action(Middle, ctrl), Some(Zoom));

        let p = MousePreset::Creo;
        assert_eq!(p.action(Middle, none), Some(Rotate));
        assert_eq!(p.action(Middle, shift), Some(Pan));
        assert_eq!(p.action(Middle, ctrl), Some(Zoom));
        assert_eq!(p.action(Right, none), None);
    }

    #[test]
    fn sheets_pan_with_the_rotate_and_pan_gestures() {
        // D2.2: Onshape's sheet pans with a right or a middle drag.
        let p = MousePreset::Onshape;
        assert_eq!(
            p.sheet_action(Right, Modifiers::NONE),
            Some(SheetAction::Pan)
        );
        assert_eq!(
            p.sheet_action(Middle, Modifiers::NONE),
            Some(SheetAction::Pan)
        );
        assert_eq!(
            p.sheet_action(Middle, Modifiers::SHIFT),
            Some(SheetAction::Zoom)
        );
        let p = MousePreset::SolidWorks;
        assert_eq!(p.sheet_action(Right, Modifiers::NONE), None);
        assert_eq!(
            p.sheet_action(Middle, Modifiers::NONE),
            Some(SheetAction::Pan)
        );
    }

    #[test]
    fn gestures_read_for_the_preferences() {
        assert_eq!(
            MousePreset::Onshape.gestures(Pan),
            vec!["Middle drag", "Ctrl+Right drag"]
        );
        assert_eq!(
            MousePreset::SolidWorks.gestures(Zoom),
            vec!["Scroll wheel", "Shift+Middle drag"]
        );
        assert_eq!(MousePreset::Creo.gestures(Rotate), vec!["Middle drag"]);
    }

    #[test]
    fn invalid_snap_preferences_use_the_default_without_affecting_other_choices() {
        for value in [-1.0, 181.0, f64::NAN, f64::INFINITY] {
            let p = Preferences {
                rotation_snap_degrees: value,
                ..Preferences::default()
            };
            assert_eq!(p.rotation_snap_degrees(), 45.0);
        }
        assert_eq!(
            Preferences {
                rotation_snap_degrees: 0.0,
                ..Preferences::default()
            }
            .rotation_snap_degrees(),
            0.0
        );
        for value in [-1.0, 91.0, f64::NAN, f64::INFINITY] {
            let p = Preferences {
                rotation_snap_tolerance_degrees: value,
                ..Preferences::default()
            };
            assert_eq!(p.rotation_snap_tolerance_degrees(), 10.0);
        }
    }

    #[test]
    fn an_ip_list_reads_what_it_writes_and_says_what_is_not_an_address() {
        let list = IpList::parse("192.168.1.20,10.0.0.5  fd00::7\n192.168.1.20").unwrap();
        assert_eq!(list.text(), "192.168.1.20, 10.0.0.5, fd00::7");
        assert_eq!(IpList::parse(&list.text()), Ok(list));
        assert_eq!(IpList::parse(""), Ok(IpList::default()));
        assert_eq!(IpList::parse("10.0.0.5, nope"), Err("nope".to_string()));
        assert_eq!(
            IpList::parse("192.168.1.0/24"),
            Err("192.168.1.0/24".to_string())
        );
        let many: Vec<String> = (0..=IpList::MAX).map(|i| format!("10.0.0.{i}")).collect();
        assert!(IpList::parse(&many.join(",")).is_err());
        // Local only unless chosen otherwise, for a file from before the choice too.
        assert_eq!(McpPreferences::default().access, McpAccess::Local);
        let old: McpPreferences = ron::from_str("(enabled: true, port: 7680)").unwrap();
        assert_eq!(
            (old.access, old.allowed),
            (McpAccess::Local, IpList::default())
        );
    }

    #[test]
    fn the_p2p_compute_flags_are_off_and_named() {
        let d = Preferences::default();
        assert!(!d.feature_flags.p2p_compute_use && !d.feature_flags.p2p_compute_provide);
        assert_eq!(d.compute, ComputePreferences::default());
        let mut f = FeatureFlags::default();
        assert!(f.set("p2p_compute_use", true) && f.p2p_compute_use && !f.p2p_compute_provide);
        assert!(f.set(" p2p_compute_provide", true) && f.p2p_compute_provide);
        assert!(!f.set("p2p_compute", true));
        assert_eq!(
            FeatureFlags::default().or(FeatureFlags {
                p2p_compute_use: true,
                ..Default::default()
            }),
            FeatureFlags {
                p2p_compute_use: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn a_cadrs_id_is_64_hexadecimal_digits() {
        let text = "a560c0cfdeaac54cde945476f851486bbdf584adc280c4120616b06a6b10ba6f";
        let id = PeerId::parse(text).unwrap();
        assert_eq!(id.to_string(), text);
        assert_eq!(id.short(), "a560c0cfde");
        assert_eq!(
            PeerId::parse(&format!("  {}\n", text.to_uppercase())),
            Some(id)
        );
        assert_eq!(PeerId::parse(&text[1..]), None);
        assert_eq!(PeerId::parse(&text.replace('a', "g")), None);
        // A list: separated by commas, spaces or lines, each once; a bad piece is named.
        let other = "01".repeat(32);
        let list = PeerList::parse(&format!("{text},\n{other} {text}")).unwrap();
        assert_eq!(list.iter().count(), 2);
        assert!(list.contains(&id));
        assert_eq!(list.text(), format!("{text}, {other}"));
        assert_eq!(
            PeerList::parse("ab, nope").unwrap_err(),
            PeerListError::NotAnId("ab".into())
        );
        let many: Vec<String> = (0..=PeerList::MAX).map(|i| format!("{i:064x}")).collect();
        assert_eq!(
            PeerList::parse(&many.join(" ")).unwrap_err(),
            PeerListError::TooMany
        );
        // A hand-edited file's bad ID is left out, the others kept.
        let read: PeerList = ron::from_str(&format!("[\"{text}\", \"junk\"]")).unwrap();
        assert_eq!(read.text(), text);
    }

    #[test]
    fn preferences_round_trip_through_the_store_root() {
        let dir = std::env::temp_dir().join(format!("cadrs-prefs-test-{}", std::process::id()));
        let _ = cadrs_fs::remove_dir_all(&dir);
        assert_eq!(Preferences::load(&dir), Preferences::default());
        let p = Preferences {
            solidworks_importer: Default::default(),
            mouse: MousePreset::SolidWorks,
            mcp: McpPreferences {
                enabled: true,
                port: 7700,
                access: McpAccess::Allowed,
                allowed: IpList::parse("192.168.1.20, fd00::7").unwrap(),
            },
            rotation_snap_degrees: 22.5,
            rotation_snap_tolerance_degrees: 15.0,
            ui_scale: 125,
            toolbar_rows: 3,
            toolbar_style: ToolbarStyle::Buttons,
            color_scheme: ColorScheme::Dark,
            whats_new_seen: 1,
            autoconnect_p2p: true,
            public_documents: false,
            profile_cpu: true,
            vsync: false,
            language: Language::PortugueseBrazil,
            last_slicer: Some(0),
            keep_camera_up: true,
            orbit_about_pointer: false,
            sketch_view_normal: true,
            invert_wheel_zoom: true,
            touchpad_swipe: TouchpadSwipe::Pan,
            scroll_device: ScrollDevice::Touchpad,
            snap_to_grid: true,
            grid: GridStyle::Off,
            frame_stats: FrameStatsMode::Fps,
            display_quality: DisplayChoice::Low,
            origin: OriginStyle::Axes,
            space_mouse_zoom: SpaceMouseZoom::ForwardBackward,
            space_mouse_speed: 150,
            gizmo: GizmoStyle::WireCube,
            icons: IconStyle::Mono,
            edge_tool: EdgeTool::Chamfer,
            feature_flags: FeatureFlags {
                social: true,
                p2p_compute_use: true,
                p2p_compute_provide: true,
            },
            compute: ComputePreferences {
                here_too: false,
                peers: PeerList::parse(&"ab".repeat(32)).unwrap(),
                allowed: PeerList::parse(&format!("{}, {}", "01".repeat(32), "FE".repeat(32)))
                    .unwrap(),
            },
        };
        p.save(&dir).unwrap();
        assert_eq!(Preferences::load(&dir), p);
        // A language this cadrs doesn't know reads as English, the rest kept.
        let saved = cadrs_fs::read_to_string(Preferences::path(&dir)).unwrap();
        assert!(saved.contains("\"pt-BR\""), "{saved}");
        cadrs_fs::write(
            Preferences::path(&dir),
            saved.replace("\"pt-BR\"", "\"tlh\""),
        )
        .unwrap();
        assert_eq!(
            Preferences::load(&dir),
            Preferences {
                language: Language::English,
                ..p
            }
        );
        // A file from before the MCP server (and P2P's switch) reads with both off.
        cadrs_fs::write(Preferences::path(&dir), "(mouse: Creo)").unwrap();
        assert_eq!(
            Preferences::load(&dir),
            Preferences {
                mouse: MousePreset::Creo,
                ..Preferences::default()
            }
        );
        // An unreadable file reads as the defaults.
        cadrs_fs::write(Preferences::path(&dir), "not ron").unwrap();
        assert_eq!(Preferences::load(&dir), Preferences::default());
        let _ = cadrs_fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_older_file_without_a_ui_scale_reads_as_100_percent() {
        let p: Preferences = ron::from_str("(mcp: (enabled: true, port: 7690))").unwrap();
        assert_eq!(p.ui_scale, 100);
        assert_eq!(p.ui_scale_factor(), 1.0);
        assert_eq!(p.toolbar_rows, 2);
        assert_eq!(
            Preferences {
                toolbar_rows: 9,
                ..p
            }
            .toolbar_row_count(),
            5
        );
        assert_eq!(p.color_scheme, ColorScheme::System);
        // From before the vsync switch: vsync on.
        assert!(p.vsync);
        assert_eq!(Preferences { ui_scale: 150, ..p }.ui_scale_factor(), 1.5);
        // Out of range: the nearest size offered.
        assert_eq!(
            Preferences {
                ui_scale: 1000,
                ..p
            }
            .ui_scale_factor(),
            2.0
        );
    }

    /// The grid and the frame panel are saved by code; one this cadrs doesn't know (a newer
    /// one's) reads as the default and keeps the other preferences.
    #[test]
    fn the_display_quality_is_saved_by_its_code() {
        use crate::display::{DisplayQuality, DisplaySetting};
        let p: Preferences = ron::from_str("()").unwrap();
        assert_eq!(p.display_quality, DisplayChoice::Automatic);
        assert_eq!(p.display_quality.setting(), DisplaySetting::Automatic);
        let p: Preferences = ron::from_str(r#"(display_quality: "draft")"#).unwrap();
        assert_eq!(p.display_quality, DisplayChoice::Draft);
        assert_eq!(
            p.display_quality.setting(),
            DisplaySetting::Fixed(DisplayQuality::Draft)
        );
        let text = ron::to_string(&p).unwrap();
        assert!(text.contains(r#"display_quality:"draft""#), "{text}");
        // One a newer cadrs wrote reads as the default.
        let p: Preferences = ron::from_str(r#"(display_quality: "finest")"#).unwrap();
        assert_eq!(p.display_quality, DisplayChoice::Automatic);
        // Each choice is the setting of its name.
        for c in DisplayChoice::ALL {
            assert_eq!(c.code(), c.setting().key());
        }
    }

    #[test]
    fn grid_and_frame_stats_read_by_code() {
        let p = Preferences::default();
        assert_eq!(p.grid, GridStyle::Lines);
        assert_eq!(p.frame_stats, FrameStatsMode::Off);
        assert_eq!(p.origin, OriginStyle::Dot);
        let text = ron::to_string(&Preferences {
            grid: GridStyle::Crossed,
            frame_stats: FrameStatsMode::Details,
            ..p
        })
        .unwrap();
        assert!(text.contains(r#"grid:"crossed""#), "{text}");
        let back: Preferences = ron::from_str(&text).unwrap();
        assert_eq!(back.grid, GridStyle::Crossed);
        assert_eq!(back.frame_stats, FrameStatsMode::Details);
        let newer: Preferences =
            ron::from_str(r#"(grid: "dots", frame_stats: "graph", ui_scale: 125)"#).unwrap();
        assert_eq!(newer.grid, GridStyle::Lines);
        assert_eq!(newer.frame_stats, FrameStatsMode::Off);
        assert_eq!(newer.ui_scale, 125);
    }
}
