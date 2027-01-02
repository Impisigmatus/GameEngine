use std::time::Duration;

use game_engine::{Aabb2, OrthographicCamera, ParticleBurst2d, PointLight2d, SpriteFrame, Vec2};

pub const DEFAULT_VIEW_HEIGHT: f32 = 9.5;

pub fn zoom_height(height: f32, wheel_pixels: f32) -> f32 {
    if !wheel_pixels.is_finite() {
        return height;
    }
    (height * 2.0_f32.powf(-wheel_pixels / 192.0)).clamp(5.0, 17.0)
}

pub fn camera(position: Vec2, height: f32, aspect: f32, bounds: Aabb2) -> OrthographicCamera {
    let half_view = Vec2::new(aspect, 1.0) * (height * 0.5);
    let center = (bounds.min() + bounds.max()) * 0.5;
    let min = (bounds.min() + half_view).min(center);
    let max = (bounds.max() - half_view).max(center);
    OrthographicCamera {
        position: position.clamp(min, max),
        height,
    }
}

pub fn hud_origin(viewport: Vec2, panel: Vec2, actor_min: Vec2, actor_max: Vec2) -> Vec2 {
    let origin = Vec2::splat(12.0);
    if actor_max.cmpgt(origin).all() && actor_min.cmplt(origin + panel).all() {
        Vec2::new(origin.x, (viewport.y - panel.y - origin.y).max(origin.y))
    } else {
        origin
    }
}

/// The atlas contains neutral wood, kitchen stone, bedroom carpet and plaster.
pub fn surface(center: Vec2, wall: bool) -> SpriteFrame {
    let index = if wall {
        3
    } else if (17.0..28.0).contains(&center.x) && (5.0..14.0).contains(&center.y) {
        1
    } else if center.x >= 28.0 && center.y >= 5.0
        || center.x < 14.0 && center.y > 10.0 && center.y < 14.0
    {
        2
    } else {
        0
    };
    SpriteFrame {
        x: (index % 2) * 260 + 2,
        y: (index / 2) * 260 + 2,
        width: 256,
        height: 256,
    }
}

pub struct Furniture {
    pub asset: &'static str,
    pub size: Vec2,
    pixels: [u32; 2],
    pub position: Vec2,
    /// Existing blocked cells represented by this piece of furniture.
    pub min: Vec2,
    pub max: Vec2,
}

impl Furniture {
    pub fn covers(&self, center: Vec2) -> bool {
        center.cmpge(self.min).all() && center.cmplt(self.max).all()
    }

    pub fn ground(&self) -> Vec2 {
        Vec2::new(self.position.x, self.min.y + 0.15)
    }

    pub fn hides(&self, ground: Vec2, body_half_size: Vec2) -> bool {
        let center = ground + Vec2::Y * body_half_size.y;
        ground.y > self.ground().y
            && (center - self.position)
                .abs()
                .cmplt(self.size * 0.5 + body_half_size)
                .all()
    }

    pub fn frame(&self, faded: bool) -> SpriteFrame {
        let [width, height] = self.pixels;
        SpriteFrame {
            x: 0,
            y: if faded { height } else { 0 },
            width,
            height,
        }
    }
}

pub const FURNITURE: [Furniture; 6] = [
    Furniture {
        asset: "apartment-sofa.png",
        pixels: [501, 243],
        size: Vec2::new(4.0, 1.94),
        position: Vec2::new(6.0, 12.12),
        min: Vec2::new(4.0, 11.0),
        max: Vec2::new(8.0, 12.0),
    },
    Furniture {
        asset: "apartment-table.png",
        pixels: [387, 190],
        size: Vec2::new(3.9, 1.92),
        position: Vec2::new(11.0, 12.10),
        min: Vec2::new(9.0, 11.0),
        max: Vec2::new(13.0, 12.0),
    },
    Furniture {
        asset: "apartment-bed.png",
        pixels: [441, 358],
        size: Vec2::new(4.0, 3.25),
        position: Vec2::new(31.0, 10.80),
        min: Vec2::new(29.0, 9.0),
        max: Vec2::new(33.0, 12.0),
    },
    Furniture {
        asset: "apartment-cabinets.png",
        pixels: [423, 270],
        size: Vec2::new(5.05, 3.22),
        position: Vec2::new(20.5, 11.75),
        min: Vec2::new(18.0, 10.0),
        max: Vec2::new(23.0, 11.0),
    },
    Furniture {
        asset: "apartment-wardrobe.png",
        pixels: [315, 469],
        size: Vec2::new(2.15, 3.20),
        position: Vec2::new(4.0, 3.73),
        min: Vec2::new(3.0, 2.0),
        max: Vec2::new(5.0, 3.0),
    },
    Furniture {
        asset: "apartment-desk.png",
        pixels: [464, 380],
        size: Vec2::new(3.95, 3.24),
        position: Vec2::new(21.0, 3.75),
        min: Vec2::new(19.0, 2.0),
        max: Vec2::new(23.0, 3.0),
    },
];

pub const LIVING_WINDOW: Vec2 = Vec2::new(4.5, 12.8);
pub const KITCHEN_LAMP: Vec2 = Vec2::new(24.2, 8.3);

pub const LIGHTS: [PointLight2d; 4] = [
    PointLight2d {
        position: LIVING_WINDOW,
        color: [0.53, 0.69, 1.0],
        intensity: 1.8,
        radius: 8.0,
        height: 2.9,
    },
    PointLight2d {
        position: KITCHEN_LAMP,
        color: [1.0, 0.69, 0.37],
        intensity: 2.2,
        radius: 8.8,
        height: 2.4,
    },
    PointLight2d {
        position: Vec2::new(32.5, 12.9),
        color: [0.84, 0.64, 0.50],
        intensity: 1.65,
        radius: 7.3,
        height: 2.3,
    },
    PointLight2d {
        position: Vec2::new(20.9, 3.15),
        color: [1.0, 0.72, 0.38],
        intensity: 1.9,
        radius: 6.7,
        height: 2.1,
    },
];

/// Merge horizontally adjacent wall cells for continuous shadow edges.
pub fn shadow_occluders(level: &crate::level::Level) -> Vec<Aabb2> {
    let size = level.bounds.max().as_ivec2();
    let mut occluders = Vec::new();
    for y in 0..size.y {
        let mut start = None;
        for x in 0..=size.x {
            if x < size.x && level.tile(x, y) == b'#' {
                start.get_or_insert(x);
            } else if let Some(first) = start.take() {
                let min = Vec2::new(first as f32, y as f32);
                let max = Vec2::new(x as f32, y as f32 + 1.0);
                occluders.push(Aabb2::new(min, max).unwrap());
            }
        }
    }
    occluders
}

pub fn light_patch(index: usize) -> SpriteFrame {
    SpriteFrame {
        x: if index == 0 { 0 } else { 128 },
        y: 0,
        width: 128,
        height: 128,
    }
}

pub fn dust(warm: bool) -> ParticleBurst2d {
    let [r, g, b] = if warm {
        [0.97, 0.82, 0.59]
    } else {
        [0.71, 0.82, 0.97]
    };
    ParticleBurst2d {
        count: 2,
        lifetime: Duration::from_millis(2500),
        velocity: Vec2::new(0.21, 0.19),
        spread: Vec2::new(0.65, 0.38),
        acceleration: Vec2::new(-0.02, 0.025),
        size: [0.025, 0.045],
        start_color: [r, g, b, 0.44],
        end_color: [r, g, b, 0.0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::Level;

    #[test]
    fn furniture_occupies_existing_walls_and_preserves_the_objective_route() {
        let level = Level::terminal();
        for prop in FURNITURE {
            let footprint: Vec<_> = level
                .tiles()
                .filter(|(point, _)| prop.covers(*point))
                .collect();
            assert!(!footprint.is_empty(), "{}", prop.asset);
            assert!(
                footprint.iter().all(|(_, tile)| *tile == b'#'),
                "{}",
                prop.asset
            );
        }
        assert!(level.click_route(level.train, level.journal).is_some());
        assert!(level.click_route(level.journal, level.train).is_some());
    }

    #[test]
    fn tall_furniture_fades_for_actors_on_the_far_side() {
        let half_body = Vec2::new(0.55, 0.65);
        for (index, point) in [
            (3, Vec2::new(20.5, 11.5)),
            (4, Vec2::new(4.0, 3.5)),
            (5, Vec2::new(21.0, 3.5)),
        ] {
            let item = &FURNITURE[index];
            assert!(item.hides(point, half_body));
            assert!(!item.hides(item.ground() - Vec2::Y * 0.1, half_body));
            let atlas = image::open(format!("resources/{}", item.asset))
                .unwrap()
                .into_rgba8();
            assert_eq!(atlas.dimensions(), (item.pixels[0], 2 * item.pixels[1]));
            assert!(
                atlas
                    .rows()
                    .skip(item.pixels[1] as usize)
                    .flatten()
                    .all(|pixel| pixel[3] < 128)
            );
        }
    }

    #[test]
    fn continuous_shadow_rectangles_cover_exactly_the_wall_cells() {
        let level = Level::terminal();
        let occluders = shadow_occluders(&level);
        assert!(occluders.len() < level.walls.len());
        for (point, tile) in level.tiles() {
            assert_eq!(
                occluders
                    .iter()
                    .any(|wall| point.cmpgt(wall.min()).all() && point.cmplt(wall.max()).all()),
                tile == b'#'
            );
        }
    }

    #[test]
    fn hud_moves_away_from_the_player_at_the_north_wall() {
        let viewport = Vec2::new(1280.0, 720.0);
        let panel = Vec2::new(690.0, 105.0);
        assert_eq!(
            hud_origin(
                viewport,
                panel,
                Vec2::new(151.0, 61.0),
                Vec2::new(226.0, 114.0)
            ),
            Vec2::new(12.0, 603.0)
        );
        assert_eq!(
            hud_origin(
                viewport,
                panel,
                Vec2::new(619.0, 265.0),
                Vec2::new(668.0, 320.0)
            ),
            Vec2::splat(12.0)
        );
    }

    #[test]
    fn mouse_wheel_zooms_both_ways_without_leaving_the_level() {
        let near = zoom_height(DEFAULT_VIEW_HEIGHT, 32.0);
        let far = zoom_height(DEFAULT_VIEW_HEIGHT, -32.0);
        assert!(near < DEFAULT_VIEW_HEIGHT && far > DEFAULT_VIEW_HEIGHT);
        assert!((zoom_height(near, -32.0) - DEFAULT_VIEW_HEIGHT).abs() < 0.00001);
        assert_eq!(zoom_height(near, 10_000.0), 5.0);
        assert_eq!(zoom_height(far, -10_000.0), 17.0);
        assert_eq!(zoom_height(near, f32::NAN), near);
        let level = Level::terminal();
        let close = camera(Vec2::ZERO, near, 16.0 / 9.0, level.bounds);
        assert_eq!(close.position, Vec2::new(16.0 / 9.0, 1.0) * (near * 0.5));
        let wide = camera(Vec2::ZERO, 17.0, 3.5, level.bounds);
        assert_eq!(
            wide.position.x,
            (level.bounds.min().x + level.bounds.max().x) * 0.5
        );
    }
}
