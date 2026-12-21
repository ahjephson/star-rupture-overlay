# Building and maintaining the app

This guide documents the owner's build and maintenance workflow. Pull requests and code contributions are not accepted. First-party code uses [PolyForm Strict 1.0.0](../LICENSE). Read [architecture](ARCHITECTURE.md) and [compatibility](COMPATIBILITY.md) before maintenance.

PTB compatibility work stays on `update3` while Update 3 is in PTB.

## Build a local candidate

Use Windows with the Rust toolchain pinned in [rust-toolchain.toml](../rust-toolchain.toml), Visual Studio C++ Build Tools and the Windows SDK, PowerShell 7 and Git. Run commands from the repository root:

```powershell
./scripts/Install-QualityTools.ps1
./scripts/Test-Dependencies.ps1
./scripts/Test-PublicContent.ps1
./scripts/Build.ps1
$candidate = Join-Path local/test-builds (Get-Content local/test-builds/latest.txt -Raw)
./scripts/Package-Release.ps1 -BuildDirectory $candidate
```

Build.ps1 checks formatting, strict Clippy, workspace tests and vendor hashes. By default, it keeps the latest successful test build in `local/test-builds` and removes older managed builds after the new one succeeds. Any older build still running is kept until a later build. Use `-OutputDirectory` with a fresh folder to retain a separate build for release packaging. Keep ZIP and MSIX packages in their own output folders. Use `-Offline` with cached dependencies, or `-ToolchainDirectory PATH` for the pinned local toolchain. Packaging requires a clean checkout by default; `-AllowUncommitted` marks development archives. [Release preparation](RELEASING.md) and [deployment](DEPLOYMENT.md) describe the separate packaging and activation steps.

Build.ps1 uses the highest stable tag reachable from the checkout. A commit at that tag uses its version. Later commits use the next minor with a commit-count suffix, such as `1.3.0-dev.16`. Use `-VersionIncrement Patch` or `-VersionIncrement Major` to test a different release increment. Fetch tags and use a full Git checkout to match CI. Direct Cargo invocations use the Cargo package version as a fallback.

On local runs, Build.ps1 and Test.ps1 remove their temporary Cargo build output when they finish. An explicitly configured CARGO_TARGET_DIR and the GitHub Actions cache are kept for reuse. Direct Cargo commands manage their own output.

Recipe setup uses built-in Rust code to prepare assets offline from the supported installed game. A loaded world supplies the native type schema; the app discovers the archives and maintains its local asset cache. The recipe diagnostics below cover finite setup, cancellation, rendering and live reader checks. All generated data belongs in ignored local storage.

## Rust conventions

Follow the [Rust Style Guide](https://doc.rust-lang.org/style-guide/) and use the pinned rustfmt and Clippy versions. Keep macro bodies readable; expand large observation objects across lines. Use workspace inheritance for shared Cargo package settings.

Keep modules focused on discovery, observation validation, timing, rendering or application lifetime. Prefer explicit imports for project dependencies and the narrowest useful visibility. Win32 API imports may be grouped by platform namespace. Use ownership and RAII for resources and document the lifetime, thread and aliasing requirements of unsafe interfaces. Error handling must preserve unavailable states and existing cleanup paths.

For maintenance refactors, preserve configuration acceptance, serialized fields, numeric operations, read ordering, scheduling and native resource lifetimes. Make formatting changes separately from structural changes. Changes to compatibility, timing, UI behaviour or error handling need explicit scope and regression coverage. Preserve validation guards and observed native timing during cleanup.

## Documentation

Describe current behaviour and supported conditions for the document's audience. Explain technical constraints where they help readers operate or maintain the app. Keep each prose paragraph on one source line and preserve structural breaks for headings, lists, tables and code. Preserve source and licence provenance. Summarize checks and limitations in change summaries, link relevant CI runs, and include release-specific live checks in release notes. Keep personal records and raw diagnostics in ignored local storage.

## Local checks

Use the toolchain in rust-toolchain.toml and PowerShell 7:

```powershell
./scripts/Format.ps1
./scripts/Test.ps1
./scripts/Install-QualityTools.ps1
./scripts/Test-Dependencies.ps1
./scripts/Test-PublicContent.ps1
```

Workspace lint inheritance denies undocumented unsafe blocks and missing public unsafe-function safety contracts in every first-party crate. The formatter visits first-party Rust files only. Do not run a formatter over vendored dependencies. Vendor bytes and font hashes are checked separately; intentional patches require a reason and before/after hashes in third-party/VENDOR.json. Dependency changes must update Cargo.lock and pass the dependency policy in deny.toml.

Windows CI checks formatting, Clippy, workspace tests, a development build, dependency policy and vendor/font/icon hashes on pushes to main and update3. It caches Cargo downloads and development build output. Successful main builds save caches for later runs.

For full verification, build and package in a fresh ignored output folder, then run `Test-Release.ps1` against the ZIP. Release tests delete their unpacked copies and diagnostics when they finish. Pass `-KeepResults` to retain native screenshots and logs. The **Windows package verification** workflow runs these checks manually and when dependency, build, packaging, workflow, asset or licence files change. It tests the app's own hidden native window, renderer, archive rejection, installation, upgrade and rollback without a game or elevated privileges. Its candidate ZIP and checksum are retained for two days. Run this workflow before release preparation and for source changes that need native package diagnostics.

Reader/timing changes also need bounded live verification against the supported build before a release. Report the live checks actually performed and their limitations. With the game running, the candidate's `--self-test-reader ABSOLUTE-PRIVATE-DIRECTORY` performs 24 validated observations and stops. The optional `scripts/Test-ReaderLifecycle.ps1` additionally tests GUI startup/duplicates/shutdown; exit other overlay instances before that lifecycle test. Keep raw results local.

## Artwork

Application and tray artwork, the raster source, generated ICO and hash inventory are in `crates/wave-overlay/assets/icon/`. Builds use the checked-in ICO. The Windows SDK resource compiler embeds the icon during the build. Artwork changes must update the ICO and its hash inventory together.

## Safety and privacy

Preserve read-only access, exact build/path pins, object allocation/session checks, observation bounds and stale-data behavior. Fast menu data changes layout only. Keep game access within the query/read-only boundary and run with standard user privileges.

Report bugs using version numbers, reproduction steps and redacted diagnostics. Keep local settings, account paths, process addresses, memory dumps, save files, game assets and extracted datasets outside source control. Review tracked content and history alongside the automated secret-pattern checks before publication.

## Recipe tracker diagnostics

- `--self-test-asset-setup ABSOLUTE-DIRECTORY` exercises the production first-run path in an isolated cache, then checks recipe renders, font selection and 24 world observations. Repeating it checks cache reuse.
- `--self-test-asset-disabled ABSOLUTE-DIRECTORY` checks 24 world observations with setup disabled and verifies that no recipe cache is created.
- `--self-test-asset-cancel ABSOLUTE-DIRECTORY` starts only owned fixture processes and verifies that cancellation stops the entire process tree.
- Run the usual formatting, strict Clippy, workspace tests, dependency/vendor checks and release/package regressions.
- `--self-test-recipes ABSOLUTE-DIRECTORY` checks native shortcut conflict/release handling, actual Nippo font selection, partial/completed/stale renders and premultiplied alpha, using synthetic counters and owned offscreen windows. It does not read the game or start a normal overlay.
- `--self-test-recipe-warmup ABSOLUTE-DIRECTORY` runs the production worker for 24 world observations with connection preparation enabled and no shortcut requests. It verifies unchanged selection and joined shutdown; local logs record connection setup timing.
- `--self-test-dialogs ABSOLUTE-DIRECTORY` checks native settings defaults, Save, Cancel, invalid/file-failure paths and recipe control persistence using isolated preferences.
- `--self-test-recipe-reader ABSOLUTE-DIRECTORY [NATIVE-RECIPE-ID]` measures a bounded hover scan and makes three finite, guarded research observations plus bag inventory against a supported running game. It defaults to Biofilament; an explicit catalogue recipe ID also permits checking validated absence after completion. It records visible row and recipe-header mouse candidates without pinning them, submitting items, opening windows or changing the running overlay. An unavailable candidate outside the station is expected and does not verify hover capture.
- Manually verify three-pin add/remove and fourth-pin rejection; mouse pinning on recipe icons/names, no pinning on ingredient/INSERT controls, invalid/completed targets and rapid successive captures; each close target without focus theft; pause-menu scaling/restoration and minimum-size hiding; Alt+X over the recipe icon, material tiles and row space; scrolling and closing/reopening the station; tracking after walking away; partial submissions, completion and clearing; shortcut changes/conflicts; focus changes; scale and placement. Automated counter reads do not establish those manual results.

The optional `scripts/Import-RecipeAssets.ps1` prepares local exported test fixtures. Keep them outside Git and release archives.

`--self-test-idle-presence` checks only OS game-process presence, without starting a memory reader or normal overlay. Feature-setting acceptance also checks four-tab visibility/enablement, numeric threshold rejection and persistence, joined disable cleanup and all-disabled reader suppression using owned native fixtures. Verify wave-off compass/recipe operation and repeated disable/enable in a loaded game separately; offscreen UI checks do not establish live compatibility.

## Compass diagnostics

`--self-test-compass ABSOLUTE-PRIVATE-DIRECTORY` renders synthetic no-pin, ahead, left, right, behind and north-wrap states; checks transparent premultiplied pixels and buffer reuse; and verifies pause, disabled, unavailable, stale and focus-loss hiding with owned offscreen windows. It also checks repeated unfocused refreshes, focus loss during rendering and recovery on focus return without changing actual foreground focus. Package verification includes this diagnostic. `--self-test-compass-reader ABSOLUTE-PRIVATE-DIRECTORY` performs 90 finite read-only navigation observations against a loaded world, records private samples and read timings, then joins shutdown. It does not start a normal overlay or change the game. Live turning, pin placement/removal, drone view and appearance require separate checks.
`--self-test-recipe-identity ABSOLUTE-PRIVATE-DIRECTORY` performs two guarded checks of the loaded local world's folder association and writes a private diagnostic report. It does not read save contents, write game memory or modify save files. Storage/model tests cover separate worlds, ambiguous folder rejection, bounded choice files, fresh progress restoration, completed-recipe removal, manual-action races and clearing. Live restart and world-switch behaviour require separate checks. The compass render diagnostic also captures the cyan-blue ARRIVED state.

`--self-test-feature-workers ABSOLUTE-PRIVATE-DIRECTORY` starts the production feature workers with isolated controls and a deliberate 12-second recipe-cache delay. It requires a loaded supported world and an existing validated recipe catalogue. It checks stream envelopes, continued wave/compass observations during preparation, subsequent recipe binding readiness and joined shutdown, then records private timings. It neither extracts assets nor changes game memory, saves, UI selection or installed preferences. A 90-second deadline bounds the diagnostic. Compare memory using equivalent finite diagnostics and cache conditions; cold discovery peaks and regular usage are separate measurements. Main-menu transitions, world switching and UI appearance require separate checks.
`--self-test-compass-warmup ABSOLUTE-PRIVATE-DIRECTORY` configures the compass with regular sampling disabled for eight seconds after shared-session readiness, then enables sampling and requires its first valid sample within 250 ms. It checks that metadata can prepare while hidden and that no camera sample is delivered before enabling. It collects 90 samples and joins shutdown without opening a normal overlay or changing game state. The overall diagnostic retains its 120-second deadline.
Recipe-reader diagnostics report bindingDiscoveryMillis, startupRegistryScans and hotPathRegistryScans. Run once with an empty isolated native-lookups directory, then again in the same directory to verify bounded recovery followed by zero startup scans. Corrupt only a private test hint file to check path-mismatch rejection and repair. Compass-reader diagnostics report featureRegistryScans; the owned-reference compass path must report zero even without index hints. Use a complete physical desktop capture for visual startup timing: window-DC capture can return stale game compositions, and logical display dimensions may differ from physical capture bounds.
Release checks also run scripts/Test-ReleasePolicy.ps1, a network-free fixture covering stable/main and Update 3 preview tags, matching app versions and branch ancestry. It creates only disposable unsigned commits and tags in ignored local storage; it does not change the project refs or signing configuration.

## Catalogue preparation check

`--self-test-codex ABSOLUTE-PRIVATE-DIRECTORY` runs finite read-only preparation on a standard worker thread, using an isolated cache directory and a loaded local world. The app prepares missing catalogue assets in its own bounded child process, checks metadata search and one lazy icon load, and writes `catalogue-check.json`. It starts no overlay windows, changes no game UI or saves, and leaves the installed overlay unchanged. Use `--self-test-codex-live` with the same argument during active gameplay to check the live data and filtered rows. It writes `catalogue-live-check.json` in the private directory.

Run the diagnostic twice in separate processes with the same directory. A cold cache may require bounded connection/class-index recovery, one native-schema generation and one archive-index pass. A warm cache must report no registry recovery, no owned-reference recovery and zero archive-index/package-decoding work. Schema cache hits avoid native type discovery. Keep reports and generated game assets in ignored local storage; do not include them in packages or commit them. Synthetic tests cover source/context invalidation, corrupt metadata and icon rejection, bounded search, cancellation and preserved cache receipts.
