use super::*;
use std::{
    fs,
    ptr::null_mut,
    sync::atomic::{AtomicU32, Ordering},
};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "starrupture-panel-layout-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn layout(&self) -> PathBuf {
        self.0.join("panel-layout.json")
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.layout());
        let _ = fs::remove_dir(&self.0);
    }
}

const VIEWPORT: Viewport = Viewport {
    client: [1200, 800],
    monitor: [1920, 1080],
    dpi: 96,
};

#[test]
fn saved_positions_use_the_same_pixel_viewport_after_restart() {
    let scratch = Scratch::new();
    let saved = Saved {
        viewport: Some(VIEWPORT),
        positions: [Some([100, 120]), Some([500, 200]), Some([880, 650])],
        side: None,
        custom: false,
        fit_on_attach: false,
    };
    preferences::write_json(&scratch.layout(), &saved).unwrap();
    let mut layout = Layout::load(scratch.layout());
    assert_eq!(layout.placement(Panel::Timer).position, None);
    layout.set_viewport(Some(VIEWPORT), Instant::now());
    for (panel, position) in Panel::ALL.into_iter().zip(saved.positions) {
        assert_eq!(layout.placement(panel).position, position);
    }
}

#[test]
fn a_settled_display_change_clears_positions_but_a_transient_resize_does_not() {
    let scratch = Scratch::new();
    let saved = Some(Saved {
        viewport: Some(VIEWPORT),
        positions: [Some([100, 120]), None, None],
        side: None,
        custom: false,
        fit_on_attach: false,
    });
    preferences::write_json(&scratch.layout(), &saved).unwrap();
    let mut layout = Layout::load(scratch.layout());
    let now = Instant::now();
    let different_size = Viewport {
        client: [1000, 720],
        ..VIEWPORT
    };
    layout.set_viewport(Some(different_size), now);
    assert_eq!(layout.placement(Panel::Timer).position, None);
    layout.set_viewport(Some(VIEWPORT), now + Duration::from_millis(200));
    assert_eq!(layout.placement(Panel::Timer).position, Some([100, 120]));
    layout.set_viewport(None, now + Duration::from_secs(1));
    assert_eq!(Saved::read(&scratch.layout()).unwrap(), saved);

    let different_display = Viewport {
        monitor: [2560, 1440],
        dpi: 120,
        ..VIEWPORT
    };
    layout.set_viewport(Some(different_display), now + Duration::from_secs(2));
    layout.set_viewport(Some(different_display), now + Duration::from_secs(3));
    assert_eq!(Saved::read(&scratch.layout()).unwrap(), None);
    layout.set_viewport(Some(VIEWPORT), now + Duration::from_secs(4));
    assert_eq!(layout.placement(Panel::Timer).position, None);
}

#[test]
fn malformed_layout_and_out_of_viewport_coordinates_use_defaults() {
    let scratch = Scratch::new();
    fs::write(scratch.layout(), "{ broken").unwrap();
    assert!(Saved::read(&scratch.layout()).is_err());
    let invalid = Saved {
        viewport: Some(VIEWPORT),
        positions: [Some([-1, 10]), None, None],
        side: None,
        custom: false,
        fit_on_attach: false,
    };
    preferences::write_json(&scratch.layout(), &invalid).unwrap();
    assert!(Saved::read(&scratch.layout()).is_err());
    assert_eq!(Layout::load(scratch.layout()).store.saved.get(), None);
}

struct Window(HWND);
impl Window {
    fn new() -> Self {
        // SAFETY: This fixture owns a hidden window and its strings live through creation.
        let handle = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                crate::window::wide("STATIC").as_ptr(),
                crate::window::wide("Hidden panel-layout test game").as_ptr(),
                WS_POPUP,
                -400,
                100,
                VIEWPORT.client[0],
                VIEWPORT.client[1],
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!handle.is_null());
        Self(handle)
    }

    fn editor(&self, layout: &mut Layout, defaults: [Bounds; 3]) -> HWND {
        self.editor_with_presets(layout, [defaults; 3])
    }

    fn editor_with_presets(&self, layout: &mut Layout, defaults: [[Bounds; 3]; 3]) -> HWND {
        let geometry = Geometry::game(self.0).unwrap();
        let positions = layout
            .store
            .saved
            .get()
            .filter(|saved| saved.viewport == Some(geometry.viewport))
            .map_or([None; 3], |saved| saved.positions);
        let side = layout.store.saved.get().and_then(|saved| saved.side);
        let custom = layout.store.saved.get().is_some_and(|saved| saved.custom);
        let editor =
            editor::Editor::new(self.0, self.0, geometry, defaults, positions, side, custom)
                .unwrap();
        let window = editor.handle();
        layout.editor = Some(editor);
        window
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: The fixture owns and destroys this HWND on the test thread.
        unsafe { DestroyWindow(self.0) };
    }
}

fn mouse(window: HWND, message: u32, point: Offset) {
    mouse_with_keys(window, message, point, 0);
}

fn mouse_with_keys(window: HWND, message: u32, [x, y]: Offset, keys: usize) {
    let point = ((y as u16 as u32) << 16) | x as u16 as u32;
    // SAFETY: Exercise the real editor procedure with only scalar test mouse messages.
    unsafe { SendMessageW(window, message, keys, point as isize) };
}

fn key(window: HWND, key: u16) {
    // SAFETY: Exercise the real editor procedure with a scalar test key message.
    unsafe { SendMessageW(window, WM_KEYDOWN, key as usize, 0) };
}

#[test]
fn native_editor_drags_locks_reopens_cancels_and_resets_all_three_panels() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetCapture, GetKeyboardState, SetKeyboardState, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_Z,
    };
    let _gdi = crate::fonts::GDI_TEST_LOCK.lock().unwrap();
    let scratch = Scratch::new();
    let game = Window::new();
    let mut layout = Layout::load(scratch.layout());
    let defaults = [
        Bounds {
            origin: [10, 110],
            size: [200, 100],
        },
        Bounds {
            origin: [10, 300],
            size: [260, 165],
        },
        Bounds {
            origin: [10, 580],
            size: [210, 200],
        },
    ];
    let window = game.editor(&mut layout, defaults);
    let initial_timer = defaults[0].rect();
    let editor = layout.editor.as_ref().unwrap();
    let panel_color = crate::window::rgb([37, 68, 78]);
    let background = crate::window::rgb([15, 22, 27]);
    let save = editor.button_bounds(0).rect();
    let reset = editor.button_bounds(1).rect();
    assert_eq!(
        editor.draw_test_pixel(save, [save.left, save.top]),
        crate::window::rgb([7, 12, 16]),
    );
    assert_eq!(
        editor.draw_test_pixel(save, [save.left + 30, save.top + 2]),
        crate::window::rgb([248, 152, 43]),
    );
    assert_eq!(
        editor.draw_test_pixel(reset, [reset.left + 30, reset.top + 2]),
        crate::window::rgb([23, 33, 42])
    );
    assert_eq!(editor.draw_test_pixel(initial_timer, [25, 125]), panel_color);
    editor.prime_for_input();
    let original_panel = editor.presented_pixel([25, 125]);
    let original_background = editor.presented_pixel([735, 233]);
    assert_ne!(original_panel, original_background);
    mouse(window, WM_LBUTTONDOWN, [12, 112]);
    mouse(window, WM_MOUSEMOVE, [722, 220]);
    assert_eq!(editor.presented_pixel([25, 125]), original_background);
    assert_eq!(editor.presented_pixel([735, 233]), original_panel);
    assert_eq!(editor.draw_test_pixel(initial_timer, [25, 125]), background);
    let new_timer = Bounds {
        origin: [720, 218],
        ..defaults[0]
    }
    .rect();
    assert_eq!(editor.draw_test_pixel(new_timer, [735, 233]), panel_color);
    mouse(window, WM_LBUTTONUP, [722, 220]);

    for (initial, final_point) in [([260, 302], [690, 400]), ([12, 582], [1400, 1000])] {
        mouse(window, WM_LBUTTONDOWN, initial);
        mouse(window, WM_MOUSEMOVE, final_point);
        mouse(window, WM_LBUTTONUP, final_point);
    }
    key(window, VK_RETURN);
    layout.finish(window, game.0).unwrap();
    // SAFETY: Observe only this thread's capture and the validity of the former editor HWND.
    unsafe {
        assert_eq!(IsWindow(window), 0);
        assert_ne!(GetCapture(), window);
    }
    let expected = [Some([720, 218]), Some([440, 398]), Some([990, 600])];
    assert_eq!(Saved::read(&scratch.layout()).unwrap().unwrap().positions, expected);

    let mut layout = Layout::load(scratch.layout());
    let window = game.editor(&mut layout, defaults);
    let editor = layout.editor.as_ref().unwrap();
    let undo = editor.button_bounds(5);
    let undo_point = std::array::from_fn(|i| undo.origin[i] + undo.size[i] / 2);
    let click_undo = || {
        mouse(window, WM_LBUTTONDOWN, undo_point);
        mouse(window, WM_LBUTTONUP, undo_point);
    };
    let saved_origin = editor.panel_bounds(Panel::Timer).origin;
    click_undo();
    assert_eq!(editor.panel_bounds(Panel::Timer).origin, saved_origin);
    mouse(window, WM_LBUTTONDOWN, [722, 220]);
    mouse(window, WM_MOUSEMOVE, [750, 235]);
    mouse(window, WM_LBUTTONUP, [782, 250]);
    let first_move = editor.panel_bounds(Panel::Timer).origin;
    assert_ne!(first_move, saved_origin);
    mouse(window, WM_LBUTTONDOWN, [782, 250]);
    mouse(window, WM_LBUTTONUP, [852, 290]);
    assert_ne!(editor.panel_bounds(Panel::Timer).origin, first_move);
    let mut saved_keys = [0; 256];
    let mut control_only = [0; 256];
    control_only[VK_CONTROL as usize] = 0x80;
    // SAFETY: These initialized arrays have 256 bytes and affect only the test thread's
    // keyboard state. The synchronous key messages target the fixture's own editor.
    unsafe {
        assert_ne!(GetKeyboardState(saved_keys.as_mut_ptr()), 0);
        assert_ne!(SetKeyboardState(control_only.as_ptr()), 0);
        SendMessageW(window, WM_KEYDOWN, VK_Z as usize, 1);
        SendMessageW(window, WM_KEYDOWN, VK_Z as usize, 1 | KEY_WAS_DOWN);
        assert_ne!(SetKeyboardState(saved_keys.as_ptr()), 0);
    }
    assert_eq!(editor.panel_bounds(Panel::Timer).origin, first_move);
    click_undo();
    assert_eq!(editor.panel_bounds(Panel::Timer).origin, saved_origin);
    click_undo();
    assert_eq!(editor.panel_bounds(Panel::Timer).origin, saved_origin);
    mouse(window, WM_LBUTTONDOWN, [722, 220]);
    mouse(window, WM_MOUSEMOVE, [802, 200]);
    mouse(window, WM_CANCELMODE, [0, 0]);
    key(window, VK_RETURN);
    layout.finish(window, game.0).unwrap();
    assert_eq!(Saved::read(&scratch.layout()).unwrap().unwrap().positions, expected);

    let window = game.editor(&mut layout, defaults);
    mouse(window, WM_LBUTTONDOWN, [722, 220]);
    mouse(window, WM_LBUTTONUP, [802, 200]);
    key(window, VK_ESCAPE);
    layout.finish(window, game.0).unwrap();
    assert_eq!(Saved::read(&scratch.layout()).unwrap().unwrap().positions, expected);

    let window = game.editor(&mut layout, defaults);
    mouse(window, WM_LBUTTONDOWN, [722, 220]);
    mouse(window, WM_MOUSEMOVE, [780, 245]);
    // SAFETY: This simulates activation loss for the hidden owned editor only.
    unsafe {
        SendMessageW(window, WM_ACTIVATE, WA_ACTIVE as usize, 0);
        SendMessageW(window, WM_ACTIVATE, WA_INACTIVE as usize, 0);
    }
    layout.finish(window, game.0).unwrap();
    assert_eq!(Saved::read(&scratch.layout()).unwrap().unwrap().positions, expected);

    let window = game.editor(&mut layout, defaults);
    let editor = layout.editor.as_ref().unwrap();
    let click = |index| {
        let bounds = editor.button_bounds(index);
        let point = std::array::from_fn(|i| bounds.origin[i] + bounds.size[i] / 2);
        mouse(window, WM_LBUTTONDOWN, point);
        mouse(window, WM_LBUTTONUP, point);
    };
    let save = editor.button_bounds(0).rect();
    let reset = editor.button_bounds(1).rect();
    let cancel = editor.button_bounds(2).rect();
    let preset = editor.button_bounds(3).rect();
    let undo = editor.button_bounds(5).rect();
    assert!(preset.bottom < undo.top && undo.top == save.top);
    assert!(undo.right < reset.left && reset.right < cancel.left && cancel.right < save.left);
    click(1);
    assert_eq!(editor.panel_bounds(Panel::Timer).origin, defaults[0].origin);
    click(5);
    assert_eq!(editor.panel_bounds(Panel::Timer).origin, [720, 218]);
    click(1);
    click(0);
    layout.finish(window, game.0).unwrap();
    assert_eq!(Saved::read(&scratch.layout()).unwrap(), None);
}

#[test]
fn alt_u_respects_existing_configured_shortcuts() {
    let mut preferences = Preferences::default();
    assert!(shortcut_available(preferences));

    preferences.recipe_tracker.key = VK_U;
    preferences.recipe_tracker.modifiers = MOD_ALT as u16;
    assert!(!shortcut_available(preferences));
    preferences.recipe_tracker.enabled = false;
    assert!(shortcut_available(preferences));

    preferences.codex_shortcut.key = VK_U;
    preferences.codex_shortcut.modifiers = MOD_ALT as u16;
    assert!(!shortcut_available(preferences));
    preferences.codex_shortcut.modifiers |= 4; // Shift makes it a different chord.
    assert!(shortcut_available(preferences));
}

#[test]
fn shift_uses_the_first_clear_drag_direction_until_released() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
    const SHIFT: usize = 0x0004; // MK_SHIFT
    let _gdi = crate::fonts::GDI_TEST_LOCK.lock().unwrap();
    let scratch = Scratch::new();
    let game = Window::new();
    let mut layout = Layout::load(scratch.layout());
    let defaults = [
        Bounds {
            origin: [10, 110],
            size: [200, 100],
        },
        Bounds {
            origin: [10, 300],
            size: [260, 165],
        },
        Bounds {
            origin: [10, 580],
            size: [210, 200],
        },
    ];
    let window = game.editor(&mut layout, defaults);
    for (start, jitter, direction, end) in [
        ([12, 112], [13, 114], [42, 114], [172, 490]),
        ([12, 302], [14, 303], [13, 329], [610, 490]),
    ] {
        mouse_with_keys(window, WM_LBUTTONDOWN, start, SHIFT);
        for point in [jitter, direction, end] {
            mouse_with_keys(window, WM_MOUSEMOVE, point, SHIFT);
        }
        mouse_with_keys(window, WM_LBUTTONUP, end, SHIFT);
    }

    mouse_with_keys(window, WM_LBUTTONDOWN, [12, 680], SHIFT);
    mouse_with_keys(window, WM_MOUSEMOVE, [200, 690], SHIFT);
    mouse(window, WM_MOUSEMOVE, [520, 720]);
    mouse(window, WM_LBUTTONUP, [520, 720]);
    key(window, VK_RETURN);
    layout.finish(window, game.0).unwrap();
    assert_eq!(
        Saved::read(&scratch.layout()).unwrap().unwrap().positions,
        [Some([170, 110]), Some([10, 488]), Some([518, 600])],
    );
}

#[test]
fn left_and_right_presets_preview_the_whole_layout_and_remember_the_side_after_resize() {
    let _gdi = crate::fonts::GDI_TEST_LOCK.lock().unwrap();
    let scratch = Scratch::new();
    let game = Window::new();
    let viewport = Geometry::game(game.0).unwrap().viewport;
    let preferences = Preferences::default();
    let recipe = crate::recipe_tracker::Panel::new();
    let presets = [None, Some(Side::Left), Some(Side::Right)]
        .map(|side| defaults(viewport, preferences, &recipe, side));
    let [_, left, right] = presets;
    for (left, right) in left.into_iter().zip(right) {
        assert_eq!(left.size, right.size);
        assert_eq!(left.origin[1], right.origin[1]);
        assert_eq!(right.origin[0], viewport.client[0] - left.origin[0] - left.size[0]);
    }

    let saved = Saved {
        viewport: Some(viewport),
        positions: [Some([100, 180]), None, None],
        side: None,
        custom: false,
        fit_on_attach: false,
    };
    preferences::write_json(&scratch.layout(), &saved).unwrap();
    let mut layout = Layout::load(scratch.layout());
    let window = game.editor_with_presets(&mut layout, presets);
    let editor = layout.editor.as_ref().unwrap();
    editor.prime_for_input();
    let sample_for = |index| {
        let bounds = editor.button_bounds(index);
        [bounds.origin[0] + 9, bounds.origin[1] + 4]
    };
    let mouse_leave = windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
    let assert_hover = |index| {
        let sample = sample_for(index);
        let idle = editor.presented_pixel(sample);
        mouse(window, WM_MOUSEMOVE, sample);
        assert_ne!(editor.presented_pixel(sample), idle, "Button {index} should show hover");
        mouse(window, mouse_leave, sample);
        assert_eq!(editor.presented_pixel(sample), idle, "Button {index} should clear hover");
    };
    for index in 0..=4 {
        assert_hover(index);
    }
    let undo = sample_for(5);
    let disabled = editor.presented_pixel(undo);
    mouse(window, WM_MOUSEMOVE, undo);
    assert_eq!(editor.presented_pixel(undo), disabled);
    let right_sample = sample_for(4);
    let unselected = editor.presented_pixel(right_sample);
    let click = |layout: &Layout, index| {
        let bounds = layout.editor.as_ref().unwrap().button_bounds(index);
        let point = std::array::from_fn(|i| bounds.origin[i] + bounds.size[i] / 2);
        mouse(window, WM_LBUTTONDOWN, point);
        mouse(window, WM_LBUTTONUP, point);
    };
    for (button, expected) in [(4, right), (3, left), (4, right)] {
        click(&layout, button);
        let editor = layout.editor.as_ref().unwrap();
        for (panel, bounds) in Panel::ALL.into_iter().zip(expected) {
            assert_eq!(editor.panel_bounds(panel), bounds);
        }
    }
    mouse(window, mouse_leave, right_sample);
    assert_ne!(
        editor.presented_pixel(right_sample),
        unselected,
        "Clicking Right must present its selected state",
    );
    assert_hover(5);
    click(&layout, 0);
    layout.finish(window, game.0).unwrap();
    let chosen = Saved::read(&scratch.layout()).unwrap().unwrap();
    assert_eq!(chosen.positions, [None; 3]);
    assert_eq!(chosen.side, Some(Side::Right));

    preferences::write_json(
        &scratch.layout(),
        &Saved {
            side: Some(Side::Right),
            ..saved
        },
    )
    .unwrap();
    let mut layout = Layout::load(scratch.layout());
    let resized = Viewport {
        client: [1000, 740],
        ..viewport
    };
    let now = Instant::now();
    layout.set_viewport(Some(resized), now);
    let placement = layout.placement(Panel::Timer);
    assert_eq!(placement.side, Some(Side::Right));
    assert_eq!(placement.position, None);
    layout.set_viewport(Some(resized), now + RESIZE_SETTLE);
    assert_eq!(
        Saved::read(&scratch.layout()).unwrap(),
        Some(Saved {
            viewport: None,
            ..chosen
        }),
    );
}

#[test]
fn settings_can_choose_a_preset_offline_and_preview_saved_custom_coordinates() {
    let scratch = Scratch::new();
    let layout = Layout::load(scratch.layout());
    let mut preferences = Preferences::default();
    let recipe = crate::recipe_tracker::Panel::new();
    let starting = layout.summary(preferences, &recipe);
    assert_eq!(starting.label, "Left");
    assert!(layout.uses_pause_layout(preferences));
    assert!(starting.preview.is_some());
    preferences.recipe_tracker.position = 1;
    let legacy = layout.summary(preferences, &recipe);
    assert_eq!(legacy.label, "Custom");
    assert!(!legacy.shared_scale);
    assert!(!layout.uses_pause_layout(preferences));
    assert!(legacy.preview.is_some());

    let custom = Some(Saved {
        viewport: Some(VIEWPORT),
        positions: [Some([600, 400]), None, None],
        side: Some(Side::Left),
        custom: false,
        fit_on_attach: false,
    });
    layout.store.replace(custom).unwrap();
    let summary = layout.summary(preferences, &recipe);
    assert_eq!(summary.label, "Custom");
    let area = RECT {
        right: 240,
        bottom: 160,
        ..Default::default()
    };
    let (screen, panels) = summary.preview.unwrap().fit(area);
    assert_eq!([screen.left, screen.top, screen.right, screen.bottom], [0, 0, 240, 160]);
    assert_eq!([panels[0].left, panels[0].top], [120, 80]);
    assert!(
        layout
            .store
            .with_mode(Mode::Right, None, || anyhow::bail!("Settings write failed"))
            .is_err()
    );
    assert_eq!(Saved::read(&scratch.layout()).unwrap(), custom);
    assert_eq!(layout.summary(preferences, &recipe), summary);

    layout.store.with_mode(Mode::Right, None, || Ok(())).unwrap();
    let saved = Saved::read(&scratch.layout()).unwrap().unwrap();
    assert_eq!(saved.side, Some(Side::Right));
    assert_eq!(saved.positions, [None; 3]);
    assert_eq!(saved.viewport, None);
    let reloaded = Layout::load(scratch.layout());
    assert_eq!(reloaded.summary(preferences, &recipe).label, "Right");
    assert!(reloaded.uses_pause_layout(preferences));

    reloaded.store.with_mode(Mode::Custom, None, || Ok(())).unwrap();
    let custom = Layout::load(scratch.layout());
    let summary = custom.summary(preferences, &recipe);
    assert_eq!(summary.label, "Custom");
    assert!(summary.preview.is_some());
    assert_eq!(custom.placement(Panel::Timer).side, Some(Side::Right));
    assert_eq!(custom.placement(Panel::Timer).position, None);
    assert!(!custom.uses_pause_layout(preferences));
}

#[test]
fn toolbar_labels_fit_and_stay_opaque_at_game_window_scales() {
    let _gdi = crate::fonts::GDI_TEST_LOCK.lock().unwrap();
    let _fonts = crate::fonts::Fonts::load().unwrap();
    let window = Window::new();
    for client in [[320, 800], [1920, 1080], [3840, 2160]] {
        let geometry = Geometry {
            origin: [-400, 100],
            viewport: Viewport {
                client,
                ..VIEWPORT
            },
        };
        let editor = editor::Editor::new(
            window.0,
            window.0,
            geometry,
            [[Bounds {
                origin: [0, 0],
                size: [40, 40],
            }; 3]; 3],
            [None; 3],
            None,
            false,
        )
        .unwrap();
        let capture = (client[0] == 3840)
            .then(|| std::env::var_os("OVERLAY_TEST_TOOLBAR_CAPTURE").map(PathBuf::from))
            .flatten();
        editor.check_toolbar(capture.as_deref()).unwrap();
    }
}

#[test]
fn settings_preview_drag_is_scaled_saved_and_bound_once_when_planned_offline() {
    let scratch = Scratch::new();
    let mut layout = Layout::load(scratch.layout());
    let recipe = crate::recipe_tracker::Panel::new();
    let summary = layout.summary(Preferences::default(), &recipe);
    let left = summary.presets[0].unwrap();
    let right = summary.presets[1].unwrap();
    let area = RECT {
        right: 480,
        bottom: 270,
        ..Default::default()
    };
    let (screen, left_panels) = left.fit(area);
    let (_, right_panels) = right.fit(area);
    assert!(left_panels[0].left < right_panels[0].left);
    let draft = right.moved(0, [-100, 30], screen);
    let moved = draft.positions[0].unwrap();
    assert_eq!(moved, [right.panels[0].origin[0] - 400, right.panels[0].origin[1] + 120]);
    layout.store.with_mode(Mode::Custom, Some(draft), || Ok(())).unwrap();
    assert!(Saved::read(&scratch.layout()).unwrap().unwrap().fit_on_attach);

    let now = Instant::now();
    layout.set_viewport(Some(VIEWPORT), now);
    layout.set_viewport(Some(VIEWPORT), now + RESIZE_SETTLE);
    let bound = Saved::read(&scratch.layout()).unwrap().unwrap();
    assert!(!bound.fit_on_attach);
    assert_eq!(bound.viewport, Some(VIEWPORT));
    assert_eq!(bound.positions[0], Some([moved[0] * 1200 / 1920, moved[1] * 800 / 1080]));
    let resized = Viewport {
        client: [1000, 740],
        ..VIEWPORT
    };
    layout.set_viewport(Some(resized), now + RESIZE_SETTLE * 2);
    layout.set_viewport(Some(resized), now + RESIZE_SETTLE * 3);
    assert_eq!(Saved::read(&scratch.layout()).unwrap().unwrap().positions, [None; 3]);
}
