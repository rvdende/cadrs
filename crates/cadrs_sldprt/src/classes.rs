//! The field layout of each class in a feature-tree archive, SolidWorks 2011 (`legacy`) and 2022.
//!
//! Ported from `classes.js` of the EXP-079 reader of *SLDPRT format research* (blussyya; code
//! Apache-2.0), where each layout is documented with the files it was fitted on. Raw stretches not
//! decoded yet are skipped, not kept; fields a replay needs are named.

use crate::archive::{ArchiveError, Reader, Res, Val};

/// The data after a dimension's placement block starts with this (`moFavoriteHandle_c`).
const FAV_SIG: [u8; 8] = [0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff];

impl Reader<'_> {
    pub(crate) fn read_class(&mut self, class: &str, id: usize, at: usize) -> Res<()> {
        let legacy = self.legacy;
        match class {
            "@node" | "moNodeName_c" => self.node(id, false)?,
            // ---- folders: the feature base, then a class-specific tail ----
            "moCommentsFolder_c"
            | "moSensorFolder_c"
            | "moDocsFolder_c"
            | "moInkMarkupFolder_c"
            | "moEqnFolder_c"
            // the axes and planes folders an imported body (moMBimport_c) holds
            | "moRefAxisFtrFolder_c"
            | "moRefPlaneFtrFolder_c"
            | "moInkMarkupView_c" => {
                self.feature(id)?;
                if !legacy {
                    self.skip(4 - self.cut2017())?;
                }
            }
            "moFavoriteFolder_c" => {
                self.feature(id)?;
                self.skip(if self.mid() { 2 } else { 12 - self.cut2017() })?;
            }
            "moHistoryFolder_c" => {
                self.feature(id)?;
                self.skip(if self.mid() { 0 } else { 4 - self.cut2017() })?;
                let n = self.count()?;
                let items = self.objects_n(n)?;
                self.put(id, "items", items);
            }
            "moHistoryFeatItemData_c" => {
                // 18 bytes up to 2016
                self.skip(if self.early_node() || self.mid() { 18 } else { 22 })?;
                let c = self.object_as("@comp")?;
                self.put(id, "comp", c);
            }
            "moCompFeature_c" | "moCompRefPlane_c" => {
                let c = self.object_as("@comp")?;
                self.put(id, "comp", c);
                let f = self.u32()?;
                self.put(id, "feature", f);
                let s = self.u32()?;
                self.put(id, "stamp", s);
            }
            "@comp" | "moUnitComponent_c" => {
                // u16 2, u32 flags, u8, u32 kind, u32, 28 bytes (43 bytes up to SolidWorks
                // 2016, version 9000); then 16 × ff and 16 bytes (2017–2020), 20 bytes
                // (2021–2023, the 2022 layout), or 20 bytes and a u32 version (2024 on)
                self.skip(2)?;
                let flags = self.u32()?;
                self.put(id, "flags", flags);
                self.skip(1)?;
                let kind = self.u32()?;
                self.put(id, "kind", kind);
                self.skip(4 + 28)?;
                if !legacy {
                    self.skip(self.comp_tail())?;
                }
            }
            "moSelectionSetFolder_c" => {
                self.feature(id)?;
                self.skip(10 - self.cut2017())?;
            }
            // the surface bodies folder, and an imported body's folders of its surface and solid
            // bodies (moFeatSolidBodyFolder_c: no body slot; the next folder follows, in every
            // part that has one)
            "moSurfaceBodyFolder_c" | "moFeatSurfaceBodyFolder_c" | "moFeatSolidBodyFolder_c" => {
                self.feature(id)?;
                // 14 bytes up to 2016
                self.skip(if legacy { 10 } else if self.early_node() { 14 } else { 16 - self.cut2017() })?;
            }
            // the solid bodies folder and a weldment or sheet-metal cut list: 16 bytes (10 in
            // 2011), the bodies
            "moSolidBodyFolder_c" | "moCutListFolder_c" => {
                self.feature(id)?;
                // 12 in 2015 (version 8000)
                let k = if legacy {
                    10
                } else if self.version != 0 && self.version < 9000 {
                    12
                } else {
                    16 - self.cut2017()
                };
                // a cut list's sort options take the slot of the last 2 bytes (2020)
                if self.class_at(self.p + k - 2).is_some_and(|c| c == "moCutListSortOptions_c") {
                    self.skip(k - 2)?;
                    let o = self.object()?;
                    self.put(id, "sort_options", o);
                } else {
                    self.skip(k)?;
                }
                let b = self.object()?;
                self.put(id, "body", b);
                // a cut list's properties (2019 sheet metal: "Bounding Box Length", …): a u32
                // count soon after the body, then each property's name, type and expression,
                // 8 bytes, its value, 12 bytes
                if class == "moCutListFolder_c" && !legacy {
                    let at = (0..=40).find(|&d| {
                        let n = self.peek_u32_at(self.p + d);
                        (1..1000).contains(&n)
                            && self.b.get(self.p + d + 4..self.p + d + 7) == Some(&[0xff, 0xfe, 0xff])
                    });
                    if let Some(d) = at {
                        self.skip(d)?;
                        let n = self.u32()?;
                        let mut props = Vec::new();
                        for k in 0..n {
                            if k > 0 {
                                self.skip(12)?;
                            }
                            let name = self.str()?;
                            self.str()?;
                            self.str()?;
                            self.skip(8)?;
                            let value = self.str()?;
                            props.push(Val::List(vec![Val::S(name), Val::S(value)]));
                        }
                        self.skip(12)?;
                        self.put(id, "properties", Val::List(props));
                    }
                }
            }
            "moMaterialFolder_c" => {
                self.feature(id)?;
                if !legacy {
                    self.skip(4 - self.cut2017())?;
                }
                let m = self.str()?;
                self.put(id, "material", m);
                if !legacy {
                    self.skip(4)?;
                }
            }
            // (a reference axis writes the same bytes, cadmpeg's sldprt.md §2)
            "moRefPlane_c" | "moRefAxis_c" => {
                self.feature(id)?;
                // 140 bytes in 2011, 146 in 2019, 150 in 2022
                let lens: &[usize] = if legacy {
                    &[140, 146, 150]
                } else {
                    &[150, 146, 140, 144, 148, 152, 154]
                };
                self.skip_before_object(lens, false)?;
                let first = self.objects.len();
                match self.object() {
                    // (a null slot, then the data, in 2012-2014)
                    Ok(Val::Null)
                        if self
                            .class_at(self.p)
                            .is_some_and(|c| c.ends_with("RefPlnData_c") || c.ends_with("AxisData_c")) =>
                    {
                        let d = self.object()?;
                        self.put(id, "data", d);
                    }
                    Ok(d) => self.put(id, "data", d),
                    Err(e) => {
                        // the frame read before the rest stopped still places the plane
                        if let Some(i) = self
                            .objects
                            .get(first)
                            .filter(|o| o.get("frame_only").is_some())
                            .map(|o| o.index)
                        {
                            self.put(id, "data", Val::Obj(i));
                        }
                        return Err(e);
                    }
                }
            }
            // default plane: origin, normal, optional 3×3 rotation, then display data
            "moDefaultRefPlnData_c" => {
                self.plane_frame(id, "")?;
                // display data: 88 bytes in 2011, 90 in 2015–2018 (to 11000), 96 from 2019
                let tail = if legacy {
                    88
                } else if self.version != 0 && self.version < 12000 {
                    90
                } else {
                    96
                };
                self.skip(tail)?;
            }
            // (2019, an offset's contours: u16 n, the contours, u16, their box's centre, bytes,
            // then the reps naming the chosen edges)
            "moContourChooser_c" if self.class_at(self.p + 2).is_some_and(|c| c == "moOneContour_c") => {
                // each contour followed by u16 and its box's centre
                let n = self.u16()?;
                let mut contours = Vec::new();
                let mut boxes = Vec::new();
                for _ in 0..n {
                    contours.push(self.object()?);
                    if self.class_at(self.p + 2).is_some_and(|c| c == "moBBoxCenterData_c") {
                        self.skip(2)?;
                        boxes.push(self.object()?);
                    }
                }
                self.put(id, "contours", contours);
                self.put(id, "box_centres", boxes);
                let rep = |r: &Self, k: usize| r.class_at(r.p + k).is_some_and(|c| c.ends_with("IdRep_c"));
                if let Some(k) = (0..80).find(|&k| rep(self, k)) {
                    self.skip(k)?;
                    // the first, u16 n, n more
                    let mut reps = vec![self.chain_object()?];
                    let n = self.peek_u16();
                    if n > 0 && rep(self, 2) {
                        self.skip(2)?;
                        for _ in 0..n {
                            reps.push(self.chain_object()?);
                        }
                    }
                    self.put(id, "reps", reps);
                }
            }
            "moContourChooser_c" => {
                // (18 bytes in some 2020 parts: the next object starts there)
                let short = !self.object_starts_at(self.p + 24, false)
                    && self.peek_u16_at(self.p + 18) == 0xffff
                    && self.class_at(self.p + 18).is_some();
                self.skip(6)?;
                let o = self.u32()?;
                self.put(id, "owner", o);
                self.skip(if short { 8 } else { 14 })?;
            }
            "moOriginProfileFeature_c" | "moProfileFeature_c" => {
                self.feature(id)?;
                // 14 bytes up to 2016
                self.skip(if self.early_node() { 14 } else { 10 })?;
                let s = self.object()?;
                let in_config0 = matches!(s, Val::Ref(i) if i < self.start);
                self.put(id, "sketch", s);
                // (a sketch first written in Config-0, by an equation that names it, there up
                // to its regions: a reference to it, then the rest of it, from its chains: u32 n
                // twice and the first chain, or none and u32 3)
                let chains_at = |r: &Self| {
                    let (n, n2) = (r.peek_u32_at(r.p), r.peek_u32_at(r.p + 4));
                    n == n2
                        && n < 10_000
                        && if n == 0 {
                            r.peek_u32_at(r.p + 8) == 3
                        } else {
                            r.object_starts_at(r.p + 8, false)
                        }
                };
                if !legacy
                    && !self.config0
                    && in_config0
                    && chains_at(self)
                {
                    self.sketch_rest(id, true)?;
                }
                // (2019: a profile of contours picked from another sketch, written inside the
                // feature using it: its chooser follows at once)
                if self.class_at(self.p).is_some_and(|c| c == "moContourChooser_c") {
                    let c = self.object()?;
                    self.put(id, "chooser", vec![c]);
                    // …then bytes, a sketch entity's handle and the contours block (u32
                    // 100000 + n, …) with its end (u16, u32 100000)
                    let set = |r: &Self, k: usize| {
                        let at = r.p + k;
                        r.class_at(at).is_some_and(|c| c.ends_with("Handle"))
                            && (100_001..100_100).contains(&r.peek_u32_at(at + 12))
                    };
                    if let Some(k) = (0..64).find(|&k| set(self, k)) {
                        self.skip(k)?;
                        let h = self.object()?;
                        self.put(id, "handle", h);
                        self.offset_contours(id)?;
                        if self.peek_u32_at(self.p + 2) == 100_000 {
                            self.skip(2 + 4)?;
                        }
                    }
                } else if (11000..12000).contains(&self.version)
                    && self.next_is_feature(self.p)
                    && self.objects[id].get("sketch").is_some_and(|s| {
                        matches!(s, Val::Obj(i)
                            if self.get(*i).is_some_and(|o| o.get("own_plane").is_some()))
                    })
                {
                    // (a sketch on an assembly's plane, 2018: no tail, the next feature follows)
                } else {
                    self.profile_tail(id)?;
                }
            }
            "moDetailCabinet_c" => {
                self.feature(id)?;
                // (10 bytes in a pre-2011 part's: the next object after them)
                if legacy
                    && self.version == 0
                    && !self.object_starts_at(self.p + 18, false)
                    && self.peek_u16_at(self.p + 10) == 0xffff
                {
                    self.skip(10)?;
                    return Ok(());
                }
                self.skip(2 + 16)?;
                // 10 more bytes; 6 up to 2016 and in 2018 (version 11000), 2 in 2017
                // (a 2024 part: u16 n and its n annotations, objects, in place of the bytes
                // below)
                let n = self.peek_u16();
                if !legacy
                    && self.version >= 15000
                    && (1..256).contains(&n)
                    && self.object_starts_at(self.p + 2, false)
                {
                    self.skip(2)?;
                    let l = self.objects_n(n.into())?;
                    self.put(id, "annotations", l);
                } else if !legacy {
                    self.skip(if self.early_node() || (11000..12000).contains(&self.version) {
                        6
                    } else if self.v2017() {
                        2
                    } else {
                        10
                    })?;
                    // (a 2017 part with notes: u16 0 and a reference to an object of Config-0,
                    // then the next feature)
                    let t = self.peek_u16_at(self.p + 2);
                    if self.v2017()
                        && self.peek_u16() == 0
                        && t != 0
                        && t & 0x8000 == 0
                        && u32::from(t) < self.start
                        && self.object_starts_at(self.p + 4, false)
                    {
                        self.skip(2)?;
                        let r = self.object()?;
                        self.put(id, "ref", r);
                    }
                }
            }
            // a user folder (and in later versions the notes' end tag): as the notes folder
            "moNotesAreaFtrFolder_c" | "moFtrFolder_c" => {
                self.feature(id)?;
                self.skip(4 - self.cut2017())?;
                let name = self.objects[id].s("name").unwrap_or("").to_string();
                // the closing tag carries the opening folder, settings (32 bytes in the notes
                // folder, 28 in a plain folder) and itself
                if name.ends_with("___EndTag___") {
                    self.object()?;
                    // the closing object is the tag itself: after 28 bytes (32 for notes), or
                    // after 24 (an imported body's folders; 2017 parts)
                    let own = self.objects[id].index as u16;
                    let itself = |r: &Self, n: usize| r.p + n + 2 <= r.b.len() && r.peek_u16_at(r.p + n) == own;
                    // some files write settings and no closing object, the next feature
                    // following: 24 bytes (a 2016 part), 16 (a 2017 one)
                    let then_feature = (class == "moFtrFolder_c")
                        .then(|| [24, 16, 20].into_iter().find(|&n| self.next_is_feature(self.p + n)))
                        .flatten();
                    if let Some(n) = then_feature {
                        self.skip(n)?;
                    } else if !itself(self, 28) && !itself(self, 32) && itself(self, 24) {
                        self.skip(24)?;
                        self.object()?;
                    } else {
                        self.skip(if class == "moFtrFolder_c" { 28 } else { 32 })?;
                        self.object()?;
                    }
                }
            }
            // ---- sketches ----
            "@oblist" | "suObList" | "suObArray" => {
                let n = self.count()?;
                let items = self.objects_n(n)?;
                self.put(id, "items", items);
            }
            "sgPointHandle" | "sgLineHandle" | "sgArcHandle" | "sgSplineHandle"
            | "sgEllipseHandle" => {
                let i = self.u16()?;
                self.put(id, "id", i);
                self.skip(4)?;
                if !legacy {
                    self.skip(4)?;
                }
            }
            // a spline's control points (2018): u16 n, their point handles
            "cptsSplineList_c" => {
                let n = self.u16()?;
                let pts = self.objects_n(n.into())?;
                self.put(id, "points", pts);
            }
            "sgSketch" => self.sketch(id)?,
            "moSketchRegion_c" => {
                let e = self.object_as("@oblist")?;
                self.put(id, "edges", e);
            }
            "moSketchChain_c" => {
                let n = self.u16()?;
                let mut ents = Vec::new();
                for _ in 0..n {
                    ents.push(Val::from(self.u32()?));
                }
                self.put(id, "ents", ents);
                // u16 m and m u32 (2 in most), then u32 6, −1, 0
                let m = self.peek_u16_at(self.p) as usize;
                if (1..=64).contains(&m) && m != 2 && self.peek_u32_at(self.p + 2 + 4 * m) == 6 {
                    self.skip(2 + 4 * m + 12)?;
                } else {
                    self.skip(2 + 4 + 4 + 4 + 8)?;
                }
            }
            // a constraint's cylinder or plane (2023): the face or plane, its version block
            // (three i32 −12345), then the geometry (axis, radius; or the plane's frame) up to
            // the next object, when one follows within the plane's data
            "moCylinderRef_w" | "moPlaneRef_w"
                if self.version >= 15000
                    && self.inside("moConstraintPrllPlnTanOneCylinderRefplaneData_c") =>
            {
                let e = self.object()?;
                self.put(id, "ent", e);
                const THREE: [u8; 12] = [
                    0xc7, 0xcf, 0xff, 0xff, 0xc7, 0xcf, 0xff, 0xff, 0xc7, 0xcf, 0xff, 0xff,
                ];
                let q = crate::container::find(&self.b[..self.b.len().min(self.p + 200)], &THREE, self.p)
                    .ok_or_else(|| ArchiveError::Other {
                        message: format!("{class}: no version block"),
                        at: self.p,
                    })?;
                self.skip(q + 12 - self.p)?;
                if let Some(k) = (0..400).find(|&k| self.object_starts_at(self.p + k, false)) {
                    self.skip(k)?;
                }
            }
            // ---- notes in the annotations folder (a 2017 part's, the one sample: 2017 only) ----
            // a detail folder: its node (no state), u16 n and its n notes
            "moDetailFolder_c" if self.v2017() => {
                self.node_no_state = true;
                self.feature(id)?;
                let n = self.u16()?;
                let l = self.objects_n(n.into())?;
                self.put(id, "notes", l);
            }
            // a note: u16, its folder (a reference), u16, the note's component
            "moDisplayNote_c" if self.v2017() => {
                self.skip(2)?;
                self.object()?;
                self.skip(2)?;
                let c = self.object()?;
                self.put(id, "comp", c);
            }
            "moCompNote_c" if self.v2017() => {
                self.skip(42)?;
                let d = self.object()?;
                self.put(id, "data", d);
            }
            // its node (the short form), the folder (a reference), u16 n and n attachment
            // points, then the text
            "moNoteData_c" if self.v2017() => {
                self.feature(id)?;
                self.object()?;
                let n = self.u16()?;
                let l = self.objects_n(n.into())?;
                self.put(id, "points", l);
                let t = self.object()?;
                self.put(id, "text", t);
            }
            "moAbsolutePoint_c" if self.v2017() => self.skip(117)?,
            // the text, 128 bytes, its runs; then bytes up to where it is attached
            "moGenericText_c" if self.v2017() => {
                let t = self.str()?;
                self.put(id, "text", t);
                self.skip(128)?;
                let l = self.object()?;
                self.put(id, "runs", l);
                let at = |r: &Self, k: usize| {
                    r.class_at(r.p + k).is_some_and(|c| c == "moAttachPointData_c")
                };
                let k = (0..400).find(|&k| at(self, k)).ok_or_else(|| ArchiveError::Other {
                    message: "note: no attachment".into(),
                    at: self.p,
                })?;
                self.skip(k)?;
                let a = self.object()?;
                self.put(id, "attach", a);
            }
            // the attachment: bytes, a favourite handle, bytes up to the next class definition
            "moAttachPointData_c" if self.v2017() => {
                let fav = |r: &Self, k: usize| {
                    r.class_at(r.p + k).is_some_and(|c| c == "moFavoriteHandle_c")
                };
                let k = (0..600).find(|&k| fav(self, k)).ok_or_else(|| ArchiveError::Other {
                    message: "note attachment: no favourite handle".into(),
                    at: self.p,
                })?;
                self.skip(k)?;
                self.object()?;
                let end = self.next_class_def();
                if end - self.p > 400 {
                    return self.err("note attachment: no class definition after it");
                }
                self.skip(end - self.p)?;
            }
            // the runs: a list, then 36 bytes
            "moGenTextDataList_c" if self.v2017() => {
                let l = self.object()?;
                self.put(id, "items", l);
                self.skip(36)?;
            }
            // a line's head (148 bytes), a character (24 bytes, 12, the UTF-16 unit), a custom
            // property (24 bytes, 12, u32, its two names, its runs, u32, value, string)
            "moTextDataLineHead_c" if self.v2017() => self.skip(148)?,
            "moTextDataChar_c" if self.v2017() => self.skip(24 + 12 + 2)?,
            "moTextDataCustomProperty_c" if self.v2017() => {
                self.skip(24 + 12 + 4)?;
                let a = self.str()?;
                self.put(id, "name", a);
                self.str()?;
                let l = self.object()?;
                self.put(id, "runs", l);
                self.skip(4)?;
                let v = self.str()?;
                self.put(id, "value", v);
                self.str()?;
            }
            // a sketch point on a model edge: 20 bytes, the edge's name
            "moSkIntersectInfo_c" => {
                self.skip(20)?;
                let s = self.str()?;
                self.put(id, "name", s);
            }
            "sgExtEnt_c" => {
                let r = self.object()?;
                self.put(id, "ref", r);
            }
            // a sweep's circle (a model edge, its profile's): the entity, then bytes up to the
            // next object
            "moCircleRef_w" => {
                let e = self.object()?;
                self.put(id, "ent", e);
                if let Some(k) = (0..400).find(|&k| self.object_starts_at(self.p + k, false)) {
                    self.skip(k)?;
                }
            }
            // a plane constraint's line or plane (2016): the entity, then bytes up to the next
            // object (a version block, the line's ends, …)
            "moTempAxisRef_w" | "moPlaneRef_w"
                if self.early_node()
                    && (self.inside("moConstraintCoincLinePerpPlaneRefplaneData_c")
                        || self.inside("moConstraintCoincTwoLinesRefplaneData_c")) =>
            {
                let e = self.object()?;
                self.put(id, "ent", e);
                if let Some(k) = (0..240).find(|&k| self.object_starts_at(self.p + k, false)) {
                    self.skip(k)?;
                }
            }
            // (an axis's plane or point, 2025: the entity, then a block, the version and the
            // geometry up to the next object, no class defined on the way)
            "moPlaneRef_w" | "moPointRef_w" | "moLineRef_w"
                if !legacy
                    && self.version >= 18000
                    && self
                        .objects
                        .iter()
                        .rev()
                        .take(400)
                        .any(|o| o.class.ends_with("AxisData_c") && o.end == o.at) =>
            {
                let e = self.object()?;
                self.put(id, "ent", e);
                let k = (0..400)
                    .find(|&k| self.object_starts_at(self.p + k, false))
                    .filter(|&k| crate::archive::class_defs_in(&self.b[self.p..self.p + k]).is_empty())
                    .ok_or(ArchiveError::Other { message: "axis reference: no next object".into(), at: self.p })?;
                self.skip(k)?;
            }
            // (a plane in an assembly's context, 2017: as a line's)
            // (and an extrude's end at a vertex, 2020)
            "moSketchExtRef_w" | "moTempAxisRef_w" | "moLineRef_w" | "moPlaneRef_w"
            | "moPointRef_w"
                if (class != "moPlaneRef_w"
                    || self.v2017()
                    || self.inside("moDirectionSpec_c")
                    || ((11000..12000).contains(&self.version)
                        && (self.inside("moICE_c") || self.inside("moExtrusion_c"))))
                    && (class != "moPointRef_w"
                        || self.inside("moICE_c")
                        || self.inside("moExtrusion_c")) =>
            {
                let e = self.object()?;
                let edge = self.class_of(&e) == Some("moCompEdge_c");
                // (a face or edge met in an assembly's context: its own component is one of
                // the assembly's)
                let in_context = match &e {
                    Val::Obj(i) | Val::Ref(i) => self
                        .get(*i)
                        .and_then(|o| o.get("comp").cloned())
                        .is_some_and(|c| self.class_of(&c) == Some("moContextChainComponent_c")),
                    _ => false,
                };
                self.put(id, "ent", e);
                if edge {
                    self.skip(6)?;
                }
                // (then the geometry in the assembly: bytes before the version block (its
                // version at 34, the file's), and the entity's line or axis between the block
                // and its name)
                if in_context && class != "moLineRef_w" && !legacy && self.version != 0 {
                    // (a plane's own context component, 2020, before the frames)
                    if let Some(k) = (0..16).find(|&k| {
                        self.class_at(self.p + k)
                            .is_some_and(|c| c == "moContextChainComponent_c")
                    }) {
                        self.skip(k)?;
                        let c = self.object()?;
                        self.put(id, "context", c);
                    }
                    let v = self.version.to_le_bytes();
                    // (two frames before it, 2020: a silhouette vertex's, a plane's)
                    let frames = self.version >= 13000
                        && (0..48).any(|k| {
                            let q = (self.p + k).saturating_sub(8);
                            self.b.get(q..q + 4) == Some(&[0, 1, 0, 1][..])
                        });
                    let reach = if frames { 320 } else { 200 };
                    let window = &self.b[self.p..self.b.len().min(self.p + reach)];
                    // (or an earlier version, the other part's: 8000 in a 2019 part's edge from
                    // a 2015 part)
                    let own = self.version;
                    let earlier = |w: &[u8]| {
                        let x = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                        x % 1000 == 0 && (3000..own).contains(&x)
                    };
                    if let Some(q) = (34..window.len().saturating_sub(4))
                        .find(|&q| window[q..q + 4] == v)
                        .or_else(|| {
                            (34..window.len().saturating_sub(4)).find(|&q| {
                                earlier(&window[q..q + 4])
                                    && window[q..].windows(3).take(160).any(|w| w == [0xff, 0xfe, 0xff])
                            })
                        })
                    {
                        let at = self.p + q - 34;
                        self.put(id, "version", self.version);
                        self.skip(at + 52 - self.p)?;
                        if self.class_at(self.p).is_some_and(|c| c.ends_with("BackedUpData_c")) {
                            let b = self.object()?;
                            self.put(id, "backup", b);
                            return Ok(());
                        }
                        let names = &self.b[self.p..self.b.len().min(self.p + 160)];
                        if let Some(k) = names.windows(3).position(|w| w == [0xff, 0xfe, 0xff]) {
                            self.skip(k)?;
                            let s = self.str()?;
                            self.put(id, "name", s);
                            return Ok(());
                        }
                    }
                }
                // (a vertex: a version block, bytes, then the point, two doubles)
                let v = self.version.to_le_bytes();
                if class == "moPointRef_w"
                    && let Some(q) =
                        (34..80).find(|&q| self.b.get(self.p + q..self.p + q + 4) == Some(&v[..]))
                {
                    self.skip(q + 24)?;
                    let pt = vec![Val::from(self.f64()?), Val::from(self.f64()?)];
                    self.put(id, "point", pt);
                    return Ok(());
                }
                if class != "moLineRef_w" {
                    self.ext_ref_tail(id)?;
                } else {
                    // the revolve axis: a version block, bytes, seven doubles (the line's length
                    // first), a byte
                    // (8 bytes fewer in 2016, a block of two marks: the length after which, past
                    // the doubles and the byte, an object starts)
                    let own = if legacy { 34 + 8 } else { 52 + 6 };
                    let k = if legacy
                        || !self.early_node()
                        || self.object_starts_at(self.p + own + 57, false)
                    {
                        own
                    } else {
                        [own - 8, own - 4, own + 4]
                            .into_iter()
                            .find(|&k| self.object_starts_at(self.p + k + 57, false))
                            .unwrap_or(own)
                    };
                    self.skip(k)?;
                    let mut v = Vec::new();
                    for _ in 0..7 {
                        v.push(Val::from(self.f64()?));
                    }
                    self.put(id, "v", v);
                    self.skip(1)?;
                }
            }
            "moCompSketchEntHandle_c" => {
                let c = self.object_as("@comp")?;
                self.put(id, "comp", c);
                let f = self.u32()?;
                self.put(id, "feature", f);
                let s = self.u32()?;
                self.put(id, "stamp", s);
                let h = self.object()?;
                self.put(id, "handle", h);
                self.skip(10)?;
            }
            // (a 2023 sketch's converted edges in Config-0 have no names)
            "moPointBackedUpData_c" => {
                let p = self.vec3()?;
                self.put(id, "p", p);
                let n = self.object()?;
                self.put(id, "next", n);
                let named = |r: &Self| r.b.get(r.p + 4..r.p + 7) == Some(&[0xff, 0xfe, 0xff][..]);
                if !self.config0 || named(self) {
                    self.skip(4)?;
                    let s = self.str()?;
                    self.put(id, "name", s);
                } else {
                    // (up to 4 zero bytes: fewer before an arc's centre)
                    let z = (0..4).take_while(|&k| self.b.get(self.p + k) == Some(&0)).count();
                    self.skip(z)?;
                }
            }
            "moLineBackedUpData_c" => {
                let p = self.object()?;
                self.put(id, "p", p);
                let named = |r: &Self| r.b.get(r.p + 2..r.p + 5) == Some(&[0xff, 0xfe, 0xff][..]);
                if !self.config0 || named(self) {
                    self.skip(2)?;
                    let s = self.str()?;
                    self.put(id, "name", s);
                } else {
                    // (up to 2 zero bytes)
                    let z = (0..2).take_while(|&k| self.b.get(self.p + k) == Some(&0)).count();
                    self.skip(z)?;
                }
            }
            "moArcBackedUpData_c" => {
                let p = self.object()?;
                self.put(id, "p", p);
                // (in Config-0, u32 1 before the centre)
                if self.config0
                    && !self.object_starts_at(self.p, true)
                    && let Some(k) = (1..=8).find(|&k| self.object_starts_at(self.p + k, false))
                {
                    self.skip(k)?;
                }
                let c = self.object()?;
                self.put(id, "centre", c);
                // (no name in a 2023 sketch's converted arc in Config-0: the next edge follows
                // within a few bytes)
                let named = self.b.get(self.p + 7..self.p + 10) == Some(&[0xff, 0xfe, 0xff][..]);
                // (nor in a 2020 tree's: the sketch entity it became follows)
                if !named
                    && (self.config0 || (13000..15000).contains(&self.version))
                    && let Some(k) = (0..=7).find(|&k| self.object_starts_at(self.p + k, false))
                {
                    return self.skip(k);
                }
                self.skip(7)?;
                let s = self.str()?;
                self.put(id, "name", s);
            }
            // ---- features that make or change a body ----
            // (a cut written as its own class: as an extrude)
            "moExtrusion_c" | "moICE_c" | "moCut_c"
                if class != "moCut_c" || (!legacy && self.version >= 11000) =>
            {
                self.feature(id)?;
                self.body_header(id, false)?;
                self.body_tail(id)?;
                let is_end =
                    |r: &Self, at: usize| r.class_at(at).is_some_and(|c| c == "moEndSpec_c");
                if is_end(self, self.p + 2)
                    || self.unnamed_preloaded().is_some()
                    || self
                        .class_at(self.p)
                        .is_some_and(|c| c == "moPMarkRecord_c")
                {
                    let spec = self.object_as("moPMarkRecord_c")?;
                    self.put(id, "spec", spec);
                }
                // some files (a 2023 part) write no feature data here, and other fields
                // before the end condition: found by its class
                if !is_end(self, self.p) {
                    let n = (0..=200).find(|&n| is_end(self, self.p + n)).ok_or(
                        ArchiveError::Other {
                            message: "extrude: no end condition ahead".into(),
                            at: self.p,
                        },
                    )?;
                    if !crate::archive::class_defs_in(&self.b[self.p..self.p + n]).is_empty() {
                        return self.err("extrude: a class definition before the end condition");
                    }
                    self.skip(n)?;
                }
                let e = self.object()?;
                self.put(id, "end_spec", e);
                // (up to a vertex: the vertex)
                if !legacy && self.class_at(self.p).is_some_and(|c| c == "moPointRef_w") {
                    let v = self.object()?;
                    self.put(id, "end_vertex", v);
                }
                // u8 flag; when set, u16, u32 1 and 36 bytes, or (an end at a face picked in
                // an assembly's context, 2020) u16 and the face
                let flag = self.u8()?;
                self.put(id, "flag", flag);
                if flag != 0 && !legacy && self.object_starts_at(self.p + 2, false) {
                    self.skip(2)?;
                    let f = self.object()?;
                    self.put(id, "end_face", f);
                    // (2018: more faces, each after its geometry's bytes as u8 1, u16 1 and the
                    // reference)
                    let more_at = |r: &Self, k: usize| {
                        r.b.get(r.p + k..r.p + k + 3) == Some(&[1, 1, 0][..])
                            && r.class_at(r.p + k + 3).is_some_and(|c| c.ends_with("Ref_w"))
                    };
                    let mut more = Vec::new();
                    while (11000..12000).contains(&self.version)
                        && let Some(k) = (0..200).find(|&k| more_at(self, k))
                        && crate::archive::class_defs_in(&self.b[self.p..self.p + k]).is_empty()
                    {
                        self.skip(k + 3)?;
                        more.push(self.object()?);
                    }
                    if !more.is_empty() {
                        self.put(id, "end_faces_more", more);
                    }
                    // (then the face's geometry in the assembly and a compressed copy of it,
                    // up to the start condition: found by its class, with no class defined on
                    // the way)
                    let from_at = |r: &Self, q: usize| {
                        r.class_at(q).is_some_and(|c| c == "moFromEndSpec_c")
                    };
                    if let Some(q) = (self.p..self.b.len().min(self.p + 4000)).find(|&q| from_at(self, q))
                        && crate::archive::class_defs_in(&self.b[self.p..q]).is_empty()
                    {
                        self.skip(q - self.p)?;
                        let from = self.object()?;
                        self.put(id, "from", from);
                        return Ok(());
                    }
                } else if flag != 0 {
                    // (an end at a face whose class isn't known here, 2023: the start
                    // condition found by its class, no class defined on the way)
                    let from_at = |r: &Self, q: usize| {
                        r.class_at(q).is_some_and(|c| c == "moFromEndSpec_c")
                    };
                    if !legacy
                        && (self.version >= 16000 || std::env::var_os("CADRS_SW_AB").is_some())
                        && !self.object_starts_at(self.p + 2, false)
                        && self.peek_u16_at(self.p + 2) & 0x8000 != 0
                        && let Some(q) = (self.p + 44..self.b.len().min(self.p + 4000))
                            .find(|&q| from_at(self, q))
                        && crate::archive::class_defs_in(&self.b[self.p..q]).is_empty()
                    {
                        self.skip(q - self.p)?;
                        let from = self.object()?;
                        self.put(id, "from", from);
                        return Ok(());
                    }
                    let x = self.bytes(42)?;
                    self.put(id, "flag_data", Val::Bytes(x));
                }
                let x6 = self.bytes(19)?;
                self.put(id, "x6", Val::Bytes(x6));
                let x7 = self.u32()?;
                self.put(id, "x7", x7);
                // 4 bytes in 2011 and up to 2016, 8 from 2017
                self.skip(if legacy || self.early_node() { 4 } else { 8 })?;
                // (38 bytes more in a 2020 part, zeros and a 1: the start condition found by
                // its class, past small bytes only)
                let from_at = |r: &Self, k: usize| {
                    r.class_at(r.p + k).is_some_and(|c| c == "moFromEndSpec_c")
                };
                if !legacy
                    && !from_at(self, 0)
                    && let Some(k) = (1..=64).find(|&k| from_at(self, k))
                    && self.b[self.p..self.p + k].iter().all(|&x| x < 0x10)
                {
                    self.skip(k)?;
                }
                let from = self.object()?;
                self.put(id, "from", from);
            }
            // where an extrude starts: u32 type; 0 (the sketch plane): 28 bytes; otherwise the
            // face or surface it starts from, then data not decoded up to the next feature
            // a body scaled: the node, its feature-data record (found by its tag), u32, the
            // three factors (the first the uniform factor, the others 1 in every part seen),
            // then the rest up to the next feature
            "moScale_c" => {
                self.feature(id)?;
                let k = self
                    .pre
                    .iter()
                    .filter(|(_, v)| **v == "moPMarkRecord_c")
                    .map(|(k, _)| *k)
                    .min()
                    .or(self.mark_class);
                let Some(k) = k else {
                    return self.err("scale: no feature-data class to find its record by");
                };
                let tag = [(k & 0xff) as u8, 0x80 | (k >> 8) as u8];
                let reach = &self.b[..self.b.len().min(self.p + 4000)];
                let Some(q) = crate::container::find_at(reach, &tag, self.p) else {
                    return self.err("scale: no feature-data record ahead");
                };
                if !crate::archive::class_defs_in(&self.b[self.p..q]).is_empty() {
                    return self.err("scale: a class definition before its record");
                }
                self.skip(q - self.p)?;
                let spec = self.object_as("moPMarkRecord_c")?;
                self.put(id, "spec", spec);
                self.skip(4)?;
                let f = vec![
                    Val::from(self.f64()?),
                    Val::from(self.f64()?),
                    Val::from(self.f64()?),
                ];
                self.put(id, "factors", f);
                self.skip_to_next_feature(4000)?;
            }
            // a mirrored part's base body: the node; the body is in `Config-N-StockBodies`
            "moMirrorStock_c" => {
                self.feature(id)?;
                self.skip_to_next_feature(200_000)?;
            }
            "moFromEndSpec_c" => {
                let t = self.peek_u32_at(self.p);
                if t == 0 {
                    let x = self.bytes(32)?;
                    self.put(id, "x0", Val::Bytes(x));
                    // (from 2023 a u32 −1 after them: up to 2022 its 32 bytes end with it)
                    // (on from 2025; for 2023-2024 behind CADRS_SW_AB: it reads 1759e569 and
                    // d2f7f9bd whole, but 951f2bc1 and 2f121983 then stop sooner on later
                    // misreads and no longer rebuild, and no part gains a rebuild)
                    if (self.version >= 16000 || std::env::var_os("CADRS_SW_AB").is_some())
                        && !legacy
                        && self.version >= 16000
                        && self.peek_u32_at(self.p) == u32::MAX
                    {
                        self.skip(4)?;
                    }
                } else {
                    self.skip(4)?;
                    self.put(id, "type", t);
                    let f = self.object()?;
                    self.put(id, "face", f);
                    self.skip_to_next_feature(4000)?;
                }
            }
            // a face picked as a reference: the face component; the rest is read by the owner
            "moSingleFaceRef_w" => {
                let f = self.object_as("moCompFace_c")?;
                self.put(id, "ent", f);
            }
            // (2019–2020: u32, 8 bytes, the centre, u32 k and k × (object, u32, 12 bytes), u32)
            "moBBoxCenterData_c" if (9000..14000).contains(&self.version) => {
                self.skip(4 + 8)?;
                let c = self.vec3()?;
                self.put(id, "centre", c);
                let k = self.u32()?;
                let mut of = Vec::new();
                for _ in 0..k.min(1000) {
                    of.push(self.object()?);
                    self.skip(4 + 12)?;
                }
                self.put(id, "of", of);
                self.skip(4)?;
            }
            "moBBoxCenterData_c" => {
                self.skip(4)?;
                let c = self.vec3()?;
                self.put(id, "centre", c);
                let d = self.f64()?;
                self.put(id, "diagonal", d);
                // (2024 on, a feature's profile box: 6 or 8 zero bytes, u16 n and n codes
                // 1000xx, 4 bytes, then its owner)
                let short = |r: &Self, z: usize| {
                    let n = usize::from(r.peek_u16_at(r.p + z));
                    ((1..=8).contains(&n)
                        && (100_000..100_100).contains(&r.peek_u32_at(r.p + z + 2))
                        && r.b.get(r.p..r.p + z).is_some_and(|b| b.iter().all(|&x| x == 0)))
                    .then_some(n)
                };
                if !legacy
                    && self.version >= 17000
                    && let Some((z, n16)) = [8, 6].into_iter().find_map(|z| short(self, z).map(|n| (z, n)))
                {
                    self.skip(z + 2 + 4 * n16 + 4)?;
                    let o = self.object()?;
                    self.put(id, "owner", o);
                    return Ok(());
                }
                self.skip(8)?;
                let n = self.u32()?;
                self.skip(4 * n as usize)?;
                self.skip(2)?;
                if self.b.get(self.p..self.p + 3) == Some(&[0xff, 0xfe, 0xff][..]) {
                    self.str()?;
                    self.skip(6)?;
                }
                let o = self.object()?;
                self.put(id, "owner", o);
            }
            // the data object every feature carries (class from Config-0)
            // the feature data: u32 at +0 is the partition mark set after the feature (named
            // `version` here), u32 form, u32 form word, …
            "moPMarkRecord_c" => {
                let v = self.u32()?;
                self.put(id, "version", v);
                if legacy {
                    self.skip(58)?;
                } else if self.early_node()
                    && self.peek_u32_at(self.p + 44) > 10_000
                    && self.peek_u32_at(self.p + 40) < 1000
                {
                    // (some 2016 records: 36 bytes, u32, u32 n and n × (u32, u32), 22 bytes)
                    self.skip(36 + 4)?;
                    let n = self.u32()?;
                    self.skip(8 * n.min(10_000) as usize + 22)?;
                } else if self.v2017()
                    && self.peek_u32_at(self.p + 44) > 10_000
                    && (1..1000).contains(&self.peek_u32_at(self.p + 40))
                {
                    // (some 2017 records too, and in an imported body n objects, its faces'
                    // components, then 14 bytes)
                    self.skip(36 + 4)?;
                    let n = self.u32()?;
                    if self.peek_u16() & 0x8000 != 0 {
                        for _ in 0..n {
                            self.object()?;
                        }
                        self.skip(14)?;
                    } else {
                        self.skip(8 * n.min(10_000) as usize + 22)?;
                    }
                } else {
                    // 44 bytes, u32 n and n entries (u32 kind, a string), 14 bytes. In an
                    // imported body the entries are objects (its faces' components), after 40
                    // bytes in some 2019-2024 parts
                    let n40 = self.peek_u32_at(self.p + 40);
                    let at40 = self.inside("moBaseBody_c")
                        && (1..100_000).contains(&n40)
                        && self.peek_u16_at(self.p + 44) & 0x8000 != 0
                        && self.peek_u32_at(self.p + 44) > 100_000;
                    self.skip(if at40 { 40 } else { 44 })?;
                    let n = self.u32()?;
                    let t = self.peek_u16();
                    let objects = n > 0 && t & 0x8000 != 0;
                    let mut guids = false;
                    for _ in 0..n {
                        if objects {
                            self.object()?;
                            // (each with its body's GUID, in some 2019-2024 parts; where the
                            // component's face read a few bytes long or short, within 16)
                            let guid = |r: &Self, q: usize| {
                                r.b.get(q..q + 4) == Some(&[0xff, 0xfe, 0xff, 0x24][..])
                            };
                            let here = self.p;
                            let mut qs: Vec<usize> =
                                (here.saturating_sub(16)..=here + 16).collect();
                            qs.sort_by_key(|&q| q.abs_diff(here));
                            if let Some(q) = qs.into_iter().find(|&q| guid(self, q)) {
                                self.p = q;
                                self.str()?;
                                guids = true;
                            }
                        } else {
                            self.u32()?;
                            self.str()?;
                        }
                    }
                    // (after the components with GUIDs: u32 1, u32 kind and the body's GUID)
                    if objects
                        && self.peek_u32_at(self.p) == 1
                        && self.b.get(self.p + 8..self.p + 12) == Some(&[0xff, 0xfe, 0xff, 0x24][..])
                    {
                        self.skip(8)?;
                        self.str()?;
                    }
                    // (14 bytes; after GUIDs 14 to 24, up to the imported body's empty string)
                    let empty = |r: &Self, q: usize| {
                        r.b.get(q..q + 4) == Some(&[0xff, 0xfe, 0xff, 0x00][..])
                    };
                    let k = if guids {
                        (14..=24).find(|&k| empty(self, self.p + k)).unwrap_or(14)
                    } else {
                        14
                    };
                    self.skip(k)?;
                }
            }
            "moPerBodyChooserData_c" | "moPerBodyChooserDataWithFileName_c" => {
                let n = self.u16()?;
                let mut f = Vec::new();
                for i in 0..n {
                    // (2019: a face's name can end 2 bytes before the length its tail took)
                    let face = |r: &Self, at: usize| r.class_at(at).is_some_and(|c| c == "moFaceRef_c");
                    if i > 0
                        && (12000..13000).contains(&self.version)
                        && !face(self, self.p)
                        && face(self, self.p - 2)
                    {
                        self.p -= 2;
                    }
                    f.push(self.object_as("moFaceRef_c")?);
                }
                self.put(id, "faces", f);
            }
            "moFaceRef_c" | "moEdgeRef_c" | "moVertexRef_c" => self.topo_ref(id, class)?,
            // a vertex of a silhouette edge (a sketch converting a body's outline): named as a
            // vertex is
            "moSilhVertexRef_c" => self.topo_ref(id, "moVertexRef_c")?,
            // a model vertex: component, u8, its name, u32 1, its position (metres)
            "moCompVertex_c" | "moCompSilhVertex_c" => {
                let c = self.object_as("@comp")?;
                self.put(id, "comp", c);
                self.skip(1)?;
                let v = if class == "moCompSilhVertex_c" {
                    self.object_as("moSilhVertexRef_c")?
                } else {
                    self.object_as("moVertexRef_c")?
                };
                self.put(id, "vertex", v);
                // (a silhouette vertex in Config-0: the faces it lies on, then the reference's
                // version block)
                let face_at =
                    |r: &Self, k: usize| r.class_at(r.p + k).is_some_and(|c| c == "moFaceRef_c");
                // (the vertex's tail can read 2 bytes into the first face)
                // (and in the tree, a 2020 part's: then the faces' context in the assembly)
                let silh = class == "moCompSilhVertex_c" && !legacy && (self.config0 || self.version >= 13000);
                if silh
                    && !face_at(self, 0)
                    && let Some(d) = (1..=12).find(|&d| {
                        self.p >= d && self.class_at(self.p - d).is_some_and(|c| c == "moFaceRef_c")
                    })
                {
                    self.p -= d;
                }
                if silh
                    && let Some(k) = (0..=4).find(|&k| face_at(self, k))
                {
                    self.skip(k)?;
                    let mut faces = Vec::new();
                    while face_at(self, 0) {
                        faces.push(self.object()?);
                        if let Some(k) = (1..=16).find(|&k| face_at(self, k))
                            && self.b[self.p..self.p + k].iter().all(|&x| x == 0 || x == 0x10 || x == 0x27)
                        {
                            self.skip(k)?;
                        }
                    }
                    self.put(id, "faces", faces);
                    let ctx = |r: &Self, k: usize| {
                        r.class_at(r.p + k)
                            .is_some_and(|c| c == "moContextChainComponent_c")
                    };
                    if !self.config0
                        && let Some(k) = (0..64).find(|&k| ctx(self, k))
                    {
                        self.skip(k)?;
                        let c = self.object()?;
                        self.put(id, "comp", c);
                    }
                    return Ok(());
                }
                // (a vertex in Config-0, 2022: no position; the reference's version block, three
                // i32 −12345, follows within a few bytes)
                const THREE: [u8; 12] = [
                    0xc7, 0xcf, 0xff, 0xff, 0xc7, 0xcf, 0xff, 0xff, 0xc7, 0xcf, 0xff, 0xff,
                ];
                if self.config0
                    && crate::container::find(&self.b[..self.b.len().min(self.p + 64)], &THREE, self.p)
                        .is_some()
                {
                    return Ok(());
                }
                // (a 2019 sketch's reference to a model vertex: u16, then the reference's
                // version block at once, its two i32 −12345 18 bytes on; no position)
                const TWO: [u8; 8] = [0xc7, 0xcf, 0xff, 0xff, 0xc7, 0xcf, 0xff, 0xff];
                if (9000..13000).contains(&self.version)
                    && self.b.get(self.p + 20..self.p + 28) == Some(&TWO[..])
                {
                    self.skip(2)?;
                    return Ok(());
                }
                self.skip(4)?;
                let p = self.vec3()?;
                self.put(id, "position", p);
            }
            // ---- how a face is named ----
            // (a sheet-metal part's thin closing face, bend end, unbent and radiated faces: as an
            // end face)
            "moEndFaceSurfIdRep_c"
            | "moThinClosingSurfIdRep_c"
            | "moBendEndSurfIdRep_c"
            | "moUnBendSurfIdRep_c"
            | "moRadiateSurfIdRep_c"
            | "moSweepSideSurfIdRep_c" => {
                self.rep_head(id)?;
                let e = self.u32()?;
                self.put(id, "end", e);
                let b = self.u32()?;
                self.put(id, "b", b);
                self.child(id)?;
            }
            "moFromSktEntSurfIdRep_c" => {
                self.rep_head(id)?;
                let e = self.u32()?;
                self.put(id, "entity", e);
                self.child(id)?;
            }
            // edges named through other features (a split's bodies, 2013-2026): the head, a
            // few u32 (none in a derived one), then the chain
            "moDerivedEdgeIdRep_c" | "moBottomEdgeIdRep_c" | "moSegmEdgeIdRep_c"
            | "moRadiateEdgeIdRep_c" => {
                self.rep_head(id)?;
                self.ints_to_object(id, 4)?;
                self.child(id)?;
            }
            // a sheet-metal feature's face offset by the thickness (2019 sheet metal: a base
            // flange's, a cut's): the feature, which of its faces, then the chain
            // a hole wizard's face (a 2023 part's): the hole feature, which of its faces, u32,
            // then the chain
            "moWzdHoleSurfIdRep_c" => {
                self.rep_head(id)?;
                let f = self.u32()?;
                self.put(id, "face", f);
                let b = self.u32()?;
                self.put(id, "b", b);
                self.child(id)?;
            }
            "moThinOffsetSurfIdRep_c" => {
                self.rep_head(id)?;
                let s = self.u32()?;
                self.put(id, "side", s);
                self.child(id)?;
            }
            "moFromSktEnt3IntSurfIdRep_c" => {
                self.rep_head(id)?;
                let ints = vec![
                    Val::from(self.i32()?),
                    Val::from(self.i32()?),
                    Val::from(self.i32()?),
                ];
                self.put(id, "ints", ints);
                if self.pat_rep {
                    self.pat_rep = false;
                    let inst = vec![Val::from(self.u32()?), Val::from(self.u32()?)];
                    self.put(id, "instance", inst);
                }
                self.child(id)?;
            }
            // a face of a mirror's copy: context, the mirror, the seed face's chain
            // (and a copied face's, 2025: the same)
            "moMirPatternSurfIdRep_c" | "moCopySurfIdRep_c" => {
                self.rep_head(id)?;
                self.child(id)?;
            }
            // a derived one (cadmpeg's sldprt.md §2): one child, then a u32 (so the child is
            // read here, not by the chain reader)
            "moDerivedSurfIdRep_c" => {
                self.rep_head(id)?;
                let saved = self.chain_depth.take();
                let c = self.rep_object();
                self.chain_depth = saved;
                self.put(id, "child", c?);
                let a = self.u32()?;
                self.put(id, "a", a);
            }
            // an indirect one (cadmpeg's sldprt.md §2: one child), with a u32 before its
            // child in a 2025 part
            "moIndirectSurfIdRep_c" => {
                self.rep_head(id)?;
                if !self.legacy
                    && self.peek_u16() != 0xffff
                    && self.peek_u16_at(self.p + 4) == 0xffff
                    && self.class_at(self.p + 4).is_some()
                {
                    let a = self.u32()?;
                    self.put(id, "a", a);
                }
                self.child(id)?;
            }
            "moCirPatternSurfIdRep2_c" | "moLPatternSurfIdRep_c" | "moCirPatternSurfIdRep_c" => {
                self.rep_head(id)?;
                self.pat_rep = true;
                let c = self.object();
                self.pat_rep = false;
                self.put(id, "child", c?);
            }
            "moEndFace3IntSurfIdRep_c" => {
                self.rep_head(id)?;
                let e = self.u32()?;
                self.put(id, "end", e);
                let b = self.u32()?;
                self.put(id, "b", b);
                let c = self.i32()?;
                self.put(id, "c", c);
                self.child(id)?;
            }
            "moSurfaceIdRep_c" => {
                self.rep_head(id)?;
                let k = self.surf_reps.take().unwrap_or(1);
                let items = self.objects_n(k)?;
                self.put(id, "items", items);
                let n = self.u16()?;
                let e = self.objects_n(n.into())?;
                self.put(id, "edges", e);
            }
            // (an edge of a wire body, a helix: as a fillet's face, the context, the feature
            // and an index)
            "moFilletSurfIdRep_c" | "moWireEdgeIdRep_c" => {
                self.rep_head(id)?;
                let a = self.u32()?;
                self.put(id, "a", a);
                // (a 2024 fillet face's: then the chain, as the other reps)
                if class == "moFilletSurfIdRep_c" && !self.legacy && (17000..18000).contains(&self.version) {
                    self.child(id)?;
                }
            }
            "moFR_c" => {
                let e = self.object_as("moExtObject_c")?;
                self.put(id, "ext", e);
                let f = self.u32()?;
                self.put(id, "feature", f);
                let s = self.u32()?;
                self.put(id, "stamp", s);
            }
            "moExtObject_c" => {
                self.object()?;
                self.object()?;
                self.skip(3)?;
                let s = self.u32()?;
                self.put(id, "stamp", s);
                if legacy {
                    self.str()?;
                    self.skip(16)?;
                } else if self.early_node() {
                    // up to 2016: the path, 17 bytes, the configuration's name, 12 bytes (no
                    // path in 2015)
                    if self.version >= 9000 {
                        let path = self.str()?;
                        self.put(id, "path", path);
                    }
                    self.skip(17)?;
                    let c = self.str()?;
                    self.put(id, "config", c);
                    self.skip(12)?;
                    return Ok(());
                } else {
                    let path = self.str()?;
                    self.put(id, "path", path);
                    self.str()?;
                    self.str()?;
                    // 18 bytes before the configuration's name; 16 in a 2019 part
                    let name = |r: &Self, k: usize| {
                        r.b.get(r.p + k..r.p + k + 3) == Some(&[0xff, 0xfe, 0xff][..])
                    };
                    // (17 in a 2020 part)
                    let k = [18, 16, 17, 19, 15, 20, 14]
                        .into_iter()
                        .find(|&k| name(self, k))
                        .unwrap_or(18);
                    self.skip(k)?;
                }
                let c = self.str()?;
                self.put(id, "config", c);
                // 12 bytes; 16 in a 2023 part's Config-0, where its face reference's stamp (as
                // the file's own) comes 4 bytes later
                let near = |v: u32| v != 0 && v >> 24 == s >> 24;
                // (and in a 2025 features stream)
                // (or, 2025, where the face reference's two u32 after 16 bytes end where an
                // object starts and after 12 don't)
                let obj_after = |r: &Self, k: usize| r.object_starts_at(r.p + k + 8, false);
                // (and a 2023-2024 part's features stream, where the 16 are zeros)
                let zeros16 = self
                    .b
                    .get(self.p..self.p + 16)
                    .is_some_and(|z| z.iter().all(|&x| x == 0));
                let stamp_at_20 = (self.config0
                    || self.version >= 18000
                    || (self.version >= 16000 && zeros16))
                    && !near(self.peek_u32_at(self.p + 16))
                    && near(self.peek_u32_at(self.p + 20));
                let object_at_16 = !self.config0
                    && self.version >= 18000
                    && !obj_after(self, 12)
                    && obj_after(self, 16);
                let k = if stamp_at_20 || object_at_16 { 16 } else { 12 };
                self.skip(k)?;
            }
            "moCStringHandle_c" => {
                let s = self.str()?;
                self.put(id, "s", s);
            }
            // a spline relation's helper: two f64, u16
            "sgDimEntityHelpData_c" => {
                let a = self.f64()?;
                let b = self.f64()?;
                self.put(id, "t", vec![Val::from(a), Val::from(b)]);
                self.skip(2)?;
            }
            // a component met in the context of an assembly (a sketch's reference to geometry of
            // another part there): u16 2, the chain of assemblies down to it (or a reference
            // to one read before), u32, 10 bytes; then, for a face's or edge's own
            // component, a component's fields up to its tail (16 × ff and the version's bytes)
            "moContextChainComponent_c" if !legacy && self.version >= 10000 => {
                self.skip(2)?;
                let mut chain = Vec::new();
                while self
                    .class_at(self.p)
                    .is_some_and(|c| c == "moReferenceChain_c" || c == "moExtFeatureList_c")
                {
                    chain.push(self.object()?);
                }
                // (or a reference to a chain already read)
                if chain.is_empty() && !self.object_starts_at(self.p, true) {
                    chain.push(self.object()?);
                }
                self.put(id, "chain", chain);
                self.skip(4 + 10)?;
                let ff = [0xffu8; 16];
                let window = &self.b[self.p..self.b.len().min(self.p + 64)];
                if let Some(k) = window.windows(16).position(|w| w == ff) {
                    self.skip(k + self.comp_tail())?;
                }
            }
            // u16 (0 in those seen)
            "moReferenceChain_c" => self.skip(2)?,
            // u16 n, u16, then the n assemblies (or the part) of the chain, outermost first;
            // u32, the configuration's name, u32
            "moExtFeatureList_c" => {
                let n = self.u16()?;
                self.skip(2)?;
                let items = self.objects_n(n.into())?;
                self.put(id, "items", items);
                self.skip(4)?;
                let config = self.str()?;
                self.put(id, "config", config);
                self.skip(4)?;
            }
            // one link of the chain: its file, its name, 3 bytes, a stamp, four strings, i32 −1,
            // 5 bytes, the instance's name, u16, i32 −1
            "moExtFeature_c" => {
                let path = self.object()?;
                self.put(id, "path", path);
                let name = self.object()?;
                self.put(id, "name", name);
                self.skip(3)?;
                let stamp = self.u32()?;
                self.put(id, "stamp", stamp);
                // (three strings in 2017 and some 2019 parts, four in others: as many as
                // there are, up to four)
                for i in 0..4 {
                    if i == 3 && self.b.get(self.p..self.p + 3) != Some(&[0xff, 0xfe, 0xff][..]) {
                        break;
                    }
                    self.str()?;
                }
                self.skip(4 + 5)?;
                let inst = self.object()?;
                self.put(id, "instance", inst);
                self.skip(2 + 4)?;
            }
            "moPLineProjIdRep_c" => {
                self.rep_head(id)?;
                let i = self.object()?;
                self.put(id, "items", vec![i]);
            }
            "moPLineSurfIdRep_c" => {
                self.rep_head(id)?;
                let k = if self.objects[id].get("ctx") == Some(&Val::Null) {
                    4
                } else {
                    2
                };
                let items = self.objects_n(k)?;
                self.put(id, "items", items);
            }
            // (an edge named the same way: a 2022 part's)
            "moSimpleSurfIdRep_c" | "moSimpleEdgeIdRep_c" => {
                self.rep_head(id)?;
                let a = self.u32()?;
                self.put(id, "a", a);
                if self.objects[id].get("ctx") == Some(&Val::Null) {
                    self.child(id)?;
                }
            }
            "moSegmRightTrimEdgeIdRep_c" | "moSegmLeftTrimEdgeIdRep_c" => {
                self.rep_head(id)?;
                let e = self.u32()?;
                self.put(id, "entity", e);
                self.skip(4)?;
            }
            // ---- end conditions and dimensions ----
            "moEndSpec_c" => {
                let x = self.bytes(24)?;
                self.put(id, "x0", Val::Bytes(x));
                let d = self.object()?;
                self.put(id, "dim", d);
                let d2 = self.object()?;
                self.put(id, "dim2", d2);
            }
            // (60 bytes fewer in 2015, version 8000)
            "moDisplayDistanceDim_c" => {
                let v2015 = self.version != 0 && self.version < 9000;
                self.exact_tail = v2015;
                self.tail_adjust = if v2015 { -60 } else { 0 };
                let r = self.display_dim(id, None, 54);
                self.exact_tail = false;
                self.tail_adjust = 0;
                r?
            }
            "moDisplayRevolveDim_c" => self.display_dim(id, None, 246)?,
            "moDisplayCircularPattCntDim_c" | "moDisplayLinearPattCntDim_c" | "moDisplayDim_c" => {
                self.display_dim(id, None, 0)?
            }
            "moDisplayRadialDim_c" => {
                self.display_dim(id, None, if legacy { 122 } else { 124 })?;
                let h = self.objects[id].obj("handle");
                let sketch_radius = h
                    .and_then(|h| self.get(h))
                    .is_some_and(|o| o.class == "moSkDimHandleRadial_c");
                if !sketch_radius {
                    // (the settings' length can run 2 bytes into the edge: 2016)
                    let edge = |r: &Self, at: usize| {
                        r.class_at(at)
                            .is_some_and(|c| c == "moCompEdge_c" || c == "moCompFace_c")
                    };
                    if !edge(self, self.p) && self.p >= 2 && edge(self, self.p - 2) {
                        self.p -= 2;
                    }
                    let e = self.object()?;
                    self.put(id, "edge", e);
                }
            }
            // (8 bytes fewer up to 2016)
            "moDisplayAngularDim_c" => {
                let early = self.early_node();
                let extra = if early { 5 + 80 + 4 - 8 } else { 5 + 80 + 4 };
                self.exact_tail = early;
                let r = self.display_dim(id, Some(252), extra);
                self.exact_tail = false;
                r?
            }
            "ThreeDRadiusDim_c" | "ParallelPlaneDistanceDim_c" | "AngleDim_c" | "moNumberDim_c" => {
                self.skip(4)?;
                let p = self.object()?;
                self.put(id, "param", p);
                // (2016: u8 and the dimension's tolerance)
                if self.class_at(self.p + 1).is_some_and(|c| c == "moDimTolerance_c") {
                    self.skip(1)?;
                    let t = self.object()?;
                    self.put(id, "tolerance", t);
                }
            }
            "edgeRadiusObject_c" => {
                let d = self.object()?;
                self.put(id, "dim", d);
            }
            "moCompEdge_c" => {
                let c = self.object_as("@comp")?;
                self.put(id, "comp", c);
                self.skip(1)?;
                let e = self.object_as("moEdgeRef_c")?;
                self.put(id, "edge", e);
                // (an edge met in an assembly's context: a component in that context follows,
                // inside these 62 bytes)
                let cc = |r: &Self, k: usize| {
                    r.class_at(r.p + k).is_some_and(|c| c == "moContextChainComponent_c")
                };
                // (60 bytes in some 2016 and 2019 parts: the next pick's tag, a component's in
                // its slot past 62)
                let short = !legacy
                    && self.version < 15000
                    && self.class_at(self.p + 62).is_some_and(|c| c == "@comp")
                    && self
                        .class_at(self.p + 60)
                        .is_some_and(|c| c == "moCompEdge_c" || c == "moCompFace_c");
                if let Some(k) = (0..62).find(|&k| cc(self, k)) {
                    self.skip(k)?;
                    let b = self.object()?;
                    self.put(id, "edge2", b);
                } else {
                    self.skip(if short { 60 } else { 62 })?;
                }
            }
            "moFavoriteHandle_c" => self.skip(8)?,
            "moFeatureDimHandle_c" => {
                // 63 bytes in 2011, 103 in 2022, 99 in 2019: where the dimension starts
                let own = if legacy { 63 } else { 103 };
                let fitted = legacy || matches!(self.version, 0 | 15000);
                let dim_at =
                    |r: &Self, n: usize| r.class_at(r.p + n).is_some_and(|c| c.ends_with("Dim_c"));
                // (in Config-0, also in the fitted versions: a dimension first mentioned there)
                let dim = (!fitted || self.config0)
                    .then(|| {
                        [own, 99, 101, 105, 107, 95, 67]
                            .into_iter()
                            .chain(60..=110)
                            .find(|&n| dim_at(self, n))
                    })
                    .flatten();
                let n = if let Some(n) = dim {
                    n
                } else if legacy || self.object_starts_at(self.p + own, false) {
                    own
                } else {
                    [99, 101, 105, 107, 95]
                        .into_iter()
                        .find(|&n| self.object_starts_at(self.p + n, false))
                        .unwrap_or(own)
                };
                // (in Config-0 the bytes start with the component, an object of its own)
                let start = self.p;
                if self.config0 && self.object_starts_at(self.p, false) {
                    let c = self.object()?;
                    self.put(id, "comp", c);
                }
                self.skip((start + n).saturating_sub(self.p))?;
                let d = self.object()?;
                self.put(id, "dim", d);
            }
            "moSkDimHandleValG2_c"
            | "moSkDimHandleRadial_c"
            | "moSkDimHandleCircularPattCnt_c"
            | "moSkDimHandleLinearPattCnt_c"
            | "moSkDimHandleOffset_c" => {
                // 63 bytes in 2011, 103 in 2022, 67 in 2016: where the sketch (a reference to
                // the sgSketch) is
                let own = if legacy { 63 } else { 103 };
                let fitted = legacy || matches!(self.version, 0 | 15000);
                // (in an equation in Config-0, the sketch itself: its first mention)
                let sketch_at = |r: &Self, n: usize| {
                    let t = r.peek_u16_at(r.p + n);
                    (t != 0
                        && t & 0x8000 == 0
                        && r.get(u32::from(t)).is_some_and(|o| o.class == "sgSketch"))
                        || (r.config0 && r.class_at(r.p + n).is_some_and(|c| c == "sgSketch"))
                };
                let n = if (fitted && !self.config0) || sketch_at(self, own) {
                    own
                } else {
                    [99, 101, 105, 67]
                        .into_iter()
                        .chain(60..=110)
                        .find(|&n| sketch_at(self, n))
                        .unwrap_or(own)
                };
                // (in Config-0 the bytes start with the component, an object of its own)
                let start = self.p;
                if self.config0 && self.object_starts_at(self.p, false) {
                    let c = self.object()?;
                    self.put(id, "comp", c);
                }
                self.skip((start + n).saturating_sub(self.p))?;
                let s = self.object()?;
                self.put(id, "sketch", s);
            }
            // a dimension's value: the short node form (name, id −1), then metres or radians
            // (and a plain number's, an attribute's)
            "moLengthParameter_c" | "moAngleParameter_c" | "moScalerParameter_c" => {
                let n = self.object()?;
                self.put(id, "node", n);
                let v = self.f64()?;
                self.put(id, "value", v);
            }
            "moIntegerParameter_c" => {
                let n = self.object()?;
                self.put(id, "node", n);
                let v = self.u32()?;
                self.put(id, "value", v);
            }
            // (and a surface body, the same)
            "moCompSolidBody_c" | "moCompSurfaceBody_c" => {
                let c = self.object_as("@comp")?;
                self.put(id, "comp", c);
                let f = self.object_as("moFaceRef_c")?;
                self.put(id, "face", f);
            }
            "Fillet_c" => {
                self.applied(id)?;
                self.skip(6)?;
                let e = self.object()?;
                self.put(id, "edges", e);
                for _ in 0..3 {
                    self.object()?;
                }
                self.skip(12)?;
                let mut r = self.object()?;
                // (an empty list, 2 bytes, then the radii's, in a 2018 part)
                let empty = self
                    .get(r.index().unwrap_or(u32::MAX))
                    .is_some_and(|o| o.class == "@oblist" && o.list("items").is_empty());
                if empty
                    && self.class_at(self.p + 2).is_some_and(|c| c == "@oblist")
                    && self.peek_u16_at(self.p + 4) > 0
                    && self.class_at(self.p + 6).is_some_and(|c| c == "edgeRadiusObject_c")
                {
                    self.skip(2)?;
                    r = self.object()?;
                }
                self.put(id, "radii", r);
                // 5 bytes, then an object list; further on in 2016 and 2020 (found by its tag)
                let fitted = legacy || matches!(self.version, 0 | 15000);
                let k = if fitted || self.object_starts_at(self.p + 5, false) {
                    5
                } else {
                    (5..=160)
                        .find(|&k| {
                            self.class_at(self.p + k).is_some_and(|c| c == "@oblist")
                        })
                        .unwrap_or(5)
                };
                self.skip(k)?;
                self.object()?;
                self.skip(8 + 4 + 9)?;
                let rho = vec![Val::from(self.f64()?), Val::from(self.f64()?)];
                self.put(id, "rho", rho);
                self.skip(1 + 6 + 4 + 10 + 4)?;
                let f = self.object()?;
                self.put(id, "face", f);
                let e2 = self.object()?;
                self.put(id, "edge2", e2);
                // (2016–2020: more faces and edges follow at once)
                let more_pick = |r: &Self| {
                    r.class_at(r.p)
                        .is_some_and(|c| c == "moCompFace_c" || c == "moCompEdge_c")
                };
                if (9000..14000).contains(&self.version) {
                    let mut more = Vec::new();
                    loop {
                        // (and lists of them: u16 n, then the picks; null slots between)
                        if !more_pick(self) && self.peek_u16() < 64 {
                            self.p += 2;
                            if !more_pick(self) {
                                self.p -= 2;
                                break;
                            }
                        }
                        if !more_pick(self) {
                            break;
                        }
                        more.push(self.object()?);
                    }
                    self.put(id, "more_picks", more);
                    // then per edge: bytes, u32 1, the radius, the edge; then bytes up to the next
                    // feature
                    let next = |r: &Self, k: usize| {
                        r.peek_u32_at(r.p + k) == 1
                            && r.class_at(r.p + k + 12).is_some_and(|c| c == "moCompEdge_c")
                    };
                    let mut edges = Vec::new();
                    let mut radii = Vec::new();
                    while let Some(k) = (0..96).find(|&k| next(self, k)) {
                        self.skip(k + 4)?;
                        radii.push(Val::from(self.f64()?));
                        edges.push(self.object()?);
                    }
                    if let Some(Val::F(r)) = radii.first() {
                        self.put(id, "radius", *r);
                    }
                    self.put(id, "edge_radii", radii);
                    self.put(id, "edge3", edges);
                    self.skip_to_next_feature(600)?;
                    return Ok(());
                }
                self.skip(6 + 32)?;
                let r = self.f64()?;
                self.put(id, "radius", r);
                let e3 = self.object()?;
                self.put(id, "edge3", e3);
                self.skip(6 + 20)?;
                if !legacy {
                    self.skip(16)?;
                }
            }
            "moCompFace_c" => {
                let c = self.object_as("@comp")?;
                self.put(id, "comp", c);
                self.skip(1)?;
                let f = self.object_as("moFaceRef_c")?;
                self.put(id, "face", f);
                // (a face met in an assembly's context: the face's tail is 4 bytes shorter, and
                // a component in that context follows)
                if self.p >= 4
                    && !self.class_at(self.p).is_some_and(|c| c == "moContextChainComponent_c")
                    && self
                        .class_at(self.p - 4)
                        .is_some_and(|c| c == "moContextChainComponent_c")
                {
                    self.p -= 4;
                }
                // (2019: a face's tail settled 2 bytes longer elsewhere in the file can end
                // past the next pick, a component's tag then in the slot)
                if (12000..13000).contains(&self.version)
                    && self.p >= 2
                    && self.class_at(self.p).is_some_and(|c| c == "@comp")
                    && self
                        .class_at(self.p - 2)
                        .is_some_and(|c| c == "moCompEdge_c" || c == "moCompFace_c")
                {
                    self.p -= 2;
                }
                let b = self.object()?;
                self.put(id, "face2", b);
            }
            "Chamfer_c" => {
                self.applied(id)?;
                // a chamfer of several edges names the others here, before the edge list
                let mut more = Vec::new();
                while self
                    .class_at(self.p)
                    .is_some_and(|c| c == "moEdgeRef_c" || c == "moFaceRef_c")
                {
                    more.push(self.object()?);
                }
                // …as a null-terminated list
                if !more.is_empty() && self.peek_u16() == 0 {
                    self.skip(2)?;
                }
                self.put(id, "more_targets", more);
                let e = self.object()?;
                self.put(id, "edges", e);
                self.object()?;
                self.object()?;
                let d = self.object()?;
                self.put(id, "dim", d);
                let d2 = self.object()?;
                self.put(id, "dim2", d2);
                let c0 = self.u8()?;
                self.put(id, "c0", c0);
                let c1 = self.u16()?;
                self.put(id, "c1", c1);
                let c2 = self.u16()?;
                self.put(id, "c2", c2);
                let e = self.object()?;
                self.put(id, "edge", e);
                self.skip(14 + 20 + 19)?;
                if !legacy {
                    self.skip(1)?;
                }
            }
            // a dome: the base of applied features, an object slot (null), the height's
            // dimension, the faces domed; then bytes up to the next feature
            "moDome_c" => {
                self.applied(id)?;
                let a = self.object()?;
                self.put(id, "a", a);
                let d = self.object()?;
                self.put(id, "dim", d);
                let f = self.object()?;
                self.put(id, "faces", f);
                self.skip_to_next_feature(400)?;
            }
            "moShell_c" => {
                self.applied(id)?;
                let d = self.object()?;
                self.put(id, "dim", d);
                let s0 = self.u8()?;
                self.put(id, "s0", s0);
                let l1 = self.object()?;
                self.put(id, "faces", l1);
                let l2 = self.object()?;
                self.put(id, "list2", l2);
                let e = self.object()?;
                self.put(id, "edge", e);
                self.skip(2)?;
            }
            // a revolve, and a revolved cut (laid out the same)
            "moRevolution_c" | "moRevCut_c" => {
                self.feature(id)?;
                self.body_header(id, false)?;
                self.body_tail(id)?;
                let spec = self.object_as("moPMarkRecord_c")?;
                self.put(id, "spec", spec);
                self.skip(9)?;
                let l = self.object()?;
                self.put(id, "list", l);
                self.skip(8)?;
                let a = self.object()?;
                self.put(id, "axis", a);
                let e = self.object()?;
                self.put(id, "end_spec", e);
                // (no bytes when the next feature follows its one direction's dimension, 2020)
                if !self.next_is_feature(self.p) {
                    self.skip(4)?;
                }
            }
            "moRevEndSpec_c" => {
                self.skip(4)?;
                let x = self.bytes(24)?;
                self.put(id, "x0", Val::Bytes(x));
                let v = vec![Val::from(self.f64()?), Val::from(self.f64()?)];
                self.put(id, "v", v);
                self.skip(8)?;
                let d = self.object()?;
                self.put(id, "dim", d);
                if self.version >= 13000 && self.next_is_feature(self.p) {
                    return Ok(());
                }
                let d2 = self.object()?;
                self.put(id, "dim2", d2);
            }
            // a plane through a line, perpendicular to a plane (2016): the frame, bytes, then
            // the constraints (moConstraintRefplaneInterfaceData_c objects, each naming the line
            // or plane), then data not decoded up to the next feature
            // (and a plane coincident with another, in an assembly's context: 2017)
            // (and a plane parallel to a plane, tangent to a cylinder: 2023)
            // (and a plane through two lines: 2016)
            "moConstraintCoincLinePerpPlaneRefplaneData_c"
            | "moConstraintCoincPlaneRefplaneData_c"
            | "moConstraintPrllPlnTanOneCylinderRefplaneData_c"
            | "moConstraintCoincTwoLinesRefplaneData_c"
                if class != "moConstraintCoincPlaneRefplaneData_c" || self.v2017() =>
            {
                self.plane_frame(id, "")?;
                if let Some(k) = (0..160).find(|&k| {
                    self.class_at(self.p + k)
                        .is_some_and(|c| c == "moConstraintRefplaneInterfaceData_c")
                }) {
                    self.skip(k)?;
                    let mut refs = Vec::new();
                    let part = |r: &Self, k: usize| {
                        r.class_at(r.p + k).is_some_and(|c| {
                            c == "moConstraintRefplaneInterfaceData_c" || c.ends_with("Geom_c")
                        })
                    };
                    while part(self, 0) {
                        refs.push(self.object()?);
                        let next = (0..64).find(|&k| part(self, k));
                        match next {
                            Some(k) => self.skip(k)?,
                            None => break,
                        }
                    }
                    self.put(id, "constraints", refs);
                }
                self.skip_to_next_feature(64_000)?;
            }
            // a plane constraint: its geometry (a *Geom_c), which names a line or plane (a *_w
            // reference). Only inside a plane data class that reads them (a class guessed for a
            // stepped-over stretch could otherwise read here)
            "moConstraintRefplaneInterfaceData_c"
            | "moRefPlaneCoincidentGeom_c"
            | "moRefPlanePerpendicularGeom_c"
            | "moRefPlaneTangentGeom_c"
            | "moRefPlaneParallelGeom_c"
                if self.inside("moConstraintCoincLinePerpPlaneRefplaneData_c")
                    || self.inside("moConstraintCoincPlaneRefplaneData_c")
                    || self.inside("moConstraintPrllPlnTanOneCylinderRefplaneData_c")
                    || self.inside("moConstraintCoincTwoLinesRefplaneData_c") =>
            {
                let o = self.object()?;
                let ok = match class {
                    "moConstraintRefplaneInterfaceData_c" => {
                        self.class_of(&o).is_some_and(|c| c.ends_with("Geom_c"))
                    }
                    // (an unused constraint slot holds none)
                    _ => o == Val::Null || self.class_of(&o).is_some_and(|c| c.ends_with("_w")),
                };
                if !ok {
                    return self.err(format!("{class}: not a constraint's reference"));
                }
                self.put(id, "ref", o);
            }
            // planes made in other ways (fixed, absolute, through points or lines, mid plane,
            // at an angle): their data opens with the plane's frame, like the default plane's;
            // the rest (the references) isn't decoded
            "moRefPlnData_c"
            | "moFixedRefPlnData_c"
            | "moAbsoluteRefPlnData_c"
            | "moFacePtRefPlnData_c"
            | "moLinePtRefPlnData_c"
            | "moConstraintMidPlaneRefplaneData_c"
            | "moConstraintCoincLineAtAnglePlaneRefplaneData_c" => {
                self.plane_frame(id, "")?;
                let o = &self.objects[id];
                let unit = |v: [f64; 3]| {
                    ((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() - 1.0).abs() < 1e-6
                };
                let ok = o.vec3("normal").is_some_and(unit)
                    && o.vec3("origin")
                        .is_some_and(|v| v.iter().all(|x| x.is_finite() && x.abs() < 1e3))
                    && o.list("rot").iter().all(|r| {
                        let l = r.as_list();
                        l.len() == 3
                            && unit([
                                l[0].as_f64().unwrap_or(0.0),
                                l[1].as_f64().unwrap_or(0.0),
                                l[2].as_f64().unwrap_or(0.0),
                            ])
                    });
                if !ok {
                    return self.err(format!("{class}: no plane frame"));
                }
                self.put(id, "frame_only", 1u8);
                self.skip_to_next_feature(64_000)?;
            }
            "moFaceRefPlnData_c" => {
                // (the lengths its face and dimension settle don't hold for the file: a 2020
                // plane's displayed dimension ends 12 bytes past a sketch's)
                let flex = self.flex.clone();
                self.face_ref_pln_data(id, legacy)?;
                self.flex = flex;
            }
            "moBlend_c" => {
                self.feature(id)?;
                self.body_header(id, false)?;
                let o = self.object()?;
                self.put(id, "owner", o);
                self.extra_groups(false)?;
                self.skip(4)?;
                let spec = self.object_as("moPMarkRecord_c")?;
                self.put(id, "spec", spec);
                self.skip(4)?;
                let np = self.u16()? as usize;
                let p = self.objects_n(np as u32)?;
                self.put(id, "profiles", p);
                self.skip(8 + 4 * np + 4 * np.saturating_sub(1) + 24 * np + 4 * np)?;
                self.skip(27 + 8 + 9 + 7 + 16 + 21 + 4 + 8 + 8 + 12 + 5)?;
            }
            "moGeneralCurveRef_w" => {
                let p = self.object()?;
                self.put(id, "profile", p);
                self.skip(4 + 8 + 1 + 8 + 6)?;
            }
            "moCompProfile_c" => {
                let c = self.object_as("@comp")?;
                self.put(id, "comp", c);
                let f = self.u32()?;
                self.put(id, "feature", f);
                let s = self.u32()?;
                self.put(id, "stamp", s);
                self.skip(if legacy { 44 } else { 60 })?;
            }
            "moPLine_c" => {
                self.feature(id)?;
                self.skip(4)?;
                let r = self.object()?;
                self.put(id, "rep", r);
                self.body_header(id, true)?;
                self.body_tail(id)?;
                let spec = self.object_as("moPMarkRecord_c")?;
                self.put(id, "spec", spec);
                let n = self.u32()?;
                let f = self.objects_n(n)?;
                self.put(id, "faces", f);
                let n = self.u16()?;
                let f = self.objects_n(n.into())?;
                self.put(id, "face_refs", f);
                let n = self.u16()?;
                self.objects_n(n.into())?;
                let n = self.u16()?;
                self.skip(n as usize)?;
                self.skip(6)?;
                let f = self.object()?;
                self.put(id, "new_face", f);
                let n = self.u16()?;
                self.skip(4 * n as usize + 12)?;
                let p = self.object()?;
                self.put(id, "project", p);
                self.skip(8)?;
            }
            "su_CDWordArray" => {
                let n = self.count()?;
                self.skip(4 * n as usize)?;
            }
            "moPLineProject_c" => {
                let r = self.object()?;
                self.put(id, "ref", r);
                self.skip(4)?;
                let n = self.u16()?;
                let f = self.objects_n(n.into())?;
                self.put(id, "faces", f);
            }
            "sgPntPntDist" | "sgPntLineDist" | "sgLLDist" | "sgPntPntHorDist"
            | "sgPntPntVertDist" | "sgCircleDim" | "sgAnglDim" => {
                self.sketch_dim_head(id)?;
                let b = vec![
                    Val::from(self.u32()?),
                    Val::from(self.u16()?),
                    Val::from(self.u16()?),
                    Val::from(self.u32()?),
                ];
                self.put(id, "b", b);
                let h = vec![self.object()?, self.object()?];
                self.put(id, "h", h);
                self.skip(6 + 28)?;
            }
            // a dimension on three entities (2025): as a distance's, with three handles and a
            // tail 2 bytes longer
            "sgValG3Dim" => {
                self.sketch_dim_head(id)?;
                let b = vec![
                    Val::from(self.u32()?),
                    Val::from(self.u16()?),
                    Val::from(self.u16()?),
                    Val::from(self.u32()?),
                ];
                self.put(id, "b", b);
                let h = vec![self.object()?, self.object()?, self.object()?];
                self.put(id, "h", h);
                // (36 bytes: the length that reads furthest in the one sample; not checked further)
                self.skip(36)?;
            }
            // (sgSkOffsetDim: an offset entities' distance, laid out the same)
            // offset entities' loops: u16 n and the loops; a loop: u32, u32, u16 n and its edges
            // (each the u32 id of the entity offset)
            // a contour of model edges a sketch converted (offset): u16 n, the edges
            "moOneContour_c" => {
                let n = self.u16()?;
                let e = self.objects_n(n.into())?;
                self.put(id, "edges", e);
            }
            "sgPGMProfileData_c" => {
                let n = self.u16()?;
                let l = self.objects_n(n.into())?;
                self.put(id, "loops", l);
            }
            "sgPGMLoopOffsetData_c" => {
                self.skip(8)?;
                let n = self.u16()?;
                let e = self.objects_n(n.into())?;
                self.put(id, "edges", e);
            }
            "sgPGMLoopOffsetEdgeData_c" => {
                let e = self.u32()?;
                self.put(id, "entity", e);
            }
            "sgOffsetDim" | "sgSkOffsetDim" => {
                self.sketch_dim_head(id)?;
                self.skip(4 + 2 + 2 + 4 + 2 + 2)?;
            }
            // (a linear pattern's count, 2018: the rest is the pattern's)
            "sgLinearPattCntDim" => self.sketch_dim_head(id)?,
            "sgCircularPattCntDim" => {
                self.sketch_dim_head(id)?;
                self.skip(12)?;
                let h = vec![self.object()?, self.object()?];
                self.put(id, "h", h);
            }
            // a dimension's tolerance: two blocks of a flag, three values (1, 1 and the display
            // precision?) and strings. Fitted on one 2019 part
            "moDimTolerance_c" => {
                self.skip(24)?;
                self.u8()?;
                let v = vec![
                    Val::from(self.f64()?),
                    Val::from(self.f64()?),
                    Val::from(self.f64()?),
                ];
                self.put(id, "values", v);
                self.str()?;
                self.str()?;
                self.skip(1 + 4 + 1)?;
                self.skip(24 + 6)?;
                for _ in 0..3 {
                    self.str()?;
                }
                self.skip(4)?;
            }
            // the sketch's extension-line indicator: the sketch, u32
            // the sketch's extension-line indicator: the sketch, u16 n, (n > 1) a nested one
            // (2018: one per u32 count before the slot, each the sketch and u16, back to back)
            "moExtensionLineIndicator_c" => {
                self.object()?;
                let n = self.u16()?;
                let next = |r: &Self| {
                    (11000..12000).contains(&r.version)
                        && r.class_at(r.p).is_some_and(|c| c == "moExtensionLineIndicator_c")
                };
                if n > 1 {
                    self.object()?;
                } else if !next(self) {
                    self.skip(2)?;
                }
            }
            "sgEntHandle" => {
                let i = self.u32()?;
                self.put(id, "id", i);
                self.skip(8)?;
            }
            // an imported body ("Imported1"): its node; the body is in
            // Config-N-FeatureBodies/LocalBodies
            // an imported body ("Imported1", or a 3D Interconnect import): its node; the body is
            // in Config-N-FeatureBodies/LocalBodies
            "moBaseBody_c" => {
                // 66 bytes, the feature data, an empty string, u32 1, the name again, a byte
                self.feature(id)?;
                // (66 bytes before the mark mostly; 112 in some 2019-2024 parts: found by its
                // class)
                let k = if self.mark_at(self.p + 66) {
                    66
                } else {
                    (0..240).find(|&k| self.mark_at(self.p + k)).unwrap_or(66)
                };
                self.skip(k)?;
                let d = self.object_as("moPMarkRecord_c")?;
                self.put(id, "data", d);
                self.str()?;
                self.skip(4)?;
                self.str()?;
                // then zero bytes: 4 in 2023, 5 in 2025, none in a 2018 part (the next object,
                // or the stream's end, follows them)
                let zeros = |r: &Self, k: usize| {
                    r.b.get(r.p..r.p + k)
                        .is_some_and(|z| z.iter().all(|&x| x == 0))
                };
                let none = (11000..12000).contains(&self.version);
                let k = (if none { 0 } else { 1 }..=8)
                    .find(|&k| {
                        zeros(self, k)
                            && (self.object_starts_at(self.p + k, false)
                                || self.p + k >= self.b.len())
                    })
                    .unwrap_or(1);
                self.skip(k.min(self.b.len() - self.p))?;
            }
            // a design table: nothing after the node (its cells are the workbook in
            // Contents/OleItems)
            "moDesignTableFeature_c" => {
                self.feature(id)?;
                // up to 2016 its node's state follows (inside the tables folder's node)
                if self.early_node() {
                    self.skip(4)?;
                }
            }
            // (4 bytes after the node; none in 2017, whose node holds them)
            // a part inserted into this one (2018): its node, whose children are the inserted
            // part's folders and features, then data up to the next feature
            "moStock_c" if (11000..12000).contains(&self.version) => {
                self.feature(id)?;
                self.skip_to_next_feature(4000)?;
            }
            "moConfigTableFolder_c" => {
                self.feature(id)?;
                self.skip(4 - self.cut2017())?;
            }
            // a saved body (cadmpeg's sldprt.md §2): the node and its body head, the mark, 16
            // zero bytes, the body (moSolidRef_w), ids and a transform block, then u32 n and n
            // compressed bodies (as a split body's), u16 1, an object, its placement (nine and
            // three f64), 55 zero bytes, the configuration's name and u32 0
            "moSavedExtBody_c" => {
                self.feature(id)?;
                if let Some(k) = (0..400).find(|&k| self.mark_at(self.p + k)) {
                    self.skip(k)?;
                    let spec = self.object_as("moPMarkRecord_c")?;
                    self.put(id, "spec", spec);
                }
                if let Some(k) = (0..64).find(|&k| {
                    self.class_at(self.p + k).is_some_and(|c| c == "moSolidRef_w")
                }) {
                    self.skip(k)?;
                    let s = self.object()?;
                    self.put(id, "solid", s);
                }
                let blob = |r: &Self, at: usize| {
                    let n = r.peek_u32_at(at + 5) as usize;
                    at + 9 + 26 <= r.b.len()
                        && r.peek_u32_at(at) as usize == n + 5
                        && r.b[at + 4] == 0
                        && r.peek_u32_at(at + 9 + 20) as usize + 32 == n
                        && r.b[at + 9 + 24] == 0x78
                };
                let Some(k) = (4..1200).find(|&k| blob(self, self.p + k)) else {
                    return Err(ArchiveError::NoReader { class: format!("{class} (its bodies)"), at });
                };
                let count = self.peek_u32_at(self.p + k - 4);
                self.skip(k)?;
                // (a count of 0 before one body in a 2025 part)
                for i in 0..count.clamp(1, 64) {
                    if !blob(self, self.p) {
                        return Err(ArchiveError::NoReader { class: format!("{class} (body {i})"), at });
                    }
                    self.skip(5)?;
                    let n = self.u32()? as usize;
                    let data = self.bytes(n)?;
                    if i == 0 {
                        let size = u32::from_le_bytes([data[16], data[17], data[18], data[19]]) as usize;
                        let packed = u32::from_le_bytes([data[20], data[21], data[22], data[23]]) as usize;
                        if let Ok(body) = crate::container::inflate_zlib(&data[24..(24 + packed).min(data.len())], size) {
                            self.put(id, "body", Val::Bytes(body));
                        }
                    }
                }
                self.skip(2)?;
                self.object()?;
                // (the placement 4 bytes later in a 2025 part: the name found where the zero
                // bytes after it end, 167 to 180 bytes on)
                let k = (167..=180)
                    .find(|&k| self.b.get(self.p + k..self.p + k + 3) == Some(&[0xff, 0xfe, 0xff][..]))
                    .unwrap_or(167);
                self.skip(k)?;
                let c = self.str()?;
                self.put(id, "configuration", c);
                // (u32 0, four more zero bytes where the stream ends; i32 −1 and u32 0 in a
                // 2025 part): up to the next object or the stream's end
                let rest = self.b.len().saturating_sub(self.p);
                if rest <= 16 {
                    self.p = self.b.len();
                } else {
                    let k = (4..=16)
                        .find(|&k| self.object_starts_at(self.p + k, false))
                        .unwrap_or(4);
                    self.skip(k)?;
                }
            }
            // an imported surface (2022-2023: "Surface-Imported<n>"): the node, u16 n and the
            // n faces it holds, the partition mark, its body's GUID (a Unicode string) and 58
            // bytes
            "moRefSurface_c" if self.ref_surface_fits() => {
                self.feature(id)?;
                let n = self.u16()?;
                let faces = self.objects_n(n.into())?;
                self.put(id, "faces", faces);
                // (then u16 n and its n edges, when it has any)
                if self.object_starts_at(self.p + 2, false) {
                    let n = self.u16()?;
                    let edges = self.objects_n(n.into())?;
                    self.put(id, "edges", edges);
                }
                let from = self.p;
                if let Some(k) = (0..600).find(|&k| self.mark_at(self.p + k)) {
                    self.skip(k)?;
                    let spec = self.object_as("moPMarkRecord_c")?;
                    self.put(id, "spec", spec);
                }
                // (the mark's reader can run past it: the GUID is the first after the faces)
                let guid = |r: &Self, at: usize| {
                    r.b.get(at..at + 4) == Some(&[0xff, 0xfe, 0xff, 0x24][..])
                };
                match (from..from + 1200).find(|&g| guid(self, g)) {
                    Some(g) => {
                        self.p = g;
                        let g = self.str()?;
                        self.put(id, "guid", g);
                        self.skip(58)?;
                    }
                    None => {
                        // (no GUID, the mark's name empty: the 58 bytes after the mark, up to
                        // the next object or the stream's end)
                        let Some(k) = (0..200).find(|&k| {
                            self.p + k >= self.b.len() || self.object_starts_at(self.p + k, false)
                        }) else {
                            return Err(ArchiveError::NoReader {
                                class: format!("{class} (its GUID)"),
                                at,
                            });
                        };
                        self.p = (self.p + k).min(self.b.len());
                    }
                }
            }
            // a hole wizard (cadmpeg's sldprt.md §2): its node (the placement and profile
            // sketches as children), then its objects walked up to the next feature (2022 on)
            "moHoleWzd_c" if !legacy && self.version >= 15000 => {
                self.feature(id)?;
                let from = self.p;
                let cp = self.checkpoint();
                match self.walk_to_next_feature(200) {
                    Ok(objs) => self.put(id, "objs", objs),
                    Err(_) => {
                        self.rollback(cp);
                        self.p = from;
                        return Err(ArchiveError::NoReader { class: format!("{class} (after its node)"), at });
                    }
                }
            }
            // features whose layout after the node isn't decoded yet: their node is read (so a
            // feature the tree steps over keeps its name and class), then the read stops here
            "moRefSurface_c"

            | "moHoleWzd_c"
            | "moAdvHoleWzd_c"
            | "moCut_c"
            | "moSheetMetal_c"
            | "moOneBend_c"
            | "moFlatPattern_c"
            | "moHelix_c"
            | "moMoveCopyBody_c"
            | "moBossThin_c"
            | "moDelFace_c"
            | "mo3DProfileFeature_c"
            | "moCosmeticThread_c"
            | "moSweep_c"
            | "moRib_c"
            | "moMirrorSolid_c"
            | "moMateReferenceGroupFolder_c"
            | "moSubAtomFolder_c"
            | "moCombineBodies_c"
            | "moCurvePattern_c"
            | "moSketchPattern_c"
            | "moTablePattern_c"
            | "moThread_c" => {
                self.feature(id)?;
                return Err(ArchiveError::NoReader {
                    class: format!("{class} (after its node)"),
                    at,
                });
            }
            // a body a split saved into a part of its own ("Stock-<part>-1"; the 2017 layout):
            // the node, 66 bytes, the partition mark, the split body (moSolidRef_w), the body feature it came from
            // (moBodyFeatRef_w), two records, the body as a compressed Parasolid transmit; then
            // data not decoded (the part it came from, a transform) up to the next feature
            // a sheet-metal flat pattern (cadmpeg's sldprt.md §2): the node (its bend-lines
            // sketches as children), 122 bytes, a null pointer and a moCompFeature_c, 269 bytes
            // ending in u32 4 four times, i32 −1, u32 0, u32 1 and an id, then the per-body
            // sheet-metal data
            "moTemplateFlatPattern_c" => {
                self.feature(id)?;
                let comp = (0..200).find(|&k| {
                    self.class_at(self.p + k).is_some_and(|c| c == "moCompFeature_c")
                });
                if let Some(k) = comp {
                    self.skip(k)?;
                    let c = self.object()?;
                    self.put(id, "comp", c);
                }
                let run = |r: &Self, q: usize| {
                    (0..4).all(|i| r.peek_u32_at(q + 4 * i) == 4)
                        && r.peek_u32_at(q + 16) == u32::MAX
                        && r.peek_u32_at(q + 20) == 0
                        && r.peek_u32_at(q + 24) == 1
                };
                let Some(k) = (0..600).find(|&k| run(self, self.p + k)) else {
                    return Err(ArchiveError::NoReader { class: format!("{class} (its tail)"), at });
                };
                self.skip(k + 32)?;
                if self.class_at(self.p).is_some_and(|c| c.starts_with("moPerBodySheetMetalData")) {
                    let d = self.object()?;
                    self.put(id, "per_body", d);
                }
            }
            // per body of a sheet-metal part: u16 0 and two u32
            "moPerBodySheetMetalDataNew_c" => {
                self.skip(2 + 8)?;
            }
            // a reference point (cadmpeg's sldprt.md §2): the node, 112 bytes, the point (three
            // f64), u32 its kind (4 a face's centre), ten zero bytes and its data
            "moRefPoint_c" => {
                self.feature(id)?;
                let data_at = |r: &Self, q: usize| {
                    r.b.get(q + 28..q + 38).is_some_and(|z| z.iter().all(|&x| x == 0))
                        && r.class_at(q + 38).is_some_and(|c| c.ends_with("RefPointData_c"))
                };
                let k = (0..400).find(|&k| data_at(self, self.p + k)).ok_or(
                    ArchiveError::NoReader { class: format!("{class} (its data)"), at },
                )?;
                self.skip(k)?;
                let pt = [self.f64()?, self.f64()?, self.f64()?];
                self.put(id, "point", Val::List(pt.iter().map(|&v| Val::from(v)).collect()));
                let kind = self.u32()?;
                self.put(id, "kind", kind);
                self.skip(10)?;
                let d = self.object()?;
                self.put(id, "data", d);
            }
            // a reference point's data: the face or edge whose centre it is, then bytes up to
            // the next object
            "moFaceCenterRefPointData_c" | "moCenterEdgeRefPointData_c" => {
                let r = self.object()?;
                self.put(id, "of", r);
                // (its handle block, the centre and the circle or box: up to the next feature)
                self.skip_to_next_feature(2000)?;
            }
            // a move face: its layout after the node isn't decoded yet (cadmpeg's sldprt.md §2
            // gives one; a 2018 part's differs), and as the stream's last feature its bytes are
            // stepped over (where no class is defined in them)
            "moMoveFace_c" if (11000..12000).contains(&self.version) => {
                self.feature(id)?;
                let p = self.p;
                if self.skip_to_next_feature(8000).is_ok() && self.p >= self.b.len() {
                    return Ok(());
                }
                self.p = p;
                return Err(ArchiveError::NoReader {
                    class: format!("{class} (after its node)"),
                    at,
                });
            }
            // a configuration table (2025, in the Tables folder): the node, a string, 12 zero
            // bytes and i32 −1
            "moNativeConfigurationTableFeature_c" => {
                self.feature(id)?;
                if self.b.get(self.p..self.p + 3) != Some(&[0xff, 0xfe, 0xff][..]) {
                    return Err(ArchiveError::NoReader { class: format!("{class} (after its node)"), at });
                }
                let s = self.str()?;
                self.put(id, "table", s);
                self.skip(12 + 4)?;
            }
            // a sheet-metal feature (cadmpeg's sldprt.md §2, versions 15000-17000): the node,
            // 122 bytes, the bend radius's display object, 15 bytes, the bend table's path,
            // u32 1, a byte, the K-factor's and thickness's display objects, u32 1, u32 0, four
            // strings, then 46 bytes and 4, each followed by a display object
            "moTemplateSheetMetal_c" if !legacy && (12000..19000).contains(&self.version) => {
                self.feature(id)?;
                let from = self.p;
                let cp = self.checkpoint();
                let read = (|| -> Res<()> {
                    self.skip(122)?;
                    let r = self.object()?;
                    self.put(id, "radius", r);
                    self.skip(15)?;
                    let t = self.str()?;
                    self.put(id, "bend_table", t);
                    self.skip(4 + 1)?;
                    let k = self.object()?;
                    self.put(id, "k_factor", k);
                    let th = self.object()?;
                    self.put(id, "thickness", th);
                    self.skip(8)?;
                    for _ in 0..4 {
                        self.str()?;
                    }
                    self.skip(46)?;
                    let a = self.object()?;
                    self.skip(4)?;
                    let b = self.object()?;
                    self.put(id, "dims", vec![a, b]);
                    Ok(())
                })();
                if read.is_err() {
                    self.rollback(cp);
                    self.p = from;
                    return Err(ArchiveError::NoReader { class: format!("{class} (after its node)"), at });
                }
            }
            // a body delete/keep (cadmpeg's sldprt.md §2): after the node, bytes up to its
            // end, u32 11000, two zero u32, u32 n and n body ids, i32 −1, three zero u32 (the
            // bytes before not split yet: taken only where no class is defined in them)
            "moDeleteBody_c" => {
                self.feature(id)?;
                // (11000, or the version that last changed it: 13000 in a 2025 part)
                let end_at = |r: &Self, q: usize| -> Option<usize> {
                    let v = r.peek_u32_at(q);
                    if v % 1000 != 0 || !(9000..=40_000).contains(&v) || r.peek_u32_at(q + 4) != 0 || r.peek_u32_at(q + 8) != 0 {
                        return None;
                    }
                    let n = r.peek_u32_at(q + 12) as usize;
                    if n == 0 || n > 1000 {
                        return None;
                    }
                    let t = q + 16 + 4 * n;
                    (r.peek_u32_at(t) == u32::MAX
                        && (0..3).all(|i| r.peek_u32_at(t + 4 + 4 * i) == 0))
                        .then_some(t + 16)
                };
                let found = (self.p..self.b.len().min(self.p + 4000)).find_map(|q| end_at(self, q));
                match found {
                    Some(e) if crate::archive::class_defs_in(&self.b[self.p..e]).is_empty() => {
                        self.p = e;
                    }
                    // (its data objects first: read in order, up to its end)
                    Some(e) => {
                        let from = self.p;
                        let cp = self.checkpoint();
                        let q0 = (self.p..e).find(|&q| end_at(self, q) == Some(e)).unwrap_or(e);
                        let walked = (|| -> Res<()> {
                            let mut data = Vec::new();
                            while self.p < q0 {
                                let k = (0..=64)
                                    .find(|&k| self.p + k >= q0 || self.object_starts_at(self.p + k, false))
                                    .ok_or(ArchiveError::Other { message: "delete body: no object".into(), at: self.p })?;
                                if self.p + k >= q0 {
                                    break;
                                }
                                self.skip(k)?;
                                data.push(self.object()?);
                            }
                            self.put(id, "data", data);
                            Ok(())
                        })();
                        // (its last face's read can run into the end: the end is sure)
                        let ok = walked.is_ok()
                            && self.p <= e
                            && crate::archive::class_defs_in(&self.b[self.p..e]).is_empty();
                        if ok {
                            self.p = e;
                        } else {
                            self.rollback(cp);
                            self.p = from;
                            return Err(ArchiveError::NoReader { class: format!("{class} (after its node)"), at });
                        }
                    }
                    None => {
                        return Err(ArchiveError::NoReader { class: format!("{class} (after its node)"), at });
                    }
                }
            }
            // the bodies a delete/keep names: u16 n and the n bodies
            "moDeleteBodyData_c" => {
                let n = self.u16()?;
                if n > 1000 {
                    return self.err("delete body data: count");
                }
                let b = self.objects_n(n.into())?;
                self.put(id, "bodies", b);
            }
            // an attribute (a part's own data, "BSIDef1-1"): its node, then its parameters and
            // its definition, up to the next feature
            "moAttribute_c" => {
                // (its node has no state; then u16 n and the objects)
                self.node_no_state = true;
                self.feature(id)?;
                self.node_no_state = false;
                // (its node reads a byte long, a 2021 part's: the count a byte back)
                if !(1..64).contains(&self.peek_u16())
                    && (1..64).contains(&self.peek_u16_at(self.p - 1))
                    && self.object_starts_at(self.p + 1, false)
                {
                    self.p -= 1;
                }
                if (1..64).contains(&self.peek_u16()) && self.object_starts_at(self.p + 2, false) {
                    self.skip(2)?;
                }
                let mut objs = Vec::new();
                for _ in 0..64 {
                    // (its parameter reads a byte short: the next object a byte on)
                    if self.peek_u16() != 0xffff
                        && let Some(k) = (1..=4).find(|&k| {
                            self.peek_u16_at(self.p + k) == 0xffff
                                && self.class_at(self.p + k).is_some()
                                && self.b[self.p..self.p + k].iter().all(|&x| x == 0)
                        })
                    {
                        self.skip(k)?;
                    }
                    let own = self
                        .class_at(self.p)
                        .is_some_and(|c| c.ends_with("Parameter_c") || c == "moAttributeDef_c");
                    if !self.object_starts_at(self.p, false) || (!own && self.next_is_feature(self.p)) {
                        break;
                    }
                    objs.push(self.object()?);
                }
                self.put(id, "objs", objs);
                // (then a few bytes of its own, up to 32)
                if let Some(k) = (0..=32).find(|&k| self.next_is_feature(self.p + k) || self.p + k >= self.b.len()) {
                    self.skip(k.min(self.b.len() - self.p))?;
                } else {
                    return self.err("attribute: no next feature");
                }
            }
            // an attribute's definition: its node, u16 n and the n parameters
            "moAttributeDef_c" => {
                self.feature(id)?;
                // (its node has id −1 but the full form: its parameters' count found by the
                // parameter after it, within 300 bytes)
                if let Some(k) = (0..300).find(|&k| {
                    (1..16).contains(&self.peek_u16_at(self.p + k))
                        && self.class_at(self.p + k + 2).is_some_and(|c| c.ends_with("Parameter_c"))
                }) {
                    self.skip(k)?;
                }
                let n = self.u16()?;
                if n > 256 {
                    return self.err("attribute definition: count");
                }
                let p = self.objects_n(n.into())?;
                self.put(id, "params", p);
            }
            // a draft: its node, then its objects (the body head's, the angle's display, the pull
            // direction, the faces) read in order with what lies between not split yet, up to
            // the next feature; undone (stepped over) where that doesn't reach one (2022 on: a 2018
            // part's walk reads on wrongly)
            "moDraft_c" if !legacy && self.version >= 15000 => {
                self.feature(id)?;
                let from = self.p;
                let cp = self.checkpoint();
                if let Ok(objs) = self.walk_to_next_feature(200) {
                    self.put(id, "objs", objs);
                } else {
                    self.rollback(cp);
                    self.p = from;
                    return Err(ArchiveError::NoReader { class: format!("{class} (after its node)"), at });
                }
            }
            // (other versions: its node, then a step over)
            "moDraft_c" => {
                self.feature(id)?;
                return Err(ArchiveError::NoReader {
                    class: format!("{class} (after its node)"),
                    at,
                });
            }
            // a direction (a draft's pull, a move's): a few bytes, then what gives it (a plane,
            // a line)
            "moDirectionSpec_c" => {
                let k = (0..=16)
                    .find(|&k| self.object_starts_at(self.p + k, false))
                    .ok_or(ArchiveError::NoReader { class: class.to_string(), at })?;
                self.skip(k)?;
                let r = self.object()?;
                self.put(id, "ref", r);
            }
            "moSplitBody_c" => {
                self.feature(id)?;
                // (the split's edges first, where it lists them: u16 n and n edge ids)
                if let Some(k) = (0..80).find(|&k| {
                    (1..64).contains(&self.peek_u16_at(self.p + k))
                        && self.class_at(self.p + k + 2).is_some_and(|c| c.ends_with("EdgeIdRep_c"))
                }) {
                    let from = self.p;
                    let cp = self.checkpoint();
                    self.skip(k)?;
                    let n = self.u16()?;
                    match self.objects_n(n.into()) {
                        Ok(e) => self.put(id, "edges", e),
                        Err(_) => {
                            self.rollback(cp);
                            self.p = from;
                        }
                    }
                }
                let mark = (0..200)
                    .find(|&n| self.mark_at(self.p + n))
                    .or_else(|| (0..200).find(|&n| self.unnamed_mark_at(self.p + n)));
                if let Some(n) = mark {
                    self.skip(n)?;
                    let spec = self.object_as("moPMarkRecord_c")?;
                    self.put(id, "spec", spec);
                }
                // (up to 2 KB further in 2013: the split's records before it)
                let solid = (0..if self.mid() { 8000 } else { 400 }).find(|&n| {
                    self.class_at(self.p + n).is_some_and(|c| c == "moSolidRef_w")
                });
                let Some(n) = solid else {
                    return Err(ArchiveError::NoReader { class: format!("{class} (after its node)"), at });
                };
                self.skip(n)?;
                let s = self.object()?;
                self.put(id, "solid", s);
                if let Some(n) = (0..64).find(|&n| {
                    self.class_at(self.p + n).is_some_and(|c| c == "moBodyFeatRef_w")
                }) {
                    self.skip(n)?;
                    let b = self.object()?;
                    self.put(id, "body_feature", b);
                }
                // the transmit: u32 n + 5, a byte, u32 n, then n bytes: a 16-byte id, u32 size,
                // u32 packed size, the zlib stream, 8 bytes
                let blob = |r: &Self, k: usize| {
                    let at = r.p + k;
                    let n = r.peek_u32_at(at + 5) as usize;
                    at + 9 + 26 <= r.b.len()
                        && r.peek_u32_at(at) as usize == n + 5
                        && r.b[at + 4] == 0
                        && r.peek_u32_at(at + 9 + 20) as usize + 32 == n
                        && r.b[at + 9 + 24] == 0x78
                };
                if let Some(k) = (0..600).find(|&k| blob(self, k)) {
                    self.skip(k + 5)?;
                    let n = self.u32()? as usize;
                    let data = self.bytes(n)?;
                    let size = u32::from_le_bytes([data[16], data[17], data[18], data[19]]) as usize;
                    let packed = u32::from_le_bytes([data[20], data[21], data[22], data[23]]) as usize;
                    if let Ok(body) = crate::container::inflate_zlib(&data[24..24 + packed], size) {
                        self.put(id, "body", Val::Bytes(body));
                    }
                }
                self.skip_to_next_feature(4000)?;
            }
            // the split body's reference: the component of the split feature, 18 bytes
            "moCutListSortOptions_c" => {
                let o = self.u32()?;
                self.put(id, "options", o);
            }
            "moSolidRef_w" => {
                let c = self.object()?;
                self.put(id, "comp", c);
            }
            "moCompSplitFeatBody_c" => {
                let c = self.object()?;
                self.put(id, "comp", c);
                self.skip(18)?;
            }
            "moBodyFeatRef_w" => {
                let c = self.object()?;
                self.put(id, "comp", c);
            }
            // the component of a feature in another part: the comp, the feature id and stamp
            "moCompBodyFeature_c" => {
                let c = self.object()?;
                self.put(id, "comp", c);
                let f = self.u32()?;
                self.put(id, "feature", f);
                let s = self.u32()?;
                self.put(id, "stamp", s);
            }
            // a component in the context of another part: u16 2, u32 flags, u16, its
            // configuration's name, 44 bytes (2017)
            "moContextUnitComponent_c" => {
                self.skip(8)?;
                let c = self.str()?;
                self.put(id, "configuration", c);
                self.skip(44)?;
                // (then, cadmpeg's sldprt.md §2: sixteen ff bytes, 20 bytes and the optional
                // version)
                if self.b.get(self.p..self.p + 16).is_some_and(|f| f.iter().all(|&x| x == 0xff)) {
                    self.skip(16 + 20)?;
                    if (5000..=40_000).contains(&self.peek_u32_at(self.p)) {
                        self.skip(4)?;
                    }
                }
            }
            // an imported body (a STEP or other file): the node (its folders of bodies, axes,
            // planes and sketches as children), a stretch not decoded, the partition mark, the
            // part's name, the file's path, 12 bytes, the ID maps; then up to the next feature
            "moMBimport_c" => {
                self.feature(id)?;
                let pmark = |r: &Self, n: usize| r.mark_at(r.p + n);
                // else a new object of a class declared before this archive and not named yet,
                // holding a small mark number
                let unnamed = |r: &Self, n: usize| r.unnamed_mark_at(r.p + n);
                let found = (0..400)
                    .find(|&n| self.p + n < self.b.len() && pmark(self, n))
                    .or_else(|| (40..400).find(|&n| self.p + n < self.b.len() && unnamed(self, n)));
                let Some(n) = found else {
                    return Err(ArchiveError::NoReader { class: format!("{class} (no mark after its node)"), at });
                };
                self.skip(n)?;
                let spec = self.object_as("moPMarkRecord_c")?;
                self.put(id, "spec", spec);
                let name = self.str()?;
                self.put(id, "source_name", name);
                let path = self.str()?;
                self.put(id, "source_path", path);
                self.skip(12)?;
                let maps = self.object()?;
                self.put(id, "maps", maps);
                self.skip_to_next_feature(20000)?;
            }
            // what an imported body keeps of the source file's ids: u32, a name, then data not
            // decoded (its feature reads on to the next feature)
            "mbBodyImportIDMaps_c" => {
                self.skip(4)?;
                let n = self.str()?;
                self.put(id, "name", n);
            }
            // a mirror: the body header, 18 bytes, u32, the feature data, the features mirrored,
            // the faces mirrored, 11 bytes, the bodies mirrored, settings (192 bytes in 2022), an
            // object list, the mirror plane (a plane or a face), then data not decoded (the
            // plane's geometry …) up to the next feature
            "moMirrorPattern_c" => {
                self.pattern_head(id)?;
                let plane = |r: &Self, n: usize| {
                    r.class_at(r.p + n)
                        .is_some_and(|c| matches!(c.as_str(), "moCompRefPlane_c" | "moCompFace_c"))
                };
                if let Some(n) = (0..=40).find(|&n| plane(self, n)) {
                    // the stretch holds only null slots
                    self.skip(n)?;
                    let pl = self.object()?;
                    self.put(id, "plane", pl);
                }
                self.skip_to_next_feature(2000)?;
            }
            // a linear pattern: as a mirror up to its settings' object list, then its dimensions
            // (spacings, instance counts) and direction references among fields not decoded
            "moLPattern_c" => {
                self.pattern_head(id)?;
                self.collect_tail(id)?;
                self.skip_to_next_feature(4000)?;
            }
            "moCirPattern_c" => {
                self.feature(id)?;
                self.body_header(id, false)?;
                self.skip(18 + 4)?;
                let spec = self.object_as("moPMarkRecord_c")?;
                self.put(id, "spec", spec);
                let f = self.object_as("@oblist")?;
                self.put(id, "features", f);
                let f = self.object_as("@oblist")?;
                self.put(id, "faces", f);
                self.skip(11)?;
                let b = self.object_as("@oblist")?;
                self.put(id, "bodies", b);
                self.skip(228)?;
                self.object_as("@oblist")?;
                self.skip(11)?;
                let mut dims = Vec::new();
                for _ in 0..4 {
                    dims.push(self.object()?);
                }
                self.put(id, "dims", dims);
                self.skip(2)?;
                let a = self.object()?;
                self.put(id, "axis", a);
                self.skip(1)?;
                let d = self.object()?;
                self.put(id, "angle_dim", d);
                self.skip(9 + 7)?;
            }
            // the other folders an imported body (moMBimport_c) holds, its graphics bodies and
            // sketches (2015–2021 parts): the node, 4 bytes
            c if !legacy
                && (c.ends_with("FtrFolder_c")
                    || (c.starts_with("moFeat") && c.ends_with("BodyFolder_c"))) =>
            {
                self.feature(id)?;
                self.skip(4 - self.cut2017())?;
            }
            // a reference axis's data (cadmpeg's sldprt.md §2): the 88-byte axis frame (two
            // points, two f64, the direction), then its references and bytes up to the next
            // feature (each object within 64 bytes of the last; undone where that doesn't
            // reach one)
            c if c.ends_with("AxisData_c") && !legacy => {
                let mut frame = Vec::new();
                for _ in 0..11 {
                    frame.push(Val::from(self.f64()?));
                }
                self.put(id, "frame", frame);
                let cp = self.checkpoint();
                let walked = (|| -> Res<Vec<Val>> {
                    let mut refs = Vec::new();
                    for _ in 0..64 {
                        if self.b.len().saturating_sub(self.p) <= 64
                            && self.b[self.p..].iter().all(|&x| x == 0 || x == 0xff)
                        {
                            self.p = self.b.len();
                            return Ok(refs);
                        }
                        let k = (0..=64)
                            .find(|&k| self.object_starts_at(self.p + k, false))
                            .ok_or(ArchiveError::Other { message: "axis data: no object".into(), at: self.p })?;
                        if self.next_is_feature(self.p + k) {
                            self.skip(k)?;
                            return Ok(refs);
                        }
                        self.skip(k)?;
                        refs.push(self.object()?);
                    }
                    self.err("axis data: too many objects")
                })();
                match walked {
                    Ok(r) => self.put(id, "refs", r),
                    Err(e) => {
                        self.rollback(cp);
                        return Err(e);
                    }
                }
            }
            // (other edges named through features, a split's (2013-2026): as the derived
            // ones, read the same way)
            c if c.ends_with("EdgeIdRep_c")
                && (self.mid() || (!legacy && self.version >= 18000)) =>
            {
                self.rep_head(id)?;
                self.ints_to_object(id, 4)?;
                self.child(id)?;
            }
            _ => match self.read_config0_class(class, id) {
                Some(r) => r?,
                None => {
                    return Err(ArchiveError::NoReader {
                        class: class.to_string(),
                        at,
                    });
                }
            },
        }
        Ok(())
    }

    /// The start shared by mirrors and patterns: the node, the body header, 18 bytes, u32, the
    /// feature data, the features, the faces, 11 bytes, the bodies, settings (192 bytes in
    /// 2022), an object list.
    fn pattern_head(&mut self, id: usize) -> Res<()> {
        self.feature(id)?;
        self.body_header(id, false)?;
        self.skip(18 + 4)?;
        let spec = self.object_as("moPMarkRecord_c")?;
        self.put(id, "spec", spec);
        let f = self.object_as("@oblist")?;
        self.put(id, "features", f);
        let f = self.object_as("@oblist")?;
        self.put(id, "faces", f);
        self.skip(11)?;
        let b = self.object_as("@oblist")?;
        self.put(id, "bodies", b);
        let is_list = |r: &Self, n: usize| {
            r.class_at(r.p + n)
                .is_some_and(|c| c == "@oblist" || c == "suObList")
        };
        let n = (120..=320)
            .find(|&n| is_list(self, n))
            .ok_or(ArchiveError::Other {
                message: "pattern settings: no object list after them".into(),
                at: self.p,
            })?;
        self.skip(n)?;
        self.object_as("@oblist")?;
        Ok(())
    }

    /// The objects of a feature's tail whose fields aren't decoded, in order (`tail`): each
    /// object of a known class is read where it starts, and up to 64 bytes between them are
    /// stepped over. Ends where no object follows within reach.
    fn collect_tail(&mut self, id: usize) -> Res<()> {
        let mut out = Vec::new();
        while let Some(n) = (0..=64).find(|&n| self.object_starts_at(self.p + n, false)) {
            // a class definition at the next feature's start ends the tail
            if self.peek_u16_at(self.p + n) == 0xffff
                && self.class_at(self.p + n).is_some_and(|c| {
                    !c.contains("Dim") && !c.contains("Ref") && !c.contains("Parameter")
                })
            {
                break;
            }
            if self.next_is_feature(self.p + n) {
                break;
            }
            self.skip(n)?;
            out.push(self.object()?);
        }
        self.put(id, "tail", out);
        Ok(())
    }

    /// (2019) u32 100000 + n, u16 n and n contours of model edges the sketch offsets, each: the
    /// contour, u16, their box's centre, then (but the last) u16 and u32 100000.
    fn offset_contours(&mut self, id: usize) -> Res<()> {
        let v = self.peek_u32_at(self.p);
        if (100_001..100_100).contains(&v) && self.peek_u16_at(self.p + 4) == (v - 100_000) as u16 {
            self.skip(4)?;
            let n = self.u16()?;
            let mut contours = Vec::new();
            let mut boxes = Vec::new();
            for i in 0..n {
                contours.push(self.object()?);
                // (its box's centre 2 bytes on; 10 in a 2024 sketch's)
                let bbox = |r: &Self, k: usize| {
                    r.class_at(r.p + k)
                        .is_some_and(|c| c == "moBBoxCenterData_c")
                };
                if let Some(k) = [2, 10]
                    .into_iter()
                    .find(|&k| bbox(self, k) && (k == 2 || (!self.legacy && self.version >= 16000)))
                {
                    self.skip(k)?;
                    boxes.push(self.object()?);
                }
                if i + 1 < n {
                    // (each later contour after its own u32 100000 + a code, 2024: found
                    // within a few bytes)
                    match (0..16).find(|&k| {
                        (100_000..100_100).contains(&self.peek_u32_at(self.p + k))
                            && self.object_starts_at(self.p + k + 4, false)
                    }) {
                        Some(k) if !self.legacy && self.version >= 16000 && k != 2 => {
                            self.skip(k + 4)?
                        }
                        _ => self.skip(2 + 4)?,
                    }
                }
            }
            self.put(id, "contours", contours);
            self.put(id, "box_centres", boxes);
            // …then u16, u32 100000, a null axis and the plane: read on as below, 2 bytes
            // early
            // (100000 + a code in a 2024 sketch's)
            let end_mark = |v: u32| {
                v == 100_000
                    || (!self.legacy && self.version >= 16000 && (100_001..100_100).contains(&v))
            };
            if self.peek_u32_at(self.p + 2) == 100_000 {
                // (the u16 takes the place of the axis slot)
            } else if let Some(k) = (2..128).find(|&k| {
                end_mark(self.peek_u32_at(self.p + k))
                    && self.object_starts_at(self.p + k + 6, false)
            }) {
                self.skip(k - 2)?;
            }
        }
        Ok(())
    }

    /// After a sketch's model edges: the block u32 4, u32 16, u32 1, u32 k, k indices. The last
    /// edge's tail varies (2016), so where the block isn't at the read position it is looked for
    /// a few bytes around it.
    fn align_edge_indices(&mut self) {
        let block = |r: &Self, at: usize| {
            r.peek_u32_at(at) == 4 && r.peek_u32_at(at + 4) == 16 && r.peek_u32_at(at + 8) == 1
        };
        if self.legacy || !self.early_node() || block(self, self.p) {
            return;
        }
        if let Some(d) = [2isize, -2, 4, -4, 6, -6, 8, -8].into_iter().find(|&d| {
            self.p
                .checked_add_signed(d)
                .is_some_and(|at| block(self, at))
        }) {
            self.p = self.p.saturating_add_signed(d);
        }
    }

    /// Whether a sketch placement starts at `at`: u8 has-rotation, then (with) three unit rows,
    /// the offset and the scale 1.
    fn placement_at(&self, at: usize) -> bool {
        let f = |q: usize| {
            self.b
                .get(q..q + 8)
                .map(|x| f64::from_le_bytes(x.try_into().unwrap()))
                .unwrap_or(f64::NAN)
        };
        match self.b.get(at) {
            Some(1) => {
                let unit = (0..3).all(|r| {
                    let v = [f(at + 1 + 24 * r), f(at + 9 + 24 * r), f(at + 17 + 24 * r)];
                    ((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]) - 1.0).abs() < 1e-6
                });
                unit && (f(at + 1 + 72 + 24) - 1.0).abs() < 1e-9
            }
            Some(0) => (f(at + 1 + 24) - 1.0).abs() < 1e-9,
            _ => false,
        }
    }

    /// Whether an object of class `class` is still being read (an owner of the one being read).
    pub(crate) fn inside(&self, class: &str) -> bool {
        self.objects
            .iter()
            .rev()
            .take(400)
            .any(|o| o.class == class && o.end == o.at)
    }

    /// Whether a partition mark (a new `moPMarkRecord_c`) starts at `at`: its class by name, or
    /// (a class declared before this archive, not named) by the index the feature-data records
    /// are known to have.
    /// An imported surface in the layout [`Self::object`]'s `moRefSurface_c` arm reads:
    /// SolidWorks 2022-2023.
    fn ref_surface_fits(&self) -> bool {
        (15000..17000).contains(&self.version) && !self.legacy
    }

    fn mark_at(&self, at: usize) -> bool {
        self.class_at(at).is_some_and(|c| c == "moPMarkRecord_c")
            || self.mark_class.is_some_and(|k| {
                let t = self.peek_u16_at(at);
                t & 0x8000 != 0 && t != 0xffff && u32::from(t & 0x7fff) == k
            })
    }

    /// Whether a new object of a class declared before this archive and not named yet starts at
    /// `at`, holding a small number (a partition mark, when its class isn't known).
    fn unnamed_mark_at(&self, at: usize) -> bool {
        let t = self.peek_u16_at(at);
        at + 6 <= self.b.len()
            && t & 0x8000 != 0
            && t != 0xffff
            && u32::from(t & 0x7fff) < self.start
            && self.class_at(at).is_none()
            && self.peek_u32_at(at + 2) < 100_000
    }

    /// Whether a top-level feature starts at `at` (its class tag, then a new feature node).
    fn next_is_feature(&self, at: usize) -> bool {
        let node = self
            .pre
            .iter()
            .filter(|(_, v)| **v == "@node" || **v == "moNodeName_c")
            .map(|(k, _)| *k)
            .min();
        let Some(node) = node else { return false };
        let tag = [
            (node & 0xff) as u8,
            0x80 | (node >> 8) as u8,
            0xff,
            0xfe,
            0xff,
        ];
        let after = if self.peek_u16_at(at) == 0xffff {
            at + 6 + usize::from(self.peek_u16_at(at + 4))
        } else {
            at + 2
        };
        self.b.get(after..after + 5) == Some(&tag[..])
    }

    /// The bytes after a component's first 43, by version (2022 layout when unknown).
    fn comp_tail(&self) -> usize {
        // measured on the corpus: no ff run up to 2017 (10000), 16 × ff and 8 bytes in 2018
        // (11000), 16 in 2019 (12000), 20 from 2020 (13000), and a u32 version from 2024
        match self.version {
            0 => 36,
            v if v < 11000 => 0,
            v if v < 12000 => 24,
            v if v < 13000 => 32,
            v if v < 17000 => 36,
            _ => 40,
        }
    }

    pub(crate) fn objects_n(&mut self, n: u32) -> Res<Vec<Val>> {
        let mut out = Vec::with_capacity(n.min(4096) as usize);
        for _ in 0..n {
            out.push(self.object()?);
        }
        Ok(out)
    }

    pub(crate) fn class_of(&self, v: &Val) -> Option<&str> {
        match v {
            Val::Obj(i) | Val::Ref(i) => self.get(*i).map(|o| o.class.as_str()),
            _ => None,
        }
    }

    /// The base of every feature: a new object of the node class, or (a feature written inside
    /// another object, such as a sketch's hidden plane) a null and the node's fields inline.
    pub(crate) fn feature(&mut self, id: usize) -> Res<()> {
        let n = self.object()?;
        match n {
            Val::Null => self.node(id, true)?,
            v => {
                let (name, fid, flags, children) = match self.get(v.index().unwrap_or(0)) {
                    Some(o) => (
                        o.s("name").map(str::to_string),
                        o.u("id"),
                        o.u("flags"),
                        o.get("children").cloned(),
                    ),
                    None => (None, None, None, None),
                };
                self.put(id, "node", v);
                if let Some(s) = name {
                    self.put(id, "name", s);
                }
                if let Some(x) = fid {
                    self.put(id, "id", Val::U(x));
                }
                if let Some(x) = flags {
                    self.put(id, "flags", Val::U(x));
                }
                if let Some(c) = children {
                    self.put(id, "children", c);
                }
            }
        }
        Ok(())
    }

    /// The feature node: name, flags, feature id (= KeyWords id), comment, children, order,
    /// version stamps, display state. Parameters (D1 …) carry a short form.
    fn node(&mut self, id: usize, no_name: bool) -> Res<()> {
        let name = if no_name { String::new() } else { self.str()? };
        self.put(id, "name", name);
        self.skip(4)?;
        let flags = self.u32()?;
        self.put(id, "flags", flags);
        let fid = self.u32()?;
        self.put(id, "id", fid);
        let short = fid == 0xffff_ffff && !no_name;
        if self.legacy {
            if short {
                self.skip(2)?;
                return Ok(());
            }
            self.skip(4 + 2)?;
        } else {
            self.skip(4)?;
            // no comment up to 2016 (version 9000)
            if !self.early_node() {
                let c = self.str()?;
                if !c.is_empty() {
                    self.put(id, "comment", c);
                }
            }
            // (id −1 but the full form, a node inside a feature (a hole's profile, 2022): its
            // remainder's string and tail where a full node with no children has them)
            let full_anyway = short
                && self.b.get(self.p + 55..self.p + 63)
                    == Some(&[0xff, 0xfe, 0xff, 0x00, 0x00, 0xff, 0xff, 0x00][..])
                && self.peek_u16_at(self.p + 6) == 0;
            if short && !full_anyway {
                self.skip(2)?;
                return Ok(());
            }
            self.skip(4 + 2)?;
        }
        let n = self.u16()?;
        let children = self.objects_n(n.into())?;
        self.put(id, "children", children);
        // 12 bytes: u32, u32 suppressed (1 when the feature is suppressed in this
        // configuration), u32
        let e = self.bytes(12)?;
        let suppressed = u32::from_le_bytes([e[4], e[5], e[6], e[7]]);
        self.put(id, "suppressed", suppressed);
        self.put(id, "e", Val::Bytes(e));
        let order = self.u32()?;
        self.put(id, "order", order);
        // 2012-2014 (versions 5000..8000, the OLE2 container): 12 more bytes before the
        // created version, and only a date and 2 bytes before the string.
        // (12 bytes more before the created version in a 2012-2014 system folder, after the
        // modified one otherwise: where a version is)
        let plausible = |v: u32| (1000..=100_000).contains(&v);
        let mid = self.mid()
            && plausible(self.peek_u32_at(self.p + 17))
            && !plausible(self.peek_u32_at(self.p + 5));
        self.skip(if mid { 17 } else { 1 + 4 })?;
        let cv = self.u32()?;
        self.put(id, "created_version", cv);
        self.skip(4)?;
        let mv = self.u32()?;
        self.put(id, "modified_version", mv);
        self.skip(if mid { 6 } else { 8 + 4 + 2 })?;
        self.str()?;
        // (before 2011: no FILETIME and u16 after the tail's i32 −1 at 42, a u32 0 there: 46
        // bytes, then the state)
        // (2011 has the FILETIME and u16 2 at 54; a light's node has no state either)
        if self.legacy
            && self.version == 0
            && self.peek_u32_at(self.p + 42) == u32::MAX
            && self.peek_u16_at(self.p + 54) != 2
        {
            let tail = self.bytes(46)?;
            self.put(id, "tail", Val::Bytes(tail));
            if self.peek_u32_at(self.p) <= 16 {
                let state = self.u32()?;
                self.put(id, "state", state);
            }
            return Ok(());
        }
        let tail = self.bytes(54)?;
        self.put(id, "tail", Val::Bytes(tail));
        self.skip(2)?;
        // up to 2016 the node ends here (each class's tail starts with what later nodes hold
        // as 8 bytes and the state)
        if self.early_node() {
            return Ok(());
        }
        if !self.legacy {
            // 4 bytes before the state in 2017 (version 10000), 8 from 2018
            self.skip(if self.v2017() { 4 } else { 8 })?;
        }
        if self.node_no_state {
            self.node_no_state = false;
            return Ok(());
        }
        let state = self.u32()?;
        self.put(id, "state", state);
        Ok(())
    }

    /// A feature node as SolidWorks 2015–2016 (versions 8000 and 9000) write it: no comment,
    /// and nothing after the 54-byte tail but two bytes.
    /// Saved by SolidWorks 2012-2014 (versions 5000..8000, the OLE2 container, read as legacy).
    pub(crate) fn mid(&self) -> bool {
        self.legacy && (5000..8000).contains(&self.version)
    }

    fn early_node(&self) -> bool {
        !self.legacy && self.version != 0 && self.version < 10000
    }

    /// Saved by SolidWorks 2017 (version 10000): its node ends 4 bytes sooner, and some class
    /// tails are shorter.
    fn v2017(&self) -> bool {
        (10000..11000).contains(&self.version)
    }

    /// What a 2017 class tail lacks: the 4 bytes its node holds instead.
    fn cut2017(&self) -> usize {
        if self.v2017() { 4 } else { 0 }
    }

    /// Origin, normal, optional rotation (fields suffixed `sfx`).
    fn plane_frame(&mut self, id: usize, sfx: &'static str) -> Res<()> {
        let (o, n, r) = match sfx {
            "" => ("origin", "normal", "rot"),
            _ => ("origin2", "normal2", "rot2"),
        };
        let origin = self.vec3()?;
        self.put(id, o, origin);
        let normal = self.vec3()?;
        self.put(id, n, normal);
        if self.u8()? != 0 {
            let rot = vec![
                Val::from(self.vec3()?),
                Val::from(self.vec3()?),
                Val::from(self.vec3()?),
            ];
            self.put(id, r, rot);
        }
        if sfx.is_empty() {
            let v = self.vec3()?;
            self.put(id, "v", v);
        }
        Ok(())
    }

    fn profile_tail(&mut self, id: usize) -> Res<()> {
        self.skip(4)?;
        self.skip(4)?;
        let t = self.u32()?;
        self.put(id, "profile_type", t);
        // (2019, an offset's contours) u16 n and the choosers, then bytes up to the next feature
        if t > 101
            && (1..64).contains(&self.peek_u16())
            && self
                .class_at(self.p + 2)
                .is_some_and(|c| c == "moContourChooser_c")
        {
            let n = self.u16()?;
            let c = self.objects_n(n.into())?;
            self.put(id, "chooser", c);
            // (2025: the objects after the chooser walked first: stepping over them as bytes
            // loses their indices)
            let walk_first = !self.legacy && self.version >= 18000;
            if !walk_first && self.skip_to_next_feature(400).is_ok() {
                return Ok(());
            }
            // (2020: then the sketch's chains, an array object, and its contour edges as a
            // chain of reps: read on trial object by object, each within a few bytes of the
            // last, up to the next feature; undone where that doesn't reach one)
            // (not where the chooser's read ended inside a class definition: it overran)
            let inside_def = (self.p.saturating_sub(70)..self.p).any(|q| {
                self.b.get(q..q + 6).is_some_and(|h| {
                    h[0] == 0xff
                        && h[1] == 0xff
                        && h[3] == 0
                        && h[5] == 0
                        && q + 6 + usize::from(h[4]) > self.p
                        && self.object_starts_at(q, false)
                })
            });
            if inside_def {
                return self.skip_to_next_feature(400);
            }
            let cp = self.checkpoint();
            let walked = (|| {
                let mut more = Vec::new();
                for _ in 0..4096 {
                    let k = (0..64)
                        .find(|&k| self.object_starts_at(self.p + k, false))
                        .ok_or(())?;
                    if self.next_is_feature(self.p + k) {
                        self.skip(k).map_err(|_| ())?;
                        return Ok(more);
                    }
                    self.skip(k).map_err(|_| ())?;
                    more.push(self.chain_object().map_err(|_| ())?);
                }
                Err(())
            })();
            return match walked {
                Ok(more) => {
                    self.put(id, "tail_objects", more);
                    Ok(())
                }
                Err(()) => {
                    self.rollback(cp);
                    self.skip_to_next_feature(400)
                }
            };
        }
        if t > 101 && t & 1 == 1 && self.peek_u16() == 18 {
            self.skip(2)?;
            let c = self.object()?;
            self.put(id, "chooser", c);
            self.skip(6)?;
            return Ok(());
        }
        self.skip(4)?;
        let n = self.u16()?;
        let objs = self.objects_n(n.into())?;
        self.put(id, "objs", objs);
        let m = self.u16()?;
        let edges = self.objects_n(m.into())?;
        self.put(id, "edges", edges);
        if !self.legacy {
            // none up to 2018 (version 11000)
            let none = self.version != 0 && self.version < 12000;
            self.skip(if none { 0 } else { 4 })?;
        }
        Ok(())
    }

    /// The attribute block of sketch objects: 35 bytes, one object (an external reference such
    /// as "coincident with the Origin", else null), 27 bytes (19 in 2011).
    fn attrs(&mut self) -> Res<Val> {
        self.skip(35)?;
        let ext = self.object()?;
        // (a point where the sketch meets a model edge: the intersection, after its edge)
        if self
            .class_at(self.p)
            .is_some_and(|c| c == "moSkIntersectInfo_c")
        {
            self.object()?;
        }
        // 8 bytes more from 2018 (version 11000)
        let pre2018 = self.legacy || (self.version != 0 && self.version < 11000);
        self.skip(if pre2018 { 19 } else { 27 })?;
        Ok(ext)
    }

    /// A sketch: points, lines, arcs, dimensions, relations, regions, its plane and placement.
    fn sketch(&mut self, id: usize) -> Res<()> {
        let legacy = self.legacy;
        let n = self.u16()?;
        self.skip(2)?;
        let mut points = Vec::new();
        for _ in 0..n {
            // u16 q (1 = tied to outside geometry), u32, u32 id, attributes, u16 kind, x, y,
            // u16 flags, u16 uses, two handle slots, u16 arcs centred here, i32 −2, 36 bytes
            self.skip(2 + 4)?;
            let pid = self.u32()?;
            let ext = self.attrs()?;
            let kind = self.u16()?;
            let x = self.f64()?;
            let y = self.f64()?;
            let flags = self.u16()?;
            self.skip(2)?;
            self.object()?;
            self.object()?;
            self.skip(2 + 4 + 36)?;
            points.push(Val::List(vec![
                Val::from(pid),
                ext,
                Val::from(kind),
                Val::from(x),
                Val::from(y),
                Val::from(flags),
            ]));
        }
        self.put(id, "points", points);
        let lines = self.segments(false)?;
        self.put(id, "lines", lines);
        self.skip(6)?;
        let arcs = self.segments(true)?;
        self.put(id, "arcs", arcs);
        // (2018: the splines in the second of the lists after the arcs, each a segment's
        // record, u16, its control points' list, 140 bytes and u16; then the other lists)
        if (11000..12000).contains(&self.version) && self.peek_u16_at(self.p + 6) != 0 {
            self.skip(6)?;
            let splines = self.spline_records()?;
            self.put(id, "splines", splines);
            self.skip(18)?;
        } else {
            self.skip(30)?;
        }
        let n = self.u16()?;
        let diams = self.objects_n(n.into())?;
        let n = self.u16()?;
        let dims = self.objects_n(n.into())?;
        let n = self.u16()?;
        let dims3 = self.objects_n(n.into())?;
        let n = self.u16()?;
        let offsets = self.objects_n(n.into())?;
        let mut all_dims = diams;
        all_dims.extend(dims);
        all_dims.extend(dims3);
        all_dims.extend(offsets);
        self.put(id, "dims", all_dims);
        let mut rels = Vec::new();
        for k in 1..=3 {
            rels.extend(self.relations(k, 0)?);
        }
        // (2018 linear patterns: u16, u16 n, then the directions: u32 kind, u32 12 or 42, u32 1)
        let linear = (11000..12000).contains(&self.version)
            && (1..=16).contains(&self.peek_u16_at(self.p + 2))
            && matches!(self.peek_u32_at(self.p + 8), 12 | 42)
            && self.peek_u32_at(self.p + 12) == 1;
        self.skip(if linear { 2 } else { 6 })?;
        let n = self.u16()?;
        let mut patterns = Vec::new();
        for _ in 0..n {
            patterns.push(self.sketch_pattern()?);
        }
        self.put(id, "patterns", patterns);
        rels.extend(self.relations(2, 20)?);
        self.put(id, "relations", rels);
        // (and 4 bytes after these relations, 2018, with patterns)
        if (11000..12000).contains(&self.version)
            && n > 0
            && !self.object_starts_at(self.p, false)
            && self.object_starts_at(self.p + 4, false)
        {
            self.skip(4)?;
        }
        self.object_as("@oblist")?;
        // (a sketch an equation in Config-0 names, with converted model edges: u16 1, u16 n,
        // the n edges' references, n u32 and n × (u16, the sketch entity each became), then
        // the entities' data up to the counters before the name)
        let mut converted = false;
        let ext_at =
            |r: &Self, k: usize| r.class_at(r.p + k).is_some_and(|c| c == "moSketchExtRef_w");
        // (u32, u16 1, u16 n, then the n edges; a display dimension before them can read the
        // u16s as its own tail: then they're the 4 bytes before)
        let at = [8, 6, 4]
            .into_iter()
            .find(|&k| ext_at(self, k))
            .or_else(|| {
                (ext_at(self, 0) && self.p >= 4 && self.peek_u16_at(self.p - 4) == 1).then_some(0)
            });
        // (in a 2020 tree: u16 n, u16 1, then per edge its reference, u32 i, u16 1, the
        // sketch entity it became, 10 bytes, u32 5, a second reference, its two points, u16 1)
        let tree20 = !self.config0 && (13000..15000).contains(&self.version);
        if tree20
            && let Some(k) = at
            && k >= 4
        {
            let n = self.peek_u16_at(self.p + k - 4);
            if n > 256 {
                return self.err(format!("{n} converted edges"));
            }
            let mut edges = Vec::new();
            let mut made = Vec::new();
            for i in 0..n {
                // (past the second reference's two points)
                let reach = if i == 0 { 8 } else { 80 };
                let Some(k) = (0..=reach).find(|&k| ext_at(self, k)) else {
                    break;
                };
                self.skip(k)?;
                edges.push(self.object()?);
                let Some(k) = (0..=8).find(|&k| self.object_starts_at(self.p + k, false)) else {
                    break;
                };
                self.skip(k)?;
                made.push(self.object()?);
                let Some(k) = (0..=24).find(|&k| ext_at(self, k)) else {
                    break;
                };
                self.skip(k)?;
                edges.push(self.object()?);
            }
            self.put(id, "converted", edges);
            self.put(id, "converted_to", made);
            converted = true;
        } else if self.config0
            && let Some(k) = at
        {
            let n = if k == 0 {
                self.peek_u16_at(self.p - 2)
            } else {
                self.skip(k - 2)?;
                self.u16()?
            };
            if n > 256 {
                return self.err(format!("{n} converted edges"));
            }
            let mut edges = Vec::new();
            for _ in 0..n {
                // (6 bytes between them in a 2023 part)
                let k = (0..=8)
                    .find(|&k| ext_at(self, k))
                    .ok_or_else(|| ArchiveError::Other {
                        message: "converted edges: one missing".into(),
                        at: self.p,
                    })?;
                self.skip(k)?;
                edges.push(self.object()?);
            }
            // (then n u32, 1 to n, and per edge u16 and the sketch entity it became)
            let k = edges.len();
            self.put(id, "converted", edges);
            self.skip(4 * k)?;
            for _ in 0..k {
                self.skip(2)?;
                self.object()?;
            }
            converted = true;
        }
        // 8 bytes in 2011, 10 in 2019, 12 in 2022, 14 in 2026: the one after which, past the
        // counters, the sketch's name (a Unicode string) starts
        let own = match self.version {
            _ if legacy => 8,
            v if v >= 19000 => 14,
            _ => 12,
        };
        let name_fits = |r: &Self, x: usize| {
            let at = r.p + x + 4 + 4 * if legacy { 13 } else { 14 } + if legacy { 14 } else { 16 };
            r.b.get(at..at + 3) == Some(&[0xff, 0xfe, 0xff][..])
        };
        let x4 = if legacy {
            // (12 in 2013, 20 in 2014)
            Some(
                [own, 12, 16, 20, 4]
                    .into_iter()
                    .find(|&x| name_fits(self, x))
                    .unwrap_or(own),
            )
        } else {
            // (4 and others up to 2017)
            let early = self.early_node() || self.v2017();
            [own, 10, 12, 14, 8, 16]
                .into_iter()
                .chain([4, 6, 2, 18, 20].into_iter().filter(|_| early))
                .find(|&x| name_fits(self, x))
                .or_else(|| {
                    // (past converted entities' data, no object in it)
                    (0..400).filter(|_| converted).find(|&x| {
                        name_fits(self, x)
                            && crate::archive::class_defs_in(&self.b[self.p..self.p + x]).is_empty()
                    })
                })
        };
        match x4 {
            Some(x) => self.skip(x)?,
            None => {
                // a sketch with offset entities: their loops' data (sgPGMProfileData_c) comes
                // first, then bytes up to the counters
                let pgm = (0..400).find(|&n| {
                    self.class_at(self.p + n)
                        .is_some_and(|c| c == "sgPGMProfileData_c")
                });
                match pgm {
                    Some(n) => {
                        self.skip(n)?;
                        let o = self.object()?;
                        self.put(id, "offset_data", o);
                        let x = (0..64).find(|&x| name_fits(self, x)).unwrap_or(0);
                        self.skip(x)?;
                    }
                    None => self.skip(own)?,
                }
            }
        }
        self.skip(4)?;
        self.skip(4 * if legacy { 13 } else { 14 })?;
        if legacy {
            self.skip(14)?;
        } else {
            self.skip(16)?;
        }
        let name = self.str()?;
        self.put(id, "sketch_name", name);
        self.skip(2 + 4 + 4 + 4 + 4)?;
        // 24 bytes, two u32, then u32, an object slot (null, or the sketch's extension-line
        // indicator), 22 bytes
        self.skip(24 + 8 + 4)?;
        let ind = self.object()?;
        let has_ind = !matches!(ind, Val::Null);
        self.put(id, "extension_lines", ind);
        let mut more = Vec::new();
        while has_ind
            && (11000..12000).contains(&self.version)
            && self
                .class_at(self.p)
                .is_some_and(|c| c == "moExtensionLineIndicator_c")
        {
            more.push(self.object()?);
        }
        if !more.is_empty() {
            self.put(id, "extension_lines_more", more);
        }
        if has_ind {
            // zeros up to the regions list (22 with one indicator, more with nested ones)
            let k = (18..=48)
                .find(|&k| {
                    self.b
                        .get(self.p..self.p + k)
                        .is_some_and(|z| z.iter().all(|&x| x == 0))
                        && self.object_starts_at(self.p + k, false)
                })
                .unwrap_or(22);
            self.skip(k)?;
        } else {
            self.skip(22)?;
        }
        let regions = self.object_as("@oblist")?;
        self.put(id, "regions", regions);
        // 10 bytes in 2011, 28 in 2019, 30 in 2022: the one after which the chain count comes
        // twice, followed by the first chain or (none) the u32 3
        let fits = |x: usize| {
            let at = self.p + x;
            let (n, n2) = (self.peek_u32_at(at), self.peek_u32_at(at + 4));
            n == n2
                && n < 10_000
                && if n == 0 {
                    self.peek_u32_at(at + 8) == 3
                } else {
                    self.object_starts_at(at + 8, false)
                }
        };
        let own = if legacy { 10 } else { 30 };
        // (a sketch an equation in Config-0 names: its regions, then the equation term's
        // version block, two i32 −12345, follows within a few bytes)
        if self.config0 && ![own, 28, 30, 10, 26, 32, 34].into_iter().any(fits) {
            const TWO: [u8; 8] = [0xc7, 0xcf, 0xff, 0xff, 0xc7, 0xcf, 0xff, 0xff];
            let end = self.b.len().min(self.p + 100);
            if crate::container::find(&self.b[..end], &TWO, self.p)
                .is_some_and(|q| crate::archive::class_defs_in(&self.b[self.p..q]).is_empty())
            {
                return Ok(());
            }
        }
        self.sketch_rest(id, false)
    }

    /// A sketch from its chains on: the chains, its plane, the face it's on, its placement.
    /// Written right after its regions; for a sketch first written in Config-0 (by an
    /// equation that names it), the profile feature that uses it holds this part.
    pub(crate) fn sketch_rest(&mut self, id: usize, at_chains: bool) -> Res<()> {
        let legacy = self.legacy;
        // 10 bytes in 2011, 28 in 2019, 30 in 2022: the one after which the chain count comes
        // twice, followed by the first chain or (none) the u32 3
        let fits = |x: usize| {
            let at = self.p + x;
            let (n, n2) = (self.peek_u32_at(at), self.peek_u32_at(at + 4));
            n == n2
                && n < 10_000
                && if n == 0 {
                    self.peek_u32_at(at + 8) == 3
                } else {
                    self.object_starts_at(at + 8, false)
                }
        };
        let own = if legacy { 10 } else { 30 };
        // (up to 2016 also further: the chain count can come later)
        let early = self.early_node();
        let x6b = [own, 28, 30, 10, 26, 32, 34]
            .into_iter()
            .filter(|_| !at_chains)
            .chain([0].into_iter().filter(|_| at_chains))
            .chain((0..120).filter(|_| early && !at_chains))
            .find(|&x| fits(x))
            .unwrap_or(if at_chains { 0 } else { own });
        self.skip(x6b)?;
        let nc = self.u32()?;
        self.skip(4)?;
        let mut chains = Vec::new();
        for i in 0..nc {
            // (a count one more than the chains written, 2019: the next isn't a chain)
            if i > 0
                && !self.legacy
                && !self
                    .class_at(self.p)
                    .is_some_and(|c| c == "moSketchChain_c")
                && self.peek_u16_at(self.p) != 0
            {
                break;
            }
            chains.push(self.object()?);
            // (in some 2019–2021 sketches a string after the first 12 bytes: an empty one is
            // ff fe ff 00)
            if self.b.get(self.p + 12..self.p + 15) == Some(&[0xff, 0xfe, 0xff][..]) {
                self.skip(12)?;
                self.str()?;
                self.skip(2 + 4 + 20)?;
            } else {
                self.skip(4 + 4 + 4 + 2 + 4 + 20)?;
            }
        }
        self.put(id, "chains", chains);
        self.skip(4)?;
        let on_plane = self.u8()?;
        self.put(id, "on_plane", on_plane);
        if on_plane == 0 {
            // a sketch on a face: the face as an embedded, zlib-compressed Parasolid transmit file
            self.skip(4 + 1 + 4 + 16)?;
            let raw = self.u32()?;
            self.put(id, "face_raw_size", raw);
            let n = self.u32()? as usize;
            let ps = self.bytes(n)?;
            self.put(id, "face_parasolid", Val::Bytes(ps));
            self.skip(12)?;
            let ne = self.u16()?;
            let fe = self.objects_n(ne.into())?;
            self.put(id, "face_edges", fe);
            self.align_edge_indices();
            self.skip(12)?;
            let nk = self.u32()?;
            self.skip(4 * nk as usize)?;
            // a u32 (C18), absent in some files: the next block starts with u32 100000
            if self.peek_u32_at(self.p) != 100_000 {
                self.skip(4)?;
            }
            self.offset_contours(id)?;
        } else {
            // u32, u16 n and n model edges the sketch uses (converted entities); with edges,
            // u32 4, 16, 1, u32 k and k indices; without, a u32 (10 bytes in all)
            self.skip(4)?;
            let ne = self.u16()?;
            if ne > 0 && ne < 10_000 && self.object_starts_at(self.p, false) {
                let fe = self.objects_n(ne.into())?;
                self.put(id, "face_edges", fe);
                self.align_edge_indices();
                self.skip(12)?;
                let nk = self.u32()?;
                self.skip(4 * nk as usize)?;
            } else {
                self.skip(4)?;
            }
            self.offset_contours(id)?;
        }
        self.skip(4 + 2)?;
        let axis = self.object()?;
        self.put(id, "axis", axis);
        let plane = self.object()?;
        self.put(id, "plane", plane);
        if on_plane == 0 {
            let fp = self.object()?;
            self.put(id, "face_plane", fp);
            // 4 bytes, then the placement; 2 in some 2019 parts (found by the placement: a
            // rotation of unit rows, or none and a scale of 1)
            // (in 2016–2017 and 2020–2021 the face plane's read can end past the placement's
            // start)
            let fitted = self.legacy || matches!(self.version, 0 | 15000);
            let early = self.version != 0 && self.version < 11000;
            let k: isize = if (12000..13000).contains(&self.version) {
                // (a placement with a rotation first: one with none can fit by chance; 0
                // bytes in some 2019 parts)
                let rotated = |r: &Self, at: usize| r.b.get(at) == Some(&1) && r.placement_at(at);
                [4isize, 2, 6, 0]
                    .into_iter()
                    .find(|&k| rotated(self, self.p + k as usize))
                    .or_else(|| {
                        [4isize, 2, 6]
                            .into_iter()
                            .find(|&k| self.placement_at(self.p + k as usize))
                    })
                    .unwrap_or(4)
            } else if !fitted && (early || (13000..15000).contains(&self.version)) {
                // both placements (the second 3 bytes after the first), else the first alone
                let both = |r: &Self, at: usize| {
                    let len = if r.b.get(at) == Some(&1) {
                        1 + 72 + 32
                    } else {
                        1 + 32
                    };
                    r.placement_at(at) && r.placement_at(at + len + 3)
                };
                let ks = [4isize, 2, 6, 0, -1, -2, -3, -4, -5, -6, 1, 3, 5, 7, 8];
                let at = |k: isize| self.p.checked_add_signed(k);
                ks.into_iter()
                    .find(|&k| at(k).is_some_and(|a| both(self, a)))
                    .or_else(|| {
                        ks.into_iter()
                            .find(|&k| at(k).is_some_and(|a| self.placement_at(a)))
                    })
                    .unwrap_or(4)
            } else {
                4
            };
            self.p = self
                .p
                .checked_add_signed(k)
                .ok_or_else(|| ArchiveError::Other {
                    message: "placement before the stream".into(),
                    at: self.p,
                })?;
            self.rotation(id)?;
            let off = self.vec3()?;
            self.put(id, "offset", off);
            let s = self.f64()?;
            self.put(id, "scale", s);
            // a second placement: 3 bytes, has-rotation, the rotation, offset, scale; then u8,
            // u32 (41 bytes without the rotation). (Or none, in some 2019 parts: 3 bytes and
            // u32 4)
            if (12000..13000).contains(&self.version)
                && self.b.get(self.p + 3) == Some(&4)
                && self.peek_u32_at(self.p + 3) == 4
            {
                self.skip(3 + 4)?;
                return Ok(());
            }
            self.skip(3)?;
            if self.u8()? != 0 {
                let rot = vec![
                    Val::from(self.vec3()?),
                    Val::from(self.vec3()?),
                    Val::from(self.vec3()?),
                ];
                self.put(id, "rot2", rot);
            }
            let off = self.vec3()?;
            self.put(id, "offset2", off);
            let s = self.f64()?;
            self.put(id, "scale2", s);
            self.skip(5)?;
        } else if !self.legacy
            && (11000..12000).contains(&self.version) | (self.version >= 15000)
            && self.class_at(self.p).is_some_and(|c| c == "moRefPlane_c")
            && self.peek_u16_at(self.p + 2) == 0
        {
            // (and a hole's sketch, 2022: its plane written inside it)
            // (on an assembly's plane, 2018: the sketch's copy of it, a plane feature written
            // inside it, no placement)
            let h = self.object()?;
            self.put(id, "own_plane", h);
            return Ok(());
        } else if !self.legacy
            && self
                .class_at(self.p)
                .is_some_and(|c| c.ends_with("ProfileFeature_c"))
        {
            // (a sketch inside its feature (a hole's, 2022): no placement, the feature's next
            // sketch follows at once)
            return Ok(());
        } else {
            // (the plane a reference to an earlier one, 2019: a null, u32 −1, 0 and the sketch's
            // own copy of the plane, then the placement)
            if !self.legacy
                && self.peek_u16_at(self.p) == 0
                && self.peek_u32_at(self.p + 2) == u32::MAX
                && self.peek_u32_at(self.p + 6) == 0
                && self
                    .class_at(self.p + 10)
                    .is_some_and(|c| c == "moCompRefPlane_c" || c == "moCompFace_c")
            {
                self.skip(10)?;
                let h = self.object()?;
                self.put(id, "own_plane", h);
            }
            self.skip(6)?;
            self.rotation(id)?;
            self.skip(24)?;
            let s = self.f64()?;
            self.put(id, "scale", s);
            // 3 bytes and u32 4; or (a 2023 part) a second placement as a face sketch has:
            // 3 bytes, has-rotation, the rotation, offset, scale, u8, u32
            let f64_at = |r: &Self, at: usize| {
                r.b.get(at..at + 8)
                    .map(|x| f64::from_le_bytes(x.try_into().unwrap()))
            };
            let has_rot = self.b.get(self.p + 3).copied();
            let second = match has_rot {
                Some(0) => f64_at(self, self.p + 4 + 24) == Some(1.0),
                Some(1) => f64_at(self, self.p + 4 + 72 + 24) == Some(1.0),
                _ => false,
            };
            if self.peek_u32_at(self.p + 3) == 4 || !second {
                self.skip(3 + 4)?;
            } else {
                self.skip(3)?;
                if self.u8()? != 0 {
                    let rot = vec![
                        Val::from(self.vec3()?),
                        Val::from(self.vec3()?),
                        Val::from(self.vec3()?),
                    ];
                    self.put(id, "rot2", rot);
                }
                let off = self.vec3()?;
                self.put(id, "offset2", off);
                let s = self.f64()?;
                self.put(id, "scale2", s);
                self.skip(5)?;
            }
        }
        // (a 2017 sketch on a face can hold more placement data than read here: it ends,
        // as the others, with a scale of 1, a byte and u32 4, before the profile's
        // u32 −1; within 400 bytes, no object in between)
        // (in some, 3 bytes and u32 3: the end found as the u32 before the profile's −1)
        let end_at = |r: &Self, q: usize| {
            (3..=4).contains(&r.peek_u32_at(q))
                && r.b.get(q + 4..q + 8) == Some(&[0xff; 4][..])
                && (1..=3).any(|g| {
                    q >= g + 2
                        && r.b.get(q - g - 2..q - g) == Some(&[0xf0, 0x3f][..])
                        && r.b[q - g..q].iter().all(|&x| x == 0)
                })
        };
        let ended = self.p >= 4 && end_at(self, self.p - 4);
        if self.v2017()
            && !ended
            && let Some(k) = (0..400).find(|&k| end_at(self, self.p + k))
            && crate::archive::class_defs_in(&self.b[self.p..self.p + k]).is_empty()
        {
            self.skip(k + 4)?;
        }
        // (a read that ran on through the next feature's class definition overran the sketch, a 2025 one's
        // placement among them: back to the end mark before that definition)
        if !legacy
            && !ended
            && let Some(def) = (self.p.saturating_sub(120)..self.p).find(|&q| {
                self.b.get(q..q + 2) == Some(&[0xff, 0xff][..])
                    && self.object_starts_at(q, false)
                    && self.next_is_feature(q)
            })
            && let Some(q) = (def.saturating_sub(80)..def)
                .rev()
                .find(|&q| end_at(self, q))
        {
            self.p = q + 4;
            return Ok(());
        }
        // (the rest of a sketch first written in Config-0, in its profile, 2019: the placement's
        // read can end past that u32; back to it, within 40 bytes)
        if at_chains
            && !ended
            && !self.v2017()
            && let Some(k) = (5..=40).find(|&k| self.p >= k && end_at(self, self.p - k))
        {
            self.p -= k - 4;
        }
        Ok(())
    }

    fn rotation(&mut self, id: usize) -> Res<()> {
        if self.u8()? != 0 {
            let rot = vec![
                Val::from(self.vec3()?),
                Val::from(self.vec3()?),
                Val::from(self.vec3()?),
            ];
            self.put(id, "rot", rot);
        }
        Ok(())
    }

    /// Lines or arcs: u16 count, u32, then per entity u32 order, i32 id, attributes, u16 start,
    /// u16 end, u16 a (0 = construction), u16 b, f64 −1, u32 type; arcs add u16 centre, four
    /// i32 and a u16. Values: [order, id, ext, start, end, a, b, type, centre]. An arc of type
    /// u32 −1 runs clockwise from its start: its ends are given swapped, so that every arc runs
    /// counter-clockwise from start to end.
    fn segments(&mut self, arc: bool) -> Res<Vec<Val>> {
        let n = self.u16()?;
        self.skip(4)?;
        let mut out = Vec::new();
        for _ in 0..n {
            let order = self.u32()?;
            let sid = self.i32()?;
            // (the first byte of the attributes' tail: 4 for a segment, 8 more for a
            // construction one, 1 more for one tied to outside geometry)
            let tail_at = self.p + 37;
            let ext = self.attrs()?;
            let tail = self.b.get(tail_at).copied().unwrap_or(0);
            let s = self.u16()?;
            let e = self.u16()?;
            let a = self.u16()?;
            // (a is 0 for construction geometry, and also for some that isn't: the tail says,
            // where the attributes hold no object)
            let a = if a == 0 && matches!(ext, Val::Null) && tail == 4 {
                1
            } else {
                a
            };
            let b = self.u16()?;
            self.skip(8)?;
            let t = self.u32()?;
            let (s, e) = if arc && t == u32::MAX { (e, s) } else { (s, e) };
            let mut v = vec![
                Val::from(order),
                Val::from(sid),
                ext,
                Val::from(s),
                Val::from(e),
                Val::from(a),
                Val::from(b),
                Val::from(t),
            ];
            if arc {
                v.push(Val::from(self.u16()?));
                self.skip(18)?;
            }
            out.push(Val::List(v));
        }
        Ok(out)
    }

    /// A 2018 sketch's splines: u16 n, 4 bytes, then per spline a segment's record (as
    /// [`Self::segments`]'), u16, the control points' list (`cptsSplineList_c`) and the
    /// curve's data.
    fn spline_records(&mut self) -> Res<Vec<Val>> {
        let n = self.u16()?;
        self.skip(4)?;
        let mut out = Vec::new();
        for _ in 0..n {
            let order = self.u32()?;
            let sid = self.i32()?;
            let ext = self.attrs()?;
            let s = self.u16()?;
            let e = self.u16()?;
            let a = self.u16()?;
            let b = self.u16()?;
            self.skip(8)?;
            let t = self.u32()?;
            self.skip(2)?;
            let pts = self.object()?;
            // (then 84 bytes, u16 1, the knots (u32 n, n f64), the control points (u32 n,
            // n × 3 f64), u32, i32 m and when m ≥ 0 u32 n and n f64, 32 bytes, u32 flag: when
            // 0xfe000001 a compressed copy (28 bytes, u32 length, the bytes) and 10 bytes;
            // then 4 bytes)
            self.skip(84)?;
            self.skip(2)?;
            let nk = self.u32()?;
            if nk > 10_000 {
                return self.err(format!("spline: {nk} knots"));
            }
            self.skip(8 * nk as usize)?;
            let nc = self.u32()?;
            if nc > 10_000 {
                return self.err(format!("spline: {nc} control points"));
            }
            self.skip(24 * nc as usize)?;
            self.skip(4)?;
            let m = self.i32()?;
            if m >= 0 {
                let c = self.u32()?;
                self.skip(8 * c.min(10_000) as usize)?;
            }
            self.skip(32)?;
            if self.u32()? == 0xfe00_0001 {
                self.skip(28)?;
                let len = self.u32()?;
                self.skip(len as usize + 10)?;
            }
            self.skip(4)?;
            out.push(Val::List(vec![
                Val::from(order),
                Val::from(sid),
                ext,
                Val::from(s),
                Val::from(e),
                Val::from(a),
                Val::from(b),
                Val::from(t),
                pts,
            ]));
        }
        Ok(out)
    }

    /// Relations constraining `k` entities: u16 count, then per relation 8 bytes, i32 −1, 16
    /// bytes (14 in 2011), u32 type (`swConstraintType_e`), u32 2, (2011: u16), u16, i16, u16,
    /// the handles, and per arity a tail. Values: [type, handles...].
    fn relations(&mut self, k: usize, extra: usize) -> Res<Vec<Val>> {
        let n = self.u16()?;
        let mut out = Vec::new();
        for _ in 0..n {
            // the stretch before the type is 14 bytes in 2011, 16 in 2022, 17 in 2025. The
            // type is followed by u32 2 in all but a few (a 2011 loft's sketch): that picks
            // another length only when the version's own doesn't fit
            self.skip(8 + 4)?;
            let own = match self.version {
                _ if self.legacy => 14,
                v if v >= 18000 => 17,
                _ => 16,
            };
            // (u16 2 and a u16: 1 in some 2019 relations)
            let fits = |m: usize| self.peek_u32_at(self.p + m + 4) == 2;
            let mid = if fits(own) {
                own
            } else {
                [16, 17, 14, 15, 18]
                    .into_iter()
                    .find(|&m| fits(m))
                    .unwrap_or(own)
            };
            self.skip(mid)?;
            let t = self.u32()?;
            self.skip(4)?;
            // (a u16 more where the stretch is 14 bytes: 2011, and up to 2016)
            if self.legacy || mid == 14 {
                self.skip(2)?;
            }
            self.skip(6)?;
            let mut v = vec![Val::from(t)];
            for _ in 0..k {
                v.push(self.object()?);
            }
            // (a relation to a spline, 2018 and 2019: u16, u16 1 and an array of its helper
            // data (sgDimEntityHelpData_c or nulls), then a tail of 34 bytes)
            let spline = k == 2
                && (11000..13000).contains(&self.version)
                && (1..=4).contains(&self.peek_u16())
                && self.class_at(self.p + 4).is_some_and(|c| c == "suObArray");
            if spline {
                self.skip(4)?;
                v.push(self.object()?);
            }
            match k {
                2 if spline => self.skip(34)?,
                2 => self.skip(8 + 8 + 24)?,
                3 => self.skip(6)?,
                _ => {}
            }
            self.skip(extra)?;
            out.push(Val::List(v));
        }
        Ok(out)
    }

    /// A circular sketch pattern: u32 23, u32 24, u32 1, 6 bytes, u16 n, u16 n, 24 bytes, a
    /// line handle, 4 bytes, a line handle, 6 bytes, an arc handle, 8 bytes, the centre point's
    /// handle, u32 1, u16, the count dimension (fitted on one part). Values: [kind 23, n,
    /// handle, handle, handle, centre, count dimension].
    fn sketch_pattern(&mut self) -> Res<Val> {
        let kind = self.u32()?;
        // (a linear pattern's direction, 2018: u32 kind (7, 27, 34), u32 12 or 42, u32 1, 6
        // bytes, u16 n, u16, 28 bytes (the direction's three doubles last), two line handles,
        // 10 bytes, the count dimension, then 26 bytes from a u32 76)
        if (11000..12000).contains(&self.version)
            && matches!(self.peek_u32_at(self.p), 12 | 42)
            && self.peek_u32_at(self.p + 4) == 1
        {
            self.skip(8 + 6)?;
            let n = self.u16()?;
            self.skip(2 + 28)?;
            // (4 bytes more after a handle to no line, id 0x777f)
            let a = self.object()?;
            if !self.object_starts_at(self.p, false) && self.object_starts_at(self.p + 4, false) {
                self.skip(4)?;
            }
            let b = self.object()?;
            if !self.object_starts_at(self.p + 10, false)
                && self.object_starts_at(self.p + 14, false)
            {
                self.skip(4)?;
            }
            self.skip(10)?;
            let count = self.object()?;
            let tail = &self.b[self.p..self.b.len().min(self.p + 64)];
            let k = tail
                .windows(8)
                .position(|w| w == [0x4c, 0, 0, 0, 2, 0, 0, 0])
                .ok_or_else(|| ArchiveError::Other {
                    message: "linear sketch pattern: no tail".into(),
                    at: self.p,
                })?;
            self.skip(k + 26)?;
            return Ok(Val::List(vec![Val::from(kind), Val::from(n), a, b, count]));
        }
        self.skip(8 + 6)?;
        let n = self.u16()?;
        self.skip(2 + 24)?;
        let a = self.object()?;
        self.skip(4)?;
        let b = self.object()?;
        self.skip(6)?;
        let c = self.object()?;
        // (8 bytes; 4 in a 2020 part's)
        let gap = if !self.object_starts_at(self.p + 8, false)
            && self.object_starts_at(self.p + 4, false)
        {
            4
        } else {
            8
        };
        self.skip(gap)?;
        let centre = self.object()?;
        self.skip(6)?;
        let count = self.object()?;
        Ok(Val::List(vec![
            Val::from(kind),
            Val::from(n),
            a,
            b,
            c,
            centre,
            count,
        ]))
    }

    fn sketch_dim_head(&mut self, id: usize) -> Res<()> {
        self.skip(4)?;
        let p = self.object()?;
        self.put(id, "param", p);
        // u8, then the dimension's tolerance (moDimTolerance_c; null when it has none)
        self.skip(1)?;
        let t = self.object()?;
        self.put(id, "tolerance", t);
        let i = self.u32()?;
        self.put(id, "sketch_id", i);
        // 16 bytes; 17 from 2025, as in the relations
        self.skip(if self.version >= 18000 { 17 } else { 16 })?;
        Ok(())
    }

    /// The tail after a reference to outside geometry: a version block, then (version ≥ 15000)
    /// a backed-up copy of the entity, else two u32 and its name.
    fn ext_ref_tail(&mut self, id: usize) -> Res<()> {
        let at = self.p;
        if self.legacy {
            self.skip(34)?;
            let v = self.peek_u32_at(at + 30);
            self.put(id, "version", v);
            self.skip(10)?;
            let s = self.str()?;
            self.put(id, "name", s);
            return Ok(());
        }
        // up to 2019 (version 12000) the block holds two i32 −12345 (at 18..26), the version
        // 12 bytes after the first; the name starts 26 bytes after it in 2015, 34 up to 2018,
        // 38 in 2019
        // (an owner without the block reads on as below)
        const TWO: [u8; 8] = [0xc7, 0xcf, 0xff, 0xff, 0xc7, 0xcf, 0xff, 0xff];
        // (three marks in some 2019 parts: the later block, below)
        let two = (self.version != 0 && self.version < 13000)
            .then(|| crate::container::find(&self.b[..self.b.len().min(at + 100)], &TWO, at))
            .flatten()
            .filter(|&q| self.b.get(q + 8..q + 12) != Some(&TWO[..4]));
        if let Some(q) = two {
            let v = self.peek_u32_at(q + 12);
            self.put(id, "version", v);
            let d = match self.version {
                v if v < 9000 => 26,
                v if v < 12000 => 34,
                _ => 38,
            };
            // (no name in some: a 2017 part's helix edge in an equation, where the next object
            // follows 30 bytes after the first mark)
            let str_at = |r: &Self, at: usize| r.b.get(at..at + 3) == Some(&[0xff, 0xfe, 0xff][..]);
            // (32 from 2018)
            if !str_at(self, q + d)
                && let Some(k) = [30, 32]
                    .into_iter()
                    .find(|&k| self.object_starts_at(q + k, false))
            {
                self.skip(q + k - self.p)?;
                return Ok(());
            }
            self.skip(q + d - self.p)?;
            // (an axis's line, in 2019: its points before the name)
            let name_at =
                |r: &Self, at: usize| r.b.get(at..at + 3) == Some(&[0xff, 0xfe, 0xff][..]);
            if (12000..13000).contains(&self.version)
                && !name_at(self, self.p)
                && let Some(k) = (1..120).find(|&k| name_at(self, self.p + k))
                && crate::archive::class_defs_in(&self.b[self.p..self.p + k]).is_empty()
            {
                self.skip(k)?;
            }
            let s = self.str()?;
            self.put(id, "name", s);
            return Ok(());
        }
        // 52 bytes (version at 34); 56 from 2023 (version 16000). The block holds three i32
        // −12345 at 18..30; some owners write bytes of their own before it (a plane reference
        // 4), so the block is found by them
        const MARK: [u8; 12] = [
            0xc7, 0xcf, 0xff, 0xff, 0xc7, 0xcf, 0xff, 0xff, 0xc7, 0xcf, 0xff, 0xff,
        ];
        // (within 16 bytes; or 64 to 80 further, past zero bytes only, before a backed-up copy: a 2025 converted
        // edge's)
        let zeros =
            |r: &Self, a: usize, b: usize| r.b.get(a..b).is_some_and(|z| z.iter().all(|&x| x == 0));
        let at = match crate::container::find(&self.b[..self.b.len().min(at + 220)], &MARK, at + 18)
        {
            Some(q) if q - 18 <= at + 16 => q - 18,
            Some(q)
                if (at + 64..=at + 80).contains(&(q - 18))
                    && zeros(self, at, q - 18)
                    && [0, 2, 4, 6].into_iter().any(|k| {
                        self.class_at(q - 18 + if self.version >= 16000 { 56 } else { 52 } + k)
                            .is_some_and(|c| c.ends_with("BackedUpData_c"))
                    }) =>
            {
                q - 18
            }
            _ => at,
        };
        self.skip(at - self.p)?;
        self.skip(if self.version >= 16000 { 56 } else { 52 })?;
        let v = self.peek_u32_at(at + 34);
        self.put(id, "version", v);
        // (a backed-up copy also in some 2020 parts: an object starts here)
        let backup = |c: String| c.ends_with("BackedUpData_c");
        let str_at = |r: &Self, at: usize| r.b.get(at..at + 3) == Some(&[0xff, 0xfe, 0xff][..]);
        // (6 bytes on in a 2025 part, its edge's block from 2019)
        let backup_at = [0, 2, 4, 6]
            .into_iter()
            .find(|&k| self.class_at(self.p + k).is_some_and(backup));
        if let Some(k) = backup_at.filter(|_| v < 15000) {
            self.skip(k)?;
            let b = self.object()?;
            self.put(id, "backup", b);
        } else if v >= 15000 || self.class_at(self.p).is_some_and(backup) {
            let b = self.object()?;
            self.put(id, "backup", b);
        } else if self.config0
            && !str_at(self, self.p + 8)
            && let Some(k) = [0, 2]
                .into_iter()
                .find(|&k| self.peek_u32_at(self.p + k) == 1)
        {
            // (a sketch's converted edge in Config-0: no name; the sketch's own data, u32 1,
            // follows, 2 bytes on in a 2022 part)
            self.skip(k)?;
        } else if self.config0
            && !str_at(self, self.p + 8)
            && let Some(k) = (0..160).find(|&k| str_at(self, self.p + k))
            && crate::archive::class_defs_in(&self.b[self.p..self.p + k]).is_empty()
        {
            // (an axis's line in Config-0: its points before the name)
            self.skip(k)?;
            let s = self.str()?;
            self.put(id, "name", s);
        } else {
            self.skip(8)?;
            let s = self.str()?;
            self.put(id, "name", s);
        }
        Ok(())
    }

    /// The header of features that make or change a body: codes, boss (101) or cut (102), the
    /// bodies acted on.
    fn body_header(&mut self, id: usize, short: bool) -> Res<()> {
        let start = self.p;
        self.skip(if short { 8 } else { 10 })?;
        // (u16 1, u16 code) pairs: one, then u32 n and n more
        let mut codes = vec![Val::from(self.u32()? >> 16)];
        let nc = self.u32()?;
        let op_fits = |r: &Self, at: usize| {
            (101..=130).contains(&r.peek_u32_at(at + 4)) && r.peek_u32_at(at + 8) == 3
        };
        let op_plausible = |r: &Self, at: usize| (101..=130).contains(&r.peek_u32_at(at + 4));
        // (14 bytes before the codes in a 2016 pattern's: 4 more)
        let wide = !short
            && self.early_node()
            && !(nc < 64 && op_plausible(self, self.p + 4 * nc as usize + 2))
            && {
                let n2 = self.peek_u32_at(start + 18);
                n2 < 64 && op_plausible(self, start + 22 + 4 * n2 as usize + 2)
            };
        if wide {
            self.p = start + 14;
            codes = vec![Val::from(self.u32()? >> 16)];
            let nc = self.u32()?;
            for _ in 0..nc {
                codes.push(Val::from(self.u32()? >> 16));
            }
            self.skip(2)?;
        } else if nc < 64 && op_plausible(self, self.p + 4 * nc as usize + 2) {
            for _ in 0..nc {
                codes.push(Val::from(self.u32()? >> 16));
            }
            self.skip(2)?;
        } else {
            // a layout with a shorter head (16 bytes in a 2023 part): found by the op code
            // (101–130) and the u32 3 after it
            let Some(q) = (start + 4..start + 64).find(|&q| op_fits(self, q)) else {
                // (the head as cadmpeg's sldprt.md §2 gives it, with references and no op
                // code: a 2023 mirror's)
                self.p = start;
                if self.spec_body_head(id).is_ok() {
                    return Ok(());
                }
                return Err(ArchiveError::Other {
                    message: "body header: no op code".into(),
                    at: start,
                });
            };
            codes.clear();
            self.p = q;
        }
        self.put(id, "codes", codes);
        // u32 k and k op codes (1; 2 in a 2019 extrude's), then u32 3
        let k = self.peek_u32_at(self.p) as usize;
        let ops = |r: &Self| {
            (2..=4).contains(&k)
                && (0..k).all(|i| (101..=130).contains(&r.peek_u32_at(r.p + 4 + 4 * i)))
                && r.peek_u32_at(r.p + 4 + 4 * k) == 3
        };
        let more = if ops(self) { k - 1 } else { 0 };
        self.skip(4)?;
        let op = self.u32()?;
        self.put(id, "op", op);
        self.skip(4 * more)?;
        self.skip(4)?;
        let n = self.u32()?;
        let mut scope = Vec::new();
        for _ in 0..n {
            self.skip(2)?;
            scope.push(self.object_as("moCompSolidBody_c")?);
            // (the body's face ends 2 bytes later in some 2019 parts: the count is small)
            if !self.legacy && self.peek_u32_at(self.p) >= 64 && self.peek_u32_at(self.p + 2) < 64 {
                self.skip(2)?;
            }
            let k = self.u32()?;
            self.skip(4 * k as usize + 12)?;
        }
        self.put(id, "scope", scope);
        self.skip(8)?;
        Ok(())
    }

    /// A feature body head as cadmpeg's sldprt.md §2 gives it: u32 0, u16 0, u16 h, u16 0,
    /// u16 n and n objects, u32 f (and when 1, u16 n and n objects), u16 0 when h is 1, u32 m
    /// and m u32, u32 t, u32 g; then when g is 1 u16 n (1 to 3) and n objects (the bodies),
    /// else u32 e and u16 x, and when x is 0 u16 1, 18 bytes and u32 1, when 1 u16 m and the
    /// per-body chooser.
    fn spec_body_head(&mut self, id: usize) -> Res<()> {
        if self.u32()? != 0 || self.u16()? != 0 {
            return self.err("body head: not 0");
        }
        let h = self.u16()?;
        if h > 1 || self.u16()? != 0 {
            return self.err("body head: h");
        }
        let n = self.u16()?;
        if n > 64 {
            return self.err("body head: inputs");
        }
        let inputs = self.objects_n(n.into())?;
        self.put(id, "inputs", inputs);
        let f = self.u32()?;
        if f > 1 {
            return self.err("body head: f");
        }
        if f == 1 {
            let n = self.u16()?;
            if n > 64 {
                return self.err("body head: f objects");
            }
            self.objects_n(n.into())?;
        }
        if h == 1 && self.u16()? != 0 {
            return self.err("body head: h tail");
        }
        let m = self.u32()?;
        if m > 1000 {
            return self.err("body head: m");
        }
        self.skip(4 * m as usize)?;
        let t = self.u32()?;
        self.put(id, "t", t);
        let g = self.u32()?;
        if t > 3 || g > 1 {
            return self.err("body head: t, g");
        }
        if g == 1 {
            let n = self.u16()?;
            if !(1..=3).contains(&n) {
                return self.err("body head: bodies");
            }
            let scope = self.objects_n(n.into())?;
            self.put(id, "scope", scope);
        } else {
            self.u32()?;
            let x = self.u16()?;
            if x == 0 {
                self.skip(2 + 18 + 4)?;
            } else {
                self.u16()?;
                let c = self.object()?;
                self.put(id, "bodies", c);
            }
        }
        Ok(())
    }

    /// After the body header of extrude, cut, revolve and split line: the per-body chooser, the
    /// bounding box, the owner, extra groups, a u32.
    fn body_tail(&mut self, id: usize) -> Res<()> {
        let b = self.object()?;
        self.put(id, "bodies", b);
        self.skip_to_box()?;
        let bb = self.object()?;
        // 2016–2020: after a box, u16 n, n × u32, u32, the box's owner (read inside the box
        // from 2022)
        let box19 = (9000..14000).contains(&self.version)
            && self.class_of(&bb) == Some("moBBoxCenterData_c");
        self.put(id, "bbox", bb);
        if box19 {
            self.box_owner19()?;
        }
        self.skip(6)?;
        let o = self.object()?;
        self.put(id, "owner", o);
        self.extra_groups(box19)?;
        self.skip(4)?;
        Ok(())
    }

    /// (2019–2020) after a bounding box: u16 n, n × u32, u32, the box's owner.
    fn box_owner19(&mut self) -> Res<()> {
        let n = self.u16()?;
        self.skip(4 * usize::from(n.min(64)))?;
        self.skip(4)?;
        let o = self.object()?;
        // (2016: in its place, another body's chooser, its box and that box's owner)
        if self.class_of(&o) == Some("moPerBodyChooserData_c") {
            self.skip_to_box()?;
            self.object()?;
            return self.box_owner19();
        }
        Ok(())
    }

    /// 4 bytes before a body's box; 2 where the faces before it read 2 bytes long (2016).
    fn skip_to_box(&mut self) -> Res<()> {
        let bbox = |r: &Self, k: usize| {
            r.class_at(r.p + k)
                .is_some_and(|c| c == "moBBoxCenterData_c")
        };
        let k = if !bbox(self, 4) && bbox(self, 2) {
            2
        } else {
            4
        };
        // (a face before it that read up to 8 bytes long, in a 2020 part: the box already
        // started, past bytes that hold no object)
        if !bbox(self, k)
            && (13000..15000).contains(&self.version)
            && let Some(d) = (1..=8).find(|&d| {
                self.p >= d
                    && self
                        .class_at(self.p - d)
                        .is_some_and(|c| c == "moBBoxCenterData_c")
            })
        {
            self.p -= d;
            return Ok(());
        }
        self.skip(k)
    }

    fn extra_groups(&mut self, box19: bool) -> Res<()> {
        let ng = self.u32()?;
        self.skip(4)?;
        for _ in 0..ng {
            self.rep_chains = true;
            let g = self.object();
            self.rep_chains = false;
            g?;
            self.skip_to_box()?;
            self.object()?;
            if box19 {
                self.box_owner19()?;
            }
            self.skip(2)?;
        }
        self.skip(8)?;
        Ok(())
    }

    /// A face or edge picked by name: u32 1, u32 0, u32 kind (6 face, 4 edge), u8, u16, u8,
    /// u32 tag, a 64-bit key twice, u16, the naming tree, a tail.
    fn topo_ref(&mut self, id: usize, class: &str) -> Res<()> {
        self.skip(8)?;
        let kind = self.u32()?;
        self.put(id, "kind", kind);
        self.skip(4)?;
        let tag = self.u32()?;
        self.put(id, "tag", tag);
        self.skip(16 + 2)?;
        if class == "moVertexRef_c" {
            // named like a face (the faces meeting there), with an edge's tail
            let reps = self.null_list()?;
            self.put(id, "reps", reps);
            self.skip_flex(if self.legacy { 2 } else { 14 })?;
        } else if class == "moFaceRef_c" {
            let reps = self.null_list()?;
            self.put(id, "reps", reps);
            // (in Config-0, where a representation follows the list: further chains too)
            let rep_next = self.config0
                && self
                    .class_at(self.p)
                    .is_some_and(|c| c.ends_with("IdRep_c"));
            if self.rep_chains || rep_next {
                // further chains, each null-terminated, ended by an empty one. Some files write
                // none and no terminator: the tail (its version at offset 6) follows at once
                let version_like = |v: u32| (4000..=40000).contains(&v);
                let tail_now = !self.legacy
                    && self.peek_u16() == 0
                    && version_like(self.peek_u32_at(self.p + 6));
                if !tail_now {
                    loop {
                        let l = self.null_list()?;
                        if l.is_empty() {
                            break;
                        }
                    }
                }
            }
            // 6 bytes in 2011, 18 in 2022, 20 in 2019 (2 fewer for a body's only face)
            let n = if self.legacy { 6 } else { 18 } - if kind == 1 { 2 } else { 0 };
            // (the length a file settled on can be too long for a face that the next face
            // follows at once, as in a 2020 part's lists: then up to 10 bytes shorter, where
            // that face starts. 2020 and 2021 only: in 2019 a feature written inside the
            // face's owner can start there)
            // (in Config-0, a face in a list of named faces, 2018: the next name follows
            // sooner)
            let str_in = (self.config0 && !self.legacy)
                .then(|| {
                    (0..n).find(|&k| {
                        self.b.get(self.p + k..self.p + k + 3) == Some(&[0xff, 0xfe, 0xff][..])
                            && self.b[self.p..self.p + k].iter().all(|&x| x == 0)
                    })
                })
                .flatten();
            if let Some(k) = str_in {
                self.skip(k)?;
                return Ok(());
            }
            let fitted = self.legacy || !(13000..15000).contains(&self.version);
            let settled = self.flex.get(&n).copied().unwrap_or(n);
            let shorter = (!fitted)
                .then_some(settled)
                .filter(|&m| {
                    !self.object_starts_at(self.p + m, false)
                        && !(!self.flex.contains_key(&n)
                            && [-2isize, 2, -4, 4, -6, 6, -8, 8]
                                .iter()
                                .filter_map(|d| n.checked_add_signed(*d))
                                .any(|k| self.object_starts_at(self.p + k, false)))
                })
                .and_then(|m| {
                    (1..=5)
                        .map(|d| 2 * d)
                        .filter_map(|d| m.checked_sub(d))
                        .find(|&k| {
                            self.class_at(self.p + k)
                                .is_some_and(|c| c == "moFaceRef_c")
                        })
                });
            match shorter {
                Some(k) => self.skip(k)?,
                None => self.skip_flex(n)?,
            }
        } else {
            let mut r = self.chain_object()?;
            // (a wire edge's, kind 5, in a 2017 part: null slots before its representation)
            if matches!(r, Val::Null) && !self.legacy {
                let zeros = |s: &Self, k: usize| {
                    s.b.get(s.p..s.p + k)
                        .is_some_and(|z| z.iter().all(|&x| x == 0))
                };
                let rep_at = |s: &Self, k: usize| {
                    s.class_at(s.p + k).is_some_and(|c| c.ends_with("IdRep_c"))
                };
                if let Some(k) = [2, 4, 6, 8]
                    .into_iter()
                    .find(|&k| zeros(self, k) && rep_at(self, k))
                {
                    self.skip(k)?;
                    r = self.chain_object()?;
                }
            }
            self.put(id, "rep", r);
            // further reps after the chain (2019: an edge of a sketch's converted or offset
            // edges); then a null and a tail: 14 bytes in all, fewer in a list of edges (where
            // the next edge follows)
            let mut more = Vec::new();
            let rep = |r: &Self| {
                r.class_at(r.p).is_some_and(|c| c.ends_with("IdRep_c"))
                    || r.unnamed_shifted().is_some()
            };
            // (also in a shifted trial read of a later file: a pattern's direction edge, named
            // by both its faces)
            // (and in Config-0: a 2023 sketch's converted edge)
            if !self.legacy
                && ((9000..15000).contains(&self.version) || self.class_shift > 0 || self.config0)
            {
                while rep(self) {
                    more.push(self.chain_object()?);
                }
            }
            // (2022 on: further chains of a trimmed edge's representations)
            if !self.legacy && self.version >= 15000 && more.is_empty() {
                // (after up to 6 zero bytes, 2024)
                let next = |r: &Self| {
                    [0, 2, 4, 6].into_iter().find(|&k| {
                        r.b.get(r.p..r.p + k)
                            .is_some_and(|z| z.iter().all(|&x| x == 0))
                            && r.class_at(r.p + k).is_some_and(|c| {
                                c.ends_with("TrimEdgeIdRep_c")
                                    || (k == 0 && c.ends_with("EdgeIdRep_c"))
                            })
                    })
                };
                while let Some(k) = next(self) {
                    self.skip(k)?;
                    more.push(self.chain_object()?);
                }
            }
            if more.is_empty() && self.early_node() {
                // (4 bytes up to 2016: taken where the next object starts after them, else the
                // length settled in the file)
                if self.object_starts_at(self.p + 4, false) {
                    self.skip(4)?;
                } else {
                    self.skip_flex(4)?;
                }
            } else if more.is_empty() {
                self.skip_flex(if self.legacy { 2 } else { 14 })?;
            } else {
                // (8 after trim reps, an offset's contour)
                let trims = more.iter().any(|v| {
                    self.class_of(v)
                        .is_some_and(|c| c.ends_with("TrimEdgeIdRep_c"))
                });
                self.put(id, "more_reps", more);
                let k = if self.early_node() {
                    // (up to 2016: 4 bytes, as after a single chain; also where a u16 and an
                    // object follow, the box after a contour's last edge)
                    let at = |k: usize| self.object_starts_at(self.p + k, false);
                    if at(4) || at(6) && self.peek_u16_at(self.p + 4) < 64 {
                        4
                    } else {
                        [2, 6].into_iter().find(|&k| at(k)).unwrap_or(4)
                    }
                } else if trims {
                    // (16 in a 2025 sketch's: where the next edge starts)
                    if !self.object_starts_at(self.p + 8, false)
                        && self.object_starts_at(self.p + 16, false)
                    {
                        16
                    } else {
                        8
                    }
                } else {
                    // (no object after any: the zeros, where 6 or 8 of them come before data
                    // (a 2019 sketch's last edge, the list's end after it))
                    [6, 8, 14]
                        .into_iter()
                        .find(|&k| self.object_starts_at(self.p + k, false))
                        .or_else(|| Some(self.zero_run(14)).filter(|z| matches!(z, 6 | 8)))
                        .unwrap_or(14)
                };
                self.skip(k)?;
            }
        }
        Ok(())
    }

    fn null_list(&mut self) -> Res<Vec<Val>> {
        let mut out = Vec::new();
        loop {
            match self.chain_object()? {
                Val::Null => return Ok(out),
                v => out.push(v),
            }
        }
    }

    /// Objects read in order, each within `gap` bytes of the last (bytes not split yet), up to
    /// the next feature or the stream's end; an error where none follows within reach.
    fn walk_to_next_feature(&mut self, gap: usize) -> Res<Vec<Val>> {
        let mut out = Vec::new();
        for _ in 0..4096 {
            if self.b.len().saturating_sub(self.p) <= 64
                && self.b[self.p..].iter().all(|&x| x == 0 || x == 0xff)
            {
                self.p = self.b.len();
                return Ok(out);
            }
            // (an object of a class known here: in the bytes between, a number can look like a
            // reference)
            let k = (0..=gap)
                .find(|&k| self.class_at(self.p + k).is_some())
                .ok_or(ArchiveError::Other {
                    message: "walk: no object".into(),
                    at: self.p,
                })?;
            if self.next_is_feature(self.p + k) {
                self.skip(k)?;
                return Ok(out);
            }
            self.skip(k)?;
            out.push(self.object()?);
        }
        self.err("walk: too many objects")
    }

    /// From 2025, up to `max` u32 (`ints`) before a rep's child: read while no object starts
    /// (a null child is a u16 0, so only non-null starts end them).
    fn ints_to_object(&mut self, id: usize, max: usize) -> Res<()> {
        // (and 2012-2014)
        if !self.mid() && (self.legacy || self.version < 18000) {
            return Ok(());
        }
        let mut ints = Vec::new();
        while ints.len() < max && !self.object_starts_at(self.p, false) {
            // (a null child, then the next object)
            if self.peek_u16() == 0 && self.object_starts_at(self.p + 2, false) {
                break;
            }
            ints.push(Val::from(self.u32()?));
        }
        if !ints.is_empty() {
            self.put(id, "ints2", ints);
        }
        Ok(())
    }

    fn rep_head(&mut self, id: usize) -> Res<()> {
        let c = self.object()?;
        self.put(id, "ctx", c);
        let f = self.object_as("moFR_c")?;
        self.put(id, "fr", f);
        Ok(())
    }

    /// A rep's child (always its last field). A rep a chain reader reads directly leaves it to
    /// the chain reader ([`Self::chain_object`]), which reads the chain flat: a face can be
    /// named by hundreds of neighbours.
    fn child(&mut self, id: usize) -> Res<()> {
        if self.chain_depth.is_some_and(|d| self.depth == d + 1) {
            self.pending_child = Some(id);
            return Ok(());
        }
        let c = self.rep_object()?;
        self.put(id, "child", c);
        Ok(())
    }

    /// A rep and the chain of children under it, read one after another (not nested).
    fn chain_object(&mut self) -> Res<Val> {
        let saved = self.chain_depth.replace(self.depth);
        let first = self.rep_object();
        let mut res = first;
        while res.is_ok() {
            let Some(pid) = self.pending_child.take() else {
                break;
            };
            match self.rep_object() {
                Ok(c) => self.put(pid, "child", c),
                Err(e) => res = Err(e),
            }
        }
        self.pending_child = None;
        self.chain_depth = saved;
        res
    }

    /// A face's naming representation. In files where its class is one of `Config-0`'s and has
    /// no name here, the class is told by trying each representation's layout: the first that
    /// reads with plausible values and is followed by an object or a null is taken (and kept
    /// for the class).
    fn rep_object(&mut self) -> Res<Val> {
        // (also an archive class no definition read names, in a shifted trial read: tried the
        // same way, named in the reader's classes)
        // (in a shifted trial read, one named as a class that isn't a representation also:
        // the name came from a guess in a stretch stepped over)
        let not_rep = || {
            let t = self.peek_u16();
            let k = self.shifted(u32::from(t & 0x7fff));
            (self.class_shift > 0
                && t & 0x8000 != 0
                && t != 0xffff
                && k >= self.start
                && self.class_name(k).is_some_and(|c| !c.ends_with("IdRep_c")))
            .then_some(k)
        };
        let (k, own) = match (
            self.unnamed_preloaded(),
            self.unnamed_shifted().or_else(not_rep),
        ) {
            (Some(k), _) => (k, false),
            (None, Some(k)) => (k, true),
            (None, None) => return self.object(),
        };
        let before = own.then(|| self.classes.get(&k).cloned()).flatten();
        let name = |r: &mut Self, cand: &'static str| {
            if own {
                r.classes.insert(
                    k,
                    crate::archive::Class {
                        name: cand.to_string(),
                        index: k,
                    },
                );
            } else {
                r.pre.insert(k, cand);
            }
        };
        const REPS: [&str; 6] = [
            "moFromSktEntSurfIdRep_c",
            "moEndFaceSurfIdRep_c",
            "moFromSktEnt3IntSurfIdRep_c",
            "moEndFace3IntSurfIdRep_c",
            "moFilletSurfIdRep_c",
            "moSimpleSurfIdRep_c",
        ];
        // every candidate that reads with plausible values and leaves a plausible next tag;
        // the one that reads furthest is taken (a short misread leaves the rest of its chain
        // unread), the first in order on a tie
        let mut best: Option<(usize, &str)> = None;
        for cand in REPS {
            let cp = self.checkpoint();
            name(self, cand);
            if let Ok(v) = self.object() {
                let o = v.index().and_then(|i| self.get(i));
                // sketch entity ids start at 1; a cap is end 0 or 1, then 0; a side face's three
                // ints are (entity, −1, 0)
                let plausible = o.is_some_and(|o| {
                    o.u("entity").is_none_or(|e| (1..100_000).contains(&e))
                        && o.u("end").is_none_or(|e| e <= 1)
                        && o.u("b").is_none_or(|b| b == 0)
                        && o.u("a").is_none_or(|e| e < 100_000)
                        // (in a shifted trial read, an end face's third int is small: a class
                        // tag read as one isn't)
                        && (!own
                            || o.get("c")
                                .and_then(Val::as_i64)
                                .is_none_or(|c| c.abs() < 0x8000))
                        && o.list("ints")
                            .first()
                            .and_then(Val::as_i64)
                            .is_none_or(|e| (1..100_000).contains(&e))
                        && o.list("ints")
                            .get(1)
                            .and_then(Val::as_i64)
                            .is_none_or(|e| e == -1)
                });
                let next = self.peek_u16();
                let ok = plausible
                    && (next == 0
                        || self.object_starts_at(self.p, false)
                        || self.unnamed_shifted().is_some()
                        || next < 0x7fff);
                if ok && best.is_none_or(|(end, _)| self.p > end) {
                    best = Some((self.p, cand));
                }
            }
            self.rollback(cp);
            self.pending_child = None;
            if own {
                match &before {
                    Some(c) => self.classes.insert(k, c.clone()),
                    None => self.classes.remove(&k),
                };
            }
        }
        if let Some((_, cand)) = best {
            name(self, cand);
            return self.object();
        }
        self.object()
    }

    /// A plane on a face (`moFaceRefPlnData_c`): its frame, the face (or a handle), a second
    /// frame, its offset dimension.
    fn face_ref_pln_data(&mut self, id: usize, legacy: bool) -> Res<()> {
        self.plane_frame(id, "")?;
        // 8, 1, 32, 6, 9, then 16 bytes (8 in 2011); 58 in all up to 2016: found by the
        // reference object where none starts at the fitted length
        let own = 8 + 1 + 32 + 6 + 9 + if legacy { 8 } else { 16 };
        let fitted = legacy || matches!(self.version, 0 | 15000);
        // (up to 2016 a null there doesn't count: the reference is further on)
        let early = self.early_node();
        // (2018: a null at the fitted length can be the face's own bytes, 66 bytes in)
        let y2018 = (11000..12000).contains(&self.version)
            && !self.object_starts_at(self.p + own, false)
            && self
                .class_at(self.p + 66)
                .is_some_and(|c| matches!(c.as_str(), "moCompFace_c" | "moCompRefPlane_c"));
        let n = if y2018 {
            66
        } else if fitted || self.object_starts_at(self.p + own, !early) {
            own
        } else {
            [58, 66, 62, 70, 74, 54]
                .into_iter()
                .find(|&n| self.object_starts_at(self.p + n, false))
                .unwrap_or(own)
        };
        self.skip(n)?;
        let r = self.object()?;
        let face = self.class_of(&r) == Some("moCompFace_c");
        // (an assembly's plane, 2018: 54 bytes, no handle)
        let comp_plane =
            (11000..12000).contains(&self.version) && self.class_of(&r) == Some("moCompRefPlane_c");
        self.put(id, "ref", r);
        if comp_plane {
            self.skip(54)?;
        } else if face {
            self.skip(if legacy { 40 } else { 56 })?;
        } else {
            let h = self.object()?;
            self.put(id, "handle", h);
            self.skip(if legacy { 44 } else { 60 })?;
        }
        self.skip(32)?;
        self.plane_frame(id, "2")?;
        self.vec3()?;
        self.skip(8 + 25)?;
        let d = self.object()?;
        self.put(id, "dim", d);
        // 16 bytes; none in a 2020 part's plane, whose next feature follows at once
        if !(self.next_is_feature(self.p) && !self.next_is_feature(self.p + 16)) {
            self.skip(16)?;
        }
        Ok(())
    }

    /// Skips to a displayed dimension's favourites handle (`moFavoriteHandle_c`), also when its
    /// class is one Config-0 defined (then only its new-object tag is in the tree).
    fn skip_to_favorite(&mut self) -> Res<()> {
        const NAME: &str = "moFavoriteHandle_c";
        // (also in 2022-2024, where the stream defines none)
        let defined_here = || {
            let mut def = vec![0xff, 0xff, 1, 0, NAME.len() as u8, 0];
            def.extend_from_slice(NAME.as_bytes());
            self.b.windows(def.len()).any(|w| w == def.as_slice())
        };
        let pre = ((self.version < 15000 || (self.version < 18000 && !defined_here()))
            && !self.classes.values().any(|c| c.name == NAME))
        .then(|| {
            self.pre
                .iter()
                .find(|(k, v)| **v == NAME && **k < self.start)
                .map(|(k, _)| *k)
        })
        .flatten();
        let Some(k) = pre else {
            return self.skip_to_object(NAME, &FAV_SIG);
        };
        let tag = [(k & 0xff) as u8, 0x80 | (k >> 8) as u8];
        let b = self.b;
        let at = (self.p..b.len().saturating_sub(10))
            .find(|&q| b[q..q + 2] == tag && b[q + 2..q + 10] == FAV_SIG);
        match at {
            Some(q) if crate::archive::class_defs_in(&b[self.p..q]).is_empty() => {
                self.p = q;
                Ok(())
            }
            _ => self.skip_to_object(NAME, &FAV_SIG),
        }
    }

    /// A displayed dimension: settings (with its annotation views), the handle to the dimension
    /// and its value, an undecoded placement block, a favourites handle, more settings.
    fn display_dim(&mut self, id: usize, after_2011: Option<usize>, extra: usize) -> Res<()> {
        self.skip(151)?;
        let nv = self.u32()?;
        self.skip(4 * nv as usize)?;
        // settings: 215 bytes in 2011, 397 in 2022, 245 in 2019. Outside the fitted versions,
        // the length after which the dimension's handle (a *DimHandle* class) starts
        let own = if self.legacy { 374 - 159 } else { 556 - 159 };
        let fitted = self.legacy || matches!(self.version, 0 | 15000);
        let is_handle =
            |r: &Self, n: usize| r.class_at(r.p + n).is_some_and(|c| c.contains("DimHandle"));
        let n = if fitted || is_handle(self, own) {
            own
        } else {
            (150..=460).find(|&n| is_handle(self, n)).unwrap_or(own)
        };
        self.skip(n)?;
        let h = self.object()?;
        self.put(id, "handle", h);
        self.skip_to_favorite()?;
        self.object()?;
        // settings after the favourite (248 bytes in 2011, 374 in 2022; a few bytes fewer in
        // 2019) and the class's own tail
        let own = if self.legacy {
            after_2011.unwrap_or(248)
        } else {
            374
        } + extra;
        if self.exact_tail {
            return self.skip(own.saturating_add_signed(self.tail_adjust));
        }
        self.skip_flex(own)
    }

    /// Skips `own` bytes, the length fitted on SolidWorks 2011 and 2022 files. In files of
    /// other versions, when no object starts after `own` bytes, a nearby length after which one
    /// does is taken instead.
    /// How many zero bytes start here, up to `max + 1`.
    fn zero_run(&self, max: usize) -> usize {
        self.b[self.p.min(self.b.len())..]
            .iter()
            .take(max + 1)
            .take_while(|&&x| x == 0)
            .count()
    }

    pub(crate) fn skip_flex(&mut self, own: usize) -> Res<()> {
        let fitted = self.legacy || matches!(self.version, 0 | 15000);
        if fitted {
            return self.skip(own);
        }
        // a length settled once (by an object following it) holds for the rest of the file;
        // up to 2016, where no object follows it here but one follows a length 2 shorter or
        // longer, that one
        if let Some(&n) = self.flex.get(&own) {
            if self.early_node() && !self.object_starts_at(self.p + n, false) {
                for m in [n.wrapping_sub(2), n + 2] {
                    if m < n + 64 && self.object_starts_at(self.p + m, false) {
                        return self.skip(m);
                    }
                }
            }
            return self.skip(n);
        }
        if self.object_starts_at(self.p + own, false) {
            self.flex.insert(own, own);
            return self.skip(own);
        }
        let near = [-2isize, 2, -4, 4, -6, 6, -8, 8, -12, 12, -16, 16];
        match near
            .iter()
            .filter_map(|d| own.checked_add_signed(*d))
            .find(|&n| self.object_starts_at(self.p + n, false))
        {
            Some(n) => {
                self.flex.insert(own, n);
                self.skip(n)
            }
            None => self.skip(own),
        }
    }

    /// Fillet, chamfer, shell: node, 58 bytes, the data object, u32 n, the target named with
    /// n − 1 representations.
    fn applied(&mut self, id: usize) -> Res<()> {
        self.feature(id)?;
        // 58 bytes (62 up to 2016): found by the record when not at 58
        let n = if self.legacy || self.mark_at(self.p + 58) {
            58
        } else {
            [62, 54, 60, 56, 64, 66, 50]
                .into_iter()
                .find(|&n| self.mark_at(self.p + n))
                .unwrap_or(58)
        };
        self.skip(n)?;
        let d = self.object_as("moPMarkRecord_c")?;
        self.put(id, "data", d);
        let n = self.u32()?;
        self.surf_reps = Some(n.saturating_sub(1));
        let t = self.object();
        self.surf_reps = None;
        self.put(id, "target", t?);
        Ok(())
    }
}
