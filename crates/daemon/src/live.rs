//! What the backend actually put on screen. IPC readers never wake the
//! compositor, and a presentation only writes one atomic counter.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use asciimural_ipc::{
    Event, Heavy, Renderer, Resources, ScreenAdapter, ScreenStatus, ScreenUsage, Status,
    WallpaperStatus,
};
use asciimural_platform::{AdapterId, Adapters, Screen, ScreenId, process, video_memory};
use tokio::sync::broadcast;

// Eight complete 250ms buckets and the one being filled. One word per bucket
// so a reader can never see a count paired with a timestamp from a different
// interval.
const BUCKETS: usize = 9;
const BUCKET_MS: u128 = 250;

pub(crate) struct Rate {
    since: Instant,
    counts: [AtomicU64; BUCKETS],
}

impl Rate {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            counts: Default::default(),
        }
    }

    fn bucket(&self, now: Instant) -> u64 {
        (now.saturating_duration_since(self.since).as_millis() / BUCKET_MS) as u64 + 1
    }

    pub fn presented(&self, now: Instant) {
        let bucket = self.bucket(now);
        let slot = &self.counts[bucket as usize % BUCKETS];
        let prev = slot.load(Relaxed);
        let count = if prev >> 16 == bucket {
            (prev as u16).saturating_add(1)
        } else {
            1
        };
        slot.store((bucket << 16) | u64::from(count), Relaxed);
    }

    pub fn clear(&self) {
        for slot in &self.counts {
            slot.store(0, Relaxed);
        }
    }

    fn fps(&self, now: Instant) -> f64 {
        let bucket = self.bucket(now);
        let count: u32 = self
            .counts
            .iter()
            .map(|slot| slot.load(Relaxed))
            .filter(|&word| {
                let age = bucket.saturating_sub(word >> 16);
                age < BUCKETS as u64
            })
            .map(|word| u32::from(word as u16))
            .sum();
        // The last bucket covers only the time that has passed in it. Half
        // steps: a steady rate shouldn't send an event every second.
        let since = now.saturating_duration_since(self.since).as_millis();
        let window = (BUCKETS as u128 - 1) * BUCKET_MS + since % BUCKET_MS;
        (f64::from(count) * 2000.0 / window as f64).round() / 2.0
    }
}

/// One screen's cost over the last seconds, from the compositor thread.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Usage {
    pub fps_target: f64,
    pub cpu_share: f64,
    pub frame_cpu: Duration,
    pub frame_gpu: Option<Duration>,
    pub software: bool,
    pub video_memory: u64,
}

#[derive(Default)]
struct State {
    desktop_error: Option<String>,
    paused: bool,
    pause_covered: bool,
    screens: BTreeMap<ScreenId, (ScreenStatus, Arc<Rate>)>,
    usage: BTreeMap<ScreenId, Usage>,
    /// The hardware GPU that presents each screen.
    gpus: BTreeMap<ScreenId, AdapterId>,
    adapters: Adapters,
    /// Process CPU time samples, one per second, for the last 10 seconds.
    cpu: crate::ProcessMeter,
}

impl State {
    fn snapshot(&self) -> Status {
        let now = Instant::now();
        let mut screens: Vec<_> = self
            .screens
            .values()
            .map(|(screen, rate)| {
                let mut screen = screen.clone();
                if !self.paused && !(screen.covered && self.pause_covered) {
                    screen.fps = rate.fps(now);
                }
                screen
            })
            .collect();
        screens.sort_by_key(|screen| !screen.primary);
        Status {
            paused: self.paused,
            desktop_error: self.desktop_error.clone(),
            screens,
        }
    }
}

pub(crate) struct Live {
    state: Mutex<State>,
    events: broadcast::Sender<Event>,
    quitting: AtomicBool,
}

impl Live {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State::default()),
            events: broadcast::channel(64).0,
            quitting: AtomicBool::new(false),
        }
    }

    pub fn quit(&self) {
        self.quitting.store(true, Relaxed);
        self.emit(Event::Quit);
    }

    pub fn quitting(&self) -> bool {
        self.quitting.load(Relaxed)
    }

    pub fn status(&self) -> Status {
        self.state.lock().unwrap().snapshot()
    }

    pub fn subscribe(&self) -> (Status, broadcast::Receiver<Event>) {
        let state = self.state.lock().unwrap();
        (state.snapshot(), self.events.subscribe())
    }

    pub fn desktop_error(&self, message: Option<&str>) {
        self.state.lock().unwrap().desktop_error = message.map(str::to_owned);
    }

    pub fn screen(&self, screen: &Screen) -> Arc<Rate> {
        let mut state = self.state.lock().unwrap();
        if let Some((status, rate)) = state.screens.get_mut(&screen.id) {
            status.name.clone_from(&screen.name);
            status.primary = screen.primary;
            status.description.clone_from(&screen.description);
            status
                .assignment_warning
                .clone_from(&screen.assignment_warning);
            status.width = screen.width;
            status.height = screen.height;
            status.area = screen.area.map(area);
            status.refresh_mhz = screen.refresh_mhz;
            self.emit(Event::ScreenChanged {
                screen: status.clone(),
            });
            return rate.clone();
        }
        let status = ScreenStatus {
            id: screen.id,
            name: screen.name.clone(),
            description: screen.description.clone(),
            assignment_warning: screen.assignment_warning.clone(),
            primary: screen.primary,
            width: screen.width,
            height: screen.height,
            area: screen.area.map(area),
            refresh_mhz: screen.refresh_mhz,
            wallpaper: None,
            renderer: None,
            gpu: None,
            gpu_problem: None,
            covered: false,
            fps: 0.0,
            heavy: None,
        };
        let rate = Arc::new(Rate::new());
        state
            .screens
            .insert(screen.id, (status.clone(), rate.clone()));
        self.emit(Event::ScreenAdded { screen: status });
        rate
    }

    pub fn remove(&self, id: ScreenId) {
        let mut state = self.state.lock().unwrap();
        state.usage.remove(&id);
        state.gpus.remove(&id);
        if state.screens.remove(&id).is_some() {
            self.emit(Event::ScreenRemoved { id });
        }
    }

    pub fn covered(&self, id: ScreenId, covered: bool) {
        let mut state = self.state.lock().unwrap();
        if let Some((screen, _)) = state.screens.get_mut(&id)
            && screen.covered != covered
        {
            screen.covered = covered;
            self.emit(Event::ScreenChanged {
                screen: screen.clone(),
            });
        }
    }

    pub fn renderer(&self, id: ScreenId, renderer: Option<Renderer>) {
        let mut state = self.state.lock().unwrap();
        if let Some((screen, rate)) = state.screens.get_mut(&id)
            && screen.renderer != renderer
        {
            if renderer.is_none() {
                rate.clear();
            }
            screen.renderer = renderer;
            self.emit(Event::RendererChanged { id, renderer });
        }
    }

    /// The GPU that really presents a screen, or why none can.
    pub fn gpu(&self, id: ScreenId, gpu: Option<AdapterId>, problem: Option<String>) {
        let mut state = self.state.lock().unwrap();
        if !state.screens.contains_key(&id) {
            return;
        }
        let name = gpu.as_ref().map(ToString::to_string);
        match gpu {
            Some(gpu) => state.gpus.insert(id, gpu),
            None => state.gpus.remove(&id),
        };
        if let Some((screen, _)) = state.screens.get_mut(&id)
            && (screen.gpu != name || screen.gpu_problem != problem)
        {
            screen.gpu = name;
            screen.gpu_problem = problem;
            self.emit(Event::ScreenChanged {
                screen: screen.clone(),
            });
        }
    }

    pub fn wallpaper(&self, id: ScreenId, wallpaper: WallpaperStatus) {
        let mut state = self.state.lock().unwrap();
        if let Some((screen, _)) = state.screens.get_mut(&id)
            && screen.wallpaper.as_ref() != Some(&wallpaper)
        {
            screen.wallpaper = Some(wallpaper.clone());
            self.emit(Event::WallpaperChanged { id, wallpaper });
        }
    }

    /// A save can replace the source without changing any status field.
    pub fn reloaded(&self, id: ScreenId, wallpaper: WallpaperStatus) {
        let mut state = self.state.lock().unwrap();
        if let Some((screen, _)) = state.screens.get_mut(&id) {
            screen.wallpaper = Some(wallpaper.clone());
            self.emit(Event::WallpaperChanged { id, wallpaper });
        }
    }

    pub fn heavy(&self, id: ScreenId, heavy: Option<Heavy>) {
        let mut state = self.state.lock().unwrap();
        if let Some((screen, _)) = state.screens.get_mut(&id)
            && screen.heavy != heavy
        {
            screen.heavy = heavy;
            self.emit(Event::ScreenChanged {
                screen: screen.clone(),
            });
        }
    }

    pub fn usage(&self, id: ScreenId, usage: Usage) {
        let mut state = self.state.lock().unwrap();
        if state.screens.contains_key(&id) {
            state.usage.insert(id, usage);
        }
    }

    /// The screen stopped drawing: it uses no CPU until it draws again. Its
    /// renderer and memory stay.
    pub fn idle(&self, id: ScreenId) {
        if let Some(u) = self.state.lock().unwrap().usage.get_mut(&id) {
            u.cpu_share = 0.0;
            u.frame_cpu = Duration::ZERO;
            u.frame_gpu = None;
        }
    }

    pub fn adapters(&self, adapters: Adapters) {
        self.state.lock().unwrap().adapters = adapters;
    }

    pub fn process_cpu(&self, now: Instant, cpu: Option<Duration>) {
        let mut state = self.state.lock().unwrap();
        if let Some(cpu) = cpu {
            state.cpu.record(now, cpu);
        } else {
            state.cpu.clear();
        }
    }

    /// Keep driver and /proc queries outside the lock used by the compositor.
    pub fn resources(&self) -> Resources {
        let pid = process::own_pid();
        let me = process::process(pid);
        let video = video_memory::own();
        let state = self.state.lock().unwrap();
        let now = Instant::now();
        let cpu_percent = process::cpu_time().and_then(|cpu| state.cpu.percent(now, cpu));
        let screens: Vec<ScreenUsage> = state
            .screens
            .values()
            .map(|(status, rate)| {
                let u = state.usage.get(&status.id).cloned().unwrap_or_default();
                let ms = |d: Duration| d.as_secs_f64() * 1000.0;
                let idle = state.paused || (status.covered && state.pause_covered);
                let adapter = match status.renderer {
                    Some(Renderer::Gpu) => state.gpus.get(&status.id),
                    Some(Renderer::Cpu) if u.software => state.adapters.software.as_ref(),
                    _ => None,
                };
                ScreenUsage {
                    id: status.id,
                    name: status.name.clone(),
                    wallpaper: status.wallpaper.clone(),
                    renderer: status.renderer,
                    adapter: adapter.map(screen_adapter),
                    software: u.software,
                    fps_target: u.fps_target,
                    fps: if idle { 0.0 } else { rate.fps(now) },
                    cpu_percent: if idle { 0.0 } else { u.cpu_share * 100.0 },
                    frame_cpu_ms: ms(u.frame_cpu),
                    frame_gpu_ms: u.frame_gpu.map(ms),
                    video_bytes: u.video_memory,
                    heavy: status.heavy.clone(),
                }
            })
            .collect();
        let video_bytes =
            state.adapters.gpu_memory + screens.iter().map(|s| s.video_bytes).sum::<u64>();
        Resources {
            daemon: crate::usage::usage(pid, cpu_percent, me.map(|p| p.memory), video),
            gpu: state.adapters.gpu.clone(),
            software: state.adapters.software.as_ref().map(ToString::to_string),
            video_bytes,
            screens,
        }
    }

    pub fn pause(&self, paused: bool) {
        let mut state = self.state.lock().unwrap();
        if state.paused != paused {
            state.paused = paused;
            self.emit(Event::PlaybackChanged { paused });
        }
    }

    pub fn settings(&self, pause_covered: bool, disk_error: Option<String>) {
        let mut state = self.state.lock().unwrap();
        state.pause_covered = pause_covered;
        self.emit(Event::SettingsChanged { disk_error });
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }
}

fn screen_adapter(a: &AdapterId) -> ScreenAdapter {
    ScreenAdapter {
        name: a.name.clone(),
        backend: a.backend.to_str().into(),
        kind: a.kind().into(),
    }
}

fn area(a: asciimural_platform::Area) -> asciimural_ipc::ScreenArea {
    asciimural_ipc::ScreenArea {
        x: a.x,
        y: a.y,
        width: a.width,
        height: a.height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steady_rate_reads_the_same_at_any_moment() {
        for fps in [12.0, 30.0, 60.0, 144.0] {
            let rate = Rate::new();
            let mut frame = 0;
            // Read at moments that don't line up with frames or buckets.
            for read in 0..40 {
                let now = 3.0 + f64::from(read) * 0.037;
                while f64::from(frame) / fps <= now {
                    let at = Duration::from_secs_f64(f64::from(frame) / fps);
                    rate.presented(rate.since + at);
                    frame += 1;
                }
                let shown = rate.fps(rate.since + Duration::from_secs_f64(now));
                assert!((shown - fps).abs() <= 0.5, "{fps} fps at {now}: {shown}");
            }
            let later = Duration::from_secs(7);
            assert_eq!(rate.fps(rate.since + later), 0.0, "frames stopped");
        }
    }

    /// A burst is spread over the whole window, which includes the part of
    /// the current bucket that has passed: the same six frames read 3.0
    /// early in a bucket and 2.5 late in it, until they age out.
    #[test]
    fn a_burst_reads_by_the_time_passed_in_the_current_bucket() {
        let rate = Rate::new();
        let at = |ms| rate.since + Duration::from_millis(ms);
        for _ in 0..6 {
            rate.presented(at(100));
        }
        assert_eq!(rate.fps(at(100)), 3.0);
        assert_eq!(rate.fps(at(2100)), 3.0, "window 2.1 s");
        assert_eq!(rate.fps(at(2181)), 3.0, "window 2.181 s");
        assert_eq!(rate.fps(at(2182)), 2.5, "window 2.182 s");
        assert_eq!(rate.fps(at(2249)), 2.5, "window 2.249 s");
        assert_eq!(rate.fps(at(2250)), 0.0, "older than eight buckets");
    }
}
