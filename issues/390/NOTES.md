# #390 Can't select non closed sketch profiles in surface loft

1. **The problem.** Lofting a surface through open curves: sketched arcs, or the edges of other
   surfaces. The Loft's Profiles field took neither.
2. **Does it fit.** Yes: surface modelling widens what can be designed, and the model
   (`LoftProfile::Wire`) and the kernel (`loft_curves`) already built it. Only an Onshape import
   could make one.
3. **The way.** What was asked, through the existing field. On the Surface tab, Profiles takes
   sketch curves and edges; a curve continues the chain of its own sketch or part whose free end
   it meets, or starts a profile. Picked again, it leaves, and its chain splits there. A sketch
   of open curves picked in the list is a profile and sets the loft to Surface. On Solid and
   Thin nothing changes (a click near a region's outline stays the region's).

Review (fresh agent) found: curves taken from solid lofts' region clicks, profiles that touch
merged, a chain left broken by a removal, hidden open sketches missed. All fixed, with unit tests.
