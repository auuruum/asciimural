//! Shaders for screens drawn by the CPU renderer: the software compute
//! adapter (lavapipe, WARP) runs them and their cells are read back. Shared
//! by the native desktop backends.

use asciimural_core::Grid;
use asciimural_shader::{AdapterChoice, Gpu, Runner};

use crate::ShaderFrame;

/// A device that runs shader frames and returns their finished cells.
pub(crate) trait Compute {
    fn draw(&mut self, runner: &mut Runner, frame: &ShaderFrame<'_>) -> Result<Grid, String>;
    /// The adapter that really runs, for logs and resource reports.
    fn name(&self) -> String;
}

impl Compute for Gpu {
    fn draw(&mut self, runner: &mut Runner, frame: &ShaderFrame<'_>) -> Result<Grid, String> {
        Gpu::draw(self, runner, frame)
    }
    fn name(&self) -> String {
        self.describe()
    }
}

type Opened = Result<Box<dyn Compute>, String>;

/// The software adapter, opened for the first shader that needs it and
/// shared by every screen. Never a hardware GPU.
pub(crate) struct Software {
    open: Box<dyn FnMut() -> Opened>,
    /// The error says what to install. It is kept while a screen still asks,
    /// so a missing adapter isn't probed on every frame.
    adapter: Option<Opened>,
}

impl Software {
    pub fn new() -> Software {
        Software::with(|| match Gpu::open(AdapterChoice::Software) {
            Ok(gpu) => Ok(Box::new(gpu)),
            Err(e) => Err(e.to_string()),
        })
    }

    pub fn with(open: impl FnMut() -> Opened + 'static) -> Software {
        Software {
            open: Box::new(open),
            adapter: None,
        }
    }

    pub fn draw(&mut self, runner: &mut Runner, frame: &ShaderFrame<'_>) -> Result<Grid, String> {
        let adapter = self.adapter.get_or_insert_with(|| {
            let opened = (self.open)();
            if let Ok(a) = &opened {
                log::info!("software adapter for shaders: {}", a.name());
            }
            opened
        });
        match adapter {
            Ok(adapter) => adapter.draw(runner, frame),
            Err(e) => Err(e.clone()),
        }
    }

    /// The adapter's name while it is open.
    pub fn name(&self) -> Option<String> {
        self.adapter.as_ref()?.as_ref().ok().map(|a| a.name())
    }

    /// Closes the adapter once no screen runs a shader on it; a failure is
    /// forgotten, so the next shader tries again.
    pub fn release_unless(&mut self, used: bool) {
        if !used && let Some(Ok(_)) = self.adapter.take() {
            log::info!("no screen runs a shader on the CPU; closing the software adapter");
        }
    }
}
