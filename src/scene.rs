//! Port of parity/swift/Scene.swift: everything in the water, and the
//! pass that turns it into characters.

use crate::anemone::{self, Anemone};
use crate::cellbuffer::{mat, rim_glyph, stroke_glyph, CellBuffer};
use crate::core::*;
use crate::fish::{self, Fish, SwimBounds};
use crate::seabed::Seabed;

const FOOD_DEPTH: f32 = 0.65;

#[derive(Clone, Copy)]
struct Snow {
    p: V3,
    ph: f32,
    sp: f32,
    drift: f32,
}

#[derive(Clone, Copy)]
struct Bubble {
    p: V3,
    v: f32,
    ph: f32,
    size: f32,
    delay: f32,
}

struct Food {
    p: V3,
    settled_x: f32,
    sink: f32,
    delay: f32,
}

#[derive(Default)]
struct Viewer {
    motion: Option<(f32, f32)>,
    pinch: Option<(f32, f32)>,
    startle: bool,
    food_x: Option<f32>,
    motion_time: f32,
    greeted_this_visit: bool,
    next_greeting: f32,
    familiarity: u8,
}

struct Coral {
    segs: Vec<(V3, V3)>,
    tips: Vec<V3>,
    ph: f32,
    tint: V3,
}

struct Kelp {
    root: V3,
    height: f32,
    lean: f32,
    phase: f32,
}

pub struct ReefScene {
    pub cols: usize,
    pub rows: usize,
    pub buf: CellBuffer,
    pub cam: Camera,
    pub time: f32,
    pub show_hud: bool,

    pub fish: Fish,
    pub anemone: Anemone,
    pub char_count: usize,

    /// rgb + glyph index (0 = nothing, otherwise ASCII code - 32), one per cell
    pub cells: Vec<u8>,
    /// soft light around the characters, rgba per cell
    pub glow: Vec<u8>,

    rng: Rng,
    snow: Vec<Snow>,
    bubbles: Vec<Bubble>,
    food: Vec<Food>,
    corals: Vec<Coral>,
    kelp: Vec<Kelp>,
    seabed: Seabed,
    next_burst: f32,
    acc: f32,
    vis_w: f32,
    top_y: f32,
    bounds: SwimBounds,
    viewer: Viewer,
    hud_origin: (usize, usize),
    glow_a: Vec<V3>,
    glow_b: Vec<V3>,
}

impl ReefScene {
    pub fn new(cols: usize, rows: usize, cell_aspect: f32, seed: u64) -> ReefScene {
        Self::with_view(cols, rows, cell_aspect, seed, None)
    }

    /// One reef spanning adjacent displays, with the lower display starting at `seam_row`.
    pub fn new_spanning(cols: usize, rows: usize, cell_aspect: f32, seed: u64, seam_row: f32) -> ReefScene {
        Self::with_view(cols, rows, cell_aspect, seed, Some(seam_row))
    }

    fn with_view(cols: usize, rows: usize, cell_aspect: f32, seed: u64, seam_row: Option<f32>) -> ReefScene {
        let cols = cols.max(8);
        let rows = rows.max(4);
        let seam_row = seam_row.filter(|&row| (1.0..=rows as f32 - 1.0).contains(&row));
        let mut rng = Rng::new(seed);
        let mut cam = Camera::default();

        // Fit the view: a landscape screen shows more water to the sides,
        // a portrait one more water above.
        let grid_aspect = cols as f32 / (rows as f32 * cell_aspect);
        let landscape = grid_aspect >= 2.5 / 2.35;
        let (vis_w, vis_h, horizon) = if let Some(seam) = seam_row {
            // Preserve the apparent scale of the lower display and extend the water above it.
            let lower_rows = rows as f32 - seam;
            let lower_aspect = grid_aspect * rows as f32 / lower_rows;
            let lower_h = mx(2.35, 2.5 / lower_aspect);
            let vis_h = lower_h * rows as f32 / lower_rows;
            let horizon = (seam + lower_rows * (0.76 - cam.pos.y / lower_h)) / rows as f32;
            (vis_h * grid_aspect, vis_h, horizon)
        } else if landscape {
            let vis_h: f32 = 2.35;
            (vis_h * grid_aspect, vis_h, 0.69)
        } else {
            let vis_w: f32 = 2.5;
            (vis_w, vis_w / grid_aspect, 0.74)
        };
        cam.aspect = cell_aspect;
        cam.focal = rows as f32 * cam.pos.z / vis_h;
        cam.cx = cols as f32 / 2.0;
        cam.cy = rows as f32 * horizon;
        let top_y = cam.pos.y + horizon * vis_h;
        let seam_height = seam_row.map(|row| cam.pos.y + (cam.cy - row) * cam.pos.z / cam.focal);

        let rx = clampf(vis_w * 0.24, 0.7, 1.1);
        let anemone = Anemone::new(rx, 0.7, (36.0 * rx / 0.9) as usize, &mut rng);
        let bounds = SwimBounds {
            half_w: mn(vis_w * 0.5, 3.8),
            top: if seam_row.is_some() { top_y } else { mn(top_y, 3.6) },
            eye: cam.pos,
            y_lo: 0.75,
            z_lo: -0.7,
            z_hi: 1.1,
            home: rx,
        };

        let mut snow = Vec::new();
        for _ in 0..((70.0 * mx(vis_w, vis_h) / 2.7) as usize) {
            let x = rng.range(-vis_w, vis_w);
            let y = rng.range(0.05, top_y + 0.3);
            let z = rng.range(-3.0, 3.2);
            let ph = rng.range(0.0, TAU);
            let sp = rng.range(0.4, 1.6);
            let drift = rng.range(0.6, 1.4);
            snow.push(Snow { p: v3(x, y, z), ph, sp, drift });
        }

        // a few sea fans beside the anemone
        let spots: &[f32] = if landscape { &[-1.0, 1.0, -1.75] } else { &[-1.0, 1.0] };
        let mut corals = Vec::new();
        for &side in spots {
            let x = side * (rx + rng.range(0.45, 0.8));
            if x.abs() > vis_w * 0.5 + 0.2 {
                continue;
            }
            let z = rng.range(-0.3, 0.3);
            let height = rng.range(0.42, 0.66);
            corals.push(make_coral(&mut rng, v3(x, 0.0, z), height));
        }

        let mut kelp = Vec::new();
        if let Some(seam) = seam_row {
            let reach = seam - mn(rows as f32 * 0.045, (rows as f32 - seam) * 0.12);
            for (i, (x, fraction)) in
                [(-0.79, 0.75), (-0.68, 1.0), (-0.58, 0.85), (0.56, 0.82), (0.67, 1.0), (0.78, 0.73)]
                    .into_iter()
                    .enumerate()
            {
                let root = v3(x * vis_w * 0.5, 0.02, -0.15 - (i % 3) as f32 * 0.37);
                let top = cam.pos.y + (cam.cy - reach) * (cam.pos.z - root.z) / cam.focal;
                kelp.push(Kelp {
                    root,
                    height: (top - root.y) * fraction,
                    lean: if i % 2 == 0 { 0.16 } else { -0.19 },
                    phase: i as f32 * 1.65,
                });
            }
        }

        let n = cols * rows;
        let mut scene = ReefScene {
            cols,
            rows,
            buf: CellBuffer::new(cols, rows),
            cam,
            time: 0.0,
            show_hud: true,
            fish: Fish::new(),
            anemone,
            char_count: 0,
            cells: vec![0; n * 4],
            glow: vec![0; n * 4],
            rng,
            snow,
            bubbles: Vec::new(),
            food: Vec::new(),
            corals,
            kelp,
            seabed: Seabed::new(vis_w, seed),
            next_burst: 5.0,
            acc: 0.0,
            vis_w,
            top_y,
            bounds,
            viewer: Viewer::default(),
            hud_origin: (0, 0),
            glow_a: vec![V3::ZERO; n],
            glow_b: vec![V3::ZERO; n],
        };
        scene.fish.pos = v3(rx * 0.9, 1.5, 0.6);
        if let Some(height) = seam_height {
            scene.fish.pos.y = mn(1.5, lerp(bounds.y_lo, height, 0.45));
            scene.fish.set_swim_seam(height);
        }
        // let the arms settle before the first frame
        for _ in 0..90 {
            scene.tick(1.0 / 60.0);
        }
        scene
    }

    /// Place the status line relative to the top left of a display inside the shared reef.
    pub fn set_hud_origin(&mut self, column: usize, row: usize) {
        self.hud_origin = (column, row);
    }

    // simulation

    /// Set the viewer's position from -1 to 1 on each axis, positive right and down.
    /// A startle is a one-shot event held until the next simulation tick.
    pub fn set_viewer_motion(&mut self, position: Option<(f32, f32)>, startle: bool) {
        self.viewer.motion = Self::viewer_position(position);
        self.viewer.startle |= startle;
    }

    /// Look towards the held pinch, using the same screen coordinates as viewer motion.
    pub fn show_pinched_hand(&mut self, position: Option<(f32, f32)>) {
        self.viewer.pinch = Self::viewer_position(position);
    }

    /// Drop a small portion of food from the top of the view at horizontal screen position `x`.
    pub fn offer_food(&mut self, x: f32) {
        if x.is_finite() {
            self.viewer.food_x = Some(x.clamp(-1.0, 1.0));
        }
    }

    fn viewer_position(position: Option<(f32, f32)>) -> Option<(f32, f32)> {
        position.filter(|(x, y)| x.is_finite() && y.is_finite()).map(|(x, y)| (x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0)))
    }

    fn drop_food(&mut self, x: f32) {
        let z = FOOD_DEPTH;
        let scale = (self.cam.pos.z - z) / self.cam.focal;
        let left = self.cam.pos.x + x * self.cam.cx * scale * 0.87 / self.cam.aspect;
        let top = self.cam.pos.y + (self.cam.cy - mn(3.0, self.rows as f32 * 0.12)) * scale;
        for (offset, delay, sink) in [(-0.095, 0.0, 0.31), (0.07, 0.23, 0.29), (0.0, 0.46, 0.27)] {
            let p = v3(left + offset, top, z);
            let settled_x = self.bounds.fit(p, 0.58).x;
            self.food.push(Food { p, settled_x, delay, sink });
        }
    }

    fn update_viewer(&mut self, h: f32) {
        let food_x = self.viewer.food_x.take();
        let startled = std::mem::take(&mut self.viewer.startle);
        if startled {
            self.fish.startle(self.viewer.motion, &self.bounds);
            self.viewer.motion_time = 0.0;
            self.viewer.next_greeting = mx(self.viewer.next_greeting, self.time + 3.0);
        } else if let Some(x) = food_x.filter(|_| self.food.is_empty()) {
            self.drop_food(x);
        }

        let mut gaze = self.viewer.pinch.or(self.viewer.motion);
        if let Some(flake) = self.food.iter().find(|flake| flake.delay <= 0.0) {
            self.fish.seek_food(flake.p);
            let screen = self.cam.project(flake.p);
            gaze = Self::viewer_position(Some((screen.x / self.cam.cx - 1.0, screen.y / self.rows as f32 * 2.0 - 1.0)));
        } else {
            self.fish.finish_feeding(&self.bounds);
        }
        self.fish.follow_viewer(gaze, h);

        if let Some((x, _)) = self.viewer.motion.filter(|_| !startled) {
            self.viewer.motion_time += h;
            let familiarity = self.viewer.familiarity as f32 / 4.0;
            let attentive = self.viewer.motion_time >= lerp(0.36, 0.22, familiarity);
            if attentive
                && !self.viewer.greeted_this_visit
                && self.viewer.pinch.is_none()
                && self.food.is_empty()
                && self.time >= self.viewer.next_greeting
                && self.fish.greet(x, familiarity, &self.bounds)
            {
                self.viewer.greeted_this_visit = true;
                self.viewer.next_greeting = self.time + lerp(9.0, 5.0, familiarity);
            }
        } else {
            self.viewer.motion_time = 0.0;
            self.viewer.greeted_this_visit = false;
        }
    }

    fn update_food(&mut self, h: f32) {
        if self.food.is_empty() {
            return;
        }
        // Tall views show more water above the fish. Let the flakes sink through that space sooner.
        let ceiling = self.bounds.fit(v3(0.0, self.bounds.top, FOOD_DEPTH), 0.0).y + 0.4;
        let mut bit = false;
        self.food.retain_mut(|flake| {
            if flake.delay > 0.0 {
                flake.delay -= h;
                return true;
            }
            flake.p.x += (flake.settled_x - flake.p.x) * h * 0.85;
            flake.p.y -= (flake.sink + mx(0.0, flake.p.y - ceiling) * 0.85) * h;
            if self.fish.bite(flake.p) {
                bit = true;
                return false;
            }
            flake.p.y > 0.4
        });
        if bit {
            self.bubbles.push(Bubble { p: self.fish.mouth(), v: 0.48, ph: PI * 0.5, size: 0.42, delay: 0.0 });
        }
    }

    pub fn advance(&mut self, dt: f32) {
        self.acc += mn(mx(dt, 0.0), 0.1);
        let h: f32 = 1.0 / 60.0;
        while self.acc >= h {
            self.acc -= h;
            self.tick(h);
        }
    }

    fn tick(&mut self, h: f32) {
        self.time += h;
        let time = self.time;
        self.update_viewer(h);
        let greeting = self.fish.is_greeting();
        self.fish.update(h, time, &mut self.rng, &self.bounds);
        if greeting && self.fish.is_gazing() {
            self.viewer.familiarity = (self.viewer.familiarity + 1).min(4);
            self.bubbles.push(Bubble { p: self.fish.mouth(), v: 0.4, ph: 0.0, size: 0.38, delay: 0.18 });
        }
        self.update_food(h);
        self.anemone.step(time, &self.fish);
        self.seabed.step(h);

        let (vis_w, top_y) = (self.vis_w, self.top_y);
        for s in self.snow.iter_mut() {
            s.p.x += (0.03 * s.drift + 0.015 * (time * 0.2 + s.ph).sin()) * h;
            s.p.y += (-0.012 + 0.01 * (time * 0.31 + s.ph * 2.0).sin()) * h;
            if s.p.x > vis_w {
                s.p.x -= 2.0 * vis_w;
            }
            if s.p.y < 0.03 {
                s.p.y = top_y + 0.3;
            }
        }

        if time >= self.next_burst {
            let rng = &mut self.rng;
            self.next_burst = time + rng.range(6.0, 15.0);
            let ox = rng.range(-self.bounds.half_w, self.bounds.half_w) * 0.9;
            let oz = rng.range(-0.6, 1.4);
            let o = v3(ox, 0.05, oz);
            let mut delay: f32 = 0.0;
            for _ in 0..(4 + rng.int(6)) {
                let dx = rng.range(-0.05, 0.05);
                let dz = rng.range(-0.05, 0.05);
                let v = rng.range(0.28, 0.5);
                let ph = rng.range(0.0, TAU);
                let size = rng.range(0.15, 0.8);
                self.bubbles.push(Bubble { p: o + v3(dx, 0.0, dz), v, ph, size, delay });
                delay += rng.range(0.1, 0.45);
            }
        }
        let mut k = 0;
        while k < self.bubbles.len() {
            let b = &mut self.bubbles[k];
            if b.delay > 0.0 {
                b.delay -= h;
            } else {
                b.p.y += b.v * h;
                b.p.x += 0.07 * (time * 3.1 + b.ph).sin() * h;
                b.size += 0.06 * h;
            }
            if b.p.y > top_y + 0.3 {
                self.bubbles.remove(k);
            } else {
                k += 1;
            }
        }
    }

    // drawing

    pub fn render(&mut self) {
        // the eye drifts a little, enough for the layers to slide over each other
        self.cam.pos.x = 0.22 * (self.time * 0.045).sin();
        self.cam.pos.y = 0.45 + 0.03 * (self.time * 0.037).sin();

        self.buf.clear();
        self.seabed.draw(&mut self.buf, &self.cam, self.time);
        self.anemone.draw(&mut self.buf, &self.cam);
        self.fish.draw(&mut self.buf, &self.cam, self.time);
        self.draw_corals();
        self.draw_kelp();
        self.draw_particles();
        self.resolve();
        if self.show_hud {
            self.draw_hud();
        }
        self.pack();
    }

    fn draw_corals(&mut self) {
        let time = self.time;
        let cam = &self.cam;
        let buf = &mut self.buf;
        for c in &self.corals {
            for &(a0, b0) in &c.segs {
                let sa = 0.05 * a0.y * (time * 0.6 + c.ph + a0.y * 2.0).sin();
                let sb = 0.05 * b0.y * (time * 0.6 + c.ph + b0.y * 2.0).sin();
                let a = cam.project(a0 + v3(sa, 0.0, 0.0));
                let b = cam.project(b0 + v3(sb, 0.0, 0.0));
                let lit = (0.35 + 0.9 * b0.y) * fog(b.z);
                buf.stroke(a, b, c.tint * mn(lit, 0.85), 0);
            }
            for (i, &t) in c.tips.iter().enumerate() {
                let st = 0.05 * t.y * (time * 0.6 + c.ph + t.y * 2.0).sin();
                let p = cam.project(t + v3(st, 0.02, 0.0));
                let lit = mn((0.5 + 0.9 * t.y) * fog(p.z), 1.0);
                buf.plot(v3(p.x, p.y, p.z - 0.01), if i % 3 == 0 { b'o' } else { b'*' }, c.tint * lit);
            }
        }
    }

    fn draw_kelp(&mut self) {
        let cam = &self.cam;
        let buf = &mut self.buf;
        let time = self.time;
        for stalk in &self.kelp {
            let point = |u: f32| {
                let sweep = 0.13 * (time * 0.82 + stalk.phase - 3.0 * u).sin();
                stalk.root + v3((stalk.lean + sweep) * u * u, stalk.height * u, 0.08 * u * u)
            };
            let mut previous = cam.project(stalk.root);
            for i in 1..=16 {
                let u = i as f32 / 16.0;
                let at = point(u);
                let screen = cam.project(at);
                let color = lerp3(rgb(30.0, 83.0, 75.0), rgb(95.0, 170.0, 142.0), u) * fog(screen.z);
                buf.stroke(previous, screen, color, 0);
                previous = screen;
                if i % 2 == 0 && i < 15 {
                    let direction = if i % 4 == 0 { 1.0 } else { -1.0 };
                    let width = 0.29 * (PI * u).sin() * direction;
                    let bend = cam.project(at + v3(width * 0.58, 0.09, 0.02));
                    let tip = cam.project(at + v3(width, 0.20, 0.05));
                    buf.stroke(screen, bend, color * 0.92, 0);
                    buf.stroke(bend, tip, color, 0);
                }
            }
        }
    }

    fn draw_particles(&mut self) {
        let time = self.time;
        let cam = &self.cam;
        let buf = &mut self.buf;
        let blue = rgb(104.0, 160.0, 250.0);
        for s in &self.snow {
            let p = cam.project(s.p);
            if p.z < 0.6 {
                continue;
            }
            let w = 0.5 + 0.5 * (time * s.sp + s.ph).sin();
            let b = 0.3 + 0.7 * w * w;
            let g = if b < 0.5 {
                b'.'
            } else if b < 0.8 {
                b'+'
            } else {
                b'*'
            };
            buf.plot(p, g, blue * (b * (0.45 + 0.55 * fog(p.z))));
        }
        let pale = rgb(170.0, 214.0, 255.0);
        for b in self.bubbles.iter().filter(|b| b.delay <= 0.0) {
            let p = cam.project(b.p);
            if p.z < 0.6 {
                continue;
            }
            let g = if b.size < 0.4 {
                b'.'
            } else if b.size < 0.75 {
                b'o'
            } else {
                b'O'
            };
            buf.plot(p, g, pale * (0.85 * fog(p.z)));
        }
        for flake in self.food.iter().filter(|flake| flake.delay <= 0.0) {
            let p = cam.project(flake.p);
            let blink = 0.88 + 0.12 * (self.time * 4.0 + flake.settled_x * 6.0).sin();
            buf.plot(p, b'*', rgb(255.0, 206.0, 102.0) * blink);
        }
    }

    /// What shows through where nothing was drawn: shafts of light and the
    /// dotted sand.
    #[inline(always)]
    fn background(&self, c: usize, r: usize) -> (u8, V3) {
        let cam = &self.cam;
        let time = self.time;
        let dr = r as f32 + 0.5 - cam.cy;
        if dr > 0.6 && (c & 1) == 0 {
            let zd = cam.focal * cam.pos.y / dr;
            if zd < 24.0 {
                let wx = cam.pos.x + (c as f32 + 0.5 - cam.cx) / (cam.focal * cam.aspect) * zd;
                let wz = cam.pos.z - zd;
                let mut b = 0.2 + 0.8 * vnoise(wx * 1.25 + time * 0.07, wz * 1.25 - time * 0.05);
                b *= smooth(24.0, 8.0, zd);
                // it is dark under the anemone
                let ex = wx / (self.anemone.rx * 1.25);
                let ez = wz / 1.0;
                b *= 0.15 + 0.85 * smooth(0.45, 1.25, (ex * ex + ez * ez).sqrt());
                if b > 0.1 {
                    let g = if b > 0.52 { b':' } else { b'.' };
                    return (g, v3(0.56, 0.58, 0.68) * (0.3 + 0.55 * b));
                }
            }
        }

        // light falls in slanted lanes; the dashes on a lane creep downwards
        let lane = (c + r) as i64;
        if lane % 3 == 0 {
            let band = vnoise(lane as f32 * 0.042 + time * 0.025, 3.7);
            let mut inten = mx(0.0, band - 0.56) / 0.44;
            inten *= smooth(cam.cy + 8.0, cam.cy - 14.0, r as f32);
            if inten > 0.04 {
                let shift = (time * 1.3) as i64;
                if hash01(lane, (r as i64 - shift) >> 2) < 0.5 {
                    return (b'/', v3(0.30, 0.37, 0.52) * (0.22 + 0.7 * inten));
                }
            }
        }
        (0, V3::ZERO)
    }

    fn resolve(&mut self) {
        let mut n = 0;
        let arm_n = anemone::RAMP.len() as f32;
        let body_n = fish::RAMP.len() as f32;
        let left_gaze = self.fish.pupil_offset(-1.0);
        let right_gaze = self.fish.pupil_offset(1.0);
        for r in 0..self.rows {
            for c in 0..self.cols {
                let i = r * self.cols + c;
                match self.buf.mat[i] {
                    mat::EMPTY => {
                        let (g, col) = self.background(c, r);
                        self.buf.glyph[i] = g;
                        self.buf.color[i] = col;
                    }
                    mat::DIRECT => {
                        n += 1;
                    }
                    mat::BODY => {
                        n += 1;
                        let l = self.buf.lum[i];
                        let local = self.buf.par[i];
                        let gaze = if local.z < 0.0 { left_gaze } else { right_gaze };
                        let (base, mark) = fish::skin_with_gaze(local, gaze);
                        let (g, col) = match mark {
                            // the dark edge of a bar
                            3 => (b'|', base * (0.45 + 0.5 * l)),
                            4 => (b'_', base * (0.5 + 0.5 * l)),
                            2 => (b'@', base),
                            1 => (b'0', base * mn(1.0, 0.6 + 0.6 * l)),
                            _ => {
                                let e = self.buf.rim(c, r);
                                if e.edge && l < 0.5 {
                                    (rim_glyph(e.gx, e.gy, true), base * (0.3 + 0.6 * l))
                                } else {
                                    let k = ((l.powf(0.85) * body_n) as usize).min(fish::RAMP.len() - 1);
                                    (fish::RAMP[k], base * (0.36 + 0.7 * l))
                                }
                            }
                        };
                        self.buf.glyph[i] = g;
                        self.buf.color[i] = col;
                    }
                    mat::ARM => {
                        let l = self.buf.lum[i];
                        let e = self.buf.rim(c, r);
                        if e.edge {
                            n += 1;
                            let p = self.buf.par[i];
                            let g = if e.gx.abs() + e.gy.abs() < 0.5 {
                                stroke_glyph(p.y, p.z)
                            } else {
                                rim_glyph(e.gx, e.gy, false)
                            };
                            let lb = mx(l, 0.17);
                            self.buf.glyph[i] = g;
                            self.buf.color[i] =
                                lerp3(anemone::DIM_TINT, anemone::TIP_TINT, smooth(0.15, 0.7, lb)) * (0.3 + 0.7 * lb);
                        } else if l < 0.09 {
                            self.buf.glyph[i] = 0;
                            self.buf.color[i] = V3::ZERO;
                        } else {
                            n += 1;
                            let k = ((l.powf(0.8) * arm_n) as usize).min(anemone::RAMP.len() - 1);
                            self.buf.glyph[i] = anemone::RAMP[k];
                            self.buf.color[i] =
                                lerp3(anemone::DIM_TINT, anemone::TIP_TINT, smooth(0.1, 0.65, l)) * (0.3 + 0.72 * l);
                        }
                    }
                    _ => {}
                }
            }
        }
        self.char_count = n;
    }

    /// The status line, `tail 1.3 Hz   speed 0.46   chars 3995`.
    pub fn hud_text(&self) -> String {
        format!("tail {:.1} Hz   speed {:.2}   chars {}", self.fish.hz as f64, self.fish.speed as f64, self.char_count)
    }

    fn draw_hud(&mut self) {
        let (left, top) = self.hud_origin;
        if self.rows.saturating_sub(top) <= 24 || self.cols.saturating_sub(left) <= 60 {
            return;
        }
        let text = self.hud_text();
        let row = top + 2;
        let tint = v3(0.50, 0.55, 0.63);
        for (col, b) in (left + 4..self.cols - 1).zip(text.bytes()) {
            let i = row * self.cols + col;
            self.buf.glyph[i] = if b == 32 { 0 } else { b };
            self.buf.color[i] = tint;
        }
    }

    fn pack(&mut self) {
        let n = self.cols * self.rows;
        for i in 0..n {
            let g = self.buf.glyph[i];
            let c = self.buf.color[i];
            self.cells[i * 4] = (clamp01(c.x) * 255.0) as u8;
            self.cells[i * 4 + 1] = (clamp01(c.y) * 255.0) as u8;
            self.cells[i * 4 + 2] = (clamp01(c.z) * 255.0) as u8;
            self.cells[i * 4 + 3] = if g > 32 && g < 127 { g - 32 } else { 0 };
            self.glow_a[i] = c * ink(g);
        }
        // blur: wide across, narrow down (cells are twice as tall as wide)
        let (cols, rows) = (self.cols, self.rows);
        blur_h(&self.glow_a, &mut self.glow_b, cols, rows, 3);
        blur_h(&self.glow_b, &mut self.glow_a, cols, rows, 2);
        blur_v(&self.glow_a, &mut self.glow_b, cols, rows, 1);
        blur_v(&self.glow_b, &mut self.glow_a, cols, rows, 1);
        for i in 0..n {
            let c = self.glow_a[i];
            self.glow[i * 4] = (clamp01(c.x) * 255.0) as u8;
            self.glow[i * 4 + 1] = (clamp01(c.y) * 255.0) as u8;
            self.glow[i * 4 + 2] = (clamp01(c.z) * 255.0) as u8;
            self.glow[i * 4 + 3] = 255;
        }
    }

    /// The frame as plain text (for tests and curiosity).
    pub fn text(&self) -> String {
        let mut out = String::with_capacity((self.cols + 1) * self.rows);
        for r in 0..self.rows {
            for c in 0..self.cols {
                let g = self.buf.glyph[r * self.cols + c];
                out.push(if g > 32 && g < 127 { g as char } else { ' ' });
            }
            out.push('\n');
        }
        out
    }
}

fn make_coral(rng: &mut Rng, base: V3, height: f32) -> Coral {
    let ph = rng.range(0.0, TAU);
    let tint = lerp3(rgb(226.0, 62.0, 84.0), rgb(236.0, 96.0, 60.0), rng.uni());
    let mut c = Coral { segs: Vec::new(), tips: Vec::new(), ph, tint };
    fn grow(c: &mut Coral, rng: &mut Rng, p: V3, ang: f32, len: f32, depth: i32) {
        let dz = rng.range(-0.12, 0.12);
        let q = p + v3(ang.sin(), ang.cos(), dz) * len;
        c.segs.push((p, q));
        if depth == 0 {
            c.tips.push(q);
            return;
        }
        let kids = if rng.uni() < 0.25 { 3 } else { 2 };
        for k in 0..kids {
            let spread = (k as f32 / (kids - 1) as f32 - 0.5) * 1.1;
            let a = ang * 0.75 + spread + rng.range(-0.2, 0.2);
            let l = len * rng.range(0.62, 0.8);
            grow(c, rng, q, a, l, depth - 1);
        }
    }
    let ang = rng.range(-0.15, 0.15);
    grow(&mut c, rng, base, ang, height * 0.3, 3);
    c
}

#[inline(always)]
fn ink(g: u8) -> f32 {
    match g {
        0 | 32 => 0.0,
        46 | 44 | 39 | 96 => 0.3, // . , ' `
        45 | 95 | 58 | 59 | 47 | 92 | 124 | 40 | 41 | 43 | 61 | 42 => 0.6,
        _ => 1.0,
    }
}

fn blur_h(src: &[V3], dst: &mut [V3], cols: usize, rows: usize, rad: i64) {
    let k = 1.0 / (2 * rad + 1) as f32;
    let last = cols as i64 - 1;
    for r in 0..rows {
        let o = r * cols;
        let mut sum = V3::ZERO;
        for c in -rad..=rad {
            sum += src[o + c.clamp(0, last) as usize];
        }
        for c in 0..cols as i64 {
            dst[o + c as usize] = sum * k;
            sum += src[o + (c + rad + 1).min(last) as usize] - src[o + (c - rad).max(0) as usize];
        }
    }
}

fn blur_v(src: &[V3], dst: &mut [V3], cols: usize, rows: usize, rad: i64) {
    let k = 1.0 / (2 * rad + 1) as f32;
    let last = rows as i64 - 1;
    for c in 0..cols {
        let mut sum = V3::ZERO;
        for r in -rad..=rad {
            sum += src[r.clamp(0, last) as usize * cols + c];
        }
        for r in 0..rows as i64 {
            dst[r as usize * cols + c] = sum * k;
            sum += src[(r + rad + 1).min(last) as usize * cols + c] - src[(r - rad).max(0) as usize * cols + c];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_has_a_fish_and_an_anemone() {
        let mut s = ReefScene::new(190, 62, 2.0, 7);
        for _ in 0..60 {
            s.advance(1.0 / 30.0);
        }
        s.render();
        let text = s.text();
        assert!(s.char_count > 1000, "only {} characters", s.char_count);
        // anemone ramp and fish ramp both show up
        assert!(text.contains(':') && text.contains('0'));
        assert!(fish::RAMP.iter().any(|&g| text.as_bytes().contains(&g)));
        assert!(text.contains("tail ") && text.contains("chars "));
        assert!(s.fish.pos.x.is_finite() && s.fish.pos.y.is_finite() && s.fish.pos.z.is_finite());
    }

    #[test]
    fn same_seed_same_frame() {
        let mut a = ReefScene::new(120, 40, 2.0, 99);
        let mut b = ReefScene::new(120, 40, 2.0, 99);
        for _ in 0..45 {
            a.advance(1.0 / 30.0);
            b.advance(1.0 / 30.0);
        }
        a.render();
        b.render();
        assert_eq!(a.cells, b.cells);
        assert_eq!(a.glow, b.glow);
    }

    #[test]
    fn the_fish_retreats_from_a_startle_then_resumes_swimming() {
        let mut s = ReefScene::new(190, 62, 2.0, 7);
        s.fish.pos = v3(0.0, 1.35, 1.9);
        s.fish.yaw = PI / 2.0;
        s.fish.f = v3(0.0, 0.0, 1.0);
        s.set_viewer_motion(Some((0.8, 0.0)), true);
        s.set_viewer_motion(Some((0.8, 0.0)), false);
        for _ in 0..24 {
            s.advance(1.0 / 30.0);
        }
        assert_eq!(s.fish.leg_name(), "flee");
        assert!(s.fish.pos.x < -0.25, "{}", s.fish.pos.x);
        assert!(s.fish.pos.z < 1.55, "{}", s.fish.pos.z);
        for _ in 0..90 {
            s.advance(1.0 / 30.0);
        }
        assert_ne!(s.fish.leg_name(), "flee");
    }

    #[test]
    fn pupils_follow_the_viewer_and_recenter_when_they_leave() {
        let mut s = ReefScene::new(190, 62, 2.0, 7);
        s.set_viewer_motion(Some((0.0, -0.85)), false);
        for _ in 0..15 {
            s.advance(1.0 / 30.0);
        }
        let gaze = s.fish.pupil_offset(1.0);
        assert!(gaze.1 > fish::EYE_R * 0.3);
        let pupil_top = fish::EYE_AT + v3(gaze.0, gaze.1 + fish::EYE_R * 0.25, 0.0);
        assert_eq!(fish::skin(pupil_top).1, 1);
        assert_eq!(fish::skin_with_gaze(pupil_top, gaze).1, 2);
        s.set_viewer_motion(None, false);
        for _ in 0..60 {
            s.advance(1.0 / 30.0);
        }
        assert_eq!(s.fish.pupil_offset(1.0), (0.0, 0.0));
    }

    #[test]
    fn a_held_pinch_draws_the_fishs_gaze_toward_the_hand() {
        let mut s = ReefScene::new(190, 62, 2.0, 7);
        s.set_viewer_motion(Some((0.0, 0.6)), false);
        s.show_pinched_hand(Some((0.0, -0.82)));
        for _ in 0..25 {
            s.advance(1.0 / 30.0);
        }
        assert!(s.fish.pupil_offset(1.0).1 > 0.0);
        assert!(s.food.is_empty());
        assert!(!s.fish.is_greeting());
    }

    #[test]
    fn gentle_passes_get_distinct_greetings_and_build_familiarity() {
        let mut s = ReefScene::new(190, 62, 2.0, 7);
        s.set_viewer_motion(Some((0.75, 0.0)), false);
        for _ in 0..14 {
            s.advance(1.0 / 30.0);
        }
        assert!(s.fish.is_greeting());
        let depth = s.fish.pos.z;
        for _ in 0..330 {
            s.advance(1.0 / 30.0);
        }
        assert_eq!(s.viewer.familiarity, 1);
        assert!(!s.fish.is_greeting());
        s.set_viewer_motion(None, false);
        s.advance(1.0 / 30.0);
        s.set_viewer_motion(Some((0.0, -0.1)), false);
        for _ in 0..14 {
            s.advance(1.0 / 30.0);
        }
        assert!(s.fish.is_greeting());
        for _ in 0..125 {
            s.advance(1.0 / 30.0);
        }
        assert_eq!(s.viewer.familiarity, 2);
        assert!(s.fish.pos.z > depth);
    }

    #[test]
    fn a_flake_falls_from_the_gesture_and_is_eaten() {
        let mut s = ReefScene::new(192, 62, 2.0, 12);
        s.offer_food(0.55);
        s.advance(1.0 / 30.0);
        assert_eq!(s.food.len(), 3);
        let first = s.cam.project(s.food[0].p);
        assert!(first.x > s.cam.cx && first.y < 5.0);
        let initially_y = s.food[0].p.y;
        for _ in 0..20 {
            s.advance(1.0 / 30.0);
        }
        assert!(s.food[0].p.y < initially_y - 0.15);
        assert_eq!(s.fish.leg_name(), "feeding");

        let mut served = 0;
        for _ in 0..240 {
            let before = s.food.len();
            s.advance(1.0 / 30.0);
            if s.food.len() < before && s.bubbles.iter().any(|bubble| bubble.v == 0.48) {
                served += 1;
            }
        }
        assert_eq!(served, 3);
        assert!(s.food.is_empty());
        assert_ne!(s.fish.leg_name(), "feeding");
    }

    #[test]
    fn a_startle_interrupts_pet_interaction() {
        let mut s = ReefScene::new(190, 62, 2.0, 7);
        s.offer_food(0.0);
        s.advance(1.0 / 30.0);
        assert_eq!(s.fish.leg_name(), "feeding");
        s.set_viewer_motion(Some((0.6, 0.0)), true);
        s.advance(1.0 / 30.0);
        assert_eq!(s.fish.leg_name(), "flee");
        for _ in 0..12 {
            s.advance(1.0 / 30.0);
        }
        assert_eq!(s.fish.leg_name(), "flee");
        assert_eq!(s.food.len(), 3);
    }

    #[test]
    fn a_single_fish_swims_up_and_down_through_a_shared_monitor_seam() {
        let seam = 40.0;
        let mut s = ReefScene::new_spanning(214, 100, 2.0, 7, seam);
        assert!(s.cam.project(s.fish.pos).y > seam);
        let mut reached_upper = false;
        let mut returned_lower = false;
        for _ in 0..840 {
            s.advance(1.0 / 30.0);
            let y = s.cam.project(s.fish.pos).y;
            reached_upper |= y < seam - 7.0;
            returned_lower |= reached_upper && y > seam + 7.0;
        }
        assert!(reached_upper && returned_lower);
    }

    #[test]
    fn the_kelp_is_rooted_below_the_seam_with_a_few_tips_above_it() {
        let seam = 40.0;
        let s = ReefScene::new_spanning(214, 100, 2.0, 7, seam);
        let mut tips_above = 0;
        for stalk in s.kelp {
            assert!(s.cam.project(stalk.root).y > seam + 20.0);
            let tip = s.cam.project(stalk.root + v3(0.0, stalk.height, 0.08)).y;
            assert!(tip > seam - 9.0);
            tips_above += usize::from(tip < seam);
        }
        assert_eq!(tips_above, 2);
    }

    #[test]
    fn the_fish_chases_food_into_the_upper_display() {
        let seam = 40.0;
        let mut s = ReefScene::new_spanning(214, 100, 2.0, 7, seam);
        s.offer_food(0.4);
        s.advance(1.0 / 30.0);
        assert!(s.cam.project(s.food[0].p).y < 5.0);
        let mut fed_above = false;
        for _ in 0..270 {
            let flakes = s.food.len();
            s.advance(1.0 / 30.0);
            fed_above |= s.food.len() < flakes && s.cam.project(s.fish.mouth()).y < seam;
        }
        assert!(fed_above);
        assert!(s.food.is_empty());
    }

    #[test]
    fn the_status_line_can_fit_inside_an_offset_monitor() {
        let mut s = ReefScene::new_spanning(214, 100, 2.0, 7, 40.0);
        s.set_hud_origin(18, 0);
        s.render();
        let frame = s.text();
        assert!(frame.lines().nth(2).unwrap()[22..].starts_with("tail "));
    }

    #[test]
    fn hud_hides_on_small_grids_and_when_off() {
        let mut s = ReefScene::new(40, 14, 2.0, 1);
        s.render();
        assert!(!s.text().contains("tail"));
        let mut s = ReefScene::new(190, 62, 2.0, 1);
        s.show_hud = false;
        s.render();
        assert!(!s.text().contains("tail"));
    }

    #[test]
    fn tiny_and_portrait_grids_work() {
        for (c, r) in [(1, 1), (8, 4), (38, 14), (60, 190), (400, 120)] {
            let mut s = ReefScene::new(c, r, 2.0, 3);
            s.advance(0.5);
            s.render();
            assert_eq!(s.cells.len(), s.cols * s.rows * 4);
        }
    }

    #[test]
    fn long_runs_stay_finite() {
        let mut s = ReefScene::new(160, 50, 2.0, 11);
        for _ in 0..(30 * 240) {
            s.advance(1.0 / 30.0);
        }
        s.render();
        let f = &s.fish;
        assert!(f.pos.x.is_finite() && f.pos.y.is_finite() && f.pos.z.is_finite());
        assert!(s.char_count > 500);
    }
}
