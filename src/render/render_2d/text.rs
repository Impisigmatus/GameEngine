use crate::Vec2;

const COLUMNS: u32 = 8;
const CELL_WIDTH: u32 = 7;
const CELL_HEIGHT: u32 = 9;
pub(crate) const FONT_WIDTH: u32 = 64;
pub(crate) const FONT_HEIGHT: u32 = 64;
const WHITE_TEXEL: [f32; 2] = [
    1.0 - 0.5 / FONT_WIDTH as f32,
    1.0 - 0.5 / FONT_HEIGHT as f32,
];
pub(crate) const WHITE_UV: [[f32; 2]; 2] = [WHITE_TEXEL; 2];

/// Monospaced screen text in logical pixels. ASCII lowercase uses uppercase
/// glyphs, unsupported characters use `?`, and a newline starts another row.
#[derive(Clone, Copy, Debug)]
pub struct TextRun<'a> {
    pub text: &'a str,
    pub position: Vec2,
    /// Logical pixels per bitmap dot.
    pub scale: f32,
    /// Linear RGBA tint.
    pub color: [f32; 4],
}

// Original 5×7 bitmap glyphs. Each row uses its five low bits.
const GLYPHS: &[(char, [u8; 7])] = &[
    ('A', [14, 17, 17, 31, 17, 17, 17]),
    ('B', [30, 17, 17, 30, 17, 17, 30]),
    ('C', [14, 17, 16, 16, 16, 17, 14]),
    ('D', [30, 17, 17, 17, 17, 17, 30]),
    ('E', [31, 16, 16, 30, 16, 16, 31]),
    ('F', [31, 16, 16, 30, 16, 16, 16]),
    ('G', [14, 17, 16, 23, 17, 17, 15]),
    ('H', [17, 17, 17, 31, 17, 17, 17]),
    ('I', [14, 4, 4, 4, 4, 4, 14]),
    ('J', [7, 2, 2, 2, 2, 18, 12]),
    ('K', [17, 18, 20, 24, 20, 18, 17]),
    ('L', [16, 16, 16, 16, 16, 16, 31]),
    ('M', [17, 27, 21, 21, 17, 17, 17]),
    ('N', [17, 25, 21, 19, 17, 17, 17]),
    ('O', [14, 17, 17, 17, 17, 17, 14]),
    ('P', [30, 17, 17, 30, 16, 16, 16]),
    ('Q', [14, 17, 17, 17, 21, 18, 13]),
    ('R', [30, 17, 17, 30, 20, 18, 17]),
    ('S', [15, 16, 16, 14, 1, 1, 30]),
    ('T', [31, 4, 4, 4, 4, 4, 4]),
    ('U', [17, 17, 17, 17, 17, 17, 14]),
    ('V', [17, 17, 17, 17, 17, 10, 4]),
    ('W', [17, 17, 17, 21, 21, 27, 17]),
    ('X', [17, 17, 10, 4, 10, 17, 17]),
    ('Y', [17, 17, 10, 4, 4, 4, 4]),
    ('Z', [31, 1, 2, 4, 8, 16, 31]),
    ('0', [14, 17, 19, 21, 25, 17, 14]),
    ('1', [4, 12, 4, 4, 4, 4, 14]),
    ('2', [14, 17, 1, 2, 4, 8, 31]),
    ('3', [30, 1, 1, 14, 1, 1, 30]),
    ('4', [2, 6, 10, 18, 31, 2, 2]),
    ('5', [31, 16, 16, 30, 1, 1, 30]),
    ('6', [14, 16, 16, 30, 17, 17, 14]),
    ('7', [31, 1, 2, 4, 8, 8, 8]),
    ('8', [14, 17, 17, 14, 17, 17, 14]),
    ('9', [14, 17, 17, 15, 1, 1, 14]),
    ('.', [0, 0, 0, 0, 0, 6, 6]),
    (':', [0, 6, 6, 0, 6, 6, 0]),
    ('-', [0, 0, 0, 14, 0, 0, 0]),
    ('/', [1, 2, 2, 4, 8, 8, 16]),
    ('!', [4, 4, 4, 4, 4, 0, 4]),
    ('[', [14, 8, 8, 8, 8, 8, 14]),
    (']', [14, 2, 2, 2, 2, 2, 14]),
    ('?', [14, 17, 1, 2, 4, 0, 4]),
];

fn origin(index: usize) -> (u32, u32) {
    (
        index as u32 % COLUMNS * CELL_WIDTH + 1,
        index as u32 / COLUMNS * CELL_HEIGHT + 1,
    )
}

pub(crate) fn bitmap() -> Vec<u8> {
    let mut bytes = vec![0; (FONT_WIDTH * FONT_HEIGHT * 4) as usize];
    for (index, (_, rows)) in GLYPHS.iter().enumerate() {
        let (x, y) = origin(index);
        for (row, bits) in rows.iter().enumerate() {
            for column in 0..5 {
                if bits & (1 << (4 - column)) != 0 {
                    let offset =
                        ((y as usize + row) * FONT_WIDTH as usize + x as usize + column) * 4;
                    bytes[offset..offset + 4].fill(255);
                }
            }
        }
    }
    let len = bytes.len();
    bytes[len - 4..].fill(255);
    bytes
}

pub(crate) fn glyphs(run: TextRun<'_>) -> impl Iterator<Item = (Vec2, [[f32; 2]; 2])> + '_ {
    let mut cursor = run.position;
    run.text.chars().filter_map(move |character| {
        if character == '\n' {
            cursor.x = run.position.x;
            cursor.y += 8.0 * run.scale;
            return None;
        }
        let position = cursor;
        cursor.x += 6.0 * run.scale;
        if character == ' ' || character == '\r' {
            return None;
        }
        let index = GLYPHS
            .iter()
            .position(|(glyph, _)| *glyph == character.to_ascii_uppercase())
            .unwrap_or(GLYPHS.len() - 1);
        let (x, y) = origin(index);
        Some((
            position,
            [
                [x as f32 / FONT_WIDTH as f32, y as f32 / FONT_HEIGHT as f32],
                [
                    (x + 5) as f32 / FONT_WIDTH as f32,
                    (y + 7) as f32 / FONT_HEIGHT as f32,
                ],
            ],
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_layout_advances_and_substitutes_unknown_glyphs() {
        let run = TextRun {
            text: "A a\nß?",
            position: Vec2::new(2.0, 3.0),
            scale: 2.0,
            color: [1.0; 4],
        };
        let glyphs: Vec<_> = glyphs(run).collect();
        assert_eq!(glyphs.len(), 4);
        assert_eq!(glyphs[1].0, Vec2::new(26.0, 3.0));
        assert_eq!(glyphs[0].1, glyphs[1].1);
        assert_eq!(glyphs[2].0, Vec2::new(2.0, 19.0));
        assert_eq!(glyphs[2].1, glyphs[3].1);
        assert!(bitmap().contains(&255));
    }
}
