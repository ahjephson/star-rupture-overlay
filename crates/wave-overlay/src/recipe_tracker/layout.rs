//! Group geometry in game-client pixels.
use starrupture_observation_model::recipe::MAX_PINS;

#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    pub width: i32,
    pub gap: i32,
    pub height: i32,
    pub right_margin: i32,
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Frame {
    pub top_tab: bool,
    pub bottom_cut: bool,
}
/// Selection zero is the rightmost card; adornments belong to the outside edges.
pub(super) fn frame(index: usize, count: usize) -> Frame {
    Frame {
        top_tab: index + 1 == count,
        bottom_cut: index == 0,
    }
}
pub(super) const WIDTH: f64 = 96.0;
pub(super) fn header_icon(width: i32) -> [i32; 3] {
    let size = (62.0 * f64::from(width) / WIDTH) as i32;
    [(width - size) / 2, controls(width) as i32, size]
}
pub(super) fn header_icon_size(width: i32) -> usize {
    (header_icon(width)[2] - 4) as usize
}
pub(super) fn lock_icon_size(width: i32) -> usize {
    (32.0 * width as f64 / WIDTH).round().max(12.0) as usize
}
pub(super) fn control_y(width: i32) -> i32 {
    (10.0 * width as f64 / WIDTH).round().max(5.0) as i32 + 6
}
pub(super) fn controls(width: i32) -> f64 {
    (control_y(width) + super::close::SIZE + 6) as f64
}
/// Exact material-tile geometry shared by drawing and click-through hover tests.
pub(super) fn tile(width: i32, height: i32, count: usize, index: usize) -> [i32; 3] {
    let scale = width as f64 / WIDTH;
    let row = (((height as f64 - controls(width) - HEADER * scale) / count.max(1) as f64)
        .min(ROW * scale))
    .max(20.0);
    let size = (64.0 * scale).min(row - 8.0 * scale).round() as i32;
    [(width - size) / 2, (controls(width) + HEADER * scale + index as f64 * row) as i32, size]
}
const PAUSE_GUTTER: f64 = 0.096;
// Leave room for the full map's left legend and right zoom controls.
const MAP_LEFT_GUTTER: f64 = 0.078;
const MAP_RIGHT_GUTTER: f64 = 0.095;
const SLOT_GAP: f64 = 6.0;
const COLUMN_SPAN: f64 = WIDTH * 3.0 + SLOT_GAP * 2.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

pub(super) struct LeftSlots {
    pub left: i32,
    pub width: i32,
    pub gap: i32,
}

impl LeftSlots {
    pub fn span(&self) -> i32 {
        3 * self.width + 2 * self.gap
    }

    pub fn height(&self, bottom: i32, tallest_count: usize) -> Option<i32> {
        let scale = self.width as f64 / WIDTH;
        let head = controls(self.width) as i32;
        let height_limit = bottom - 20;
        let minimum = head + (HEADER * scale).ceil() as i32 + 20 * tallest_count as i32 + 4;
        if height_limit < minimum {
            return None;
        }
        let natural = head + ((HEADER + ROW * tallest_count as f64 + 4.0) * scale).round() as i32;
        Some(natural.min(height_limit))
    }

    pub fn place(&self, origin: [i32; 2], index: usize, bottom: i32, height: i32) -> Placement {
        Placement {
            x: origin[0] + self.left + index as i32 * (self.width + self.gap),
            y: origin[1] + bottom - height,
            width: self.width,
            height,
        }
    }
}

fn requested_pin_scale(height: i32, preference: u16) -> f64 {
    (height as f64 / 1440.0).clamp(0.65, 2.0) * preference as f64 / 100.0
}

pub(super) fn left_slots(
    [width, height]: [i32; 2],
    pins: usize,
    preference: u16,
    pause: bool,
    map_open: bool,
) -> Option<LeftSlots> {
    if width <= 40 || height <= 40 {
        return None;
    }
    let left = crate::window::hud_edge_inset(width);
    let fit_pause_gutter = pause && pins == MAX_PINS;
    let available = if map_open {
        (width as f64 * MAP_LEFT_GUTTER).floor() as i32
    } else if fit_pause_gutter {
        (width as f64 * PAUSE_GUTTER).floor() as i32
    } else {
        width
    };
    let available = (available - left - 14).min(crate::window::MAX_HUD_COLUMN_WIDTH);
    let requested = requested_pin_scale(height, preference);
    let minimum = if map_open {
        requested.min(0.4)
    } else if fit_pause_gutter {
        requested.min(0.5)
    } else {
        200.0 / COLUMN_SPAN
    };
    let slots_to_fit = if map_open {
        pins
    } else {
        MAX_PINS
    };
    let gap_count = slots_to_fit.saturating_sub(1);
    let group = WIDTH * slots_to_fit as f64 + SLOT_GAP * gap_count as f64;
    let scale = requested.max(minimum).min(available as f64 / group);
    if scale < minimum {
        return None;
    }
    let slots = LeftSlots {
        left,
        width: (WIDTH * scale).floor() as i32,
        gap: (SLOT_GAP * scale).floor().max(3.0) as i32,
    };
    (slots.width * slots_to_fit as i32 + slots.gap * gap_count as i32 <= available).then_some(slots)
}
pub(super) const HEADER: f64 = 128.0;
pub(super) const ROW: f64 = 74.0;
pub(super) fn fit(
    client: [i32; 2],
    pins: usize,
    ingredients: usize,
    preference: u16,
    pause: bool,
    map_open: bool,
) -> Option<Layout> {
    let [w, h] = client;
    if w <= 40 || h <= 40 || pins == 0 || pins > 3 {
        return None;
    }
    let requested = requested_pin_scale(h, preference);
    let natural = HEADER + ROW * ingredients as f64 + 4.0;
    let available = if map_open {
        (w as f64 * MAP_RIGHT_GUTTER - 28.0).max(0.0)
    } else if pause {
        (w as f64 * PAUSE_GUTTER - 28.0).max(0.0)
    } else {
        w as f64 - 28.0
    };
    let group = WIDTH * pins as f64 + 6.0 * pins.saturating_sub(1) as f64;
    let height_budget = h - 80;
    let width_fit = available / group;
    let height_fit = (height_budget as f64).max(0.0) / (natural + 10.0);
    let factor = requested.min(width_fit).min(height_fit);
    // Keep the group readable even when the normal preference is larger.
    if factor
        < requested.min(if map_open {
            0.5
        } else {
            0.65
        })
    {
        return None;
    }
    let width = (WIDTH * factor).floor() as i32;
    let gap = if pins > 1 && width_fit < requested && width_fit <= height_fit {
        // Use the available strip only when width actually forces a reduction.
        // Absorb whole-pixel rounding into the gaps, keeping both edge clearances.
        ((available.floor() as i32 - width * pins as i32) / (pins as i32 - 1)).max(3)
    } else {
        (6.0 * factor).floor().max(3.0) as i32
    };
    if width * pins as i32 + gap * pins.saturating_sub(1) as i32 > available.floor() as i32 {
        return None;
    }
    Some(Layout {
        width,
        gap,
        height: controls(width) as i32 + (natural * width as f64 / WIDTH).round() as i32,
        right_margin: 14,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fits_all_pins_as_one_group_and_restores_normal_size() {
        let normal = fit([2560, 1440], 3, 5, 100, false, false).unwrap();
        let pause = fit([2560, 1440], 3, 5, 100, true, false).unwrap();
        assert!(pause.width < normal.width);
        assert!(
            pause.width > 67 && pause.width < 75,
            "Pause size should use the available strip without crowding the menu"
        );
        assert_eq!(normal.width, 96);
        let group = pause.width * 3 + pause.gap * 2;
        let left = 2560.0 * PAUSE_GUTTER - group as f64 - pause.right_margin as f64;
        assert!(
            (14.0..16.0).contains(&left),
            "Scaled pause clearance must match the fixed right edge within pixel rounding"
        );
        assert!(control_y(normal.width) >= 16);
        assert_eq!(fit([2560, 1440], 3, 5, 150, true, false).unwrap().width, pause.width);
        assert!(pause.width * 3 + pause.gap * 2 <= (2560.0 * PAUSE_GUTTER - 28.0) as i32);
        assert_eq!(fit([2560, 1440], 3, 5, 100, false, false).unwrap().width, 96);
    }
    #[test]
    fn right_edge_is_fixed_and_small_groups_do_not_shrink_or_recentre() {
        for client in [[2560, 1440], [3840, 2160]] {
            for pins in 1..=3 {
                let normal = fit(client, pins, 5, 100, false, false).unwrap();
                let pause = fit(client, pins, 5, 100, true, false).unwrap();
                assert_eq!(normal.right_margin, 14);
                assert_eq!(pause.right_margin, 14);
                if pins < 3 {
                    assert_eq!(pause.width, normal.width);
                    assert_eq!(pause.gap, normal.gap);
                } else {
                    assert!(pause.width < normal.width);
                    let left = client[0] as f64 * PAUSE_GUTTER
                        - (pause.width * pins as i32 + pause.gap * (pins as i32 - 1) + 14) as f64;
                    assert!((14.0..16.0).contains(&left));
                }
            }
        }
    }
    #[test]
    fn unreadable_or_invalid_groups_hide_instead_of_clipping() {
        assert!(fit([1280, 720], 3, 5, 150, true, false).is_none());
        assert!(fit([2560, 1440], 4, 5, 100, false, false).is_none());
        assert!(fit([0, 0], 1, 5, 100, false, false).is_none());
        assert!(fit([2560, 1440], 2, 5, 100, true, false).is_some());
        assert!(fit([2560, 720], 3, 20, 100, false, false).is_none());
    }
    #[test]
    fn only_a_full_left_group_scales_to_the_pause_menu_gutter() {
        for client in [[1920, 1080], [2560, 1440], [3840, 2160]] {
            let gutter = (client[0] as f64 * PAUSE_GUTTER).floor() as i32;
            for pins in 1..=MAX_PINS {
                let normal = left_slots(client, pins, 100, false, false).unwrap();
                let paused = left_slots(client, pins, 100, true, false).unwrap();
                assert_eq!(paused.left, normal.left);
                if pins == MAX_PINS {
                    assert!(paused.width < normal.width);
                } else {
                    assert_eq!(paused.width, normal.width);
                    assert_eq!(paused.gap, normal.gap);
                }
                let last = paused.place([0, 0], pins - 1, 600, 300);
                assert!(last.x + last.width <= gutter - 14);
            }
        }
    }
    #[test]
    fn full_map_pins_fit_beside_the_legend_and_zoom_controls() {
        for client in [[1920, 1080], [2560, 1440], [3840, 2160]] {
            for pins in 1..=MAX_PINS {
                let left = left_slots(client, pins, 100, false, true).unwrap();
                let last = left.place([0, 0], pins - 1, 800, 300);
                assert!(last.x + last.width + 14 <= (client[0] as f64 * MAP_LEFT_GUTTER) as i32);

                let right = fit(client, pins, 3, 100, false, true).unwrap();
                let span = right.width * pins as i32 + right.gap * (pins as i32 - 1);
                assert!(
                    span + right.right_margin + 14 <= (client[0] as f64 * MAP_RIGHT_GUTTER) as i32
                );

                if pins == MAX_PINS {
                    assert!(
                        left.width < left_slots(client, pins, 100, false, false).unwrap().width
                    );
                    assert!(right.width < fit(client, pins, 3, 100, false, false).unwrap().width);
                }
            }
        }
    }

    #[test]
    fn left_slots_share_the_tallest_height_and_keep_their_fixed_width() {
        let slots = left_slots([2560, 1440], MAX_PINS, 100, false, false).unwrap();
        let origin = [400, 100];
        let bottom = 800;
        let height = slots.height(bottom, 4).unwrap();
        let first = slots.place(origin, 0, bottom, height);
        assert_eq!(first.x, origin[0] + 8);
        assert_eq!(first.width, 96);
        assert_eq!(slots.span(), 300);
        for counts in [&[2][..], &[2, 4], &[2, 4, 3]] {
            let tallest = *counts.iter().max().unwrap();
            let height = slots.height(bottom, tallest).unwrap();
            let cards: Vec<_> =
                (0..counts.len()).map(|index| slots.place(origin, index, bottom, height)).collect();
            assert_eq!(cards[0].x, first.x);
            assert_eq!(cards[0].height == first.height, tallest == 4);
            assert!(cards.iter().all(|card| card.y == cards[0].y && card.height == height));
            assert!(cards.iter().all(|card| card.y + card.height == origin[1] + bottom));
            assert!(cards.iter().all(|card| card.width == first.width));
        }
        let last = slots.place(origin, 2, bottom, height);
        assert_eq!(last.x + last.width, first.x + slots.span());
    }

    #[test]
    fn the_tallest_left_pin_is_constrained_by_available_height() {
        let slots = left_slots([1280, 720], MAX_PINS, 150, false, false).unwrap();
        let height = slots.height(380, 6).unwrap();
        assert_eq!(height, 360);
        assert_eq!(slots.place([0, 0], 0, 380, height).y, 20);
    }
}
