use asciimural_sdk::math::{fbm, hash, ramp, smoothstep};
use asciimural_sdk::{Canvas, Event, Key, Rgb, Wallpaper, wallpaper};

struct Planet {
    seed: u32,
    pointer: Option<(f32, f32)>,
    dusk: bool,
}

impl Wallpaper for Planet {
    fn new(seed: u64) -> Self {
        Self {
            seed: seed as u32,
            pointer: None,
            dusk: false,
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::MouseMove { col, row } => self.pointer = Some((col, row)),
            Event::MouseLeave => self.pointer = None,
            Event::KeyDown(Key::Char(' ')) => self.dusk = !self.dusk,
            _ => {}
        }
    }

    fn draw(&mut self, canvas: &mut Canvas, t: f64) {
        let w = canvas.cols() as f32;
        let h = canvas.rows() as f32;
        let aspect = canvas.aspect();
        let r = 0.38 * (w * aspect).min(h);
        let sun = self.pointer.map_or((-0.65, -0.5), |(col, row)| {
            (
                ((col / w - 0.5) * 2.0).clamp(-0.9, 0.9),
                ((row / h - 0.5) * 2.0).clamp(-0.9, 0.9),
            )
        });
        let (ocean, land, sky) = if self.dusk {
            (Rgb::hex(0x963c58), Rgb::hex(0xeda74b), Rgb::hex(0xf075a4))
        } else {
            (Rgb::hex(0x2a70d4), Rgb::hex(0x8ddf89), Rgb::hex(0x72b5ff))
        };
        let bg = Rgb::hex(0x05080f);
        canvas.clear(bg);
        let phase = (t * 0.22) as f32;
        for row in 0..canvas.rows() {
            let y = (row as f32 + 0.5 - h * 0.5) / r;
            for col in 0..canvas.cols() {
                let x = (col as f32 + 0.5 - w * 0.5) * aspect / r;
                let d2 = x * x + y * y;
                let (ch, fg) = if d2 <= 1.0 {
                    let z = (1.0 - d2).sqrt();
                    // Rotate the sampling point around the globe, not a flat texture.
                    let (sin, cos) = phase.sin_cos();
                    let a = x * cos + z * sin;
                    let b = z * cos - x * sin;
                    let land_mass = fbm(a * 3.2 + b * 1.1, y * 3.7 + b * 2.0, self.seed, 4);
                    let terrain = ocean.lerp(land, smoothstep(0.43, 0.58, land_mass));
                    let clouds = fbm(a * 7.0 - b * 2.7 + phase * 0.8, y * 9.0, self.seed ^ 191, 3);
                    let day = (x * sun.0 + y * sun.1 + z * 0.82).clamp(0.0, 1.0);
                    let light = 0.16 + day * 0.84;
                    let color = terrain
                        .lerp(Rgb::WHITE, smoothstep(0.52, 0.74, clouds) * 0.54)
                        .lerp(sky, (1.0 - z).powi(3) * 0.72)
                        .scale(light);
                    (
                        ramp(" .,:;-=+*oaO#%@", light * (0.65 + land_mass * 0.48)),
                        color,
                    )
                } else {
                    let air = 1.0 - smoothstep(1.0, 1.17, d2);
                    let star = hash(col as i32, row as i32, self.seed ^ 57);
                    if air > 0.0 {
                        (ramp(" .:-", air), sky.scale(air * 0.7))
                    } else if star > 0.984 {
                        (
                            if star > 0.998 { '+' } else { '.' },
                            Rgb::hex(0x8ba9cd).scale(0.27 + (star - 0.984) * 36.0),
                        )
                    } else {
                        continue;
                    }
                };
                canvas.set(col, row, ch, fg, bg);
            }
        }
    }
}

wallpaper!(Planet);
