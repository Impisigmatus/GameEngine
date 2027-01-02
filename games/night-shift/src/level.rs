use game_engine::{
    Aabb2, GridSight2d, NavigationGrid, PathSearch, PathStatus, RouteOptions, RouteSearch,
    RouteStatus, Vec2, grid_sight_2d,
};

pub const CAT_HALF_EXTENT: f32 = 0.23;
pub const ARRIVAL_DISTANCE: f32 = 0.015;
pub const CAT_TURN_RATE: f32 = std::f32::consts::FRAC_PI_4 / 0.14;
const PLANTED_TURN_ANGLE: f32 = 0.24;

pub const SAFE_MIN: Vec2 = Vec2::new(1.0, 6.0);
pub const SAFE_MAX: Vec2 = Vec2::new(15.0, 14.0);

pub struct Level {
    tiles: Vec<&'static [u8]>,
    pub bounds: Aabb2,
    pub walls: Vec<Aabb2>,
    pub train: Vec2,
    pub journal: Vec2,
    pub nut: Vec2,
    pub patrol: [Vec2; 2],
    nav: NavigationGrid,
    guard_nav: NavigationGrid,
    pub guard_walls: Vec<Aabb2>,
}

impl Level {
    pub fn terminal() -> Self {
        let tiles: Vec<_> = include_str!("../resources/terminal.txt")
            .lines()
            .rev()
            .map(str::as_bytes)
            .collect();
        let size = Vec2::new(tiles[0].len() as f32, tiles.len() as f32);
        let mut walls = Vec::new();
        let marker = |key| {
            let item = tiles
                .iter()
                .enumerate()
                .find_map(|(y, row)| row.iter().position(|&tile| tile == key).map(|x| (x, y)))
                .expect("terminal marker missing");
            Vec2::new(item.0 as f32, item.1 as f32) + Vec2::splat(0.5)
        };
        let train = marker(b'S');
        let journal = marker(b'J');
        let nut = marker(b'N');
        let patrol = [marker(b'a'), marker(b'b')];
        let costs = tiles
            .iter()
            .enumerate()
            .flat_map(|(y, row)| {
                row.iter()
                    .enumerate()
                    .map(move |(x, &tile)| (Vec2::new(x as f32, y as f32), tile))
            })
            .map(|(position, tile)| {
                if tile == b'#' {
                    walls.push(Aabb2::new(position, position + Vec2::ONE).unwrap());
                    0
                } else {
                    1
                }
            })
            .collect();
        let guard_costs = tiles
            .iter()
            .enumerate()
            .flat_map(|(y, row)| {
                row.iter().enumerate().map(move |(x, &tile)| {
                    u8::from(tile != b'#' && !Self::safe_tile(x as i32, y as i32))
                })
            })
            .collect();
        let nav = NavigationGrid::new(size.x as usize, size.y as usize, costs).unwrap();
        let guard_nav = NavigationGrid::new(size.x as usize, size.y as usize, guard_costs).unwrap();
        let mut guard_walls = walls.clone();
        guard_walls.push(Aabb2::new(SAFE_MIN, SAFE_MAX).unwrap());
        Self {
            tiles,
            bounds: Aabb2::new(Vec2::ZERO, size).unwrap(),
            walls,
            train,
            journal,
            nut,
            patrol,
            nav,
            guard_nav,
            guard_walls,
        }
    }

    pub fn depth_layer(&self, ground: Vec2) -> i32 {
        // Ground layers begin at zero. Keep the northernmost wall and
        // every actor in front of the floor regardless of map height.
        let distance_from_north = (self.bounds.max().y - ground.y).max(0.0);
        // Reserve sublayers for the parts of a single animated actor.
        (1 + (64.0 * distance_from_north).round() as i32) * 8
    }

    pub fn tiles(&self) -> impl Iterator<Item = (Vec2, u8)> + '_ {
        self.tiles.iter().enumerate().flat_map(|(y, row)| {
            row.iter()
                .enumerate()
                .map(move |(x, &tile)| (Vec2::new(x as f32, y as f32) + Vec2::splat(0.5), tile))
        })
    }

    pub fn tile(&self, x: i32, y: i32) -> u8 {
        self.tiles
            .get(y as usize)
            .and_then(|row| row.get(x as usize))
            .copied()
            .unwrap_or(b'#')
    }

    pub fn clear(&self, from: Vec2, to: Vec2) -> bool {
        grid_sight_2d(from, to, 96, |x, y| self.tile(x, y) == b'#') == GridSight2d::Clear
    }

    pub fn click_route(&self, from: Vec2, to: Vec2) -> Option<Vec<Vec2>> {
        let cell = to.floor();
        if !to.is_finite() || self.tile(cell.x as i32, cell.y as i32) == b'#' {
            return None;
        }
        let target = if self.body_clear(to, to, 0.23) {
            to
        } else {
            to.clamp(cell + Vec2::splat(0.24), cell + Vec2::splat(0.76))
        };
        let origin = from.floor();
        if self.body_clear(from, target, 0.23) {
            return Some(vec![target]);
        }
        let start = self.nav.cell(origin.x as usize, origin.y as usize)?;
        let end = self.nav.cell(cell.x as usize, cell.y as usize)?;
        let options = RouteOptions {
            revision: 0,
            half_extent: 0.23,
            blocked: None,
        };
        let mut search = RouteSearch::new(&self.nav, start, end, options);
        let RouteStatus::Found(path) = search.advance(&self.nav, options.revision, &mut 2048)
        else {
            return None;
        };
        let mut route: Vec<_> = path
            .into_iter()
            .filter_map(|cell| self.nav.coordinates(cell))
            .map(|(x, y)| Vec2::new(x as f32 + 0.5, y as f32 + 0.5))
            .collect();
        if route.len() > 1 && self.body_clear(from, route[1], 0.23) {
            route.remove(0);
        }
        if route.len() > 1 && self.body_clear(route[route.len() - 2], target, 0.23) {
            route.pop();
        }
        if route.last() != Some(&target) {
            route.push(target);
        }
        Some(self.round_route(from, &route))
    }

    fn round_route(&self, from: Vec2, points: &[Vec2]) -> Vec<Vec2> {
        let mut rounded = Vec::new();
        let mut previous = from;
        for pair in points.windows(2) {
            let [corner, next] = [pair[0], pair[1]];
            if let Some(curve) = self.corner_path(previous, corner, next) {
                rounded.extend(curve);
            } else {
                rounded.push(corner);
            }
            previous = corner;
        }
        rounded.extend(points.last().copied());
        rounded
    }

    pub fn corner_path(&self, from: Vec2, corner: Vec2, next: Vec2) -> Option<Vec<Vec2>> {
        let incoming = (corner - from).normalize_or_zero();
        let outgoing = (next - corner).normalize_or_zero();
        let angle = incoming.perp_dot(outgoing).atan2(incoming.dot(outgoing));
        if !(0.08..=2.1).contains(&angle.abs()) {
            return None;
        }
        let max_cut = 0.4 * from.distance(corner).min(corner.distance(next));
        for radius in [1.0, 0.6, 0.35] {
            let cut = radius * (angle.abs() * 0.5).tan();
            if cut > max_cut {
                continue;
            }
            let enter = corner - incoming * cut;
            let exit = corner + outgoing * cut;
            let center = enter + incoming.perp() * (radius * angle.signum());
            let start = enter - center;
            let samples = (angle.abs() / 0.045).ceil() as usize;
            let curve: Vec<_> = (0..samples)
                .map(|index| {
                    let rotation = Vec2::from_angle(angle * index as f32 / samples as f32);
                    center + rotation.rotate(start)
                })
                .chain(std::iter::once(exit))
                .collect();
            if std::iter::once(from)
                .chain(curve.iter().copied())
                .zip(curve.iter().copied().chain(std::iter::once(next)))
                .all(|(a, b)| self.body_clear(a, b, CAT_HALF_EXTENT))
            {
                return Some(curve);
            }
        }
        None
    }

    pub fn route_step(
        &self,
        route: &std::collections::VecDeque<Vec2>,
        origin: Vec2,
        mut distance: f32,
    ) -> (Vec2, usize) {
        let mut previous = origin;
        let mut reached = 0;
        for (index, &point) in route.iter().enumerate() {
            let segment = point - previous;
            let length = segment.length();
            let endpoint = if length <= distance {
                point
            } else {
                previous + segment.normalize_or_zero() * distance
            };
            if !self.body_clear(origin, endpoint, CAT_HALF_EXTENT) {
                break;
            }
            if length > distance {
                return (endpoint - origin, reached);
            }
            distance -= length;
            previous = point;
            reached += 1;
            if route.get(index + 1).is_some_and(|&next| {
                segment
                    .perp_dot(next - point)
                    .atan2(segment.dot(next - point))
                    .abs()
                    > PLANTED_TURN_ANGLE
            }) {
                break;
            }
        }
        (previous - origin, reached)
    }

    pub fn body_clear(&self, from: Vec2, to: Vec2, half: f32) -> bool {
        let delta = to - from;
        !self.walls.iter().any(|wall| {
            let min = wall.min() - Vec2::splat(half - 0.00001);
            let max = wall.max() + Vec2::splat(half - 0.00001);
            let (mut near, mut far) = (0.0_f32, 1.0_f32);
            for axis in 0..2 {
                if delta[axis].abs() < 0.000001 {
                    if from[axis] < min[axis] || from[axis] > max[axis] {
                        return false;
                    }
                } else {
                    let a = (min[axis] - from[axis]) / delta[axis];
                    let b = (max[axis] - from[axis]) / delta[axis];
                    near = near.max(a.min(b));
                    far = far.min(a.max(b));
                    if near > far {
                        return false;
                    }
                }
            }
            true
        })
    }

    pub fn in_safe_zone(point: Vec2) -> bool {
        point.cmpge(SAFE_MIN).all() && point.cmplt(SAFE_MAX).all()
    }

    pub fn safe_tile(x: i32, y: i32) -> bool {
        Self::in_safe_zone(Vec2::new(x as f32, y as f32))
    }

    pub fn guard_clear(&self, from: Vec2, to: Vec2, protected: bool) -> bool {
        grid_sight_2d(from, to, 96, |x, y| {
            self.tile(x, y) == b'#' || (protected && Self::safe_tile(x, y))
        }) == GridSight2d::Clear
    }

    pub fn guard_route(&self, from: Vec2, to: Vec2, protected: bool) -> Vec<Vec2> {
        let nav = if protected {
            &self.guard_nav
        } else {
            &self.nav
        };
        let cell = |p: Vec2| nav.cell(p.x as usize, p.y as usize);
        let (Some(from), Some(to)) = (cell(from), cell(to)) else {
            return Vec::new();
        };
        let mut search = PathSearch::new(nav, from, to, None);
        let PathStatus::Found(path) = search.advance(nav, &mut 2048) else {
            return Vec::new();
        };
        path.into_iter()
            .skip(1)
            .filter_map(|cell| nav.coordinates(cell))
            .map(|(x, y)| Vec2::new(x as f32, y as f32) + Vec2::splat(0.5))
            .collect()
    }
}

fn braking_speed(distance: f32, corner_speed: f32, braking: f32, seconds: f32) -> f32 {
    if seconds <= 0.0 {
        return corner_speed;
    }
    let decrement = braking * seconds;
    let budget = distance / seconds;
    // Invert the sum of fixed-step speeds v, v - decrement, ... down
    // to the corner speed. The continuous envelope would run out of
    // distance in the middle of the last step and clip its displacement.
    let linear = corner_speed + decrement * 0.5;
    let steps = ((linear * linear + 2.0 * decrement * budget).sqrt() - linear) / decrement;
    let completed = steps.floor();
    let boundary = corner_speed + completed * decrement;
    let within_step = budget / (completed + 1.0) + completed * decrement * 0.5;
    boundary.max(within_step)
}

pub fn route_speed_limit(
    route: &std::collections::VecDeque<Vec2>,
    origin: Vec2,
    braking: f32,
    seconds: f32,
) -> f32 {
    let mut previous = origin;
    let mut distance = 0.0;
    let mut limit = f32::INFINITY;
    for (index, &point) in route.iter().enumerate() {
        let incoming = point - previous;
        let length = incoming.length();
        distance += length;
        let corner_speed = if let Some(&next) = route.get(index + 1) {
            let outgoing = next - point;
            let angle = incoming
                .perp_dot(outgoing)
                .atan2(incoming.dot(outgoing))
                .abs();
            if angle <= 0.02 {
                previous = point;
                continue;
            }
            if angle > PLANTED_TURN_ANGLE {
                0.0
            } else {
                CAT_TURN_RATE * outgoing.length() / angle
            }
        } else {
            0.0
        };
        limit = limit.min(braking_speed(distance, corner_speed, braking, seconds));
        previous = point;
    }
    limit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corner_near_doorway_uses_only_the_clear_radius() {
        let level = Level::terminal();
        let from = Vec2::new(5.5, 6.5);
        let corner = Vec2::new(2.5, 6.5);
        let to = Vec2::new(2.5, 4.5);
        let curve = level.corner_path(from, corner, to).unwrap();
        assert!(curve[0].x < 3.3, "{curve:?}");
        assert!(
            std::iter::once(from)
                .chain(curve.iter().copied())
                .zip(curve.iter().copied().chain(std::iter::once(to)))
                .all(|(a, b)| level.body_clear(a, b, CAT_HALF_EXTENT))
        );
    }

    #[test]
    fn expanded_training_yard_and_loading_loop_keep_their_routes() {
        let level = Level::terminal();
        assert_eq!(level.bounds.max(), Vec2::new(40.0, 18.0));
        let north_wall = level.depth_layer(Vec2::new(12.5, 17.5));
        let north_lane = level.depth_layer(Vec2::new(12.5, 16.5));
        assert!(north_wall - 4 > 0 && north_lane - 4 > north_wall);
        assert_eq!(SAFE_MAX - SAFE_MIN, Vec2::new(14.0, 8.0));
        assert!(Level::in_safe_zone(level.train));
        assert!(
            level
                .patrol
                .iter()
                .all(|&point| !Level::in_safe_zone(point))
        );
        assert!(level.body_clear(Vec2::new(1.5, 8.5), Vec2::new(14.5, 8.5), CAT_HALF_EXTENT));
        let north_bay = Vec2::new(27.5, 15.5);
        for (start, target) in [
            (level.train, level.journal),
            (level.journal, north_bay),
            (north_bay, level.train),
        ] {
            let path = level.click_route(start, target).unwrap();
            assert_eq!(path.last(), Some(&target));
            assert!(
                std::iter::once(start)
                    .chain(path.iter().copied())
                    .zip(path.iter().copied())
                    .all(|(from, to)| level.body_clear(from, to, CAT_HALF_EXTENT))
            );
        }
    }

    #[test]
    fn clear_click_preserves_exact_target_and_wall_click_is_rejected() {
        let level = Level::terminal();
        let start = Vec2::new(2.74, 8.5);
        let target = Vec2::new(4.1, 8.5);
        assert_eq!(level.click_route(start, target), Some(vec![target]));
        assert!(level.click_route(start, Vec2::new(0.5, 0.5)).is_none());
        let route = level.click_route(start, level.journal).unwrap();
        assert!(route.len() > 1);
        assert!(
            std::iter::once(start)
                .chain(route.iter().copied())
                .zip(route.iter().copied())
                .all(|(from, to)| level.body_clear(from, to, 0.23))
        );
    }
}
