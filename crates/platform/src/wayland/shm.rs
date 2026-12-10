//! Shared-memory buffers for the CPU renderer. Each screen keeps a few
//! buffers that remember what they show, so a frame repaints only cells
//! that changed and tells the compositor only about those.

use asciimural_render_cpu::{Damage, PixelFormat, Renderer, Shown, Target};
use smithay_client_toolkit::shm::{
    Shm,
    slot::{Buffer, SlotPool},
};
use wayland_client::protocol::{wl_shm, wl_surface::WlSurface};

use crate::Frame;

/// More than two only when the compositor holds on to buffers.
const MOST: usize = 3;

struct Slot {
    buffer: Buffer,
    shown: Option<Shown>,
}

pub(super) struct Buffers {
    pool: SlotPool,
    size: (u32, u32),
    slots: Vec<Slot>,
    /// The buffer last attached: what the screen shows.
    current: Option<usize>,
}

impl Buffers {
    pub fn new(shm: &Shm, (w, h): (u32, u32)) -> Result<Buffers, String> {
        let len = w as usize * h as usize * 4;
        Ok(Buffers {
            pool: SlotPool::new(len, shm).map_err(|e| e.to_string())?,
            size: (w, h),
            slots: Vec::new(),
            current: None,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// A buffer the compositor has released, preferring the one on screen
    /// (it differs least from the next frame). `None` if all are busy.
    fn free(&mut self) -> Result<Option<usize>, String> {
        let order = self
            .current
            .into_iter()
            .chain((0..self.slots.len()).filter(|&i| Some(i) != self.current));
        for i in order {
            if self.slots[i].buffer.canvas(&mut self.pool).is_some() {
                return Ok(Some(i));
            }
        }
        if self.slots.len() == MOST {
            return Ok(None);
        }
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        let (buffer, _) = self
            .pool
            .create_buffer(w, h, w * 4, wl_shm::Format::Xrgb8888)
            .map_err(|e| e.to_string())?;
        self.slots.push(Slot {
            buffer,
            shown: None,
        });
        Ok(Some(self.slots.len() - 1))
    }

    /// Treats the screen as showing nothing known, so the next frame is
    /// drawn and sent in full.
    pub fn forget(&mut self) {
        self.current = None;
    }

    /// Whether the compositor has released every buffer, so dropping them
    /// frees their memory (the screen keeps showing the last frame).
    pub fn released(&self) -> bool {
        self.slots
            .iter()
            .all(|s| !s.buffer.slot().has_active_buffers())
    }

    /// Whether a buffer is free to draw the next frame into.
    pub fn ready(&mut self) -> Result<bool, String> {
        self.free().map(|i| i.is_some())
    }

    /// Draws `frame` into a free buffer and attaches it to `surface` with
    /// the damage the compositor needs. Returns `false`, attaching
    /// nothing, if the screen already shows exactly this frame.
    pub fn show(
        &mut self,
        renderer: &mut Renderer,
        frame: &Frame<'_>,
        surface: &WlSurface,
    ) -> Result<bool, String> {
        let current = self.current.and_then(|i| self.slots[i].shown.as_ref());
        let damage = renderer.changes(
            current,
            frame.grid,
            &frame.placement,
            frame.background,
            self.size,
        );
        if damage == Damage::None {
            return Ok(false);
        }
        let Some(i) = self.free()? else {
            return Err("no free shared-memory buffer".into());
        };
        let (w, h) = self.size;
        let slot = &mut self.slots[i];
        let canvas = slot
            .buffer
            .canvas(&mut self.pool)
            .ok_or("the buffer is in use")?;
        let mut target = Target::new(
            &mut canvas[..w as usize * h as usize * 4],
            w,
            h,
            PixelFormat::Bgra,
        )
        .ok_or("the buffer has the wrong size")?;
        renderer.draw_update(
            frame.grid,
            &frame.placement,
            frame.background,
            &mut target,
            &mut slot.shown,
        );
        slot.buffer.attach_to(surface).map_err(|e| e.to_string())?;
        match damage {
            Damage::Rects(rects) => {
                for [x, y, rw, rh] in rects {
                    surface.damage_buffer(x as i32, y as i32, rw as i32, rh as i32);
                }
            }
            _ => surface.damage_buffer(0, 0, w as i32, h as i32),
        }
        self.current = Some(i);
        Ok(true)
    }
}
