//! Turn a deliberate pinch and release into one feeding event.

use std::time::{Duration, Instant};

use crate::hand::Observation;

const HOLD: Duration = Duration::from_millis(500);
const TRACKING_GAP: Duration = Duration::from_millis(320);
const COOLDOWN: Duration = Duration::from_secs(3);
const CLOSED: f32 = 0.28;
const OPEN: f32 = 0.42;
const FEED_ZONE: f32 = -0.27;

#[derive(Clone, Copy, Default)]
pub struct Gesture {
    pub pinched: Option<(f32, f32)>,
    pub food: Option<f32>,
}

struct Hold {
    started: Instant,
    position: (f32, f32),
    confirmed: bool,
    opening: bool,
}

#[derive(Default)]
pub struct Pinch {
    hold: Option<Hold>,
    last_seen: Option<Instant>,
    cooldown: Option<Instant>,
}

impl Pinch {
    pub fn in_progress(&self) -> bool {
        self.hold.is_some()
    }

    pub fn interrupt(&mut self) {
        self.hold = None;
        self.last_seen = None;
    }

    pub fn update(&mut self, hand: Option<Observation>, now: Instant) -> Gesture {
        if self.cooldown.is_some_and(|until| now < until) {
            return Gesture::default();
        }
        if self.last_seen.is_some_and(|seen| now.duration_since(seen) > TRACKING_GAP) {
            self.interrupt();
        }
        let Some(hand) = hand else {
            return Gesture { pinched: self.held_position(), food: None };
        };
        self.last_seen = Some(now);
        let Some(hold) = &mut self.hold else {
            if hand.y <= FEED_ZONE && hand.pinch_ratio <= CLOSED {
                self.hold = Some(Hold { started: now, position: (hand.x, hand.y), confirmed: false, opening: false });
            }
            return Gesture::default();
        };

        let nearby = (hold.position.0 - hand.x).hypot(hold.position.1 - hand.y) <= 0.43;
        if hand.y > -0.12 || !nearby {
            self.interrupt();
            return Gesture::default();
        }
        if hand.pinch_ratio >= OPEN {
            if !hold.confirmed {
                self.hold = None;
                return Gesture::default();
            }
            if hold.opening {
                let x = hold.position.0;
                self.hold = None;
                self.cooldown = Some(now + COOLDOWN);
                return Gesture { pinched: None, food: Some(x) };
            }
            hold.opening = true;
        } else {
            hold.opening = false;
            if hand.pinch_ratio <= CLOSED {
                hold.position = (hand.x, hand.y);
                hold.confirmed |= now.duration_since(hold.started) >= HOLD;
            }
        }
        Gesture { pinched: self.held_position(), food: None }
    }

    fn held_position(&self) -> Option<(f32, f32)> {
        self.hold.as_ref().filter(|hold| hold.confirmed).map(|hold| hold.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pose(y: f32, pinch_ratio: f32) -> Option<Observation> {
        Some(Observation { x: 0.45, y, pinch_ratio })
    }

    fn hold(detector: &mut Pinch, start: Instant, y: f32) -> Gesture {
        let mut result = Gesture::default();
        for n in 0..=5 {
            result = detector.update(pose(y, 0.16), start + Duration::from_millis(n * 100));
        }
        result
    }

    #[test]
    fn a_held_pinch_feeds_once_when_the_fingers_separate() {
        let start = Instant::now();
        let mut detector = Pinch::default();
        assert_eq!(hold(&mut detector, start, -0.5).pinched, Some((0.45, -0.5)));
        let open = pose(-0.45, 0.65);
        assert_eq!(detector.update(open, start + Duration::from_millis(600)).food, None);
        let released = detector.update(open, start + Duration::from_millis(700));
        assert_eq!(released.food, Some(0.45));
        assert_eq!(released.pinched, None);
        assert_eq!(detector.update(open, start + Duration::from_millis(800)).food, None);
        assert_eq!(hold(&mut detector, start + Duration::from_millis(900), -0.5).pinched, None);
    }

    #[test]
    fn short_pinches_and_pinches_outside_the_upper_zone_do_not_feed() {
        let now = Instant::now();
        let mut detector = Pinch::default();
        detector.update(pose(-0.5, 0.16), now);
        assert_eq!(detector.update(pose(-0.5, 0.7), now + Duration::from_millis(100)).food, None);
        assert_eq!(hold(&mut detector, now + Duration::from_secs(1), 0.2).pinched, None);
    }

    #[test]
    fn tracking_loss_or_a_startle_never_releases_food() {
        let now = Instant::now();
        let mut detector = Pinch::default();
        hold(&mut detector, now, -0.5);
        assert_eq!(detector.update(None, now + Duration::from_millis(900)).pinched, None);
        assert_eq!(detector.update(pose(-0.5, 0.7), now + Duration::from_secs(1)).food, None);
        hold(&mut detector, now + Duration::from_secs(2), -0.5);
        detector.interrupt();
        assert_eq!(detector.update(pose(-0.5, 0.7), now + Duration::from_millis(2600)).food, None);
    }
}
