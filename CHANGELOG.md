# Changelog

## 1.6.2

Supports StarRupture Update 3 on Steam, game version **0.4.1 (build 131596)**, on Windows x64.

- Fixed the Battery icon shown for the Pressurizer recipe for Sulphuric Acid. The Codex and recipe pins now follow the game's recipe icon settings.

## 1.6.1

Supports StarRupture Update 3 on Steam, game version **0.4.1 (build 131596)**, on Windows x64.

- If the overlay cannot read your preferences at startup, it explains the problem and opens with default settings.
- If Settings cannot save your preferences, it keeps your edits so you can try again. Both error dialogs let you copy the details for support.
- Licence notices open faster in a dialog within About. The licence text scrolls with the mouse wheel, and links open the third-party notices and font licence for the installed release.

## 1.6.0

Supports StarRupture Update 3 on Steam, game version **0.4.1 (build 131596)**, on Windows x64.

### Minimap

- Zoom from 50% to 200%. Use the **−** and **+** buttons in the minimap’s top-right corner when the game cursor is visible. The minimap panel stays the same size.
- Nearby zipline routes appear in grey. While you ride, the route turns yellow ahead of and behind you. In **Settings → Minimap → Ziplines**, you can turn the grey routes and the riding highlight on or off independently.

### Settings and Microsoft Store

- On first launch, the overlay creates default settings silently. **Start with Windows** is off for new installs, and the setting now works for Microsoft Store installs.
- Fixed a crash that could occur when checking for updates from a Microsoft Store install.
- Settings show status messages at the top, with successful actions in green and errors in red. The Microsoft Store app icon now has a transparent background.


## 1.5.0

Supports StarRupture Update 3 on Steam, game version **0.4.1 (build 131596)**, on Windows x64.

- If you installed the overlay from Microsoft Store, open **Settings → Updates** to check the Store for a new version. When one is available, choose **Install update** to let Microsoft Store download and install it from the overlay.
- The portable GitHub version still checks GitHub for updates.
- Reposition the Wave Timer, pin group, and minimap. Press **Alt+U** in game or use **Settings → Panel layout** to choose a Left or Right preset or drag the panels into a custom layout. Hold **Shift** in the in-game editor to constrain a drag to one axis and press **Ctrl+Z** to undo a move.
- The minimap now shows underground cave entrances in view, including in multiplayer. Confirmed depletion fades the cave icon. Cave icons respect fog of war and can be turned off in **Settings → Minimap → Underground Caves**.
- Fixed a crash that could occur when opening the Codex in fullscreen. The Codex now uses a plain dim backdrop in fullscreen.
- Fully mined caves now fade on the minimap in single-player.
- The minimap shows connected zipline sections farther ahead and keeps travelled sections visible while they are in view.

## 1.4.1

Supports StarRupture Update 3 on Steam, game version **0.4.1 (build 131596)**, on Windows x64.

- The Wave Timer now works when you join a multiplayer game as a guest. Countdown seconds align more closely with in-game warnings and stage changes.
- The minimap now reads terrain in guest worlds once you unlock the in-game map. It also stays visible above the blur when you open the Codex.
- Turn on **Remember pins in guest mode** in **Settings → Pinned requirements** to keep one shared pin list across worlds you join. This is off by default. Single-player and hosted worlds each keep their own list.
- Codex search matches displayed names. To browse a machine's recipes, open its **Produced items** list in Buildings.
- Fixed Codex opening and closing issues that could leave gameplay blurred or mouse input captured.

## 1.4.1-beta.1

This Windows x64 beta supports StarRupture Update 3 on Steam, game version **0.4.1 (build 131596)**.

- Fixed a Codex window-ordering bug that could leave the game blurred with no visible Codex.
- Codex search matches displayed names. Production results exclude matches found only in ingredients or producer names. To browse a machine’s recipes, open its **Produced items** tab in Buildings.

## 1.4.0 — 2026-12-09

This Windows x64 release supports StarRupture Update 3 on Steam, game version **0.4.1 (build 131596)**. Use Overlay 1.3.1 if you are still on game version 0.4.0.

### Wave and Base attack timers

- The Wave Timer ticks evenly while staying in sync with the game and still pauses with it. The minimap returns immediately when you unpause.
- The Base attack timer shows nearby Monolith charge once you upgrade a Base Core for the first time. It shows when an attack is ready, underway or cooling down, and when no active Monolith is nearby. Turn on the optional time estimate in **Settings > Base attack timer**.

### Codex, pins and rail tooltips

- Raw food and Ignitium appear in the Codex as you discover them. Elementary Building Material unlocks with the Recycler, and machine upgrades appear once you unlock the Development Station.
- Corporation pages show all levels. At **Level max**, the highest level opens automatically. The Codex also has a clear-search button and draggable scrollbars.
- Pin requirements on the left above the minimap. Click an item on a pin to open its Codex entry. The overlay remembers pins in locally hosted worlds.
- Detailed rail tooltips show source and destination buildings, including custom names and multiple destinations on branched routes. The tooltip can show a known item when the other end cannot be identified. Detailed tooltips and the minimap are on by default. Existing installations move pins to the left once and remember later changes.

### Settings and support

- Settings, About, the splash screen and tray menu share the overlay's styling. Settings has a sidebar and tooltips that explain each option.
- Check for new overlay versions from **Settings > Updates**. The startup check is on by default. You can also enable a daily check and get notified through the tray.
- Choose **Save diagnostics** from About or the tray menu after gameplay loads. The shareable report describes each enabled panel and excludes personal paths, player or world names, and raw logs.

## 1.3.1 — 2026-11-30

This Windows x64 release supports StarRupture Update 3: Custom Game on Steam (game version 0.4.0, build 130045).

- The minimap now shows unexplored terrain in black and reveals it as you explore. Your Personal Marker stays visible over the fog.
- Check **Hide fog of war** in **Settings > Minimap** to show all terrain. Fog is visible by default.


## 1.3.0 — 2026-11-29

This Windows x64 release supports StarRupture Update 3: Custom Game on Steam (game version 0.4.0, build 130045).

### Minimap

- Enable the minimap in **Settings > Minimap** after unlocking the in-game map. Choose **North up** or **Heading up** and adjust its size and transparency.
- See your Personal Marker and the nearest enabled Habitat, Base Core, Zipline and Teleporter. The legend shows distances, and smaller, faded icons mark landmarks beyond the map edge. The terrain reflects your world’s current radiation layer.
- While you ride a zipline, the minimap draws the part of the route in view ahead of and behind you, including curves.

### Rail tooltip

- Hold your crosshair on a logistics rail to see which item it’s set up to carry. The tooltip traces in both directions through supports and junctions and can follow a Cargo Receiver back to its paired Dispatcher.
- **Expects** shows the destination’s item when the trace finds no configured supply. **Provides** shows the source’s item when it finds no configured downstream requirement. The tooltip also reports ambiguous or incomplete traces.
- Use **Settings > Rail tooltip** to change the aim delay or tooltip size, hide diagnostic messages, or turn the feature off.

### Loading screens

- Overlay panels stay hidden during loading screens, including when opening a world or using a teleporter.

## 1.2.1 — 2026-11-24

- The overlay now starts quietly in the notification area when Windows launches it at sign-in. When you open it manually, the optional startup notification can still launch StarRupture through Steam.
- Open the updated overlay once to apply this change to an existing **Start with Windows** entry.

## 1.2.0 — 2026-11-22

This Windows x64 update supports the public Steam release of StarRupture Update 3.

### Codex and corporation deliveries

- Corporation pages open at the next level and show live reputation progress, eligible delivery items, reputation per item and the quantity needed to reach the next level. Locked delivery items show a padlock.
- Pin a corporation’s delivery options to the HUD. Quantities update as you earn reputation, and the pin clears when you reach the target.
- Back and Forward follow links opened from the detail pane. Use the Codex controls, Alt+Left/Right or the mouse’s Back/Forward buttons.
- Linked entries select the matching list item and show its details. Meteor Heart is searchable in Production and opens from Base Core. Search text is retained while browsing Equipment and Corporations.

### Compass, timer and startup

- The compass defaults to appearing after the in-game map unlock. Choose **From the start** in Settings to show it earlier.
- Choose which rupture stages show the timer. Each stage has a tooltip, and **Select all stages** checks or clears the list. The timer keeps tracking hidden stages.
- Click the waiting notification to start StarRupture through Steam.
- Starting the overlay from a new folder updates its existing **Start with Windows** entry and app-created desktop shortcut.

## 1.1.2 — 2026-11-19

This Windows x64 update supports the public Steam release of StarRupture Update 3.

- Building upgrade pins show live Development Station submissions, with a cyan checkmark for fully supplied materials. Base Core upgrade pins show the required quantities.
- The Codex shows inventory icons for Helium-3, Crude Oil and ores. It reads the building catalogue through the game state available to multiplayer guests.
- The wave timer panel hides when wave data is unavailable and returns when valid readings resume. The Codex, compass and recipe tracker can connect without the wave timer.
- About correctly identifies official release builds.

## 1.1.1 — 2026-11-19

This Windows x64 update supports the public Steam release of StarRupture Update 3.

### Codex

- Corporation level headings now show a cyan checkmark for unlocked levels, an amber **Next level** label and a padlock for later levels.
- The Corporations tab follows the Corporate Terminal order. Training requirements show their training milestone.
- **Produced items** follows each machine’s game-data recipe order, so entries stay in place as recipes unlock.

### Recipe pins

- Completing recipe research now removes its pin and frees the slot. Pins already converted to production pins by the previous version can be closed individually.
- Raw materials such as Titanium Ore and Helium-3 stay visible in ingredient lists. Their own entries omit **Pin recipe**.

## 1.1.0 — 2026-11-19

Windows x64 release for StarRupture Update 3: Custom Game. The overlay runs alongside the Steam game and reads game data locally.

### Codex and recipe pins

- Press **K** in gameplay to open the searchable Codex. Browse production recipes, buildings, interiors, equipment, and corporation levels and rewards. The shortcut is configurable in Settings.
- Compare recipes for the same output and follow links between ingredients, machines, and corporation unlocks. Base Core shows upgrade costs for unlocked levels and the next available upgrade.
- Pin production recipes, machine upgrades, or Base Core upgrade costs from the Codex. Track up to three pins across the Codex and Recipe Station, and restore your selections per local world. Recipe pins have individual close buttons, material tooltips, and optional double-click pinning in the Recipe Station.

### Compass, wave timer, and startup

- The compass shows your heading, personal map marker, distance, and a configurable arrival cue.
- The wave timer supports Rarely, Normal, and Often fire-wave settings and can show hours when needed or total minutes. The Pre-wave countdown now appears before the first rupture.
- Startup shows a brief splash and an optional Windows notification. The app prepares the Codex in the background after connecting to a loaded world.
- Manage the wave timer, compass, recipe tracker, and Codex separately in Settings.

## 1.1.0-update3.1 — 2026-11-17

### Added

- Update 3 PTB support, including Rarely, Normal and Often fire-wave settings.
- A compass with your personal map pin, distance and a visual arrival cue. Arrival and departure distances are configurable, defaulting to 25 and 35 metres.
- Up to three pinned recipes, remembered separately for each local world, with optional double-click pinning and individual close buttons.
- Recipe item hover feedback and name tooltips.
- Separate Wave timer, Compass and Recipe tracker settings, with independent enable controls.
- A countdown format choice: hours when needed or total minutes.

### Improved

- Faster compass and recipe startup, with responsive countdowns during recipe preparation.
- Disabled features release their resources and skip preparation.
- Compact recipe panels with aligned heights, readable names and pause-menu scaling that preserves their right-edge position.
- Green inventory amounts when your bag holds enough to complete a pinned requirement.
- More compact Settings and About windows, grouped controls and keypress capture for the recipe shortcut.
- A personal-waypoint flag matching the map marker, with blue arrival text and marker.

### Fixed

- Restore per-world recipe pins on Update 3 PTR2, including after restarting the overlay and switching worlds.

- Hide the HUD at the main menu and keep the compass hidden during pause, game menus and use of other applications.
- Show the Pre-wave countdown before the first rupture, and show INCINERATING for seven seconds.
- Keep recipe close buttons clear of the border and steady on refresh.
- Show the supported game version in About and copied support details.
- Preserve valid recipe shortcuts when an unsupported key is pressed.

## 1.0.0 — 2026-10-28

### Features

- Rupture stage and countdown overlay that follows game time and pauses with the game.
- Recipe research sidebar with material icons, submitted/required amounts, completion ticks and bag quantities.
- Alt+X to pin, switch or clear recipes, with automatic closing when research completes.
- Automatic offline recipe setup using the installed game, with cached assets for later launches.
- Tray controls and Settings for visibility, positioning, recipe scale and keyboard shortcuts.
- Optional startup with Windows, a desktop shortcut to launch the app and game, and a choice of what happens when the game closes.

### Improvements

- Fullscreen support, including Alt-Tab and switching back to Borderless.
- Lower memory use during startup and regular play.
- Faster recipe selection and clearing, including clearing outside the recipe station.
- Update existing desktop shortcuts to point to the current app copy.
- Recipe counters and panel styling that match the game's presentation.
- Clearer Settings appearance and populated app details in Windows.
