//! Cosmetic threads in the 3D view (P3F.3; `essential-tips.md` T10.2; #493): a tapped hole is
//! modelled as its plain tap drill, and a Thread feature set to Cosmetic leaves its shaft or
//! hole plain, both cheap to rebuild and to draw. Their threads are shown on the plain wall as
//! a texture instead: the thread's turns, true to size: its helix at its pitch, of its hand,
//! over its length from its entry, its flanks shaded and its crests light.
//!
//! The texture is laid on the part's own triangles of the cylinder's faces (so it sits exactly
//! on the wall, drawn over it like the selection's tint), clipped to the thread's length. Each
//! vertex's texture coordinates are its angle about the axis in turns (`u`, negated for a
//! left-hand thread) and its distance along the axis in pitches (`v`); the texture's tile is
//! one turn by one pitch, its stripes running along `v − u` = constant, so a stripe is the
//! helix `t / p = θ / 2π` and repeating it covers every turn. A Thread feature's angle 0 is its
//! cylinder's `x`, where the modelled thread's helix starts (`rebuild/kernel_ops/thread.rs`):
//! the groove's centre is at `v − u` = 0 there too, so switching a thread between cosmetic and
//! modelled puts the groove where the texture showed it.
//!
//! The threads come from [`cadrs_core::views::threads`] (a hole's axis, entry and length
//! recovered from its edges) and [`cadrs_core::views::cosmetic_thread_cylinders`], and are
//! rebuilt when the parts change.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::mesh::PrimitiveTopology;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use cadrs_core::{ElementKind, Feature, FeatureKind, Part};

use crate::parts::PartCache;
use crate::{ActiveDocument, AppState};

pub struct ThreadsPlugin;

impl Plugin for ThreadsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CosmeticThreads>().add_systems(
            Update,
            (update_threads, show_threads)
                .chain()
                .after(crate::parts::PartsSet)
                .run_if(in_state(AppState::Document)),
        );
    }
}

/// One thread as the view shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewThread {
    pub info: cadrs_drawing::annotation::ThreadInfo,
    /// mm a turn.
    pub pitch: f64,
    /// Square to the axis: the angle the thread's turns are measured from.
    pub x: [f64; 3],
    pub right_hand: bool,
}

impl ViewThread {
    /// The thread's frame: its entry, its axis into the part, `x` and `y = axis × x`.
    fn frame(&self) -> Option<(Vec3, Vec3, Vec3, Vec3)> {
        let v = |a: [f64; 3]| Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32);
        let axis = v(self.info.axis).try_normalize()?;
        let x = v(self.x) - axis * v(self.x).dot(axis);
        let x = x
            .try_normalize()
            .unwrap_or_else(|| axis.any_orthonormal_vector());
        Some((v(self.info.center), axis, x, axis.cross(x)))
    }
}

/// The meshes of the active studio's thread textures, and what they were made for.
#[derive(Resource, Default)]
pub struct CosmeticThreads {
    key: Option<(cadrs_core::ElementId, u64, usize)>,
    /// The tile of an external and of an internal thread.
    textures: Option<[Handle<Image>; 2]>,
    /// How many threads are shown.
    pub shown: usize,
}

/// A thread's texture on one of the view's parts (hidden with it).
#[derive(Component)]
pub struct ThreadTexture(pub cadrs_core::PartId);

/// Each tapped hole's and cosmetic Thread feature's thread.
pub fn threads_of(parts: &[&Part], features: &[Feature]) -> Vec<ViewThread> {
    let mut out = Vec::new();
    for f in features {
        let Some(h) = f.hole() else { continue };
        if h.spec.hole_type != cadrs_core::hole::HoleType::Tapped {
            continue;
        }
        let pitch = h.spec.pitch_mm().unwrap_or(1.0);
        // This hole alone, with the sketches its points are on.
        let only: Vec<Feature> = features
            .iter()
            // (Cosmetic Thread features are added once, below.)
            .filter(|g| {
                (g.hole().is_none() && !matches!(g.kind, FeatureKind::Thread(_))) || g.id == f.id
            })
            .cloned()
            .collect();
        for t in cadrs_core::views::threads(parts, &only) {
            out.push(ViewThread {
                info: t,
                pitch,
                // A tapped hole has no modelled thread to line up with.
                x: [0.0; 3],
                right_hand: !h.spec.left_hand,
            });
        }
    }
    // Cosmetic Thread features (#493): the part is a plain cylinder there.
    for (id, cyl, t) in cadrs_core::views::cosmetic_thread_cylinders(parts, features) {
        let Some(FeatureKind::Thread(x)) = features.iter().find(|f| f.id == id).map(|f| &f.kind)
        else {
            continue;
        };
        out.push(ViewThread {
            info: t,
            pitch: x.pitch_mm().unwrap_or(1.0),
            x: cyl.x,
            right_hand: x.clockwise,
        });
    }
    out
}

/// The positions and texture coordinates of `t`'s texture on `part`: the triangles of each
/// cylindrical face about the thread's axis within its diameters (the plain wall, which may be
/// split in several faces), clipped to the thread's length.
pub fn thread_triangles(part: &Part, t: &ViewThread) -> (Vec<[f32; 3]>, Vec<[f32; 2]>) {
    let (mut pos, mut uv) = (Vec::new(), Vec::new());
    let Some((c, axis, x, y)) = t.frame() else {
        return (pos, uv);
    };
    let (len, pitch) = (t.info.length as f32, t.pitch.max(1e-3) as f32);
    let hand = if t.right_hand { 1.0 } else { -1.0 };
    let (lo, hi) = (
        t.info.minor.min(t.info.major) as f32 / 2.0,
        t.info.minor.max(t.info.major) as f32 / 2.0,
    );
    let tol = 0.02 * hi.max(1.0);
    let s = &part.solid;
    for face in &s.faces {
        if face.kind != Some(cadrs_kernel::SurfaceKind::Cylinder) {
            continue;
        }
        let Some((o, d)) = face.axis else { continue };
        let (o, d) = (
            Vec3::new(o[0] as f32, o[1] as f32, o[2] as f32),
            Vec3::new(d[0] as f32, d[1] as f32, d[2] as f32).normalize_or_zero(),
        );
        // About the thread's axis: parallel, and through its entry.
        let off = o - c;
        if d.cross(axis).length() > 1e-3 || (off - axis * off.dot(axis)).length() > tol {
            continue;
        }
        let idx =
            &s.indices[3 * face.first_triangle..3 * (face.first_triangle + face.triangle_count)];
        let at = |i: u32| {
            let p = s.positions[i as usize];
            Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
        };
        // Its radius, from a vertex: the wall, between the thread's diameters.
        let Some(&first) = idx.first() else { continue };
        let r = {
            let q = at(first) - c;
            (q - axis * q.dot(axis)).length()
        };
        if r < lo - tol || r > hi + tol {
            continue;
        }
        for tri in idx.as_chunks::<3>().0 {
            let ps = [at(tri[0]), at(tri[1]), at(tri[2])];
            for p in clip(&ps, c, axis, len) {
                emit(&mut pos, &mut uv, &p, c, axis, x, y, pitch, hand);
            }
        }
    }
    (pos, uv)
}

/// The part of the triangle `ps` between 0 and `len` along `axis` from `c`, as triangles.
fn clip(ps: &[Vec3; 3], c: Vec3, axis: Vec3, len: f32) -> Vec<[Vec3; 3]> {
    let along = |p: Vec3| (p - c).dot(axis);
    let ts = ps.map(along);
    if ts.iter().all(|t| (0.0..=len).contains(t)) {
        return vec![*ps];
    }
    if ts.iter().all(|t| *t <= 0.0) || ts.iter().all(|t| *t >= len) {
        return Vec::new();
    }
    // Sutherland–Hodgman against t ≥ 0, then t ≤ len.
    let mut poly: Vec<Vec3> = ps.to_vec();
    for (keep, plane) in [
        (Box::new(|t: f32| t >= 0.0) as Box<dyn Fn(f32) -> bool>, 0.0),
        (Box::new(move |t: f32| t <= len), len),
    ] {
        let mut out = Vec::with_capacity(poly.len() + 1);
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            let (ta, tb) = (along(a), along(b));
            if keep(ta) {
                out.push(a);
            }
            if keep(ta) != keep(tb) {
                out.push(a + (b - a) * ((plane - ta) / (tb - ta)));
            }
        }
        poly = out;
        if poly.len() < 3 {
            return Vec::new();
        }
    }
    (1..poly.len() - 1)
        .map(|i| [poly[0], poly[i], poly[i + 1]])
        .collect()
}

/// Adds the triangle `ps` with its texture coordinates: `u` its angle about the axis in turns
/// (by the thread's `hand`), `v` its distance along it in pitches. A triangle across the angle's
/// wrap has its corners' `u` unwrapped to the first's, so it doesn't run the tile backwards.
#[allow(clippy::too_many_arguments)]
fn emit(
    pos: &mut Vec<[f32; 3]>,
    uv: &mut Vec<[f32; 2]>,
    ps: &[Vec3; 3],
    c: Vec3,
    axis: Vec3,
    x: Vec3,
    y: Vec3,
    pitch: f32,
    hand: f32,
) {
    let tau = std::f32::consts::TAU;
    let mut first = None;
    for p in ps {
        let q = *p - c;
        let mut u = hand * q.dot(y).atan2(q.dot(x)) / tau;
        let f = *first.get_or_insert(u);
        u -= (u - f).round();
        pos.push(p.to_array());
        uv.push([u, q.dot(axis) / pitch]);
    }
}

/// The texture tile's side (texels): one turn across, one pitch down.
const TILE: u32 = 256;

/// The thread's look at `w` (0..1) of a pitch from its groove's centre (along the axis, at
/// angle 0), as an overlay (straight RGBA) on the part's colour: the groove's two flanks, one
/// in shadow and one lit, deeper toward the root, dark lines at the root and at the crest's
/// edges, and the crest's flat light. `half` is half the groove's width at the wall, in
/// pitches (ISO 68-1 cut into the wall: 7/16 on a shaft at its major diameter, 3/8 in a hole
/// at its minor).
pub fn thread_texel(w: f32, half: f32) -> [f32; 4] {
    let s = w.rem_euclid(1.0);
    let s = if s >= 0.5 { s - 1.0 } else { s };
    let edge = (s.abs() - half).abs();
    if edge < 0.02 || s.abs() < 0.03 {
        return [0.0, 0.0, 0.0, 0.45];
    }
    if s.abs() >= half {
        return [1.0, 1.0, 1.0, 0.22];
    }
    // 1 at the root, 0 at the crest.
    let deep = 1.0 - s.abs() / half;
    if s < 0.0 {
        [0.0, 0.0, 0.0, 0.16 + 0.26 * deep]
    } else {
        [0.0, 0.0, 0.0, 0.04 + 0.14 * deep]
    }
}

/// The tile of a thread with the groove's half width `half` (see [`thread_texel`]), with its
/// mip levels (each the average of four texels of the one above), so far away its turns fade to
/// their average instead of shimmering.
fn tile(half: f32) -> Image {
    let n = TILE as usize;
    // Linear premultiplied-free RGBA in f32, 4×4 samples a texel.
    let mut level: Vec<[f32; 4]> = (0..n * n)
        .map(|i| {
            let (px, py) = ((i % n) as f32, (i / n) as f32);
            let mut acc = [0.0; 4];
            for k in 0..16 {
                let (sx, sy) = ((k % 4) as f32 + 0.5, (k / 4) as f32 + 0.5);
                let (u, v) = ((px + sx / 4.0) / n as f32, (py + sy / 4.0) / n as f32);
                let t = thread_texel(v - u, half);
                for j in 0..4 {
                    acc[j] += t[j] / 16.0;
                }
            }
            acc
        })
        .collect();
    let mut data = Vec::new();
    let mut side = n;
    let mut levels = 0;
    loop {
        data.extend(level.iter().flat_map(|t| {
            [
                (t[0] * 255.0).round() as u8,
                (t[1] * 255.0).round() as u8,
                (t[2] * 255.0).round() as u8,
                (t[3] * 255.0).round() as u8,
            ]
        }));
        levels += 1;
        if side == 1 {
            break;
        }
        let half_side = side / 2;
        level = (0..half_side * half_side)
            .map(|i| {
                let (x, y) = (2 * (i % half_side), 2 * (i / half_side));
                let mut acc = [0.0; 4];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let t = level[(y + dy) * side + x + dx];
                    for j in 0..4 {
                        acc[j] += t[j] / 4.0;
                    }
                }
                acc
            })
            .collect();
        side = half_side;
    }
    let mut image = Image::new_fill(
        Extent3d {
            width: TILE,
            height: TILE,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[0, 0, 0, 0],
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.mip_level_count = levels;
    image.data = Some(data);
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        label: Some("thread".into()),
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 8,
        ..default()
    });
    image
}

#[allow(clippy::too_many_arguments)]
fn update_threads(
    doc: Option<Res<ActiveDocument>>,
    cache: Res<PartCache>,
    mut threads: ResMut<CosmeticThreads>,
    images: Option<ResMut<Assets<Image>>>,
    meshes: Option<ResMut<Assets<Mesh>>>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
    q: Query<Entity, With<ThreadTexture>>,
    mut commands: Commands,
) {
    let el = doc
        .as_ref()
        .and_then(|d| d.active_element())
        .filter(|el| matches!(el.kind, ElementKind::PartStudio { .. }));
    let key = el.map(|el| (el.id, cache.generation, cache.parts.len()));
    if threads.key == key {
        return;
    }
    threads.key = key;
    for e in &q {
        commands.entity(e).despawn();
    }
    threads.shown = 0;
    let (Some(el), Some(mut images), Some(mut meshes), Some(mut materials)) =
        (el, images, meshes, materials)
    else {
        return;
    };
    let features = el.active_features();
    let parts: Vec<&Part> = cache.parts.iter().collect();
    let found = threads_of(&parts, &features);
    if found.is_empty() {
        return;
    }
    let textures = threads
        .textures
        .get_or_insert_with(|| [images.add(tile(7.0 / 16.0)), images.add(tile(3.0 / 8.0))])
        .clone();
    for (t, part) in found
        .iter()
        .flat_map(|t| parts.iter().map(move |p| (t, *p)))
    {
        let (pos, uv) = thread_triangles(part, t);
        if pos.is_empty() {
            continue;
        }
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uv);
        let material = materials.add(StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(textures[usize::from(!t.info.external)].clone()),
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            cull_mode: None,
            double_sided: true,
            // On the wall's own triangles, over them (as the selection's tint).
            depth_bias: 1000.0,
            ..default()
        });
        commands.spawn((
            Name::new("thread-texture"),
            ThreadTexture(part.id),
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(material),
            Transform::IDENTITY,
            DespawnOnExit(AppState::Document),
        ));
        threads.shown += 1;
    }
}

/// Hides a thread's texture with its part (Hide, isolation).
fn show_threads(cache: Res<PartCache>, mut q: Query<(&ThreadTexture, &mut Visibility)>) {
    for (t, mut v) in &mut q {
        let want = if cache.is_hidden(t.0) {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        v.set_if_neq(want);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_texel_shades_the_groove_and_lights_the_crest() {
        let half = 7.0 / 16.0;
        // The root darkest, the shadowed flank darker than the lit one, the crest light.
        let root = thread_texel(0.0, half)[3];
        let shadow = thread_texel(-0.2, half);
        let lit = thread_texel(0.2, half);
        assert!(root > shadow[3] && shadow[3] > lit[3]);
        assert_eq!(thread_texel(0.5, half)[..3], [1.0, 1.0, 1.0]);
        // One pitch on, the same.
        let (a, b) = (thread_texel(0.3, half), thread_texel(1.3, half));
        assert!(
            a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6),
            "{a:?} {b:?}"
        );
    }

    #[test]
    fn the_tile_repeats_across_and_down_and_fades_to_its_average() {
        let img = tile(3.0 / 8.0);
        let n = TILE as usize;
        let data = img.data.as_ref().unwrap();
        let px = |x: usize, y: usize| &data[4 * (y * n + x)..4 * (y * n + x) + 4];
        // A stripe runs along v − u: one texel across and one down is the same texel.
        assert_eq!(px(10, 20), px(11, 21));
        // Across the tile's edges: the last column then the first, as one texel on.
        let (a, b) = (px(n - 1, 5), px(0, 6));
        assert!(
            a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 1),
            "{a:?} {b:?}"
        );
        // Mips down to one texel, the overlay's average.
        assert_eq!(img.texture_descriptor.mip_level_count, 9);
        let last = &data[data.len() - 4..];
        assert!(last[3] > 20 && last[3] < 120, "{last:?}");
    }

    /// The texture's stripes are the thread's helix: along the axis a pitch a turn, of its
    /// hand, and the groove's centre (`v − u` = 0) at angle 0 at the entry.
    #[test]
    fn the_coordinates_follow_the_helix() {
        let t = ViewThread {
            info: cadrs_drawing::annotation::ThreadInfo {
                center: [0.0; 3],
                axis: [0.0, 0.0, -1.0],
                major: 10.0,
                minor: 8.5,
                length: 15.0,
                through: false,
                external: true,
            },
            pitch: 1.5,
            x: [1.0, 0.0, 0.0],
            right_hand: true,
        };
        let (c, axis, x, y) = t.frame().unwrap();
        // y = axis × x: −Z × X = −Y.
        assert!((y - Vec3::NEG_Y).length() < 1e-6);
        // A point a quarter turn round (right-handed about −Z, toward −Y) and a quarter pitch
        // down lies on the groove's centre line: v − u = 0.
        let p = Vec3::new(0.0, -5.0, -0.375);
        let (mut pos, mut uv) = (Vec::new(), Vec::new());
        emit(&mut pos, &mut uv, &[p, p, p], c, axis, x, y, 1.5, 1.0);
        assert!((uv[0][1] - uv[0][0]).abs() < 1e-6, "{:?}", uv[0]);
        // Left-handed: the same point is half a pitch off it.
        let (mut pos, mut uv) = (Vec::new(), Vec::new());
        emit(&mut pos, &mut uv, &[p, p, p], c, axis, x, y, 1.5, -1.0);
        assert!(((uv[0][1] - uv[0][0]) - 0.5).abs() < 1e-6, "{:?}", uv[0]);
    }

    #[test]
    fn a_triangle_is_clipped_to_the_thread() {
        let c = Vec3::ZERO;
        let axis = Vec3::NEG_Z;
        let tri = [
            Vec3::new(5.0, 0.0, 2.0),
            Vec3::new(5.0, 1.0, -4.0),
            Vec3::new(4.9, 1.0, -20.0),
        ];
        let out = clip(&tri, c, axis, 15.0);
        assert!(!out.is_empty());
        for t in &out {
            for p in t {
                let a = p.dot(axis);
                assert!((-1e-4..=15.0 + 1e-4).contains(&a), "{a}");
            }
        }
        // Wholly outside: nothing.
        let above = tri.map(|p| p + Vec3::Z * 30.0);
        assert!(clip(&above, c, axis, 15.0).is_empty());
    }
}
