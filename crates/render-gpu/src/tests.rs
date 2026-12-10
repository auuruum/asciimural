use std::time::Duration;

use asciimural_core::{Cell, Fit, builtin};
use asciimural_render_cpu::{Canvas, PixelFormat};

use super::*;

#[test]
fn matches_cpu_pixels() {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = match pollster::block_on(instance.request_adapter(&Default::default())) {
        Ok(adapter) => adapter,
        Err(e) if std::env::var_os("ASCIIMURAL_REQUIRE_GPU_TEST").is_none() => {
            eprintln!("skipping GPU parity: {e}");
            return;
        }
        Err(e) => panic!("GPU parity needs an adapter: {e}"),
    };
    eprintln!("GPU parity on {:?}", adapter.get_info());
    let mut gpu = Renderer::new(&adapter, || {}).unwrap();
    let mut cpu = asciimural_render_cpu::Renderer::new(Font::bundled());
    let (w, h) = (577, 321);

    let bg = Rgb::new(13, 35, 75);
    let mut grid = Grid::new(4, 2, Cell::blank(Rgb::WHITE, bg));
    grid.put_str(0, 0, "jÁ#", Rgb::new(225, 7, 147), bg);
    grid.put_str(0, 1, " W╬_", Rgb::new(65, 241, 97), Rgb::new(79, 45, 37));
    for (name, grid, bg, fit, format) in [
        ("colored fit", &grid, bg, Fit::Fit, PixelFormat::Rgba),
        ("cropped fill", &grid, bg, Fit::Fill, PixelFormat::Bgra),
    ] {
        let p = Placement::for_art(grid.cols(), grid.rows(), w, h, cpu.cell_metrics(), fit);
        compare(
            name,
            &mut gpu,
            &mut cpu,
            grid,
            &p,
            bg,
            Canvas::new(w, h, format),
        );
    }

    let fire = builtin::get("fire").unwrap();
    let grid = fire.frame_at(0.65).unwrap();
    let p = Placement::for_art(
        grid.cols(),
        grid.rows(),
        w,
        h,
        cpu.cell_metrics(),
        Fit::Fill,
    );
    compare(
        "fire",
        &mut gpu,
        &mut cpu,
        grid,
        &p,
        fire.meta.bg(),
        Canvas::new(w, h, PixelFormat::Bgra),
    );

    let large = Grid::new(
        1,
        1,
        Cell {
            ch: '#',
            fg: Rgb::WHITE,
            bg,
        },
    );
    let (lw, lh) = (1001, 1201);
    let p = Placement::for_art(1, 1, lw, lh, cpu.cell_metrics(), Fit::Fit);
    compare(
        "large glyph",
        &mut gpu,
        &mut cpu,
        &large,
        &p,
        bg,
        Canvas::new(lw, lh, PixelFormat::Rgba),
    );
    assert!(
        gpu.atlas.side > 512,
        "the large glyph should grow the atlas"
    );

    let blank = Grid::new(1, 1, Cell::blank(Rgb::WHITE, bg));
    let p = Placement::for_art(1, 1, w, h, cpu.cell_metrics(), Fit::Fit);
    compare(
        "clear only",
        &mut gpu,
        &mut cpu,
        &blank,
        &p,
        bg,
        Canvas::new(w, h, PixelFormat::Rgba),
    );

    // Consecutive frames through one layer rebuild only changed cells; each
    // must be exactly what a fresh build draws, across a new atlas and size.
    let mut layer = Layer::new();
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let chars = ['#', '@', '.', ' ', 'j', 'W', 'Á', '╬', '█', '│', '_'];
    let fire_bg = fire.meta.bg();
    let colors = [
        fire_bg,
        Rgb::WHITE,
        Rgb::new(225, 7, 147),
        Rgb::new(9, 9, 9),
    ];
    let mut grid = grid.clone();
    for frame in 0..10 {
        if frame == 4 {
            // Another screen filled the atlas and it started over.
            gpu.atlas = Atlas::new(&gpu.device, &gpu.bindings, &gpu.extent, gpu.atlas.side);
            gpu.ascii = [None; 128];
            gpu.epoch += 1;
        }
        let n = grid.cells().len();
        for _ in 0..n / 15 {
            let r = next() as usize;
            grid.cells_mut()[r % n] = Cell {
                ch: chars[(r >> 20) % chars.len()],
                fg: colors[(r >> 28) % colors.len()],
                bg: colors[(r >> 36) % colors.len()],
            };
        }
        let fit = if frame < 7 { Fit::Fill } else { Fit::Fit };
        let p = Placement::for_art(grid.cols(), grid.rows(), w, h, cpu.cell_metrics(), fit);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let kept = read(&mut gpu, &mut layer, &grid, &p, fire_bg, (w, h), format);
        let fresh = read(
            &mut gpu,
            &mut Layer::new(),
            &grid,
            &p,
            fire_bg,
            (w, h),
            format,
        );
        assert!(
            kept == fresh,
            "consecutive frame {frame} differs from a fresh draw"
        );
        assert!(layer.shows(&grid, &p, fire_bg, (w, h)));
    }
}

fn compare(
    name: &str,
    gpu: &mut Renderer,
    cpu: &mut asciimural_render_cpu::Renderer,
    grid: &Grid,
    p: &Placement,
    bg: Rgb,
    mut expected: Canvas,
) {
    cpu.draw(grid, p, bg, &mut expected);
    let (w, h) = (expected.width(), expected.height());
    let format = match expected.format() {
        PixelFormat::Rgba => wgpu::TextureFormat::Rgba8Unorm,
        PixelFormat::Bgra => wgpu::TextureFormat::Bgra8Unorm,
    };
    let read = read(gpu, &mut Layer::new(), grid, p, bg, (w, h), format);
    let stride = w as usize * 4;
    for (y, (actual, cpu)) in read
        .chunks_exact(stride)
        .zip(expected.pixels().chunks_exact(stride))
        .enumerate()
    {
        for (x, (actual, cpu)) in actual[..stride]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(cpu.as_chunks::<4>().0)
            .enumerate()
        {
            // Fixed-function UNORM blending can round a channel one byte
            // differently from the CPU's integer blend. Alpha stays opaque.
            assert!(
                actual[..3]
                    .iter()
                    .zip(cpu)
                    .all(|(&a, &b)| a.abs_diff(b) <= 1)
                    && actual[3] == 255,
                "{name} at ({x}, {y}): GPU {actual:?}, CPU {cpu:?}"
            );
        }
    }
}

/// Draws through `layer` and reads the picture back, rows packed tight.
fn read(
    gpu: &mut Renderer,
    layer: &mut Layer,
    grid: &Grid,
    p: &Placement,
    bg: Rgb,
    (w, h): (u32, u32),
    format: wgpu::TextureFormat,
) -> Vec<u8> {
    let size = wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("parity image"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    gpu.draw(
        layer,
        grid,
        p,
        bg,
        &texture.create_view(&Default::default()),
        format,
        (w, h),
    )
    .unwrap();

    let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let copy = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("parity readback"),
        size: u64::from(row) * u64::from(h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &copy,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(h),
            },
        },
        size,
    );
    let submission = gpu.queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    copy.slice(..)
        .map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
    gpu.device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(10)),
        })
        .unwrap();
    gpu.check().unwrap();
    rx.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
    let read = copy.slice(..).get_mapped_range().unwrap();
    read.chunks_exact(row as usize)
        .flat_map(|r| &r[..w as usize * 4])
        .copied()
        .collect()
}
