//! Pointer input beyond the mouse: pen pressure, tilt, and the eraser end of a stylus.
//!
//! The app sees one platform-independent API: [`PointerKind`] and [`PointerSample`], delivered through
//! [`MouseEvent`](crate::MouseEvent) (`pointer`, `pressure`, `tilt`) and [`Cx::pointer_samples`](crate::Cx::pointer_samples)
//! (every sample since the previous event, for smooth strokes). Each platform fills them in from its
//! own event source; winit's events carry at most a pressure on desktop, so this is gyeol's own path.
//!
//! | Platform | Pen data |
//! |---|---|
//! | macOS | implemented (NSEvent tablet data via an event monitor) |
//! | Windows | implemented (WinRT `PointerPoint`); a finger acts as a mouse |
//! | Linux, others | **not implemented**: always [`PointerKind::Mouse`], pressure 1 while pressed |
//!
//! A platform that cannot supply a pen behaves exactly like before: a mouse.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use winit::event::TouchPhase;

/// What is pointing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerKind {
    /// A mouse, trackpad, or anything that has no pressure: pressure is 1 while a button is down.
    #[default]
    Mouse,
    /// The tip of a stylus.
    Pen,
    /// The eraser end of a stylus.
    Eraser,
}

/// One reading of the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerSample {
    /// Position in logical pixels from the window's top-left corner.
    pub pos: (f32, f32),
    /// 0 to 1. A mouse reports 1 while a button is down and 0 otherwise; a pen reports its pressure
    /// (0 while hovering).
    pub pressure: f32,
    /// How far the pen leans, each axis from -1 to 1 (x: towards the right, y: towards the bottom);
    /// `None` when the device cannot tell.
    pub tilt: Option<(f32, f32)>,
    /// Barrel rotation in degrees, if the device reports it.
    pub rotation: Option<f32>,
    pub kind: PointerKind,
    /// Seconds on the system's event clock; only differences are meaningful.
    pub time: f64,
}

impl PointerSample {
    /// A mouse reading: pressure 1 while `pressed`.
    pub fn mouse(pos: (f32, f32), pressed: bool) -> PointerSample {
        PointerSample {
            pos,
            pressure: if pressed { 1. } else { 0. },
            tilt: None,
            rotation: None,
            kind: PointerKind::Mouse,
            time: 0.,
        }
    }

    /// A pen reading with `pressure` (clamped to 0..=1).
    pub fn pen(pos: (f32, f32), pressure: f32) -> PointerSample {
        PointerSample {
            pos,
            pressure: pressure.clamp(0., 1.),
            tilt: None,
            rotation: None,
            kind: PointerKind::Pen,
            time: 0.,
        }
    }

    pub fn with_pressure(mut self, pressure: f32) -> Self {
        self.pressure = pressure.clamp(0., 1.);
        self
    }

    pub fn eraser(mut self) -> Self {
        self.kind = PointerKind::Eraser;
        self
    }

    pub fn tilt(mut self, x: f32, y: f32) -> Self {
        self.tilt = Some((x.clamp(-1., 1.), y.clamp(-1., 1.)));
        self
    }

    pub fn at_time(mut self, time: f64) -> Self {
        self.time = time;
        self
    }
}

/// Most samples kept while waiting for the matching window event.
const QUEUE_CAP: usize = 512;
/// Positions closer than this (logical pixels) count as the same point.
const SAME_POINT: f32 = 0.51;

/// Samples a platform has seen but the window system has not delivered as events yet.
///
/// The platform side pushes samples as it sees them; the shell takes them when winit reports a
/// pointer event. They are matched by position, not by arrival order, so it does not matter whether
/// the platform's observer runs before or after winit handles the same event.
#[derive(Default)]
pub(crate) struct PointerQueue {
    samples: VecDeque<PointerSample>,
    latest: Option<PointerSample>,
}

impl PointerQueue {
    pub fn push(&mut self, sample: PointerSample) {
        if self.samples.len() == QUEUE_CAP {
            self.samples.pop_front();
        }
        self.latest = Some(sample);
        self.samples.push_back(sample);
    }

    /// The samples up to and including the one at `pos` (all of them if none is there) and the
    /// reading that describes the event: the one at `pos`, else the newest known.
    pub fn take(&mut self, pos: (f32, f32)) -> (Vec<PointerSample>, Option<PointerSample>) {
        let at = self.samples.iter().position(|s| {
            (s.pos.0 - pos.0).abs() < SAME_POINT && (s.pos.1 - pos.1).abs() < SAME_POINT
        });
        let taken: Vec<PointerSample> = match at {
            Some(i) => self.samples.drain(..=i).collect(),
            None => self.samples.drain(..).collect(),
        };
        let current = if at.is_some() {
            taken.last().copied()
        } else {
            self.latest
        };
        (taken, current)
    }
}

/// A contact that has not been heard of for this long no longer keeps others from being the pointer.
const CONTACT_LOST: Duration = Duration::from_secs(1);
/// Where the pointer is while nothing touches the screen: far from every element.
const NOWHERE: (f32, f32) = (-1e6, -1e6);

/// The readings that go with each of `actions`, which one touch event caused, given the pen's own reading:
/// what [`Cx::pointer_samples`](crate::Cx::pointer_samples) holds and what describes the event. The first
/// action where the pen is brings the sample; the others only have it as their state, as on macOS, where a
/// press also follows a movement.
pub(crate) fn with_readings(
    actions: Vec<TouchAction>,
    sample: Option<PointerSample>,
) -> Vec<(TouchAction, Vec<PointerSample>, Option<PointerSample>)> {
    let mut fresh = sample;
    actions
        .into_iter()
        .map(|action| {
            let (TouchAction::Move(pos) | TouchAction::Press(pos) | TouchAction::Release(pos)) =
                action;
            // Not for what happens elsewhere: letting go of an older contact, or leaving the window.
            let current = sample.filter(|s| s.pos == pos);
            let samples = current.and_then(|_| fresh.take()).into_iter().collect();
            (action, samples, current)
        })
        .collect()
}

/// Turns the touch events of fingers and pens into those of a mouse with one button. The first contact is
/// the pointer until it ends; further fingers are ignored, also after the first one was lifted.
#[derive(Default)]
pub(crate) struct TouchPointer {
    contact: Option<(u64, Instant)>,
    /// Every contact on the screen. What moves without being here is a pen hovering over it.
    down: Vec<u64>,
}

/// What the mouse does, and where, in response to a touch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TouchAction {
    Move((f32, f32)),
    Press((f32, f32)),
    Release((f32, f32)),
}

impl TouchPointer {
    pub fn touch(
        &mut self,
        id: u64,
        phase: TouchPhase,
        pos: (f32, f32),
        now: Instant,
    ) -> Vec<TouchAction> {
        use TouchAction::*;
        let is_pointer = self.contact.is_some_and(|(c, _)| c == id);
        match phase {
            TouchPhase::Started => {
                let mut actions = Vec::new();
                // ponytail: winit does not tell when the system takes a contact away, so silence has to do.
                // A finger held still that long also gives way; use the system's own message if winit adds it.
                if let Some((_, seen)) = self.contact
                    && now.duration_since(seen) >= CONTACT_LOST
                {
                    actions = self.cancel();
                }
                self.down.push(id);
                if self.contact.is_none() {
                    self.contact = Some((id, now));
                    actions.extend([Move(pos), Press(pos)]);
                }
                actions
            }
            TouchPhase::Moved if is_pointer => {
                self.contact = Some((id, now));
                vec![Move(pos)]
            }
            TouchPhase::Moved if self.contact.is_none() && !self.down.contains(&id) => {
                vec![Move(pos)]
            }
            TouchPhase::Moved => Vec::new(),
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.down.retain(|d| *d != id);
                if !is_pointer {
                    return Vec::new();
                }
                if phase == TouchPhase::Cancelled {
                    return self.cancel();
                }
                self.contact = None;
                vec![Move(pos), Release(pos), Move(NOWHERE)]
            }
        }
    }

    /// Lets go of the button without clicking what is under it, when the contact will not end by itself.
    pub fn cancel(&mut self) -> Vec<TouchAction> {
        match self.contact.take() {
            Some(_) => vec![TouchAction::Release(NOWHERE), TouchAction::Move(NOWHERE)],
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: (f32, f32) = (5., 5.);

    /// Feeds `(id, phase)` events that follow each other at once.
    fn touch(touch: &mut TouchPointer, events: &[(u64, TouchPhase)]) -> Vec<TouchAction> {
        let now = Instant::now();
        events
            .iter()
            .flat_map(|(id, phase)| touch.touch(*id, *phase, AT, now))
            .collect()
    }

    #[test]
    fn a_tap_moves_there_clicks_and_leaves() {
        use {TouchAction::*, TouchPhase::*};
        assert_eq!(
            touch(&mut TouchPointer::default(), &[(1, Started), (1, Ended)]),
            [Move(AT), Press(AT), Move(AT), Release(AT), Move(NOWHERE)]
        );
    }

    #[test]
    fn other_fingers_are_ignored_even_after_the_first_is_lifted() {
        use {TouchAction::*, TouchPhase::*};
        let mut t = TouchPointer::default();
        touch(&mut t, &[(1, Started)]);
        assert_eq!(touch(&mut t, &[(2, Started), (2, Moved)]), []);
        assert_eq!(touch(&mut t, &[(1, Moved)]), [Move(AT)]);
        touch(&mut t, &[(1, Ended)]);
        assert_eq!(touch(&mut t, &[(2, Moved), (2, Ended)]), []);
        assert_eq!(touch(&mut t, &[(3, Started)]), [Move(AT), Press(AT)]);
    }

    #[test]
    fn a_hovering_pen_moves_the_pointer_without_pressing() {
        use {TouchAction::*, TouchPhase::*};
        let mut t = TouchPointer::default();
        assert_eq!(touch(&mut t, &[(1, Moved), (1, Ended)]), [Move(AT)]);
    }

    #[test]
    fn a_cancelled_contact_is_released_over_nothing_and_the_next_tap_works() {
        use {TouchAction::*, TouchPhase::*};
        let mut t = TouchPointer::default();
        touch(&mut t, &[(1, Started)]);
        assert_eq!(t.cancel(), [Release(NOWHERE), Move(NOWHERE)]);
        assert_eq!(t.cancel(), [], "nothing is held any more");
        assert_eq!(touch(&mut t, &[(1, Moved)]), [], "it is not a hovering pen");
        assert_eq!(touch(&mut t, &[(2, Started)]), [Move(AT), Press(AT)]);
    }

    #[test]
    fn a_contact_that_went_silent_gives_way_to_a_new_one() {
        use {TouchAction::*, TouchPhase::*};
        let mut t = TouchPointer::default();
        let start = Instant::now();
        t.touch(1, Started, AT, start);
        assert_eq!(
            t.touch(2, Started, AT, start + CONTACT_LOST),
            [Release(NOWHERE), Move(NOWHERE), Move(AT), Press(AT)]
        );
        assert_eq!(
            touch(&mut t, &[(2, Ended), (1, Moved)]),
            [Move(AT), Release(AT), Move(NOWHERE)],
            "the old one is not a hovering pen if it was there after all"
        );
    }

    #[test]
    fn a_pen_reading_goes_with_what_happens_at_the_pen_and_is_delivered_once() {
        use {TouchAction::*, TouchPhase::*};
        let sample = PointerSample::pen(AT, 0.5);
        let mut t = TouchPointer::default();
        assert_eq!(
            with_readings(touch(&mut t, &[(1, Started)]), Some(sample)),
            [
                (Move(AT), vec![sample], Some(sample)),
                (Press(AT), vec![], Some(sample))
            ]
        );
        assert_eq!(
            with_readings(touch(&mut t, &[(1, Ended)]), Some(sample)),
            [
                (Move(AT), vec![sample], Some(sample)),
                (Release(AT), vec![], Some(sample)),
                (Move(NOWHERE), vec![], None)
            ]
        );
    }

    #[test]
    fn a_finger_has_no_readings() {
        use {TouchAction::*, TouchPhase::*};
        let actions = touch(&mut TouchPointer::default(), &[(1, Started)]);
        assert_eq!(
            with_readings(actions, None),
            [(Move(AT), vec![], None), (Press(AT), vec![], None)]
        );
    }

    #[test]
    fn samples_are_matched_by_position_not_by_arrival_order() {
        let mut q = PointerQueue::default();
        for x in [10., 20., 30.] {
            q.push(PointerSample::pen((x, 5.), x / 100.));
        }
        // The window event for the middle sample arrives first: it gets everything up to it.
        let (taken, current) = q.take((20., 5.));
        assert_eq!(taken.len(), 2);
        assert_eq!(current.unwrap().pressure, 0.2);
        // Then the last one.
        let (taken, current) = q.take((30., 5.));
        assert_eq!((taken.len(), current.unwrap().pressure), (1, 0.3));
        // An event the platform side never saw (or saw after the fact) falls back to the newest reading.
        let (taken, current) = q.take((99., 99.));
        assert!(taken.is_empty());
        assert_eq!(current.unwrap().pos, (30., 5.));
    }

    #[test]
    fn the_queue_is_bounded() {
        let mut q = PointerQueue::default();
        for i in 0..QUEUE_CAP + 10 {
            q.push(PointerSample::mouse((i as f32, 0.), true));
        }
        assert_eq!(q.take((-1., -1.)).0.len(), QUEUE_CAP);
    }

    #[test]
    fn builders_clamp() {
        let s = PointerSample::pen((0., 0.), 1.7).tilt(-3., 0.5).eraser();
        assert_eq!(
            (s.pressure, s.tilt, s.kind),
            (1., Some((-1., 0.5)), PointerKind::Eraser)
        );
    }
}
