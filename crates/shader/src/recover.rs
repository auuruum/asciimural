//! Recovering from a lost graphics device: how often to try again, and a
//! shared device that is reopened instead of used after it failed.

use std::time::{Duration, Instant};

use asciimural_core::Grid;
use asciimural_core::config::GpuPreference;

use crate::{AdapterChoice, AdapterId, Gpu, Runner, ShaderFrame};

/// Bounds how often something lost is replaced: a few attempts, each after
/// a longer delay. They are available again after a calm period without
/// another loss, so one success in between doesn't make a loop endless.
#[derive(Clone, Debug)]
pub struct Retry {
    delays: &'static [Duration],
    calm: Duration,
    used: usize,
    last: Option<Instant>,
    recovering: bool,
}

impl Retry {
    /// For a lost device. If the wallpaper itself hangs the GPU, every
    /// attempt is another driver timeout, which freezes the whole desktop.
    /// Windows stops the computer at the fifth within a minute
    /// (`TdrLimitCount`, `TdrLimitTime`), so stay well below that.
    pub const fn device() -> Retry {
        const DELAYS: &[Duration] = &[Duration::from_millis(500), Duration::from_secs(3)];
        Retry::new(DELAYS, Duration::from_secs(60))
    }

    /// For a lost window surface: its replacement is cheap and immediate.
    pub const fn surface() -> Retry {
        const DELAYS: &[Duration] = &[Duration::ZERO, Duration::ZERO];
        Retry::new(DELAYS, Duration::from_secs(10))
    }

    const fn new(delays: &'static [Duration], calm: Duration) -> Retry {
        Retry {
            delays,
            calm,
            used: 0,
            last: None,
            recovering: false,
        }
    }

    /// Records a loss, or a failed attempt to recover from one. Returns when
    /// to try again, or `None` to give up.
    pub fn failed(&mut self, now: Instant) -> Option<Instant> {
        let calm = |last| now.saturating_duration_since(last) > self.calm;
        if self.last.is_some_and(calm) {
            self.used = 0;
        }
        self.last = Some(now);
        let delay = self.delays.get(self.used);
        self.recovering = delay.is_some();
        self.used += usize::from(self.recovering);
        Some(now + *delay?)
    }

    /// Something was lost and its replacement hasn't worked yet.
    pub fn recovering(&self) -> bool {
        self.recovering
    }

    /// The replacement works.
    pub fn recovered(&mut self) {
        self.recovering = false;
    }

    /// Forgets every loss, for example because the user asks again.
    pub fn reset(&mut self) {
        *self = Retry::new(self.delays, self.calm);
    }
}

/// A device that runs shader frames and returns their finished cells.
pub trait Compute {
    fn draw(&mut self, runner: &mut Runner, frame: &ShaderFrame<'_>) -> Result<Grid, String>;
    /// Why the device is unusable for every shader, if it is.
    fn check(&self) -> Result<(), String>;
    fn is_software(&self) -> bool;
    /// The adapter that really runs, for logs and resource reports.
    fn adapter(&self) -> AdapterId;
}

impl Compute for Gpu {
    fn draw(&mut self, runner: &mut Runner, frame: &ShaderFrame<'_>) -> Result<Grid, String> {
        Gpu::draw(self, runner, frame)
    }
    fn check(&self) -> Result<(), String> {
        Gpu::check(self)
    }
    fn is_software(&self) -> bool {
        Gpu::is_software(self)
    }
    fn adapter(&self) -> AdapterId {
        self.info().into()
    }
}

/// Why a [`SharedDevice`] returned no cells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrawError {
    /// This shader can't be drawn, or no device can be opened. In the
    /// second case [`SharedDevice::name`] is `None` and runners need a reset
    /// as well.
    Failed(String),
    /// The device is gone and closed. Reset every [`Runner`] that drew on
    /// it, because their buffers keep the driver's device alive and DirectX
    /// can't open the adapter again until then. Draw again at `retry`.
    Lost { error: String, retry: Instant },
}

pub type Opened = Result<Box<dyn Compute>, String>;
type Open = dyn FnMut(AdapterChoice, &GpuPreference) -> Opened;

enum State {
    Closed,
    Open(Box<dyn Compute>),
    /// Opening failed. The error says what to install. It is kept so a
    /// missing adapter isn't probed on every frame.
    Missing(String),
    /// The device was lost; nothing is opened before `until`.
    Lost {
        error: String,
        until: Instant,
        /// No attempt is left: shaders fail with the error until then.
        gave_up: bool,
    },
}

/// A device opened for the first shader that needs it and shared by every
/// target. A lost device is never used again: it is reopened a bounded
/// number of times, and [`AdapterChoice::Any`] then moves to the software
/// adapter. The other choices never change the adapter class.
pub struct SharedDevice {
    open: Box<Open>,
    /// The choice it was made with...
    asked: AdapterChoice,
    /// ...and the one in use: software once hardware was given up.
    choice: AdapterChoice,
    gpu: GpuPreference,
    state: State,
    retry: Retry,
}

impl SharedDevice {
    pub fn new(choice: AdapterChoice) -> SharedDevice {
        SharedDevice::with(choice, |choice, gpu| {
            match Gpu::open_preferred(choice, gpu) {
                Ok(gpu) => Ok(Box::new(gpu)),
                Err(e) => Err(e.to_string()),
            }
        })
    }

    /// Opens devices with `open` instead of wgpu, for tests.
    pub fn with(
        choice: AdapterChoice,
        open: impl FnMut(AdapterChoice, &GpuPreference) -> Opened + 'static,
    ) -> SharedDevice {
        SharedDevice {
            open: Box::new(open),
            asked: choice,
            choice,
            gpu: GpuPreference::Auto,
            state: State::Closed,
            retry: Retry::device(),
        }
    }

    /// Uses the GPU `gpu` asks for from now on. Returns whether that closed
    /// the device: then reset every [`Runner`] that drew on it and draw
    /// again. What failed before is forgotten, as with any new setting.
    pub fn prefer(&mut self, gpu: &GpuPreference) -> bool {
        if self.gpu == *gpu {
            return false;
        }
        self.gpu = gpu.clone();
        self.choice = self.asked;
        self.retry.reset();
        let closed = matches!(self.state, State::Closed);
        self.state = State::Closed;
        !closed
    }

    pub fn draw(
        &mut self,
        runner: &mut Runner,
        frame: &ShaderFrame<'_>,
        now: Instant,
    ) -> Result<Grid, DrawError> {
        let reopen = match &self.state {
            State::Open(_) => false,
            State::Missing(error) => return Err(DrawError::Failed(error.clone())),
            State::Lost {
                error,
                until,
                gave_up,
            } if now < *until => {
                let error = error.clone();
                return Err(if *gave_up {
                    DrawError::Failed(error)
                } else {
                    DrawError::Lost {
                        error,
                        retry: *until,
                    }
                });
            }
            State::Closed | State::Lost { .. } => true,
        };
        if reopen {
            let lost = matches!(self.state, State::Lost { .. });
            match (self.open)(self.choice, &self.gpu) {
                Ok(device) => {
                    log::info!("adapter for shaders: {}", device.adapter());
                    self.state = State::Open(device);
                }
                Err(error) if lost => return Err(self.lost(error, true, now)),
                Err(error) => {
                    self.state = State::Missing(error.clone());
                    return Err(DrawError::Failed(error));
                }
            }
        }
        let State::Open(device) = &mut self.state else {
            unreachable!("opened above")
        };
        let shader = match device.draw(runner, frame) {
            Ok(grid) => return Ok(grid),
            Err(error) => error,
        };
        let Err(error) = device.check() else {
            // Only this shader failed.
            return Err(DrawError::Failed(shader));
        };
        let software = device.is_software();
        runner.reset();
        Err(self.lost(error, software, now))
    }

    /// Closes the failed device and decides what to do next.
    fn lost(&mut self, error: String, software: bool, now: Instant) -> DrawError {
        let mut retry = self.retry.failed(now);
        if retry.is_none() && self.choice == AdapterChoice::Any && !software {
            log::warn!("{error}; using the software adapter for shaders from now on");
            self.choice = AdapterChoice::Software;
            self.retry.reset();
            retry = Some(now);
        } else if retry.is_some() {
            log::warn!("{error}; reopening the adapter for shaders");
        } else {
            log::error!("{error}; giving up on the adapter for shaders");
        }
        self.state = State::Lost {
            error: error.clone(),
            until: retry.unwrap_or(now + self.retry.calm),
            gave_up: retry.is_none(),
        };
        match retry {
            Some(retry) => DrawError::Lost { error, retry },
            None => DrawError::Failed(error),
        }
    }

    /// The adapter while it is open.
    pub fn adapter(&self) -> Option<AdapterId> {
        match &self.state {
            State::Open(device) => Some(device.adapter()),
            _ => None,
        }
    }

    /// The adapter's name while it is open.
    pub fn name(&self) -> Option<String> {
        self.adapter().map(|a| a.to_string())
    }

    /// Closes the adapter once nothing runs a shader on it; a failure is
    /// forgotten, so the next shader tries again.
    pub fn release_unless(&mut self, used: bool) {
        if !used && !matches!(self.state, State::Closed) {
            if let State::Open(device) = &self.state {
                log::info!("no shader needs {} any more; closing it", device.adapter());
            }
            self.state = State::Closed;
        }
    }
}
