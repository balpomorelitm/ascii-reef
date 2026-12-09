//! Mossy stones and two grazing sea slugs. Positions, paths and occlusion use the reef's world space.
use crate::cellbuffer::CellBuffer;
use crate::core::*;

struct Rock {
    base: V3,
    radius: V3,
    tilt: f32,
}

impl Rock {
    fn draw(&self, buf: &mut CellBuffer, cam: &Camera) {
        let r = self.radius;
        let mut lo = v3(f32::MAX, f32::MAX, 0.0);
        let mut hi = V3::ZERO;
        for x in [-r.x, r.x] {
            for y in [0.0, self.base.y + r.y + r.x * self.tilt.abs()] {
                for z in [-r.z, r.z] {
                    let p = cam.project(v3(self.base.x + x, y, self.base.z + z));
                    lo.x = lo.x.min(p.x);
                    lo.y = lo.y.min(p.y);
                    hi.x = hi.x.max(p.x);
                    hi.y = hi.y.max(p.y);
                }
            }
        }
        // Intersect each cell's viewing ray with a tilted, half-buried ellipsoid.
        // The same intersection supplies the solid depth and the surface texture coordinates.
        let local = |p: V3| v3(p.x / r.x, (p.y - self.tilt * p.x) / r.y, p.z / r.z);
        let eye = local(cam.pos - self.base);
        let c = dot(eye, eye) - 1.0;
        for row in (lo.y.max(0.0) as usize)..(hi.y.ceil() as usize).min(buf.rows) {
            for col in (lo.x.max(0.0) as usize)..(hi.x.ceil() as usize).min(buf.cols) {
                let sx = col as f32 + 0.5;
                let sy = row as f32 + 0.5;
                let dir = v3((sx - cam.cx) / (cam.aspect * cam.focal), (cam.cy - sy) / cam.focal, -1.0);
                let ray = local(dir);
                let a = dot(ray, ray);
                let b = dot(eye, ray);
                let disc = b * b - a * c;
                if disc <= 0.0 {
                    continue;
                }
                let depth = (-b - disc.sqrt()) / a;
                let world = cam.pos + dir * depth;
                if world.y < 0.0 {
                    continue;
                }
                let n = local(world - self.base);
                let grain = vnoise(n.x * 13.0 + n.z * 2.0, n.y * 8.0);
                let moss = smooth(0.28, 0.76, n.y + 0.17 * grain - 0.09 * n.x);
                let light = 0.68 + 0.30 * n.y - 0.17 * n.x + 0.18 * grain;
                let tint = lerp3(rgb(53., 76., 62.), rgb(154., 190., 81.), moss * (0.60 + 0.40 * grain));
                let glyph = if moss > 0.62 {
                    if grain > 0.59 {
                        b'*'
                    } else if grain > 0.38 {
                        b'v'
                    } else {
                        b'+'
                    }
                } else if grain > 0.69 {
                    b'%'
                } else if grain > 0.43 {
                    b':'
                } else {
                    b'.'
                };
                buf.plot(v3(sx, sy, depth), glyph, tint * light);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Pose {
    pos: V3,
    forward: V3,
    trailing: V3,
}

// The two end points are outside the main rock. At either end both lanes
// have the same position AND tangent, so choosing a new lane cannot cause a jump.
fn patrol(center: V3, radius: f32, phase: f32, lane: f32) -> Pose {
    let (s, c) = phase.sin_cos();
    let s2 = (2.0 * phase).sin();
    let tangent = |angle: f32| {
        let (sin2, cos2) = (2. * angle).sin_cos();
        norm(v3(radius * (-angle.sin() + 0.12 * cos2), 0., 0.12 * cos2 + 0.46 * lane * sin2), v3(1., 0., 0.))
    };
    // Blend out the tail's lag at the junction where either lane may follow.
    let lag = 0.10 * smooth(0., 0.25, s.abs());
    Pose {
        pos: center + v3(radius * (c + 0.06 * s2), 0.0, 0.06 * s2 + 0.46 * lane * s * s),
        forward: tangent(phase),
        trailing: tangent(phase - lag),
    }
}

struct Walk {
    phase: f32,
    lane: f32,
    period: f32,
}

impl Walk {
    fn step(&mut self, h: f32, rng: &mut Rng) -> bool {
        let before = self.phase;
        self.phase += h * TAU / self.period;
        let finished = self.phase >= TAU;
        if finished || (before < PI && self.phase >= PI) {
            if rng.uni() < 0.80 {
                self.lane = -self.lane;
            }
            if finished {
                self.phase -= TAU;
            }
        }
        finished
    }
}

pub(crate) struct Seabed {
    rocks: [Rock; 2],
    center: V3,
    radius: f32,
    resident: Walk,
    visitor: Walk,
    hidden_for: f32,
    rng: Rng,
}

impl Seabed {
    pub(crate) fn new(view_width: f32, seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0xdb72_a495_3d80_61e4);
        let radius = (view_width * 0.13).clamp(0.36, 0.56);
        let center = v3((view_width * 0.35 - radius - 0.26).max(0.15), 0., 0.90);
        let right_gate = center.x + radius;
        Self {
            rocks: [
                Rock { base: center + v3(-0.025, -0.055, 0.0), radius: v3(radius * 0.64, 0.255, 0.17), tilt: 0.14 },
                Rock {
                    base: v3(right_gate * 0.88, -0.035, center.z + 0.68),
                    radius: v3(radius * 0.39, 0.235, 0.10),
                    tilt: -0.12,
                },
            ],
            center,
            radius,
            resident: Walk { phase: rng.range(0.0, TAU), lane: -1., period: rng.range(26., 38.) },
            visitor: Walk { phase: 0., lane: -1., period: rng.range(20., 40.) },
            hidden_for: rng.range(60., 180.),
            rng,
        }
    }

    pub(crate) fn step(&mut self, h: f32) {
        if self.resident.step(h, &mut self.rng) {
            self.resident.period = self.rng.range(26., 38.);
        }
        if self.hidden_for > 0.0 {
            self.hidden_for = (self.hidden_for - h).max(0.0);
        } else if self.visitor.step(h, &mut self.rng) {
            // A complete excursion starts and ends inside the same sheltered sightline.
            self.visitor.phase = 0.0;
            self.visitor.period = self.rng.range(20., 40.);
            self.hidden_for = self.rng.range(60., 180.);
        }
    }

    fn visitor_pose(&self) -> Pose {
        let inset = self.radius * 0.09;
        patrol(self.center + v3(inset, 0., 0.09), self.radius - inset, self.visitor.phase, self.visitor.lane)
    }

    pub(crate) fn draw(&self, buf: &mut CellBuffer, cam: &Camera, time: f32) {
        for rock in &self.rocks {
            rock.draw(buf, cam);
        }
        let pose = patrol(self.center, self.radius, self.resident.phase, self.resident.lane);
        draw_slug(buf, cam, pose, false, time);
        if self.hidden_for == 0.0 {
            draw_slug(buf, cam, self.visitor_pose(), true, time);
        }
    }
}

// A convex patch on a slug. Radii are in world units so the animals keep
// their proportions as the camera moves and the character size changes.
fn patch(buf: &mut CellBuffer, cam: &Camera, center: V3, w: f32, h: f32, tint: V3, glyph: u8) {
    let p = cam.project(center);
    let k = cam.focal / p.z;
    let (rx, ry) = (k * cam.aspect * w, k * h);
    for y in ((p.y - ry).max(0.) as usize)..((p.y + ry).ceil() as usize).min(buf.rows) {
        for x in ((p.x - rx).max(0.) as usize)..((p.x + rx).ceil() as usize).min(buf.cols) {
            let u = (x as f32 + 0.5 - p.x) / rx;
            let v = (y as f32 + 0.5 - p.y) / ry;
            let d = 1.0 - u * u - v * v;
            if d >= 0.0 {
                buf.plot(v3(x as f32, y as f32, p.z - w * d.sqrt()), glyph, tint * (0.90 - 0.10 * v));
            }
        }
    }
}

fn draw_slug(buf: &mut CellBuffer, cam: &Camera, pose: Pose, visitor: bool, time: f32) {
    let scale = if visitor { 0.70 } else { 1.0 };
    let side = v3(-pose.forward.z, 0., pose.forward.x);
    let at = |along: f32, y: f32, across: f32| {
        let heading = lerp3(pose.forward, pose.trailing, smooth(0.08, -0.14, along));
        pose.pos + (heading * along + v3(0., y, 0.) + side * across) * scale
    };
    let ivory = rgb(246., 237., 200.);
    let tips = if visitor { rgb(255., 181., 185.) } else { rgb(190., 111., 250.) };
    let leaf = if visitor { rgb(207., 231., 94.) } else { rgb(149., 222., 63.) };
    let edge = if visitor { rgb(253., 239., 151.) } else { rgb(90., 218., 173.) };

    // The tapering foot stays in contact with the sand. Short overlapping
    // patches also foreshorten naturally as the animal rounds a stone.
    for i in 0..9 {
        let t = i as f32 / 8.0;
        let r = lerp(0.009, 0.042, t.sqrt());
        let tint = lerp3(edge * 0.72, ivory, t);
        patch(buf, cam, at(lerp(-0.146, 0.078, t), r * 0.52, 0.), r * scale, r * 0.52 * scale, tint, b'~');
    }
    // Stagger the rows so a turn reveals the fan around the back. The leaf tips
    // follow the body's undulation with a small delay towards the tail.
    for side_sign in [-1.0, 1.0] {
        for i in 0..4 {
            let t = i as f32 / 3.0;
            let along = -0.100 + t * 0.151 + side_sign * 0.008;
            let fan = (PI * (0.13 + 0.75 * t)).sin();
            let reach = (0.054 + 0.075 * fan + side_sign * 0.012) * if visitor { 1.13 } else { 1. };
            let wave = (time * 1.6 - 2.3 * t + side_sign * 0.6).sin() * 0.006;
            let tip = at(along - 0.067 + 0.05 * t + wave, reach + 0.017, side_sign * (0.032 + 0.036 * fan));
            let base = at(along + 0.006, 0.026, side_sign * 0.012);
            let a = cam.project(base);
            let b = cam.project(tip);
            let width = cam.focal * cam.aspect / b.z * scale * if visitor { 0.014 } else { 0.022 };
            // The blade widens halfway up and tapers to a separately coloured cap.
            for row in (b.y.floor().max(0.) as usize)..(a.y.ceil() as usize).min(buf.rows) {
                let u = clamp01((a.y - row as f32 - 0.5) / (a.y - b.y).max(0.01));
                let mid = lerp3(a, b, u);
                let half = (width * (PI * u).sin()).max(0.46);
                let left = ((mid.x - half - 0.5).ceil().max(0.) as usize).min(buf.cols);
                let stop = ((mid.x + half + 0.5).floor().max(0.) as usize).min(buf.cols);
                for x in left..stop {
                    let rim = x as f32 + 0.5 < mid.x - half * 0.35;
                    let (glyph, tint) = if rim { (b'/', edge) } else { (b'v', leaf * (0.76 + 0.24 * u)) };
                    buf.plot(v3(x as f32, row as f32, mid.z - 0.008 * scale), glyph, tint);
                }
            }
            buf.plot(v3(b.x, b.y, b.z - 0.010 * scale), b'^', tips);
        }
    }
    patch(buf, cam, at(0.096, 0.040, 0.), 0.045 * scale, 0.038 * scale, ivory, b':');
    for sign in [-1.0, 1.0] {
        let eye = at(0.116, 0.051, sign * 0.035) + v3(0., 0., scale * 0.020);
        buf.plot(cam.project(eye), b'o', rgb(196., 171., 185.));
        let root = at(0.10, 0.065, sign * 0.019);
        let bend = at(0.127, 0.099, sign * 0.036);
        let tip = at(0.151, 0.13 + 0.006 * (time * 1.6 + sign).sin(), sign * 0.049);
        buf.stroke(cam.project(root), cam.project(bend), ivory, 0);
        buf.stroke(cam.project(bend), cam.project(tip), if visitor { ivory } else { tips }, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cellbuffer::mat;

    #[test]
    fn both_paths_meet_smoothly_outside_the_stone() {
        for gate in [0., PI, TAU] {
            let a = patrol(V3::ZERO, 0.55, gate, -1.);
            let b = patrol(V3::ZERO, 0.55, gate, 1.);
            assert!(length(a.pos - b.pos) < 0.0001);
            assert!(length(a.forward - b.forward) < 0.0001);
            assert!(a.pos.x.abs() > 0.50);
        }
    }

    #[test]
    fn front_and_back_walks_share_pixels_with_the_solid_rock() {
        let bed = Seabed::new(4.2, 8);
        let cam = Camera { cx: 107., cy: 69., focal: 143., ..Camera::default() };
        let mut rock = CellBuffer::new(214, 100);
        bed.rocks[0].draw(&mut rock, &cam);
        for lane in [-1., 1.] {
            let mut slug = CellBuffer::new(214, 100);
            let mut partial = false;
            let mut across_face = false;
            for index in 0..60 {
                slug.clear();
                let pose = patrol(bed.center, bed.radius, index as f32 * PI / 60., lane);
                draw_slug(&mut slug, &cam, pose, false, 1.);
                let mut obscured = 0;
                let mut visible = 0;
                for i in 0..slug.count {
                    if slug.mat[i] == mat::EMPTY {
                        continue;
                    }
                    if slug.depth[i] < rock.depth[i] {
                        visible += 1;
                        across_face |= rock.mat[i] != mat::EMPTY;
                    } else {
                        obscured += 1;
                    }
                }
                partial |= visible > 2 && obscured > 2;
            }
            if lane < 0. {
                assert!(partial);
            } else {
                assert!(across_face);
            }
        }
    }

    #[test]
    fn visits_last_one_excursion_and_start_and_finish_out_of_sight() {
        let mut bed = Seabed::new(4.2, 5);
        let gate = bed.visitor_pose().pos;
        let cam = Camera { cx: 107., cy: 69., focal: 143., ..Camera::default() };
        for eye_x in [-0.22, 0.22] {
            let mut cam = cam;
            cam.pos.x = eye_x;
            let mut buf = CellBuffer::new(214, 100);
            bed.rocks[1].draw(&mut buf, &cam);
            let rocks = buf.depth.clone();
            draw_slug(&mut buf, &cam, bed.visitor_pose(), true, 0.);
            assert!(rocks == buf.depth, "visitor must be in cover when toggled");
        }
        for _ in 0..3 {
            assert!((60.0..=180.).contains(&bed.hidden_for));
            while bed.hidden_for > 0. {
                bed.step(1. / 60.);
            }
            assert!(length(bed.visitor_pose().pos - gate) < 0.001);
            let mut elapsed = 0;
            while bed.hidden_for == 0. && elapsed <= 41 * 60 {
                bed.step(1. / 60.);
                elapsed += 1;
            }
            assert!((20 * 60..=40 * 60 + 1).contains(&elapsed));
            assert!(length(bed.visitor_pose().pos - gate) < 0.001);
        }
    }
}
