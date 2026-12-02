# #409 Union fails between a torus with a wide cut-out and the part that fills the gap

1. **The problem.** Two parts that only touch, on flat faces outlined by sections of a torus,
   would not join: "the boolean left an open shell" for the report's 38 mm slot (the hole is
   40 mm), though its 30 mm slot joined. Width alone didn't decide it: on v0.2.10 a 20 mm
   slot fails too, while 4 mm and 30 mm join (`fix/before-v0.2.10.txt`).
2. **Does it fit.** Yes. A boolean that gives up on valid input is a kernel bug.
3. **The way.** Main already joins it. Release v0.2.10, which the report was made with, fails
   exactly as described; the kernel work merged since fixed it, with no test of this shape. So
   the work is the tests: the report's two slots, and round them narrow slots, slots ever
   closer to the hole's width (19.999 of 20 mm a side), the tangent width, and slots wider
   than the hole, each joined either part first and checked for soundness, volume, area and
   the faces left (`crates/cadrs_kernel/tests/issue_reports.rs`).

The reporter's own document is a test too (`crates/cadrs_core/tests/torus_slot_union.rs`, the
document as a fixture with a Boolean added, either part first), and `debug_document` gained
a switch for reports like it: `CADRS_DOC_UNION=1` joins the parts a document ends with.

The joined body is not "one solid torus again": the fill is a straight prism of the cut face,
not the piece of torus that was cut away, so it is the torus with a straight bridge.

A slot wider than twice the major radius (70 mm) is checked for soundness and volume
only: there the fill's flat side no longer covers what the slot's end cut, so the expected
area is no simple sum.
