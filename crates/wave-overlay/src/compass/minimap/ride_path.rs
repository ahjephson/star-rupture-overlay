use super::{Frame, map_pixel, rotate_offset};
use starrupture_observation_model::compass::ZiplineRoute;

const CURRENT: [u8; 4] = [104, 205, 255, 255];
const ADJACENT: [u8; 4] = [77, 149, 189, 255];
const STROKE_PIXELS: [[i32; 2]; 5] = [[0, 0], [-1, 0], [1, 0], [0, -1], [0, 1]];

pub(super) fn paint(out: &mut [u8], frame: &Frame, route: &ZiplineRoute) {
    let center = [frame.side / 2, frame.map_height / 2];
    let project = |point: [f32; 2]| {
        let pixel = map_pixel(point.map(f64::from))?;
        let delta = [0, 1].map(|axis| f64::from(pixel[axis] - frame.center[axis]));
        let rotated = rotate_offset(delta, -frame.rotation);
        Some([0, 1].map(|axis| f64::from(center[axis]) + rotated[axis]))
    };
    // Draw the current span last at joins, before drawing the player and other icons.
    for (span, color) in route
        .adjacent
        .iter()
        .map(|span| (span, ADJACENT))
        .chain(std::iter::once((&route.current, CURRENT)))
    {
        for pair in span.windows(2) {
            if let (Some(a), Some(b)) = (project(pair[0]), project(pair[1])) {
                paint_segment(out, [frame.side, frame.map_height], a, b, color);
            }
        }
    }
}

fn paint_segment(
    out: &mut [u8],
    [width, height]: [i32; 2],
    a: [f64; 2],
    b: [f64; 2],
    color: [u8; 4],
) {
    let delta = [b[0] - a[0], b[1] - a[1]];
    let mut enter: f64 = 0.;
    let mut exit: f64 = 1.;
    // Keep a centerline on the border when its stroke reaches the map interior.
    for (axis, max) in [width - 1, height - 1].into_iter().enumerate() {
        let origin = a[axis];
        let speed = delta[axis];
        let max = f64::from(max);
        if speed == 0. {
            if !(0. ..=max).contains(&origin) {
                return;
            }
        } else {
            let t0 = -origin / speed;
            let t1 = (max - origin) / speed;
            enter = enter.max(t0.min(t1));
            exit = exit.min(t0.max(t1));
        }
    }
    if enter > exit {
        return;
    }
    let position = |t: f64| [0, 1].map(|axis| (a[axis] + delta[axis] * t).round() as i32);
    let [mut x, mut y] = position(enter);
    let [end_x, end_y] = position(exit);
    let dx = (end_x - x).abs();
    let dy = -(end_y - y).abs();
    let sx = (end_x - x).signum();
    let sy = (end_y - y).signum();
    let mut error = dx + dy;
    loop {
        for [dx, dy] in STROKE_PIXELS {
            let pixel_x = x + dx;
            let pixel_y = y + dy;
            if (1..width - 1).contains(&pixel_x) && (1..height - 1).contains(&pixel_y) {
                let index = (pixel_y * width + pixel_x) as usize * 4;
                out[index..index + 4].copy_from_slice(&color);
            }
        }
        if (x, y) == (end_x, end_y) {
            break;
        }
        let next = 2 * error;
        if next >= dy {
            error += dy;
            x += sx;
        }
        if next <= dx {
            error += dx;
            y += sy;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_draws_to_both_viewbox_edges_before_the_player_reaches_a_join() {
        use super::super::{MAP_PIVOT, MAP_TILE_WORLD_UNITS, TILE};

        let side = 224;
        let map_height = 170;
        let center = [500, 500];
        let point = |x: i32| {
            std::array::from_fn(|i| {
                let pixel = [center[0] + x, center[1]][i];
                (MAP_PIVOT[i] + (f64::from(pixel) + 0.5) * MAP_TILE_WORLD_UNITS / f64::from(TILE))
                    as f32
            })
        };
        let route = ZiplineRoute {
            current: vec![point(-35), point(35)],
            adjacent: vec![
                vec![point(-140), point(-80)],
                vec![point(-80), point(-35)],
                vec![point(35), point(80)],
                vec![point(80), point(140)],
            ],
        };
        for rotation in [0, 35, 90] {
            let frame = Frame {
                layer: starrupture_observation_model::compass::TerrainLayer::Initial,
                side,
                alpha: 255,
                map_height,
                center,
                heading: Some(0),
                rotation,
                pin: None,
                revision: 0,
                markers: [None; 4],
                quartz_caves: Default::default(),
                landmark_unlocked: [false, false, true, false],
                zipline_visible: false,
                riding_zipline: true,
                zipline_route: None,
                fog_enabled: false,
                fog: None,
            };
            let mut pixels = vec![0; (side * map_height * 4) as usize];
            paint(&mut pixels, &frame, &route);
            let color = |x, y| {
                let i = ((y * side + x) * 4) as usize;
                &pixels[i..i + 4]
            };
            assert_eq!(color(side / 2, map_height / 2), CURRENT);
            if rotation == 90 {
                for y in [1, map_height - 2] {
                    assert_eq!(color(side / 2, y), ADJACENT);
                }
            } else {
                // At 35 degrees the line must extend farther than half the map width
                // in world pixels to reach both side edges near the corners.
                for x in [1, side - 2] {
                    let edge_y = map_height / 2
                        - (f64::from(x - side / 2) * f64::from(rotation).to_radians().tan()).round()
                            as i32;
                    assert_eq!(color(x, edge_y), ADJACENT);
                }
            }
        }
    }

    #[test]
    fn long_span_is_clipped_inside_the_map_border() {
        for (center_y, painted_rows) in [(3., 2..=4), (0., 1..=1), (7., 6..=6)] {
            let mut pixels = [0; 12 * 8 * 4];
            paint_segment(&mut pixels, [12, 8], [-10_000., center_y], [10_000., center_y], CURRENT);
            for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                let expected = if painted_rows.contains(&(i / 12)) && (1..11).contains(&(i % 12)) {
                    CURRENT
                } else {
                    [0; 4]
                };
                assert_eq!(*pixel, expected);
            }
        }
    }
}
