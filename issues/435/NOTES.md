# #435 Onshape import: sketch patterns that are chained or share a seed lose geometry

1. **The problem.** Importing a sketch whose patterns feed each other lost the copies, and
   the features after it failed (79 % of a part's volume in the report).
2. **Does it fit.** Yes: an import must never have less geometry than Onshape solved.
3. **The way.** A pattern is made native only when it stands alone: no curve it names (seed or
   copy) is named by another pattern of the sketch. The others keep Onshape's solved copies as
   plain geometry, as before native patterns (#346). And when a pattern can't be made native
   for any other reason, the sketch is put back as it was imported, copies and all.

Cause, as read in the code: `make_native` deletes a pattern's copies and then adds the native
pattern. For a chain, the second pattern's seed was one of the first's deleted copies (its id
was taken before the first was made native), so `AddPattern` had nothing to pattern, and its
own copies were already deleted. Nothing undid the delete on an error.

No Onshape data of the reported documents: the tests edit the existing fixture into a chain
(a linear pattern of another's copies) and into two patterns with one seed. Chains going native
seeds first is left for later; the reporter's Case B (one seed in two open circular patterns)
is covered by the same rule, not by a test of its own data.
