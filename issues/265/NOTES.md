# #265 notes (run on gray, 2026-12-02)

## The three questions

1. **The problem.** Putting a bought-in part into an assembly took a trip to the documents
   page: Import files…, wait, open the document, Create version, back to the assembly, Insert ›
   Other documents, find it. And a release means exporting every drawing and flat by hand.
2. **Does it fit?** The library does: components are documents of one's own library, linked at
   a version, from an open file format, with no server and no vendor. Release states and what
   happens on a release fit too, but how is a decision about cadrs's direction (below).
3. **The way.** Not a "library" as a new kind of thing: folders and labels already are
   locations in every Other documents browser. What was missing is the way in, so the browser
   gets **Import file…** (`cadrs_app::import_file::ImportTarget::Library`,
   `cadrs_app::linked::add_to_library`): the usual Import dialog (flatten or keep the assembly
   structure, Y up), then the document is stored where the browser is, given V1
   (`Resolver::create_version`) and opened in the browser. No button to a supplier's site in
   this change: the file route serves every supplier (see "Waiting" below).

## What was there already

- #313 (gntech): the view turns normal to the sketch plane, with a preference.
- Insert › Other documents with My documents, Recently opened, Created by me, the folders and
  labels (P3G.1, P3E.1); Standard content (screws, nuts, washers); Public documents with Fork.
- The import pipeline for STEP, IGES, BREP, Parasolid and other programs' files
  (`import_file`), into a new document that is opened, or new tabs.

## Waiting: release states and exports on release

The owner wrote on the issue (2026-11-16) that he would rather have a mechanism for external
scripting or APIs than a built-in export, since a release may have to start other things than
files (robots, notifications), and that there could be a way to subscribe to events on a file,
account or organisation. The work list has "Change requests and approvals; a release as a
controlled state" (XL, journey 8). Nothing of either is built, and the shape of both is open:

- What a state is: a property of a version (a version marked "Released"), or of the document
  between versions (a workflow with people who check and approve, which needs the organization
  side: teams, roles, a signed log)?
- How a script hears of it: the MCP server (the app's API today, local, only while the app
  runs), a command run by the app on an event (like a git hook), or signed events on the
  document's own log that any peer holding it can react to?

Recommendation: version states first, without approvals: a version carries a state (In
progress, For checking, For approval, Released), set from the History panel, kept in the
history log so it travels with the document. Then events as the one mechanism for "something
happens on a release": the app emits "version created" and "version state changed" to the MCP
server's clients, and a headless `cadrs --export <document> --version <v> --drawings pdf
--flats dxf` gives a script the files. Approvals by named people wait for organizations
owning documents.

## Waiting: a button to a supplier's web site

The author points at a program whose library has a button that opens one supplier's site,
where one browses and downloads a STEP. The owner ruled out bulk copies in the repository, not
this. It was left out because it names one commercial service in the interface, and the file
it leads to comes in through Import file… already.

Recommendation: no vendor in the interface. If a shortcut is wanted, make it data, not code:
a preference "Supplier sites" (name and address pairs the user adds), listed under Import
file… and opened in the system browser.

## From the review of the first commit (fixed in the second)

- Esc in the file picker or the Import dialog also cancelled the Insert dialog under it, with
  the instances placed so far, and Enter accepted it: `insert_keys` didn't look for a dialog,
  and a look at `DialogRoot` is not enough (the Esc that closes the dialog despawns it in the
  same frame). `cadrs_ui::DialogOpen` says whether the frame began with a dialog open; the
  Insert, Derived and Insert view key handlers ask it.
- Where the document goes was read from the browser when Import was pressed, by when the
  browser may have moved or closed: the place is now the one the Import file… row was shown
  in, carried in the picker's tag, and the Import dialog names the folder or label.
- A thumbnail made after the list was shown never replaced the placeholder: the snapshot now
  follows the thumbnails being made and has the lists read them again.
- A document whose first version could not be made was left behind unlisted and reported as a
  failed import: it is now listed and opened, where the browser offers Create version.
- A read of the library already running when a document was added could leave the list
  without it for ten seconds: such a read is followed by another.

Known and left: importing the same file twice makes two documents (as the documents page's
Import files… does); the document is named after the file; meshes and `.cadrs` files are not
taken here.
