//! ISO 10303-21 (AP214, AUTOMOTIVE_DESIGN) writer for a resolved model. Lengths in the model
//! are metres; the file is in millimetres, angles in radians. Each solid body is a
//! MANIFOLD_SOLID_BREP, or a BREP_WITH_VOIDS when a region has inner shells. Faces are named
//! `F<Parasolid face id>`. Ported from solidworks-converters `src/step/write.js` (Apache-2.0).

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::geom::*;
use crate::model::Coedge;
use crate::resolve::Resolved;

const S: f64 = 1000.0;

pub fn real(x: f64) -> String {
    let x = if x == 0.0 { 0.0 } else { x };
    let s = format!("{x:?}");
    if let Some(e) = s.find('e') {
        let (m, ex) = s.split_at(e);
        let m = if m.contains('.') {
            m.to_string()
        } else {
            format!("{m}.")
        };
        return format!("{m}E{}", &ex[1..]);
    }
    if s.contains('.') { s } else { format!("{s}.") }
}

pub fn string(x: &str) -> String {
    let mut out = String::from("'");
    for ch in x.chars() {
        match ch {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            c if (' '..'\u{7f}').contains(&c) => out.push(c),
            c if (c as u32) <= 0xffff => {
                let _ = write!(out, "\\X2\\{:04X}\\X0\\", c as u32);
            }
            c => {
                let _ = write!(out, "\\X4\\{:08X}\\X0\\", c as u32);
            }
        }
    }
    out.push('\'');
    out
}

fn knots_of(k: &[f64]) -> (Vec<f64>, Vec<usize>) {
    let (mut ks, mut ms): (Vec<f64>, Vec<usize>) = (Vec::new(), Vec::new());
    for &x in k {
        if ks.last() == Some(&x) {
            *ms.last_mut().unwrap() += 1;
        } else {
            ks.push(x);
            ms.push(1);
        }
    }
    (ks, ms)
}

struct W<'a> {
    lines: Vec<String>,
    r: &'a Resolved,
    curves: HashMap<CurveId, String>,
    surfaces: HashMap<SurfId, String>,
    vertices: HashMap<usize, String>,
    edges: HashMap<usize, String>,
    /// The coloured faces written: (ADVANCED_FACE, RGBA).
    styled: Vec<(String, [f64; 4])>,
    /// The colour of the body being written, for its faces without one.
    body_color: Option<[f64; 4]>,
}

fn list<I: IntoIterator<Item = String>>(a: I) -> String {
    format!("({})", a.into_iter().collect::<Vec<_>>().join(","))
}

impl W<'_> {
    fn emit(&mut self, s: String) -> String {
        self.lines.push(s);
        format!("#{}", self.lines.len())
    }
    fn pt(&mut self, p: V3) -> String {
        self.emit(format!(
            "CARTESIAN_POINT('',{})",
            list(p.iter().map(|x| real(x * S)))
        ))
    }
    fn dir(&mut self, d: V3) -> String {
        let u = unit(d);
        self.emit(format!(
            "DIRECTION('',{})",
            list(u.iter().map(|x| real(*x)))
        ))
    }
    fn ax2(&mut self, o: V3, z: V3, x: V3) -> String {
        let zz = unit(z);
        let xx = unit(sub(x, mul(zz, dot(x, zz))));
        let (a, b, c) = (self.pt(o), self.dir(zz), self.dir(xx));
        self.emit(format!("AXIS2_PLACEMENT_3D('',{a},{b},{c})"))
    }
    fn bspline_curve(&mut self, c: &BCurve) -> String {
        let (ks, ms) = knots_of(&c.knots);
        let ctrl: Vec<String> = c.ctrl.iter().map(|p| self.pt(*p)).collect();
        let ctrl = list(ctrl);
        let closed = if c.closed { ".T." } else { ".F." };
        let (ms, ks) = (
            list(ms.iter().map(|m| m.to_string())),
            list(ks.iter().map(|k| real(*k))),
        );
        match &c.weights {
            None => self.emit(format!(
                "B_SPLINE_CURVE_WITH_KNOTS('',{},{ctrl},.UNSPECIFIED.,{closed},.F.,{ms},{ks},.UNSPECIFIED.)",
                c.degree
            )),
            Some(w) => self.emit(format!(
                "(BOUNDED_CURVE()B_SPLINE_CURVE({},{ctrl},.UNSPECIFIED.,{closed},.F.)B_SPLINE_CURVE_WITH_KNOTS({ms},{ks},.UNSPECIFIED.)CURVE()GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_CURVE({})REPRESENTATION_ITEM(''))",
                c.degree,
                list(w.iter().map(|x| real(*x)))
            )),
        }
    }
    fn curve(&mut self, c: CurveId) -> Result<String, String> {
        if let Some(id) = self.curves.get(&c) {
            return Ok(id.clone());
        }
        let id = match self.r.model.geo.curves[c].clone() {
            Curve::Line { p, d } => {
                let (a, b) = (self.pt(p), self.dir(d));
                let v = self.emit(format!("VECTOR('',{b},1.)"));
                self.emit(format!("LINE('',{a},{v})"))
            }
            Curve::Circle { c, n, x, r } => {
                let a = self.ax2(c, n, x);
                self.emit(format!("CIRCLE('',{a},{})", real(r * S)))
            }
            Curve::Ellipse { c, n, x, r1, r2 } => {
                // readers want the major axis first
                let (x, r1, r2) = if r1 < r2 {
                    (cross(n, x), r2, r1)
                } else {
                    (x, r1, r2)
                };
                let a = self.ax2(c, n, x);
                self.emit(format!("ELLIPSE('',{a},{},{})", real(r1 * S), real(r2 * S)))
            }
            Curve::BSpline(b) => self.bspline_curve(&b),
            other => return Err(format!("STEP: curve {other:?} not resolved")),
        };
        self.curves.insert(c, id.clone());
        Ok(id)
    }
    fn surface(&mut self, s: SurfId) -> Result<String, String> {
        if let Some(id) = self.surfaces.get(&s) {
            return Ok(id.clone());
        }
        let id = match self.r.model.geo.surfaces[s].kind.clone() {
            SurfKind::Plane { p, n, x } => {
                let a = self.ax2(p, n, x);
                self.emit(format!("PLANE('',{a})"))
            }
            SurfKind::Cylinder { p, a, x, r } => {
                let ax = self.ax2(p, a, x);
                self.emit(format!("CYLINDRICAL_SURFACE('',{ax},{})", real(r * S)))
            }
            SurfKind::Cone { p, a, x, r, angle } => {
                if !(angle > 0.0 && angle < PI / 2.0) || r < 0.0 {
                    return Err(format!("STEP: cone with half angle {angle}"));
                }
                let ax = self.ax2(p, a, x);
                self.emit(format!(
                    "CONICAL_SURFACE('',{ax},{},{})",
                    real(r * S),
                    real(angle)
                ))
            }
            SurfKind::Sphere { c, a, x, r } => {
                let ax = self.ax2(c, a, x);
                self.emit(format!("SPHERICAL_SURFACE('',{ax},{})", real(r * S)))
            }
            SurfKind::Torus { c, a, x, big, r } => {
                let ax = self.ax2(c, a, x);
                self.emit(format!(
                    "TOROIDAL_SURFACE('',{ax},{},{})",
                    real(big * S),
                    real(r * S)
                ))
            }
            SurfKind::BSpline(b) => {
                let (uk, um) = knots_of(&b.ku);
                let (vk, vm) = knots_of(&b.kv);
                let rows: Vec<String> = b
                    .ctrl
                    .iter()
                    .map(|row| {
                        let r: Vec<String> = row.iter().map(|p| self.pt(*p)).collect();
                        list(r)
                    })
                    .collect();
                let grid = list(rows);
                let flags = format!(
                    ",.UNSPECIFIED.,{},{},.F.",
                    if b.u_closed { ".T." } else { ".F." },
                    if b.v_closed { ".T." } else { ".F." }
                );
                let knots = format!(
                    "{},{},{},{}",
                    list(um.iter().map(|m| m.to_string())),
                    list(vm.iter().map(|m| m.to_string())),
                    list(uk.iter().map(|k| real(*k))),
                    list(vk.iter().map(|k| real(*k)))
                );
                match &b.weights {
                    None => self.emit(format!(
                        "B_SPLINE_SURFACE_WITH_KNOTS('',{},{},{grid}{flags},{knots},.UNSPECIFIED.)",
                        b.du, b.dv
                    )),
                    Some(w) => self.emit(format!(
                        "(BOUNDED_SURFACE()B_SPLINE_SURFACE({},{},{grid}{flags})B_SPLINE_SURFACE_WITH_KNOTS({knots},.UNSPECIFIED.)GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_SURFACE({})REPRESENTATION_ITEM('')SURFACE())",
                        b.du,
                        b.dv,
                        list(w.iter().map(|r| list(r.iter().map(|x| real(*x)))))
                    )),
                }
            }
            SurfKind::Swept { curve, d } => {
                let c = self.curve(curve)?;
                let dd = self.dir(d);
                let v = self.emit(format!("VECTOR('',{dd},1.)"));
                self.emit(format!("SURFACE_OF_LINEAR_EXTRUSION('',{c},{v})"))
            }
            SurfKind::Spun { curve, c, a } => {
                let cc = self.curve(curve)?;
                let (p, d) = (self.pt(c), self.dir(a));
                let ax = self.emit(format!("AXIS1_PLACEMENT('',{p},{d})"));
                self.emit(format!("SURFACE_OF_REVOLUTION('',{cc},{ax})"))
            }
            SurfKind::Offset { basis, d } => {
                let b = self.surface(basis)?;
                let d = if self.r.model.geo.surfaces[basis].sense < 0.0 {
                    -d
                } else {
                    d
                };
                self.emit(format!("OFFSET_SURFACE('',{b},{},.F.)", real(d * S)))
            }
            SurfKind::Blend { .. } | SurfKind::BlendBound { .. } => {
                return Err("STEP: blend surface not fitted".into());
            }
        };
        self.surfaces.insert(s, id.clone());
        Ok(id)
    }
    fn vertex(&mut self, v: usize) -> Result<String, String> {
        if let Some(id) = self.vertices.get(&v) {
            return Ok(id.clone());
        }
        let p = self
            .r
            .model
            .vertices
            .get(&v)
            .ok_or_else(|| format!("STEP: missing vertex {v}"))?
            .p;
        let pt = self.pt(p);
        let id = self.emit(format!("VERTEX_POINT('',{pt})"));
        self.vertices.insert(v, id.clone());
        Ok(id)
    }
    fn edge(&mut self, e: usize) -> Result<String, String> {
        if let Some(id) = self.edges.get(&e) {
            return Ok(id.clone());
        }
        let re = self
            .r
            .edges
            .get(&e)
            .ok_or_else(|| format!("STEP: missing edge {e}"))?
            .clone();
        let c = self.curve(re.curve)?;
        let (a, b) = (self.vertex(re.v[0])?, self.vertex(re.v[1])?);
        let same = if re.t1 > re.t0 { ".T." } else { ".F." };
        let id = self.emit(format!("EDGE_CURVE('',{a},{b},{c},{same})"));
        self.edges.insert(e, id.clone());
        Ok(id)
    }
    fn face(&mut self, id: usize, reversed: bool) -> Result<String, String> {
        let f = self
            .r
            .model
            .face(id)
            .ok_or_else(|| format!("STEP: missing face {id}"))?
            .clone();
        let mut bounds = Vec::new();
        for (i, l) in f.loops.iter().enumerate() {
            if l.coedges.is_empty() {
                // A lone vertex (a cone's apex): STEP has VERTEX_LOOP.
                let Some(v) = l.vertex else { continue };
                let vp = self.vertex(v)?;
                let lp = self.emit(format!("VERTEX_LOOP('',{vp})"));
                bounds.push(self.emit(format!(
                    "FACE_BOUND('',{lp},{})",
                    if reversed { ".F." } else { ".T." }
                )));
                continue;
            }
            let mut oes = Vec::new();
            for &Coedge { edge, sense } in &l.coedges {
                let e = self.edge(edge)?;
                oes.push(self.emit(format!(
                    "ORIENTED_EDGE('',*,*,{e},{})",
                    if sense { ".T." } else { ".F." }
                )));
            }
            let lp = self.emit(format!("EDGE_LOOP('',{})", list(oes)));
            let _ = i;
            bounds.push(self.emit(format!(
                "FACE_BOUND('',{lp},{})",
                if reversed { ".F." } else { ".T." }
            )));
        }
        let same = if reversed {
            !f.same_sense
        } else {
            f.same_sense
        };
        let s = self.surface(f.surface)?;
        let face = self.emit(format!(
            "ADVANCED_FACE({},{},{s},{})",
            string(&format!("F{}", f.source)),
            list(bounds),
            if same { ".T." } else { ".F." }
        ));
        if let Some(c) = f.color.or(self.body_color) {
            self.styled.push((face.clone(), c));
        }
        Ok(face)
    }
    fn shell_faces(
        &mut self,
        sh: &crate::model::ShellFaces,
        flip: bool,
    ) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        for &f in &sh.faces {
            out.push(self.face(f, flip)?);
        }
        for &f in &sh.reversed {
            out.push(self.face(f, !flip)?);
        }
        Ok(out)
    }
    /// Size of a shell's vertex box: a region's outer shell is the largest.
    fn shell_size(&self, sh: &crate::model::ShellFaces) -> f64 {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for id in sh.faces.iter().chain(&sh.reversed) {
            let Some(f) = self.r.model.face(*id) else {
                continue;
            };
            for l in &f.loops {
                for c in &l.coedges {
                    for v in self.r.edges[&c.edge].v {
                        let p = self.r.model.vertices[&v].p;
                        for k in 0..3 {
                            lo[k] = lo[k].min(p[k]);
                            hi[k] = hi[k].max(p[k]);
                        }
                    }
                }
            }
        }
        (0..3).map(|k| hi[k] - lo[k]).sum()
    }
}

/// Writes every solid region of `r` as STEP, and sheet bodies as surface models. Returns the
/// text and the number of bodies written.
pub fn write(r: &Resolved, name: &str) -> Result<(String, Vec<String>), String> {
    write_many(std::slice::from_ref(r), name)
}

/// [`write`] of several models (a partition and the bodies stored beside it) as one file.
pub fn write_many(models: &[Resolved], name: &str) -> Result<(String, Vec<String>), String> {
    let Some(r) = models.first() else {
        return Err("no bodies".into());
    };
    let mut w = W {
        lines: Vec::new(),
        r,
        curves: HashMap::new(),
        surfaces: HashMap::new(),
        vertices: HashMap::new(),
        edges: HashMap::new(),
        styled: Vec::new(),
        body_color: None,
    };
    let mut items = Vec::new();
    let mut sheets = Vec::new();
    let (mut solid_names, mut sheet_names) = (Vec::new(), Vec::new());
    for r in models {
        // ids are per model: fresh memo tables for each
        w.r = r;
        w.curves.clear();
        w.surfaces.clear();
        w.vertices.clear();
        w.edges.clear();
        for b in &r.model.bodies {
            w.body_color = b.color;
            let bname = if b.name.is_empty() {
                name
            } else {
                b.name.as_str()
            };
            if b.body_type != 1 {
                // A sheet (or general) body: its shells as open shells of a surface model.
                let mut shells = Vec::new();
                for reg in &b.regions {
                    for sh in &reg.shells {
                        let faces = w.shell_faces(sh, false)?;
                        if !faces.is_empty() {
                            shells.push(w.emit(format!("OPEN_SHELL('',{})", list(faces))));
                        }
                    }
                }
                if !shells.is_empty() {
                    sheets.push(w.emit(format!(
                        "SHELL_BASED_SURFACE_MODEL({},{})",
                        string(bname),
                        list(shells)
                    )));
                    sheet_names.push(b.name.clone());
                }
                continue;
            }
            for reg in &b.regions {
                if !reg.solid || reg.shells.is_empty() {
                    continue;
                }
                let mut shells: Vec<(&crate::model::ShellFaces, f64)> =
                    reg.shells.iter().map(|s| (s, w.shell_size(s))).collect();
                shells.sort_by(|a, b| b.1.total_cmp(&a.1));
                let faces = w.shell_faces(shells[0].0, false)?;
                let outer = w.emit(format!("CLOSED_SHELL('',{})", list(faces)));
                if shells.len() == 1 {
                    items.push(w.emit(format!("MANIFOLD_SOLID_BREP({},{outer})", string(bname))));
                    solid_names.push(b.name.clone());
                    continue;
                }
                // a void's closed shell faces away from the cavity; the oriented shell turns it round
                let mut voids = Vec::new();
                for (s, _) in &shells[1..] {
                    let faces = w.shell_faces(s, true)?;
                    let cs = w.emit(format!("CLOSED_SHELL('',{})", list(faces)));
                    voids.push(w.emit(format!("ORIENTED_CLOSED_SHELL('',*,{cs},.F.)")));
                }
                items.push(w.emit(format!(
                    "BREP_WITH_VOIDS({},{outer},{})",
                    string(bname),
                    list(voids)
                )));
                solid_names.push(b.name.clone());
            }
        }
    }
    if items.is_empty() && sheets.is_empty() {
        return Err("no bodies".into());
    }
    let names: Vec<String> = solid_names.into_iter().chain(sheet_names).collect();
    // One named body names the product too.
    let named: Vec<&String> = names.iter().filter(|n| !n.is_empty()).collect();
    let name = if names.len() == 1 && named.len() == 1 {
        named[0].as_str()
    } else {
        name
    };
    let app = w.emit("APPLICATION_CONTEXT('automotive design')".into());
    w.emit(format!(
        "APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,{app})"
    ));
    let pctx = w.emit(format!("PRODUCT_CONTEXT('',{app},'mechanical')"));
    let n = string(name);
    let prod = w.emit(format!("PRODUCT({n},{n},'',({pctx}))"));
    w.emit(format!(
        "PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,({prod}))"
    ));
    let pdf = w.emit(format!("PRODUCT_DEFINITION_FORMATION('','',{prod})"));
    let pdctx = w.emit(format!(
        "PRODUCT_DEFINITION_CONTEXT('part definition',{app},'design')"
    ));
    let pd = w.emit(format!("PRODUCT_DEFINITION('design','',{pdf},{pdctx})"));
    let pds = w.emit(format!("PRODUCT_DEFINITION_SHAPE('','',{pd})"));
    let len = w.emit("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))".into());
    let ang = w.emit("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))".into());
    let sol = w.emit("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())".into());
    let unc = w.emit(format!(
        "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-05),{len},'distance_accuracy_value','maximum gap between the exact geometry and the file')"
    ));
    let ctx = w.emit(format!(
        "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT(({unc}))GLOBAL_UNIT_ASSIGNED_CONTEXT(({len},{ang},{sol}))REPRESENTATION_CONTEXT('',''))"
    ));
    // The first kind present is the part's representation; the other is related to it.
    let mut kinds: Vec<(&str, Vec<String>)> = Vec::new();
    if !items.is_empty() {
        kinds.push(("ADVANCED_BREP_SHAPE_REPRESENTATION", items));
    }
    if !sheets.is_empty() {
        kinds.push(("MANIFOLD_SURFACE_SHAPE_REPRESENTATION", sheets));
    }
    let mut rep = String::new();
    for (i, (kind, its)) in kinds.into_iter().enumerate() {
        let origin = w.ax2([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let mut all = its;
        all.push(origin);
        let this = w.emit(format!("{kind}({n},{},{ctx})", list(all)));
        if i == 0 {
            rep = this;
            w.emit(format!("SHAPE_DEFINITION_REPRESENTATION({pds},{rep})"));
        } else {
            w.emit(format!(
                "SHAPE_REPRESENTATION_RELATIONSHIP('','',{rep},{this})"
            ));
        }
    }

    // Colours as OCCT writes them (and cadrs reads them): a STYLED_ITEM per coloured face in
    // one presentation representation, one style per colour.
    if !w.styled.is_empty() {
        let mut styles: HashMap<[u64; 4], String> = HashMap::new();
        let mut sitems = Vec::new();
        for (face, c) in std::mem::take(&mut w.styled) {
            let key = c.map(f64::to_bits);
            let psa = match styles.get(&key) {
                Some(p) => p.clone(),
                None => {
                    let rgb = w.emit(format!(
                        "COLOUR_RGB('',{},{},{})",
                        real(c[0]),
                        real(c[1]),
                        real(c[2])
                    ));
                    let fasc = w.emit(format!("FILL_AREA_STYLE_COLOUR('',{rgb})"));
                    let fas = w.emit(format!("FILL_AREA_STYLE('',({fasc}))"));
                    let mut elems = vec![w.emit(format!("SURFACE_STYLE_FILL_AREA({fas})"))];
                    if c[3] < 1.0 {
                        let t = w.emit(format!("SURFACE_STYLE_TRANSPARENT({})", real(1.0 - c[3])));
                        elems.push(w.emit(format!(
                            "SURFACE_STYLE_RENDERING_WITH_PROPERTIES(.NORMAL_SHADING.,{rgb},({t}))"
                        )));
                    }
                    let sss = w.emit(format!("SURFACE_SIDE_STYLE('',{})", list(elems)));
                    let ssu = w.emit(format!("SURFACE_STYLE_USAGE(.BOTH.,{sss})"));
                    let p = w.emit(format!("PRESENTATION_STYLE_ASSIGNMENT(({ssu}))"));
                    styles.insert(key, p.clone());
                    p
                }
            };
            sitems.push(w.emit(format!("STYLED_ITEM('color',({psa}),{face})")));
        }
        w.emit(format!(
            "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',{},{ctx})",
            list(sitems)
        ));
    }

    let mut out = String::new();
    out.push_str("ISO-10303-21;\nHEADER;\n");
    let _ = writeln!(
        out,
        "FILE_DESCRIPTION(('exact B-rep read from Parasolid transmit data'),'2;1');"
    );
    let _ = writeln!(
        out,
        "FILE_NAME({n},'',(''),(''),'cadrs_parasolid','cadrs','');"
    );
    out.push_str("FILE_SCHEMA(('AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }'));\nENDSEC;\nDATA;\n");
    for (i, l) in w.lines.iter().enumerate() {
        let _ = writeln!(out, "#{}={l};", i + 1);
    }
    out.push_str("ENDSEC;\nEND-ISO-10303-21;\n");
    Ok((out, names))
}
