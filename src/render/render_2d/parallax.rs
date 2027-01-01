use crate::Vec2;

/// A sprite layer's camera-relative motion, evaluated from its original position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParallaxLayer2d {
    origin: Vec2,
    factor: Vec2,
}

impl ParallaxLayer2d {
    /// Each axis interpolates from screen-fixed (0) to world-fixed (1).
    /// Finite factors outside this interval extrapolate.
    pub fn new(origin: Vec2, factor: Vec2) -> Option<Self> {
        (origin.is_finite() && factor.is_finite()).then_some(Self { origin, factor })
    }

    /// Compute the world position without changing the layer's origin.
    /// An invalid camera or an overflowing result returns the origin.
    pub fn position(&self, camera: Vec2) -> Vec2 {
        let position = self.origin + camera * (Vec2::ONE - self.factor);
        if position.is_finite() {
            position
        } else {
            self.origin
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_each_axis_from_the_original_position() {
        let origin = Vec2::new(0.5, 1.0);
        let layer = ParallaxLayer2d::new(origin, Vec2::new(0.0, 1.0)).unwrap();
        assert_eq!(layer.position(Vec2::new(2.0, -3.0)), Vec2::new(2.5, 1.0));
        assert_eq!(layer.position(Vec2::new(-2.0, 3.0)), Vec2::new(-1.5, 1.0));
        assert_eq!(layer.position(Vec2::ZERO), origin);
        assert_eq!(layer.position(Vec2::splat(f32::NAN)), origin);
        assert!(ParallaxLayer2d::new(origin, Vec2::splat(f32::INFINITY)).is_none());
    }
}
