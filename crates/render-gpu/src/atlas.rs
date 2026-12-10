use std::collections::HashMap;

use asciimural_render_cpu::Font;

#[derive(Clone, Copy, Default)]
pub(super) struct Glyph {
    pub size: [i32; 2],
    pub offset: [i32; 2],
    pub texel: [u32; 2],
}

pub(super) struct Atlas {
    texture: wgpu::Texture,
    pub group: wgpu::BindGroup,
    pub side: u32,
    pub glyphs: HashMap<(char, u32), Glyph>,
    x: u32,
    y: u32,
    row_height: u32,
}

impl Atlas {
    pub fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        extent: &wgpu::Buffer,
        side: u32,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph coverage"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("glyph atlas"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: extent.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
            ],
        });
        Self {
            texture,
            group,
            side,
            glyphs: HashMap::new(),
            x: 0,
            y: 0,
            row_height: 0,
        }
    }

    /// Cache a glyph, returning `None` if it does not fit in the atlas.
    pub fn glyph(&mut self, queue: &wgpu::Queue, font: &Font, ch: char, px: f32) -> Option<Glyph> {
        let key = (ch, px.to_bits());
        if let Some(&g) = self.glyphs.get(&key) {
            return Some(g);
        }
        let (m, coverage) = font.rasterize(ch, px);
        let (w, h) = (m.width as u32, m.height as u32);
        let mut g = Glyph::default();
        if w != 0 && h != 0 {
            if w > self.side || h > self.side {
                return None;
            }
            if self.x + w > self.side {
                self.y += self.row_height;
                self.x = 0;
                self.row_height = 0;
            }
            if self.y + h > self.side {
                return None;
            }
            g = Glyph {
                size: [w as i32, h as i32],
                offset: [m.xmin, -m.ymin - h as i32],
                texel: [self.x, self.y],
            };
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: self.x,
                        y: self.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &coverage,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            self.x += w;
            self.row_height = self.row_height.max(h);
        }
        self.glyphs.insert(key, g);
        Some(g)
    }
}
