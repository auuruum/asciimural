//! DRM usage stats (`/proc/<pid>/fdinfo`, documented in the kernel's
//! `drm-usage-stats.rst`) for amdgpu, i915, xe, nouveau and others, and NVML
//! for NVIDIA's driver, which has none. A process that has no GPU device
//! file open holds no video memory, and finding that out touches no driver.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use super::{AdapterMemory, Segment, VideoMemory};

mod nvml;

pub fn of(pid: u32) -> VideoMemory {
    read(Path::new("/proc"), Path::new("/sys"), pid, nvml::devices)
}

/// What NVML says one process holds on one GPU.
#[derive(Clone, Debug, PartialEq)]
struct Nvidia {
    /// PCI address, as DRM writes it.
    id: String,
    name: String,
    used: Option<u64>,
}

/// One DRM client's stats, from one of its files.
#[derive(Default)]
struct Client {
    id: Option<String>,
    device: Option<String>,
    driver: Option<String>,
    /// Bytes per memory region, by the best counter the driver has: what is
    /// resident, else everything allocated.
    regions: BTreeMap<String, (u8, u64)>,
}

impl Client {
    fn parse(fdinfo: &str) -> Client {
        let mut client = Client::default();
        for line in fdinfo.lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            let counters = [
                ("drm-total-", 0),
                ("drm-memory-", 1), // the old name of "resident"
                ("drm-resident-", 2),
            ];
            match key {
                "drm-client-id" => client.id = Some(value.into()),
                "drm-pdev" => client.device = Some(value.into()),
                "drm-driver" => client.driver = Some(value.into()),
                _ => {
                    for (prefix, rank) in counters {
                        // `drm-total-cycles-<engine>` is a clock.
                        if let Some(region) = key.strip_prefix(prefix)
                            && !region.starts_with("cycles-")
                            && let Some(bytes) = parse_size(value)
                        {
                            let best = client.regions.entry(region.into()).or_default();
                            *best = (*best).max((rank, bytes));
                        }
                    }
                }
            }
        }
        client
    }
}

fn parse_size(v: &str) -> Option<u64> {
    let mut parts = v.split_whitespace();
    let n: u64 = parts.next()?.parse().ok()?;
    let shift = match parts.next() {
        None => 0,
        Some("KiB") => 10,
        Some("MiB") => 20,
        Some("GiB") => 30,
        Some(_) => return None,
    };
    n.checked_mul(1 << shift)
}

/// `vram0`, `local1`, `stolen-local0`: the memory on the card, per tile.
fn on_card(region: &str) -> bool {
    let region = region.trim_end_matches(|c: char| c.is_ascii_digit());
    matches!(region, "vram" | "local" | "stolen-local")
}

/// One GPU's clients added up. Processes can share buffers; then each of
/// them counts those.
fn drm_adapter(id: String, clients: Vec<Client>) -> AdapterMemory {
    let driver = clients.iter().find_map(|c| c.driver.clone());
    let regions: Vec<_> = clients
        .iter()
        .flat_map(|c| c.regions.iter().map(|(name, (_, bytes))| (name, *bytes)))
        .collect();
    let sum = |card: bool| {
        let of = regions.iter().filter(|(name, _)| on_card(name) == card);
        Some(Segment {
            used: of.map(|(_, bytes)| bytes).sum(),
            budget: None,
        })
    };
    let (local, non_local) = if regions.is_empty() {
        (None, None)
    } else if regions.iter().any(|(name, _)| on_card(name)) {
        (sum(true), sum(false))
    } else {
        // No memory of its own: system memory is its local memory.
        (sum(false), sum(true))
    };
    AdapterMemory {
        name: driver.unwrap_or_else(|| "GPU".into()),
        id,
        source: "drm",
        local,
        non_local,
    }
}

/// `nvidia` is only asked if the process has a file of that driver open.
fn read(
    proc: &Path,
    sys: &Path,
    pid: u32,
    nvidia: impl FnOnce(u32) -> Result<Vec<Nvidia>, String>,
) -> VideoMemory {
    let process = proc.join(pid.to_string());
    let files = match fs::read_dir(process.join("fd")) {
        Ok(files) => files,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return VideoMemory::Unavailable("the process has exited".into());
        }
        Err(e) => return VideoMemory::Unavailable(format!("can't read its open files: {e}")),
    };
    // Several files can belong to one client, whose id is only unique on
    // its GPU.
    let mut clients: BTreeMap<(String, String), Client> = BTreeMap::new();
    let mut silent: BTreeSet<String> = BTreeSet::new();
    let mut has_nvidia = false;
    for file in files.flatten() {
        let Ok(target) = fs::read_link(file.path()) else {
            continue;
        };
        if target.starts_with("/dev/dri") {
            let info = process.join("fdinfo").join(file.file_name());
            let client = Client::parse(&fs::read_to_string(info).unwrap_or_default());
            let device = client.device.clone().unwrap_or_else(|| {
                let node = target.file_name().unwrap_or_default();
                // .../0000:01:00.0, or the node itself outside PCI.
                fs::canonicalize(sys.join("class/drm").join(node).join("device"))
                    .ok()
                    .and_then(|d| Some(d.file_name()?.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| node.to_string_lossy().into_owned())
            });
            match &client.id {
                Some(id) => {
                    clients.entry((device, id.clone())).or_insert(client);
                }
                None => {
                    silent.insert(device);
                }
            }
        }
        has_nvidia |= target
            .to_str()
            .is_some_and(|path| path.starts_with("/dev/nvidia"));
    }
    let mut devices: BTreeMap<String, Vec<Client>> =
        silent.into_iter().map(|d| (d, Vec::new())).collect();
    for ((device, _), client) in clients {
        devices.entry(device).or_default().push(client);
    }
    let mut adapters: BTreeMap<String, AdapterMemory> = devices
        .into_iter()
        .map(|(id, clients)| (id.clone(), drm_adapter(id, clients)))
        .collect();
    if has_nvidia {
        let found = nvidia(pid).unwrap_or_else(|e| {
            log::debug!("NVML: {e}");
            vec![Nvidia {
                id: "nvidia".into(),
                name: "NVIDIA GPU (no NVML)".into(),
                used: None,
            }]
        });
        for gpu in found {
            // DRM's numbers are more detailed, if it has any.
            if adapters.get(&gpu.id).is_some_and(|a| a.local.is_some()) {
                continue;
            }
            let adapter = AdapterMemory {
                id: gpu.id.clone(),
                name: gpu.name,
                source: "nvml",
                local: gpu.used.map(|used| Segment { used, budget: None }),
                // NVML only counts the card's memory.
                non_local: None,
            };
            adapters.insert(gpu.id, adapter);
        }
    }
    VideoMemory::from_readings(adapters.into_values().collect())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    const AMD: &str = "0000:03:00.0";
    const INTEL: &str = "0000:00:02.0";
    const NVIDIA: &str = "0000:01:00.0";

    /// `/proc` and `/sys` with processes that have GPU files open.
    struct Fake(tempfile::TempDir);

    impl Fake {
        fn new() -> Fake {
            let dir = tempfile::tempdir().unwrap();
            for (node, device) in [("renderD128", AMD), ("renderD129", NVIDIA)] {
                let pci = dir.path().join("sys/devices").join(device);
                fs::create_dir_all(&pci).unwrap();
                let node = dir.path().join("sys/class/drm").join(node);
                fs::create_dir_all(&node).unwrap();
                symlink(pci, node.join("device")).unwrap();
            }
            Fake(dir)
        }

        /// Process `pid` with `files`: what each is, and its fdinfo.
        fn process(&self, pid: u32, files: &[(&str, &str)]) {
            let process = self.0.path().join("proc").join(pid.to_string());
            fs::create_dir_all(process.join("fd")).unwrap();
            fs::create_dir_all(process.join("fdinfo")).unwrap();
            for (i, (target, info)) in files.iter().enumerate() {
                symlink(target, process.join("fd").join(i.to_string())).unwrap();
                fs::write(process.join("fdinfo").join(i.to_string()), info).unwrap();
            }
        }

        fn read(
            &self,
            pid: u32,
            nvidia: impl FnOnce(u32) -> Result<Vec<Nvidia>, String>,
        ) -> VideoMemory {
            let root = self.0.path();
            read(&root.join("proc"), &root.join("sys"), pid, nvidia)
        }

        fn drm(&self, pid: u32) -> VideoMemory {
            self.read(pid, |_| panic!("no NVIDIA file is open"))
        }
    }

    fn client(device: &str, id: u32, stats: &str) -> String {
        format!("pos:\t0\ndrm-driver:\tamdgpu\ndrm-client-id:\t{id}\ndrm-pdev:\t{device}\n{stats}")
    }

    fn geforce(used: Option<u64>) -> Result<Vec<Nvidia>, String> {
        Ok(vec![Nvidia {
            id: NVIDIA.into(),
            name: "GeForce".into(),
            used,
        }])
    }

    const MIB: u64 = 1 << 20;

    #[test]
    fn each_process_gets_its_own_memory_and_a_shared_client_counts_once() {
        let fake = Fake::new();
        let gtt = "drm-total-gtt:\t9 MiB\n";
        let vram = |mib| format!("drm-memory-vram:\t{mib} MiB\n{gtt}");
        let first = client(AMD, 1, &vram(40));
        let second = client(AMD, 2, &vram(2));
        let same_id_elsewhere = client(INTEL, 1, "drm-total-system0:\t512 KiB\n");
        let file = "/dev/dri/renderD128";
        fake.process(
            10,
            &[
                (file, &first),
                (file, &first),
                (file, &second),
                (file, &same_id_elsewhere),
                ("/dev/null", ""),
            ],
        );
        fake.process(11, &[(file, &client(AMD, 3, &vram(700)))]);

        let memory = fake.drm(10);
        let VideoMemory::Measured(adapters) = &memory else {
            panic!("{memory:?}")
        };
        let ids: Vec<_> = adapters.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, [INTEL, AMD]);
        assert_eq!(memory.local(), Some(42 * MIB + MIB / 2));
        assert_eq!(memory.non_local(), Some(18 * MIB));
        assert_eq!(fake.drm(11).local(), Some(700 * MIB));
        assert!(matches!(fake.drm(12), VideoMemory::Unavailable(_)));
    }

    #[test]
    fn regions_are_local_or_not_and_resident_memory_beats_allocated() {
        let fake = Fake::new();
        let file = "/dev/dri/renderD128";
        let xe = "drm-total-vram0:\t64 MiB\ndrm-resident-vram0:\t16 MiB\n\
                  drm-resident-vram1:\t4 MiB\ndrm-shared-vram0:\t8 MiB\n\
                  drm-total-gtt:\t3 MiB\ndrm-total-cycles-rcs:\t123456789\n";
        fake.process(1, &[(file, &client(AMD, 1, xe))]);
        let memory = fake.drm(1);
        assert_eq!(memory.local(), Some(20 * MIB));
        assert_eq!(memory.non_local(), Some(3 * MIB));
        // An integrated GPU has only system memory.
        let i915 = "drm-total-system0:\t0\ndrm-total-stolen-system0:\t2 MiB\n";
        fake.process(2, &[(file, &client(INTEL, 1, i915))]);
        let memory = fake.drm(2);
        assert_eq!(
            (memory.local(), memory.non_local()),
            (Some(2 * MIB), Some(0))
        );
    }

    #[test]
    fn no_gpu_file_is_zero_but_a_file_without_counters_is_unknown() {
        let fake = Fake::new();
        fake.process(1, &[("/dev/null", ""), ("socket:[1]", "")]);
        assert_eq!(fake.drm(1), VideoMemory::Measured(vec![]));
        assert_eq!(fake.drm(1).local(), Some(0));
        // An older kernel knows the client but not its memory, or nothing.
        for info in [client(AMD, 1, "drm-engine-gfx:\t5 ns\n"), "pos:\t0".into()] {
            let fake = Fake::new();
            fake.process(1, &[("/dev/dri/renderD128", &info)]);
            assert!(matches!(fake.drm(1), VideoMemory::Unavailable(_)), "{info}");
        }
    }

    #[test]
    fn nvidia_memory_is_merged_per_gpu_and_missing_nvml_is_unknown() {
        let fake = Fake::new();
        let amd = client(AMD, 1, "drm-memory-vram:\t40 MiB\n");
        let files = [
            ("/dev/dri/renderD128", amd.as_str()),
            ("/dev/dri/renderD129", "pos:\t0"),
            ("/dev/nvidia0", ""),
            ("/dev/nvidiactl", ""),
        ];
        fake.process(1, &files);
        let both = fake.read(1, |pid| {
            assert_eq!(pid, 1);
            geforce(Some(100 * MIB))
        });
        assert_eq!(both.local(), Some(140 * MIB));
        assert_eq!(both.non_local(), None, "NVML doesn't say");
        assert!(matches!(&both, VideoMemory::Measured(a) if a.len() == 2));
        // The driver is loaded but this process has no device.
        assert_eq!(fake.read(1, |_| geforce(Some(0))).local(), Some(40 * MIB));
        for missing in [geforce(None), Err("no library".into())] {
            let memory = fake.read(1, |_| missing);
            assert!(matches!(&memory, VideoMemory::Measured(_)), "{memory:?}");
            assert_eq!(memory.local(), None, "not 40 MiB: {memory:?}");
        }
    }
}
