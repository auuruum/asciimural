//! The video memory a process holds, from the counters the OS or the driver
//! keeps for it. This is never a share of the whole GPU's use and never
//! asciimural's own estimate ([`crate::Drawn::video_memory`]).
//!
//! - Windows: DXGI tells a process only about itself, so a process must
//!   measure itself with [`own`].
//! - Linux: DRM fdinfo and, for NVIDIA's driver, NVML. Both attribute memory
//!   to a PID, so [`of`] also reads other processes of the user.
//! - macOS: Metal tells a process only about itself.
//!
//! Reading takes up to a few milliseconds. Call it when someone asks for
//! measurements, never while drawing. No adapter is opened for it: a
//! process that uses no GPU doesn't wake one to learn that.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
#[path = "video_memory/metal.rs"]
mod native;
#[cfg(windows)]
#[path = "video_memory/dxgi.rs"]
mod native;

/// Use of one kind of memory, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub used: u64,
    /// How much the OS lets this process use at the moment, when it says.
    pub budget: Option<u64>,
}

/// What one process holds on one adapter, however many devices, screens or
/// graphics APIs share that adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterMemory {
    /// Tells adapters with the same name apart while the computer runs.
    pub id: String,
    pub name: String,
    /// The counter: `dxgi`, `drm`, `nvml` or `metal`.
    pub source: &'static str,
    /// The adapter's own fast memory, or system memory on one without any.
    /// `None`: the counter is missing. That isn't zero.
    pub local: Option<Segment>,
    /// System memory the adapter uses besides that.
    pub non_local: Option<Segment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoMemory {
    /// The adapters the process holds memory on. None: it holds nothing.
    Measured(Vec<AdapterMemory>),
    /// Nobody can measure this process from here; why, for people.
    Unsupported(String),
    /// Measuring should work here but didn't; why, for people.
    Unavailable(String),
}

impl VideoMemory {
    /// Puts together what the counters said. An adapter listed twice counts
    /// once, and one where the process holds nothing is left out.
    #[cfg_attr(
        not(any(target_os = "linux", windows, target_os = "macos")),
        allow(dead_code)
    )]
    fn from_readings(readings: Vec<AdapterMemory>) -> VideoMemory {
        let mut adapters: Vec<AdapterMemory> = Vec::new();
        for reading in readings {
            if !adapters.iter().any(|a| a.id == reading.id) {
                adapters.push(reading);
            }
        }
        let holds = |s: Option<Segment>| s.is_some_and(|s| s.used > 0);
        adapters.retain(|a| a.local.is_none() || holds(a.local) || holds(a.non_local));
        let unknown = |a: &AdapterMemory| a.local.is_none() && a.non_local.is_none();
        if !adapters.is_empty() && adapters.iter().all(unknown) {
            let names: Vec<_> = adapters.iter().map(|a| a.name.as_str()).collect();
            return VideoMemory::Unavailable(format!(
                "the driver has no memory counters for {}",
                names.join(", ")
            ));
        }
        VideoMemory::Measured(adapters)
    }

    fn total(&self, segment: impl Fn(&AdapterMemory) -> Option<Segment>) -> Option<u64> {
        let VideoMemory::Measured(adapters) = self else {
            return None;
        };
        adapters
            .iter()
            .try_fold(0, |sum, a| Some(sum + segment(a)?.used))
    }

    /// Local memory on all adapters. `None` if any part of it is unknown.
    pub fn local(&self) -> Option<u64> {
        self.total(|a| a.local)
    }

    /// Non-local memory on all adapters. `None` if any part of it is unknown.
    pub fn non_local(&self) -> Option<u64> {
        self.total(|a| a.non_local)
    }
}

/// What this process holds.
pub fn own() -> VideoMemory {
    #[cfg(target_os = "linux")]
    {
        linux::of(std::process::id())
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        native::own()
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        VideoMemory::Unsupported("this operating system has no counters for it".into())
    }
}

/// What process `pid` holds. On systems that only tell a process about
/// itself, any other one is [`VideoMemory::Unsupported`]: the caller's own
/// numbers would be wrong for it.
pub fn of(pid: u32) -> VideoMemory {
    if pid == std::process::id() {
        return own();
    }
    #[cfg(target_os = "linux")]
    {
        linux::of(pid)
    }
    #[cfg(not(target_os = "linux"))]
    {
        VideoMemory::Unsupported(
            "this system tells only the process itself; asciimural's window shows its own".into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(used: u64) -> Option<Segment> {
        Some(Segment {
            used,
            budget: Some(1000),
        })
    }

    fn adapter(id: &str, local: Option<Segment>, non_local: Option<Segment>) -> AdapterMemory {
        AdapterMemory {
            id: id.into(),
            name: format!("GPU {id}"),
            source: "dxgi",
            local,
            non_local,
        }
    }

    #[test]
    fn an_adapter_listed_twice_counts_once_and_equal_names_stay_apart() {
        let mut twin = adapter("2", segment(5), segment(0));
        twin.name = "GPU 1".into();
        let memory = VideoMemory::from_readings(vec![
            adapter("1", segment(70), segment(8)),
            adapter("1", segment(70), segment(8)),
            twin,
        ]);
        assert_eq!((memory.local(), memory.non_local()), (Some(75), Some(8)));
        let VideoMemory::Measured(adapters) = memory else {
            panic!("measured")
        };
        assert_eq!(adapters.len(), 2);
    }

    #[test]
    fn holding_nothing_is_zero_and_a_missing_counter_is_not() {
        let idle = VideoMemory::from_readings(vec![adapter("1", segment(0), segment(0))]);
        assert_eq!(idle, VideoMemory::Measured(vec![]));
        assert_eq!((idle.local(), idle.non_local()), (Some(0), Some(0)));

        let dead = VideoMemory::from_readings(vec![adapter("1", None, None)]);
        assert!(matches!(&dead, VideoMemory::Unavailable(why) if why.contains("GPU 1")));
        assert_eq!((dead.local(), dead.non_local()), (None, None));

        // One adapter answers, one doesn't: no total that looks complete.
        let partial = VideoMemory::from_readings(vec![
            adapter("1", segment(70), segment(8)),
            adapter("2", None, None),
        ]);
        assert!(matches!(&partial, VideoMemory::Measured(a) if a.len() == 2));
        assert_eq!((partial.local(), partial.non_local()), (None, None));

        // A driver that counts only its own memory.
        let local_only = VideoMemory::from_readings(vec![adapter("1", segment(70), None)]);
        assert_eq!(
            (local_only.local(), local_only.non_local()),
            (Some(70), None)
        );
    }
}
