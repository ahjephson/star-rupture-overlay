use super::{Frame, map_pixel};
use starrupture_observation_model::compass::ZiplineRoute;

const CURRENT: [u8; 4] = [0, 224, 255, 255];
const INACTIVE: [u8; 4] = [184, 184, 184, 255];
const JOIN_TOLERANCE: f32 = 50.;
const STROKE_PIXELS: [[i32; 2]; 5] = [[0, 0], [-1, 0], [1, 0], [0, -1], [0, 1]];

pub(super) fn paint(out: &mut [u8], frame: &Frame, route: Option<&ZiplineRoute>) {
    let highlight = frame.highlight_ridden_zipline && route.is_some();
    for highlighted in [false, true] {
        if (highlighted && !highlight) || (!highlighted && !frame.show_zipline_routes) {
            continue;
        }
        for (index, segment) in frame.zipline_segments.iter().enumerate() {
            if (highlight && frame.zipline_highlight.contains(index)) != highlighted {
                continue;
            }
            if route.is_some_and(|route| {
                same_span(*segment, &route.current)
                    || route.adjacent.iter().any(|span| same_span(*segment, span))
            }) {
                // Prefer the sampled spline over drawing its endpoint chord underneath.
                continue;
            }
            paint_span(
                out,
                frame,
                segment,
                if highlighted {
                    CURRENT
                } else {
                    INACTIVE
                },
            );
        }
    }
    if let Some(route) = route
        && (frame.show_zipline_routes || highlight)
    {
        let color = if highlight {
            CURRENT
        } else {
            INACTIVE
        };
        for span in &route.adjacent {
            paint_span(out, frame, span, color);
        }
        paint_span(out, frame, &route.current, color);
    }
}

fn same_span([a, b]: [[f32; 2]; 2], span: &[[f32; 2]]) -> bool {
    let (Some(&start), Some(&end)) = (span.first(), span.last()) else {
        return false;
    };
    let near = |[x, y]: [f32; 2], [ax, ay]: [f32; 2]| {
        (x - ax).powi(2) + (y - ay).powi(2) <= JOIN_TOLERANCE.powi(2)
    };
    (near(a, start) && near(b, end)) || (near(a, end) && near(b, start))
}

fn paint_span(out: &mut [u8], frame: &Frame, span: &[[f32; 2]], color: [u8; 4]) {
    let project =
        |point: [f32; 2]| map_pixel(point.map(f64::from)).map(|pixel| frame.screen_position(pixel));
    for pair in span.windows(2) {
        if let (Some(a), Some(b)) = (project(pair[0]), project(pair[1])) {
            paint_segment(out, [frame.side, frame.map_height], a, b, color);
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
        let offset_point = |x| {
            let [x, y] = point(x);
            [x, y + 6000.]
        };
        let mut highlight = starrupture_observation_model::compass::ZiplineHighlight::default();
        for index in 0..3 {
            highlight.insert(index);
        }
        let route = ZiplineRoute {
            current: vec![point(-35), point(35)],
            adjacent: vec![
                vec![point(-280), point(-80)],
                vec![point(-80), point(-35)],
                vec![point(35), point(80)],
                vec![point(80), point(280)],
            ],
        };
        for (rotation, zoom) in [0, 35, 90]
            .into_iter()
            .flat_map(|rotation| super::super::Zoom::LEVELS.map(move |zoom| (rotation, zoom)))
        {
            let frame = Frame {
                layer: starrupture_observation_model::compass::TerrainLayer::Initial,
                side,
                alpha: 255,
                zoom,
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
                show_zipline_routes: true,
                highlight_ridden_zipline: true,
                zipline_highlight: highlight,
                zipline_segments: vec![
                    [point(35), point(-35)],
                    [point(-35), point(-280)],
                    [point(35), point(280)],
                    [offset_point(-280), offset_point(280)],
                ]
                .into(),
                fog_enabled: false,
                fog: None,
            };
            let mut pixels = vec![0; (side * map_height * 4) as usize];
            let center_at = ((map_height / 2 * side + side / 2) * 4) as usize;
            paint(&mut pixels, &frame, None);
            assert_eq!(pixels[center_at..][..4], INACTIVE);
            assert!(!pixels.as_chunks::<4>().0.contains(&CURRENT));
            pixels.fill(0);
            paint(&mut pixels, &frame, Some(&route));
            let color = |x, y| {
                let i = ((y * side + x) * 4) as usize;
                &pixels[i..i + 4]
            };
            assert_eq!(color(side / 2, map_height / 2), CURRENT);
            if rotation == 90 {
                for y in [1, map_height - 2] {
                    assert_eq!(color(side / 2, y), CURRENT);
                }
            } else {
                // At 35 degrees the line must extend farther than half the map width
                // in world pixels to reach both side edges near the corners.
                for x in [1, side - 2] {
                    let edge_y = map_height / 2
                        - (f64::from(x - side / 2) * f64::from(rotation).to_radians().tan()).round()
                            as i32;
                    assert_eq!(color(x, edge_y), CURRENT);
                }
            }

            // Even when the native ride sample contains only the current spline, the
            // registry continues the highlight to both edges. A parallel zipline stays grey.
            pixels.fill(0);
            let short = ZiplineRoute {
                current: route.current.clone(),
                adjacent: Vec::new(),
            };
            paint(&mut pixels, &frame, Some(&short));
            let color_at = |x, y| {
                let at = ((y * side + x) * 4) as usize;
                &pixels[at..at + 4]
            };
            if rotation == 90 {
                assert_eq!(color_at(side / 2, 1), CURRENT);
                assert_eq!(color_at(side / 2, map_height - 2), CURRENT);
            } else {
                for x in [1, side - 2] {
                    let y = map_height / 2
                        - (f64::from(x - side / 2) * f64::from(rotation).to_radians().tan()).round()
                            as i32;
                    assert_eq!(color_at(x, y), CURRENT);
                }
            }
            let [x, y] = frame
                .screen_position(map_pixel(offset_point(0).map(f64::from)).unwrap())
                .map(|value| value.round() as i32);
            assert_eq!(color_at(x, y), INACTIVE);

            for (routes, ridden, route_color, other_color) in [
                (false, false, [0; 4], [0; 4]),
                (false, true, CURRENT, [0; 4]),
                (true, false, INACTIVE, INACTIVE),
            ] {
                let settings_frame = Frame {
                    show_zipline_routes: routes,
                    highlight_ridden_zipline: ridden,
                    ..frame.clone()
                };
                pixels.fill(0);
                paint(&mut pixels, &settings_frame, Some(&short));
                let other = ((y * side + x) * 4) as usize;
                assert_eq!(pixels[center_at..][..4], route_color);
                assert_eq!(pixels[other..][..4], other_color);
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
