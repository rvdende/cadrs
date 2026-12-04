# The document window

An open document fills the window. Around the view are the tools of the active tab and the
buttons that belong to the document as a whole:

- The **title bar** at the top: the app menu, the document's name (click it to rename the
  document) and, at the right, **Comments**, **History** and **Share**.
- The **toolbar** under it: the tools of the active tab. Its first button shows or hides the
  feature list.
- The **feature list** on the left: a Part Studio's features and parts, or an assembly's
  instances and mates.
- The **view** in the middle, with the view ball in its bottom right corner.
- The **tab bar** at the bottom: the document's tabs and, at its right end, the view tools, from
  **Section view** to **View options**.
- A **rail** of panel buttons on the right edge of the view, in an assembly and in a PCB Studio.
  A drawing has **Sheets** on its left edge and **Drawing properties** on its right edge.

A button that opens a panel stays pressed while its panel is open, and a second click closes the
panel. The panels of the tab bar and of the rail dock on the right of the view, one at a time.

## Menus

A menu can be worked from the keyboard. While one is open, typing narrows it to the items that
have the typed text, which shows at the top of the menu; **Backspace** takes a character back.
The **arrow keys** move a highlight through the items, **Enter** chooses the highlighted item
(or the only one left), and **Arrow Right** opens a submenu, **Arrow Left** closes it again.
Submenus are searched too: an item stays while something in its submenu has the typed text, and
**Enter** on it opens the submenu narrowed the same way, so a command there is one more
**Enter** away.
**Escape** clears the typed text, and closes the menu when there is none (a submenu opened with
the keyboard first). The keys go to the menu alone, so a letter typed there starts no tool. A
toolbar menu that opened because the pointer came over its button takes the keys once the
pointer is on one of its items, and leaves Escape to the tool at hand.

## Comments

Comments opens the Comments panel beside the feature list, where the people working on a
document leave messages and give each other tasks. A dot on the button says there is something
new.

- Type a message and click **Add**. Writing `@name` in it mentions someone.
- **Assign to the first @mention** makes the comment a task for that person, who ticks its
  checkbox when it is done.
- Right-click a feature and choose **Add comment** to tag the comment to that feature.
- **Reply** answers a comment, and the filter at the top shows **All comments**, **All open
  tasks**, **Open tasks assigned to me** or **Completed tasks**.

You can delete your own comments, and the document's owner can delete any. On a shared document
you can comment if the owner has given you the **Comment** right. Comments are kept beside the
document, not in its history.

## History

History opens the **Versions and history** panel beside the feature list. It lists every change
of the document, newest first, with its versions and its workspaces.

- Right-click a change to **Restore** the document to that state, or to **View in repair** and
  look at the Part Studio as it was.
- **Create version…** in the panel's header gives the current state a name.
- Right-click a version for **Open read-only**, **Restore** and **Branch to create workspace…**.
- The other workspaces are listed under the changes: click one to switch to it, or right-click
  it to merge it into the current one.

See [History, versions and workspaces](history.md).

## Share

Share opens the dialog that says who else may open this document. cadrs sends documents straight
from one computer to another, so sharing needs the network.

- **Individuals**: paste someone's **cadrs ID** or pick one of your **Contacts**, choose **Can
  edit** or **Can view** and what else they may do (**Copy**, **Export**, **Share**,
  **Comment**, **Link document**), then click **Share**.
- **Link sharing**: **Turn on link sharing**, then **Copy to clipboard**. Anyone with the link
  can open the document until link sharing is turned off.
- **Public**: **Publish** lists the document, as it is now, for anyone using cadrs to view and
  to fork. Nobody else can edit it.

Your own cadrs ID is in Preferences, under Collaboration. Someone the document is shared with
can open this dialog only if they were given the **Share** right, and sees **Individuals** only.
See [Editing together](../under-the-hood/editing-together.md) and
[Public documents](../under-the-hood/public-documents.md).

## Feature list

The first button of the toolbar shows or hides the list on the left of the view: a Part Studio's
features and parts, or an assembly's instances and mates.

- A click hides the list, and the view takes its room. Another click brings it back.
- The chevron on the button points up while the list is shown, and down while it is hidden.
- Drag the short line at the list's right edge to make the list wider or narrower.

A Part Studio's list starts with **Default geometry**: the origin and the planes Top, Front and
Right. The eye on a plane's row hides or shows that plane, and <kbd>P</kbd> hides or shows all
three. Which planes are hidden is saved with the document, for each Part Studio, and is an undo
step like hiding a part. The origin's eye is a preference instead (**Preferences › Interface ›
Origin**), the same in every document.

A drawing and a Variable Studio have no list on the left.

## Update all references

Update all references opens the **Reference manager** with every reference of the document to a
version of this or of another document. The button shows at the left of the toolbar only in a
document that has such references.

- **Update to latest** lists the documents that have newer versions, and **Update all** moves
  every reference to the newest one.
- **Selective update** lists each reference with a checkbox. The version graph button of a row
  picks the version it goes to, and **Update selected** updates the ticked rows.
- A pinned reference is skipped by **Update all**. Update it under **Selective update**.
- An update is one undo step. Versions it made in other documents on the way stay.

See [Keeping up to date](linking.md#keeping-up-to-date).

## New folder

New folder, at the head of a Part Studio's feature list and of an assembly's **Instances** list,
puts the selected rows in a folder. A closed folder is one row, which shortens a long list.

- In a Part Studio, select the features first, then click the button or press
  <kbd>Ctrl</kbd>+<kbd>G</kbd>. They go into a new folder where the first of them was. The folder
  opens selected, with its name selected: type a name and press <kbd>Enter</kbd>. With nothing
  selected nothing happens.
- In an assembly, type the **Folder name** and press <kbd>Enter</kbd>. With nothing selected the
  folder is empty, at the end of the list.
- Drag rows onto a folder, or between the rows of an open one, to add them to it.
- Right-click a folder for **Rename** and **Unpack folder**, which takes its rows out again.

A feature folder's menu also has **Delete folder and its features**. An assembly folder's has
**Hide**, **Suppress** and **Delete**, which act on everything in it.

## Node view

Node view shows a Part Studio's feature list as a graph, in a panel under the view. Each feature
is a node with its dialog's fields, and wires show where its values and its geometry come from.
The feature list stays on the left.

- Click a node to edit its feature (a sketch: double-click). Right-click it for the feature's
  menu.
- A field that takes its value from a configuration input or a variable is wired to it. Drop a
  wire on a field's socket to connect the field, and drag it off again to put the value back.
- **Create** adds an **Input Configuration** node.
- **Auto arrange** lays the nodes out again, and **Fit all nodes** shows them all.

Drag the panel's top edge to make it taller or shorter. Nodes stay where you drag them; that is
kept with the Part Studio and can be undone.

## List view

List view is how an assembly's instances and mates are shown: as lists, **Instances** above
**Mate Features**. It is the only view of them for now, so the button stays pressed.

- **Filter by name** beside it narrows both lists to the rows whose names match.
- **New folder** puts the selected instances in a folder.

## Section view

Section view cuts the view of a Part Studio or an assembly by a plane and closes the cut faces,
to show the inside. It changes only what you see, not the document.

- **Section planes**: pick a plane, a sketch or a flat face in the view, or use the plane button
  beside the field for **Top**, **Front** or **Right**. Up to four planes can cut together.
- **Offset** moves the plane, **Tilt 1** and **Tilt 2** turn it, and the flip button removes the
  other side. Dragging the arrow or the arc in the view does the same.
- **Exclude** takes the parts to leave whole, and **Include** the only parts to cut.
- ✓ keeps the section while you work. Click the button again to end it.

A plane or a sketch that is selected when you click the button becomes the first section plane.
A section is kept for each tab on its own. **Section view…** in a feature's menu, in an assembly
instance's menu and in View options opens the same dialog.

## Measure

Measure opens the **Measure** panel at the bottom right of the view, which says what the
selected faces, edges and vertices measure. A short readout shows in the same place whenever
something measurable is selected, without the panel.

- One selection gives its **Length**, its **Radius** and **Diameter** or its **Area**; a vertex
  gives its X, Y and Z. Several edges or faces give their total.
- Two selections give the **Minimum**, **Maximum** or **Center to center** distance, with its
  parts along X, Y and Z, and the **Angle** between them.
- The distance is drawn in the view between the two points it is measured from.
- Each value can be selected and copied, or copied with the icon beside it.

The <kbd>[</kbd> key and a click on the readout open the panel too. Drag the panel by its
header; ✕ or <kbd>Esc</kbd> closes it. Measure isn't available while a sketch or a feature
dialog is open, since the selection belongs to it then.

## Analysis tools

Analysis tools opens a menu of ways to colour the parts of a Part Studio or an assembly, to
check their shape. Each one changes only what you see, and is kept for each tab on its own.

- **Draft analysis…** colours the faces by their draft against a **Pull direction**, compared
  with the **Draft angle** needed: green for enough, yellow for too little, red for negative
  draft.
- **Curvature** colours the faces by how curved they are, from flat (blue) to the most curved
  (red).
- **Curvature combs** draws a comb on each selected edge, or on every curved edge when none is
  selected. Its teeth are as long as the edge is curved there.
- **Zebra stripes** paints black and white bands on the parts. The bands kink where two faces
  don't meet smoothly.

Draft analysis, Curvature and Zebra stripes all colour the faces, so turning one on turns the
others off. The draft angle is 3° unless you change it, and the pull direction is the Top
plane's normal until you pick a plane, a flat face, a straight edge or a cylinder.

## Mass properties

Mass properties opens the **Mass and section properties** panel at the top left of the view. It
measures the selected parts, or in an assembly the selected instances.

- **Part**: click parts in the view or in the Parts list to add them to **Parts to measure** or
  take them out. The panel gives their **Mass**, **Volume**, **Surface area**, **Center of
  mass** and mass moments of inertia.
- Mass, centre of mass and inertia need a material on every part measured. A part without one
  is named in red.
- **Face**: the **Area** and **Centroid** of the selected faces.
- **Mate connector for reference frame** gives the centre of mass and the inertia in that
  connector's frame, and **Override** takes a mass you type instead of the materials'.

Several parts are measured together, as one body. While the panel shows a mass, the centre of
mass is marked in the view. Nothing here is saved with the document.

## Simulation

Simulation opens the Simulation panel: a linear static stress analysis of the parts of a Part
Studio or an assembly, under the loads you give them.

- **Materials** lists each part with its material. Every part needs one.
- **Loads**: add **Fixed** on the faces that are held, then a **Force** or a **Pressure**. Each
  opens a dialog to pick its faces, and a force or a pressure takes its value there.
- Choose the **Mesh**, Coarse, Medium or Fine, and click **Solve**.
- **Results**: **Show** colours the parts by **Von Mises stress**, **Displacement** or **Safety
  factor**, and **Deformation** draws them undeformed, as they deform, or exaggerated.

Hover the model to read the value at a point. When the model or its loads change, the results
are out of date until you solve again. In an assembly, a mate with **Simulation connection**
checked bonds its two parts.

## Sheet metal table and flat view

Sheet metal table and flat view opens the panel with a sheet metal model's bends, its other
joints and its flat pattern. The button shows once the Part Studio has a sheet metal model.

- **Sheet metal context** chooses which model the panel shows.
- **Bends** and **Other joints** are tables. Double-click a bend's radius to change it, and
  right-click a row to move it or to convert a bend to a rip.
- The flat view shows the flat pattern. Clicking a row, a bend in the flat view or a joint in
  the model selects the same joint in all three.
- Right-click a flat pattern to sketch on it, copy it, make a drawing of it or export it as DXF
  or DWG.

See [Sheet metal](../features/sheet-metal.md).

## Cut list

Cut list opens the panel that lists a frame's members as pieces to cut, with alike ones counted
together. The button shows once the Part Studio has a frame member.

- Each row has its number, **Qty**, length, the **Angles** of its end cuts and, where the parts
  have materials, its **Mass**.
- Click a row to select its parts in the view.
- **Stock** adds up the length of each section, and the frame's mass.
- **Copy** puts the table on the clipboard, and **Export CSV** writes it to a file.

Where the Part Studio has Cut list features, a button for each shows beside **All members** and
lists only its own parts. See
[Frame trim and Cut list](../features/more-part-studio.md#frame-trim-and-cut-list).

## Configuration

Configuration opens a Part Studio's Configuration panel. A configuration is a variant of the
Part Studio: the panel's inputs set dimensions and turn features on or off, so one Part Studio
makes several versions of its parts.

- **Add input** adds a **List**, a table of configurations, or a **Checkbox**.
- Right-click a feature and choose **Configure** to put one of its values in an input's table.
  **Suppress by configuration…** does the same for whether the feature is suppressed.
- Type each configuration's values in the table, and click a configuration to show it in the
  Part Studio.
- An input's title is a menu with **Rename**, **Move up**, **Move down** and **Delete**.

A part's menu in the Parts list has **Configure** too, for its name, part number and other
properties. In an assembly, an instance's menu has **Configuration**, which chooses the
configuration that instance shows.

## Repair

Repair shows among the view tools while the Repair panel is open, and closes the panel. The
panel is a second view, beside the main one, of the Part Studio as it was at an earlier moment.
It is for looking only.

- To open the panel, right-click a change in the History panel and choose **View in repair**, or
  click the History panel's **Repair** icon and then a change.
- **Edit healthy moment of …** in a feature's menu opens the feature's dialog with the panel at
  the last moment the feature rebuilt without an error.
- **Synchronize view** (on by default) turns, pans and zooms both views together.
- Hover a missing item in the feature's dialog to see, outlined in the panel, where it was.

In the panel, right-drag turns the view, middle-drag pans it and the wheel zooms. While it is
open, an item in a feature's selection list offers **Replace reference**.

## View options

View options, at the right end of the tab bar, opens the menu of how the view shows the model:
the standard views, the camera and the shading.

- **Isometric**, **Dimetric** and **Trimetric** turn the view and fit the model in it. **Zoom to
  fit** and **Zoom to window** (drag a box) frame it.
- **Named views…** saves the current view under a name to return to, and **Previous view** goes
  back to the view before the last change.
- **Perspective view**, **Keep camera up** and **Walk mode** change how the camera behaves.
- The shading: **Shaded with edges**, **Shaded without edges**, **Shaded with hidden edges** or
  **Translucent**, or a line drawing with **Hidden edges removed** or **Hidden edges visible**.
- **Section view…** cuts the model by a plane.

The shading is kept for each tab on its own. In walk mode <kbd>W</kbd> and <kbd>S</kbd> walk
forward and back, <kbd>A</kbd> and <kbd>D</kbd> to the sides, <kbd>Q</kbd> and <kbd>E</kbd> go
down and up, and the mouse looks round; <kbd>Esc</kbd> leaves it. The keys for the standard
views are under [Keyboard shortcuts](../reference/keyboard-shortcuts.md#3d-view).

## View ball

The view ball, in the bottom right corner of the view, turns with the view and turns it. Its
red, green and blue axes are X, Y and Z, each ending in a knob.

- Click a knob to look along its axis: X is the Right view, Y the Back and Z the Top. The paler
  knobs are Left, Front and Bottom.
- Click one of the small dots between the knobs for the view from that corner.
- Drag the ball to turn the view freely.
- The four arrows around the ball turn the view by 15°, and the two arcs at its top roll it by
  15° (**Roll counter-clockwise**, **Roll clockwise**).

Hovering the ball names the view a click turns to.

**Navigation gizmo** in the preferences (Interface, Grid and origin) swaps the ball for a cube
with named faces or a wire cube. They turn the view the same way: a click on a face turns to its
view, a click on a corner to the view from that corner.

## Touchpads and touch screens

The view moves without a mouse too.

On a laptop's **touchpad**:

- Two fingers swiped rotate a 3D view. With <kbd>Shift</kbd> held they pan it.
- A pinch zooms about the pointer, and so do two fingers swiped with <kbd>Ctrl</kbd> held.
- A drawing's sheet, a schematic, a board's layout and a node graph have nothing to rotate:
  two fingers pan them.
- A mouse wheel still zooms.

**Preferences › Navigation › Touchpad** has **Two-finger swipe**, to make the swipe pan (and
<kbd>Shift</kbd> rotate) or zoom as the wheel does, and **Scrolling with**. cadrs tells a
touchpad from a wheel where the system says which one scrolls (macOS, Wayland, and a browser by
how the scroll moves). On Windows and X11 a touchpad scrolls as a wheel does, so the view
zooms: choose **A touchpad** there. Choose **A mouse wheel** if the view turns when you roll the
wheel. A pinch is reported on macOS, and by a browser and Windows as <kbd>Ctrl</kbd> with the
swipe; where the system reports none (Linux), hold <kbd>Ctrl</kbd> and swipe.

On a **touch screen**:

- A tap is a click, and two taps a double-click.
- One finger dragged rotates a 3D view, and scrolls a list, a panel or a dialog.
- Two fingers moved together pan the view, and pinched they zoom about the point between them.
- Where a drag belongs to a tool, one finger is the left mouse button: in a sketch, on a
  drawing's sheet, a schematic or a board, on a handle such as an arrow, and on a part of an
  assembly (which it drags). Two fingers still move the view there.
- Touch and hold, then lift: a right-click, which opens the menu of what is under the finger.
  A ring shows when the finger has been held long enough.
- Touch and hold, then drag: the left mouse button anywhere. This selects by a box in a Part
  Studio, where one finger otherwise rotates the view, and moves a slider or a dialog.

A finger that scrolls changes no number as the wheel does over a number field. cadrs has no
on-screen keyboard of its own: typing needs a keyboard, or the system's on-screen one where it
can be called up (a phone's browser shows none for cadrs).

## Bill of materials

Bill of materials opens a table of what the tab is made of, on the right of the view: an
assembly's parts with their properties, or a board's components. It follows every change.

- In an assembly, the rows follow the Instances list. Click a row to select its instances, and
  choose **Structured** or **Flattened** to show subassemblies as rows or only their parts.
- **Add column** adds a property. Right-click a column's heading to remove or move it, and
  double-click the heading to sort by it.
- Double-click a cell to edit it, which changes the part's property.
- In a PCB Studio, the rows are the board's components by part number. Double-click a designator
  to rename it.

The **⋯** menu of an assembly's table has **Copy table**, **Export to CSV**, **Save as
template…** and **Generate missing part numbers**. Right-click a row for **Suppress from this
BOM**, **Properties…**, **Assign material…** and **Generate next part number**.

## Exploded views

Exploded views opens the panel of an assembly's exploded views: its instances moved apart in
steps, to show how it goes together. The mates and the instances' real positions don't change.

- **Add exploded view** makes one and opens it for editing.
- For a step, select instances, choose to move along or rotate about **X**, **Y** or **Z**, type
  the distance or angle and click **Add step**. **Done** ends the editing.
- Click a view's row to show the assembly exploded. The slider runs the steps from assembled to
  exploded, and **Trail lines** draws the path of each instance.
- A view's menu has **Edit…**, **Rename** and **Delete**.

While editing, dragging an arrow of the triad in the view adds a step too, and a click on a step
in the list loads it to be changed. **Export image…** saves a picture of the view shown.

## Named positions

Named positions opens the panel of an assembly's saved positions: the values of its mates, kept
under a name so that the assembly can return to them.

- **Add position** saves the mates' current values as a new row.
- **Apply**, or a double-click on the row, moves the assembly to that position. It is one undo
  step.
- Each mate has a column. Type in a cell to change the value a position keeps for that mate.
- Right-click a row for **Update to current position**, **Rename** and **Delete**.

A check marks the position the assembly is in now.

## Component properties

Component properties, on the right edge of a PCB Studio, opens the **Component** pane. It shows
the component clicked in the view and sets how that component is drawn in 3D.

- **Part name** and **Part number** say which component it is. They can't be changed here.
- **Representation**: **None** hides it, **From ECAD data** draws a plain box, and **Custom
  part** uses a part from a document.
- With a custom part, **Translate** and **Rotate** place the part on its footprint, **Center**
  puts it in the middle, standing on the board, and **Accept** keeps the new position.

A representation belongs to the component's package, so every PCB Studio that uses the same
library shows it.

## Sheets

Sheets, on the left edge of a drawing, opens the list of the drawing's sheets, each with what it
shows and its views. <kbd>Ctrl</kbd>+<kbd>S</kbd> opens it too.

- **Insert sheet** adds a sheet.
- Double-click a sheet to make it the active one. Right-click it for **Properties…**,
  **Rename…** and **Delete**.
- Click a view in the list to select it on its sheet.

## Drawing properties

Drawing properties, on the right edge of a drawing, opens the panel of the drawing's settings:
how its dimensions, annotations, views and tables are drawn.

- The tabs at the top are **Units and precision**, **Dimensions**, **Annotations**, **Views**,
  **Construction geometry**, **Formats** and **Tables**.
- **Update properties from a template…** replaces the settings with a template's.
- **Lock drawing properties** keeps the settings from being changed.

A change here can be undone like any other change to the drawing.
