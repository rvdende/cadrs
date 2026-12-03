# Issues 230 and 305: notes

#230 is feedback passed on from the Bevy Discord: (a) "better touchpad control: two-finger
pinch for zoom, two-finger swipes for pan (or orbit) and a modifier + two-finger swipe for
orbit (or pan)", and (b) a personal preference for "ribbon" toolbars with text under the icons.
#305 asks, with no more words than its title, for "mobile, tablet and laptop trackpad
gestures". One piece of work answers (a) and #305.

**1. What problem did they have, apart from the fix they suggest?** Without a mouse cadrs could
not be used. A laptop's two-finger swipe arrived as a mouse wheel and zoomed, so there was no
way to turn or pan the view without a mouse's right and middle buttons; a pinch did nothing. A
touch screen did nothing at all: no code read a finger.

**2. Does solving it serve what cadrs is, and does it fit where it is heading?** Yes. It is what
people already know from every other 3D program on a laptop and from every phone, and the
browser build is the first cadrs many will see, often on a laptop without a mouse or on a
tablet.

**3. What is the best way to solve it in cadrs, and is that what they asked for?** What they
asked, built once for every view instead of per view:

- A gesture layer in `cadrs_ui::gesture`. A scroll is no longer "the wheel": each view asks
  what the scroll means (`Scrolls::intent`): a wheel's lines zoom as before; a touchpad's two
  fingers rotate a 3D view (pan a flat one), Shift does the other, and Ctrl or a pinch zooms.
- Fingers on a touch screen become the mouse pointer's input, so every button, list, dialog
  and tool works without knowing about touch: a tap is a click; a finger held is a right-click
  when lifted and the left button when dragged; one finger dragged rotates a 3D view, scrolls
  what scrolls, or is the left button where a drag is a tool's (a sketch, a sheet, a board, a
  handle, a part in an assembly: `cadrs_app::gestures::swipe_role`); two fingers pan and pinch
  a view (`ViewGesture`).
- The default is rotate, with Shift to pan, because turning is what a 3D view is moved by most
  and what the issue's first reading asks; **Preferences › Navigation › Touchpad** has the other
  ("Pans the view", Shift rotates) and the old behaviour ("Zooms, as the wheel does").

## Where a touchpad can be told from a wheel, and where not

| Platform | A swipe arrives as | A pinch arrives as | Automatic |
| --- | --- | --- | --- |
| macOS | pixels | a pinch gesture | right |
| Linux, Wayland | pixels | nothing (winit 0.30 reports no pinch) | swipe right; Ctrl+swipe zooms |
| Linux, X11 | lines, as a wheel | nothing | taken for a wheel: choose **A touchpad** |
| Windows | lines (fractions of them), as a wheel | Ctrl with the wheel | swipe taken for a wheel: choose **A touchpad**; the pinch zooms either way |
| A browser | pixels, as a wheel's are too | Ctrl with the wheel, no key pressed | guessed from the scroll |

- In a browser every scroll is in pixels. `ScrollState::note` guesses per run of scrolls (a
  pause of 0.4 s starts a new run): a scroll sideways, or a small one, is fingers; a scroll of
  30 px or more at once, or a whole multiple of 4.000244 px (a line mouse on macOS), is a
  wheel. A run that looked like fingers once stays fingers. A wrong guess is what the
  **Scrolling with** preference is for.
- A pinch's Ctrl is no key press. It is read from the window system's own modifiers
  (`cadrs_app::gestures::window_modifiers`), or the pinch would be a plain swipe.

## What a touch does, and why

- One finger rotates in a Part Studio, where a mouse's left drag selects by a box. Rotating is
  what one finger does in every 3D viewer on a phone; selecting by a box is touch and hold,
  then drag. In a sketch, on a sheet and on a board one finger draws and drags, since that is
  the work there, and two fingers move the view.
- A finger's first move waits one frame after it lands (`Touching::waiting`), so that the app
  has said what is under the finger before the drag is decided.
- A finger's scroll is in logical pixels and marked (`ScrollState::from_touch`): what scrolls
  goes exactly as far as the finger, and a number field does not step as it does under the
  wheel (a finger on its way down a dialog would change a dimension).
- After a touch the pointer stays where the finger was, as a browser leaves it. An element's
  tooltip comes when a finger rests on it, which is how a touch screen reads one.
- The toolbar scrolls sideways when the window is too narrow for its tools (it was clipped,
  and the tools past the edge could not be reached): `cadrs_ui::WheelScrollStrip`.

## Limits

- No native pinch on Linux and Windows: winit 0.30 reports pinch gestures on macOS and iOS
  only. Ctrl+swipe zooms there; on Windows the system sends a pinch as Ctrl with the wheel,
  which zooms. (Not seen on a Windows machine: read from winit's source and Windows's
  documented behaviour.)
- Safari reports a touchpad's pinch through its own gesture events, which winit does not
  deliver. Ctrl+swipe zooms there.
- No kinetic scrolling: a list stops when the finger lifts.
- The panels' own small views (the repair panel's, the sheet metal flat pattern's, a node
  graph) take a touchpad's gestures and one finger's pan, not a two-finger pinch on a touch
  screen.
- A three-finger gesture does nothing.
- cadrs has no layout of its own for a phone's screen and no on-screen keyboard of its own; a
  phone's browser shows none for a canvas, so text can't be typed there without a keyboard.
- Nothing here was tried on a real touchpad or touch screen: this machine has neither. What a
  window system sends was read from winit's and Bevy's source, and the behaviour is checked by
  scenarios that give the app the same events (`scenarios/gestures_*.ron`).

## The toolbar (the issue's second request)

"I prefer ribbon toolbars with text under icons, but that might just be me." Not built, and the
issue stays open for it. What was looked at:

- The tools have no short names. A button's tooltip is its name with more ("Import (a STEP,
  IGES, BREP or STL file)", "Linear, Circular and Curve pattern", "Revolve (Shift+W)"), so text
  under the icons needs a short name for some 200 tools in twelve languages.
- A Part Studio has about 35 tools in one row, 32 px each. With a name under each, the row is
  two to three times as wide as a laptop's screen. A ribbon answers that with tabs of tools
  ("Model", "Surface", "Sheet metal"), which is a different toolbar from the one people coming
  from Onshape know, and a second one to keep.
- What the person lacks is the tools' names at a glance. cadrs gives them on hover (the
  tooltip, then the card with the tool's example), by the toolbar's search (Alt+C), and in the
  tool menus.

**Recommendation:** not a ribbon. If names under icons are wanted, the first step is a short
name per tool (useful to the search and the menus too), then a preference that shows them in a
toolbar that scrolls sideways, which this work added. That is a decision about where the
interface goes, so it is left for its owner.
