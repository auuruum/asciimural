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
    let stride = w as usize * 4;
    for (y, (actual, cpu)) in read
        .chunks_exact(row as usize)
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
