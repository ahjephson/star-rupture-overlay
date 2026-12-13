# StarRupture Overlay

Keep rupture timing and recipe research progress visible while you play StarRupture.

This unofficial Windows companion adds a rupture countdown, compass and optional recipe tracker over the game. It reads the running game without changing game files, memory or saves.

![Example rupture countdown showing STABLE and an illustrative time of 12:34](assets/overlay-preview.png)

*Example display; the time shown is illustrative.*

## What it does

- Shows a minimap after the in-game map unlock. Choose its orientation, size and landmarks in **Settings → Minimap**.
- Adds a floating compass showing the direction and distance to your personal map pin, with a visual arrival cue.
- Shows the current rupture stage and time remaining, with a countdown that follows the game's simulation and pauses with it.
- Pins up to three recipes and shows fresh research progress. Single-player and hosted worlds remember their own pins. Turn on **Remember pins in guest mode** under **Pinned requirements** to share one saved list across worlds you join.
- Shows which recipe materials you have in your bag and how many you carry.
- Gives each feature its own settings and enable control, with adjustable waypoint arrival distances, recipe placement and scale, keyboard shortcut and countdown format.
- Offers app controls for starting with Windows, launching the game and desktop shortcuts.

## Download and start

Download the app from [Releases](https://github.com/ahjephson/star-rupture-overlay/releases). Stable releases support the main game branch. For a **Pre-release**, check the release notes for the supported game build. Unpublished drafts are not available to download.

1. Download the **Windows x64 ZIP** from Releases. The GitHub **Source code** downloads are not the app.
2. Extract the complete ZIP to a folder you want to keep. Keep the included files together.
3. Open `starrupture-overlay.exe`, then start StarRupture and load your world. You can also choose **Start StarRupture** from the overlay's tray menu.
4. Right-click the overlay icon in the Windows notification area for **Settings**, **About**, **Save diagnostics**, and **Exit**. The icon may be under the notification area's hidden icons arrow.

The app finds the running game automatically. Run it normally, without administrator rights. There is no installer or separate developer tool to install.

### Requirements

- Windows 10 or 11, 64-bit.
- The supported Steam version of StarRupture in borderless, windowed or fullscreen mode. See [supported environment](docs/COMPATIBILITY.md) for the fullscreen compatibility scope.
- A supported installed game for recipe setup. The app prepares icons, names and the font locally using its built-in Rust reader. Setup works offline and later launches reuse the local cache.

Game updates can temporarily break compatibility. Check [supported environment](docs/COMPATIBILITY.md) if the overlay cannot connect.

### Windows SmartScreen

The app is unsigned, so Windows may show **Windows protected your PC** when you first open a downloaded build. If you have checked the download source and trust the app, choose **More info**, then **Run anyway**. A new download or update may prompt again. Release ZIPs include a matching SHA256 checksum so you can check the download; see [download verification](docs/SUPPORT.md#checking-a-download).

## Using the overlay

Right-click the notification-area icon for controls, or double-click it to open Settings. To pin research progress, hover over an unfinished recipe in the station and press **Alt+X**, or double-click its icon or name. Pin up to three recipes; each panel closes when its recipe is completed.

Press **Alt+U** in StarRupture to move the timer, pinned requirements, or minimap. Choose **Save** to keep the layout.

The [features guide](docs/FEATURES.md) covers the rupture countdown, recipe counters and shortcuts, positioning, automatic setup and app controls.

### Codex

Press **K** during gameplay to open the Codex. Search Production, Buildings, and Interiors, or browse Equipment and Corporations. Select an entry to see its materials, machine, or unlock requirements. Different recipes for the same output appear as separate entries. The Codex uses the current world's unlocks and marks visible locked entries with a padlock. Use **Back** and **Forward** to retrace links followed in the details pane. The side buttons on your mouse and **Alt+Left** or **Alt+Right** work too.

The overlay prepares the Codex in the background when it attaches to a loaded world. Press **Esc** or **Tab** in the Codex to close it. Opening a game menu or station also closes it. The Codex stays open when you switch to another app. Change the shortcut or disable the feature in **Settings → Codex**.

Open **Buildings → Base Core** to see and pin the requirements for unlocked levels and the next unlock. You can also pin production recipes and machine upgrades. The Codex and in-game pin controls share the same three pins. Base Core pins show the required quantities. A dash in a progress counter means the submitted amount is unavailable.

## Updating or removing the app

For an update, exit the overlay from its tray menu and extract the new ZIP to a new folder. Keep the old folder until you have checked the new version. Open the new copy's Settings and choose **Update shortcut** if the desktop shortcut points to another copy, or **Create shortcut** if it is missing. If you use Start with Windows, disable it in the old copy's Settings and enable it in the new copy.

To remove the app, disable Start with Windows and remove its desktop shortcut in Settings, exit it, then delete its extracted folder. Preferences and caches are stored separately under `%LOCALAPPDATA%/StarRuptureWaveOverlay`; you can delete that folder too if you want to remove its local data.

## Help and feedback

See [troubleshooting](docs/SUPPORT.md) if the overlay is missing, the countdown shows `--:--`, or recipe setup cannot finish. **About > Copy support details** provides version and connection information for a bug report.

[Bug reports and feature requests](https://github.com/ahjephson/star-rupture-overlay/issues) are welcome. This project is maintained by its owner; **pull requests and code contributions are not accepted**. See the [feedback policy](CONTRIBUTING.md) and [security reporting guidance](SECURITY.md).

## Licence

First-party code and app/tray icon artwork are licensed under [PolyForm Strict 1.0.0](LICENSE), copyright (c) 2026 Alex Jephson. Source availability does not grant permission to modify or redistribute the app; consult the licence for its terms. Dependencies and fonts retain their own licences; see [third-party notices](THIRD-PARTY-NOTICES.md).

An unofficial community utility, unaffiliated with the developers or publisher of StarRupture.
