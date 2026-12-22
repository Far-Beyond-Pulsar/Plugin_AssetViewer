//! The mesh viewport's projection, on the engine's depth convention
//! (`helio_core::depth`: reversed Z, no far plane).

/// Vertical field of view of the mesh viewport.
pub(crate) const FOV_Y: f32 = std::f32::consts::FRAC_PI_4;

/// How much of the gap between the eye and the model the near plane may take.
/// A point of the model at least `gap` away lies at a view depth of at least
/// `gap * cos(angle off the view axis)`, so this keeps everything up to 75
/// degrees off the axis in front of the plane.
const GAP_FRACTION: f32 = 0.25;

/// The nearest the plane ever gets, as a fraction of the model's radius: used
/// with the eye at or inside the model's bounds.
const RADIUS_FRACTION: f32 = 1e-3;

/// Near-plane distance for a model bounded by the sphere `center`/`radius`
/// seen from `eye`. It scales with the model and the camera, so a model of
/// any size is never cut by a fixed number.
pub(crate) fn near_plane(eye: [f32; 3], center: [f32; 3], radius: f32) -> f32 {
    let radius = radius.max(f32::MIN_POSITIVE);
    let distance = glam::Vec3::from(eye).distance(glam::Vec3::from(center));
    let gap = (distance - radius).max(0.0);
    (gap * GAP_FRACTION)
        .max(radius * RADIUS_FRACTION)
        .max(f32::MIN_POSITIVE)
}

/// Column-major projection for the viewport's view space, where the camera
/// looks along +Z (`view_matrix`): the engine projection (which looks along
/// -Z) with Z mirrored.
pub(crate) fn projection(aspect: f32, near: f32) -> [[f32; 4]; 4] {
    (helio_core::depth::perspective(FOV_Y, aspect, near)
        * glam::Mat4::from_scale(glam::Vec3::new(1.0, 1.0, -1.0)))
    .to_cols_array_2d()
}

/// The matrix of the flat UV layout: vertices pass through, at a depth that
/// passes the reversed depth test against the cleared buffer.
pub(crate) const UV_LAYOUT_MATRIX: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.5, 1.0],
];

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Mat4, Vec3, Vec4};

    /// The clip-space depth of a view-space point `(x, y, z)`, `z` forward,
    /// or `None` when the depth range clips it.
    fn depth(eye: Vec3, forward: Vec3, radius: f32, point: Vec3) -> Option<f32> {
        let near = near_plane(eye.into(), [0.0; 3], radius);
        let right = forward.any_orthonormal_vector();
        let up = forward.cross(right);
        let relative = point - eye;
        let view = Vec3::new(relative.dot(right), relative.dot(up), relative.dot(forward));
        let clip =
            Mat4::from_cols_array_2d(&projection(16.0 / 9.0, near)) * Vec4::from((view, 1.0));
        (clip.w > 0.0 && clip.z >= 0.0 && clip.z <= clip.w).then(|| clip.z / clip.w)
    }

    /// Every point of the model in front of the camera is kept, from far
    /// away, close up and from inside the bounds, at any model size.
    #[test]
    fn the_model_is_not_clipped_at_any_size_or_distance() {
        for radius in [1e-4_f32, 0.87, 1.0, 5e4] {
            // Far, near, just off the surface, and inside the bounds.
            for distance in [100.0_f32, 3.0, 1.05, 0.5, 0.0] {
                let eye = Vec3::new(0.0, 0.0, distance * radius);
                let forward = Vec3::NEG_Z;
                // The nearest point of the bounds ahead of the eye, and the
                // farthest one.
                let ahead = if distance > 1.0 {
                    Vec3::new(0.0, 0.0, radius)
                } else {
                    eye + forward * (radius * 0.01)
                };
                let back = Vec3::new(0.0, 0.0, -radius);
                let near = depth(eye, forward, radius, ahead);
                let far = depth(eye, forward, radius, back);
                assert!(near.is_some(), "near side, r={radius} d={distance}");
                assert!(far.is_some(), "far side, r={radius} d={distance}");
                // Reversed Z: nearer is larger, and both beat the clear value.
                assert!(near > far, "r={radius} d={distance} {near:?} {far:?}");
                assert!(far.unwrap() > helio_core::depth::CLEAR);
            }
        }
    }

    /// The old matrix clipped everything nearer than 0.2, twice its near
    /// plane: the viewport's closest orbit must now show the surface.
    #[test]
    fn the_surface_is_visible_at_the_closest_orbit_distance() {
        // The normalized model fits a unit box; the camera can orbit to 0.2
        // from its middle and fly closer.
        let radius = 3f32.sqrt() * 0.5;
        let eye = Vec3::new(0.0, 0.0, 0.55);
        assert!(depth(eye, Vec3::NEG_Z, radius, Vec3::new(0.0, 0.0, 0.5)).is_some());
    }

    #[test]
    fn a_point_off_the_view_axis_is_kept() {
        let radius = 1.0;
        let eye = Vec3::new(0.0, 0.0, 3.0);
        // Sixty degrees off the axis, on the nearest shell of the bounds.
        let point = eye + Vec3::new(3f32.sqrt(), 0.0, -1.0).normalize() * 2.0;
        assert!(depth(eye, Vec3::NEG_Z, radius, point).is_some());
    }

    #[test]
    fn the_uv_layout_passes_the_depth_test() {
        let clip = Mat4::from_cols_array_2d(&UV_LAYOUT_MATRIX) * Vec4::new(0.25, -0.5, 0.0, 1.0);
        assert_eq!((clip.x, clip.y, clip.w), (0.25, -0.5, 1.0));
        assert!(clip.z > helio_core::depth::CLEAR && clip.z <= 1.0);
    }
}
