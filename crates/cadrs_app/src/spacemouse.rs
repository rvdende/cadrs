//! Six-degree-of-freedom input (3Dconnexion SpaceMouse) for the Part Studio and Assembly
//! viewport.
//!
//! Device access runs on a background thread so a missing driver, device or spacenav daemon
//! cannot block the Bevy event loop. Backends publish axis samples in the device's own axes (as
//! its USB reports carry them); this module owns the camera mapping shared by Windows (the raw
//! HID reports) and Linux (the spacenavd daemon). macOS and the browser have no backend yet.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, SendError, Sender};
use std::time::Duration;

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use web_time::Instant;

use cadrs_core::preferences::{Preferences, SpaceMouseZoom};

use crate::camera::ViewState;
use crate::viewport::{ActiveKind, ViewportView};
use crate::{AppState, eda_area::Eda2d};

// Rates at full deflection, tuned on a SpaceNavigator.
const PAN_PIXELS_PER_SECOND: f32 = 480.0;
const ROTATION_DEGREES_PER_SECOND: f32 = 100.0;
const ZOOM_PER_SECOND: f32 = 1.4;
const MAX_INPUT_WINDOW: f32 = 0.05;
const MAX_QUEUED_SAMPLES: usize = 64;
/// A cap's full deflection in device counts (spacenavd passes them on unscaled).
#[cfg(any(target_os = "windows", target_os = "linux", test))]
const FULL_DEFLECTION: f32 = 350.0;
/// Counts below this read as rest, as with spacenavd's default dead zone, so a cap that doesn't
/// settle exactly on zero doesn't creep the view.
#[cfg(any(target_os = "windows", target_os = "linux", test))]
const DEAD_ZONE: i32 = 2;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct MotionSample {
    /// Translation and rotation rates, normalized to approximately -1..=1.
    axes: [f32; 6],
    /// Time represented by the sample, capped to avoid a large jump after a pause.
    dt: f32,
}

#[derive(Resource)]
struct MotionReceiver(Mutex<Receiver<MotionSample>>);

/// The Windows 3Dconnexion driver can also emit forward/backward SpaceMouse translation as
/// ordinary wheel input. Suppress that legacy event briefly after raw HID translation so zoom is
/// applied only by the smooth 6-DoF input path.
#[derive(Resource, Clone, Default)]
pub(crate) struct LegacyWheelGuard(std::sync::Arc<Mutex<Option<Instant>>>);

impl LegacyWheelGuard {
    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn mark_space_mouse_translation(&self) {
        if let Ok(mut last_motion) = self.0.lock() {
            *last_motion = Some(Instant::now());
        }
    }

    pub(crate) fn suppress_legacy_wheel(&self) -> bool {
        self.0
            .lock()
            .ok()
            .and_then(|last_motion| *last_motion)
            .is_some_and(|last_motion| last_motion.elapsed() < Duration::from_millis(300))
    }
}

/// Sends the device's samples to the app, and wakes it: it sleeps while idle (#298), and a
/// sample would otherwise wait for its next frame. Unread where there is no backend (macOS).
#[derive(Clone)]
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
struct SampleSender {
    tx: Sender<MotionSample>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
impl SampleSender {
    fn send(&self, sample: MotionSample) -> Result<(), SendError<MotionSample>> {
        self.tx.send(sample)?;
        if let Some(wake) = &self.wake {
            wake();
        }
        Ok(())
    }
}

pub struct SpaceMousePlugin;

impl Plugin for SpaceMousePlugin {
    fn build(&self, app: &mut App) {
        let (tx, receiver) = mpsc::channel();
        // The window's event loop, to wake it from the device's thread (none without a window).
        let wake = app
            .world()
            .get_resource::<bevy::winit::EventLoopProxyWrapper>()
            .map(|proxy| {
                // (A mutex: the proxy is Send but not Sync on every platform.)
                let proxy = Mutex::new((**proxy).clone());
                Arc::new(move || {
                    if let Ok(proxy) = proxy.lock() {
                        let _ = proxy.send_event(bevy::winit::WinitUserEvent::WakeUp);
                    }
                }) as Arc<dyn Fn() + Send + Sync>
            });
        let sender = SampleSender { tx, wake };
        let wheel_guard = LegacyWheelGuard::default();
        start_backend(sender, wheel_guard.clone());
        app.insert_resource(MotionReceiver(Mutex::new(receiver)))
            .insert_resource(wheel_guard)
            .add_systems(Update, apply_motion);
    }
}

/// Starts reading the device on a thread of its own.
#[cfg_attr(not(target_os = "windows"), allow(unused_variables))]
fn start_backend(sender: SampleSender, wheel_guard: LegacyWheelGuard) {
    #[cfg(target_os = "windows")]
    windows_backend::start(sender, wheel_guard);
    #[cfg(target_os = "linux")]
    linux_backend::start(sender);
}

/// Moves the view by what the device sent since the last frame. As with 3Dconnexion's own
/// driver, that is wherever the pointer is and whatever field has focus (the device neither
/// clicks nor types), as long as the window has focus.
fn apply_motion(
    input: Res<MotionReceiver>,
    prefs: Res<crate::preferences_ui::LocalPreferences>,
    state: Res<State<AppState>>,
    mut view: ResMut<ViewportView>,
    kind: Res<ActiveKind>,
    eda2d: Res<Eda2d>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    // Drained on every screen, so motion from outside a document doesn't queue up for it.
    let sample = input
        .0
        .lock()
        .ok()
        .and_then(|receiver| coalesce_recent_samples(receiver.try_iter()));
    let Some(sample) = sample else {
        return;
    };

    let viewport_active = *state.get() == AppState::Document
        && matches!(*kind, ActiveKind::PartStudio | ActiveKind::Assembly)
        && !eda2d.flat()
        && windows.iter().any(|window| window.focused);
    if viewport_active {
        apply_sample(&mut view, sample, Settings::of(&prefs.0));
    }
}

/// Coalesce a short recent input window instead of replaying every queued HID report after a
/// render stall. That keeps device motion responsive without turning a temporary frame drop into
/// a visible camera jump.
fn coalesce_recent_samples(
    samples: impl IntoIterator<Item = MotionSample>,
) -> Option<MotionSample> {
    let mut recent = VecDeque::with_capacity(MAX_QUEUED_SAMPLES);
    for sample in samples {
        if recent.len() == MAX_QUEUED_SAMPLES {
            recent.pop_front();
        }
        recent.push_back(sample);
    }

    let mut weighted_axes = [0.0; 6];
    let mut total_dt = 0.0;
    let mut remaining = MAX_INPUT_WINDOW;
    for sample in recent.iter().rev() {
        if remaining <= 0.0 {
            break;
        }
        let dt = sample.dt.clamp(0.0, MAX_INPUT_WINDOW);
        let used_dt = dt.min(remaining);
        if used_dt == 0.0 {
            continue;
        }
        for (weighted, axis) in weighted_axes.iter_mut().zip(sample.axes) {
            *weighted += axis * used_dt;
        }
        total_dt += used_dt;
        remaining -= used_dt;
    }
    if total_dt == 0.0 {
        return None;
    }

    Some(MotionSample {
        axes: weighted_axes.map(|axis| axis / total_dt),
        dt: total_dt,
    })
}

/// The device's settings (Preferences › Navigation › SpaceMouse, issue #314).
#[derive(Debug, Clone, Copy)]
struct Settings {
    zoom: SpaceMouseZoom,
    /// Pan, zoom and turn alike, 1 being the default speed.
    speed: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings::of(&Preferences::default())
    }
}

impl Settings {
    fn of(p: &Preferences) -> Self {
        Settings {
            zoom: p.space_mouse_zoom,
            speed: p.space_mouse_speed_factor(),
        }
    }

    /// The vertical pan and the zoom from the cap's forward/backward (`ty`, positive toward
    /// you) and up/down (`tz`, positive down) translations: zooming in by pushing down, or by
    /// pulling toward you (the cap holds the part, which comes closer); the other axis pans, the
    /// view following the cap as in object mode.
    fn pan_y_and_zoom(self, ty: f32, tz: f32) -> (f32, f32) {
        match self.zoom {
            SpaceMouseZoom::UpDown => (ty, tz),
            SpaceMouseZoom::ForwardBackward => (tz, ty),
        }
    }
}

fn apply_sample(view: &mut ViewportView, sample: MotionSample, settings: Settings) {
    if sample.axes.iter().all(|axis| axis.abs() < 0.0001) {
        return;
    }
    // The speed scales the time a sample moves for, so every motion follows it alike.
    let dt = sample.dt.clamp(0.0, 0.05) * settings.speed;
    if dt <= 0.0 {
        return;
    }
    let [tx, ty, tz, rx, ry, rz] = sample.axes;
    view.animation = None;

    // Horizontal translation follows screen right. The device's forward/backward translation
    // axis is inverted to match object-mode movement on screen. The zoom axis (up/down, or
    // forward/backward, as preferred) zooms about the view centre, keeping the pivot from the
    // current view intact.
    let (pan_y, zoom) = settings.pan_y_and_zoom(ty, tz);
    view.view.pan(Vec2::new(
        tx * PAN_PIXELS_PER_SECOND * dt,
        pan_y * PAN_PIXELS_PER_SECOND * dt,
    ));
    if zoom.abs() > 0.0001 {
        let factor = (zoom * ZOOM_PER_SECOND * dt).exp();
        view.view.zoom_at(factor, Vec2::ZERO);
    }

    let rotation = ROTATION_DEGREES_PER_SECOND.to_radians() * dt;
    // Map the rotation controls to the displayed frame so their effect does not change when the
    // model's world axes point in a different direction on screen. Read the frame once per sample
    // so simultaneous axis input does not drift as each rotation is applied.
    let screen_right = view.view.right();
    let screen_up = view.view.up();
    let screen_depth = view.view.back();
    let pivot = view.pivot;
    // Keeping the camera up (issue #97): no roll, and the turn about the vertical, not the
    // screen's up.
    let keep_up = view.keep_up;
    let turn = |state: &mut ViewState| {
        state.rotate_model_about(screen_right, rx * rotation);
        if keep_up {
            state.rotate_model_about(Vec3::Z, -rz * rotation);
            state.roll = 0.0;
        } else {
            state.rotate_model_about(screen_depth, ry * rotation);
            state.rotate_model_about(screen_up, -rz * rotation);
        }
    };
    if let Some(pivot) = pivot {
        view.view.orbit_about(pivot, turn);
    } else {
        turn(&mut view.view);
    }
}

/// One axis from device counts to -1..=1.
#[cfg(any(target_os = "windows", target_os = "linux", test))]
fn normalize(count: i32) -> f32 {
    if count.abs() < DEAD_ZONE {
        return 0.0;
    }
    (count as f32 / FULL_DEFLECTION).clamp(-1.0, 1.0)
}

/// Reads a HID motion report into `axes`, returning whether it was one. Report 1 carries the
/// translation and report 2 the rotation, except on newer devices, which send no report 2 and
/// put the rotation in report 1 after the translation. Windows pads every report to the
/// device's longest, so report 1's tail is taken for the rotation only until a report 2 shows
/// that the device sends them apart (`split`).
#[cfg(any(target_os = "windows", test))]
fn read_report(report: &[u8], axes: &mut [f32; 6], split: &mut bool) -> bool {
    let (first, count) = match report.first() {
        Some(1) if report.len() >= 13 && !*split => (0, 6),
        Some(1) if report.len() >= 7 => (0, 3),
        Some(2) if report.len() >= 7 => {
            *split = true;
            (3, 3)
        }
        _ => return false,
    };
    for (i, axis) in axes[first..first + count].iter_mut().enumerate() {
        let at = 1 + 2 * i;
        *axis = normalize(i16::from_le_bytes([report[at], report[at + 1]]).into());
    }
    true
}

/// spacenavd swaps Y and Z of 3Dconnexion devices and negates them (its `DF_SWAPYZ |
/// DF_INVYZ`, translation and rotation alike): this turns its axes back into the device's own,
/// as the Windows backend reads them.
#[cfg(any(target_os = "linux", test))]
fn from_spacenavd([x, y, z, rx, ry, rz]: [i32; 6]) -> [f32; 6] {
    [x, -z, -y, rx, -rz, -ry].map(normalize)
}

#[cfg(target_os = "windows")]
mod windows_backend {
    use super::*;
    use hidapi::{DeviceInfo, HidApi, HidDevice};
    use std::thread;

    /// Logitech's vendor id, which 3Dconnexion's older devices carry.
    const LOGITECH: u16 = 0x046d;
    /// 3Dconnexion's own vendor id, on its newer devices.
    const THREE_DCONNEXION: u16 = 0x256f;
    /// The 6-DoF 3Dconnexion devices under Logitech's id (spacenavd's list).
    const LOGITECH_DEVICES: [u16; 9] = [
        0xc605, // CadMan
        0xc621, // SpaceBall 5000
        0xc623, // SpaceTraveler
        0xc625, // SpacePilot
        0xc626, // SpaceNavigator
        0xc627, // SpaceExplorer
        0xc628, // SpaceNavigator for Notebooks
        0xc629, // SpacePilot Pro
        0xc62b, // SpaceMouse Pro
    ];

    pub(super) fn start(sender: SampleSender, wheel_guard: LegacyWheelGuard) {
        let _ = thread::Builder::new()
            .name("cadrs-spacemouse-hid".into())
            .spawn(move || run(sender, wheel_guard));
    }

    fn is_space_mouse(device: &DeviceInfo) -> bool {
        match device.vendor_id() {
            LOGITECH => LOGITECH_DEVICES.contains(&device.product_id()),
            // A wireless receiver also lists the mouse paired with it: only its multi-axis
            // controller (Generic Desktop page, usage 8).
            THREE_DCONNEXION => device.usage_page() == 0x01 && device.usage() == 0x08,
            _ => false,
        }
    }

    fn run(sender: SampleSender, wheel_guard: LegacyWheelGuard) {
        loop {
            let Ok(api) = HidApi::new() else {
                thread::sleep(Duration::from_secs(2));
                continue;
            };
            let device = api
                .device_list()
                .find(|device| is_space_mouse(device))
                .and_then(|device| device.open_device(&api).ok());
            let Some(device) = device else {
                thread::sleep(Duration::from_millis(750));
                continue;
            };
            bevy::log::info!("SpaceMouse HID input connected");
            if read_device(&device, &sender, &wheel_guard).is_err() {
                return;
            }
            bevy::log::debug!("SpaceMouse HID input disconnected");
            thread::sleep(Duration::from_millis(250));
        }
    }

    /// Forwards the device's motion until it goes away; an error when the app has quit.
    fn read_device(
        device: &HidDevice,
        sender: &SampleSender,
        wheel_guard: &LegacyWheelGuard,
    ) -> Result<(), mpsc::SendError<MotionSample>> {
        let mut sample = MotionSample::default();
        let mut split = false;
        let mut last_report = Instant::now();
        let mut report = [0_u8; 64];
        loop {
            let count = match device.read_timeout(&mut report, 20) {
                Ok(count) => count,
                Err(error) => {
                    bevy::log::debug!(%error, "SpaceMouse HID read failed");
                    return Ok(());
                }
            };
            if !read_report(&report[..count], &mut sample.axes, &mut split) {
                continue;
            }
            let now = Instant::now();
            sample.dt = now
                .duration_since(last_report)
                .as_secs_f32()
                .min(MAX_INPUT_WINDOW);
            last_report = now;
            if sample.axes[1] != 0.0 || sample.axes[2] != 0.0 {
                wheel_guard.mark_space_mouse_translation();
            }
            sender.send(sample)?;
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_backend {
    //! The spacenavd daemon's protocol (FreeSpacenav, as libspnav speaks it), over its Unix
    //! socket: frames of eight native-endian `i32`s, the first the event's type. A motion's are
    //! the six axes and the time since the last one (ms); buttons and the rest are skipped.

    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::thread;

    /// A response to a request carries this tag in its first word (events don't).
    const REQ_TAG: i32 = 0x7faa_0000;
    /// The request for a protocol version (ORed with the version), sent alone.
    const CHANGE_PROTO: i32 = 0x5500;
    /// The protocol asked for: v1 (v0 daemons ignore the request, below).
    const PROTO: i32 = 1;
    const MOTION: i32 = 0;

    pub(super) fn start(sender: SampleSender) {
        let _ = thread::Builder::new()
            .name("cadrs-spacemouse-spnav".into())
            .spawn(move || run(sender));
    }

    fn run(sender: SampleSender) {
        loop {
            let Some(mut stream) = connect() else {
                thread::sleep(Duration::from_secs(2));
                continue;
            };
            bevy::log::info!("Connected to the spacenav daemon");
            let mut frame = [0u8; 32];
            loop {
                if let Err(error) = stream.read_exact(&mut frame) {
                    bevy::log::debug!(%error, "spacenav connection ended");
                    break;
                }
                let Some(sample) = motion(&frame) else {
                    continue;
                };
                if sender.send(sample).is_err() {
                    return;
                }
            }
            thread::sleep(Duration::from_millis(500));
        }
    }

    /// The daemon's socket: `SPNAV_SOCKET`, else `socket = …` in `/etc/spnavrc`, else
    /// spacenavd's default.
    fn socket() -> PathBuf {
        if let Some(path) = std::env::var_os("SPNAV_SOCKET") {
            return path.into();
        }
        std::fs::read_to_string("/etc/spnavrc")
            .ok()
            .and_then(|rc| {
                rc.lines().find_map(|line| {
                    let (key, value) = line.trim_start().split_once('=')?;
                    let value = value.trim();
                    (!key.starts_with('#') && key.trim() == "socket" && !value.is_empty())
                        .then(|| value.into())
                })
            })
            .unwrap_or_else(|| "/var/run/spnav.sock".into())
    }

    /// Connects and asks for protocol v1, as libspnav does. A v0 daemon doesn't answer (within
    /// 300 ms) and took the request's four bytes for a sensitivity: those are set back to 1.0.
    /// Both send motions in the same frames.
    fn connect() -> Option<UnixStream> {
        let mut stream = UnixStream::connect(socket()).ok()?;
        stream
            .write_all(&(REQ_TAG | CHANGE_PROTO | PROTO).to_ne_bytes())
            .ok()?;
        stream
            .set_read_timeout(Some(Duration::from_millis(300)))
            .ok()?;
        let mut answer = [0u8; 32];
        let answered = stream.read_exact(&mut answer).is_ok() && word(&answer, 0) & REQ_TAG != 0;
        if !answered {
            stream.write_all(&1.0f32.to_ne_bytes()).ok()?;
        }
        stream.set_read_timeout(None).ok()?;
        Some(stream)
    }

    fn word(frame: &[u8; 32], i: usize) -> i32 {
        i32::from_ne_bytes(frame[4 * i..4 * i + 4].try_into().unwrap())
    }

    /// A motion frame's sample; none for any other frame.
    pub(super) fn motion(frame: &[u8; 32]) -> Option<MotionSample> {
        if word(frame, 0) != MOTION {
            return None;
        }
        let axes = [1, 2, 3, 4, 5, 6].map(|i| word(frame, i));
        Some(MotionSample {
            axes: from_spacenavd(axes),
            dt: (word(frame, 7) as u32 as f32 / 1000.0).clamp(0.0, MAX_INPUT_WINDOW),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn a_spacenavd_motion_frame_is_read_as_the_device_reads_it() {
        // x y z rx ry rz as spacenavd sends them (Y and Z swapped and negated), and 16 ms.
        let words = [0, 350, 0, -350, 0, 0, 0, 16];
        let mut frame = [0u8; 32];
        for (i, w) in words.iter().enumerate() {
            frame[4 * i..4 * i + 4].copy_from_slice(&i32::to_ne_bytes(*w));
        }
        let sample = linux_backend::motion(&frame).unwrap();
        assert_eq!(sample.axes, from_spacenavd([350, 0, -350, 0, 0, 0]));
        assert_eq!(sample.axes[0], 1.0);
        assert_eq!(sample.axes[1], 1.0);
        assert!((sample.dt - 0.016).abs() < 1e-6);
        // A button press (type 1) is no motion.
        frame[..4].copy_from_slice(&1i32.to_ne_bytes());
        assert!(linux_backend::motion(&frame).is_none());
    }

    #[test]
    fn zero_input_does_not_move_the_camera() {
        let mut view = ViewportView::default();
        let before = view.view;
        apply_sample(&mut view, MotionSample::default(), Settings::default());
        assert_eq!(view.view, before);
    }

    #[test]
    fn translation_and_rotation_move_the_camera() {
        let mut view = ViewportView::default();
        apply_sample(
            &mut view,
            MotionSample {
                axes: [1.0, 0.5, 0.5, 0.5, 0.5, 0.5],
                dt: 1.0 / 60.0,
            },
            Settings::default(),
        );
        assert_ne!(view.view.focus, Vec3::ZERO);
        assert_ne!(view.view.scale, ViewState::default().scale);
        assert_ne!(view.view.rotation(), ViewState::default().rotation());
    }

    #[test]
    fn forward_translation_matches_object_mode_and_positive_depth_zooms_in() {
        let mut view = ViewportView::default();
        let dt = 0.02;
        let mut expected = view.view;
        expected.pan(Vec2::new(0.0, PAN_PIXELS_PER_SECOND * dt));
        let initial_scale = view.view.scale;

        apply_sample(
            &mut view,
            MotionSample {
                axes: [0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
                dt,
            },
            Settings::default(),
        );

        assert_eq!(view.view.focus, expected.focus);
        assert!(view.view.scale < initial_scale);
    }

    /// Zooming by forward/backward (issue #314): pushing the cap away zooms in, and pulling it
    /// toward you zooms out; up/down then pans up and down as forward/backward did.
    #[test]
    fn forward_backward_zoom_swaps_the_two_axes() {
        let settings = Settings {
            zoom: SpaceMouseZoom::ForwardBackward,
            speed: 1.0,
        };
        let dt = 0.02;
        let sample = |axes| MotionSample { axes, dt };
        // Toward you (y positive): the part comes closer, in, and no pan.
        let mut view = ViewportView::default();
        let (scale, focus) = (view.view.scale, view.view.focus);
        apply_sample(&mut view, sample([0.0, 1.0, 0.0, 0.0, 0.0, 0.0]), settings);
        assert!(view.view.scale < scale);
        assert_eq!(view.view.focus, focus);
        // Away from you: out.
        let mut view = ViewportView::default();
        apply_sample(&mut view, sample([0.0, -1.0, 0.0, 0.0, 0.0, 0.0]), settings);
        assert!(view.view.scale > scale);
        // Pushing down pans as pulling toward you does by default, and doesn't zoom.
        let mut view = ViewportView::default();
        let mut expected = view.view;
        expected.pan(Vec2::new(0.0, PAN_PIXELS_PER_SECOND * dt));
        apply_sample(&mut view, sample([0.0, 0.0, 1.0, 0.0, 0.0, 0.0]), settings);
        assert_eq!(view.view.focus, expected.focus);
        assert_eq!(view.view.scale, scale);
    }

    /// The speed scales pan, zoom and turn alike: twice the speed moves as twice the time does.
    #[test]
    fn speed_scales_every_motion() {
        let axes = [0.4, 0.3, 0.2, 0.3, 0.2, 0.1];
        let mut fast = ViewportView::default();
        apply_sample(
            &mut fast,
            MotionSample { axes, dt: 0.01 },
            Settings {
                zoom: SpaceMouseZoom::UpDown,
                speed: 2.0,
            },
        );
        let mut long = ViewportView::default();
        apply_sample(
            &mut long,
            MotionSample { axes, dt: 0.02 },
            Settings::default(),
        );
        assert_eq!(fast.view, long.view);
    }

    /// The defaults are today's mapping and speed.
    #[test]
    fn the_default_settings_keep_the_old_mapping() {
        let s = Settings::default();
        assert_eq!(s.zoom, SpaceMouseZoom::UpDown);
        assert_eq!(s.speed, 1.0);
        assert_eq!(s.pan_y_and_zoom(0.3, 0.7), (0.3, 0.7));
    }

    #[test]
    fn orbit_about_pivot_keeps_the_pivot_stationary() {
        let mut view = ViewportView::default();
        let pivot = Vec3::new(20.0, 10.0, 5.0);
        let screen_before = view.view.project(pivot);
        view.pivot = Some(pivot);
        apply_sample(
            &mut view,
            MotionSample {
                axes: [0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
                dt: 1.0 / 30.0,
            },
            Settings::default(),
        );
        let screen_after = view.view.project(pivot);
        assert!(screen_before.distance(screen_after) < 1e-4);
    }

    #[test]
    fn rotation_axes_follow_the_displayed_view_frame() {
        for (axes, axis_index, camera_direction) in [
            ([0.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0, -1.0),
            ([0.0, 0.0, 0.0, 0.0, 1.0, 0.0], 1, -1.0),
            ([0.0, 0.0, 0.0, 0.0, 0.0, 1.0], 2, 1.0),
        ] {
            let mut view = ViewportView::default();
            view.view.azimuth = 53.0;
            view.view.elevation = 41.0;
            view.view.roll = 17.0;
            let before = view.view.rotation();
            let screen_axes = [view.view.right(), view.view.back(), view.view.up()];
            let radians = ROTATION_DEGREES_PER_SECOND.to_radians() / 30.0;

            apply_sample(
                &mut view,
                MotionSample {
                    axes,
                    dt: 1.0 / 30.0,
                },
                Settings::default(),
            );

            let expected =
                Quat::from_axis_angle(screen_axes[axis_index], camera_direction * radians) * before;
            // Compares the camera axes: `angle_between` can't resolve angles this small in f32.
            let after = view.view.rotation();
            for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                assert!((after * axis).distance(expected * axis) < 1e-4);
            }
        }
    }

    #[test]
    fn legacy_wheel_is_suppressed_after_space_mouse_translation() {
        let guard = LegacyWheelGuard::default();
        assert!(!guard.suppress_legacy_wheel());
        guard.mark_space_mouse_translation();
        assert!(guard.suppress_legacy_wheel());
    }

    #[test]
    fn coalesces_only_the_recent_input_window() {
        let sample = |axis, dt| MotionSample {
            axes: [axis, 0.0, 0.0, 0.0, 0.0, 0.0],
            dt,
        };
        let coalesced =
            coalesce_recent_samples([sample(1.0, 0.05), sample(-1.0, 0.025), sample(0.0, 0.025)])
                .unwrap();

        assert!((coalesced.dt - MAX_INPUT_WINDOW).abs() < 1e-6);
        assert!((coalesced.axes[0] + 0.5).abs() < 1e-6);
    }

    #[test]
    fn normalizes_counts_with_a_dead_zone() {
        assert_eq!(normalize(350), 1.0);
        assert_eq!(normalize(-175), -0.5);
        assert_eq!(normalize(700), 1.0);
        assert_eq!(normalize(1), 0.0);
        assert_eq!(normalize(-1), 0.0);
        assert_eq!(normalize(2), 2.0 / 350.0);
    }

    /// A report with `id` and the given axis counts, little-endian, padded to `len` bytes.
    fn report(id: u8, counts: &[i16], len: usize) -> Vec<u8> {
        let mut bytes = vec![id];
        bytes.extend(counts.iter().flat_map(|count| count.to_le_bytes()));
        bytes.resize(len, 0);
        bytes
    }

    #[test]
    fn reads_translation_and_rotation_reports() {
        let mut axes = [0.0; 6];
        let mut split = false;
        assert!(read_report(
            &report(1, &[350, -350, 0], 7),
            &mut axes,
            &mut split
        ));
        assert!(read_report(
            &report(2, &[175, 0, -175], 7),
            &mut axes,
            &mut split
        ));
        assert_eq!(axes, [1.0, -1.0, 0.0, 0.5, 0.0, -0.5]);
    }

    #[test]
    fn reads_all_six_axes_from_one_report() {
        let mut axes = [0.0; 6];
        let mut split = false;
        let combined = report(1, &[350, 0, -175, 0, 175, -350], 13);
        assert!(read_report(&combined, &mut axes, &mut split));
        assert_eq!(axes, [1.0, 0.0, -0.5, 0.0, 0.5, -1.0]);
    }

    #[test]
    fn padding_after_the_translation_does_not_clear_the_rotation() {
        let mut axes = [0.0; 6];
        let mut split = false;
        assert!(read_report(
            &report(2, &[175, 0, 0], 13),
            &mut axes,
            &mut split
        ));
        assert!(read_report(
            &report(1, &[350, 0, 0], 13),
            &mut axes,
            &mut split
        ));
        assert_eq!(axes, [1.0, 0.0, 0.0, 0.5, 0.0, 0.0]);
    }

    #[test]
    fn ignores_unknown_or_short_reports() {
        let mut axes = [0.0; 6];
        let mut split = false;
        assert!(!read_report(&[1, 0, 0], &mut axes, &mut split));
        assert!(!read_report(
            &report(3, &[350, 350, 350], 7),
            &mut axes,
            &mut split
        ));
        assert!(!read_report(&[], &mut axes, &mut split));
        assert_eq!(axes, [0.0; 6]);
    }

    #[test]
    fn undoes_spacenavds_axis_swap() {
        let device = [10, 20, 30, 40, 50, 60];
        // spacenavd's `read_device`: swap Y and Z, then negate the new Y and Z.
        let swapped = [0, 2, 1, 3, 5, 4].map(|i| device[i]);
        let daemon: [i32; 6] =
            std::array::from_fn(|i| if i % 3 == 0 { swapped[i] } else { -swapped[i] });
        assert_eq!(from_spacenavd(daemon), device.map(normalize));
    }
}
