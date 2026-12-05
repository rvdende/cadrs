<!-- Made from the code: CADRS_BLESS=1 cargo test -p cadrs_app --lib docs_reference writes this page again. Don't edit it by hand. -->

# Preferences

The app menu's **Preferences…** opens them. The search box at the top finds a setting in any section, and **Restore Defaults** puts back the defaults of the section shown. Preferences belong to your computer, not to a document. The browser version has no AI assistants section, and no vertical sync or profiling settings.

## Interface

How cadrs looks, and what the 3D view shows.

### Appearance

- **Color scheme:** System · Light · Dark. Default: System.
- **Icons:** Coloured · Mono (one colour). Default: Coloured.
- **UI scale:** 75% · 90% · 100% (display default) · 110% · 125% · 150% · 175% · 200%. Default: 100% (display default).
- **Toolbar style:** Buttons only · Buttons with labels. Default: Buttons with labels.
- **Toolbar rows:** 1 · 2 · 3 · 4 · 5. Default: 2.
- **Language:** Afrikaans · Deutsch · English · Español · Français · Italiano · Nederlands · Português (Brasil) · Русский. Default: English.

  Takes effect when you press Apply or OK.

### Grid and origin

- **Grid:** Off · Crossed · Lines. Default: Lines.
- **Origin:** Hidden · Dot · Axes (X, Y, Z). Default: Dot.
- **Navigation gizmo:** Ball (X, Y, Z) · Cube with named faces (Onshape's) · Wire cube. Default: Ball (X, Y, Z).

### Display

- **Frame stats:** Off · Frame rate · Frame rate and details. Default: Off.
- **Display quality:** Automatic · Draft · Low · Medium · Full. Default: Automatic.

  How finely the parts of a big assembly are drawn. Automatic draws each part as finely as its size on screen needs, and coarser while the view is slow. Picks, measurements and exports always use the exact parts.
- **Display:** Vertical sync (VSync), on by default.

  On, frames wait for the screen's refresh. Off, they are drawn as fast as they are made: the frame rate shows what a frame costs, but cadrs uses more power.
- **Profiling:** Time systems, off by default.

  Shows where each frame's CPU time goes, system by system. It slows cadrs down, so it's off unless you need it. Takes effect at the next start.

## Navigation

How the mouse, a touchpad and a touch screen move the view.

### 3D view mouse controls

- **Mouse controls:** Onshape · SolidWorks · Inventor · Creo. Default: Onshape.
- **Wheel zoom:** Invert zoom direction, off by default.

  Off, rolling the wheel away from you zooms in. On, rolling it toward you zooms in.

What each choice of Mouse controls does with the mouse:

| | Onshape | SolidWorks | Inventor | Creo |
| --- | --- | --- | --- | --- |
| Rotate | Right drag | Middle drag | Shift+Middle drag | Middle drag |
| Rotate without roll | Alt+Right drag | — | — | — |
| Pan | Middle drag, Ctrl+Right drag | Ctrl+Middle drag | Middle drag | Shift+Middle drag |
| Zoom | Scroll wheel, Shift+Middle drag | Scroll wheel, Shift+Middle drag | Scroll wheel, Ctrl+Middle drag | Scroll wheel, Ctrl+Middle drag |

### View

- **Camera:** Keep camera up, off by default.

  Rotating turns about the vertical and tilts, without rolling the view.
- **Rotate:** About the part under the pointer, on by default.

  A rotate drag that starts on a part turns about the point under the pointer, which stays where it is. Started over empty space, it turns about the middle of the view.
- **Sketch:** View normal to the sketch plane, off by default.

  When a sketch gets its plane, and when one is opened for editing, the view turns square to it, as N does.

### Touchpad

- **Two-finger swipe:** Rotates the view · Pans the view · Zooms, as the wheel does. Default: Rotates the view.

  In a 3D view. Shift with the swipe does the other of rotate and pan; a pinch, or Ctrl with the swipe, zooms. A drawing's sheet, a board and a node graph are panned.
- **Scrolling with:** Automatic · A mouse wheel · A touchpad. Default: Automatic.

  A mouse wheel zooms; a touchpad's two fingers do what is set above. Automatic tells them apart where the system says which it is. Choose one if the view zooms when you swipe, or turns when you roll the wheel.

### Touch screen

- **One finger**

  A tap is a click. Dragged, it rotates the 3D view and scrolls a list. Where a drag belongs to a tool it is the left mouse button: in a sketch, on a drawing or a board, on a handle, and on a part of an assembly.
- **Two fingers**

  Moved together they pan the view; pinched, they zoom about the point between them.
- **Touch and hold**

  Lifted without moving, it is a right-click, which opens the menu. Dragged, it is the left mouse button anywhere: a box to select by, a slider, a dialog moved.

### SpaceMouse

- **Zoom by:** Pulling up and pushing down · Moving forward and backward. Default: Pulling up and pushing down.

  The other of the two moves the view up and down.
- **Speed:** 25% · 50% · 75% · 100% · 150% · 200% · 300%. Default: 100%.

## Assembly

How parts move in an assembly, and how parts and assemblies are numbered.

### Assembly manipulation

- **Rotation snap increment:** default 45 deg.
- **Snap tolerance:** default 10 deg.

  Snap when within the tolerance of an increment. Hold Shift to disable snapping. Increment: 0–180° (0 disables). Tolerance: 0–90°.

### Part numbers

- **Part prefix**
- **Part suffix**
- **Assembly prefix**
- **Assembly suffix**
- **Digits:** default 6.
- **Next number:** default 1.

  Shared by all your documents and kept between sessions, so a number is never given twice. It can be raised, not lowered.
- **Next numbers**

## Import

How files from other CAD programs are read.

### SolidWorks

- **SolidWorks importer:** Automatic · cadrs only · cadmpeg. Default: Automatic.

  Automatic: cadrs's own reader, with the part's feature history; cadmpeg where it finds no body. cadrs only: the history, or the saved body beside it. cadmpeg: the part's body alone, as STEP.

## Collaboration

Sharing documents, peer to peer.

### Network

- **cadrs ID**
- **P2P networking:** Connect when cadrs starts, off by default.

  Documents are shared peer to peer, with no server, through iroh's relays. Off, cadrs stays offline until you connect with the network button in the top bar, or share. Give your cadrs ID to someone who wants to share a document with you.

### Public documents

- **Public documents:** Find public documents while online, on by default.
- **Seed peers**

## AI assistants (MCP)

Letting AI assistants on this computer work in cadrs.

### MCP server

- **MCP server:** Enabled, off by default.
- **Endpoint**
- **Port**

  While it is on, AI assistants on this computer (Claude, Cursor, …) can create and edit documents.
- **Access:** This computer only · Allowed addresses · Anyone on the network. Default: This computer only.

  The server has no password. "This computer only" also refuses web pages of other sites. With the other two it listens on the network: "Anyone" lets every computer that can reach this one create, edit, read and write files through cadrs.

## Feature flags

Features still being built. Each is off unless you turn it on, and may change or break in a later version.

### Features in progress

- **Shops, quotes and orders:** Experimental, off by default.

  Organizations and shops, requests for quotes and orders, contacts, linking your devices, credits and the public chat, peer to peer. Experimental: what you make with it may not carry over to a later version, and the people you deal with need it turned on too.
- **P2P Compute Use:** Experimental, off by default.

  Rebuilds, exports and drawing views also go to the computers listed below, which compute them and send the results back. For heavy documents: each Part Studio goes to the same computer every time, so it keeps what it worked out. Needs the network on.
- **P2P Compute Provide:** Experimental, off by default.

  This computer does the geometry work of the computers listed below, while cadrs is online. Their documents' features come here to be computed; what is worked out is kept and shared by everyone it computes for.
