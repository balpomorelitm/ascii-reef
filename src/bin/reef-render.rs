//! Renders frames of the scene off screen: a PNG to look at, or plain text.
//! Windows version of Tools/render.
//!
//!   reef-render [--size 1512x982] [--scale 2] [--times 5,12,30] [--seed 7]
//!               [--out frame.png] [--text] [--no-hud] [--debug] [--warp]
//!               [--theme reef|green|amber|white] [--char-size 50..200]
//!               [--seam Y]  (stacked displays, Y is the top of the lower display)
//!   reef-render --size 1920x1080 --scale 1 --video 2,30,30 | ffmpeg -f rawvideo -pix_fmt bgra ...

use std::io::Write;
use std::process::exit;
use std::time::Instant;

use ascii_reef::core::PI;
use ascii_reef::gpu::{shared_cell_width, Gpu, Grid, Offscreen, Theme};
use ascii_reef::ReefScene;

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    exit(1)
}

fn write_png(path: &str, w: u32, h: u32, bgra: &[u8]) -> std::io::Result<()> {
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for p in bgra.chunks_exact(4) {
        rgb.extend_from_slice(&[p[2], p[1], p[0]]);
    }
    let file = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut wr = enc.write_header().map_err(std::io::Error::other)?;
    wr.write_image_data(&rgb).map_err(std::io::Error::other)?;
    wr.finish().map_err(std::io::Error::other)
}

fn main() {
    let mut width = 1512u32;
    let mut height = 982u32;
    let mut scale = 2.0f64;
    let mut times: Vec<f32> = vec![8.0];
    let mut seed = 7u64;
    let mut out = String::from("frame.png");
    let mut as_text = false;
    let mut hud = true;
    let mut debug = false;
    let mut warp = false;
    let mut video: Option<(f64, f64, f64)> = None;
    let mut theme = Theme::Reef;
    let mut char_size = 100u32;
    let mut seam: Option<u32> = None;

    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().unwrap_or_default();
        match a.as_str() {
            "--size" => {
                let v = value();
                let p: Vec<u32> = v.split('x').filter_map(|s| s.parse().ok()).collect();
                if p.len() == 2 {
                    width = p[0];
                    height = p[1];
                }
            }
            "--scale" => scale = value().parse().unwrap_or(2.0),
            "--seam" => seam = Some(value().parse().unwrap_or_else(|_| fail("--seam takes a vertical pixel position"))),
            "--times" => times = value().split(',').filter_map(|s| s.parse().ok()).collect(),
            "--seed" => seed = value().parse().unwrap_or(7),
            "--out" => out = value(),
            "--text" => as_text = true,
            "--no-hud" => hud = false,
            "--debug" => debug = true,
            "--warp" => warp = true,
            "--theme" => {
                let v = value();
                theme = Theme::from_name(&v).unwrap_or_else(|| {
                    eprintln!("unknown theme {v} (reef, green, amber or white)");
                    exit(2);
                });
            }
            "--char-size" => {
                let v = value();
                char_size = v.parse().ok().filter(|n| (50..=200).contains(n)).unwrap_or_else(|| {
                    eprintln!("--char-size takes a whole percent from 50 to 200, not {v}");
                    exit(2);
                });
            }
            "--video" => {
                // start,duration,fps: raw BGRA frames on standard output, for ffmpeg
                let p: Vec<f64> = value().split(',').filter_map(|s| s.parse().ok()).collect();
                if p.len() == 3 {
                    video = Some((p[0], p[1], p[2]));
                }
            }
            "--version" => {
                println!("reef-render {}", ascii_reef::VERSION);
                return;
            }
            _ => {
                eprintln!("unknown option {a}");
                exit(2);
            }
        }
    }

    let gpu = Gpu::new(warp).unwrap_or_else(|e| fail(&format!("no Direct3D 11 device: {e}")));
    let pw = (width as f64 * scale) as u32;
    let ph = (height as f64 * scale) as u32;
    let mut grid = Grid::new();
    let size = char_size as f64 / 100.0;
    let mut scene = if let Some(y) = seam {
        if y == 0 || y >= height {
            fail("--seam must fall inside the canvas");
        }
        let seam_px = (y as f64 * scale).round() as u32;
        if seam_px == 0 || seam_px >= ph {
            fail("--seam must fall inside the scaled canvas");
        }
        let cell = shared_cell_width(pw, ph, pw, ph - seam_px, scale, size);
        grid.layout_canvas(&gpu, pw, ph, cell).unwrap_or_else(|e| fail(&format!("layout failed: {e}")));
        ReefScene::new_spanning(grid.cols, grid.rows, grid.cell_aspect(), seed, grid.row_at(seam_px as i32))
    } else {
        grid.layout(&gpu, pw, ph, scale, size).unwrap_or_else(|e| fail(&format!("layout failed: {e}")));
        ReefScene::new(grid.cols, grid.rows, grid.cell_aspect(), seed)
    };
    scene.show_hud = hud;
    eprintln!(
        "grid {}x{}, cell {}x{} px, font {}, {} ({})",
        grid.cols, grid.rows, grid.cell_w, grid.cell_h, grid.font, gpu.adapter, gpu.kind
    );
    let target = Offscreen::new(&gpu, pw, ph).unwrap_or_else(|e| fail(&format!("no render target: {e}")));

    if let Some((start, length, fps)) = video {
        let step = (1.0 / fps) as f32;
        let mut t = 0.0;
        while t < start {
            scene.advance(step);
            t += 1.0 / fps;
        }
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        for _ in 0..(length * fps).round() as usize {
            scene.advance(step);
            scene.render();
            if !grid.draw(&gpu, &scene, theme, target.rtv()) {
                fail("draw failed");
            }
            let pixels = target.read(&gpu).unwrap_or_else(|e| fail(&format!("readback failed: {e}")));
            if out.write_all(&pixels).is_err() {
                // the reader went away (ffmpeg finished or was stopped)
                exit(0);
            }
        }
        let _ = out.flush();
        return;
    }

    let mut sorted = times.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mut now = 0.0f32;
    let mut spent = 0.0f64;
    let mut frames = 0usize;
    for (index, &t) in sorted.iter().enumerate() {
        while now < t {
            scene.advance(1.0 / 30.0);
            now += 1.0 / 30.0;
            // render every frame too, to time the whole path
            let t0 = Instant::now();
            scene.render();
            spent += t0.elapsed().as_secs_f64();
            frames += 1;
        }
        scene.render();
        if debug {
            let f = &scene.fish;
            eprintln!(
                "t={:.1} {} pos=({:.2}, {:.2}, {:.2}) yaw={:.0}° pitch={:.0}° speed={:.2}",
                t,
                f.leg_name(),
                f.pos.x,
                f.pos.y,
                f.pos.z,
                f.yaw * 180.0 / PI,
                f.pitch * 180.0 / PI,
                f.speed
            );
        }
        if as_text {
            println!("{}", scene.text());
            continue;
        }
        if !grid.draw(&gpu, &scene, theme, target.rtv()) {
            fail("draw failed");
        }
        let pixels = target.read(&gpu).unwrap_or_else(|e| fail(&format!("readback failed: {e}")));
        let path = if sorted.len() > 1 {
            let p = std::path::Path::new(&out);
            let stem = p.with_extension("");
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("png");
            format!("{}_{}.{}", stem.display(), index, ext)
        } else {
            out.clone()
        };
        write_png(&path, pw, ph, &pixels).unwrap_or_else(|e| fail(&format!("could not write {path}: {e}")));
        eprintln!("wrote {path} (t={t})");
    }
    if frames > 0 {
        eprintln!("scene: {:.2} ms per frame", spent / frames as f64 * 1000.0);
    }
}
