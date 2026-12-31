use std::sync::LazyLock;

use ab_glyph::{Font, FontRef, GlyphId, PxScale, ScaleFont, point};
use unicode_segmentation::UnicodeSegmentation;

use crate::Vec2;

static FONTS: LazyLock<[FontRef<'static>; 2]> = LazyLock::new(|| {
    [
        FontRef::try_from_slice(include_bytes!("fonts/DejaVuSansMono.ttf"))
            .expect("bundled monospace font"),
        FontRef::try_from_slice(include_bytes!("fonts/DejaVuSans.ttf"))
            .expect("bundled fallback font"),
    ]
});

/// Left-to-right Unicode text in logical window pixels. Uses the bundled
/// monospace font, the fallback font, then the replacement glyph.
/// Wraps at whitespace where possible and at grapheme boundaries otherwise.
#[derive(Clone, Copy, Debug)]
pub struct UnicodeTextRun<'a> {
    pub text: &'a str,
    pub position: Vec2,
    pub font_size: f32,
    pub color: [f32; 4],
    pub max_width: Option<f32>,
}

impl UnicodeTextRun<'_> {
    /// Measure the same line advances and heights used when drawing this run.
    pub fn measure(self) -> Vec2 {
        self.layout(|_| {})
    }

    pub(crate) fn layout(self, mut emit: impl FnMut(PositionedGlyph)) -> Vec2 {
        if self.text.is_empty()
            || !self.position.is_finite()
            || !self.font_size.is_finite()
            || self.font_size <= 0.0
            || self
                .max_width
                .is_some_and(|width| !width.is_finite() || width <= 0.0)
        {
            return Vec2::ZERO;
        }
        let limit = self.max_width.unwrap_or(f32::INFINITY);
        let font = FONTS[0].as_scaled(self.font_size);
        let line_height = font.height() + font.line_gap();
        let mut baseline = font.ascent();
        let mut width = 0.0_f32;
        let mut x = 0.0_f32;
        let mut total_height = line_height;
        let wrap = |x: &mut f32, width: &mut f32, baseline: &mut f32, total_height: &mut f32| {
            *width = width.max(*x);
            *x = 0.0;
            *baseline += line_height;
            *total_height += line_height;
        };
        for token in self.text.split_word_bounds() {
            if hard_break(token) {
                wrap(&mut x, &mut width, &mut baseline, &mut total_height);
                continue;
            }
            let whitespace = token.chars().all(char::is_whitespace);
            if !whitespace && x > 0.0 && x + advance(token, self.font_size) > limit {
                wrap(&mut x, &mut width, &mut baseline, &mut total_height);
            }
            for grapheme in token.graphemes(true) {
                if hard_break(grapheme) {
                    wrap(&mut x, &mut width, &mut baseline, &mut total_height);
                    continue;
                }
                if whitespace {
                    let space_width = advance(grapheme, self.font_size);
                    if x + space_width <= limit {
                        x += space_width;
                    }
                    continue;
                }
                if x > 0.0 && x + advance(grapheme, self.font_size) > limit {
                    wrap(&mut x, &mut width, &mut baseline, &mut total_height);
                }
                for character in grapheme.chars().filter(|ch| !ch.is_control()) {
                    let (face, id) = glyph(character);
                    emit(PositionedGlyph {
                        face,
                        id,
                        origin: self.position + Vec2::new(x, baseline),
                    });
                    x += FONTS[face].as_scaled(self.font_size).h_advance(id);
                }
            }
        }
        Vec2::new(width.max(x), total_height)
    }
}

fn hard_break(text: &str) -> bool {
    matches!(
        text,
        "\n" | "\r\n" | "\r" | "\u{85}" | "\u{2028}" | "\u{2029}"
    )
}

fn advance(text: &str, size: f32) -> f32 {
    text.chars()
        .map(|ch| {
            if ch == '\t' {
                let font = FONTS[0].as_scaled(size);
                return 4.0 * font.h_advance(font.glyph_id(' '));
            }
            if ch.is_control() {
                return 0.0;
            }
            let (face, id) = glyph(ch);
            FONTS[face].as_scaled(size).h_advance(id)
        })
        .sum()
}

fn glyph(character: char) -> (usize, GlyphId) {
    for (index, font) in FONTS.iter().enumerate() {
        let id = font.glyph_id(character);
        if id.0 != 0 {
            return (index, id);
        }
    }
    (0, FONTS[0].glyph_id('\u{fffd}'))
}

#[derive(Clone, Copy)]
pub(crate) struct PositionedGlyph {
    pub(crate) face: usize,
    pub(crate) id: GlyphId,
    pub(crate) origin: Vec2,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct GlyphKey {
    face: usize,
    id: GlyphId,
    pixels: u16,
}

impl GlyphKey {
    pub(crate) fn new(glyph: PositionedGlyph, size: f32, scale_factor: f64) -> Self {
        Self {
            face: glyph.face,
            id: glyph.id,
            pixels: (size * scale_factor as f32).round().clamp(1.0, 192.0) as u16,
        }
    }

    pub(crate) fn logical_scale(self, font_size: f32) -> f32 {
        font_size / f32::from(self.pixels)
    }

    pub(crate) fn rasterize(self) -> Option<(Vec2, image::RgbaImage)> {
        let glyph = self
            .id
            .with_scale_and_position(PxScale::from(f32::from(self.pixels)), point(0.0, 0.0));
        let glyph = FONTS[self.face].outline_glyph(glyph)?;
        let bounds = glyph.px_bounds();
        let mut bitmap = image::RgbaImage::new(bounds.width() as u32, bounds.height() as u32);
        glyph.draw(|x, y, coverage| {
            bitmap.put_pixel(
                x,
                y,
                image::Rgba([255, 255, 255, (coverage * 255.0).round() as u8]),
            );
        });
        Some((Vec2::new(bounds.min.x, bounds.min.y), bitmap))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, max_width: Option<f32>) -> UnicodeTextRun<'_> {
        UnicodeTextRun {
            text,
            position: Vec2::ZERO,
            font_size: 20.0,
            color: [1.0; 4],
            max_width,
        }
    }

    #[test]
    fn unicode_layout_wraps_words_and_graphemes_and_preserves_line_breaks() {
        let line = run("Привет", None).measure();
        assert!(line.x > 0.0);
        let width = line.x + 0.01;
        assert_eq!(run("Привет мир", Some(width)).measure().y, line.y * 2.0);
        assert_eq!(run("Привет\r\nмир", None).measure().y, line.y * 2.0);
        for separator in ["\u{85}", "\u{2028}", "\u{2029}"] {
            let text = format!("Привет{separator}мир");
            assert_eq!(run(&text, None).measure().y, line.y * 2.0);
        }
        assert_eq!(run("Привет", Some(width * 0.51)).measure().y, line.y * 2.0);
    }

    #[test]
    fn missing_glyph_uses_fallback_or_replacement() {
        assert_ne!(glyph('Я'), glyph('R'));
        let fallback = (32..=0x2fff)
            .filter_map(char::from_u32)
            .find(|&character| glyph(character).0 == 1)
            .expect("bundled fallback covers additional glyphs");
        assert_ne!(glyph(fallback).1.0, 0);
        assert_eq!(glyph('\u{10ffff}'), glyph('\u{fffd}'));
    }
}
