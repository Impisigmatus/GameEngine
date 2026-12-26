pub use glam::{Mat4, Quat, Vec2, Vec3};

use crate::{PhysicalPosition, PhysicalSize};

/// A model transform from local coordinates to world coordinates.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Transform {
    pub position: Vec3,
    /// Unit quaternion representing the rotation.
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl Transform {
    /// Apply scale, rotation, and translation in that order.
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.position)
    }
}

/// A 2D camera centered at `position`, with world X right and world Y up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrthographicCamera {
    pub position: Vec2,
    /// Height of the visible area in world units. It must be finite and positive.
    pub height: f32,
}

impl OrthographicCamera {
    /// Build a projection and view matrix for the physical viewport.
    ///
    /// The world plane at Z = 0 maps to depth 0.5 in WGPU's [0, 1] range.
    /// Returns `None` if the camera or viewport cannot produce a finite projection.
    pub fn view_projection(&self, viewport: PhysicalSize<u32>) -> Option<Mat4> {
        let scale = self.projection_scale(viewport)?;
        // A right-handed view looking down -Z, with positive world Z nearer.
        let translation = -self.position * scale;
        Some(Mat4::from_cols(
            Vec3::new(scale.x, 0.0, 0.0).extend(0.0),
            Vec3::new(0.0, scale.y, 0.0).extend(0.0),
            Vec3::new(0.0, 0.0, -0.5).extend(0.0),
            translation.extend(0.5).extend(1.0),
        ))
    }

    /// Convert a point on Z = 0 to physical pixels from the viewport's top left.
    ///
    /// Points outside the viewport are allowed and produce off-screen coordinates.
    pub fn world_to_screen(
        &self,
        world: Vec2,
        viewport: PhysicalSize<u32>,
    ) -> Option<PhysicalPosition<f64>> {
        let scale = self.projection_scale(viewport)?;
        let x = (f64::from(world.x) - f64::from(self.position.x)) * f64::from(scale.x);
        let y = (f64::from(world.y) - f64::from(self.position.y)) * f64::from(scale.y);
        (x.is_finite() && y.is_finite()).then(|| {
            PhysicalPosition::new(
                (1.0 + x) * 0.5 * f64::from(viewport.width),
                (1.0 - y) * 0.5 * f64::from(viewport.height),
            )
        })
    }

    /// Convert physical pixels from the viewport's top left to the world plane Z = 0.
    ///
    /// Points outside the viewport are allowed and are not clamped.
    pub fn screen_to_world(
        &self,
        screen: PhysicalPosition<f64>,
        viewport: PhysicalSize<u32>,
    ) -> Option<Vec2> {
        let scale = self.projection_scale(viewport)?;
        let x = screen.x / f64::from(viewport.width) * 2.0 - 1.0;
        let y = 1.0 - screen.y / f64::from(viewport.height) * 2.0;
        let world = Vec2::new(
            (x / f64::from(scale.x) + f64::from(self.position.x)) as f32,
            (y / f64::from(scale.y) + f64::from(self.position.y)) as f32,
        );
        world.is_finite().then_some(world)
    }

    fn projection_scale(&self, viewport: PhysicalSize<u32>) -> Option<Vec2> {
        if viewport.width == 0
            || viewport.height == 0
            || !self.height.is_finite()
            || self.height <= 0.0
        {
            return None;
        }
        let aspect = f64::from(viewport.width) / f64::from(viewport.height);
        let height = f64::from(self.height);
        let scale = Vec2::new((2.0 / (height * aspect)) as f32, (2.0 / height) as f32);
        (scale.is_finite() && scale.x > 0.0 && scale.y > 0.0 && (self.position * scale).is_finite())
            .then_some(scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn transform_defaults_to_identity_and_applies_scale_before_rotation_and_translation() {
        assert_eq!(Transform::default().matrix(), Mat4::IDENTITY);
        let transform = Transform {
            position: Vec3::new(3.0, 4.0, 5.0),
            rotation: Quat::from_rotation_z(FRAC_PI_2),
            scale: Vec3::new(2.0, 3.0, 4.0),
        };
        let point = transform
            .matrix()
            .transform_point3(Vec3::new(1.0, 2.0, 3.0));
        assert!(point.abs_diff_eq(Vec3::new(-3.0, 6.0, 17.0), 1.0e-5));
    }

    #[test]
    fn camera_axes_and_projection_match_the_physical_pixel_viewport() {
        let camera = OrthographicCamera {
            position: Vec2::new(2.0, -3.0),
            height: 4.0,
        };
        let viewport = PhysicalSize::new(800, 400);
        let corner = camera.position + Vec2::new(-4.0, 2.0);
        let clip = camera
            .view_projection(viewport)
            .unwrap()
            .transform_point3(corner.extend(0.0));
        assert!(clip.abs_diff_eq(Vec3::new(-1.0, 1.0, 0.5), 1.0e-6));
        assert_eq!(
            camera.world_to_screen(corner, viewport),
            Some(PhysicalPosition::new(0.0, 0.0))
        );
        assert_eq!(
            camera.world_to_screen(camera.position, viewport),
            Some(PhysicalPosition::new(400.0, 200.0))
        );
        assert_eq!(
            camera.screen_to_world(PhysicalPosition::new(800.0, 400.0), viewport),
            Some(camera.position + Vec2::new(4.0, -2.0))
        );
    }

    #[test]
    fn camera_round_trips_at_different_aspects_and_physical_scales() {
        let camera = OrthographicCamera {
            position: Vec2::new(-4.0, -2.0),
            height: 8.0,
        };
        let world = Vec2::new(-3.0, -1.0);
        let reference = camera
            .world_to_screen(world, PhysicalSize::new(800, 600))
            .unwrap();
        let hidpi = camera
            .world_to_screen(world, PhysicalSize::new(1600, 1200))
            .unwrap();
        assert_eq!(
            hidpi,
            PhysicalPosition::new(reference.x * 2.0, reference.y * 2.0)
        );

        for viewport in [
            PhysicalSize::new(800, 600),
            PhysicalSize::new(1600, 1200),
            PhysicalSize::new(400, 900),
        ] {
            let screen = camera.world_to_screen(world, viewport).unwrap();
            let scale_x = screen.x - f64::from(viewport.width) * 0.5;
            let scale_y = f64::from(viewport.height) * 0.5 - screen.y;
            assert!((scale_x - scale_y).abs() < 1.0e-5);
            let restored = camera.screen_to_world(screen, viewport).unwrap();
            assert!(restored.abs_diff_eq(world, 1.0e-6));
        }
    }

    #[test]
    fn camera_rejects_empty_viewports_and_invalid_values() {
        let mut camera = OrthographicCamera {
            position: Vec2::ZERO,
            height: 2.0,
        };
        let viewport = PhysicalSize::new(800, 600);
        let empty = PhysicalSize::new(0, 600);
        assert!(camera.view_projection(empty).is_none());
        assert!(camera.world_to_screen(Vec2::ZERO, empty).is_none());
        assert!(
            camera
                .screen_to_world(PhysicalPosition::new(0.0, 0.0), empty)
                .is_none()
        );
        assert!(camera.world_to_screen(Vec2::NAN, viewport).is_none());
        assert!(
            camera
                .screen_to_world(PhysicalPosition::new(f64::NAN, 0.0), viewport)
                .is_none()
        );
        for height in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            camera.height = height;
            assert!(camera.view_projection(viewport).is_none());
        }
    }
}
