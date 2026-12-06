//! Port of parity/swift/Fish.swift.

use crate::cellbuffer::{mat, CellBuffer, Vtx};
use crate::core::*;

#[derive(Clone, Copy, Debug)]
pub struct SwimBounds {
    /// half the width of the view at the anemone's depth
    pub half_w: f32,
    /// height of the top edge of the view there
    pub top: f32,
    /// where the camera is
    pub eye: V3,
    pub y_lo: f32,
    pub z_lo: f32,
    pub z_hi: f32,
    /// half width of the anemone
    pub home: f32,
}

impl SwimBounds {
    /// Pull a point back to where the whole fish is still in view: the
    /// nearer it comes, the less room there is.
    pub fn fit(&self, p: V3, side: f32) -> V3 {
        let k = mx(self.eye.z - p.z, 1.0) / self.eye.z;
        let xr = mx(self.half_w * k - side, 0.3);
        let y_hi = mx(self.eye.y + (self.top - self.eye.y) * k - 0.66, self.y_lo + 0.2);
        v3(mn(mx(p.x, -xr), xr), mn(mx(p.y, self.y_lo), y_hi), p.z)
    }
}

pub const ORANGE: V3 = rgb(255.0, 126.0, 26.0);
pub const DEEP: V3 = rgb(230.0, 72.0, 20.0);
pub const FACE: V3 = rgb(255.0, 172.0, 62.0);
pub const WHITE: V3 = rgb(250.0, 248.0, 240.0);
pub const DARK: V3 = rgb(104.0, 80.0, 148.0);
pub const RIM_TINT: V3 = rgb(208.0, 224.0, 255.0);
pub const EYE_TINT: V3 = rgb(255.0, 236.0, 170.0);
pub const RAMP: &[u8] = b"-=+#@&%8BQ$";
pub const OID: u16 = 1;
/// body length in world units
pub const L: f32 = 1.2;

// half height of the body along its length (0 = nose, 1 = root of the tail)
const PROF_S: [f32; 12] = [0.0, 0.02, 0.06, 0.12, 0.20, 0.30, 0.42, 0.55, 0.68, 0.80, 0.90, 1.0];
const PROF_H: [f32; 12] = [0.0, 0.074, 0.124, 0.168, 0.206, 0.236, 0.248, 0.236, 0.194, 0.132, 0.086, 0.070];
pub const EYE_AT: V3 = v3(0.5 - 0.09, 0.055, 0.0);
pub const EYE_R: f32 = 0.044;
pub const PUPIL_TINT: V3 = rgb(74.0, 64.0, 124.0);

pub fn half_height(s: f32) -> f32 {
    if s <= 0.0 {
        return 0.0;
    }
    if s >= 1.0 {
        return PROF_H[PROF_H.len() - 1];
    }
    let mut i = 1;
    while PROF_S[i] < s {
        i += 1;
    }
    let t = (s - PROF_S[i - 1]) / (PROF_S[i] - PROF_S[i - 1]);
    lerp(PROF_H[i - 1], PROF_H[i], t)
}

/// A plump head that thins out towards the tail.
pub fn half_width(s: f32) -> f32 {
    half_height(s) * (0.68 - 0.38 * mn(s, 1.0))
}

/// Colour of the skin at a point of the unbent body. The mark is 1 on the
/// iris, 2 on the pupil, 3 on the dark edge of a bar and 4 on the mouth.
pub fn skin(lp: V3) -> (V3, i32) {
    skin_with_gaze(lp, (0.0, 0.0))
}

pub(crate) fn skin_with_gaze(lp: V3, (gaze_x, gaze_y): (f32, f32)) -> (V3, i32) {
    let s = 0.5 - lp.x;
    let h = mx(half_height(s), 1e-3);
    let v = clampf(lp.y / h, -1.0, 1.0);

    let ex = lp.x - EYE_AT.x;
    let ey = lp.y - EYE_AT.y;
    let ed = (ex * ex + ey * ey).sqrt();
    if ed < EYE_R {
        let px = ex - gaze_x;
        let py = ey - gaze_y;
        if (px * px + py * py).sqrt() < EYE_R * 0.5 {
            return (PUPIL_TINT, 2);
        }
        return (EYE_TINT, 1);
    }

    // the mouth: a slit round the tip of the snout, corners turned down
    if s < 0.036 && (lp.y - (-0.010 - 0.35 * s)).abs() < 0.010 {
        return (DARK, 4);
    }

    // three white bars, each edged in dark
    let d1 = (s - (0.222 - 0.030 * v)).abs() - 0.046;
    let d2 = (s - (0.535 - 0.045 * (1.0 - v * v))).abs() - (0.058 + 0.012 * v);
    let d3 = (s - 0.885).abs() - 0.030;
    let d = mn(d1, mn(d2, d3));
    if d < 0.0 {
        return (WHITE, 0);
    }
    if d < 0.011 {
        return (DARK, 3);
    }

    let mut c = lerp3(DEEP, ORANGE, smooth(-1.4, 0.2, v));
    c = lerp3(c, FACE, smooth(0.17, 0.02, s) * 0.8);
    (c, 0)
}

pub fn fin_color(q: f32) -> V3 {
    if q < 0.5 {
        return lerp3(DEEP, ORANGE, q * 2.0);
    }
    if q < 0.62 {
        return lerp3(ORANGE, DARK, (q - 0.5) / 0.12);
    }
    if q < 0.84 {
        return DARK;
    }
    RIM_TINT
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leg {
    Cruise,
    ToRest,
    Resting,
    Approach,
    Gazing,
    Traverse,
    Greeting,
    Feeding,
    Flee,
}

/// A clownfish: a bending body of revolution plus fins made of single rays.
pub struct Fish {
    pub pos: V3,
    pub vel: V3,
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub yaw_rate: f32,
    pub bend: f32,
    pub speed: f32,
    pub effort: f32,
    pub hz: f32,
    pub phase: f32,
    pub pect: f32,
    pub f: V3,
    pub u: V3,
    pub s: V3,

    target: V3,
    leg: Leg,
    leg_count: i32,
    since_approach: i32,
    rest_left: f32,
    leg_effort: f32,
    leg_time: f32,
    gaze: V3,
    bite_left: f32,
    swim_seam: Option<f32>,
}

impl Default for Fish {
    fn default() -> Fish {
        Fish::new()
    }
}

impl Fish {
    pub fn new() -> Fish {
        Fish {
            pos: v3(0.9, 1.35, 0.35),
            vel: V3::ZERO,
            yaw: PI,
            pitch: 0.0,
            roll: 0.0,
            yaw_rate: 0.0,
            bend: 0.0,
            speed: 0.25,
            effort: 0.4,
            hz: 1.2,
            phase: 0.0,
            pect: 0.0,
            f: v3(-1.0, 0.0, 0.0),
            u: v3(0.0, 1.0, 0.0),
            s: v3(0.0, 0.0, -1.0),
            target: v3(-0.8, 1.2, 0.3),
            leg: Leg::Cruise,
            leg_count: 0,
            since_approach: 0,
            rest_left: 0.0,
            leg_effort: 0.6,
            leg_time: 0.0,
            gaze: V3::ZERO,
            bite_left: 0.0,
            swim_seam: None,
        }
    }

    /// Name of what the fish is doing, for debugging output.
    pub fn leg_name(&self) -> &'static str {
        match self.leg {
            Leg::Cruise => "cruise",
            Leg::ToRest => "toRest",
            Leg::Resting => "resting",
            Leg::Approach => "approach",
            Leg::Gazing => "gazing",
            Leg::Traverse => "exploring",
            Leg::Greeting => "greeting",
            Leg::Feeding => "feeding",
            Leg::Flee => "flee",
        }
    }

    pub(crate) fn follow_viewer(&mut self, position: Option<(f32, f32)>, dt: f32) {
        let target = position.map_or(V3::ZERO, |(x, y)| v3(x, -y, 0.0));
        self.gaze += (target - self.gaze) * mn(1.0, dt * 7.0);
        if position.is_none() && length_squared(self.gaze) < 1e-6 {
            self.gaze = V3::ZERO;
        }
    }

    pub(crate) fn pupil_offset(&self, side: f32) -> (f32, f32) {
        let travel = EYE_R * 0.48 / mx(1.0, length(self.gaze));
        // The head narrows towards the nose, so each eye lies on a different slope.
        let across_eye = norm(self.f - self.s * (side * 0.65), self.f);
        (dot(self.gaze, across_eye) * travel, dot(self.gaze, self.u) * travel)
    }

    pub(crate) fn set_swim_seam(&mut self, height: f32) {
        self.swim_seam = Some(height);
    }

    pub(crate) fn greet(&mut self, viewer_x: f32, familiarity: f32, b: &SwimBounds) -> bool {
        if matches!(self.leg, Leg::Greeting | Leg::Feeding | Leg::Flee) {
            return false;
        }
        let z = mn(lerp(1.55, 2.1, familiarity), b.eye.z * (1.0 - 0.75 / b.half_w));
        let scale = (b.eye.z - z) / b.eye.z;
        let x = viewer_x * b.half_w * scale * 0.72;
        let y = b.eye.y + (b.top - b.eye.y) * scale * 0.55;
        self.target = b.fit(v3(x, y, z), 0.58);
        self.leg = Leg::Greeting;
        self.leg_time = 0.0;
        true
    }

    pub(crate) fn is_greeting(&self) -> bool {
        self.leg == Leg::Greeting
    }

    pub(crate) fn is_gazing(&self) -> bool {
        self.leg == Leg::Gazing
    }

    pub(crate) fn seek_food(&mut self, food: V3) {
        if self.leg == Leg::Flee {
            return;
        }
        self.leg = Leg::Feeding;
        self.target = food;
    }

    pub(crate) fn finish_feeding(&mut self, b: &SwimBounds) {
        if self.leg == Leg::Feeding {
            self.target = b.fit(v3(self.pos.x * 0.6, 1.4, 0.35), 0.65);
            self.leg = Leg::Cruise;
            self.leg_effort = 0.54;
            self.leg_time = 0.0;
        }
    }

    pub(crate) fn mouth(&self) -> V3 {
        self.world(0.5, -0.012, self.lateral(0.0))
    }

    pub(crate) fn bite(&mut self, food: V3) -> bool {
        if self.leg != Leg::Feeding || self.bite_left > 0.0 || length_squared(self.mouth() - food) > 0.21 * 0.21 {
            return false;
        }
        self.bite_left = 0.23;
        true
    }

    pub(crate) fn startle(&mut self, position: Option<(f32, f32)>, b: &SwimBounds) {
        if self.leg == Leg::Flee {
            return;
        }
        let view_scale = (b.eye.z - self.pos.z) / b.eye.z;
        let hand_x = position.map_or(0.0, |(x, _)| x) * b.half_w * view_scale;
        let side = if self.pos.x >= hand_x { 1.0 } else { -1.0 };
        let depth = (self.pos.z - 1.45).clamp(b.z_lo, b.z_hi).min(self.pos.z);
        let x = self.pos.x + side * (0.4 + b.half_w * 0.48);
        self.target = b.fit(v3(x, self.pos.y - 0.22, depth), 0.55);
        self.leg = Leg::Flee;
        self.leg_time = 0.0;
        self.bite_left = 0.0;
        self.speed = mx(self.speed, 0.88);
    }

    fn pick_target(&mut self, rng: &mut Rng, b: &SwimBounds) {
        self.leg_count += 1;
        self.since_approach += 1;
        self.leg_time = 0.0;
        self.rest_left = rng.range(3.5, 9.0);

        if self.leg == Leg::Gazing {
            // done looking: turn round and go back in among the arms
            let side: f32 = if self.pos.x > 0.0 { -1.0 } else { 1.0 };
            let x = side * rng.range(0.1, 0.6) * b.home;
            let y = rng.range(1.1, 1.5);
            let z = rng.range(0.2, 0.8);
            self.target = v3(x, y, z);
            self.leg = Leg::Cruise;
            self.leg_effort = rng.range(0.45, 0.6);
            return;
        }

        if let Some(seam) = self.swim_seam.filter(|_| self.leg_count % 3 != 0) {
            let height_at_depth = |z| b.eye.y + (seam - b.eye.y) * (1.0 - z / b.eye.z);
            let z = rng.range(-0.15, 0.65);
            let seam_at_target = height_at_depth(z);
            let overhead = self.pos.y < height_at_depth(self.pos.z);
            let destination = if overhead { b.fit(v3(0.0, b.top, z), 0.58).y } else { b.y_lo };
            let y = lerp(seam_at_target, destination, rng.range(0.48, 0.76));
            let x = -self.pos.x * 0.32 + rng.range(-0.32, 0.32) * b.half_w;
            self.target = b.fit(v3(x, y, z), 0.60);
            self.leg = Leg::Traverse;
            self.leg_effort = 0.67;
            return;
        }

        // Now and then swim straight up to the glass and have a look at
        // whoever is out there.
        if self.leg_count == 1 || (self.since_approach > 4 && rng.uni() < 0.25) {
            self.since_approach = 0;
            let x = rng.range(-0.22, 0.22);
            // as close as it can come and still turn round inside the view
            let z = mn(rng.range(2.0, 2.35), b.eye.z * (1.0 - 0.86 / b.half_w));
            // a third of the way up from eye level, so the whole face fits
            let k = (b.eye.z - z) / b.eye.z;
            let y = b.eye.y + (b.top - b.eye.y) * k * rng.range(0.3, 0.4);
            self.target = b.fit(v3(x, 0.0, z), 0.5);
            self.target.y = y;
            self.leg = Leg::Approach;
            self.leg_effort = rng.range(0.4, 0.55);
            return;
        }

        let mut best = self.target;
        let mut rest = false;
        for _ in 0..14 {
            let r = rng.uni();
            let mut t: V3;
            let mut is_rest = false;
            if r < 0.2 {
                // a quiet place among the arms
                let x = rng.range(-0.6, 0.6) * b.home;
                let y = rng.range(1.05, 1.35);
                let z = rng.range(0.35, 0.85);
                t = v3(x, y, z);
                is_rest = true;
            } else if r < 0.68 {
                // around and above the anemone
                let x = rng.range(-1.2, 1.2) * b.home;
                let y = rng.range(1.1, 1.9);
                let z = rng.range(0.0, 1.05);
                t = v3(x, y, z);
            } else {
                // out into open water
                let x = rng.range(-b.half_w, b.half_w);
                let y = rng.range(b.y_lo + 0.35, b.top);
                let z = rng.range(b.z_lo, b.z_hi);
                t = v3(x, y, z);
            }
            t = b.fit(t, 0.9);
            best = t;
            rest = is_rest;
            let d = t - self.pos;
            let hl = (d.x * d.x + d.z * d.z).sqrt();
            if length(d) > 0.8 && d.x.abs() > 0.6 * hl {
                break;
            }
        }
        self.target = best;
        self.leg = if rest { Leg::ToRest } else { Leg::Cruise };
        self.leg_effort = if rest { rng.range(0.35, 0.5) } else { rng.range(0.42, 0.85) };
    }

    pub fn update(&mut self, dt: f32, t: f32, rng: &mut Rng, b: &SwimBounds) {
        self.leg_time += dt;
        self.bite_left = mx(0.0, self.bite_left - dt);
        let mut to = self.target - self.pos;
        let mut dist = length(to);

        match self.leg {
            Leg::Resting | Leg::Gazing => {
                self.rest_left -= dt;
                if self.rest_left <= 0.0 {
                    self.pick_target(rng, b);
                }
            }
            Leg::ToRest => {
                if dist < 0.26 {
                    self.leg = Leg::Resting;
                } else if self.leg_time > 24.0 {
                    self.pick_target(rng, b);
                }
            }
            Leg::Approach => {
                if dist < 0.3 || self.leg_time > 20.0 {
                    self.leg = Leg::Gazing;
                    self.rest_left = rng.range(3.5, 6.0);
                }
            }
            Leg::Greeting => {
                if dist < 0.24 || self.leg_time > 5.0 {
                    self.leg = Leg::Gazing;
                    self.rest_left = 1.8;
                }
            }
            Leg::Feeding => {}
            Leg::Cruise => {
                if dist < 0.34 || self.leg_time > 22.0 {
                    self.pick_target(rng, b);
                }
            }
            Leg::Traverse => {
                if dist < 0.24 || self.leg_time > 12.0 {
                    self.pick_target(rng, b);
                }
            }
            Leg::Flee => {
                if dist < 0.22 || self.leg_time > 1.85 {
                    self.target = b.fit(v3(self.pos.x * 0.43, 1.25, 0.35), 0.75);
                    self.leg = Leg::Cruise;
                    self.leg_effort = 0.56;
                    self.leg_time = 0.0;
                }
            }
        }
        let resting = self.leg == Leg::Resting || self.leg == Leg::Gazing;
        let fleeing = self.leg == Leg::Flee;
        let traversing = self.leg == Leg::Traverse;
        let greeting = self.leg == Leg::Greeting;
        let feeding = self.leg == Leg::Feeding;
        to = self.target - self.pos;
        dist = length(to);

        let hl = mx((to.x * to.x + to.z * to.z).sqrt(), 1e-4);
        let mut want_yaw = to.z.atan2(to.x);
        let mut want_pitch = clampf(to.y.atan2(hl), -0.42, 0.42) * 0.7;
        let mut want_effort = clampf(0.3 + dist * 0.22, 0.3, self.leg_effort);
        // ease off well before the glass
        if self.leg == Leg::Approach {
            want_effort = clampf(0.08 + dist * 0.32, 0.08, self.leg_effort);
        }
        if greeting {
            want_effort = clampf(0.24 + dist * 0.42, 0.24, 0.75);
        } else if feeding {
            want_effort = clampf(0.35 + dist * 0.55, 0.35, 0.95);
            want_pitch = clampf(to.y.atan2(hl), -1.4, 1.4);
        } else if traversing {
            want_pitch = clampf(to.y.atan2(hl), -0.78, 0.78);
        }
        if self.leg == Leg::Resting {
            // hang side-on, looking around a little
            let look = 0.3 * (t * 0.23).sin() + 0.12 * (t * 0.61).sin();
            want_yaw = if self.yaw.cos() >= 0.0 { look } else { PI + look };
            want_pitch = 0.07 * (t * 0.47).sin();
            want_effort = 0.05;
        } else if self.leg == Leg::Gazing {
            // face the eye, turning the head a little from side to side
            let mut e = b.eye - self.pos;
            if self.gaze != V3::ZERO {
                e += v3(self.gaze.x * b.half_w * 1.25, self.gaze.y * 0.85, 0.0);
            }
            want_yaw = e.z.atan2(e.x) + 0.2 * (t * 0.8).sin() + 0.06 * (t * 1.9).sin();
            want_pitch = -0.05 + 0.05 * (t * 0.47).sin() + self.gaze.y * 0.2;
            want_effort = 0.05;
        } else if fleeing {
            want_effort = lerp(1.14, 0.8, smooth(0.2, 1.7, self.leg_time));
        }

        let dyaw = wrap_angle(want_yaw - self.yaw);
        let max_turn: f32 = if fleeing {
            6.0
        } else if feeding {
            3.5
        } else if greeting {
            2.1
        } else if resting {
            0.5
        } else {
            0.6 + 1.1 * self.effort + if dist < 0.9 { 0.8 } else { 0.0 }
        };
        let want_rate = clampf(dyaw * if fleeing { 4.0 } else { 1.8 }, -max_turn, max_turn);
        self.yaw_rate += (want_rate - self.yaw_rate) * mn(1.0, dt * if fleeing { 8.0 } else { 2.5 });
        self.yaw = wrap_angle(self.yaw + self.yaw_rate * dt);
        self.pitch += (want_pitch - self.pitch) * mn(1.0, dt * if feeding { 4.0 } else { 1.3 });
        self.roll += (clampf(self.yaw_rate * 0.2, -0.28, 0.28) - self.roll) * mn(1.0, dt * 2.0);
        self.bend += (self.yaw_rate - self.bend) * mn(1.0, dt * 4.0);
        self.effort += (want_effort - self.effort) * mn(1.0, dt * if fleeing { 5.0 } else { 1.4 });

        self.hz = 0.75 + 1.5 * self.effort;
        self.phase += TAU * self.hz * dt;
        if self.phase > 1000.0 * TAU {
            self.phase -= 1000.0 * TAU;
        }
        self.pect += TAU * (0.8 + 0.6 * (1.0 - self.effort)) * dt;
        if self.pect > 1000.0 * TAU {
            self.pect -= 1000.0 * TAU;
        }

        // every sweep of the tail gives a push, twice per beat
        let mut want: f32 = if fleeing {
            0.24 + 1.18 * self.effort
        } else if feeding {
            0.20 + 1.20 * self.effort
        } else if resting {
            0.0
        } else {
            (0.12 + 0.8 * self.effort) * (1.0 - 0.55 * mn(1.0, dyaw.abs() / 2.2))
        };
        want *= 1.0 + 0.22 * (2.0 * self.phase).sin();
        self.speed += (want - self.speed) * mn(1.0, dt * 1.3);

        let cp = self.pitch.cos();
        self.f = v3(cp * self.yaw.cos(), self.pitch.sin(), cp * self.yaw.sin());
        let s0 = norm(cross(self.f, v3(0.0, 1.0, 0.0)), v3(0.0, 0.0, 1.0));
        let u0 = cross(s0, self.f);
        self.u = u0 * self.roll.cos() + s0 * self.roll.sin();
        self.s = s0 * self.roll.cos() - u0 * self.roll.sin();

        self.vel = self.f * self.speed;
        if fleeing {
            // Slip back from the glass while the body swings around into the retreat.
            let retreat = norm(to, self.f) * self.speed;
            self.vel = lerp3(self.vel, retreat, 1.0 - smooth(0.15, 0.95, self.leg_time));
        } else if greeting || traversing {
            // Correct the swimming line as the fish approaches the glass or changes depth.
            let speed = mn(self.speed, mx(0.18, dist * 1.8));
            self.vel = lerp3(self.vel, norm(to, self.f) * speed, 0.8);
        } else if feeding {
            // Aim the snout at the flake, slowing as the body reaches biting distance.
            let center = b.fit(self.target - norm(to, self.f) * (0.48 * L), 0.38);
            let correction = center - self.pos;
            self.vel = correction * (self.speed / mx(length(correction), 0.32));
        }
        self.pos += self.vel * dt;
        if resting {
            self.pos += (self.target - self.pos) * mn(1.0, dt * 0.2);
            self.pos.y += 0.03 * (t * 0.9).sin() * dt;
        }
        self.pos.y = mx(self.pos.y, b.y_lo - 0.15);
    }

    /// Sideways displacement of the spine: the swimming wave plus the curl
    /// of a turn.
    #[inline(always)]
    fn lateral(&self, s: f32) -> f32 {
        let amp = 0.04 + 0.075 * self.effort;
        let env = 0.08 + 0.92 * mx(s, 0.0).powf(1.8);
        let c = s - 0.4;
        amp * env * (self.phase - TAU * 0.85 * s).sin() + self.bend * 0.2 * c * c
    }

    #[inline(always)]
    fn world(&self, lx: f32, ly: f32, lz: f32) -> V3 {
        self.pos + (self.f * lx + self.u * ly + self.s * lz) * L
    }

    /// Is a world point inside the body? Returns where to push it to if so.
    pub fn push_out(&self, p: V3, margin: f32) -> Option<V3> {
        let d = p - self.pos;
        let lx = dot(d, self.f);
        let ly = dot(d, self.u);
        let lz = dot(d, self.s);
        let a = 0.54 * L + margin;
        let b = 0.28 * L + margin;
        let c = 0.17 * L + margin;
        let q = (lx * lx) / (a * a) + (ly * ly) / (b * b) + (lz * lz) / (c * c);
        if q >= 1.0 || q < 1e-6 {
            return None;
        }
        let k = 1.0 / q.sqrt();
        Some(self.pos + self.f * (lx * k) + self.u * (ly * k) + self.s * (lz * k))
    }

    // drawing

    fn ray3(buf: &mut CellBuffer, cam: &Camera, a: V3, m: V3, b: V3, bright: f32) {
        let n = 7;
        let mut prev = cam.project(a);
        for k in 1..=n {
            let q = k as f32 / n as f32;
            let ab = lerp3(a, m, q);
            let mb = lerp3(m, b, q);
            let cur = cam.project(lerp3(ab, mb, q));
            let col = fin_color(q - 0.5 / n as f32) * (bright * (0.45 + 0.55 * fog(cur.z)));
            buf.stroke(prev, cur, col, 0);
            prev = cur;
        }
    }

    fn ray(buf: &mut CellBuffer, cam: &Camera, a: V3, b: V3, bright: f32) {
        Fish::ray3(buf, cam, a, (a + b) * 0.5, b, bright);
    }

    fn eye_mark(&self, side: f32, dx: f32, dy: f32) -> V3 {
        let x = EYE_AT.x + dx;
        let y = EYE_AT.y + dy;
        let s = 0.5 - x;
        let h = half_height(s);
        let z = half_width(s) * (1.0 - (y * y) / (h * h)).sqrt() * side;
        self.world(x, y, z + self.lateral(s)) + self.s * (side * 0.004)
    }

    pub fn draw(&self, buf: &mut CellBuffer, cam: &Camera, time: f32) {
        // body
        const NS: usize = 34;
        const NT: usize = 22;
        let mut pp = [V3::ZERO; NS * NT];
        let mut lp = [V3::ZERO; NS * NT];
        let mut cc = [V3::ZERO; NS];
        for i in 0..NS {
            let s = (i as f32 / (NS - 1) as f32).powf(1.25);
            let h = half_height(s);
            let w = half_width(s);
            let lat = self.lateral(s);
            cc[i] = self.world(0.5 - s, 0.0, lat);
            for j in 0..NT {
                let a = j as f32 / NT as f32 * TAU;
                // not quite an ellipse: narrower along the back and the belly
                let ca = a.cos();
                let ly = h * a.sin();
                let lz = w * (if ca < 0.0 { -1.0 } else { 1.0 }) * ca.abs().powf(1.25);
                lp[i * NT + j] = v3(0.5 - s, ly, lz);
                // the eyes stand out from the head, so they show from the front too
                let ex = 0.5 - s - EYE_AT.x;
                let ey = ly - EYE_AT.y;
                let ed = (ex * ex + ey * ey).sqrt() / (EYE_R * 1.7);
                let mut bulge: f32 = 0.0;
                if ed < 1.0 && ca.abs() > 0.3 {
                    let q = 1.0 - ed * ed;
                    bulge = (if ca < 0.0 { -1.0 } else { 1.0 }) * 0.026 * q * q;
                }
                pp[i * NT + j] = self.world(0.5 - s, ly, lz + bulge + lat);
            }
        }
        let light = light_dir();
        let mut vv = [Vtx::default(); NS * NT];
        for i in 0..NS {
            let ia = i.saturating_sub(1);
            let ib = (i + 1).min(NS - 1);
            for j in 0..NT {
                let k = i * NT + j;
                let ja = (j + NT - 1) % NT;
                let jb = (j + 1) % NT;
                let ds = pp[ib * NT + j] - pp[ia * NT + j];
                let da = pp[i * NT + jb] - pp[i * NT + ja];
                let mut n = norm(cross(da, ds), self.f);
                if dot(n, pp[k] - cc[i]) < 0.0 {
                    n = -n;
                }
                if i == 0 {
                    n = self.f;
                }
                let to_cam = norm_y(cam.pos - pp[k]);
                let diff = mx(0.0, dot(n, light));
                let head = mx(0.0, dot(n, to_cam));
                let mut l = 0.3 + 0.5 * diff + 0.3 * head * head;
                // light rippling down from the surface
                l *= 0.82 + 0.36 * vnoise(pp[k].x * 3.1 + time * 0.9, pp[k].y * 2.2 + pp[k].z * 3.1 - time * 0.6);
                let sp = cam.project(pp[k]);
                vv[k] = Vtx { s: sp, lum: mn(l, 1.0) * (0.45 + 0.55 * fog(sp.z)), p: lp[k] };
            }
        }
        for i in 0..(NS - 1) {
            for j in 0..NT {
                let jb = (j + 1) % NT;
                let a = vv[i * NT + j];
                let b = vv[(i + 1) * NT + j];
                let c = vv[i * NT + jb];
                let d = vv[(i + 1) * NT + jb];
                buf.tri(&a, &b, &c, mat::BODY, OID);
                buf.tri(&c, &b, &d, mat::BODY, OID);
            }
        }

        // eyes: one sure mark each, the near one wins the depth test
        for side in [-1.0f32, 1.0] {
            let mut sp = cam.project(self.eye_mark(side, 0.0, 0.0));
            // only when the fish is so small that the eye could fall between cells
            let cols = EYE_R * L * cam.focal * cam.aspect / sp.z;
            if cols > 1.2 {
                continue;
            }
            let (eye_x, eye_y) = self.pupil_offset(side);
            if eye_x != 0.0 || eye_y != 0.0 {
                sp = cam.project(self.eye_mark(side, eye_x, eye_y));
            }
            sp.z -= 0.012;
            buf.plot(sp, b'@', EYE_TINT);
        }
        if self.bite_left > 0.08 {
            let mut mouth = cam.project(self.mouth());
            mouth.z -= 0.035;
            buf.plot(mouth, b'o', DARK);
        }

        let lit: f32 = 0.95;

        // A fin gets about one ray per column it covers, so it reads as a
        // row of strokes at any distance.
        let rays = |s0: f32, s1: f32, y: f32| -> usize {
            let a = cam.project(self.world(0.5 - s0, y, self.lateral(s0)));
            let b = cam.project(self.world(0.5 - s1, y, self.lateral(s1)));
            let d = mx((b.x - a.x).abs(), (b.y - a.y).abs() * 1.5);
            ((d * 0.92) as i64 + 1).clamp(5, 72) as usize
        };

        // dorsal fin: two lobes with a notch between them
        let nd = rays(0.24, 0.81, 0.2);
        for i in 0..nd {
            let u = i as f32 / (nd - 1) as f32;
            let s = 0.24 + 0.57 * u;
            let l1: f32 = if u < 0.52 { (PI * u / 0.52).sin().powf(0.55) * 0.12 } else { 0.0 };
            let l2: f32 = if u > 0.42 { (PI * (u - 0.42) / 0.58).sin().powf(0.6) * 0.15 } else { 0.0 };
            let h = mx(mx(l1, l2), 0.03);
            let lean = 0.03 + 0.2 * u * u;
            let y0 = half_height(s) * 0.9;
            let st = s + h * lean;
            let flutter = 0.012 * (self.phase * 1.3 - 9.0 * u).sin();
            let a = self.world(0.5 - s, y0, self.lateral(s));
            let b = self.world(0.5 - st, y0 + h, self.lateral(st + 0.04) + flutter);
            Fish::ray(buf, cam, a, b, lit);
        }

        // anal fin
        let na = rays(0.60, 0.83, -0.15);
        for i in 0..na {
            let u = i as f32 / (na - 1) as f32;
            let s = 0.60 + 0.23 * u;
            let h = 0.03 + 0.1 * (PI * u).sin().powf(0.6);
            let y0 = -half_height(s) * 0.9;
            let st = s + h * 0.45;
            let a = self.world(0.5 - s, y0, self.lateral(s));
            let b = self.world(0.5 - st, y0 - h, self.lateral(st + 0.04));
            Fish::ray(buf, cam, a, b, lit * 0.8);
        }

        for side in [-1.0f32, 1.0] {
            // pelvic fins
            let ps: f32 = 0.37;
            let pb = v3(0.5 - ps, -half_height(ps) * 0.88, side * half_width(ps) * 0.45);
            for k in 0..6 {
                let u = k as f32 / 5.0;
                let ang = 0.3 + 0.75 * u;
                let len = 0.15 * (1.0 - 0.35 * (u - 0.45).abs() * 2.0);
                let tip = pb + v3(-ang.sin(), -ang.cos(), side * 0.28) * len;
                let a = self.world(pb.x, pb.y, pb.z + self.lateral(ps));
                let b = self.world(tip.x, tip.y, tip.z + self.lateral(0.5 - tip.x));
                Fish::ray(buf, cam, a, b, lit * 0.8);
            }

            // pectoral fins beat like oars
            let qs: f32 = 0.31;
            let hinge = v3(0.5 - qs, -0.22 * half_height(qs), side * half_width(qs) * 0.9);
            let beat = self.pect + if side > 0.0 { 0.0 } else { 2.2 };
            let open = 0.62 + 0.36 * beat.sin() - 0.25 * self.effort;
            let back = norm_y(v3(-1.0, -0.18, 0.0));
            let out = norm_y(v3(0.0, -0.25, side));
            let axis = back * open.cos() + out * open.sin();
            let upv = norm_y(v3(0.2, 1.0, 0.0));
            for k in 0..10 {
                let a = k as f32 / 9.0 * 2.0 - 1.0;
                let phi = 0.8 * a + 0.22 * (beat - 1.3 * a).sin();
                let len = 0.2 * (1.0 - 0.3 * a * a);
                let dir = axis * phi.cos() + upv * phi.sin();
                let tip = hinge + dir * len;
                let lat = self.lateral(qs);
                let p0 = self.world(hinge.x, hinge.y, hinge.z + lat);
                let p1 = self.world(tip.x, tip.y, tip.z + lat);
                Fish::ray(buf, cam, p0, p1, lit);
            }
        }

        // tail fin: a rounded fan that trails the wave of the body
        let nc = 21;
        for k in 0..nc {
            let a = k as f32 / (nc - 1) as f32 * 2.0 - 1.0;
            let phi = 0.82 * a;
            let len = 0.23 * (1.0 - 0.12 * a * a);
            let y0 = half_height(1.0) * 0.9 * a;
            let dx = len * phi.cos();
            let dy = len * phi.sin();
            let p0 = self.world(-0.48, y0, self.lateral(0.98));
            let pm = self.world(-0.48 - dx * 0.5, y0 + dy * 0.5, self.lateral(0.98 + dx * 0.5 + 0.03));
            let p1 = self.world(-0.48 - dx, y0 + dy, self.lateral(0.98 + dx + 0.08));
            Fish::ray3(buf, cam, p0, pm, p1, lit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_eyes_move_right_when_the_fish_faces_the_viewer() {
        let mut fish = Fish::new();
        fish.pos = v3(0.0, 1.2, 2.2);
        fish.f = v3(0.0, 0.0, 1.0);
        fish.u = v3(0.0, 1.0, 0.0);
        fish.s = v3(1.0, 0.0, 0.0);
        fish.follow_viewer(Some((0.9, 0.0)), 1.0);

        let cam = Camera::default();
        for side in [-1.0, 1.0] {
            let (dx, dy) = fish.pupil_offset(side);
            let centered = cam.project(fish.eye_mark(side, 0.0, 0.0));
            let looking = cam.project(fish.eye_mark(side, dx, dy));
            assert!(looking.x > centered.x);
        }
    }
}
