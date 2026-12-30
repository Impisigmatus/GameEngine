use glam::DVec2;

use crate::{Aabb2, Mat4, Vec2};

const MAX_POLYGON_VERTICES: usize = 16;

#[derive(Clone, Debug)]
enum Shape {
    Circle(f32),
    Polygon(Vec<Vec2>),
}

/// Local convex geometry for the opt-in shape physics world.
#[derive(Clone, Debug)]
pub struct Shape2d(Shape);

impl Shape2d {
    pub fn circle(radius: f32) -> Option<Self> {
        (radius.is_finite() && radius > 0.0).then_some(Self(Shape::Circle(radius)))
    }

    /// Build a strictly convex polygon from 3–16 boundary vertices in either winding.
    /// The final vertex must not duplicate the first one.
    pub fn convex_polygon(vertices: &[Vec2]) -> Option<Self> {
        if !(3..=MAX_POLYGON_VERTICES).contains(&vertices.len())
            || vertices.iter().any(|point| !point.is_finite())
        {
            return None;
        }
        let points: Vec<_> = vertices.iter().map(|point| point.as_dvec2()).collect();
        let winding = turn(points[0], points[1], points[2]).signum();
        // Testing every vertex against every edge also rejects self-intersecting
        // polygons that make consecutive turns in the same direction.
        for (index, &start) in points.iter().enumerate() {
            let end_index = (index + 1) % points.len();
            for (other, &point) in points.iter().enumerate() {
                if other != index
                    && other != end_index
                    && winding * turn(start, points[end_index], point) <= 0.0
                {
                    return None;
                }
            }
        }
        Some(Self(Shape::Polygon(vertices.to_vec())))
    }
}

/// A circle or a convex polygon expressed in entity-local coordinates.
#[derive(Clone, Debug)]
pub struct ShapeCollider2d {
    shape: Shape2d,
}

impl ShapeCollider2d {
    pub fn new(shape: Shape2d) -> Self {
        Self { shape }
    }

    /// Return the enclosure of the transformed shape in world XY.
    /// A circle requires an orthogonal, uniformly scaled XY basis.
    pub fn bounds(&self, matrix: Mat4) -> Option<Aabb2> {
        self.geometry(matrix)?.bounds()
    }

    /// Test for overlap with positive area. Boundary contact is excluded.
    pub fn overlaps(&self, matrix: Mat4, other: &Self, other_matrix: Mat4) -> bool {
        self.geometry(matrix)
            .zip(other.geometry(other_matrix))
            .is_some_and(|(first, second)| first.overlaps(&second))
    }

    /// Sweep this shape by a world-space displacement against a stationary shape.
    /// An initial overlap has fraction zero. Boundary contacts count when
    /// the moving shape approaches the other shape.
    pub fn cast(
        &self,
        matrix: Mat4,
        delta: Vec2,
        other: &Self,
        other_matrix: Mat4,
    ) -> Option<ShapeCastHit2d> {
        if !delta.is_finite() {
            return None;
        }
        let moving = self.geometry(matrix)?;
        let stationary = other.geometry(other_matrix)?;
        let hit = moving.cast(delta.as_dvec2(), &stationary)?;
        Some(ShapeCastHit2d {
            fraction: hit.fraction as f32,
            normal: hit.normal.as_vec2(),
        })
    }

    pub(super) fn geometry(&self, matrix: Mat4) -> Option<Geometry> {
        if !matrix.is_finite() {
            return None;
        }
        let center = matrix.w_axis.truncate().truncate().as_dvec2();
        let x = matrix.x_axis.truncate().truncate().as_dvec2();
        let y = matrix.y_axis.truncate().truncate().as_dvec2();
        let geometry = match &self.shape.0 {
            Shape::Circle(radius) => {
                let x_scale = x.length();
                let y_scale = y.length();
                let basis_scale = x_scale.max(y_scale);
                if basis_scale == 0.0
                    || (x_scale - y_scale).abs() > 1e-5 * basis_scale
                    || x.dot(y).abs() > 1e-5 * basis_scale * basis_scale
                {
                    return None;
                }
                Geometry {
                    vertices: vec![center],
                    radius: f64::from(*radius) * x_scale,
                }
            }
            Shape::Polygon(vertices) => {
                let orientation = x.perp_dot(y);
                if orientation == 0.0 {
                    return None;
                }
                let points = convex_hull(
                    vertices
                        .iter()
                        .map(|&point| center + x * f64::from(point.x) + y * f64::from(point.y))
                        .collect(),
                );
                if points.len() < 3 {
                    return None;
                }
                Geometry {
                    vertices: points,
                    radius: 0.0,
                }
            }
        };
        geometry.bounds()?;
        Some(geometry)
    }
}

/// Earliest contact along a translation, expressed in world coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeCastHit2d {
    /// Fraction of the supplied displacement in the range [0, 1].
    pub fraction: f32,
    /// Outward normal of the stationary shape at contact.
    pub normal: Vec2,
}

/// A membership bitmask and a bitmask of layers this collider can contact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CollisionFilter2d {
    pub layer: u32,
    pub mask: u32,
}

impl CollisionFilter2d {
    /// Both participants must accept the other's layer.
    pub const fn allows(self, other: Self) -> bool {
        self.layer & other.mask != 0 && other.layer & self.mask != 0
    }
}

impl Default for CollisionFilter2d {
    fn default() -> Self {
        Self {
            layer: 1,
            mask: u32::MAX,
        }
    }
}

/// Marks a collider as a nonblocking overlap sensor.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sensor2d;

#[derive(Clone)]
pub(super) struct Geometry {
    vertices: Vec<DVec2>,
    radius: f64,
}

pub(super) struct Contact {
    pub(super) fraction: f64,
    pub(super) normal: DVec2,
    pub(super) depth: f64,
}

impl Geometry {
    pub(super) fn from_bounds(bounds: Aabb2) -> Self {
        let min = bounds.min().as_dvec2();
        let max = bounds.max().as_dvec2();
        Self {
            vertices: vec![min, DVec2::new(max.x, min.y), max, DVec2::new(min.x, max.y)],
            radius: 0.0,
        }
    }

    pub(super) fn bounds(&self) -> Option<Aabb2> {
        let (min, max) = self.extents();
        Aabb2::new(
            Vec2::new(round_down(min.x), round_down(min.y)),
            Vec2::new(round_up(max.x), round_up(max.y)),
        )
    }

    fn extents(&self) -> (DVec2, DVec2) {
        let mut min = DVec2::splat(f64::INFINITY);
        let mut max = DVec2::splat(f64::NEG_INFINITY);
        for &vertex in &self.vertices {
            min = min.min(vertex);
            max = max.max(vertex);
        }
        (min - self.radius, max + self.radius)
    }

    pub(super) fn translate(&mut self, offset: DVec2) {
        for vertex in &mut self.vertices {
            *vertex += offset;
        }
    }

    pub(super) fn overlaps(&self, other: &Self) -> bool {
        let (min, max) = self.extents();
        let (other_min, other_max) = other.extents();
        if !min.cmplt(other_max).all() || !max.cmpgt(other_min).all() {
            return false;
        }
        let expanded = self.configuration_obstacle(other);
        expanded.signed_distance(DVec2::ZERO).0 < 0.0
    }

    pub(super) fn cast(&self, delta: DVec2, other: &Self) -> Option<Contact> {
        let (min, max) = self.extents();
        let (other_min, other_max) = other.extents();
        // Inclusive broad phase preserves casts that end exactly at contact.
        let swept_min = min + delta.min(DVec2::ZERO);
        let swept_max = max + delta.max(DVec2::ZERO);
        if !swept_min.cmple(other_max).all() || !swept_max.cmpge(other_min).all() {
            return None;
        }
        let expanded = self.configuration_obstacle(other);
        expanded.raycast(delta)
    }

    // Translating the moving origin into the Minkowski difference is equivalent
    // to moving the entire shape into the stationary collider. Each circle is a
    // point with a radius, so the difference is a convex hull with round corners.
    fn configuration_obstacle(&self, other: &Self) -> Self {
        let points = other
            .vertices
            .iter()
            .flat_map(|&stationary| self.vertices.iter().map(move |&moving| stationary - moving))
            .collect();
        Self {
            vertices: convex_hull(points),
            radius: self.radius + other.radius,
        }
    }

    fn edges(&self) -> impl Iterator<Item = (DVec2, DVec2)> + '_ {
        self.vertices
            .iter()
            .copied()
            .zip(self.vertices.iter().copied().cycle().skip(1))
            .filter(|(start, end)| start != end)
    }

    fn signed_distance(&self, point: DVec2) -> (f64, DVec2) {
        if self.vertices.len() == 1 {
            let offset = point - self.vertices[0];
            return (
                offset.length() - self.radius,
                offset.try_normalize().unwrap_or(DVec2::X),
            );
        }
        let mut face = (f64::NEG_INFINITY, DVec2::X);
        let mut closest = (f64::INFINITY, DVec2::ZERO);
        for (start, end) in self.edges() {
            let edge = end - start;
            let unit = edge.normalize();
            let normal = DVec2::new(unit.y, -unit.x);
            let offset = point - start;
            let distance = normal.dot(offset);
            if distance > face.0 {
                face = (distance, normal);
            }
            let relative = offset - unit * unit.dot(offset).clamp(0.0, edge.length());
            let squared = relative.length_squared();
            if squared < closest.0 {
                closest = (squared, relative);
            }
        }
        if face.0 <= 0.0 {
            (face.0 - self.radius, face.1)
        } else {
            (
                closest.0.sqrt() - self.radius,
                closest.1.try_normalize().unwrap_or(face.1),
            )
        }
    }

    fn raycast(&self, delta: DVec2) -> Option<Contact> {
        if self.radius == 0.0 {
            return self.raycast_polygon(delta);
        }
        let (distance, normal) = self.signed_distance(DVec2::ZERO);
        let entering = distance == 0.0 && delta.dot(normal) < 0.0;
        if distance < 0.0 || entering {
            return Some(Contact {
                fraction: 0.0,
                normal,
                depth: -distance,
            });
        }
        if distance == 0.0 || delta == DVec2::ZERO {
            return None;
        }
        let mut first: Option<Contact> = None;
        let mut consider = |fraction: f64, normal: DVec2| {
            if (0.0..=1.0).contains(&fraction)
                && first.as_ref().is_none_or(|hit| fraction < hit.fraction)
            {
                first = Some(Contact {
                    fraction,
                    normal,
                    depth: 0.0,
                });
            }
        };
        for (start, end) in self.edges() {
            let edge = end - start;
            let unit = edge.normalize();
            let normal = DVec2::new(unit.y, -unit.x);
            let speed = normal.dot(delta);
            if speed >= 0.0 {
                continue;
            }
            let fraction = (normal.dot(start) + self.radius) / speed;
            let along = (delta * fraction - start).dot(unit);
            if (0.0..=edge.length()).contains(&along) {
                consider(fraction, normal);
            }
        }
        let length = delta.length();
        let axis = delta / length;
        for &vertex in &self.vertices {
            let across = axis.perp_dot(vertex);
            let half_chord_squared = self.radius * self.radius - across * across;
            if half_chord_squared < 0.0 {
                continue;
            }
            let fraction = (axis.dot(vertex) - half_chord_squared.sqrt()) / length;
            let normal = (delta * fraction - vertex) / self.radius;
            consider(fraction, normal);
        }
        first
    }

    fn raycast_polygon(&self, delta: DVec2) -> Option<Contact> {
        let mut entry = f64::NEG_INFINITY;
        let mut exit = f64::INFINITY;
        let mut entry_edge = DVec2::ZERO;
        let mut nearest = (f64::INFINITY, DVec2::ZERO);
        for (start, end) in self.edges() {
            let edge = end - start;
            let offset = edge.perp_dot(-start);
            let speed = edge.perp_dot(delta);
            let depth = offset / edge.length();
            if depth < nearest.0 {
                nearest = (depth, edge);
            }
            if speed > 0.0 {
                let fraction = -offset / speed;
                if fraction > entry {
                    entry = fraction;
                    entry_edge = edge;
                }
            } else if speed < 0.0 {
                exit = exit.min(-offset / speed);
            } else if offset <= 0.0 {
                // A parallel ray on this plane never enters the polygon's interior.
                return None;
            }
        }
        let outward = |edge: DVec2| DVec2::new(edge.y, -edge.x).normalize();
        if nearest.0 > 0.0 {
            return Some(Contact {
                fraction: 0.0,
                normal: outward(nearest.1),
                depth: nearest.0,
            });
        }
        // A vertex graze has no interval inside the polygon and cannot block
        // motion. A genuine entry at the end of the displacement still counts.
        ((0.0..=1.0).contains(&entry) && entry < exit).then(|| Contact {
            fraction: entry,
            normal: outward(entry_edge),
            depth: 0.0,
        })
    }
}

fn round_down(value: f64) -> f32 {
    let rounded = value as f32;
    if f64::from(rounded) > value {
        rounded.next_down()
    } else {
        rounded
    }
}

fn round_up(value: f64) -> f32 {
    let rounded = value as f32;
    if f64::from(rounded) < value {
        rounded.next_up()
    } else {
        rounded
    }
}

fn turn(start: DVec2, next: DVec2, end: DVec2) -> f64 {
    (next - start).perp_dot(end - start)
}

fn convex_hull(mut points: Vec<DVec2>) -> Vec<DVec2> {
    points.sort_unstable_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if points.len() <= 2 {
        return points;
    }
    let mut hull = Vec::with_capacity(points.len());
    for direction in [false, true] {
        let start = hull.len();
        for index in 0..points.len() {
            let point = points[if direction {
                points.len() - 1 - index
            } else {
                index
            }];
            while hull.len() >= start + 2
                && turn(hull[hull.len() - 2], hull[hull.len() - 1], point) <= 0.0
            {
                hull.pop();
            }
            hull.push(point);
        }
        hull.pop();
    }
    hull
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Quat, Vec3};

    #[test]
    fn convex_polygon_rejects_repeated_concave_and_crossed_vertices() {
        let rectangle = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
        assert!(Shape2d::convex_polygon(&rectangle).is_some());
        assert!(Shape2d::convex_polygon(&[Vec2::ZERO, Vec2::ONE, Vec2::X, Vec2::Y]).is_none());
        assert!(Shape2d::convex_polygon(&[Vec2::ZERO, Vec2::X, Vec2::X, Vec2::Y]).is_none());
        assert!(
            Shape2d::convex_polygon(&[Vec2::ZERO, Vec2::X, Vec2::splat(0.2), Vec2::Y]).is_none()
        );
    }

    #[test]
    fn circle_cast_hits_a_polygon_corner_without_enclosure_false_positive() {
        let circle = ShapeCollider2d::new(Shape2d::circle(0.5).unwrap());
        let target = ShapeCollider2d::new(
            Shape2d::convex_polygon(&[Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y]).unwrap(),
        );
        let at = |xy: Vec2| Mat4::from_translation(xy.extend(0.0));
        assert!(!circle.overlaps(at(Vec2::splat(-0.4)), &target, Mat4::IDENTITY));
        assert!(circle.overlaps(at(Vec2::splat(-0.3)), &target, Mat4::IDENTITY));
        let hit = circle
            .cast(
                at(Vec2::splat(-1.0)),
                Vec2::ONE * 2.0,
                &target,
                Mat4::IDENTITY,
            )
            .unwrap();
        assert!((hit.fraction - (1.0 - 0.5 / 2.0_f32.sqrt()) / 2.0).abs() < 1e-6);
        assert!(hit.normal.abs_diff_eq(-Vec2::ONE.normalize(), 1e-6));
    }

    #[test]
    fn polygon_cast_allows_sliding_along_an_edge_past_its_corner() {
        let polygon = ShapeCollider2d::new(
            Shape2d::convex_polygon(&[Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y]).unwrap(),
        );
        let at = |x, y| Mat4::from_translation(Vec3::new(x, y, 0.0));
        assert!(
            polygon
                .cast(at(-2.0, 1.0), Vec2::X * 4.0, &polygon, Mat4::IDENTITY)
                .is_none()
        );
        assert!(
            polygon
                .cast(at(-2.0, 0.0), Vec2::new(4.0, 4.0), &polygon, Mat4::IDENTITY,)
                .is_none()
        );
        let hit = polygon
            .cast(at(-2.0, 0.9), Vec2::X * 4.0, &polygon, Mat4::IDENTITY)
            .unwrap();
        assert_eq!(hit.fraction, 0.25);
        assert_eq!(hit.normal, Vec2::NEG_X);
    }

    #[test]
    fn circles_require_a_uniform_nonsheared_world_basis() {
        let circle = ShapeCollider2d::new(Shape2d::circle(1.0).unwrap());
        let projected = Mat4::from_scale(Vec3::new(1.0, 2.0, 1.0));
        assert!(circle.bounds(projected).is_none());
        let reflected = Mat4::from_scale_rotation_translation(
            Vec3::new(-2.0, 2.0, 1.0),
            Quat::from_rotation_z(1.0),
            Vec3::ZERO,
        );
        assert!(
            circle
                .bounds(reflected)
                .unwrap()
                .max()
                .abs_diff_eq(Vec2::splat(2.0), 1e-6)
        );
    }
}
