use zmk_studio_api::proto::zmk::keymap::KeyPhysicalAttrs;
use zmk_studio_api::{
    transport::{PlatformBleError, PlatformBleTransport},
    StudioClient,
};

fn mac_device_id_json(id: &str) -> std::borrow::Cow<'_, str> {
    if id.starts_with('"') {
        id.into()
    } else {
        serde_json::to_string(id)
            .expect("strings are JSON serializable")
            .into()
    }
}

/// Open a synchronous Studio session. Run this and its calls off the UI thread.
pub fn connect(id: &str) -> Result<StudioClient<PlatformBleTransport>, PlatformBleError> {
    let transport = if cfg!(target_os = "macos") {
        PlatformBleTransport::connect_device(&mac_device_id_json(id))?
    } else {
        PlatformBleTransport::connect_device(id)?
    };
    Ok(StudioClient::new(transport))
}

#[cfg(test)]
#[test]
fn accepts_copied_uuid_with_or_without_json_quotes() {
    let raw = "d2c58a84-df1c-ba21-113b-2cbb0c223351";
    let quoted = format!("\"{raw}\"");
    assert_eq!(mac_device_id_json(raw), quoted);
    assert_eq!(mac_device_id_json(&quoted), quoted);
}

/// Key corners in key units, clockwise from the unrotated top-left corner.
pub fn key_corners(key: &KeyPhysicalAttrs) -> [[f32; 2]; 4] {
    let [x, y, w, h] = [
        key.x as f32,
        key.y as f32,
        key.width as f32,
        key.height as f32,
    ];
    let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    if key.r == 0 {
        return corners.map(|[x, y]| [x / 100.0, y / 100.0]);
    }
    let [rx, ry] = [key.rx as f32, key.ry as f32];
    let (sin, cos) = (key.r as f32 / 100.0).to_radians().sin_cos();
    corners.map(|[x, y]| {
        let (dx, dy) = (x - rx, y - ry);
        [
            (rx + dx * cos - dy * sin) / 100.0,
            (ry + dx * sin + dy * cos) / 100.0,
        ]
    })
}

/// Bounding box of every key corner, `[min_x, min_y, max_x, max_y]` in key units.
pub fn layout_extent(keys: &[KeyPhysicalAttrs]) -> [f32; 4] {
    let mut extent = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for [x, y] in keys.iter().flat_map(key_corners) {
        extent = [extent[0].min(x), extent[1].min(y), extent[2].max(x), extent[3].max(y)];
    }
    if keys.is_empty() { [0.0; 4] } else { extent }
}

/// Whether `point` lies inside the convex quadrilateral `corners` (any winding).
pub fn point_in_polygon(point: [f32; 2], corners: &[[f32; 2]]) -> bool {
    let mut sign = 0.0_f32;
    for i in 0..corners.len() {
        let [ax, ay] = corners[i];
        let [bx, by] = corners[(i + 1) % corners.len()];
        let cross = (bx - ax) * (point[1] - ay) - (by - ay) * (point[0] - ax);
        if cross == 0.0 { continue; }
        if sign == 0.0 { sign = cross.signum(); } else if sign != cross.signum() { return false; }
    }
    true
}

/// Index of the key under `point` (key units), honoring rotation. The last match wins so keys drawn later are on top.
pub fn hit_test(keys: &[KeyPhysicalAttrs], point: [f32; 2]) -> Option<usize> {
    keys.iter().rposition(|key| point_in_polygon(point, &key_corners(key)))
}

/// Rounds the corners of a convex quadrilateral. Returns a closed outline as points (no repeated end point).
pub fn rounded_polygon(corners: &[[f32; 2]; 4], radius: f32, steps: usize) -> Vec<[f32; 2]> {
    let mut outline = Vec::with_capacity(4 * (steps + 1));
    for i in 0..4 {
        let prev = corners[(i + 3) % 4];
        let here = corners[i];
        let next = corners[(i + 1) % 4];
        let unit = |from: [f32; 2], to: [f32; 2]| {
            let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
            let len = (dx * dx + dy * dy).sqrt().max(f32::EPSILON);
            ([dx / len, dy / len], len)
        };
        let (to_prev, prev_len) = unit(here, prev);
        let (to_next, next_len) = unit(here, next);
        let r = radius.min(prev_len / 2.0).min(next_len / 2.0);
        let start = [here[0] + to_prev[0] * r, here[1] + to_prev[1] * r];
        let end = [here[0] + to_next[0] * r, here[1] + to_next[1] * r];
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            let (a, b) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t));
            let c = t * t;
            outline.push([
                a * start[0] + b * here[0] + c * end[0],
                a * start[1] + b * here[1] + c * end[1],
            ]);
        }
    }
    outline
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_thumb_keys_rotate_in_opposite_directions_around_their_pivots() {
        let left = KeyPhysicalAttrs {
            width: 100,
            height: 100,
            x: 450,
            y: 312,
            r: 1200,
            rx: 450,
            ry: 412,
        };
        let right = KeyPhysicalAttrs {
            width: 100,
            height: 100,
            x: 850,
            y: 312,
            r: -1200,
            rx: 950,
            ry: 412,
        };
        let left = key_corners(&left);
        let right = key_corners(&right);
        assert_eq!(left[3], [4.5, 4.12]);
        assert_eq!(right[2], [9.5, 4.12]);
        assert!((left[0][0] - 4.707912).abs() < 0.00001);
        assert!((left[0][1] - 3.1418524).abs() < 0.00001);
        assert!((left[0][0] + right[1][0] - 14.0).abs() < 0.00001);
        assert!((left[0][1] - right[1][1]).abs() < 0.00001);
    }

    fn thumb(x: i32, y: i32, r: i32, rx: i32, ry: i32) -> KeyPhysicalAttrs {
        KeyPhysicalAttrs { width: 100, height: 100, x, y, r, rx, ry }
    }

    #[test]
    fn hit_test_follows_the_rotated_outline_of_real_thumb_keys() {
        // Real Toucan thumbs: index 38 (left inner, +24°) and 39 (right inner, -24°).
        let keys = [thumb(350, 312, 0, 0, 0), thumb(450, 312, 1200, 450, 412), thumb(548, 328, 2400, 548, 433), thumb(752, 328, -2400, 852, 433)];
        let center = |key: &KeyPhysicalAttrs| {
            let c = key_corners(key);
            [(c[0][0] + c[2][0]) / 2.0, (c[0][1] + c[2][1]) / 2.0]
        };
        for (i, key) in keys.iter().enumerate() {
            assert_eq!(hit_test(&keys, center(key)), Some(i));
        }
        // A point inside the unrotated bounding box of key 2 but outside its rotated body.
        let corner = key_corners(&keys[2]);
        let (min_x, min_y) = (corner.iter().map(|c| c[0]).fold(f32::MAX, f32::min), corner.iter().map(|c| c[1]).fold(f32::MAX, f32::min));
        assert!(!point_in_polygon([min_x + 0.01, min_y + 0.01], &corner));
        assert_eq!(hit_test(&keys, [20.0, 20.0]), None);
    }

    #[test]
    fn extent_covers_rotated_keys() {
        let keys = [thumb(0, 0, 0, 0, 0), thumb(450, 312, 1200, 450, 412)];
        let [min_x, min_y, max_x, max_y] = layout_extent(&keys);
        assert_eq!((min_x, min_y), (0.0, 0.0));
        assert!(max_x > 5.4 && max_y > 4.12);
    }

    #[test]
    fn rounded_polygon_stays_inside_the_key() {
        let key = thumb(450, 312, 1200, 450, 412);
        let corners = key_corners(&key);
        let outline = rounded_polygon(&corners, 0.1, 4);
        assert_eq!(outline.len(), 20);
        assert!(outline.iter().all(|p| point_in_polygon(*p, &corners) || {
            // Points lie on the boundary within float tolerance.
            let eps = 1e-3;
            point_in_polygon([p[0] + eps, p[1]], &corners) || point_in_polygon([p[0] - eps, p[1]], &corners)
                || point_in_polygon([p[0], p[1] + eps], &corners) || point_in_polygon([p[0], p[1] - eps], &corners)
        }));
    }
}
