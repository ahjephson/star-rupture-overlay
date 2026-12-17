# Third-party notices

First-party project code and app/tray icon artwork are licensed under PolyForm Strict 1.0.0, copyright (c) 2026 Alex Jephson. Dependencies retain their upstream licences and copyright notices. Release archives include their notice texts under licenses/ and a dependency-inventory.json with package versions/licence expressions.

| Component | Upstream | Licence | Source-checkout notice location |
| --- | --- | --- | --- |
| jmap | https://github.com/trumank/jmap | MIT | [MIT notice](third-party/jmap/LICENSE) |
| retoc | https://github.com/trumank/retoc | MIT | [MIT notice](third-party/retoc/LICENSE) |
| repak | https://github.com/trumank/repak | MIT OR Apache-2.0 | [MIT notice](third-party/repak/LICENSE-MIT) and [Apache-2.0 notice](third-party/repak/LICENSE-APACHE) |
| bcdec_rs | https://github.com/ScanMountGoat/image_dds | MIT | [Registry notices](licenses/registry/bcdec_rs-0.2.1/) |
| gospel | https://github.com/trumank/gospel | MIT OR Apache-2.0 | [MIT notice](third-party/gospel/LICENSE) |
| patternsleuth | https://github.com/trumank/patternsleuth | MIT OR Apache-2.0 | Upstream manifest declaration; [standard Apache-2.0 text](third-party/LICENSE-APACHE) |
| ser-hex | https://github.com/trumank/ser-hex | MIT OR Apache-2.0 | [MIT notice](third-party/ser-hex/LICENSE-MIT) and [Apache-2.0 notice](third-party/ser-hex/LICENSE-APACHE) |
| Oxanium | https://github.com/sevmeyer/oxanium | SIL OFL1.1 | [Font licence](crates/wave-overlay/assets/fonts/OFL.txt) |

Selected source revisions, file hashes and local adaptations are recorded in [third-party/VENDOR.json](third-party/VENDOR.json) and [dependency review](docs/DEPENDENCIES.md). The retained patternsleuth source declares its dual licence in its exact-revision Cargo manifest. Its notice location is listed above.

Registry dependencies are pinned in Cargo.lock. For crate archives omitting licence files, exact upstream source copies, URLs and hashes are retained under licenses/registry. These notices are included when exporting the reachable dependency graph. The standard Apache-2.0 text is not a replacement for an upstream copyright notice where one exists.

Oxanium font binaries are embedded under their original names and retain their original licence.

## Recipe setup components

Recipe assets are prepared offline by built-in Rust code from the user's installed game. No third-party executable or native decompressor is downloaded or bundled. Selected retoc/repak source and the BC3 decoder retain their licences listed above. The local retoc/repak adaptations exclude unused native loaders and reject unsupported compressed archives. Locally extracted StarRupture icons, fonts and definitions remain in the user cache and retain their owners' rights.

## Development guidance

The repository includes Leonardo Maldonado's [rust-skills](https://github.com/leonardomso/rust-skills) under the MIT licence, copyright (c) 2025 Leonardo Maldonado. The skill, its rule files and the original licence are retained in `.agents/skills/rust-skills/`; `SOURCE.json` records the selected upstream revision and file hashes.
