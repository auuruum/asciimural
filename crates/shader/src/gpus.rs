//! Which hardware GPU to use (ADR 0032): the one policy behind the live
//! wallpaper, previews, `check` and `render`. It only looks at what the
//! caller found, so every combination can be tested on every OS.

use asciimural_core::config::GpuPreference;
use wgpu::{Backend, DeviceType};

use crate::adapter::{OpenError, describe};

/// An adapter the caller found, and what it can do for one target.
#[derive(Clone, Debug)]
pub struct Offer {
    pub info: wgpu::AdapterInfo,
    /// It can run compute shaders.
    pub compute: bool,
    /// It can present to the target. True when nothing is presented, or
    /// when there is no surface yet to ask about.
    pub presents: bool,
}

/// What one target needs from a GPU.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GpuRequest {
    pub preference: GpuPreference,
    /// It shows a shader, which needs compute.
    pub compute: bool,
}

/// The kinds of GPU this computer has, as far as they were listed. Each
/// graphics API lists its own adapters: without this, a power preference
/// would accept the other kind from an API that doesn't know the right one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kinds {
    integrated: bool,
    discrete: bool,
}

impl Kinds {
    /// Which of `offers` to try for `request`, best first. Software adapters
    /// never qualify, and an explicit preference is never replaced by a GPU
    /// it excludes: the error says what is wrong instead.
    pub fn choose(
        &mut self,
        offers: &[Offer],
        request: &GpuRequest,
    ) -> Result<Vec<usize>, OpenError> {
        let kind = |i: &usize| offers[*i].info.device_type;
        let hardware: Vec<usize> = (0..offers.len())
            .filter(|i| kind(i) != DeviceType::Cpu)
            .collect();
        self.integrated |= hardware
            .iter()
            .any(|i| kind(i) == DeviceType::IntegratedGpu);
        self.discrete |= hardware.iter().any(|i| kind(i) == DeviceType::DiscreteGpu);
        let wanted: Vec<usize> = match &request.preference {
            GpuPreference::Auto => hardware.clone(),
            GpuPreference::PowerSaving => keep(&hardware, |i| {
                !(self.integrated && kind(i) == DeviceType::DiscreteGpu)
            }),
            GpuPreference::HighPerformance => keep(&hardware, |i| {
                !(self.discrete && kind(i) == DeviceType::IntegratedGpu)
            }),
            GpuPreference::Named(name) => named(offers, &hardware, name),
        };
        if wanted.is_empty() {
            // Without a name to look for, no GPU at all is the whole story.
            let named = matches!(request.preference, GpuPreference::Named(_));
            return Err(if hardware.is_empty() && !named {
                OpenError::NoHardware
            } else {
                let found: Vec<_> = hardware.iter().map(|&i| offers[i].info.clone()).collect();
                OpenError::NotFound {
                    wanted: request.preference.clone(),
                    found: gpu_names(&found),
                }
            });
        }
        let names = |of: &[usize]| {
            let names: Vec<_> = of.iter().map(|&i| describe(&offers[i].info)).collect();
            names.join(", ")
        };
        let presenting = keep(&wanted, |&i| offers[i].presents);
        if presenting.is_empty() {
            return Err(OpenError::NoPresent(names(&wanted)));
        }
        let mut usable = keep(&presenting, |&i| offers[i].compute || !request.compute);
        if usable.is_empty() {
            return Err(OpenError::NoCompute(names(&presenting)));
        }
        let fast = request.preference == GpuPreference::HighPerformance;
        usable.sort_by_key(|i| {
            let power = match kind(i) {
                DeviceType::IntegratedGpu => 0,
                DeviceType::DiscreteGpu => 1,
                _ => 2,
            };
            // A GPU of unknown kind may still be the fast one.
            let speed = [2, 0, 1][power];
            (
                if fast { speed } else { power },
                backend(offers[*i].info.backend),
            )
        });
        Ok(usable)
    }
}

fn keep(of: &[usize], test: impl Fn(&usize) -> bool) -> Vec<usize> {
    of.iter().copied().filter(|i| test(i)).collect()
}

/// DirectX 12 before Vulkan, like the live Windows wallpaper.
fn backend(backend: Backend) -> u8 {
    match backend {
        Backend::Dx12 => 0,
        Backend::Vulkan | Backend::Metal => 1,
        _ => 2,
    }
}

/// The adapters called `name`. Drivers add details to a GPU's name ("(RADV
/// NAVI23)", "/PCIe/SSE2"), so a name without them also fits. A name with
/// details must match exactly: it may be all that tells two GPUs apart.
fn named(offers: &[Offer], hardware: &[usize], name: &str) -> Vec<usize> {
    let exact = keep(hardware, |&i| same(&offers[i].info.name, name));
    if exact.is_empty() {
        return keep(hardware, |&i| same(model(&offers[i].info.name), name));
    }
    exact
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Which of `names` (see [`gpu_names`]) the preference for `name` means.
pub fn find_gpu(names: &[String], name: &str) -> Option<usize> {
    let exact = names.iter().position(|n| same(n, name));
    exact.or_else(|| names.iter().position(|n| same(model(n), name)))
}

/// A GPU's name without what its driver added.
fn model(name: &str) -> &str {
    let name = name.trim();
    let name = name.strip_prefix("Mesa ").unwrap_or(name);
    let end = name.find(" (").or_else(|| name.find('/'));
    name[..end.unwrap_or(name.len())].trim_end()
}

/// The distinct hardware GPUs in `found`, named the way a preference can
/// ask for them. OpenGL's own name for a GPU that another API also lists is
/// left out.
pub fn gpu_names(found: &[wgpu::AdapterInfo]) -> Vec<String> {
    let mut found: Vec<_> = found
        .iter()
        .filter(|info| info.device_type != DeviceType::Cpu)
        .collect();
    found.sort_by_key(|info| backend(info.backend));
    let mut names: Vec<String> = Vec::new();
    for info in found {
        let gl = info.backend == Backend::Gl;
        let known = |n: &String| *n == info.name || (gl && model(n) == model(&info.name));
        if !names.iter().any(known) {
            names.push(info.name.clone());
        }
    }
    names
}

/// One reason out of those each graphics API gave. An API that has no
/// adapter at all says nothing about the others, and several only repeat
/// that a GPU is missing.
pub fn explain(errors: &[(&str, OpenError)]) -> String {
    let missing = |e: &OpenError| matches!(e, OpenError::NotFound { .. });
    let empty = |e: &OpenError| match e {
        OpenError::NotFound { found, .. } => found.is_empty(),
        e => *e == OpenError::NoHardware,
    };
    let mut reasons: Vec<&(&str, OpenError)> = Vec::new();
    for error in errors.iter().filter(|(_, e)| !empty(e)) {
        if !(missing(&error.1) && reasons.iter().any(|r| missing(&r.1))) {
            reasons.push(error);
        }
    }
    if reasons.is_empty() {
        let named = errors.iter().find(|(_, e)| missing(e));
        reasons.extend(named.or(errors.first()));
    }
    match reasons.as_slice() {
        [] => "no graphics API is enabled (see WGPU_BACKEND)".into(),
        [(_, only)] => only.to_string(),
        several => {
            let several: Vec<_> = several
                .iter()
                .map(|(api, e)| format!("{api}: {e}"))
                .collect();
            several.join("; ")
        }
    }
}
