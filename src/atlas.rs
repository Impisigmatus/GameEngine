#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Rect {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl Rect {
    pub(crate) fn uv(self, extent: u32) -> [[f32; 2]; 2] {
        let extent = extent as f32;
        [
            [(self.x + 1) as f32 / extent, (self.y + 1) as f32 / extent],
            [
                (self.x + self.width - 1) as f32 / extent,
                (self.y + self.height - 1) as f32 / extent,
            ],
        ]
    }
}

/// Allocates padded rectangles without moving existing entries.
pub(crate) struct AtlasLayout {
    free: Vec<Rect>,
    used: usize,
}

impl AtlasLayout {
    pub(crate) fn new(extent: u32) -> Self {
        Self {
            free: vec![Rect {
                x: 0,
                y: 0,
                width: extent,
                height: extent,
            }],
            used: 0,
        }
    }

    pub(crate) fn allocate(&mut self, width: u32, height: u32) -> Option<Rect> {
        let width = width.checked_add(2)?;
        let height = height.checked_add(2)?;
        let (index, _) = self
            .free
            .iter()
            .enumerate()
            .filter(|(_, rect)| rect.width >= width && rect.height >= height)
            .min_by_key(|(_, rect)| u64::from(rect.width) * u64::from(rect.height))?;
        let rect = self.free.swap_remove(index);
        if rect.width > width {
            self.free.push(Rect {
                x: rect.x + width,
                width: rect.width - width,
                height,
                ..rect
            });
        }
        if rect.height > height {
            self.free.push(Rect {
                y: rect.y + height,
                height: rect.height - height,
                ..rect
            });
        }
        self.used += 1;
        Some(Rect {
            width,
            height,
            ..rect
        })
    }

    pub(crate) fn release(&mut self, mut rect: Rect) {
        self.used -= 1;
        while let Some((index, merged)) = self
            .free
            .iter()
            .enumerate()
            .find_map(|(index, &other)| merge(rect, other).map(|merged| (index, merged)))
        {
            self.free.swap_remove(index);
            rect = merged;
        }
        self.free.push(rect);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.used == 0
    }
}

fn merge(a: Rect, b: Rect) -> Option<Rect> {
    if a.y == b.y && a.height == b.height && (a.x + a.width == b.x || b.x + b.width == a.x) {
        Some(Rect {
            x: a.x.min(b.x),
            width: a.width + b.width,
            ..a
        })
    } else if a.x == b.x && a.width == b.width && (a.y + a.height == b.y || b.y + b.height == a.y) {
        Some(Rect {
            y: a.y.min(b.y),
            height: a.height + b.height,
            ..a
        })
    } else {
        None
    }
}

pub(crate) fn pad_image(image: &image::RgbaImage) -> Vec<u8> {
    let (width, height) = image.dimensions();
    let mut pixels = Vec::with_capacity(((width + 2) * (height + 2) * 4) as usize);
    for y in 0..height + 2 {
        for x in 0..width + 2 {
            pixels.extend_from_slice(
                &image
                    .get_pixel(
                        x.saturating_sub(1).min(width - 1),
                        y.saturating_sub(1).min(height - 1),
                    )
                    .0,
            );
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_and_reuse_preserve_existing_slots() {
        let mut layout = AtlasLayout::new(8);
        let first = layout.allocate(2, 2).unwrap();
        let second = layout.allocate(2, 2).unwrap();
        assert_eq!(first.uv(8), [[0.125, 0.125], [0.375, 0.375]]);
        assert_eq!(second.x, first.x + first.width);
        assert!(layout.allocate(7, 1).is_none());
        layout.release(first);
        assert_eq!(layout.allocate(2, 2), Some(first));
        layout.release(first);
        layout.release(second);
        assert!(layout.is_empty());
        assert!(layout.allocate(6, 6).is_some());
    }

    #[test]
    fn padding_extrudes_the_edge_pixels() {
        let image = image::RgbaImage::from_raw(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        let pixels = pad_image(&image);
        let row = [1, 2, 3, 4, 1, 2, 3, 4, 5, 6, 7, 8, 5, 6, 7, 8];
        assert_eq!(pixels, row.repeat(3));
    }
}
