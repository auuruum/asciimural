//! One still frame of any wallpaper, for `render` and `check`.

use asciimural_core::asc::{Content, Input, Param};
use asciimural_core::config::{CHARACTER_SIZES, GpuPreference};
use asciimural_core::{Grid, Placement, Wallpaper};
use asciimural_render_cpu::{Canvas, Font, Renderer, Still, render_grid_still, render_still};
use asciimural_script::{Button, Engine, Event, Instance, Limits};
use asciimural_shader as shader;

use crate::BoxError;

/// Opens a shader device on first use and keeps it for more frames.
pub struct Shaders {
    choice: shader::AdapterChoice,
    preference: GpuPreference,
    gpu: Option<shader::Gpu>,
}

impl Shaders {
    pub fn new(choice: shader::AdapterChoice) -> Shaders {
        Shaders::preferring(choice, GpuPreference::Auto)
    }

    /// Like [`Shaders::new`], on the GPU `preference` asks for.
    pub fn preferring(choice: shader::AdapterChoice, preference: GpuPreference) -> Shaders {
        Shaders {
            choice,
            preference,
            gpu: None,
        }
    }

    pub fn gpu(&mut self) -> Result<&mut shader::Gpu, BoxError> {
        if self.gpu.is_none() {
            self.gpu = Some(shader::Gpu::open_preferred(self.choice, &self.preference)?);
        }
        Ok(self.gpu.as_mut().expect("just opened"))
    }

    /// The adapter that ran shaders, if any ran.
    pub fn adapter(&self) -> Option<String> {
        self.gpu.as_ref().map(shader::Gpu::describe)
    }
}

/// Renders the frame `still` describes into a new canvas.
pub fn render(
    wallpaper: &Wallpaper,
    still: &Still,
    character_size: u8,
    shaders: &mut Shaders,
) -> Result<Canvas, BoxError> {
    if !still.time.is_finite() || still.time < 0.0 {
        return Err("time must be finite and at least zero".into());
    }
    if still
        .ripple_age
        .is_some_and(|age| !age.is_finite() || age < 0.0)
    {
        return Err("ripple age must be finite and at least zero".into());
    }
    let mut renderer = Renderer::new(Font::bundled());
    if matches!(wallpaper.content, Content::Static(_) | Content::Frames(_)) {
        return Ok(render_still(&mut renderer, wallpaper, still)?);
    }
    if still.width == 0 || still.height == 0 || !CHARACTER_SIZES.contains(&character_size) {
        return Err("invalid size or character size".into());
    }
    let p = Placement::covering(
        f32::from(character_size),
        still.width,
        still.height,
        renderer.cell_metrics(),
    );
    let grid = match &wallpaper.content {
        Content::Script(script) => script_grid(wallpaper, &script.wasm, &p, still)?,
        _ => shader_grid(wallpaper, &p, still, shaders)?,
    };
    Ok(render_grid_still(
        &mut renderer,
        &grid,
        p,
        &wallpaper.meta,
        still,
    ))
}

fn script_grid(
    wallpaper: &Wallpaper,
    wasm: &[u8],
    p: &Placement,
    still: &Still,
) -> Result<Grid, BoxError> {
    let program = Engine::new()?.compile(wasm)?;
    let mut instance = Instance::start(&program, 0, Limits::default())?;
    instance.resize(p.cols, p.rows, p.cell_aspect())?;
    if let Some((x, y)) = still.cursor
        && wallpaper.meta.input.contains(&Input::Mouse)
    {
        let (col, row) = p.cell_at(x, y);
        instance.event(Event::MouseMove { col, row })?;
        if let Some(age) = still.ripple_age {
            instance.frame((still.time - f64::from(age)).max(0.0))?;
            instance.event(Event::MouseDown {
                button: Button::Left,
                col,
                row,
            })?;
            instance.event(Event::MouseUp {
                button: Button::Left,
                col,
                row,
            })?;
        }
    }
    Ok(instance.frame(still.time)?.clone())
}

/// The cells of a shader at `still.time`. A shader with memory steps
/// through every frame from 0 at its fps, so the picture is what a screen
/// shows after that long.
pub fn shader_grid(
    wallpaper: &Wallpaper,
    p: &Placement,
    still: &Still,
    shaders: &mut Shaders,
) -> Result<Grid, BoxError> {
    let program = shader::Program::compile(wallpaper)?;
    let params: Vec<_> = program.params.iter().map(Param::default_value).collect();
    let size = shader::GridSize {
        cols: p.cols as u32,
        rows: p.rows as u32,
        aspect: p.cell_aspect(),
    };
    let mut mouse = shader::Mouse::default();
    if program.mouse
        && let Some((x, y)) = still.cursor
    {
        let (col, row) = p.cell_at(x, y);
        (mouse.col, mouse.row, mouse.presence) = (col, row, 1.0);
    }
    let click_age = still.ripple_age.filter(|_| program.mouse);
    let click_at = still
        .cursor
        .unwrap_or((still.width as f32 / 2.0, still.height as f32 / 2.0));
    let gpu = shaders.gpu()?;
    let fps = f64::from(wallpaper.fps().unwrap_or(30.0));
    let frames_by_then = (still.time * fps).floor();
    // A shader with memory runs every frame up to `time`; one without
    // runs once, with the frame count playback has by then.
    let (steps, mut runner) = if program.memory {
        (frames_by_then as u64, shader::Runner::new())
    } else {
        let frame = frames_by_then.clamp(0.0, f64::from(u32::MAX)) as u32;
        (0, shader::Runner::starting_at(frame))
    };
    if steps > 60 * 240 {
        return Err(
            "this time requires more than 14,400 memory steps; choose an earlier frame".into(),
        );
    }
    let mut grid = None;
    for i in 0..=steps {
        let time = if i == steps {
            still.time
        } else {
            i as f64 / fps
        };
        let mut m = mouse;
        if let Some(age) = click_age {
            let pressed = still.time - f64::from(age);
            if time >= pressed {
                let (col, row) = p.cell_at(click_at.0, click_at.1);
                m.clicks[0] = shader::Click {
                    col,
                    row,
                    age: (time - pressed) as f32,
                    button: 0,
                };
            }
        }
        // Seed 0, like `render` gives scripts.
        let input = shader::Input {
            scene: 0,
            time,
            seed: 0,
            mouse: m,
            params: &params,
        };
        grid = Some(gpu.run(&mut runner, &program, size, &input)?);
    }
    Ok(grid.expect("at least one frame"))
}
