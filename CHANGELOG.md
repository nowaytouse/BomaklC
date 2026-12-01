# Changelog

All notable changes to this project will be documented in this file.

## BomaklC 0.2.0

- New GPUI desktop workspace; the previous review interface remains available in compatibility mode.
- Conservative and extra-gentle checks share the existing limiters, Retry-After cooldowns and positive-only local memory.
- Local browser-family artwork and a larger app mark; user data remains separate from release artifacts.

## [Unreleased] - 2026-08-28

### Added

- Bundled English and Simplified Chinese JSON catalogs for the native welcome screen and toolbar, with a matching Chinese usage guide.

### Changed

- Hardened the core workflow to collect every discovered profile into isolated snapshots, preserve per-profile read errors, exclude `.onion` URLs before deduplication, and use byte-exact URL identity.
- Split site-existence and deep-content probing, with public-suffix-aware site keys, same-day retries, structured DNS evidence, and conservative quarantine-only deletion.
- Disabled legacy history/sensitive-export/organization/pipeline/GUI entry points from the supported CLI surface; GUI work remains deferred.
- Added an auditable requirement matrix at `docs/project-requirements-status.md`.

## [1.4.1] - 2026-07-27

### Added

- **Safari plist collection**: Implemented recursive collection into unified `BookmarkNode` trees.
- **Natural English Summary Generator**: Added `SUMMARY-REPORT.md` generation automatically accompanying sidecar audit packages.

### Changed

- **Dependencies & Code Quality**: Upgraded dependencies to latest compatible versions (`cargo update`), applied strict `clippy` checks, and formatted codebase with `cargo fmt`.

## [1.4.0] - 2026-07-27

### Added

- **Unified Internal Data Model**: Introduced `SourceDescriptor`, `BookmarkRootKind`, `FolderNode`, `BookmarkOccurrence`, `CanonicalBookmark`, `DuplicateGroupReport`, and `RunManifest` to guarantee full data lineage and auditability.
- **Copy-on-Read Snapshot Isolation**: Added `create_profile_snapshot` to guarantee zero runtime DB mutations and compute SHA-256 integrity hashes for all harvested profiles.
- **Auditable Pipeline Commands**: Added `bsync inventory`, `bsync collect`, `bsync dedupe`, and `bsync pipeline` subcommands.
- **Dual HTML & Audit Reports**: Generates `bookmarks-original.html` (100% hierarchy preserved) alongside `bookmarks-deduplicated.html` (exact URL deduplicated) and sidecar reports (`inventory.json`, `duplicates.json`, `duplicates.csv`, `run-manifest.json`).
- **Enhanced URL Health Classification**: Expanded `ValidationStatus` to 14+ fine-grained classifications preventing accidental deletion of 403, 429, 5xx, or transient network timeouts.

## [1.3.0] - 2026-07-24

### Added

- **Web GUI Dashboard (`bsync gui` / `bsync ui`)**: Native dark-mode glassmorphism Web Dashboard powered by `axum` and embedded HTML/CSS/JS frontend. Includes one-click browser detection, visual bookmark export, URL validation controls, and result merging.
- **Real-Time Log Stream**: Server-Sent Events (SSE) log terminal built into the GUI to stream engine activity in real time.
- **Multi-Profile Bookmark Collection**: Support scanning and extracting bookmarks across all user profiles for Chrome, Firefox, Waterfox, LibreWolf, Brave, and Safari.
- **Pure Rust Binary Tools**: Added subcommands (`pipeline`, `merge-results`, `waterfox-cleanup`, `sync_now`) replacing legacy shell scripts.

### Changed

- **Folder Architecture Cleanup**: Standardized repository layout into `src/assets`, `src/bin`, `src/gui`, `src/tests`, and `src/examples`.
- **Default Executable Target**: Added `default-run = "browser-bookmark-sync"` to `Cargo.toml` for seamless `cargo run` execution.

### Fixed

- **HTML Structure Parity**: Fixed wrapper stripping in `merge_check_result_files` to properly unwrap `📁镜像文件夹` root tags, ensuring 100% output equivalence.
- **Firefox Derivative Scanning**: Improved SQLite database parsing for LibreWolf and Waterfox profiles.

---

## [1.2.0] - 2024-12-20

### Added

- **Quick Processing Pipeline**: Automated batch pipeline to extract, organize, check dead links, and merge bookmarks across all browsers.
- **Result Merging Utility**: Command to merge categorized check results (`valid.html`, `invalid.html`, etc.) into a unified report.

### Improved

- **Folder Structure Preservation**: HTML parser now correctly handles `<DT><H3>` tags using stack-based node parsing.
- **Dead Link Verification**: HTTP 403, 503, and 429 status codes are now recognized as valid endpoints.
- **Reduced False Positives**: Reduced verification uncertainty rate from 87% to 3.7%.
- **Accurate Bookmark Counting**: Switched to recursive tree counting for precise log metrics.

### Fixed

- Fixed URL checker connection freeze by setting strict connection and idle pool timeouts.
