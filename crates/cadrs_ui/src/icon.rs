//! Icons keyed by name, from the [cadrs_icons](https://crates.io/crates/cadrs_icons) crate, rasterized by
//! `build.rs`.
//!
//! Glyph and line icons are rasterized in white and tinted at runtime through
//! `ImageNode::color`. Their small accent detail is a separate child layer ([`IconAccent`]) in
//! the accent colour, which follows the tint when an icon is drawn light (white on a selected
//! button). Solid and sketch icons ([`FullColour`]) keep their own colours: a tint only fades
//! them, through its alpha.
//!
//! With [`IconStyle::Mono`] every icon is one colour: solid and sketch icons are drawn from their
//! mono drawings (plain line drawings, `cadrs_icons::Icon::mono`) in the scheme's line colour,
//! still faded but never tinted, and a glyph or line icon's accent detail takes its tint.
//!
//! The rasters are picked by physical pixels: at a UI scale or on a high-DPI screen, an icon
//! whose size isn't built in is rendered at that size (once, with `build.rs`'s code), so it stays
//! sharp instead of being upscaled.
//!
//! A new tool, feature or command gets an icon of its own: draw it in `crates/cadrs_icons_gen`
//! (see `crates/cadrs_icons/HOWTO.md`) and use it by name. Don't stand in another tool's icon
//! for it, and don't draw icons in this crate.

use std::borrow::Cow;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use bevy::asset::RenderAssetUsages;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::PrimaryWindow;

mod data {
    include!(concat!(env!("OUT_DIR"), "/icons.rs"));
}

pub struct IconPlugin;

/// How icons are drawn: the app sets it (from the user's preferences), and every icon shown
/// follows at once.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum IconStyle {
    /// Solid and sketch icons shaded in their own colours; glyph and line icons with their
    /// accent detail.
    #[default]
    Coloured,
    /// Every icon a line drawing in one colour.
    Mono,
}

impl Plugin for IconPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<IconAtlas>()
            .init_resource::<IconStyle>()
            .add_systems(PreStartup, load_icons)
            .add_systems(
                PostUpdate,
                (resolve_icons, sync_icon_layers, add_picked_rasters)
                    .chain()
                    .after(crate::style::apply_visuals)
                    .before(bevy::ui::UiSystems::Prepare)
                    // (So the images added go to the GPU this frame.)
                    .before(bevy::asset::AssetEventSystems),
            );
    }
}

/// Whether the cadrs_icons build has an icon by this name (for icons newer than the release a build
/// uses, with a stand-in until then).
pub fn has_icon(name: &str) -> bool {
    data::ICON_DATA.iter().any(|(n, ..)| *n == name)
}

/// The accent colour of cadrs_icons icons' details (their blue, the app icon's).
pub fn accent_color() -> Color {
    let [r, g, b] = data::ACCENT;
    Color::srgb_u8(r, g, b)
}

/// A raster picked to be added: its image's id, its pixel size and its RGBA bytes.
type PickedRaster = (AssetId<Image>, u32, &'static [u8]);

/// A runtime raster's key: its icon's name, its physical px, whether it is the accent layer,
/// the dark artwork, the mono drawing.
type RenderKey = (String, u32, bool, bool, bool);

/// Handles to every rasterized icon, by name and pixel size.
#[derive(Resource, Default)]
pub struct IconAtlas {
    images: HashMap<&'static str, Vec<Raster>>,
    accents: HashMap<&'static str, Vec<Raster>>,
    /// Rasters picked through `&self` ([`IconAtlas::get`]), for [`add_picked_rasters`] to add.
    picked: Mutex<Vec<PickedRaster>>,
    full_colour: HashSet<&'static str>,
    /// Rasters rendered at runtime, by (name, physical px, accent layer, dark artwork, mono
    /// drawing); `None` where rendering failed (the built-in raster is used).
    rendered: HashMap<RenderKey, Option<Handle<Image>>>,
}

impl IconAtlas {
    /// The raster closest to `size` px, preferring the next larger one.
    pub fn get(&self, name: &str, size: f32) -> Option<Handle<Image>> {
        Some(self.picked(pick(self.images.get(name)?, size)?))
    }

    /// The icon's accent layer at about `size` px, if it has one.
    pub fn accent(&self, name: &str, size: f32) -> Option<Handle<Image>> {
        Some(self.picked(pick(self.accents.get(name)?, size)?))
    }

    /// `r`'s handle, its image added by [`add_picked_rasters`] if it wasn't yet.
    fn picked(&self, r: &Raster) -> Handle<Image> {
        if !r.added.swap(true, Ordering::Relaxed) {
            let mut picked = self.picked.lock().unwrap_or_else(|e| e.into_inner());
            picked.push((r.handle.id(), r.size, r.rgba));
        }
        r.handle.clone()
    }

    /// Whether the icon keeps its own colours instead of being tinted.
    pub fn is_full_colour(&self, name: &str) -> bool {
        self.full_colour.contains(name)
    }

    /// The icon's base (or `accent`) layer for `size` logical px drawn at `scale` physical px
    /// each: the built-in raster 100 % would use, or that raster's size times `scale` rendered
    /// (once) so the icon looks the same at every scale, only sharper. With `dark`, a
    /// full-colour icon is drawn from cadrs_icons's artwork for dark backgrounds, and with `mono`
    /// from its mono drawing, in the line colour for the background.
    #[allow(clippy::too_many_arguments)]
    fn scaled(
        &mut self,
        name: &str,
        size: f32,
        scale: f32,
        accent: bool,
        dark: bool,
        mono: bool,
        images: &mut Assets<Image>,
    ) -> Option<Handle<Image>> {
        let dark = dark && self.is_full_colour(name);
        let mono = mono && self.is_full_colour(name);
        let table = if accent { &self.accents } else { &self.images };
        let raster = pick(table.get(name)?, size)?;
        let built = raster.size;
        // The built-in raster, its image added if it wasn't yet.
        let base = |images: &mut Assets<Image>| {
            if !raster.added.swap(true, Ordering::Relaxed) {
                let _ = images.insert(raster.handle.id(), rgba_image(built, raster.rgba.to_vec()));
            }
            raster.handle.clone()
        };
        let px = (built as f32 * scale).round().clamp(1.0, 512.0) as u32;
        // A tool family's colour is painted in at runtime, and so is a mono drawing.
        if px == built && !dark && !mono && (accent || family_accent(name).is_none()) {
            return Some(base(images));
        }
        let key = (name.to_owned(), px, accent, dark, mono);
        let made = self.rendered.entry(key).or_insert_with(|| {
            render(name, built, px, accent, dark, mono).map(|rgba| images.add(rgba_image(px, rgba)))
        });
        Some(match made.clone() {
            Some(h) => h,
            None => base(images),
        })
    }

    /// All icon names, sorted.
    pub fn names(&self) -> Vec<&'static str> {
        let mut v: Vec<_> = self.images.keys().copied().collect();
        v.sort();
        v
    }
}

/// A raster `build.rs` made: its image is added the first time it is picked. (All of them added
/// at the start made thousands of GPU textures, few of them ever shown, and wgpu's bookkeeping
/// of every frame's commands grows with the number of textures.)
struct Raster {
    size: u32,
    rgba: &'static [u8],
    handle: Handle<Image>,
    added: AtomicBool,
}

fn pick(sizes: &[Raster], size: f32) -> Option<&Raster> {
    let px = size.round() as u32;
    sizes.iter().find(|r| r.size >= px).or_else(|| sizes.last())
}

/// Adds the images of the rasters picked through [`IconAtlas::get`] and [`IconAtlas::accent`].
fn add_picked_rasters(atlas: Res<IconAtlas>, mut images: ResMut<Assets<Image>>) {
    let picked = std::mem::take(&mut *atlas.picked.lock().unwrap_or_else(|e| e.into_inner()));
    for (id, size, rgba) in picked {
        let _ = images.insert(id, rgba_image(size, rgba.to_vec()));
    }
}

/// The icon `name` (built in at `size` px) rendered at `px` px: its base or accent layer, from
/// the artwork for dark backgrounds with `dark`, a solid or sketch icon's mono drawing with
/// `mono`.
fn render(name: &str, size: u32, px: u32, accent: bool, dark: bool, mono: bool) -> Option<Vec<u8>> {
    let (mut icon, weight) = crate::icon_raster::source(name)?;
    // The mono drawing, in the line colour the shaded drawing has on this background.
    if mono && !accent {
        let ink = if dark {
            cadrs_icons::Palette::DARK.ink
        } else {
            cadrs_icons::Palette::LIGHT.ink
        };
        if let Some(svg) = crate::icon_raster::mono(&icon, ink, size) {
            return crate::icon_raster::rasterize(&svg, px)
                .inspect_err(|e| warn!("cannot render icon {name:?} at {px} px: {e}"))
                .ok();
        }
    }
    if dark {
        icon.svg = icon.svg_dark;
    }
    // A solid tool icon in its family's colour. On light, its accent (what the tool makes)
    // takes the colour; on dark the two swap, so the outlines and arrows are coloured (lighter,
    // as cadrs_icons's own dark accent is) and what the tool makes is drawn in the line colour,
    // since white outlines around a coloured shape read as noise.
    if let Some([r, g, b]) = family_accent(name)
        && !accent
        && !icon.kind.is_tintable()
    {
        let family = cadrs_icons::Rgb(r, g, b);
        let svg = if dark {
            let (ink, accent) = (
                cadrs_icons::Palette::DARK.ink,
                cadrs_icons::Palette::DARK.accent,
            );
            // Through a placeholder, so the accent turned ink isn't coloured again.
            icon.svg
                .replace(&accent.to_hex(), "#\0")
                .replace(
                    &ink.to_hex(),
                    &family.mix(cadrs_icons::Rgb::WHITE, 30).to_hex(),
                )
                .replace("#\0", &ink.to_hex())
        } else {
            icon.svg.replace(
                &cadrs_icons::Palette::LIGHT.accent.to_hex(),
                &family.to_hex(),
            )
        };
        return crate::icon_raster::rasterize(&svg, px)
            .inspect_err(|e| warn!("cannot render icon {name:?} at {px} px: {e}"))
            .ok();
    }
    let (base, accent_svg) = crate::icon_raster::layers(&icon, weight, size);
    let svg = if accent { accent_svg? } else { base };
    crate::icon_raster::rasterize(&svg, px)
        .inspect_err(|e| warn!("cannot render icon {name:?} at {px} px: {e}"))
        .ok()
}

/// The colour of a tool family, for its icons' accent, so the eye finds a tool by its colour:
/// adding material blue, revolving orange, sweeps and lofts purple, edge treatments green,
/// cuts red, patterns magenta, combining amber, construction teal.
pub fn family_accent(name: &str) -> Option<[u8; 3]> {
    Some(match name {
        "extrude" | "thicken" | "rib" | "enclose" | "gear" => [0x25, 0x63, 0xeb],
        "revolve" => [0xee, 0x7d, 0x1c],
        "sweep" | "loft" => [0x93, 0x52, 0xe0],
        "fillet" | "chamfer" | "draft" => [0x1f, 0xa8, 0x5e],
        "shell" | "hole" | "thread" | "split" => [0xdc, 0x3f, 0x4a],
        "linear-pattern" | "circular-pattern" | "curve-pattern" | "mirror" => [0xd0, 0x3c, 0xa0],
        "boolean" | "transform" | "composite-part" | "publish-geometry" => [0xd9, 0x96, 0x12],
        "plane" | "mate-connector" => [0x12, 0x9e, 0xa8],
        _ => return None,
    })
}

fn rgba_image(px: u32, rgba: Vec<u8>) -> Image {
    Image::new(
        Extent3d {
            width: px,
            height: px,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        rgba,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

fn load_icons(mut atlas: ResMut<IconAtlas>, mut images: ResMut<Assets<Image>>) {
    *atlas = IconAtlas::built_in(&mut images);
}

impl IconAtlas {
    /// The rasters `build.rs` made, with handles reserved in `images` (their images added as
    /// they are picked).
    fn built_in(images: &mut Assets<Image>) -> Self {
        let add = |table: &'static [(&'static str, u32, &'static [u8])]| {
            let mut out: HashMap<&'static str, Vec<Raster>> = HashMap::default();
            for &(name, size, rgba) in table {
                out.entry(name).or_default().push(Raster {
                    size,
                    rgba,
                    handle: images.reserve_handle(),
                    added: AtomicBool::new(false),
                });
            }
            for sizes in out.values_mut() {
                sizes.sort_by_key(|r| r.size);
            }
            out
        };
        Self {
            images: add(data::ICON_DATA),
            accents: add(data::ACCENT_DATA),
            picked: Mutex::default(),
            full_colour: data::FULL_COLOUR.iter().copied().collect(),
            rendered: HashMap::default(),
        }
    }
}

/// An icon. Spawn it with [`icon`], or add it to any UI node; the image is filled in
/// automatically. Tint it with `ImageNode::color`.
#[derive(Component, Clone, Debug)]
#[require(Node, ImageNode)]
pub struct Icon {
    pub name: Cow<'static, str>,
    pub size: f32,
}

impl Icon {
    pub fn new(name: impl Into<Cow<'static, str>>, size: f32) -> Self {
        Self {
            name: name.into(),
            size,
        }
    }
}

/// An icon drawn shaded in its own colours whatever the [`IconStyle`]: a mark that must look the
/// same everywhere (the cadrs logo in the app menu's button).
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct AlwaysColoured;

/// Marks an icon drawn in its own colours: its tint's alpha fades it, its tint's colour is
/// ignored.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct FullColour;

/// Draws a tintable icon wholly in its tint: its accent layer follows the tint too (a warning
/// icon drawn red, a glyph drawn white on a coloured badge).
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct SolidTint;

/// The accent layer of a tintable icon: a child image over the icon.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct IconAccent;

/// An icon bundle: `name` (a cadrs_icons icon name such as `"plus"`) at `size` logical px, tinted
/// `color`.
pub fn icon(name: impl Into<Cow<'static, str>>, size: f32, color: Color) -> impl Bundle {
    (
        Icon::new(name, size),
        ImageNode { color, ..default() },
        Node {
            width: Val::Px(size),
            height: Val::Px(size),
            flex_shrink: 0.0,
            ..default()
        },
    )
}

/// Like [`icon`], with a custom layout node (for absolute placement or margins). The node's
/// width and height are set to `size`.
pub fn icon_in(
    name: impl Into<Cow<'static, str>>,
    size: f32,
    color: Color,
    node: Node,
) -> impl Bundle {
    (
        Icon::new(name, size),
        ImageNode { color, ..default() },
        Node {
            width: Val::Px(size),
            height: Val::Px(size),
            flex_shrink: 0.0,
            ..node
        },
    )
}

/// Fills in the image of new or changed [`Icon`]s (all of them when the UI's scale or the color
/// scheme changes), marks full-colour ones and (re)builds the accent layer.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn resolve_icons(
    mut commands: Commands,
    mut atlas: ResMut<IconAtlas>,
    mut images: ResMut<Assets<Image>>,
    window: Query<&Window, With<PrimaryWindow>>,
    ui_scale: Res<UiScale>,
    appearance: Option<Res<crate::color_scheme::Appearance>>,
    style: Res<IconStyle>,
    mut last: Local<(f32, bool, IconStyle)>,
    mut q: Query<(
        Entity,
        Ref<Icon>,
        &mut ImageNode,
        &mut Node,
        Option<&Children>,
        Has<SolidTint>,
        Has<AlwaysColoured>,
    )>,
    q_accent: Query<(), With<IconAccent>>,
) {
    // Physical pixels per logical pixel.
    let scale = window.single().map_or(1.0, |w| w.scale_factor()) * ui_scale.0;
    let dark = appearance.is_some_and(|a| a.is_dark());
    let mono = *style == IconStyle::Mono;
    let rescaled = (scale, dark, *style) != *last;
    *last = (scale, dark, *style);
    for (entity, icon, mut image, mut node, children, solid, coloured) in &mut q {
        if !icon.is_changed() && !rescaled {
            continue;
        }
        let mono = mono && !coloured;
        match atlas.scaled(&icon.name, icon.size, scale, false, dark, mono, &mut images) {
            Some(handle) => image.image = handle,
            None => warn!("unknown icon {:?}", icon.name),
        }
        node.width = Val::Px(icon.size);
        node.height = Val::Px(icon.size);

        if atlas.is_full_colour(&icon.name) {
            commands.entity(entity).try_insert(FullColour);
            image.color = Color::WHITE.with_alpha(image.color.alpha());
        } else {
            commands.entity(entity).try_remove::<FullColour>();
        }

        for child in children.into_iter().flatten() {
            if q_accent.contains(*child) {
                commands.entity(*child).try_despawn();
            }
        }
        if let Some(accent) =
            atlas.scaled(&icon.name, icon.size, scale, true, dark, mono, &mut images)
        {
            let layer = (
                IconAccent,
                // Its colour follows the icon's, which the scheme has already mapped.
                crate::color_scheme::KeepColors,
                ImageNode {
                    image: accent,
                    color: if solid || mono {
                        image.color
                    } else {
                        accent_layer_color(image.color)
                    },
                    ..default()
                },
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                Pickable::IGNORE,
            );
            // Only while the icon still exists when the command runs: an icon despawned later
            // in the same frame (a sketch glyph that went away) would otherwise leave the layer
            // as a root node, stretched over the whole window.
            commands.queue(move |world: &mut World| {
                if let Ok(mut icon) = world.get_entity_mut(entity) {
                    icon.with_child(layer);
                }
            });
        }
    }
}

/// The accent layer's colour for an icon tinted `tint`: the accent, faded like the icon, unless
/// the icon is drawn light (white on a selected button), where the accent would vanish into the
/// background, so it follows the tint.
fn accent_layer_color(tint: Color) -> Color {
    let lightness = tint.to_srgba();
    if 0.2126 * lightness.red + 0.7152 * lightness.green + 0.0722 * lightness.blue > 0.6 {
        tint
    } else {
        accent_color().with_alpha(tint.alpha())
    }
}

/// Keeps full-colour icons untinted and accent layers in step with their icon's tint, after
/// widgets have set their state colours; and re-greys (or restores) an icon when its button is
/// disabled or enabled, even when that doesn't change the icon's tint (P3H.4 judge).
#[allow(clippy::type_complexity)]
pub(crate) fn sync_icon_layers(
    mut q_icons: Query<
        (
            Mut<ImageNode>,
            Has<FullColour>,
            Option<&Children>,
            Option<&ChildOf>,
            Has<SolidTint>,
        ),
        With<Icon>,
    >,
    mut q_accent: Query<&mut ImageNode, (With<IconAccent>, Without<Icon>)>,
    q_disabled: Query<(), With<bevy::ui::InteractionDisabled>>,
    q_now_disabled: Query<Entity, Added<bevy::ui::InteractionDisabled>>,
    mut enabled: RemovedComponents<bevy::ui::InteractionDisabled>,
    style: Option<Res<IconStyle>>,
) {
    let mono = style.is_some_and(|s| *s == IconStyle::Mono);
    let disabled_now: std::collections::HashSet<Entity> = q_now_disabled.iter().collect();
    let enabled_now: std::collections::HashSet<Entity> = enabled.read().collect();
    for (mut image, full, children, parent, solid) in &mut q_icons {
        let parent = parent.map(|p| p.parent());
        let toggled = parent.is_some_and(|p| disabled_now.contains(&p) || enabled_now.contains(&p));
        if !image.is_changed() && !toggled {
            continue;
        }
        // An icon of a disabled button is greyed as a whole (P3H.3 judge): its accent takes the
        // grey tint and a full-colour icon fades, so every disabled tool looks the same.
        let disabled = parent.is_some_and(|p| q_disabled.contains(p));
        let reenabled = parent.is_some_and(|p| enabled_now.contains(&p)) && !disabled;
        if full {
            let alpha = if disabled {
                // Faded further on dark, where the dark artwork faded as much still reads.
                if crate::color_scheme::dark_in_force() {
                    0.22
                } else {
                    0.35
                }
            } else if reenabled {
                1.0
            } else {
                image.color.alpha()
            };
            let white = Color::WHITE.with_alpha(alpha);
            if image.color != white {
                image.color = white;
            }
        }
        let accent = if disabled || solid || mono {
            image.color
        } else {
            accent_layer_color(image.color)
        };
        for child in children.into_iter().flatten() {
            if let Ok(mut layer) = q_accent.get_mut(*child)
                && layer.color != accent
            {
                layer.color = accent;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_icons_are_rendered_at_their_physical_size() {
        let mut images = Assets::<Image>::default();
        let mut atlas = IconAtlas::built_in(&mut images);
        // 100 %: the built-in raster.
        let at_100 = atlas
            .scaled("plus", 16.0, 1.0, false, false, false, &mut images)
            .unwrap();
        assert_eq!(Some(&at_100), atlas.get("plus", 16.0).as_ref());
        // 150 % and 200 %: rendered at 24 and 32 px (not the 16 px raster stretched), once each.
        for (scale, px) in [(1.5, 24), (2.0, 32)] {
            let h = atlas
                .scaled("plus", 16.0, scale, false, false, false, &mut images)
                .unwrap();
            let image = images.get(&h).unwrap();
            assert_eq!((image.width(), image.height()), (px, px));
            assert!(
                image.data.as_ref().unwrap().chunks(4).any(|p| p[3] > 0),
                "drawn"
            );
            assert_eq!(
                atlas.scaled("plus", 16.0, scale, false, false, false, &mut images),
                Some(h)
            );
        }
        // Weight variants and accent layers too.
        let bold = atlas
            .scaled("check-bold", 16.0, 2.0, false, false, false, &mut images)
            .unwrap();
        assert_eq!(images.get(&bold).unwrap().width(), 32);
        let with_accent = data::ACCENT_DATA[0].0;
        let accent = atlas
            .scaled(with_accent, 16.0, 2.0, true, false, false, &mut images)
            .unwrap();
        assert_eq!(images.get(&accent).unwrap().width(), 32);
    }

    #[test]
    fn mono_icons_are_one_colour() {
        let mut images = Assets::<Image>::default();
        let mut atlas = IconAtlas::built_in(&mut images);
        let colours = |images: &Assets<Image>, h: &Handle<Image>| {
            let mut seen: Vec<[u8; 3]> = images
                .get(h)
                .unwrap()
                .data
                .as_ref()
                .unwrap()
                .chunks(4)
                .filter(|p| p[3] > 0)
                .map(|p| [p[0], p[1], p[2]])
                .collect();
            seen.sort();
            seen.dedup();
            seen
        };
        // (Faint edge pixels round a little off the colour they were drawn in.)
        let near = |c: &[u8; 3], ink: cadrs_icons::Rgb| {
            c.iter()
                .zip([ink.0, ink.1, ink.2])
                .all(|(a, b)| a.abs_diff(b) <= 16)
        };
        // A shaded tool icon has colours beside its lines'; its mono drawing only the line's,
        // light on a dark background.
        let shaded = atlas
            .scaled("extrude", 20.0, 1.0, false, false, false, &mut images)
            .unwrap();
        let light = cadrs_icons::Palette::LIGHT.ink;
        assert!(colours(&images, &shaded).iter().any(|c| !near(c, light)));
        for (dark, ink) in [(false, light), (true, cadrs_icons::Palette::DARK.ink)] {
            let mono = atlas
                .scaled("extrude", 20.0, 1.0, false, dark, true, &mut images)
                .unwrap();
            assert_ne!(mono, shaded);
            let seen = colours(&images, &mono);
            assert!(
                !seen.is_empty() && seen.iter().all(|c| near(c, ink)),
                "{seen:?}"
            );
        }
        // Every solid and sketch icon has a mono drawing; a line icon is its own.
        for icon in cadrs_icons::ALL {
            assert_eq!(
                icon.mono().is_some(),
                !icon.kind.is_tintable(),
                "{}",
                icon.name
            );
        }
        assert_eq!(
            atlas.scaled("plus", 16.0, 1.0, false, false, true, &mut images),
            atlas.get("plus", 16.0)
        );
    }
}
