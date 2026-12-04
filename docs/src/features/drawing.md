# Drawings

A drawing is a tab of **sheets**: views of the document's parts and assemblies with dimensions,
notes, tables and symbols, on paper with a border and a title block. Its views are drawn from
the model, and a drawing keeps the model as it was when the views were made until you
[update it](#update-from-this-workspace).

To make a drawing, click **+** in the tab bar and choose **Create Drawing…**. To make a drawing
of something, right-click a Part Studio's or an Assembly's tab, a part in the Parts list or an
instance in an assembly, and choose **Create Drawing of …**. A sheet metal part also has
**Create drawing of flat pattern…**.

Either way the **Create Drawing** dialog opens:

- **Existing templates** lists the templates of the source chosen on the left (**Built-in**,
  **This document**, **My templates** or **Recently used**), filtered by **All**, **ANSI** or
  **ISO**. Click a template to choose it; a double-click also accepts the dialog.
- **Custom template** makes a template from a **Standard**, **Size**, **Orientation**
  (**Landscape** or **Portrait**), **Units** (**Inches** or **Millimeters**) and **Projection**
  (**First angle** or **Third angle**). **OK** keeps it in **My templates**.
- **Options**: **Four views** starts the drawing with front, top, side and isometric views of
  what it is a drawing of, at a scale that fits the sheet. It needs **Create Drawing of …**.
  **No views** starts with an empty sheet and Insert view already on.

**OK** adds the drawing's tab to the right of the active tab and opens it.

On the sheet, the wheel zooms about the pointer, dragging with the right or middle mouse button
pans, and <kbd>F</kbd> fits the sheet in the window. Two fingers on a touchpad or a touch screen
pan it, and a pinch zooms
([Touchpads and touch screens](../concepts/window.md#touchpads-and-touch-screens)).

While a tool is on, a hint at the bottom of the sheet area says what to click next. Pressing
the <kbd>Esc</kbd> key drops what you have picked so far, and pressing it again ends the tool;
for most tools, clicking the button again ends it too.

Click a view, a dimension, a note or anything else on the sheet to select it: it turns orange,
and <kbd>Ctrl</kbd> adds to the selection. Drag it to move it, press <kbd>Delete</kbd> to remove
it, and right-click it for its menu. Every change is one undo step.

## Update from this workspace

A drawing keeps the model as it was when its views were made, so editing a Part Studio or an
Assembly doesn't change the sheet. **Update from this workspace**
(<kbd>Ctrl</kbd>+<kbd>Q</kbd>) redraws the views that are out of date.

- The button's icon is gold while a view or a BOM table is out of date, and its tooltip says how
  many are.
- Updating redraws those views, measures their dimensions again and refills the BOM tables, as
  one undo step.
- An annotation whose geometry is gone stays in place, drawn red; a dimension keeps its last
  value.
- A view of a version never goes out of date.

A view is out of date only when what it shows changed: a change to another part, or to another
Part Studio, leaves it alone.

## Insert view

Insert view places a view of a part, a Part Studio, an assembly or a sheet metal flat pattern on
the sheet. It starts by itself in a new drawing made with **No views**.

- Pick what to show in **Select a part or assembly**, from **Current document** or **Other
  documents**, under **Part Studios** or **Assemblies**.
- In the **Insert view** card, choose the orientation and the scale. A scale the list doesn't
  have is typed in the box under it and entered: `1:3`, `2:5`, `0.25`. A view's and a sheet's
  **Properties** have the same box.
- A part of a configured Part Studio also lists its configuration's inputs there.
- The view follows the pointer; click the sheet to place it.
- The tool then goes on to Projected view from the new view.

The browser's search field narrows its list, and its **Flat patterns** filter lists the sheet
metal parts' flat patterns instead of the parts (**Parts** goes back). Click the field at the
top of the card to show or hide the browser.

The orientations are **Front**, **Top**, **Right**, **Back**, **Bottom**, **Left** and
**Isometric**. On an empty sheet the scale starts at the largest common scale at which the part's
views fit the sheet; once the sheet has views, at the sheet's scale. A view placed at the
sheet's scale follows it: change the sheet's **Scale** and its views change with it. A view
given a scale of its own keeps it; choose **Sheet scale** at the top of its **Properties**
scale list to have it follow the sheet again.

An assembly with exploded views or named positions lists them in the card: the view shows the
assembly fully exploded, or in that position, instead of as assembled. A view's
**Properties** has the same choice under **Arrangement**, and projected views take their
parent's. For a configured Part Studio, the view shows the part in the configuration
chosen in the card, every input of it. The title block's title names that configuration after
the part's name ("Bolt (M8, 40, A4)"), a note's **Configuration** reference property reads it,
and a Description written as `M{Size}x{Length}-A4` reads each configuration's own value (see
Properties in Assemblies).

Pick a part rather than a whole Part Studio where you can: the title block and notes read a
part's properties, and the card warns when a Part Studio is referenced instead.

In **Current document**, the version graph button lists the document as it was at a version. A
view of a version, or of a part from **Other documents**, keeps a copy of what it shows (see
[Using one document in another](../concepts/linking.md)).

## Projected view

Projected view adds views projected from a view already on the sheet: the view from its right,
left, above or below, or an isometric view.

- Click the view to project from; a view that is selected when the tool starts is used without
  this click.
- Move the pointer to one side of that view for an orthographic view, or diagonally away from it
  for an isometric one, and click to place it.
- An orthographic view stays in line with its parent and has its scale; the drawing's projection
  (**First angle** or **Third angle**) decides which side shows which face.
- Keep clicking to place more views, or click another view to project from that one.

A projected view follows its parent when the parent is dragged, and can itself be dragged only
along the line that keeps it aligned. Right-click it and choose **Suppress alignment with
parent** to move it freely; **Restore alignment with parent** puts it back in line.

## Auxiliary view

Auxiliary view adds a view projected at right angles to a straight edge of another view, the way
a projected view is projected to the side or above. It shows a slanted face square on.

- Click a straight edge of a view; the edge under the pointer is highlighted.
- Move the pointer off that view: the new view follows it, in line with the edge.
- Click to place the view, which ends the tool.

The auxiliary view has its parent's scale.

## Section view

Section view cuts a view along a line and shows the part from that cut on, with the cut faces
hatched.

- Click a view where the cutting line starts, then where it ends; the end snaps to horizontal or
  vertical when it is within 4° of it.
- Move the pointer to either side of the line and click to place the section there.
- The section stays in line with its parent, has its scale, shows no hidden lines and is
  labelled with the next free letter, as in SECTION A-A.
- A view of an assembly is sectioned the same way: every part the line passes through is cut
  and hatched. All parts get the same hatch, and a shaded view's section is drawn as lines.
- The parent view shows the cutting line with its arrows and letters.
- The cut faces are hatched at 45°, 3.175 mm apart. Thin walls get closer lines (down to
  0.8 mm) so they are crossed by several, and where the cut faces themselves run at about 45°
  on the sheet the hatch is turned to stay at 45° to them.

The cutting line can be changed afterwards. Point at it: it turns blue, with a grip at each
end.

- Drag the line to move it sideways; it keeps its angle. The section cuts where the line
  now is. Near a point of the view (a circle's centre, the end or the middle of an edge) the
  line goes through that point and is held through it: when the part changes, the line moves
  with the point.
- Drag an end along the line to make it longer or shorter: the line keeps its angle, and the
  end is caught from a little way off, past the tip too. Pull the end well aside to turn the
  line; it then snaps to horizontal or vertical from the other end. The section is cut along the turned line and
  seen from the side it was seen from; the view stays where it is on the sheet and doesn't
  turn, and is no longer kept in line with its parent (**Suppress alignment** in its menu
  shows this; turn it off to put the view back in line).
- The section is cut again as you drag, so you see what the line cuts before letting go.
- Drop an end on a point of the view (a circle's centre, the end or the middle of an edge) to
  hold it there: when the part changes and the drawing is updated, the line follows that
  point. With one end held, the line keeps its direction and length. Dragging the line itself
  lets go of the points.
- Until an end has been dragged, the line is drawn right across its parent. After that it is
  as long as its ends say. Either way the whole part is cut along it.
- Press **Esc** while dragging to leave the line as it was. **Undo** takes a change back.

Where a dimension or note lies over the line, the press goes to that; take hold of the line
elsewhere.

Click the cutting line or the section's label, or double-click the section view, to open the
Part Studio cut at the same place. The Part Studio's **Named views** panel lists the drawing's
sections too.

## Detail view

Detail view shows a circled area of a view enlarged. The ▾ at the button's right also holds the
tools that crop, cut into and break a view, and the button starts the one last chosen there.

- **Detail view**: click the circle's centre, a point on the circle, then where to put the
  detail.
- **Crop view**: click two corners of a rectangle to hide what is outside it.
- **Crop view (spline)**: click a boundary's points; <kbd>Enter</kbd> or the first point closes
  it.
- **Broken-out section**: draw a boundary, then give the **Depth** to cut down to inside it.
- **Break view**: click two break lines to leave out what is between them.

Each tool's first click is on the view it works on. A detail is drawn at twice its parent's
scale and labelled with the next free letter and its scale, as in DETAIL B; its parent shows
the circle and the letter.

A boundary needs at least three points. Inside a broken-out section's boundary, the material in
front of the **Depth** is removed and the cut faces are hatched. The depth is measured from the
model's origin along the direction the view looks in; 0 mm cuts through the origin.

The break lines are vertical when the two clicks are further apart across the sheet than up it,
and horizontal otherwise. The two sides close up to a gap of 8 mm on paper, and a dimension
across the break still reads the true length.

Select a view to change these afterwards. Its regions show square grips in blue: a detail's
circle on its parent (select the detail, or its parent), a crop's or broken-out section's
boundary and each break line.

- Drag a detail circle's centre grip to show another part of the parent; the detail stays where
  it is on the sheet. Drag the grip on its rim to make it larger or smaller.
- Drag a boundary's point to reshape it; a rectangle's corner keeps the opposite corner where
  it is. Drag the boundary's line to move the whole boundary.
- Drag a break line to leave out more or less of the view.

The view changes as you drag (a broken-out section shows its new boundary, and is cut again when
you let go), and each drag is one undo step; <kbd>Esc</kbd> cancels one. A broken-out section's
**Depth** can be changed in the view's **Properties**.

To undo these, right-click the view and choose **Remove crop**, **Remove broken-out section** or
**Remove breaks**.

## Dimension

Dimension (<kbd>D</kbd>) dimensions the edges and points you click in a view. The button
starts the kind last chosen from the ▾ at its right.

- **Dimension**: a diameter, a radius, a length, a distance or an angle, by what is picked.
- **Radial dimension**: a circle's or an arc's radius.
- **Diameter dimension**: a circle's or an arc's diameter.
- **Point to point dimension**: the distance between two points.
- **Line to line dimension**: the distance between two parallel lines.
- **Angular dimension**: the angle between two lines.
- **Baseline dimension**: distances from one base, stacked.
- **Ordinate dimension**: distances from a zero point, in a row.
- **Chamfer dimension**: a chamfer's size and angle, on a leader.
- **Arc length dimension**: an arc's length.

**Dimension** works out the kind from the picks: a circle gives its diameter, an arc its
radius, a line its length, two points or two parallel lines their distance, and two other lines
their angle. **Radial dimension** also starts with <kbd>Shift</kbd>+<kbd>R</kbd>, and
**Diameter dimension** with <kbd>Shift</kbd>+<kbd>D</kbd>.

With a dimension tool on, the geometry under the pointer shows its snap points in orange: the
ends and middles of lines, the ends and centres of arcs and the centres of circles. A click near
one picks that point; a click elsewhere on the edge picks the edge. All the picks of one
dimension are in one view.

Once the picks make a dimension, it follows the pointer in orange and a click places it. A
line's length is placed by clicking away from the view's geometry, since a click on a second
edge is taken as a second pick. Between two points, the dimension is horizontal when placed
above or below them, vertical when placed beside them, and aligned with them otherwise.

A baseline dimension takes its base, then a first point; an ordinate dimension takes its zero
point. Either set goes on after it is placed: each further pick adds to it, until you press
the <kbd>Esc</kbd> key.

To change a dimension, select it. Drag it to move its text, or drag one of its attachment grips
onto other geometry to measure that instead. The small button beside the text (or **Format…** in
the right-click menu) opens the **Dimension palette**: **Prefix**, **Suffix**, **Symbols**, a
**Tolerance** (**None**, **Symmetric**, **Deviation** or **Limits**, with **Upper** and
**Lower** values), the **Precision** and **Dual units**.

### Changing the part from a dimension

A dimension measured on a view of a Part Studio has a **Model value** at the top of its palette:
the size in the part. Type a new one and press <kbd>Enter</kbd>, and the sketch dimension or
the extrude depth that makes that size is set to it in the Part Studio, and the drawing updates
to show the new part. The change and the update are one undo step: one **Undo** puts back the
part and the drawing as they were. A bare number is in the drawing's units; `12 mm`
or `0.5 in` give their own. The field shows the size rounded as the dimension is; pressing
<kbd>Enter</kbd> without changing it changes nothing, but typing the rounded size sets the
part to exactly that.

cadrs looks for the value in the features that made the measured edges: a dimension of the
sketch they were extruded or revolved from, or a Blind extrude's depth. When none has that size,
when two could have made it, or when it comes from a variable (`#width`), nothing changes and a
message says why: change it in the Part Studio then. A dimension that runs between both of the
measured faces wins over one that only ends on one of them, so a square's width changes its
width dimension, not its height. A view that is out of date with the Part Studio must be updated
first, and a view of a configuration is changed in the Part Studio's Configuration panel.

## Hole callout

Hole callout labels a hole made by a Hole feature with what the feature says: its diameter or
thread, its depth or THRU, and its counterbore or countersink.

- Click the edge of a hole in a view.
- The callout follows the pointer on a leader; click to place it.
- Right-click a callout and choose **Edit…** to give it a **Prefix**, such as `4x`.

An edge that isn't a Hole feature's can't be picked. The tool stays on for the next hole.

## Surface finish symbol

Surface finish symbol puts a surface texture symbol on an edge of a view, with its value.

- The **Surface finish** card opens at the top right of the sheet while the tool is on.
- **Type**: **Basic**, **Material removal required** or **Material removal prohibited**.
- **Value**: the text beside the symbol, `Ra 1.6` to begin with.
- Click an edge, then click to place the symbol; placed off the edge, it gets a leader to it.

The tool stays on for more symbols, each with the card's settings as they are then. The card's
**×** ends it.

## Weld symbol

Weld symbol puts a welding symbol on a joint: an arrow to an edge of a view and a reference line
carrying the welds and their size.

- The **Weld symbol** card opens at the top right of the sheet while the tool is on.
- **Arrow side** and **Other side**: **None**, **Fillet**, **V-groove** or **Square groove**
  for each side of the joint.
- **Size**: the text beside the symbol.
- **All around** adds the all-around circle.
- Click an edge, then click to place the symbol.

## Geometric tolerance

Geometric tolerance adds geometric dimensioning and tolerancing symbols to a view. The button
starts the tool last chosen from the ▾ at its right.

- **Feature control frame**: a frame with a characteristic's symbol, its tolerance and up to
  three datum references, on a leader to an edge.
- **Datum feature**: a boxed letter on a triangle that sits on an edge.

Each tool opens a card at the top right of the sheet. Set it, click an edge of a view, then
click to place the symbol.

The **Feature control frame** card has:

- **Symbol:** one of the fourteen characteristics, from **Straightness** to **Total runout**.
- **Tolerance:** the tolerance value, with **Diameter (Ø)** for a round tolerance zone.
- **Modifier:** **None**, **Maximum material (M)**, **Least material (L)** or **Regardless of
  size (S)**.
- **Datum 1**, **Datum 2** and **Datum 3:** the datum letters; leave one empty to leave it out.
  The form tolerances (**Straightness**, **Flatness**, **Circularity** and **Cylindricity**)
  show no datums.

The **Datum feature** card has a **Letter**, which starts as the first letter no datum on the
sheet uses yet.

## Note

Note (<kbd>N</kbd>) puts text on the sheet, with or without a leader to a view.

- Click empty sheet to put the note there, or click an edge or a point of a view first for a
  leader and then click where the text goes.
- Type the text in place; the toolbar above it has bold, italic, underline, strikethrough,
  alignment, lists, the text height and symbols.
- **Insert sheet reference property** and **Insert drawing property** on that toolbar put a
  property in the text, such as the part's name or the drawing's date.
- **✓**, <kbd>Esc</kbd> or a click elsewhere accepts the note; **×** drops it.

Double-click a note to edit its text, and right-click it for **Add leader**. A selected note has
grips: the handle above it turns it in 5° steps, the side handles set the width its text wraps
at, the corner scales the text, and the end of a leader can be dragged onto other geometry.

## Callout

Callout adds a balloon on a leader to a part in a view of an assembly. It shows the part's item
number from a BOM table on the sheet, or any other text and properties.

- The **Callout** card has five text fields; **Center** starts as the BOM table's item number.
- **Insert component property** and **Insert BOM table property** add a property to the field
  last typed in.
- The card also sets the text height, the border and the border's size.
- Click an edge of a part in an assembly view, then click to place the callout.
- Go on to the next part; **✓** ends the tool.

The fields are **Upper**, **Left**, **Center**, **Right** and **Lower**, and a field can mix
typed text with properties such as `Part: Name` or `Table: Qty.`. The border is **Circle**,
**Underline**, **Box**, **Triangle** or **None**.

A callout being placed or dragged lines up with the other callouts on the sheet, with dashed
guides. A BOM table property stays empty until a BOM table on the sheet lists the part.
Right-click a callout and choose **Edit…** to change it in the same card.

## Table

Table adds a table of text to the sheet, plain or set up as a revision table.

- The **Table** card sets **Rows** and **Columns** (1 to 50 each), and whether the table has a
  **Title row** and a **Header row**.
- **Revision table** makes a REVISIONS table instead, with the columns REV, DESCRIPTION, DATE
  and APPROVED.
- **Select fixed corner:** the corner of the table that stays put when the table grows.
- Click the sheet to place the table; typing then goes into its first cell, and <kbd>Tab</kbd>
  and <kbd>Shift</kbd>+<kbd>Tab</kbd> move between cells.

Click a cell to select it, or <kbd>Shift</kbd>-click for a range. The toolbar above the table
then inserts and deletes rows and columns, merges and unmerges cells, and sets bold, italic,
underline and alignment. Double-click a cell to edit its text with the note toolbar.

A selected table has grips: those in the middle of its sides resize it from the fixed corner,
and a corner grip moves it. **Table properties…** in its right-click menu changes the fixed
corner.

## Insert BOM

Insert BOM places an assembly's bill of materials on the sheet as a table, with the columns of
the assembly's own BOM.

- The **Insert BOM** card names the assembly: the one the sheet shows, unless you choose
  another.
- **BOM type**: **Flattened** (parts only), **Structured - Top level** (a subassembly is one
  row) or **Structured - Multi level** (a subassembly's items are listed under it).
- **Order**: **Top to bottom** or **Bottom to top**.
- **Select fixed corner:** the corner of the table that stays put when the table grows.
- The table follows the pointer and snaps to the border's corner or the title block; click to
  place it.

The table resizes and formats like any other [table](#table). **BOM Table properties…** in its
right-click menu changes its type, order and fixed corner. When the assembly changes, the table
is out of date until the drawing is [updated](#update-from-this-workspace).

## Insert cut list

Insert cut list, beside Insert BOM, places the cut list of a Part Studio's frames on the sheet:
the first Part Studio with frames that the sheet or its views show. It has the columns
**Item**, **Qty**, **Profile**, **Length**, **Angle 1** and **Angle 2**, in the language
cadrs is set to, with alike members counted together as in the Part Studio's Cut list panel.
Lengths are in the drawing's units (millimetres to a tenth, inches to a thousandth); a bent
member's length says so, and a plate has no length or angles.

The table goes in the border's top right corner and is selected, to move it elsewhere. It
resizes and formats like any other [table](#table), and when the frames change it is out of
date until the drawing is [updated](#update-from-this-workspace). If the frames are deleted,
updating leaves the table with its headers only.

## Centerline

Centerline draws a centre line or a centre circle in a view. The button starts the kind last
chosen from the ▾ at its right.

- **Point to point centerline**: the line through two points.
- **Line to line centerline**: the line halfway between two straight edges, such as the two
  sides of a hole seen from the side.
- **3 point circle centerline**: the circle through three points.
- **2 point circle centerline**: the circle about a centre point through a second point.

The points are the snap points shown in orange under the pointer: the ends and middles of lines,
the ends and centres of arcs and the centres of circles. A click on a circle takes its centre.
The centerline is added with the last pick, and the tool stays on for the next one.

Select a centerline and drag the grip at either end to make it longer or shorter.

## Centermark

Centermark puts a centre mark on a circle or an arc of a view.

- Click a circle or an arc; the mark is added at once.
- Keep clicking to mark more.
- Press <kbd>Esc</kbd> to end the tool.

## Virtual sharp

Virtual sharp marks the point where two straight edges of a view would meet if they went on,
such as the corner a fillet or a chamfer took away.

- Click the two straight edges, both in the same view.
- The mark is added with the second click, and the tool stays on for the next pair.
- Press <kbd>Esc</kbd> to drop a first pick, and again to end the tool.

## Line

Line draws straight lines on the sheet itself; they belong to no view.

- Click the start, then each end: the lines chain on from the last end.
- A click near the end of another line, a spline's point or an image's corner snaps to it.
- A line that is nearly horizontal or vertical is made exactly so.
- Press <kbd>Esc</kbd>, or double-click the last end, to end the chain; <kbd>Esc</kbd> again
  ends the tool.

Select a line to drag it, or drag the grip at one end to move that end.

## Spline

Spline draws a smooth curve through points clicked on the sheet; it belongs to no view.

- Click the curve's points; the curve so far is previewed in orange.
- A double-click, <kbd>Enter</kbd> or <kbd>Esc</kbd> finishes the curve, which needs at least
  two points.
- A click near the end of a line, another spline's point or an image's corner snaps to it.
- The tool stays on for another curve; <kbd>Esc</kbd> with no curve started ends it.

Select a spline to drag it, or drag the grip on one of its points to reshape it.

## Insert DXF or DWG

Insert DXF or DWG puts the contents of a DXF or DWG file on the sheet as one block.

- Choose the file in the file picker.
- The block follows the pointer by its bottom left corner; click the sheet to place it, or
  press <kbd>Esc</kbd> to cancel.
- A DWG file is converted by LibreDWG or the ODA File Converter, one of which has to be
  installed and on `PATH`.

Once placed, the block can be selected, dragged and deleted like the sheet's lines and splines.

## Insert image

Insert image puts a PNG or JPEG picture on the sheet, such as a logo.

- Choose the file in the file picker.
- The image follows the pointer, 18 mm wide; click the sheet to place it.
- Press <kbd>Esc</kbd> instead to cancel.
- Drag a corner grip of the selected image to resize it; it keeps its proportions.

## Sheets

**Sheets** (<kbd>Ctrl</kbd>+<kbd>S</kbd>), on the left edge of the sheet area, opens the list of
the drawing's sheets, each with the part or assembly it references and its views.

- Double-click a sheet to show it.
- Right-click a sheet for **Activate**, **Properties…**, **Rename…** and **Delete**; the last
  sheet of a drawing can't be deleted.
- Click a view in the list to select it on its sheet.
- **Insert sheet**, in the list's header, adds a sheet.

**Properties…** (also **Sheet properties…** when you right-click empty sheet) opens the sheet's
own settings: its **Name**, **Scale**, **Size** and **Orientation**, **Show border**, **Show
zones** and **Show title block**, and the **Referenced object**, the part or assembly whose
properties the title block and notes read.

Its **Title block** fields are the drawing's own and show on every sheet: **Drawn by** and
**Drawn on**, **Checked by** and **Checked on**, **Approved by** and **Approved on**, and the
**Company**. An empty field shows `--`. **Drawn by** starts as your profile's name.

## Insert sheet

Insert sheet adds a sheet after the one shown and shows the new one.

- The button is in the header of the **Sheets** list.
- The new sheet has the size, orientation, scale, border, zones and title block settings of the
  sheet it follows, and references the same part or assembly.
- It has no views; put some on it with Insert view.

## Drawing properties

**Drawing properties**, the wrench on the right edge of the sheet area, opens the settings the
whole drawing is drawn with, such as its units, precision, text heights and arrows.

- Its icon tabs are **Units and precision**, **Dimensions**, **Annotations**, **Views**,
  **Construction geometry**, **Formats** and **Tables**.
- A change applies to every sheet of the drawing at once, and is one undo step.
- **Update properties from a template…** replaces the drawing's properties, units and
  projection with a template's.
- **Lock drawing properties** keeps the properties from being changed until it is turned off.

A single dimension can differ from the drawing's properties through its
[Dimension palette](#dimension).
