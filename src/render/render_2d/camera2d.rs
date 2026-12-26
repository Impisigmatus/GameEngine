use std::time::Duration;

use crate::{Aabb2, OrthographicCamera, PhysicalSize, Vec2};

/// A smoothly following orthographic camera with bounded zoom.
pub struct Camera2d {
    camera: OrthographicCamera,
    snap: bool,
}

impl Default for Camera2d {
    fn default() -> Self {
        Self {
            camera: OrthographicCamera {
                position: Vec2::ZERO,
                height: 1.4,
            },
            snap: true,
        }
    }
}

impl Camera2d {
    /// The projection shared by drawing and pointer coordinate conversions.
    pub fn projection(&self) -> &OrthographicCamera {
        &self.camera
    }

    /// Multiply the visible world height by a positive zoom factor.
    pub fn zoom(&mut self, factor: f32) {
        if factor.is_finite() && factor > 0.0 {
            self.camera.height = (self.camera.height * factor).clamp(0.65, 3.0);
        }
    }

    /// Snap to the next valid target while preserving zoom.
    pub fn reset(&mut self) {
        self.snap = true;
    }

    /// Advance following and constrain the visible rectangle to the scene.
    pub fn update(
        &mut self,
        target: Vec2,
        bounds: Option<Aabb2>,
        viewport: PhysicalSize<u32>,
        elapsed: Duration,
    ) {
        if viewport.width == 0 || viewport.height == 0 || !target.is_finite() {
            return;
        }

        let half_height = self.camera.height * 0.5;
        let half_view = Vec2::new(
            half_height * viewport.width as f32 / viewport.height as f32,
            half_height,
        );
        let constrain = |position: Vec2| {
            bounds.map_or(position, |bounds| {
                let center = bounds.min() * 0.5 + bounds.max() * 0.5;
                let low = (bounds.min() + half_view).min(center);
                let high = (bounds.max() - half_view).max(center);
                position.clamp(low, high)
            })
        };
        let target = constrain(target);
        self.camera.position = if self.snap {
            target
        } else {
            let blend = -(-8.0 * elapsed.as_secs_f32()).exp_m1();
            constrain(self.camera.position.lerp(target, blend))
        };
        self.snap = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_smoothly_and_resets_to_the_new_target() {
        let viewport = PhysicalSize::new(800, 600);
        let mut camera = Camera2d::default();
        camera.update(Vec2::ZERO, None, viewport, Duration::ZERO);
        camera.update(Vec2::X, None, viewport, Duration::from_millis(100));
        assert!((camera.projection().position.x - (1.0 - (-0.8f32).exp())).abs() < 1e-6);
        camera.reset();
        camera.update(Vec2::Y, None, PhysicalSize::new(0, 0), Duration::ZERO);
        camera.update(Vec2::Y, None, viewport, Duration::ZERO);
        assert_eq!(camera.projection().position, Vec2::Y);
    }

    #[test]
    fn clamps_view_and_centers_axes_that_do_not_fit() {
        let bounds = Aabb2::new(Vec2::ZERO, Vec2::new(4.0, 1.0));
        let mut camera = Camera2d::default();
        camera.update(
            Vec2::ZERO,
            bounds,
            PhysicalSize::new(800, 400),
            Duration::ZERO,
        );
        assert_eq!(camera.projection().position, Vec2::new(1.4, 0.5));
        camera.update(
            Vec2::ZERO,
            bounds,
            PhysicalSize::new(1600, 800),
            Duration::ZERO,
        );
        assert_eq!(camera.projection().position, Vec2::new(1.4, 0.5));
        camera.update(
            Vec2::ZERO,
            bounds,
            PhysicalSize::new(1600, 400),
            Duration::ZERO,
        );
        assert_eq!(camera.projection().position, Vec2::new(2.0, 0.5));
        camera.zoom(0.001);
        assert_eq!(camera.projection().height, 0.65);
        camera.zoom(100.0);
        assert_eq!(camera.projection().height, 3.0);
    }
}
