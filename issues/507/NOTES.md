# Issue 507: Split says it accepts a sketch but doesn't

**The problem.** A cube, a sketch (an arc) on one of its faces, Split with the sketch as the
tool: an error. The reporter also asks to split by a surface body.

**What cadrs did.** Version 0.2.10 failed with "Through all: no part lies in the extrude
direction"; main had fixed that, and then failed with "splitting by a surface body is not
supported by this kernel". The kernel split a part only by a plane: the sketch's sheet (its
curves swept through the part) and a surface body had no way through. Both requests are that
one gap. (The attached document could not be downloaded here; the reproduction is the
screenshot's.)

**The fix.** The kernel's boolean has a Split mode: the part's faces cut where the sheet crosses
them, with the sheet's pieces inside the part on the same edges. Each side of each piece closes
the part's faces on that side into a solid (`cadrs_kernel::native::ops::sheet_split`). A face of
a curved surface part picked as *Entity to split with* cuts with the whole surface; the Face
type takes curved tools too. A tool that ends inside the part says "The split tool doesn't cut
the part through".

**Tests.** `cadrs_core` `pattern::split_by_a_sketch_on_a_face` (the cube and the arc: both
volumes in closed form; a line that stops inside the cube is the error) and
`pattern::split_by_a_curved_surface` (a tube through a block: 250π and the rest; as a Face
split, 7 faces). `fix/test-output.txt` has them before and after.
