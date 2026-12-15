//! Windows source pixels and the Host's logical screen layout are distinct.
use std::collections::BTreeMap;
use std::sync::mpsc::Sender;

use sha2::{Digest, Sha256};

use super::Event;
use crate::{Area, Screen, ScreenId};

#[derive(Clone)]
pub(super) struct DisplayPath {
    pub target: String,
    pub model: String,
    pub pixels: Area,
    pub dpi: u32,
    pub refresh_mhz: Option<u32>,
}

impl DisplayPath {
    fn logical(&self, n: u32) -> u32 {
        (f64::from(n) * 96.0 / f64::from(self.dpi)).round() as u32
    }
}

// Windows has one continuous *pixel* space, not a global DIP space. Project
// offsets through the preceding panels, not the destination's scale (which
// could overlap its neighbour). Keep the primary anchored at (0,0).
fn project(paths: &[DisplayPath], axis: impl Fn(Area) -> (i32, u32)) -> Vec<i32> {
    let mut order: Vec<_> = (0..paths.len()).collect();
    order.sort_by_key(|&i| axis(paths[i].pixels).0);
    let mut positions = vec![0; paths.len()];
    for (n, &i) in order.iter().enumerate() {
        let start = axis(paths[i].pixels).0;
        for &j in &order[..n] {
            let (left, size) = axis(paths[j].pixels);
            let delta = paths[j].logical(start.abs_diff(left).min(size));
            positions[i] = positions[i].max(positions[j] + delta as i32);
        }
    }
    let origin = positions[0];
    positions.iter_mut().for_each(|p| *p -= origin);
    positions
}

pub(super) struct Outputs<S> {
    last_id: ScreenId,
    pub surfaces: BTreeMap<ScreenId, (Screen, Area, S)>,
}

impl<S> Default for Outputs<S> {
    fn default() -> Self {
        Self {
            last_id: 0,
            surfaces: Default::default(),
        }
    }
}

impl<S> Outputs<S> {
    pub fn sync(
        &mut self,
        mut paths: Vec<DisplayPath>,
        events: &Sender<Event>,
        mut open: impl FnMut() -> Result<S, &'static str>,
        mut place: impl FnMut(&S, Area) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        // GDI source surfaces cannot overlap. Clones have the same source
        // rectangle, even when their target resolutions and timings differ.
        for path in &mut paths {
            path.target.make_ascii_uppercase();
        }
        let mut targets = BTreeMap::new();
        for path in &paths {
            *targets.entry(path.target.clone()).or_insert(0) += 1;
        }
        paths.sort_by(|a, b| {
            let key =
                |p: &DisplayPath| ((p.pixels.x, p.pixels.y) != (0, 0), p.pixels.x, p.pixels.y);
            key(a).cmp(&key(b)).then(a.target.cmp(&b.target))
        });
        let paths: Vec<_> = paths
            .chunk_by(|a, b| a.pixels == b.pixels)
            .map(|group| {
                let mut view = group[0].clone();
                for other in &group[1..] {
                    view.target.push('\0');
                    view.target.push_str(&other.target);
                    view.model.push_str(" + ");
                    view.model.push_str(&other.model);
                }
                view.refresh_mhz = group.iter().filter_map(|p| p.refresh_mhz).min();
                view
            })
            .collect();
        if paths
            .first()
            .is_none_or(|p| (p.pixels.x, p.pixels.y) != (0, 0))
        {
            return Err("Missing Windows primary display");
        }
        let xs = project(&paths, |p| (p.x, p.width));
        let ys = project(&paths, |p| (p.y, p.height));
        let names: Vec<_> = paths
            .iter()
            .map(|path| {
                let hash = Sha256::digest(&path.target);
                format!(
                    "W-{:016x}",
                    u64::from_be_bytes(hash[..8].try_into().unwrap())
                )
            })
            .collect();
        let mut next = Vec::new();
        for (i, path) in paths.into_iter().enumerate() {
            let pixels = path.pixels;
            let area = Area {
                x: xs[i],
                y: ys[i],
                width: path.logical(pixels.width),
                height: path.logical(pixels.height),
            };
            let ambiguous = path
                .target
                .split('\0')
                .any(|t| t.is_empty() || targets[t] != 1)
                || names.iter().filter(|n| **n == names[i]).count() > 1;
            let name = if ambiguous {
                format!("Unknown-{}", i + 1)
            } else {
                names[i].clone()
            };
            let id = self
                .surfaces
                .values()
                .find(|(s, _, _)| s.name == name)
                .map(|(s, _, _)| s.id)
                .unwrap_or_else(|| {
                    self.last_id += 1;
                    self.last_id
                });
            let screen = Screen {
                id,
                name,
                primary: i == 0,
                description: path.model,
                assignment_warning: ambiguous.then(|| {
                    "Windows couldn't identify this display uniquely. Using defaults; \
                     reconnect the display to assign a wallpaper."
                        .into()
                }),
                width: pixels.width,
                height: pixels.height,
                area: Some(area),
                refresh_mhz: path.refresh_mhz,
            };
            next.push((screen, pixels));
        }

        // Retire old connections before publishing replacements. Do not reuse
        // their ids: canvas returns and daemon work may still be in flight.
        self.surfaces.retain(|id, _| {
            if next.iter().any(|(s, _)| s.id == *id) {
                true
            } else {
                let _ = events.send(Event::Removed(*id));
                false
            }
        });
        // Do not request frames for hidden, zero-sized children while
        // Explorer is catching up. A failed scan drops any new windows.
        let mut pending = BTreeMap::new();
        for (screen, pixels) in &next {
            if let Some((_, _, surface)) = self.surfaces.get(&screen.id) {
                place(surface, *pixels)?;
            } else {
                let surface = open()?;
                place(&surface, *pixels)?;
                pending.insert(screen.id, surface);
            }
        }
        for (screen, pixels) in next {
            if let Some((old, rect, _)) = self.surfaces.get_mut(&screen.id) {
                if old == &screen && pixels == *rect {
                    continue;
                }
                old.clone_from(&screen);
                *rect = pixels;
            } else {
                self.surfaces.insert(
                    screen.id,
                    (screen.clone(), pixels, pending.remove(&screen.id).unwrap()),
                );
            }
            events
                .send(Event::Screen(screen))
                .map_err(|_| "Host stopped")?;
        }
        Ok(())
    }
}
