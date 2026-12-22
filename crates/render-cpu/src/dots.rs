//! Braille patterns (U+2800..=U+28FF), drawn as a 2×4 grid of solid dots.
//!
//! The bundled font has none, and a font's round dots would leave gaps.
//! These fill their share of the cell, on whole pixels, so neighbouring
//! cells join into one picture with eight times the grid's resolution.

use asciimural_core::CellMetrics;

/// The dots of a braille pattern, one bit each in Unicode's order.
pub fn mask(ch: char) -> Option<u8> {
    let code = u32::from(ch);
    (0x2800..=0x28ff)
        .contains(&code)
        .then_some((code & 0xff) as u8)
}

/// Bits of the dots, by row and column.
const BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

/// Coverage of the whole cell, and its placement around the baseline.
/// `cell` and `ascent` are for a font size of 1 px.
pub fn rasterize(mask: u8, cell: CellMetrics, ascent: f32, px: f32) -> (fontdue::Metrics, Vec<u8>) {
    let (cell_w, cell_h) = (cell.width * px, cell.height * px);
    let mut metrics = fontdue::Metrics {
        advance_width: cell_w,
        ..Default::default()
    };
    if mask == 0 {
        return (metrics, Vec::new());
    }
    let x = [0.0, 0.5, 1.0].map(|f: f32| (cell_w * f).round() as usize);
    let y = [0.0, 0.25, 0.5, 0.75, 1.0].map(|f: f32| (cell_h * f).round() as usize);
    let (width, height) = (x[2], y[4]);
    let mut coverage = vec![0; width * height];
    for (row, bits) in BITS.iter().enumerate() {
        for (col, bit) in bits.iter().enumerate() {
            if mask & bit != 0 {
                for line in y[row]..y[row + 1] {
                    coverage[line * width + x[col]..line * width + x[col + 1]].fill(255);
                }
            }
        }
    }
    metrics.width = width;
    metrics.height = height;
    metrics.ymin = (ascent * px).round() as i32 - height as i32;
    (metrics, coverage)
}

#[cfg(test)]
mod tests {
    use crate::Font;

    #[test]
    fn each_bit_lights_its_own_dot() {
        // 15 px: cells of 9 × 19.8 px.
        let font = Font::bundled();
        let lit = |ch| {
            let (m, c) = font.rasterize(ch, 15.0);
            assert_eq!((m.width, m.height), (9, 20), "{ch}");
            let at = |col: usize, row: usize| c[(row * 5 + 2) * m.width + 2 + col * 4] == 255;
            let mut dots = Vec::new();
            for row in 0..4 {
                for col in 0..2 {
                    if at(col, row) {
                        dots.push((col, row));
                    }
                }
            }
            dots
        };
        assert_eq!(lit('⠁'), [(0, 0)]);
        assert_eq!(lit('⠂'), [(0, 1)]);
        assert_eq!(lit('⠄'), [(0, 2)]);
        assert_eq!(lit('⠈'), [(1, 0)]);
        assert_eq!(lit('⠐'), [(1, 1)]);
        assert_eq!(lit('⠠'), [(1, 2)]);
        assert_eq!(lit('⡀'), [(0, 3)]);
        assert_eq!(lit('⢀'), [(1, 3)]);
    }

    #[test]
    fn a_full_pattern_has_no_gaps_and_an_empty_one_no_ink() {
        for px in [6.0, 10.0, 12.0, 15.0, 24.0, 33.3] {
            let (m, c) = Font::bundled().rasterize('⣿', px);
            assert_eq!(c.len(), m.width * m.height);
            assert!(!c.is_empty() && c.iter().all(|&a| a == 255), "{px}");
            assert!(Font::bundled().rasterize('\u{2800}', px).1.is_empty());
        }
    }
}
