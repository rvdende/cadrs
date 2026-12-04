// The edges of the parts drawn in batches (`crate::part_batches`): a stroke a piece of edge,
// two triangles between its ends, placed by its instance's matrix and made as wide on screen
// as the part edges are (`view.edge.w` px) here, so nothing is worked out when the view moves.
// Drawn after the faces, a little nearer than they are (as the line gizmos' depth bias).
// Where many parts are selected or hovered, their strokes are their outline: in that colour,
// and that wide.

struct View {
    clip_from_world: mat4x4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    back: vec4<f32>,
    eye: vec4<f32>,
    // The section view's planes (zero for none).
    clip: array<vec4<f32>, 4>,
    style: vec4<f32>,
    // The edges' colour (sRGB) and, in w, their width (px).
    edge: vec4<f32>,
    // The view's size (px); z the pixels a millimetre takes (in a perspective view at 1 mm
    // from the eye).
    size: vec4<f32>,
    // Which parts have their edges, by their size on screen (px;
    // `crate::part_batches::EdgeRule`): they begin at x and are all there at y; and, where
    // the view has more edges than its budget, there are none under z, `mark.x` of them at
    // it and all of them from w.
    fade: vec4<f32>,
    // x: see `fade`; y: 1 where the selected parts are outlined here (their strokes in that
    // colour), z those under the pointer: their placements say which (`flags.w`).
    mark: vec4<f32>,
    // The sizes (px) between which a part comes to keep its edges whatever the budget.
    keep: vec4<f32>,
    // A selected part's outline, and a hovered one's: colour (sRGB) and width (px).
    selected_edge: vec4<f32>,
    hover_edge: vec4<f32>,
}

@group(0) @binding(0) var<uniform> view: View;

struct Corner {
    // The piece's ends, in its part's frame.
    @location(0) a: vec3<f32>,
    @location(1) b: vec3<f32>,
    // x: 0 at `a`, 1 at `b`; y: the side, -1 or 1; z how far across its part is (mm) where
    // its placement doesn't say (0: as it says).
    @location(2) corner: vec3<f32>,
    // The placement: the rows of its matrix, and x 1 when it is selected, y 1 when hovered,
    // z how far across its part is (mm), w who outlines it.
    @location(3) row0: vec4<f32>,
    @location(4) row1: vec4<f32>,
    @location(5) row2: vec4<f32>,
    @location(6) flags: vec4<f32>,
}

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) world: vec3<f32>,
    // The stroke's colour (linear) and how much of it shows (0 to 1: by its part's size
    // on screen).
    @location(1) color: vec4<f32>,
}

// How much nearer than its faces an edge is drawn: a little less than the line gizmos'
// depth bias (`crate::parts::configure_gizmos`: 4e-5), so a line `crate::parts` draws over
// a part in a batch (the outline of a failing part, or of one hovered by its feature's row)
// is over the batch's edge under it.
const BIAS: f32 = 3.6e-5;
const EPSILON: f32 = 4.88e-04;

// 0 at or under `lo`, 1 from `hi`, smooth between (a step where they are equal).
fn ramp(lo: f32, hi: f32, x: f32) -> f32 {
    let t = clamp((x - lo) / max(hi - lo, 1e-6), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// How much of its edges (0 to 1) a part `px` across on screen shows
// (`crate::part_batches::EdgeRule::shows`).
fn shows(px: f32) -> f32 {
    let size = ramp(view.fade.x, view.fade.y, px);
    let budget = mix(view.mark.x, 1.0, ramp(view.fade.z, view.fade.w, px));
    let kept = ramp(view.keep.x, view.keep.y, px);
    return size * max(select(0.0, budget, px >= view.fade.z * 0.999), kept);
}

// How a placement's strokes are drawn: the colour (sRGB) and width (px) in `look`, and in
// `on` whether they are drawn here at all. A selected or hovered part's are its outline.
struct Look {
    look: vec4<f32>,
    on: bool,
}

fn look_of(flags: vec4<f32>) -> Look {
    // Who outlines the part (`crate::part_batches::Outline`), in `flags.w`: 3 the batch, as
    // selected; 2 the batch, as hovered; 1 `crate::parts`, with lines of its own (no stroke
    // here under them); 0 nobody.
    if (flags.w > 2.5) {
        return Look(view.selected_edge, true);
    }
    if (flags.w > 1.5) {
        return Look(view.hover_edge, true);
    }
    if (flags.w > 0.5) {
        return Look(view.edge, false);
    }
    return Look(view.edge, view.style.w > 0.5);
}

// `a`, brought to the near plane along the piece when it is behind it and `b` is not (a
// point behind the eye has no place on screen).
fn before_near(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    if (a.z > a.w && b.z <= b.w) {
        let da = a.z - a.w;
        let db = b.z - b.w;
        return mix(a, b, da / (da - db) + EPSILON);
    }
    return a;
}

@vertex
fn vertex(in: Corner) -> Varyings {
    var out: Varyings;
    // (Off the screen: a stroke that isn't drawn.)
    out.position = vec4(2.0, 2.0, 2.0, 1.0);
    out.world = vec3(0.0);
    out.color = vec4(0.0);
    let pa = vec4(in.a, 1.0);
    let pb = vec4(in.b, 1.0);
    let wa = vec3(dot(in.row0, pa), dot(in.row1, pa), dot(in.row2, pa));
    let wb = vec3(dot(in.row0, pb), dot(in.row1, pb), dot(in.row2, pb));
    let ca = view.clip_from_world * vec4(wa, 1.0);
    let cb = view.clip_from_world * vec4(wb, 1.0);
    // The part's size on screen, at this piece of it (w is how far in front of the eye it
    // is, 1 in an orthographic view): each part has its edges by its own size, so the
    // regions they are drawn in don't show.
    let part_across = select(in.flags.z, in.corner.z, in.corner.z > 0.0);
    let px = part_across * view.size.z / max(0.5 * (ca.w + cb.w), 1e-6);
    // A selected or hovered part that `crate::parts` outlines with lines of its own has no
    // stroke here: no dark edge under its outline.
    let how = look_of(in.flags);
    let look = how.look;
    let show = select(0.0, shows(px), how.on);
    if (show <= 0.0) {
        return out;
    }
    let na = before_near(ca, cb);
    let nb = before_near(cb, ca);
    let size = view.size.xy;
    let sa = size * (0.5 * na.xy / na.w + 0.5);
    let sb = size * (0.5 * nb.xy / nb.w + 0.5);
    let run = sb - sa;
    let len = length(run);
    let along = select(vec2(1.0, 0.0), run / max(len, 1e-9), len > 1e-6);
    let across = vec2(-along.y, along.x);
    let half = 0.5 * look.w;
    // (Half a width past each end, so the pieces of a curve leave no gaps where they meet.)
    let screen = mix(sa, sb, in.corner.x)
        + across * (in.corner.y * half)
        + along * ((in.corner.x * 2.0 - 1.0) * half);
    let clip = mix(na, nb, in.corner.x);
    var depth = clip.z;
    if (clip.z > 1e-12 && clip.w > 0.0) {
        depth = clip.z * exp2(BIAS * log2(max(clip.w / clip.z - EPSILON, 1e-12)));
    }
    out.position = vec4(clip.w * (2.0 * screen / size - 1.0), depth, clip.w);
    out.world = mix(wa, wb, in.corner.x);
    out.color = vec4(srgb_to_linear(look.rgb), show);
    return out;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + 0.055) / 1.055, vec3(2.4));
    return select(hi, lo, c <= vec3(0.04045));
}

// `p` is cut away when it is past every plane.
fn section_removed(p: vec3<f32>) -> bool {
    var planes = 0;
    var removed = true;
    for (var i = 0; i < 4; i++) {
        let c = view.clip[i];
        if (dot(c.xyz, c.xyz) > 0.5) {
            planes += 1;
            if (dot(c.xyz, p) <= c.w) {
                removed = false;
            }
        }
    }
    return planes > 0 && removed;
}

@fragment
fn fragment(in: Varyings) -> @location(0) vec4<f32> {
    if (section_removed(in.world)) {
        discard;
    }
    return in.color;
}
