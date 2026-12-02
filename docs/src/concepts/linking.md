# Using one document in another

Within a document, an assembly or a drawing follows its Part Studios as they change. Between
documents it works differently: one document uses another **at a version**. That way a change in
a shared part library doesn't alter every assembly that uses it until each one chooses to
update.

## Inserting from another document

In an assembly, **Insert** has an **Other documents** browser: search for a document by name, or
look under My documents, Recently opened, Created by me and your folders. Pick a document to see
its tabs at its newest version, or open the version graph to choose an older one. A document
without versions offers **Create version** first, since there is nothing to link to until it has
one.

Drawings can show views of other documents the same way.

## A library of components

Parts you use in many assemblies (bought-in parts, and your own) are documents like any other.
Keep them in a folder, or give them a label: each folder and label is a location in the Other
documents browser, so "Bearings" or "Bought-in" is one click away from every assembly.

For a part you buy, download its STEP file from the supplier's site (most publish one for each
part), then in the Other documents browser choose **Import file…**. The file becomes a document
of its own in the folder, or with the label, you are browsing. It gets a first version (V1) and
opens in the browser, ready to insert. Every assembly that uses the part then links to that one
document. The picker takes any format the
kernel reads: STEP, IGES, BREP, Parasolid and other CAD programs' files (see
[Importing and exporting](import-export.md)).

Screws, nuts, washers and other standard parts need no file: the Insert dialog's **Standard
content** tab makes them at the size you choose. A part someone else published is under
**Public documents** on the documents page; **Fork** saves it as a document of your own.

## Keeping up to date

When a document you use gets a newer version, a blue badge appears on the linked instances and on
the tabs that use it. The **Reference manager** shows what can be updated:

- **Update to latest** updates every reference to the newest version of each document.
  If a document in between also uses an out-of-date one (A uses B, which uses C), cadrs updates B
  first and makes a version of it, so A can use that.
- **Selective update** lists each reference, so you can choose which to update and to which
  version.

An updated instance keeps its position and its mates. A reference can be **pinned** to its
version, so that updating all leaves it alone.

To see where a document is used, right-click it on the documents page and choose **Used in…**.

## Moving tabs to another document

A tab's **Move to document…** moves it, and the tabs it depends on, into a new or an existing
document. What stays behind then uses the moved tabs at a version of the other document, so the
assemblies and drawings that used them still look the same.

## Copying tabs

A tab's menu also has **Copy**. **Paste** in another document's tab bar (or in another running
cadrs) adds a copy of the tab with what it depends on. A copy isn't linked: after pasting, the
two go their own ways.
