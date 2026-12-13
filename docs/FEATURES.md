# Features

StarRupture Overlay shows a compass, rupture timing and pinned recipe research progress while you play. It reads the supported game without changing game memory, files or saves.

## Settings and feature controls

**General** contains app startup, game-close behaviour and the desktop shortcut. **Wave timer**, **Compass** and **Recipe tracker** each have their own enable checkbox and settings. Switch a feature off to release its reader state and display resources; its options remain saved for next time. Disabled recipe tracking does not prepare or load recipe assets. Local caches remain on disk for reuse. With all features disabled, the app stays in the tray without a game reader. General launch and game-close controls still work.

Save applies feature changes without restarting the app. The overlays may briefly hide while their readers reconnect.

## Rupture countdown

The countdown shows the current rupture stage: STABLE, PRE-WAVE, APPROACHING, INCINERATING, COOLING or GROWBACK. It follows the game's simulation and pauses with verified game pause. The countdown panel hides when the current stage is unavailable. A known stage without verified timing shows `--:--`.

In **Settings > Wave timer > Countdown format**, choose hours when needed (`1:20:00`) or total minutes (`80:00`). Both choices keep the panel width fixed. Below an hour, the display uses `MM:SS`.

Under **Visible stages**, choose when the timer panel appears. All stages are selected by default. Use **Select all stages** to check or clear the whole list. With the wave timer enabled, it keeps tracking the game through hidden stages and reappears at the next selected stage.

The wave panel hides while the game reports waves stopped, including the observed tutorial state. INCINERATING lasts seven seconds before the display changes to COOLING.

The display moves below the pause-menu border. Use **Hide overlay** or **Show overlay** in the tray menu to control HUD visibility.

Borderless, windowed and the supported fullscreen mode are covered in [compatibility](COMPATIBILITY.md). The overlays hide at the main menu and when the game is minimized or closed. Other windows can cover the game and overlays; fullscreen overlays hide when the game loses focus.

## Compass and personal pin

A floating compass at the top centre follows your viewing direction. The fixed centre notch marks straight ahead. If you have a personal map pin, a lime personal-waypoint flag shows its bearing and the distance beneath it. A side arrow guides you toward a pin outside the visible compass range. Distance is horizontal and straight-line, not a walking route or elevation measurement.

Within 25 metres of your personal pin by default, its marker turns cyan-blue and the distance changes to **ARRIVED** in the same colour. The cue clears beyond 35 metres, or when you move or remove the pin. In **Settings > Compass**, change both distances or turn the arrival cue off. The departure distance must exceed the arrival distance to prevent flickering near the boundary. Arrival uses horizontal distance, so check elevation yourself.

The compass remains available without a pin. It hides when the game loses focus, during pause, while the game UI cursor is visible, and when current navigation readings are unavailable. In **Settings > Compass**, turn the compass on or off and choose when it appears. The default, **After map unlock**, waits for the map reward from Moon Energy Corporation level 3. Choose **From the start** to show the compass earlier.

## Recipe research sidebar

With the game focused, open the recipe station and pin up to three unfinished recipes. Hover over a recipe row and press **Alt+X**, or double-click the recipe icon or name. Each recipe has its own compact panel and closes when its research is completed.

| Shortcut target | Result |
| --- | --- |
| Unpinned unfinished recipe, with fewer than three pins | Add a panel |
| Pinned unfinished recipe | Remove that panel |
| Fourth unfinished recipe | Keep the existing three pins |
| Outside the recipe station | Clear all pins |
| Completed recipe or empty space inside the station | Keep the current selection |

Your pinned recipes are remembered separately for each local world and restored when you return. Progress is read fresh before panels appear; completed recipes stay closed. Removing a panel or clearing your pins updates that world's remembered choices. If the app cannot identify one matching local world folder, manual pinning still works but choices are not restored.

Double-click pinning works on recipe icons and names, away from ingredient tiles and INSERT buttons. It leaves the game's normal clicks intact. Double-clicks outside the station do not clear pins. In **Settings > Recipe tracker**, turn double-click pinning on or off.

When the game UI cursor is visible, hover over a material tile to highlight it. After a short pause, a small tooltip anchored to the icon's centre shows the item name. It stays in place while you hover over the same item; moving to another item starts a new tooltip. Moving away hides it.

Each panel shows material icons and submitted/required research amounts. White counters mean you have some material in your bag; the inset number shows that quantity, green when your bag covers the remaining requirement and orange when it holds only some. Red counters mean you have none. A tick marks a completed requirement. Unavailable readings stay distinct from zero stock. Submit materials using the game's INSERT buttons.

When the game's UI cursor is visible, click a panel's **×** to remove that recipe. The close cross turns blue when hovered, without a surrounding hover border, and keeps the game's cursor appearance when available. The rest of the panel lets clicks pass through to the game.

Panels sit side by side above the minimap by default, with a top tab on the leftmost panel and a cut lower-right corner on the rightmost panel. A single panel has both details; the other panel edges are plain. They share the height of the tallest selected recipe, with space reserved for two-line names and close buttons. In Settings, **Enable recipe tracker** controls the whole tab. Turning it off greys out the other recipe controls while preserving their values. **Pinning** groups the shortcut and double-click option; **Appearance** offers scales from 75% to 150%. With a shared HUD layout, this scale also sets the width of the timer and minimap. To change the shortcut, click its box and press Alt or Ctrl with a letter, top-row number or F1–F11, optionally adding Shift, then Save. The Recipe tracker tab fits its controls and expands when setup has a status message. Icons and spacing are compact; a new panel appears only after a successful reading. When the pins are on the right, the rightmost panel keeps the same screen-edge gap during gameplay and pause. On the pause menu, the group shrinks only if it needs more room, leaving at least the same gap beside the menu. Smaller groups keep their normal size and right-edge position. If it cannot fit at a readable size, it hides until the menu closes. Close buttons keep their click area when panels shrink.

The app prepares names, icons and the recipe font automatically from your installed game. Setup works offline, and later launches reuse the local cache. Recipe preparation runs independently so the compass and rupture countdown can keep updating. Progress appears in **Settings > Recipe tracker**. Disabling the tracker or exiting the app stops setup. See [support](SUPPORT.md) if preparation fails.

## Moving panels

While StarRupture has focus, press **Alt+U** to open the layout editor. Drag the outlines for the timer, pinned requirements, and minimap, then choose **Save**. Hold **Shift** while dragging to move along the direction you started in, either horizontally or vertically. Pinned requirements have a single three-slot outline that moves the whole group. The editor shows outlines so you can also position panels that are currently hidden.

**Settings → Panel layout** offers **Left defaults**, **Right defaults**, and **Custom**. The miniature previews each option. Drag a panel in the preview to switch to **Custom**, then choose **Save** to apply your positions. If you arrange panels before the overlay has seen the game window, it fits those positions to the first game window once. In the in-game editor, use **Left** or **Right** under **Preset** to choose a preset before adjusting individual panels. **Reset** restores the original automatic layout. In either editor, press **Ctrl+Z** or select **Undo** to step back through completed moves and preset changes to the last saved layout. **Cancel** or **Esc** discards your edits. When the pause menu opens, the timer and a full group of three pins compact in **Left defaults** and **Right defaults**. **Custom** keeps its gameplay positions and sizes. The selected side persists across display changes. Custom positions reset when the game window size, monitor resolution, or display scaling changes.

## App controls

Right-click the notification-area icon for the tray menu, or double-click it to open Settings.

- **Start StarRupture** launches the game through Steam.
- The optional **Play StarRupture with Overlay** desktop shortcut starts the app and game. Settings can create, update or remove it.
- **Start with Windows** waits in the tray for the game. It is optional and off by default.
- Choose whether the app keeps running, asks or exits when a connected game closes.
- **Check for updates at startup** is on by default. **Check daily** is optional. Both can notify you from the tray when a newer stable version is available.
- **About** shows version and connection information. **Copy support details** helps prepare a bug report.
- **Exit** closes the overlay.

For installation, updates and removal, see the [README](../README.md). For troubleshooting, see [support](SUPPORT.md).

## Save diagnostics

If an enabled panel is missing, choose **Save diagnostics** from the tray menu or About. The text report records the overlay and detected game build, the session role when available, and the status of each enabled feature. It excludes personal paths, player and world names, saves, and raw error logs. You can attach the report to a bug report.
