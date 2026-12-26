//! Pen input on Windows: pressure, tilt, rotation and the eraser end.
//!
//! winit reports a pen as touch events, whose id is the system's pointer id. This asks the system about that
//! pointer through WinRT's `PointerPoint`, which, unlike the Win32 calls behind winit's own `Touch::force`,
//! needs no `unsafe` here, tells a pen from a finger, and has a reading for each of the movements that were
//! merged into one message: winit sends an event for each of those, all with the pressure of the last.
use ::windows::{
    Devices::Input::PointerDeviceType,
    UI::Input::{PointerPoint, PointerPointProperties},
    core::Result,
};
use winit::{
    event::{Force, Touch, TouchPhase},
    window::Window,
};

use crate::pointer::{PointerKind, PointerSample};

pub(crate) struct PenInput {
    /// The time of the latest reading that was handed out, in microseconds.
    last: u64,
}

impl PenInput {
    /// Pens always report every movement. A mouse does not, whatever `_raw_mouse_samples` says.
    pub fn install(_window: &Window, _raw_mouse_samples: bool) -> PenInput {
        PenInput { last: 0 }
    }

    /// Nothing for the events of a real mouse; a pen comes through [`PenInput::touch`].
    pub fn take(&mut self, _pos: (f32, f32)) -> (Vec<PointerSample>, Option<PointerSample>) {
        (Vec::new(), None)
    }

    /// The reading that belongs to `touch`, which is at `pos`; `None` for a finger. Call it while the event is
    /// being handled: the system only remembers the message it is delivering.
    pub fn touch(&mut self, touch: &Touch, pos: (f32, f32)) -> Option<PointerSample> {
        let raw = match read(touch.id as u32, self.last) {
            Ok(Some(raw)) => {
                self.last = raw.time;
                raw
            }
            Ok(None) => return None,
            // The system does not say what this is. The pressure, if winit has one, is better than nothing, even
            // though some touch screens report one for a finger too.
            Err(_) => match touch.force {
                Some(Force::Normalized(pressure)) => Raw {
                    pressure: pressure as f32,
                    contact: true,
                    ..Raw::default()
                },
                _ => return None,
            },
        };
        Some(build(raw, pos, touch.phase))
    }
}

/// What the system says about one pen reading, in its own units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Raw {
    /// 0 to 1, but 0.5 from a pen that has none, even while it hovers.
    pressure: f32,
    /// Whether the pen touches the surface.
    contact: bool,
    /// Degrees from upright, -90 to 90 on each axis.
    tilt: Option<(f32, f32)>,
    /// Degrees, clockwise.
    twist: Option<f32>,
    eraser: bool,
    /// Microseconds.
    time: u64,
}

/// The reading of the pointer `id` that follows the one at `last`; `None` if it is not a pen.
fn read(id: u32, last: u64) -> Result<Option<Raw>> {
    let current = PointerPoint::GetCurrentPoint(id)?;
    if current.PointerDevice()?.PointerDeviceType()? != PointerDeviceType::Pen {
        return Ok(None);
    }
    let mut points = Vec::new();
    for point in PointerPoint::GetIntermediatePoints(id)? {
        points.push((point.Timestamp()?, point));
    }
    let times: Vec<u64> = points.iter().map(|(time, _)| *time).collect();
    let (time, point) = match next(&times, last) {
        Some(i) => points.swap_remove(i),
        None => (current.Timestamp()?, current),
    };
    let contact = point.IsInContact()?;
    raw(&point.Properties()?, contact, time).map(Some)
}

/// Which of the readings taken at `times` comes next after the one at `last`: the oldest newer one. When all
/// were handed out already, the newest.
fn next(times: &[u64], last: u64) -> Option<usize> {
    let all = || times.iter().enumerate();
    all()
        .filter(|(_, time)| **time > last)
        .min_by_key(|(_, time)| **time)
        .or_else(|| all().max_by_key(|(_, time)| **time))
        .map(|(i, _)| i)
}

/// The HID usage page of digitizers, and the usages on it for what not every pen has.
const DIGITIZER: u32 = 0x0d;
const X_TILT: u32 = 0x3d;
const Y_TILT: u32 = 0x3e;
const TWIST: u32 = 0x41;

fn raw(properties: &PointerPointProperties, contact: bool, time: u64) -> Result<Raw> {
    let has = |usage| properties.HasUsage(DIGITIZER, usage).unwrap_or(true);
    Ok(Raw {
        pressure: properties.Pressure()?,
        contact,
        tilt: known((properties.XTilt()?, properties.YTilt()?), || {
            has(X_TILT) || has(Y_TILT)
        }),
        twist: known(properties.Twist()?, || has(TWIST)),
        // Inverted: the eraser end is near the surface but does not touch it yet.
        eraser: properties.IsEraser()? || properties.IsInverted()?,
        time,
    })
}

/// `value`, unless it is the zero the system gives for what the device does not report. Anything else was
/// reported, whatever `reports` says.
fn known<T: Default + PartialEq>(value: T, reports: impl FnOnce() -> bool) -> Option<T> {
    (value != T::default() || reports()).then_some(value)
}

/// Turns a reading into a sample at `pos`, with pressure 0 unless the pen touches the surface.
fn build(raw: Raw, pos: (f32, f32), phase: TouchPhase) -> PointerSample {
    let lifted = matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled);
    PointerSample {
        pos,
        pressure: if raw.contact && !lifted {
            raw.pressure.clamp(0., 1.)
        } else {
            0.
        },
        tilt: raw.tilt.map(tilt),
        rotation: raw.twist,
        kind: if raw.eraser {
            PointerKind::Eraser
        } else {
            PointerKind::Pen
        },
        time: raw.time as f64 / 1e6,
    }
}

/// The system's tilt in degrees as [`PointerSample::tilt`]. Both count a lean to the right and one towards the
/// user as positive (see `POINTER_PEN_INFO`), so no sign changes; this is the only place that decides it.
fn tilt((x, y): (f32, f32)) -> (f32, f32) {
    let unit = |degrees: f32| {
        if degrees.is_nan() {
            0.
        } else {
            (degrees / 90.).clamp(-1., 1.)
        }
    };
    (unit(x), unit(y))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEN: Raw = Raw {
        pressure: 0.5,
        contact: true,
        tilt: Some((45., -90.)),
        twist: Some(180.),
        eraser: false,
        time: 1_500_000,
    };

    #[test]
    fn a_reading_becomes_a_pen_sample_in_gyeols_units() {
        assert_eq!(
            build(PEN, (3., 4.), TouchPhase::Moved),
            PointerSample {
                pos: (3., 4.),
                pressure: 0.5,
                tilt: Some((0.5, -1.)),
                rotation: Some(180.),
                kind: PointerKind::Pen,
                time: 1.5,
            }
        );
        let eraser = Raw {
            eraser: true,
            ..PEN
        };
        assert_eq!(
            build(eraser, (3., 4.), TouchPhase::Started).kind,
            PointerKind::Eraser
        );
    }

    #[test]
    fn a_hovering_or_lifted_pen_has_no_pressure() {
        let hovering = Raw {
            contact: false,
            ..PEN
        };
        assert_eq!(build(hovering, (3., 4.), TouchPhase::Moved).pressure, 0.);
        assert_eq!(build(PEN, (3., 4.), TouchPhase::Ended).pressure, 0.);
        assert_eq!(build(PEN, (3., 4.), TouchPhase::Cancelled).pressure, 0.);
    }

    #[test]
    fn tilt_is_positive_to_the_right_and_towards_the_user_and_stays_in_range() {
        assert_eq!(tilt((90., 90.)), (1., 1.));
        assert_eq!(tilt((-200., f32::NAN)), (-1., 0.));
    }

    #[test]
    fn a_zero_the_device_does_not_report_is_unknown() {
        assert_eq!(known((0., 0.), || false), None);
        assert_eq!(known((0., 0.), || true), Some((0., 0.)), "upright");
        assert_eq!(known((0., 9.), || false), Some((0., 9.)));
    }

    #[test]
    fn merged_movements_are_handed_out_oldest_first_in_whatever_order_they_come() {
        let times = [30, 20, 10];
        assert_eq!(next(&times, 0), Some(2));
        assert_eq!(next(&times, 10), Some(1));
        assert_eq!(next(&times, 20), Some(0));
        assert_eq!(next(&times, 30), Some(0), "the newest once all are used");
        assert_eq!(next(&[], 0), None);
    }

    #[test]
    fn a_pointer_the_system_does_not_know_falls_back_to_winits_pressure() {
        let touch = |force| Touch {
            device_id: winit::event::DeviceId::dummy(),
            phase: TouchPhase::Moved,
            location: (0., 0.).into(),
            force,
            id: 0,
        };
        let mut pen = PenInput { last: 0 };
        let sample = pen.touch(&touch(Some(Force::Normalized(0.25))), (1., 2.));
        assert_eq!(sample, Some(PointerSample::pen((1., 2.), 0.25)));
        assert_eq!(pen.touch(&touch(None), (1., 2.)), None);
    }
}
