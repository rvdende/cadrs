# PCB Studio

A PCB Studio holds circuit boards and the electronic components on them. A board is designed
here, as a schematic and a layout, or brought in from an electronics program as ECAD files.
Either way it is shown in 3D with its components, and can go into an assembly or a Part Studio.

Create one with **+** in the tab bar, then **Create PCB Studio**.

The panel on the left lists the studio's **Boards** and **Components**:

- **+** beside **Boards** creates a board with a 100 × 80 mm outline and lets you type its name.
  Click a board to show it (the board shown is bold and blue), double-click it to rename it, and
  right-click it for **Delete this board**.
- **+** beside **Components** creates a component, a schematic symbol with its footprint, and
  lets you type its name. Click it to open its editors; right-click it for **Edit**, **Copy**,
  **Rename**, **Delete** and more.
- Each board is listed under **Components** too: click it there to list its packages, and click
  a package to see that part alone on a grid.

A board made with **+**, or imported from a KiCad project, has a switch at the top of the view:
**Schematic**, **Layout** and **3D**. A component being edited has **Symbol**, **Footprint** and
**3D**. A board that came from IDF files or from a sync has no schematic or layout, and is shown
in 3D only.

The schematic, layout, symbol and footprint views are flat drawings with a strip of tools
down the right edge of the view. In them the wheel zooms about the pointer, a right or
middle drag pans, and <kbd>F</kbd> fits the drawing; two fingers on a touchpad or a touch
screen pan, and a pinch zooms
([Touchpads and touch screens](../concepts/window.md#touchpads-and-touch-screens)). In 3D, orbit with the right mouse
button, pan with the middle button and zoom with the wheel; a click selects a component,
and <kbd>Ctrl</kbd> or <kbd>Shift</kbd> adds to the selection.

Every change is an undo step, as in the other tabs. The sections below follow the toolbar at the
top, the two buttons on the view's right edge, and then each view's tool strip.

## Import ECAD files

Import ECAD files adds boards from files written by an electronics program: an IDF board file
(`.emn`) with its library file (`.emp`), or a KiCad project.

- **Choose Files** opens a file picker: pick the `.emn` and its `.emp` together
  (<kbd>Ctrl</kbd>+click picks several), or a `.kicad_pro`, `.kicad_pcb` or `.kicad_sch` file.
- **Import** adds a board for each `.emn` with its `.emp` and for each KiCad project, and shows
  the last one.
- A message names the boards that came in, with how many components each has, and says what
  could not be read.

An IDF board has an outline and component placements only, so it is shown in 3D. A KiCad project
comes in with its schematic, layout and design rules, and is edited like a board made here. Each
board imported is one undo step.

## Export this board to IDF

Export this board to IDF writes the board shown as IDF files, the exchange format that
electronics programs read. The button is greyed while the studio has no board.

- **Write to IDF Version:** **IDF 2.0** or **IDF 3.0** (3.0 to begin with). IDF 2.0 files are
  written without keep-in and keep-out areas.
- **Export** writes `<board>.zip`, which holds the board's `.emn` and `.emp` files, to your
  Downloads folder.
- The message that follows says where the file is, and **Open .emn** in it shows the board
  file's text.

## Sync a Part Studio or assembly with PCB Studio

Sync makes a board from the parts of a Part Studio or an assembly, or updates the board that was
made from that tab before. It tells the board, its keep areas and its components apart by their
part names.

- **Select part studio or assembly to use:** the tab to read.
- **Top face of board part is parallel to:** **Top Plane**, **Front Plane** or **Right Plane**.
- A part whose name contains "board" or "PCB" is the board, and parts named "Keep-in" or
  "Keep-out" (more words may follow) are its keep areas.
- **OK** builds the board in the background, then adds it under the tab's name, or updates
  the board synced from that tab before.

Names are matched without regard to case. When several parts are named as a board, the first is
used. Component instances that [Create an assembly from this ECAD
data](#create-an-assembly-from-this-ecad-data) made are read back from where the assembly has
them now, so moving a component in the assembly and syncing again moves it on the board. Parts
that are none of these are left out, and the message lists them after "Not translated:".

## Create an assembly from this ECAD data

Create an assembly from this ECAD data builds a Part Studio and an Assembly from the board
shown, so the board and its components can be used with the rest of a design. The button is
greyed while the studio has no board.

- **Select features to include in the assembly:** **Board**, **Components** and **Keep-In and
  Keep-Out Areas** (off to begin with).
- **OK** builds the tabs in the background, with a progress card at the bottom of the view. You
  can keep working meanwhile.
- When it is done, the Part Studio and Assembly, named after the board, are added as one undo
  step, and **Open assembly** in the message goes to the assembly.

The components are made as component documents, one document for each package, which the
assembly references. They go in the component folder (see [PCB Studio
settings](#pcb-studio-settings)), and a package that already has a document reuses it.

## Search designators, packages, part numbers and boards

Search finds components by designator, package or part number, and boards by name. Type in the
**Search** field and press <kbd>Enter</kbd>, or click the magnifier.

- A match is the text anywhere in a name, in capitals or not.
- The matches light up in the view and in the bill of materials, and the first is shown: a
  component is selected and framed.
- A counter such as "1 of 5" appears beside the field, with arrows to step through the matches.
- A match on another board shows that board.

The matches on the board shown come first, the board's own name before its components in
designator order, then those of the other boards.

## Clear search

Clear search ends a search: it empties the **Search** field and takes the highlight off the
matches.

- The counter and the arrows beside the field go away.
- The matches are no longer lit in the view or in the bill of materials.
- The component the search selected is deselected, unless you selected something else since.

## Previous result

Previous result steps to the match before the current one, selects it and frames it in the
view. The arrow shows while a search is on.

- From the first match it goes round to the last.
- A match on another board shows that board.
- The up arrow key does the same while the **Search** field has the focus.

## Next result

Next result steps to the match after the current one, selects it and frames it in the view. The
arrow shows while a search is on.

- From the last match it goes round to the first.
- A match on another board shows that board.
- The down arrow key does the same while the **Search** field has the focus.

## PCB Studio settings

PCB Studio settings says where the studio keeps what it knows about components. The settings
are shared by every PCB Studio in the workspace.

- **Component library document:** the document that maps ECAD packages to their 3D
  representations. The button at the end of the field chooses it.
- **Create new component documents in this folder:** where a document is made for each
  component that is modelled. Its button chooses the folder.
- **Update** saves the settings as one undo step, and **Close** leaves them as they were.

The library's button opens **Select a library document**, which lists the **Default library**
and your documents and has **New library document**. The folder's button opens **Select a
folder**, which has **New folder**. Everyone who uses the PCB Studio needs to be able to write
to the folder.

## PCB Studio help

PCB Studio help opens a short summary of the PCB Studio in the app, for working with boards
that came in as ECAD files.

- **Boards** and **Import ECAD files**: making, showing, renaming, deleting and importing boards.
- **Viewport** and **Components**: moving around the 3D view, and the view of one package.
- **Component properties**, **Bill of materials**, **Search** and **Settings**: the panes on the
  right edge and the rest of the toolbar.

## Component properties

Component properties docks a pane beside the view with the selected component's **Part name**
and **Part number**, and sets how its package is shown in 3D. Click the button again to close
it.

- Click a component in the view, or a package under **Components**, to see it here.
- **Representation:** **None** leaves the package out, **From ECAD data** shows a box from its
  outline and height, and **Custom part** uses a part of a Part Studio.
- **Custom part** opens **Select custom part**: choose the document, its version and the part.
- **Translate**, **Rotate** and **Center** move a custom part on its footprint, and **Accept**
  keeps the move.

**Center** puts the part in the middle of the footprint, standing on the board. The choice of
representation is kept in the component library, so every PCB Studio that uses the library
shows the package the same way.

## Bill of materials

The bill of materials lists a board's components grouped by part, with how many there are of
each. The button on the view's right edge docks it as a pane beside the view, and the one in
the schematic's tool strip opens it as a dialog.

- The pane's columns are **Qty**, **Designator**, **Part name** and **Part number**. Click a
  row to select its components in the view.
- Double-click a designator in the pane to rename it.
- The dialog's columns are **Reference**, **Value**, **Footprint**, **Qty** and **DNP** (do
  not populate), from the schematic's symbols.
- **Export…** in the dialog writes the list as `<board>.csv` in the folder you choose.

In the pane, the row under the pointer lights its components in the view, and a click on a
component in the view selects its row. A row of several components first opens into a row for
each when its designators are double-clicked. A designator that is already on the board is
refused.

## Schematic tools

The **Schematic** view is the board's circuit: symbols joined by wires. Everything snaps to a
50 mil grid, shown as dots. A tool that places something shows a crosshair on the grid point it
will use, and while you wire, place or move, the pin ends and labels that nothing joins yet are
marked with a blue square.

The strip's tools follow, from the top. Most have a key as well.

## Select

Select is the tool each editor starts in, and <kbd>Esc</kbd> returns to it from any other tool.
Click an item to select it; <kbd>Shift</kbd>+click adds to the selection.

- In the schematic and the layout, drag an item to move it, and drag on empty space to select
  with a box: left to right takes what is wholly inside it, right to left what it touches.
- A double-click, or <kbd>E</kbd>, opens the properties of an item that has them.
- <kbd>Del</kbd> deletes the selection.
- <kbd>Esc</kbd> with no tool running clears the selection.

In the schematic, a dragged symbol keeps its wires attached, and pressing on a wire's end or
corner drags that end alone. <kbd>Ctrl</kbd>+click adds an item to the selection or takes it
out. <kbd>M</kbd> moves the selection without its wires and <kbd>G</kbd> drags it with them (a
click puts it down), <kbd>R</kbd> rotates it, and <kbd>X</kbd> and <kbd>Y</kbd> mirror it. With
nothing selected, these keys act on what is under the pointer. <kbd>Ctrl</kbd>+<kbd>C</kbd>
copies, <kbd>Ctrl</kbd>+<kbd>V</kbd> pastes and <kbd>Ctrl</kbd>+<kbd>D</kbd> duplicates: the
copy follows the pointer to a click. <kbd>E</kbd> on a symbol edits its fields, and on a wire
its colour.

Also in the schematic, the <kbd>&#96;</kbd> key highlights the net under the pointer, and
pressing it again turns the highlight off. The keys <kbd>Ctrl</kbd>+<kbd>F</kbd> find a symbol
by its reference or value. A text note is added with <kbd>T</kbd>, and a global label
with <kbd>Ctrl</kbd>+<kbd>L</kbd>.

In the layout, what is under the pointer is drawn lighter. Dragging a footprint moves
it; dragging a track stretches the tracks joined to it, and dragging near a track's end
moves that end alone. A zone, a drawn shape or a text is dragged once it is selected,
and a zone or polygon shows its corners as handles to drag. <kbd>M</kbd> moves the
footprint under the pointer, or the selected one (a click puts it down), <kbd>D</kbd>
drags it with its tracks attached, <kbd>R</kbd> rotates it and <kbd>F</kbd> flips it to
the other side of the board. <kbd>Shift</kbd>+<kbd>M</kbd> moves the selected
footprints by typed distances. <kbd>U</kbd> extends a selected track to its whole
connection, and a double-click on a track or via selects every track and via of its
net. The <kbd>&#96;</kbd> key highlights the net of the copper under the pointer.

The symbol and footprint editors have no dragging and no box. A double-click on a pin or a pad
opens its properties, and <kbd>E</kbd> opens those of the selected pin or pad, or of the symbol
or footprint when nothing is selected.

## Add a symbol

Add a symbol (<kbd>A</kbd>) places a part from the libraries on the schematic. It opens
**Choose a symbol**, where you pick the symbol, and the symbol then follows the pointer to a
click.

- Type in **Filter** to search names, keywords and descriptions; libraries open where it matches.
- Click a symbol to see it and its default footprint, then click **OK**, or double-click it.
- While the symbol follows the pointer, <kbd>R</kbd> turns it, and <kbd>X</kbd> or <kbd>Y</kbd>
  mirrors it.
- A click places it on the grid with the next free reference, such as R3.

The first time a library part is placed, it is added to the studio's **Components**. The
libraries are the built-in ones, your own, and this studio's components.

The **JLCPCB parts** tab searches JLCPCB's catalogue: type what you are looking for and
press <kbd>Enter</kbd> or **Search**, then choose a part to see its symbol and footprint.
**Add to library** downloads the part into the library `LCSC`, and **OK** adds it and takes
it. This tab isn't in the browser build.

## Add a power symbol

Add a power symbol (<kbd>P</kbd>) places a power port such as GND or VCC. It works as **Add a
symbol** does, with **Choose a power symbol** listing only the libraries' power symbols.

- Pick the symbol and click **OK**, or double-click it.
- While the symbol follows the pointer, <kbd>R</kbd> turns it, and <kbd>X</kbd> or <kbd>Y</kbd>
  mirrors it.
- A click places it on the grid.
- Everything wired to power symbols of the same value is one net.

A power symbol isn't a component: it is not added to the studio's **Components**.

## Add a wire

Add a wire (<kbd>W</kbd>) draws the wires that join pins. Click where the wire starts, click
again for each corner, and finish on a pin or on another wire.

- Each click adds a run to the clicked grid point, with a right-angle bend where one is needed.
- A click on a pin or on a wire ends the wire there, and a double-click ends it anywhere.
- <kbd>Esc</kbd> drops the wire being drawn and returns to Select.
- The tool stays on after a wire, so the next click starts another.

## Add a net label

Add a net label (<kbd>L</kbd>) names the net it is placed on. Wires and pins that carry labels
of the same name are one net, with no wire between them.

- The **Net label** dialog asks for the name first.
- The label then follows the pointer, and <kbd>R</kbd> turns it.
- A click places it on the grid, and the tool returns to Select.
- <kbd>Ctrl</kbd>+<kbd>L</kbd> places a **Global label** in the same way.

## Add a no-connect flag

Add a no-connect flag (<kbd>Q</kbd>) marks a pin as left unconnected on purpose, so that the
electrical rules check doesn't report it.

- Click the end of the pin: the flag goes on the nearest grid point.
- The tool stays on, so each further click places another flag.
- <kbd>Esc</kbd> returns to Select.

## Fill in reference designators

Fill in reference designators numbers the schematic's symbols again: within each prefix (R, C,
U and so on), from left to right and then from top to bottom.

- It acts at once, with no dialog, as one undo step.
- Every symbol is renumbered, those that already have a number too.
- A symbol placed with **Add a symbol** already has the next free reference, so this is for
  putting the numbers in order.

## Assign footprints

Assign footprints gives each symbol the footprint its part has on the board. The dialog lists
the schematic's symbols on the left, and on the right the footprints that suit the chosen one.

- Click a symbol: its row gives its reference, its value and its footprint so far.
- **Symbol's filters** keeps the footprints that the symbol's own filters allow, **Pin count**
  those with as many pads as the symbol has pins, and **Filter footprints** those matching the
  words you type.
- Double-click a footprint to assign it. The next symbol without a footprint is then chosen.
- **Close** ends; each assignment is an undo step of its own.

## Electrical rules check

Electrical rules check looks through the schematic's connections for mistakes and lists them.
It runs when its dialog opens, and **Run ERC** runs it again.

- Errors: a power input pin that no power output drives, a pin that isn't connected, two
  outputs joined together, a symbol without a number, and a reference used twice.
- Warnings: a label that is on nothing, and a wire end that joins nothing.
- Each entry names the symbols and pins it is about.
- A pin with a no-connect flag isn't reported as unconnected.

## Symbol fields table

Symbol fields table shows every symbol of the schematic as a row, so that references, values
and footprints can be edited in one place.

- The columns are **Reference**, **Value**, **Footprint**, **LCSC part** and **DNP** (do not
  populate).
- The rows are in reference order, and power symbols are left out.
- **OK** applies all the rows as one undo step.

## Plot the schematic

Plot the schematic writes the schematic as an SVG or PDF drawing, or the circuit's connections
as a netlist.

- **Output directory:** where the files go, `plots/` to begin with. It is made if it isn't
  there.
- **SVG** writes `<board>.svg` and **PDF** writes `<board>.pdf`.
- **Netlist (CSV)** writes `<board>-netlist.csv`.
- The dialog names the file it wrote, or says what went wrong.

## Layout tools

The **Layout** view shows the board from above: footprints, tracks, vias, zones and drawings,
each layer in its own colour. Routing, zones and drawings snap to a 0.5 mm grid, and a route
also snaps to the centres of pads and vias. The dialogs' values are lengths in mm.

The strip starts with [Select](#select), described above. The rest of its tools follow, and
then the layers panel's button at the bottom left of the view.

## Update PCB from schematic

Update PCB from schematic (<kbd>F8</kbd>) brings the layout up to date with the schematic: each
symbol with a footprint gets it on the board, and every pad takes the net of its pin.

- **Re-link footprints to symbols by reference** matches them by reference (R1, U2), not by
  the link made when they were placed.
- **Replace footprints with those the symbols name** swaps a footprint whose symbol now names
  another.
- **Delete footprints with no symbol** removes those whose symbol is gone.
- **Update footprint fields from symbols** makes reference and value follow the symbol.
- **Update PCB** runs it as one undo step and lists what changed.

Replacing footprints and updating fields are on to begin with. A replaced footprint stays in
its place. New footprints are put side by side from the middle of the view, to be moved to
their places. The list of changes ends with any warnings and errors.

## Board setup

Board setup sets the board's layer stack and the design rules that the design rules checker
checks.

- **Physical stackup:** **Copper layers** (2, 4 or 6) and **Board thickness**.
- **Constraints:** the minimum clearance, track width, annular width, via diameter and drill
  size, and the clearances from copper to holes, from copper to the board's edge and from hole
  to hole.
- **Net class Default:** its **Clearance**, **Track width**, **Via size** and **Via hole**.
- **OK** applies everything as one undo step.

## Draw the board outline

Draw the board outline draws a rectangle on the board's outline layer: click one corner, then
the opposite one. The corners snap to a 1 mm grid.

- The largest closed loop on the outline layer is the board's edge, and the loops inside it are
  cut-outs.
- A rectangle drawn inside the outline therefore cuts a hole in the board.
- When the outline follows a sketch, the sketch keeps the outer edge, and a rectangle drawn
  here is a cut-out.
- After the second click the tool returns to Select.

A board's outline follows a sketch when the board was made from one in a Part Studio. Edit the
sketch to change it, or right-click the board under **Boards** and choose **Break outline
link**.

## Route tracks

Route tracks (<kbd>X</kbd>) draws a track by hand, from where the pointer is: point at a pad
and press <kbd>X</kbd>. The track takes the net of the copper it starts on.

- Each click adds a run to the clicked point, as a straight piece and a 45° piece.
- <kbd>V</kbd> drops a via at the pointer and carries on on the other copper layer.
- A click on a pad of the same net ends the route. So do a double-click, a right-click and
  the <kbd>Enter</kbd> key.
- <kbd>W</kbd> and <kbd>Shift</kbd>+<kbd>W</kbd> step the width that new tracks get up and down.

A route starts on the active layer, except from a surface-mount pad, where it starts on the
pad's own layer. Without a width chosen with <kbd>W</kbd>, tracks get the track width of the
net class in [Board setup](#board-setup). <kbd>Esc</kbd> drops the route. A finished route is
one undo step.

## Auto-route the unconnected nets

Auto-route the unconnected nets routes every connection still missing on the board, as tracks
and vias. It runs in the background, so the view stays usable.

- The message **Auto-routing…** shows that it has started.
- When it finishes, its tracks and vias are put down as one undo step.
- The closing message gives the time it took, whether it ran on the CPU or on the graphics
  card, the tracks and vias it made, and any nets it could not finish.
- If the board changed while it ran, nothing is put down: run it again.

## Add a filled zone

Add a filled zone (<kbd>Z</kbd>) draws a copper area on the active copper layer, filled around
the board's other copper at its clearance. Click the zone's corners in turn.

- <kbd>Enter</kbd>, a right-click or a double-click closes the zone, which needs three corners
  or more.
- A new zone is on no net: it takes the net of the pad, track or via it touches.
- Zones are filled again with every change to the board, so they always show filled.
- <kbd>E</kbd> or a double-click on a zone opens **Copper zone properties**, with its **Net**
  and **Layer**.

## Add a keep-out

Add a keep-out draws an area that copper or components must stay out of. Say what it forbids in
**Keep-out properties**, then click its corners.

- **Layers:** **Top copper**, **Bottom copper** or **Both copper layers**.
- **No tracks**, **No vias**, **No pads**, **No copper pours** and **No footprints** choose
  what is kept out. Tracks, vias and copper pours are ticked to begin with.
- After **OK**, click the corners; <kbd>Enter</kbd>, a right-click or a double-click closes the
  area.

## Draw lines on the drawing layer

Draw lines on the drawing layer draws straight lines on the layer chosen in the layers panel,
the top silkscreen to begin with.

- Click the start; each further click adds a line from the last point.
- <kbd>Enter</kbd>, a right-click or a double-click ends the chain, and the next click starts
  a new one.
- With Select, <kbd>E</kbd> or a double-click on a drawn shape opens its **Line width**,
  **Filled** and, on a copper layer, its net.

## Draw a rectangle on the drawing layer

Draw a rectangle on the drawing layer draws a rectangle from two clicks, on opposite corners,
on the layer chosen in the layers panel.

- The corners snap to the 0.5 mm grid.
- The tool stays on, so the next two clicks draw another rectangle.
- With Select, <kbd>E</kbd> or a double-click on the rectangle opens its **Line width** and
  **Filled**.

## Draw a circle on the drawing layer

Draw a circle on the drawing layer draws a circle from two clicks, its centre and then a point
on the circle, on the layer chosen in the layers panel.

- Both points snap to the 0.5 mm grid.
- The tool stays on, so the next two clicks draw another circle.
- With Select, <kbd>E</kbd> or a double-click on the circle opens its **Line width** and
  **Filled**.

## Draw a filled polygon on the drawing layer

Draw a filled polygon on the drawing layer draws a filled area from the corners you click. On a
copper layer it is a copper area, on the net of the copper under its first corner.

- Click each corner; the area shows filled as you go.
- <kbd>Enter</kbd>, a right-click or a double-click closes it, with three corners or more.
- The tool stays on for another polygon, and <kbd>Esc</kbd> returns to Select.
- With Select, a polygon shows its corners as handles to drag.

## Add text on the drawing layer

Add text on the drawing layer writes a line of text on the layer chosen in the layers panel.
Type it in the **Text** dialog, then click where it goes.

- **Text**, **Height** and **Stroke width** (1 mm and 0.15 mm to begin with), and
  **Alignment**: **Left**, **Centre** or **Right**.
- The dialog names the layer the text will be on.
- After **OK** the text follows the pointer, and a click places it.
- With Select, <kbd>E</kbd> or a double-click on a text changes its words, height and stroke
  width.

The height, stroke width and alignment are kept for the next text.

## Import a graphic

Import a graphic places the artwork of an SVG file, such as a logo, on the drawing layer as
filled shapes.

- Choose the `.svg` file in the file picker.
- The artwork follows the pointer by its top-left corner, and a click places it.
- It comes in at the size the file gives it, taking 96 px to the inch, with its curves cut into
  short straight pieces.

## Measure

Measure (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>M</kbd>) is a ruler: click two points to read
the distance between them in mm, with how far apart they are along X and along Y.

- The first click starts the ruler, which follows the pointer, and the second click holds it.
- A further click starts a new measurement.
- The points snap to the 0.5 mm grid.
- Nothing is added to the board, and <kbd>Esc</kbd> puts the ruler away.

## Switch the active layer

Switch the active layer changes the active copper layer between the top and the bottom of the
board. The active layer is the one that routes start on and zones are drawn on.

- <kbd>PgUp</kbd> picks the top copper and <kbd>PgDn</kbd> the bottom.
- A click on a copper layer in the layers panel makes that layer active, an inner layer too.
- **Dim other layers** in the layers panel draws everything but the active layer faint.

## Design rules checker

Design rules checker checks the board against the rules in Board setup, and lists what breaks
them and which connections are still missing.

- **Refill all zones before performing DRC** (on to begin with) fills the zones again first.
- **Run DRC** runs the check.
- The summary counts the errors, the warnings and the unconnected items. The list gives each
  violation with the items it is about, then each missing connection with its net and its ends.
- Components that run into the parts around a board derived into a Part Studio are listed as
  errors too.

## Plot fabrication outputs

Plot fabrication outputs writes the files a board maker needs: Gerber layers, drill files,
assembly files and a STEP model of the board.

- **Output directory:** where the files go, `fab/` to begin with.
- **Plot** writes Gerber X2 files for the copper, board outline, solder mask, silkscreen and
  paste layers, with a job file.
- **Generate drill files** writes Excellon files, one for plated holes and one for the others.
- **JLCPCB BOM and placement** writes `<board>-bom.csv` and `<board>-cpl.csv`.
- **STEP** writes `<board>.step`: the board with its parts' 3D models.

## Layers

Layers opens the layers panel at the bottom left of the layout view. It lists the board's
copper layers and its drawing layers, each with its colour.

- Click a layer to draw on it with the line, rectangle, circle, polygon, text and graphic
  tools. A copper layer also becomes the active layer, for routes and zones.
- The eye beside a layer hides it or shows it again.
- **Dim other layers** draws everything but the active layer faint.
- The ✕ closes the panel to its button again.

The drawing layers are the top and bottom silkscreen, fabrication and courtyard layers, the
board outline, **Drawings** and **Comments**.

## Symbol editor tools

A component made with **+** under **Components** opens in its editors when you click it:
**Symbol** for its schematic symbol and **Footprint** for its pads on the board. The studio's
components are a library of their own, named after the studio, so **Add a symbol** offers them
on the studio's boards.

The symbol editor snaps to a 25 mil grid. Its strip starts with [Select](#select); the rest of
its tools follow.

## Add a pin

Add a pin opens **Pin properties** for a new pin, and puts the pin where the dialog says.
Double-click a pin to change it in the same dialog.

- **Pin name** and **Pin number:** a new pin gets the number after the pins there are.
- **Electrical type:** **Input**, **Output**, **Bidirectional**, **Passive**, **Power input**,
  **Power output** and others, which the electrical rules check goes by.
- **Orientation:** **Right**, **Left**, **Up** or **Down**.
- **X position (mils)**, **Y position (mils)** and **Pin length (mils)** take expressions with
  units, such as `-200 mil`.
- A pin off the 50 mil grid is refused, as wires could not join it.

## Repeat the last pin

Repeat the last pin (<kbd>Insert</kbd>) adds a copy of the last pin 100 mil below it, with the
next number.

- A name that ends in a number, such as D7, counts up as well.
- Everything else about the pin is copied.
- With no pin yet, a message asks you to add a first pin.

## Draw a line

Draw a line draws straight lines in a symbol or a footprint. Click the start; each further
click adds a line from the last point, and a double-click ends the chain.

- In the symbol editor the lines are part of the symbol's drawing, on the 25 mil grid.
- In the footprint editor they go on the drawing layer, on a 0.05 mm grid.
- The tool stays on after a chain, and <kbd>Esc</kbd> returns to Select.

## Draw a circle

Draw a circle draws a circle in the symbol from two clicks: its centre, then a point on the
circle.

- Both points snap to the 25 mil grid.
- The tool stays on, so the next two clicks draw another circle.
- <kbd>Esc</kbd> returns to Select.

## Draw a rectangle

Draw a rectangle draws a rectangle in a symbol or a footprint from two clicks, on opposite
corners.

- In a symbol, the first rectangle is the body that **Arrange the pins round a box** puts the
  pins around.
- In a footprint it goes on the drawing layer. Select it and press <kbd>E</kbd> for
  **Rectangle properties**, where its corners and **Line width** are typed in.
- The tool stays on, so the next two clicks draw another rectangle.

## Pin table

Pin table lists every pin of the symbol as a row, to edit them together or to add many at
once.

- Each row has the pin's number, name, electrical type and the side of the body it is on, and
  a button that deletes the pin.
- To add pins, type their numbers and names, as in `1 ANT, 2 GND, 3 3.3V`, choose a side and
  click **Add**.
- **Arrange the pins round a box** (on to begin with) lays the pins out again on **OK**.
- **OK** applies the table as one undo step.

## Arrange the pins round a box

Arrange the pins round a box lays the symbol's pins out around a rectangular body, each on the
side it points in from.

- Pins that point right go down the left side and pins that point left down the right side;
  pins that point down go along the top and pins that point up along the bottom.
- The pins keep their order, 100 mil apart and 100 mil long.
- The body is the symbol's first rectangle, made if there is none: sized to fit the pins, at
  least 10.16 mm wide and centred on the origin.
- The reference and the value go above the body.

## Symbol properties

Symbol properties sets what the symbol is called and what a part placed from it starts with.

- **Symbol name**, **Reference prefix** (the letters a reference starts with, such as R or U)
  and **Value**.
- **Footprint:** a footprint of this studio, written as the studio's library name, a colon and
  the footprint's name. Left empty, the component's own footprint is used.
- **Keywords:** words that the library browser's filter finds the symbol by.
- **Show pin numbers** and **Show pin names**.

## Start from a library symbol

Start from a library symbol replaces the component's symbol with a copy of one from the
libraries, to edit from there.

- **Choose a symbol** opens: pick the symbol and click **OK**, or double-click it.
- When the symbol names a default footprint and the component's footprint has no pads yet, the
  footprint is copied too.
- The change is one undo step.

## Footprint editor tools

The **Footprint** view draws the component's pads and the lines around them. It snaps to a
0.05 mm grid, and the lengths in its dialogs take expressions such as `1.62+2*0.3`.

Its strip starts with [Select](#select), and has [Draw a line](#draw-a-line) and [Draw a
rectangle](#draw-a-rectangle) in common with the symbol editor. The rest of its tools follow.

## Add a pad

Add a pad places a pad with each click. The first is a round through-hole pad, 1.6 mm across
with a 0.8 mm hole, numbered 1; each later pad copies the one before it, with the next number.

- The tool stays on until <kbd>Esc</kbd>.
- Double-click a pad for **Pad properties**: its **Pad number**, **Pad type** (**Through-hole**,
  **SMD** or **NPTH, mechanical**), **Pad shape** (**Circular**, **Rectangular**, **Oval** or
  **Rounded rectangle**), position, size and **Hole diameter (mm)**.
- Set one pad up first: the pads placed after it are like it.

## Push the selected pad's properties to the other pads

Push the selected pad's properties to the other pads gives every other pad the selected pad's
shape, size, hole, layers and type. Each pad keeps its own number and position.

- Select the pad to copy from first; without one, a message asks for it.
- It acts at once, as one undo step.
- Use it after changing one pad in **Pad properties**, to make the rest match.

## Pad array

Pad array copies a pad into a row or a circle of pads, numbered on from it. It starts from the
selected pad, or from the last pad when none is selected.

- **Arrangement:** **In a line** or **Round the origin**.
- **Pads in all:** how many pads there will be, the first one included.
- **Step X (mm)** and **Step Y (mm)**: the distance from each pad to the next in a line.
- **Angle step (°)**: the turn from each pad to the next about the footprint's origin.

## Renumber pads

Renumber pads numbers the footprint's pads again in a regular order.

- **First number:** the number to start from.
- **Order:** **Counter-clockwise (ICs)** goes round the centre from the top of the left side,
  and **Row by row from the top left** goes along each row in turn.
- Pads without a number are left as they are.

## Drawing layer

Drawing layer steps the layer that **Draw a line** and **Draw a rectangle** draw on in the
footprint: the top fabrication layer, then the top silkscreen, then the top courtyard, and
round again.

- A message names the layer that is now drawn on.
- It starts on the fabrication layer.
- Lines are 0.1 mm wide on the fabrication layer, 0.12 mm on the silkscreen and 0.05 mm on the
  courtyard.

## Footprint properties

Footprint properties sets the footprint's name, its value and how the part is mounted.

- **Footprint name** and **Value**.
- **Component type:** **Through hole**, **SMD** or **Unspecified**.
- **OK** applies them as one undo step.

## Start from a library footprint

Start from a library footprint replaces the component's footprint with a copy of one from the
libraries, to edit from there.

- **Choose a footprint** opens: pick the footprint and click **OK**, or double-click it.
- When the component's symbol has footprint filters, only the footprints they allow are listed.
- The change is one undo step.

## 3D model

3D model sets the model that stands for the part on the board in 3D, and where the model sits
on the footprint.

- **Model file:** **Browse…** picks a STEP or VRML (`.wrl`) file, which is kept in the document.
- **Offset x (mm)**, **Offset y (mm)** and **Offset z (mm)** move the model, and **Rotation x
  (°)**, **Rotation y (°)** and **Rotation z (°)** turn it.
- **Scale** sizes the model, and **Opacity**, from 0 to 1, makes it see-through.
