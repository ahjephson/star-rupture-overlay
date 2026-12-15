use super::{Frame, ICON_COUNT, Pixels, Surface, icon_size, map_pixel, paint_icon};
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

const LEGEND_PADDING: i32 = 4;
const MAX_LEGEND_FONT_HEIGHT: i32 = 21;

fn legend_icon_slot_width(side: i32) -> i32 {
    (side / 8).min(40)
}

fn legend_text_inset(side: i32) -> i32 {
    legend_icon_slot_width(side) + LEGEND_PADDING * 2
}

pub(super) fn legend_font_height(side: i32) -> i32 {
    // Leave room for GDI glyph advances to round to whole pixels.
    let text_width = side / 2 - legend_text_inset(side) - LEGEND_PADDING;
    ((text_width - 3) / 5).min(MAX_LEGEND_FONT_HEIGHT)
}

fn legend_line_height(side: i32) -> i32 {
    legend_font_height(side) + 6
}

fn legend_row_height(side: i32) -> i32 {
    legend_line_height(side) * 2 + LEGEND_PADDING
}

pub(super) fn legend_icon_center(side: i32) -> [i32; 2] {
    [LEGEND_PADDING + legend_icon_slot_width(side) / 2, legend_row_height(side) / 2]
}

pub(super) const MARKERS: [(&str, [u8; 3]); 4] = [
    ("Habitat", [255, 233, 189]),
    ("Base Core", [255, 198, 125]),
    ("Zipline", [104, 205, 255]),
    ("Teleporter", [232, 164, 223]),
];

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Marker {
    pub(super) center: [i32; 2],
    metres: u32,
    at_edge: bool,
}

fn edge_icon_size(side: i32) -> i32 {
    (side * 3 + 2) / 4
}

impl Marker {
    pub(super) fn paint(self, out: &mut [u8], width: i32, pixels: &[u8], color: [u8; 3]) {
        let side = icon_size(width);
        let size_and_opacity = if self.at_edge {
            paint_edge_tick(out, width, self.center, color);
            (edge_icon_size(side), 191)
        } else {
            (side, 255)
        };
        paint_icon(out, width, self.center, pixels, 0, color, size_and_opacity);
    }
}

fn paint_edge_tick(out: &mut [u8], width: i32, [x, y]: [i32; 2], color: [u8; 3]) {
    let stride = width as usize * 4;
    let height = (out.len() / stride) as i32;
    let edges = [
        (x, [1, y], [0, 1]),
        (width - 1 - x, [width - 2, y], [0, 1]),
        (y, [x, 1], [1, 0]),
        (height - 1 - y, [x, height - 2], [1, 0]),
    ];
    let (_, [x, y], [dx, dy]) = edges.into_iter().min_by_key(|edge| edge.0).unwrap();
    for step in -4..=4 {
        let px = (x + dx * step).clamp(1, width - 2) as usize;
        let py = (y + dy * step).clamp(1, height - 2) as usize;
        let at = py * stride + px * 4;
        out[at..at + 4].copy_from_slice(&[color[0], color[1], color[2], 255]);
    }
}

pub(super) fn show_zipline(
    was_visible: bool,
    player: [f64; 2],
    endpoint: Option<[f64; 2]>,
    riding: bool,
) -> bool {
    let Some(endpoint) = endpoint.filter(|_| !riding) else {
        return false;
    };
    // Thresholds are in world units (100 per metre).
    let hide_within = if was_visible {
        3000.
    } else {
        3500.
    };
    (endpoint[0] - player[0]).hypot(endpoint[1] - player[1]) > hide_within
}

pub(super) fn place(
    [width, height]: [i32; 2],
    player: [f64; 2],
    points: [Option<[f64; 2]>; 4],
    rotation: i32,
    zoom: super::Zoom,
) -> [Option<Marker>; 4] {
    let center = [width / 2, height / 2];
    let side = icon_size(width);
    let full_inset = side / 2 + 3;
    let reduced_inset = edge_icon_size(side) / 2 + 3;
    let Some(player_pixel) = map_pixel(player) else {
        return [None; 4];
    };
    let offset =
        |pixel: [i32; 2]| std::array::from_fn::<_, 2, _>(|axis| pixel[axis] - player_pixel[axis]);
    let mut markers = [None; 4];
    // Preserve the bearing at the edge and the terrain pixel inside it, even when glyphs overlap.
    for (index, point) in points.into_iter().enumerate() {
        let Some((point, pixel)) =
            point.and_then(|point| map_pixel(point).map(|pixel| (point, pixel)))
        else {
            continue;
        };
        // Compose subtracts the same player pixel from the terrain's origin.
        let [dx, dy] = super::rotate_offset(offset(pixel).map(f64::from), -rotation)
            .map(|axis| axis * zoom.scale());
        let room_x = if dx < 0. {
            center[0]
        } else {
            width - 1 - center[0]
        };
        let room_y = if dy < 0. {
            center[1]
        } else {
            height - 1 - center[1]
        };
        let at_edge =
            dx.abs() > f64::from(room_x - full_inset) || dy.abs() > f64::from(room_y - full_inset);
        let inset = if at_edge {
            reduced_inset
        } else {
            full_inset
        };
        let [right, bottom] = [width - 1 - inset, height - 1 - inset];
        let span = (dx.abs() / f64::from(room_x - inset)).max(dy.abs() / f64::from(room_y - inset));
        let projected = [
            (center[0] + (dx / span.max(1.)).round() as i32).clamp(inset, right),
            (center[1] + (dy / span.max(1.)).round() as i32).clamp(inset, bottom),
        ];
        let metres = ((point[0] - player[0]).hypot(point[1] - player[1]) / 100.).round() as u32;
        markers[index] = Some(Marker {
            center: projected,
            metres,
            at_edge,
        });
    }
    markers
}

pub(super) fn paint_footer(
    footer: &mut [u8],
    frame: &Frame,
    icons: &[Pixels; ICON_COUNT],
    border: [u8; 4],
) {
    if footer.is_empty() {
        return;
    }
    let stride = frame.side as usize * 4;
    for row in footer.chunks_exact_mut(stride) {
        row.as_chunks_mut::<4>().0.fill([31, 27, 23, 255]);
        row[..4].copy_from_slice(&border);
        row[stride - 4..].copy_from_slice(&border);
    }
    let bottom = footer.len() - stride;
    footer[bottom..].as_chunks_mut::<4>().0.fill(border);
    let row_height = legend_row_height(frame.side);
    for y in (row_height..frame.side - frame.map_height).step_by(row_height as usize) {
        let at = y as usize * stride;
        footer[at + 4..at + stride - 4].as_chunks_mut::<4>().0.fill([82, 73, 63, 255]);
    }
    for (index, _, left, _, top) in legend(frame) {
        if left != 0 {
            let at = left as usize * 4;
            for row in footer
                .chunks_exact_mut(stride)
                .skip((top + 5) as usize)
                .take((row_height - 10) as usize)
            {
                row[at..at + 4].copy_from_slice(&[82, 73, 63, 255]);
            }
        }
        let [icon_x, icon_y] = legend_icon_center(frame.side);
        paint_icon(
            footer,
            frame.side,
            [left + icon_x, top + icon_y],
            &icons[index + 2],
            0,
            MARKERS[index].1,
            (icon_size(frame.side) * 5 / 6, 255),
        );
    }
}

pub(super) fn legend_height(side: i32, [habitat, core, zipline, teleporter]: [bool; 4]) -> i32 {
    (i32::from(habitat || core) + i32::from(zipline || teleporter)) * legend_row_height(side)
}

fn legend(frame: &Frame) -> impl Iterator<Item = (usize, Option<Marker>, i32, i32, i32)> {
    let first_row_visible = frame.landmark_unlocked[0] || frame.landmark_unlocked[1];
    frame.landmark_unlocked.into_iter().enumerate().filter(|&(_, unlocked)| unlocked).map(
        move |(index, _)| {
            let column = (index % 2) as i32;
            let row = i32::from(index >= 2 && first_row_visible);
            (
                index,
                frame.markers[index],
                column * frame.side / 2,
                (column + 1) * frame.side / 2,
                row * legend_row_height(frame.side),
            )
        },
    )
}

pub(super) unsafe fn draw_labels(surface: &Surface, frame: &Frame) {
    if frame.map_height == frame.side {
        return;
    }
    // SAFETY: The caller has populated the owned DIB and has exclusive use of it.
    // GDI completes before alpha is restored in the opaque legend pixels.
    unsafe {
        let line_height = legend_line_height(frame.side);
        let text_inset = legend_text_inset(frame.side);
        for (index, marker, left, right, row) in legend(frame) {
            let detail = if index == 2 && frame.riding_zipline {
                "Riding".into()
            } else {
                marker.map_or_else(|| "—".into(), |marker| format!("{} m", marker.metres))
            };
            let top = frame.map_height + row;
            for (line, (label, color)) in
                [(MARKERS[index].0, 0x00ffffff), (detail.as_str(), 0x00d2c1b0)]
                    .into_iter()
                    .enumerate()
            {
                let text: Vec<u16> = label.encode_utf16().collect();
                let y = top + LEGEND_PADDING / 2 + line as i32 * line_height;
                let mut rect = RECT {
                    left: left + text_inset,
                    top: y,
                    right: right - LEGEND_PADDING,
                    bottom: y + line_height,
                };
                SetTextColor(surface.dc, color);
                DrawTextW(
                    surface.dc,
                    text.as_ptr(),
                    text.len() as i32,
                    &mut rect,
                    DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS | DT_LEFT,
                );
            }
        }
        GdiFlush();
        let start = frame.side as usize * frame.map_height as usize * 4;
        let footer = std::slice::from_raw_parts_mut(
            surface.bits.as_ptr().add(start),
            surface.pixels.len() - start,
        );
        for pixel in footer.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legend_rows_follow_unlocks_even_when_no_landmarks_are_placed() {
        let side = 224;
        let row_height = legend_row_height(side);
        let mut frame = Frame {
            layer: starrupture_observation_model::compass::TerrainLayer::Initial,
            side,
            alpha: 255,
            zoom: super::super::Zoom::Normal,
            center: [0; 2],
            heading: Some(0),
            rotation: 0,
            pin: None,
            revision: 0,
            markers: [None; 4],
            quartz_caves: Default::default(),
            landmark_unlocked: [true, true, false, false],
            map_height: side - row_height,
            zipline_visible: false,
            riding_zipline: false,
            zipline_route: None,
            show_zipline_routes: true,
            highlight_ridden_zipline: true,
            zipline_segments: Default::default(),
            zipline_highlight: Default::default(),
            fog_enabled: false,
            fog: None,
        };
        let cells = |frame: &Frame| {
            legend(frame).map(|(index, _, x, _, y)| (index, x, y)).collect::<Vec<_>>()
        };
        assert_eq!(legend_height(side, frame.landmark_unlocked), row_height);
        assert_eq!(cells(&frame), vec![(0, 0, 0), (1, 112, 0)]);
        frame.landmark_unlocked[3] = true;
        assert_eq!(legend_height(side, frame.landmark_unlocked), 2 * row_height);
        assert_eq!(cells(&frame), vec![(0, 0, 0), (1, 112, 0), (3, 112, row_height)]);
        frame.landmark_unlocked[2] = true;
        assert_eq!(
            cells(&frame),
            vec![(0, 0, 0), (1, 112, 0), (2, 0, row_height), (3, 112, row_height)]
        );
        assert_eq!(legend_height(side, [false; 4]), 0);
    }

    #[test]
    fn legend_text_fits_beside_centered_icons_at_every_minimap_width() {
        use super::super::{MAX_SIDE, MIN_SIDE};
        let _gdi = crate::fonts::GDI_TEST_LOCK.lock().unwrap();
        let _fonts = crate::fonts::Fonts::load().unwrap();
        let mut previous_font = 0;
        for side in MIN_SIDE..=MAX_SIDE {
            let icon_side = legend_icon_slot_width(side);
            let [icon_x, icon_y] = legend_icon_center(side);
            assert_eq!(icon_y * 2, legend_row_height(side));
            assert!(icon_y >= icon_side / 2 + LEGEND_PADDING);
            assert!(icon_x + icon_side / 2 < legend_text_inset(side));

            let font_height = legend_font_height(side);
            if font_height == previous_font {
                continue;
            }
            previous_font = font_height;
            let surface = Surface::with_font_height(side, side, font_height).unwrap();
            let width_available = side / 2 - legend_text_inset(side) - LEGEND_PADDING;
            for label in MARKERS.map(|(label, _)| label).into_iter().chain(["18000 m", "Riding"]) {
                let text: Vec<u16> = label.encode_utf16().collect();
                let mut rect = RECT::default();
                // SAFETY: The surface owns the font and DC. DrawTextW reads the UTF-16 buffer
                // and writes the bounding rectangle synchronously.
                let height = unsafe {
                    DrawTextW(
                        surface.dc,
                        text.as_ptr(),
                        text.len() as i32,
                        &mut rect,
                        DT_SINGLELINE | DT_NOPREFIX | DT_CALCRECT,
                    )
                };
                assert!(
                    (1..=legend_line_height(side)).contains(&height),
                    "{label}: {height}px high"
                );
                let width = rect.right - rect.left;
                assert!(
                    (1..=width_available).contains(&width),
                    "{label}: {width}px wide with {width_available}px at minimap width {side}"
                );
            }
        }
    }

    #[test]
    fn zipline_is_hidden_while_riding_or_nearby_and_has_a_reappearance_margin() {
        let visible =
            |was_visible, x, riding| show_zipline(was_visible, [0., 0.], Some([x, 0.]), riding);
        assert!(visible(false, 3501., false));
        assert!(visible(true, 3200., false));
        assert!(!visible(true, 3000., false));
        assert!(!visible(false, 3200., false));
        assert!(!visible(true, 8000., true));
        assert!(!show_zipline(true, [0., 0.], None, false));
    }

    #[test]
    fn crowded_offscreen_icons_keep_the_same_bearing() {
        let markers = place(
            [224, 185],
            [0., 0.],
            [Some([100_000., -100_000.]); 4],
            0,
            super::super::Zoom::Normal,
        );
        let marks = markers.map(|m| m.unwrap().center);
        assert!(marks.iter().all(|point| point.iter().any(|v| *v == 10 || *v == 213)));
        assert_eq!(marks, [marks[0]; 4]);
        assert_eq!(markers[0].unwrap().metres, 1414);
        assert!(markers.into_iter().flatten().all(|m| m.at_edge));
    }

    #[test]
    fn off_map_icons_are_three_quarter_size_and_blend_with_the_terrain() {
        let width = 224;
        let center = [112, 50];
        let inside = Marker {
            center,
            metres: 10,
            at_edge: false,
        };
        let outside = Marker {
            at_edge: true,
            ..inside
        };
        let art = vec![255; super::super::ICON_SIZE.pow(2) * 4];
        let background = [20, 30, 40, 255];
        let color = [220, 110, 40];
        let mut full = background.repeat(width as usize * 100);
        let mut edge = full.clone();
        inside.paint(&mut full, width, &art, color);
        outside.paint(&mut edge, width, &art, color);

        let offset = |dx| ((center[1] * width + center[0] + dx) * 4) as usize;
        assert_eq!(&full[offset(0)..][..4], &[220, 110, 40, 255]);
        assert_eq!(&edge[offset(0)..][..4], &[170, 90, 40, 255]);
        assert_eq!(&edge[offset(7)..][..4], &[170, 90, 40, 255]);
        assert_eq!(&edge[offset(8)..][..4], &background);
        assert_eq!(&full[offset(8)..][..4], &[220, 110, 40, 255]);
    }

    #[test]
    fn only_the_edge_marker_gets_a_frame_tick() {
        let positions = [Some([600., 0.]), Some([100_000., 0.]), None, None];
        let markers = place([224, 185], [0., 0.], positions, 0, super::super::Zoom::Normal);
        let art = vec![0; crate::compass::minimap::ICON_SIZE.pow(2) * 4];
        let mut pixels = vec![0; 224 * 185 * 4];
        let color = MARKERS[0].1;
        let near = markers[0].unwrap();
        let edge = markers[1].unwrap();
        near.paint(&mut pixels, 224, &art, color);
        edge.paint(&mut pixels, 224, &art, color);
        let pixel = |[x, y]: [i32; 2]| &pixels[(y as usize * 224 + x as usize) * 4..][..4];
        assert_eq!(pixel(near.center), &[0, 0, 0, 0]);
        assert_eq!(pixel(edge.center), &[0, 0, 0, 0]);
        assert_eq!(pixel([222, near.center[1] - 10]), &[0, 0, 0, 0]);
        assert_eq!(pixel([222, edge.center[1]]), &[255, 233, 189, 255]);
    }

    #[test]
    fn nearby_landmarks_can_overlap_the_player_and_each_other() {
        let point = Some([0., 0.]);
        let nearby = Some([4300., 0.]);
        let markers = place(
            [224, 185],
            [0., 0.],
            [point, nearby, point, nearby],
            0,
            super::super::Zoom::Normal,
        );
        assert_eq!(
            markers.map(|m| m.map(|m| m.center)),
            [Some([112, 92]), Some([134, 92]), Some([112, 92]), Some([134, 92])]
        );
    }

    #[test]
    fn passing_a_habitat_does_not_jump_across_the_icon_spacing_boundary() {
        let point = Some([0., 0.]);
        let positions = [-4400., -4200., -4000., -200., 0., 200., 4000., 4200., 4400.];
        let markers = positions.map(|x| {
            place(
                [224, 185],
                [x, 0.],
                [point, None, Some([x, 0.]), None],
                0,
                super::super::Zoom::Normal,
            )[0]
            .unwrap()
            .center
        });
        assert_eq!(markers.map(|p| p[0]), [134, 133, 132, 113, 112, 111, 91, 90, 89]);
    }

    #[test]
    fn habitat_stays_on_the_same_terrain_pixel_during_subpixel_motion_and_tile_crossing() {
        use super::super::{MAP_PIVOT, MAP_TILE_WORLD_UNITS, TILE};
        let world = |pixel: [f64; 2]| {
            std::array::from_fn(|i| {
                MAP_PIVOT[i] + pixel[i] * MAP_TILE_WORLD_UNITS / f64::from(TILE)
            })
        };
        let habitat = world([1557.9, 1952.25]);
        for x in [1535.25, 1535.75, 1536.25, 1536.75, 1537.25] {
            let player = world([x, 1933.75]);
            let pixel = super::super::project(player).unwrap();
            let marker = place(
                [224, 185],
                player,
                [Some(habitat), None, None, None],
                0,
                super::super::Zoom::Normal,
            )[0]
            .unwrap();
            assert_eq!(
                [pixel[0] + marker.center[0] - 112, pixel[1] + marker.center[1] - 92],
                [1557, 1952]
            );
        }
    }

    #[test]
    fn heading_up_rotates_nearby_and_off_map_landmarks_before_edge_clamping() {
        let player = [0., 0.];
        let points = [Some([2_000., 0.]), Some([100_000., 0.]), None, None];
        let marks = place([224, 185], player, points, 90, super::super::Zoom::Normal);
        assert_eq!(marks[0].unwrap().center, [112, 82]);
        assert!(!marks[0].unwrap().at_edge);
        assert_eq!(marks[1].unwrap().center, [112, 10]);
        assert!(marks[1].unwrap().at_edge);
    }

    #[test]
    fn on_foot_zipline_keeps_its_precise_position_near_player() {
        let markers = place(
            [224, 185],
            [0., 0.],
            [None, None, Some([600., -400.]), None],
            0,
            super::super::Zoom::Normal,
        );
        assert_eq!(markers[2].unwrap().center, [115, 90]);
    }
}
