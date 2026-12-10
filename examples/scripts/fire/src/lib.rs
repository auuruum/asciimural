use asciimural_sdk::math::{fbm, hash, ramp, smoothstep};
use asciimural_sdk::{Canvas, Event, Rgb, Wallpaper, wallpaper};

struct Fire {
    seed: u32,
    pointer: Option<f32>,
}

impl Wallpaper for Fire {
    fn new(seed: u64) -> Self {
        Self {
            seed: seed as u32,
            pointer: None,
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::MouseMove { col, .. } => self.pointer = Some(col),
            Event::MouseLeave => self.pointer = None,
            _ => {}
        }
    }

    fn draw(&mut self, canvas: &mut Canvas, t: f64) {
        let t = t as f32;
        let w = canvas.cols() as f32;
        let h = canvas.rows() as f32;
        let aspect = canvas.aspect();
        let unit = (w * aspect).min(h);
        let wind = self.pointer.map_or(0.0, |col| (col / w - 0.5) * 0.30);
        let bg = Rgb::hex(0x0b0809);
        let red = Rgb::hex(0xe03012);
        let gold = Rgb::hex(0xff9d31);
        let hot = Rgb::hex(0xffedb5);
        canvas.clear(bg);

        for row in 0..canvas.rows() {
            let y = (h * 0.78 - row as f32) / unit;
            if !(-0.11..0.64).contains(&y) {
                continue;
            }
            let lean = y * (wind + (t * 2.3 - y * 14.0).sin() * 0.15);
            for col in 0..canvas.cols() {
                let x = (col as f32 + 0.5 - w * 0.5) * aspect / unit;
                if y < 0.0 {
                    let grain = hash(col as i32, row as i32, self.seed);
                    let log_a = (y + 0.042 + x * 0.18).abs() < 0.023 && x.abs() < 0.20;
                    let log_b = (y + 0.050 - x * 0.17).abs() < 0.019 && x.abs() < 0.18;
                    if log_a || log_b {
                        let ember = (1.0 - x.abs() * 4.0).max(0.0) * (0.37 + 0.27 * grain);
                        let fg = Rgb::hex(0x3c201d).lerp(red, ember);
                        canvas.set(col, row, ramp(":=x#%", grain), fg, bg);
                    }
                    continue;
                }

                let width = 0.19 * (1.0 - y / 0.66).max(0.0).powi(2) + 0.013;
                let plume = 1.0 - ((x - lean).abs() / width).powi(2) - y * 1.2;
                // Noise adds at most 0.75 to the heat, so far from the
                // plume nothing lights up: skip the noise there.
                if plume < -0.70 {
                    continue;
                }
                let noise = fbm(
                    (x - lean) * 26.0 + t * 0.9,
                    y * 16.0 - t * 3.8,
                    self.seed,
                    3,
                );
                let heat = plume + (noise - 0.4) * 1.25;
                if heat > 0.06 {
                    let fg = red
                        .lerp(gold, smoothstep(0.22, 0.76, heat))
                        .lerp(hot, smoothstep(0.76, 1.24, heat))
                        .scale(smoothstep(0.02, 0.36, heat));
                    canvas.set(col, row, ramp(" .,:;|/v*%#@", heat), fg, bg);
                }
            }
        }

        for i in 0..24 {
            let n = hash(i, 2, self.seed);
            let cycle = t * (0.24 + n * 0.31) + n * 11.0;
            let age = cycle.fract();
            let jitter = hash(i, cycle.floor() as i32, self.seed);
            let x = (jitter - 0.5) * 0.29 + age * (wind + (t * 1.4 + n * 6.0).sin() * 0.13);
            let col = w * 0.5 + x * unit / aspect;
            let row = h * 0.78 - (0.14 + age * 0.56) * unit;
            if col >= 0.0 && row >= 0.0 {
                canvas.set(
                    col as usize,
                    row as usize,
                    if age < 0.45 { '+' } else { '.' },
                    red.lerp(gold, 1.0 - age).scale(1.0 - age),
                    bg,
                );
            }
        }
    }
}

wallpaper!(Fire);
