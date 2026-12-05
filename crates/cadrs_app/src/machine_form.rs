//! What a machine's dialogs share: the CAM Studio's Machine dialog (`cadrs_app_cam`, a crate
//! above this one) and the Assembly tab's Machine Builder ([`crate::assembly::machine_builder`])
//! both show a machine's controller ([`controller_fields`], [`set_controller`]) in forms named
//! `cam-f-<key>` ([`FORM_PREFIX`], [`MachineFormPlugin`]) and warn with the same toast.

use bevy::prelude::*;
use cadrs_core::cam::cadrs_cam::machine::{Machine, MachineKind};
use cadrs_core::cam::cadrs_cam::post::LaserMode;
use cadrs_core::cam::cadrs_cam::tool::Unit as LenUnit;
use cadrs_ui::form::{Field, Unit, Value};
use cadrs_ui::i18n::{tr, tr_with};
use cadrs_ui::prelude::*;
use cadrs_ui::{Notification, show_notification};

use crate::user_machines::catalogue;

/// The CAM Studio dialogs' widget names: `cam-f-<key>`.
pub const FORM_PREFIX: &str = "cam-f-";

/// The `cam-f-` forms: their fields read numbers with [`read_number`].
pub struct MachineFormPlugin;

impl Plugin for MachineFormPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(cadrs_ui::form::FormPlugin::new(FORM_PREFIX).eval(read_number));
    }
}

/// A number typed into a CAM Studio dialog, as the sketch's dimension fields read it:
/// expressions and units (`6*2`, `1/4 in`, `10 mm + 2`, `30 deg`).
fn read_number(text: &str, unit: cadrs_ui::form::Unit) -> Option<f64> {
    use cadrs_sketch::units::{Quantity, eval};
    use cadrs_ui::form::Unit;
    let v = match unit {
        Unit::Mm => eval(text, Quantity::Length).ok()?,
        Unit::Deg => eval(text, Quantity::Angle).ok()?,
        // (Its own suffix off: what's left is a plain expression.)
        _ => {
            let t = text.trim();
            let body = [" mm/min", "mm/min", " rpm", "rpm", " %", "%", " s", "s"]
                .iter()
                .find_map(|s| t.strip_suffix(s))
                .unwrap_or(t);
            eval(body, Quantity::Length).ok()?
        }
    };
    v.is_finite().then_some(v)
}

/// A warning toast.
pub fn toast(world: &mut World, text: &str) {
    let theme = world.resource::<Theme>().clone();
    let mut commands = world.commands();
    show_notification(
        &mut commands,
        &theme,
        Notification::warning(text.to_string()).name("cam-toast"),
    );
    world.flush();
}

/// Where `v` is in `all` (the first, if it isn't): a list field's choice.
pub fn index_of<T: PartialEq + Copy>(all: &[T], v: T) -> usize {
    all.iter().position(|x| *x == v).unwrap_or(0)
}

/// A list field's options: each of `all` by its label.
pub fn labels<T: Copy>(all: &[T], f: impl Fn(T) -> &'static str) -> Vec<String> {
    all.iter().map(|x| f(*x).to_string()).collect()
}

/// The catalogue's machines in the order a dialog lists them: by kind, else by title.
fn listed(cat: &[Machine], by_kind: bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..cat.len()).collect();
    if by_kind {
        order.sort_by_key(|i| index_of(&MachineKind::ALL, cat[*i].kind));
    } else {
        order.sort_by_key(|i| cat[*i].title());
    }
    order
}

/// A machine's controller as a dialog edits it: the catalogue machine it starts from, its
/// spindle and tool changer, and how its programs are written (the post settings, and the
/// rotary ones for a machine with rotary axes). `kinematics`: its travel, rates and indexing
/// axes too, for a catalogue machine; an assembly's machine has them from its axes (the
/// Assembly tab's Machine Builder shows the rest). [`set_controller`] takes the changes.
pub fn controller_fields(
    f: &mut Vec<Field>,
    machine: &Machine,
    by_kind: bool,
    kinematics: bool,
    rotary: bool,
) {
    use cadrs_core::cam::cadrs_cam::Dialect;
    let by_kind = &by_kind;
    let cat = catalogue();
    f.push(Field::check(
        "by-kind",
        &tr("cam-group-by-machine-type"),
        *by_kind,
    ));
    let order = listed(&cat, *by_kind);
    let mut opts: Vec<String> = order
        .iter()
        .map(|i| {
            if *by_kind {
                format!("{}: {}", cat[*i].kind.label(), cat[*i].model)
            } else {
                cat[*i].title()
            }
        })
        .collect();
    let current = order
        .iter()
        .position(|i| cat[*i].title() == machine.title());
    // A machine of a name the list doesn't have (renamed here, or another computer's): itself.
    if current.is_none() {
        opts.insert(0, machine.title());
    }
    f.push(Field::select(
        "machine",
        &tr("cam-machine"),
        opts,
        current.unwrap_or(0),
    ));
    f.push(Field::note(tr_with(
        "cam-machine-kind-controller",
        &[
            ("kind", machine.kind.label()),
            ("controller", machine.dialect.label()),
        ],
    )));
    if kinematics {
        f.push(Field::section(&tr("cam-machine")));
        f.push(Field::text(
            "builder",
            &tr("cam-machine-builder"),
            &machine.builder,
        ));
        f.push(Field::text(
            "model",
            &tr("cam-machine-model"),
            &machine.model,
        ));
        for (i, a) in ["X", "Y", "Z"].iter().enumerate() {
            f.push(Field::number(
                &format!("travel-{i}"),
                &tr_with("cam-axis-travel", &[("axis", a)]),
                machine.travel[i],
                Unit::Mm,
            ));
        }
        f.push(Field::number(
            "rapid",
            &tr("cam-rapid-rate"),
            machine.rapid_rate,
            Unit::Feed,
        ));
        f.push(Field::number(
            "max-feed",
            &tr("cam-fastest-feed"),
            machine.max_feed,
            Unit::Feed,
        ));
    } else {
        // An assembly's machine: its travel and rates are its axes'; the controller family is
        // chosen here rather than by the catalogue machine alone.
        f.push(Field::select(
            "dialect",
            &tr("cam-controller"),
            labels(&Dialect::ALL, Dialect::label),
            index_of(&Dialect::ALL, machine.dialect),
        ));
    }
    if machine.kind.is_milling() {
        f.push(Field::number(
            "max-spindle",
            &tr("cam-fastest-spindle"),
            machine.max_spindle,
            Unit::Rpm,
        ));
        f.push(Field::check(
            "changer",
            &tr("cam-automatic-tool-changer"),
            machine.tool_changer,
        ));
        match &machine.chain {
            _ if !kinematics => {}
            // A machine described by an assembly has the axes that gives it.
            Some(chain) => {
                let axes: Vec<&str> = chain.joints().map(|j| j.name.as_str()).collect();
                f.push(Field::note(tr_with(
                    "cam-machine-own-axes",
                    &[("axes", &axes.join(", "))],
                )));
            }
            None => {
                f.push(Field::check(
                    "indexing",
                    &tr("cam-indexing-rotary-axes"),
                    machine.indexing.is_some(),
                ));
                if let Some(ix) = machine.indexing {
                    f.push(Field::number(
                        "max-tilt",
                        &tr("cam-largest-tilt"),
                        ix.max_tilt,
                        Unit::Deg,
                    ));
                    f.push(Field::select(
                        "rotary",
                        &tr("cam-rotary-axes"),
                        vec![tr("cam-rotary-a-and-c"), tr("cam-rotary-b-and-c")],
                        usize::from(ix.rotary[0] == 'B'),
                    ));
                }
            }
        }
    } else if machine.kind == MachineKind::Laser {
        f.push(Field::number(
            "max-spindle",
            &tr("cam-s-at-full-power"),
            machine.max_spindle,
            Unit::None,
        ));
    }
    let s = &machine.post;
    f.push(Field::section(&tr("cam-post-settings")));
    f.push(Field::select(
        "unit",
        &tr("cam-output-unit"),
        [tr("cam-millimetres"), tr("cam-inches")],
        usize::from(s.output_unit == LenUnit::Inch),
    ));
    f.push(Field::check(
        "adv-wp",
        &tr("cam-advanced-work-planes"),
        s.advanced_work_planes,
    ));
    f.push(Field::check(
        "seq",
        &tr("cam-sequence-numbers"),
        s.sequence_numbers,
    ));
    if s.sequence_numbers {
        f.push(Field::count(
            "block-start",
            &tr("cam-block-number-start"),
            s.block_start as i64,
        ));
        f.push(Field::count(
            "block-inc",
            &tr("cam-block-increment"),
            s.block_increment as i64,
        ));
        f.push(Field::check(
            "tools-only",
            &tr("cam-numbers-at-tool-changes-only"),
            s.numbers_at_tools_only,
        ));
    }
    f.push(Field::check(
        "rapid-pos",
        &tr("cam-rapid-positioning"),
        s.rapid_positioning,
    ));
    if !s.rapid_positioning {
        f.push(Field::number(
            "post-rapid",
            &tr("cam-rapid-feed"),
            s.rapid_rate,
            Unit::Feed,
        ));
    }
    f.push(Field::check("arcs", &tr("cam-output-arcs"), s.output_arcs));
    if s.output_arcs {
        f.push(Field::check(
            "helices",
            &tr("cam-output-helices"),
            s.output_helices,
        ));
    }
    f.push(Field::count(
        "decimals",
        &tr("cam-decimal-places"),
        s.decimals as i64,
    ));
    f.push(Field::check(
        "dec-point",
        &tr("cam-always-write-decimal-point"),
        s.decimal_point,
    ));
    if machine.kind.is_milling() {
        f.push(Field::check(
            "ret-tool",
            &tr("cam-retract-on-tool-changes"),
            s.force_retract_on_tool_change,
        ));
        f.push(Field::check(
            "ret-plane",
            &tr("cam-retract-on-plane-changes"),
            s.force_retract_on_plane_change,
        ));
        f.push(Field::check(
            "ret-end",
            &tr("cam-retract-at-program-end"),
            s.force_retract_on_end,
        ));
        if machine.dialect.has_cycles() {
            f.push(Field::section(&tr("cam-fixed-cycles")));
            f.push(Field::check(
                "cy-drill",
                &tr("cam-cycles-drilling"),
                s.canned_drill,
            ));
            f.push(Field::check(
                "cy-peck",
                &tr("cam-cycles-peck-drilling"),
                s.canned_peck,
            ));
            f.push(Field::check(
                "cy-tap",
                &tr("cam-cycles-tapping"),
                s.canned_tap,
            ));
            f.push(Field::check(
                "cy-chip",
                &tr("cam-cycles-chip-break"),
                s.canned_chip_break,
            ));
        }
    }
    if machine.kind == MachineKind::Laser {
        f.push(Field::select(
            "laser-mode",
            &tr("cam-laser-power"),
            [tr("cam-laser-dynamic"), tr("cam-laser-constant")],
            usize::from(s.laser_mode == LaserMode::Constant),
        ));
    }
    f.push(Field::check(
        "comments",
        &tr("cam-comments-in-program"),
        s.comments,
    ));
    if rotary {
        rotary_post_fields(f, machine);
    }
}

/// The Machine dialog's group for a machine with rotary axes: how its program is written
/// where they turn.
fn rotary_post_fields(f: &mut Vec<Field>, machine: &Machine) {
    use cadrs_core::cam::cadrs_cam::Dialect;
    use cadrs_core::cam::cadrs_cam::post::{RotaryFeed, TiltedPlane, Winding};
    let r = &machine.post.rotary;
    f.push(Field::section(&tr("cam-rotary-post")));
    f.push(Field::check("tcp", &tr("cam-tcp"), r.tcp));
    if r.tcp {
        f.push(Field::text("tcp-on", &tr("cam-tcp-on"), &r.tcp_on));
        f.push(Field::text("tcp-off", &tr("cam-tcp-off"), &r.tcp_off));
        // A controller family with no code of its own posts without it until one is given.
        if r.tcp_codes(machine.dialect, 1).is_none() {
            f.push(Field::error(tr("cam-tcp-needs-codes")));
        } else {
            f.push(Field::note(tr("cam-tcp-codes-note")));
        }
    }
    f.push(Field::select(
        "tilted-plane",
        &tr("cam-tilted-planes"),
        [
            tr("cam-tilted-plane-control"),
            tr("cam-tilted-plane-positions"),
        ],
        usize::from(r.tilted_plane == TiltedPlane::Positions),
    ));
    if r.tilted_plane == TiltedPlane::Control && machine.dialect != Dialect::Fanuc {
        f.push(Field::note(tr("cam-tilted-plane-no-code")));
    }
    f.push(Field::select(
        "rot-feed",
        &tr("cam-rotary-feed"),
        labels(&RotaryFeed::ALL, RotaryFeed::label),
        index_of(&RotaryFeed::ALL, r.feed),
    ));
    // A rotary axis without stops: rolled over by the control, or written as turned.
    f.push(Field::select(
        "rot-winding",
        &tr("cam-rotary-winding"),
        [tr("cam-winding-rollover"), tr("cam-winding-wound")],
        index_of(&Winding::ALL, r.winding),
    ));
    if r.winding == Winding::Rollover {
        f.push(Field::note(tr("cam-winding-rollover-note")));
    }
    f.push(Field::number(
        "rot-tol",
        &tr("cam-rotary-tolerance"),
        r.tolerance,
        Unit::Mm,
    ));
    f.push(Field::number(
        "rot-axis-tol",
        &tr("cam-rotary-axis-tolerance"),
        r.axis_tolerance,
        Unit::Deg,
    ));
    f.push(Field::number(
        "rot-retract",
        &tr("cam-rotary-retract"),
        r.retract,
        Unit::Mm,
    ));
    f.push(Field::count(
        "angle-decimals",
        &tr("cam-angle-decimal-places"),
        r.angle_decimals as i64,
    ));
}

/// A changed field of [`controller_fields`]: the catalogue machine chosen (`from`: its place
/// in the catalogue), or one of the machine's own settings.
pub fn set_controller(
    machine: &mut Machine,
    by_kind: &mut bool,
    from: &mut Option<usize>,
    key: &str,
    v: &Value,
) {
    use cadrs_core::cam::cadrs_cam::Dialect;
    if let ("dialect", Value::Index(i)) = (key, v) {
        machine.dialect = Dialect::ALL[(*i).min(Dialect::ALL.len() - 1)];
        return;
    }
    let s = &mut machine.post;
    match (key, v) {
        ("by-kind", Value::Bool(b)) => *by_kind = *b,
        ("machine", Value::Index(i)) => {
            let cat = catalogue();
            let order = listed(&cat, *by_kind);
            // (The list starts with the machine itself when its name isn't in it.)
            let own = !cat.iter().any(|m| m.title() == machine.title());
            let i = if own { i.checked_sub(1) } else { Some(*i) };
            if let Some(&k) = i.and_then(|i| order.get(i)) {
                *machine = cat[k].clone();
                *from = Some(k);
            }
        }
        ("builder", Value::Text(t)) => machine.builder = t.clone(),
        ("model", Value::Text(t)) => machine.model = t.clone(),
        (k, Value::Number(n)) if k.starts_with("travel-") => {
            if let Ok(i) = k[7..].parse::<usize>() {
                machine.travel[i.min(2)] = *n;
            }
        }
        ("rapid", Value::Number(n)) => machine.rapid_rate = *n,
        ("max-feed", Value::Number(n)) => machine.max_feed = *n,
        ("max-spindle", Value::Number(n)) => machine.max_spindle = *n,
        ("changer", Value::Bool(b)) => machine.tool_changer = *b,
        ("indexing", Value::Bool(b)) => {
            machine.indexing = b.then_some(cadrs_core::cam::cadrs_cam::Indexing {
                max_tilt: machine.indexing.map_or(110.0, |i| i.max_tilt),
                rotary: machine.indexing.map_or(['A', 'C'], |i| i.rotary),
            })
        }
        ("rotary", Value::Index(i)) => {
            if let Some(ix) = &mut machine.indexing {
                ix.rotary = if *i == 1 { ['B', 'C'] } else { ['A', 'C'] };
            }
        }
        ("max-tilt", Value::Number(n)) => {
            if let Some(i) = &mut machine.indexing {
                i.max_tilt = n.clamp(0.0, 180.0)
            }
        }
        ("unit", Value::Index(i)) => {
            s.output_unit = if *i == 1 { LenUnit::Inch } else { LenUnit::Mm }
        }
        ("adv-wp", Value::Bool(b)) => s.advanced_work_planes = *b,
        ("seq", Value::Bool(b)) => s.sequence_numbers = *b,
        ("block-start", Value::Number(n)) => s.block_start = n.max(0.0) as u32,
        ("block-inc", Value::Number(n)) => s.block_increment = n.max(1.0) as u32,
        ("tools-only", Value::Bool(b)) => s.numbers_at_tools_only = *b,
        ("rapid-pos", Value::Bool(b)) => s.rapid_positioning = *b,
        ("post-rapid", Value::Number(n)) => s.rapid_rate = n.max(1.0),
        ("arcs", Value::Bool(b)) => s.output_arcs = *b,
        ("helices", Value::Bool(b)) => s.output_helices = *b,
        ("decimals", Value::Number(n)) => s.decimals = n.clamp(0.0, 6.0) as u32,
        ("dec-point", Value::Bool(b)) => s.decimal_point = *b,
        ("ret-tool", Value::Bool(b)) => s.force_retract_on_tool_change = *b,
        ("ret-plane", Value::Bool(b)) => s.force_retract_on_plane_change = *b,
        ("ret-end", Value::Bool(b)) => s.force_retract_on_end = *b,
        ("cy-drill", Value::Bool(b)) => s.canned_drill = *b,
        ("cy-peck", Value::Bool(b)) => s.canned_peck = *b,
        ("cy-tap", Value::Bool(b)) => s.canned_tap = *b,
        ("cy-chip", Value::Bool(b)) => s.canned_chip_break = *b,
        ("laser-mode", Value::Index(i)) => {
            s.laser_mode = if *i == 1 {
                LaserMode::Constant
            } else {
                LaserMode::Dynamic
            }
        }
        ("comments", Value::Bool(b)) => s.comments = *b,
        ("tcp", Value::Bool(b)) => s.rotary.tcp = *b,
        ("tcp-on", Value::Text(t)) => s.rotary.tcp_on = t.trim().to_string(),
        ("tcp-off", Value::Text(t)) => s.rotary.tcp_off = t.trim().to_string(),
        ("tilted-plane", Value::Index(i)) => {
            use cadrs_core::cam::cadrs_cam::post::TiltedPlane;
            s.rotary.tilted_plane = if *i == 1 {
                TiltedPlane::Positions
            } else {
                TiltedPlane::Control
            }
        }
        ("rot-feed", Value::Index(i)) => {
            use cadrs_core::cam::cadrs_cam::post::RotaryFeed;
            s.rotary.feed = RotaryFeed::ALL[(*i).min(2)]
        }
        ("rot-winding", Value::Index(i)) => {
            use cadrs_core::cam::cadrs_cam::post::Winding;
            s.rotary.winding = Winding::ALL[(*i).min(Winding::ALL.len() - 1)]
        }
        ("rot-tol", Value::Number(n)) => s.rotary.tolerance = n.clamp(0.0001, 1.0),
        ("rot-axis-tol", Value::Number(n)) => s.rotary.axis_tolerance = n.clamp(0.001, 10.0),
        ("rot-retract", Value::Number(n)) => s.rotary.retract = n.max(0.0),
        ("angle-decimals", Value::Number(n)) => s.rotary.angle_decimals = n.clamp(0.0, 6.0) as u32,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_numbers_read_as_expressions() {
        // As the dialogs read them: the expression first, the plain reading after.
        let f = cadrs_ui::form::FormSettings {
            prefix: FORM_PREFIX.into(),
            eval: Some(read_number),
        };
        let near = |a: Option<f64>, b: f64| a.is_some_and(|a| (a - b).abs() < 1e-9);
        assert!(near(f.read("6*2", Unit::Mm), 12.0));
        assert!(near(f.read("1/4 in", Unit::Mm), 6.35));
        assert!(near(f.read("0.25 in", Unit::Mm), 6.35));
        assert!(near(f.read("10 mm + 2", Unit::Mm), 12.0));
        assert!(near(f.read("30 deg", Unit::Deg), 30.0));
        assert!(near(f.read("1200 mm/min", Unit::Feed), 1200.0));
        assert!(near(f.read("2000*1.5 rpm", Unit::Rpm), 3000.0));
        assert_eq!(f.read("six", Unit::Mm), None);
    }
}

#[cfg(test)]
mod icon_tests {
    use cadrs_core::cam::cadrs_cam::{MachineKind, Pattern, ToolKind};

    /// Every pattern, tool and machine names an icon cadrs_icons has.
    #[test]
    fn cam_icons_exist() {
        let names = Pattern::ALL
            .iter()
            .map(|p| p.icon())
            .chain(ToolKind::ALL.iter().map(|t| t.icon()))
            .chain(MachineKind::ALL.iter().map(|m| m.icon()));
        for n in names {
            assert!(cadrs_ui::icon::has_icon(n), "{n}");
        }
    }
}
