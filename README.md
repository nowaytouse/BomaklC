# BomaklC

[English](README.md) · [简体中文](README.zh-Hans.md)

`bsync` is a macOS, pure-Rust utility for one job: collect bookmarks from every supported browser and profile, make a deterministic clean copy, and identify stale site or page links for review.

It does not synchronize browsers, write browser profiles, upload bookmarks to cloud services, run a web server, export passwords/cookies/history, or call a local AI model. The original browser data remains untouched; import a reviewed HTML copy yourself.

## Supported workflow

1. Discover all browser installations and profiles.
2. Collect a complete bookmark tree and exact URL deduplication evidence.
3. Export a cleaned HTML copy with duplicate and empty-folder cleanup.
4. Run same-day site and content health checks with bounded retries.
5. Review quarantine candidates before any separate, explicitly approved apply step.

The collector covers Chromium-family profiles, Gecko profiles, and Safari where their local bookmark stores are available. A failed profile is reported instead of silently producing a partial harvest.

Add `--reading-list` to export Safari and Chromium reading lists from isolated snapshots. Chromium local and account records are included; per-source counts and unsupported Gecko reading-list coverage appear in the export report. An unreadable or changing store fails the export instead of masquerading as an empty list. Safari Technology Preview bookmark stores are discovered separately when present. Safari custom profile-to-Favorites mappings are not yet verified, so these reports do not claim universal source completeness.

## Install

Local builds and CI use rolling Rust nightly through `rust-toolchain.toml`. The package requires Rust 1.100 or newer.

```bash
git clone https://github.com/nowaytouse/BomaklC.git
cd BomaklC
cargo build --locked --release
cp target/release/browser-bookmark-sync /usr/local/bin/bsync
```

## Core commands

```bash
# Inspect browsers and every discovered profile
bsync inventory

# Export a deterministic, deduplicated bookmark copy
bsync export -o ~/Downloads/all_bookmarks.html --all-profiles -d --clean

# Validate the exported copy; --slow limits per-host request load
bsync check --file ~/Downloads/all_bookmarks.html \
  --slow --history-db ./bookmark-health.sqlite \
  --export-dir ~/Downloads/check_results

# Review candidates and write a selection file; review is non-destructive
bsync health quarantine --db ./bookmark-health.sqlite \
  --output ./quarantine-selection.json

# Only after review: filter a generated check copy into a new output file
bsync health apply-quarantine --db ./bookmark-health.sqlite \
  --selection ./quarantine-selection.json \
  --input ~/Downloads/all_bookmarks.html \
  --output ~/Downloads/bookmarks-cleaned.html --confirm
```

`check` has two distinct validation targets: site availability and the saved page/video/resource path. A temporary failure is retried within the same day. A real, uncached success preserves the bookmark as live/recovered even when another probe disagrees. Uncertain results remain for review.

The trusted-site list skips only redundant site preflight work; it never skips page, repository, post, or video checks. Content probing is suppressed only when the site itself is already `ConfirmedDead`. Raw 404/410 responses require three completed, uncached same-day runs and two verifier families before a content URL becomes a quarantine candidate. The current run must also contain qualifying evidence; interrupted transfers cannot borrow older failures to confirm a deletion candidate. A real successful retry keeps the bookmark.

The default secondary verifier is `curl`. Every secondary request re-enters the same host/domain rate limiter and shares its cooldowns. Slow mode spaces scheduled primary/secondary probes to the same host/domain by at least two seconds and allows at most one configured secondary verifier per strong-failure round. Without a working second verifier, raw 404/410 responses remain unconfirmed. Unauthenticated probes cannot reliably distinguish a deleted resource from a private resource that deliberately returns an ordinary 404, so quarantine still requires human review.

Within one CLI content-check invocation, site preflight and content probing retain the same scheduler, including remaining server `Retry-After` waits and host/domain pacing. Changing phase does not reset the route, request limits or database connection. This is not a machine-wide traffic limiter or a promise that all backend-internal requests already have individual scheduling; see the [network boundaries](docs/health-accuracy.md#network-pacing-across-phases).

The HealthEngine native HTTP path schedules every explicit send, including HEAD-to-GET fallback and each redirect, against the actual destination host/domain. It disables automatic redirects and protocol retries, preserves a single transport budget for each redirect chain and holds its permission until the body is consumed or discarded. Cancellation releases host accounting as well as the global slot. Slow-mode concurrency is capped at the smaller of the requested value and two; it never raises a request for one slot to two. Normal CLI checks select HealthEngine through their default history database, including Site-only checks. Optional validation-copy/pipeline paths using the legacy checker and optional external tools remain separate network boundaries.

Native DNS uses an explicit TTL cache: a cache hit keeps the original observation times and records `actual_request=no` / `cache_hit=true`, rather than manufacturing another independent failure. Cold lookups sharing one provider instance are serialized with a 200 ms interval (two seconds in slow mode). They request one absolute A record rather than parallel A/AAAA lookups, disable outer retries and the hosts file, and do not probe IP literals, `localhost` / `.localhost`, `.invalid`, `.local`, `.onion` names or explicit proxy routes. A NOERROR response without an A record does not declare an IPv6-only name dead. Provider lookup pacing is not per-packet scheduling: CNAME following, endpoint failover and a reused-connection resend remain internal resolver boundaries. See [DNS evidence and query boundaries](docs/health-accuracy.md#dns-cache-provenance-and-bounded-lookups-rule-version-15).

Oversized or interrupted HTML is not complete content evidence. A query-bearing canonical route (for example `/index.php?article=42`) is not treated as a lost homepage redirect. Homepage-like redirects without stronger evidence remain review-only, not deletion evidence. YouTube-specific removal checks require an associated player assignment on a supported video URL, not error text quoted in ordinary HTML; unavailable, restricted and conflicting player states stay review-only. Qualifying history requires a real, nonfuture run completion and valid request timestamps no later than that completion; invalid time metadata is never replaced with the current time or silently dropped to manufacture consensus. Real success times are ordered as instants, not timestamp text; an unorderable real success prevents death confirmation rather than disappearing. Evidence reads use one database snapshot rather than mixing a precommit success cutoff with postcommit failures. Rule version 15 and the request/DNS/cache strategy hashes prevent reuse of earlier classifications under the current semantics. See [accuracy and reliability boundaries](docs/health-accuracy.md) for reference-tool comparisons and executable acceptance cases.

Before opening the log, file checks reject any log, status, plan or health report path that points to the bookmark input. When rechecking a category file such as live.html, choose a different report directory. Content checks also write site reports during preflight. Proxy configuration messages omit the supplied URL, including credentials.

Checks append process, status, scan lifecycle, and progress events to `browser-sync.log` under `--export-dir` (or to `./browser-sync-check.log` when no directory is supplied). The same directory contains an atomic `check-status.json`: a normal exit records `completed`, while SIGINT/SIGTERM records `aborted` and the signal name is logged. SIGKILL cannot be handled by any process; in that case `running` plus a dead PID and no later `process_finished` event is durable interruption evidence. Use the global `--log-file` option to choose another log path.

Status schema 2 also records the current `phase` (`preparing`, `site`, or `content`) and phase-local `completed_targets` / `total_targets`. Unknown totals are `null`, not zero. Completed targets include reused results and are not a count of new network requests. Progress writes are throttled to once every two seconds, except the first target, phase boundaries, and terminal updates. Counts never regress when concurrent callbacks arrive out of order, and late callbacks cannot overwrite an aborted/completed status. A quiet timestamp alone does not prove a stalled process: requests, retries, and cooldowns may still be in flight. `network_consistency` remains `unverified`; `deletion_stage_status` is `not_run`. Neither 100% phase progress nor a completed process proves source coverage or grants permission to delete.

Reports now distinguish the scope invocation's `scan_id` from the original evidence's run/check identity. `health-provenance.json` and its Site/Content alias preserve original observation times, request/cache flags and known source configuration/rule identities; unavailable source metadata is `null`, never invented from the export time. The summary partitions processed targets into fresh-probed, reuse-only and without fresh/reused network evidence. These are final reported evidence counts, not every retry or physical request. Legacy summary fields and the seven-column CSV remain compatible; old summaries have unknown provenance, not zero fresh requests. Same-day positive reuse requires valid, recent original real-request timestamps; damaged or cached-only source records are probed again instead of refreshing their timestamps. This adds report provenance, not a cross-batch GUI timeline or automatic history copying into a clean batch. See [batch evidence records](docs/health-accuracy.md#batch-evidence-records).

Original source identities are also persisted per attempt in health database schema 4, so they survive closing and reopening the program. Older rows remain unknown rather than being backfilled with current identities. `bsync health history --db ./bookmark-health.sqlite --url 'https://example.com/article'` reads an existing database without creating or migrating it, and shows individual checks, run completion, stored verdicts, request/cache flags and original source metadata. Add `--json` for structured output; diagnostics go to stderr. History pages default to 50 checks (`--limit 1..500`, `--offset N`), newest stored checks first, with every selected check's attempts kept together. Viewing history never starts requests or certifies deletion eligibility; cached, incomplete, old-policy or damaged evidence still has to pass the existing confirmation rules.

Schema 5 separately records each engine scope invocation and its planned targets, including targets that only reused old evidence. Use `bsync health history --scans --json --db ./bookmark-health.sqlite --url 'https://example.com/article'` to inspect these memberships after reopening the program. Pages select scans first and keep same-URL bookmark IDs together. `recording_available: false` with `scans: null` means a legacy database did not record memberships, not that the URL was never checked. Pending targets have `result: null`; an incomplete scan can still be running, interrupted or failed, without a fabricated exit cause. Success is recorded only after every planned target has a result and report export succeeds; `partial: true` still means the caller limited the target set. Memberships do not create independent checks or increase death-confirmation counts.

`check --delete` is intentionally disabled and returns a nonzero exit status. Use the quarantine review, then the separately approved `bsync health apply-quarantine` workflow. No command in the supported surface writes browser profiles.

Useful supporting commands are `collect`, `dedupe`, `list`, `validate`, and `merge-results`. `--all-profiles` is the default for collection/export; `--include` accepts additional bookmark HTML/JSON sources.

Rejected `export` options return a nonzero exit status. Incremental `export --update <existing.html>` reads the existing HTML before inspecting sources and stops if that file cannot be read; it never substitutes an empty collection for an unreadable update input. These failures leave any existing output file untouched.

Optional `export --validate-copy <new.html>` requires a new destination distinct from the export HTML and its report. Path conflicts, existing files (including broken symlinks), missing parent directories, and zero validation concurrency fail before source collection. Validation uses a private staged copy and publishes it without overwriting another file only after parsing and checking succeed. Copy, parser, checker initialization, and report errors return failure; a copy already published before a later report-write error is retained, but the command still fails. Incremental validation writes a fresh validation-only report, not old export statistics. URL-limited validation sorts targets before selecting the limit.

HTML imports reject ordinary text and input whose bookmark entries cannot be parsed completely without changing URLs/titles or losing entries. An explicitly empty bookmark list remains valid. Some nonstandard HTML layouts/entities are intentionally rejected with a re-export instruction rather than accepted as a partial import. Dates outside the representable millisecond range are left unknown, not replaced with the current time.

`merge-results` requires at least one result partition (`valid.html`, `invalid.html`, `uncertain.html`, or `skipped.html`). Every present partition must be readable and parse successfully before an output is written; an output path that resolves to a partition input is rejected. Absent partitions remain optional.

Health retry, quarantine selection, and summary rebuild fail when the requested database is missing. Retry validates all selected URLs before starting probes, instead of silently dropping invalid rows. Dashboard watch/monitor commands surface database errors and return failure; a monitor waiting for a not-yet-created database still waits, and its refresh delay can be interrupted with Ctrl+C/SIGTERM.

## Template organization

Automatic AI organization is not part of the current product. If a future release exposes template organization, it must be an explicit file-only operation with a required rules/template file; it must never be part of export or health checking by default.

## Native desktop review GUI

Open **BomaklC.app** in the repository root. Home offers browser import, file import, a synthetic sample and a way back to the current review. Returning Home preserves a real review and ends the sample. **Close review** clears the open batch without deleting history or stopping a check. Use **Manual checklist** to select a browser, a profile or individual originals and record their progress in one step. Selections and progress never modify the browser. During a check, progress updates automatically, even on Home. The review keeps your selections and export decisions when verified results arrive. **Next to review** jumps to an undecided link that needs attention without picking it. While a check is active you can still review and change settings, but cannot replace its source. Settings groups appearance, language, list density, scan pacing, network controls and export options. Network checks remain opt-in.

**Live results and manual checks.** Site preflight does not label individual bookmarks. Page results appear as provisional updates until the batch is verified. Right-click a bookmark or press Shift+F10 to open a web link or record a manual result. Enter opens the focused link in the full list. The manual result and its timestamp belong to that occurrence in the same input and can be cleared. They never replace scan evidence or change the export decision. The offline sample saves neither checks nor manual results. Identical legacy sample copies are hidden from recent checks, not deleted.

**Import files or folders…** accepts one or more browser-exported `.html` or `.htm` files. Choosing a folder also lists files in its subfolders; exclude any you do not want before importing. No browser profiles or websites are accessed along this path. From an open review, **Append to current review** keeps existing bookmarks, selections, decisions and undo history. An unchanged file already imported from the same path is not added twice; identical URLs in different files remain available for duplicate review. **Start a new review…** uses only this selection after confirmation. Cancelling or failing to read a selected export leaves your review and source files unchanged. The browser source picker also accepts local files and folders.

**Preview & export** shows the folder tree without writing anything. **Save HTML as…** writes a new Netscape bookmark file without changing the source. **Organize folders** trims redundant plain separators and empty branches, including separator-only folders. Within each section, it merges identically named sibling folders without attributes or notes and lists folders first by name. It never deduplicates links implicitly. **Prune empty folders** keeps notes, separators and order; **Keep structure** also keeps empty folders. New preferences default to pruning; existing preferences are respected. Bound Brave / Chrome handoffs disallow merging and reordering to preserve identity checks.

Expand folders in **Preview**, or use **Changes** to keep specific empty folders or split individual merges. Switching rules clears overrides. The app refuses to publish if the preview no longer matches.

**Optional Brave / Chrome cleanup on macOS:** In **Move bookmarks**, recover a previous export or import a browser profile. After export and verification in the destination, choose **Connect browser**. Use **连接并核对** in the [bundled extension](browser-helper/README.md) in the original profile. Check synchronization is off, review the selected items and approve, then confirm in the app within two minutes. An export or connection alone never removes bookmarks. Direct connection transfers no merged HTML and needs no file pickers. Settings → Developer mode exposes the manual fallback. Ordinary HTML, Safari and reading lists have no cleanup identity.

**Restore review…** is on Home and in the review sidebar. Choose either the previously exported HTML or its sibling `.review-audit.json`. Check the original, exported and excluded counts. Verify against the current list if eligible, or choose the same original browsers or files. If Safari deleted the HTML, select the report and verify the originals. Older reports without a layout fingerprint require a byte-exact replay. Only a full match restores exclusions and folder rules. This does not restore health checks or removal approvals. **Open saved check…** is for previous link health results.

Existing preferences, batches and green memory stay at their original local storage location.

**Check again** reuses the last 24 hours of genuine successful HTTP results across
GUI batches and app restarts. The local green memory keys exact probe URLs by scope:
a working site root does not clear its pages. Different proxy endpoints, DNS
policies, rules, or request settings require a new check. Reuse keeps the original
observation time and is reported as reuse, not a new request or deletion evidence.
The first run with this version starts cold. The compact memory stores URL hashes
and success metadata, not bookmark titles or page bodies. Each batch still has
its own history database. CLI users who want the same behavior across isolated
batches can pass the same `--green-memory FILE` with a fresh `--history-db` on
each run; omitting it preserves the existing same-database resume behavior.

Install [Smart Build](https://github.com/nowaytouse/smart-build) 0.12.1 or newer for local builds. The command below uses the same revision as packaging CI. Fetch the locked dependencies before building offline.

```sh
cargo install --locked --git https://github.com/nowaytouse/smart-build.git --rev "$(cat .github/smart-build-revision)" smart-build
cargo fetch --locked
bash packaging/macos/build-app.sh --stage
```

Inspect the signed candidate in `.smart-build/`. Omit `--stage` to update `./BomaklC.app` after quitting it. For a trusted existing app with no receipt, use `--adopt` once to keep a backup. Move a legacy `Bookmark Cleaner.app` aside first. After installation, run `smart-build --check --installed ./BomaklC.app --json` and confirm that `status` is `verified`. A preview leaves the installed receipt unchanged. Local builds use ad hoc signing without notarization.

BomaklC uses a GPUI bookmark list with written health and decision labels. Green means current reachable evidence, red means current confirmed-dead evidence, amber means uncertainty or rechecking is needed, and gray means untested. Health and removal are independent. The window and app icon use the transparent cat-and-bookmark symbol.

**Import browsers** initially lists supported macOS browser apps with a verified app bundle and matching local storage. The picker shows detected profile names before import; nothing is selected. To recover data left behind by a removed browser, enable **Show local-only sources**, then select its bookmarks or reading list. These extra sources start unchecked; switching the option off also clears their selections. **Import selected sources** reads only the chosen collections. The receipt lists the profiles that actually contributed items; expand it for empty, failed and unsupported collections. Safari’s shared store is reported separately, not attributed to an individual user.

**Exact duplicates** groups copies by identical full URL, including query and fragment. Import does not mark any copy for removal. Compare the Folder column and choose **Keep this…** on a row (or Enter with the list focused) to preview keeping just that copy in its group. No checkbox is required. **Previous group / Next group** move focus without changing selections or marks. For many groups, open **Batch selection…** and pick one per group: first, random, shortest or longest bookmark-folder path, or a copy from a particular bookmark folder. Path length is measured in characters; ties and multiple copies in one folder use the first occurrence. A missing folder leaves the group unselected. **Invert selection** affects only the duplicate list. Choose **Keep only the picked copy…** to preview how many will be kept, removed or skipped. Groups with no pick, multiple picks, or another explicitly kept copy are left alone. Confirmed marks can be undone as one batch; only exporting a new HTML copy excludes entries.

```bash
cargo run --features gpui-ui --bin bomaklc -- \
  --input ./bookmarks-cleaned.html \
  --db ./bookmark-health.sqlite --source-review ./source-review.json
```

The GPUI review window runs independently of ChatGPT. `--db` and `--source-review` are optional; missing health evidence is untested, never dead.

In the browser picker, use **Select all**, **Select none**, **Bookmarks only** or **Reading lists only** as a starting point, then toggle individual boxes. A partially selected browser has a mixed checkbox; unsupported collections are never included. No preset starts an import.

In the bookmark list, click or press Space to toggle individual entries. Shift-click or Shift–Up/Down extends or shrinks a range; unrelated selections stay selected. Home/End move to the ends. **Select all** applies only to the displayed list (including in duplicate view). Command-A on macOS or Ctrl-A on other platforms selects all; add Shift to clear. Escape clears a list selection, or returns from the browser picker without importing. Selection alone does not mark anything for removal.

Select bookmarks to keep or remove and export a new HTML copy. The original HTML and browser profiles remain untouched.

**Mouse painting:** Press and drag from an unchecked bookmark to select the rows you cross, or start on a checked one to clear them. Going back over a row does not flip it again. In the browser picker, start from a name or icon to paint whole installations, or from a collection checkbox to paint only that column. No modifier key is required.



On macOS, **Check links** prepares a private, fresh input copy and database, then uses the existing launchd supervisor. The scan is independent of both this window and ChatGPT, with no overall deadline. The App bundle must include its `bsync` engine and Python 3 is required. Network settings offer a local HTTP proxy (default `http://127.0.0.1:6152`, configurable host/port) or explicit direct routing that does not inherit environment proxies, plus a 5–60 second request timeout. The chosen timeout, route and hashed DNS policy are snapshotted into each batch and revalidated before its worker starts. Applying new preferences never reconfigures an existing scan.

**Home → Open saved check…** lists up to 20 recent local checks. Opening a record does not contact any websites. Use **Retry check** to start a new batch with a failed check’s verified input copy and your current network settings. Unsaved review decisions are not part of the copy. Finished checks require a successful exit receipt and coverage of the planned sites and pages. A saved copy with no eligible web links is reported separately.

Read-only checks with `check --file` in content, slow or history mode use the same HTML reader as the review window, including multiline links, empty titles and character references. Operations that rebuild a bookmark tree still require a lossless import.

Direct checks offer automatic DNS evidence routing (AliDNS for Chinese domains, Cloudflare otherwise), Cloudflare-first or AliDNS-first, and an optional backup path on temporary primary failure. Cloudflare falls back to AliDNS and vice versa. These are encrypted DoH diagnostics for failed sites, not replacement DNS for HTTP requests or changes to system DNS. NXDOMAIN confirmation always keeps two distinct providers, even if error fallback is disabled. One temporary failure followed by one NXDOMAIN is not two-provider death confirmation. Old external policy JSON defaults to no temporary-error fallback; GUI defaults enable it for new batches only. Proxy mode does not run independent direct DNS probes; the UI makes the saved DNS choice inactive until direct mode is selected. Both schedules retain slow mode, curl confirmation and full target coverage. Choose extra-gentle to reduce concurrency from two to one.


Health results are historical evidence, not a live guarantee; results older than 24 hours are flagged. Manual removal of uncertain entries is your explicit choice, not automatic confirmation that they are dead. Source-coverage gaps remain visible even when all supplied URLs have been checked. The native toolkit supports desktop platforms, but platform acceptance must be tested separately; browser-source discovery is currently macOS-oriented.



## Safety boundaries

- The app does not write browser profile files or change cloud sync. The separate, explicitly enabled Brave / Chrome helper uses the browser’s bookmark API for user-confirmed originals only.
- No automatic destructive deletion from a single check.
- No password, cookie, history, download, or extension export.
- Quarantine is a review boundary; only a separately approved apply step may remove entries from a generated copy.
- Original browser/profile data is left in place for manual cleanup after review.

## Maintain the welcome and toolbar translations

The GPUI labels and translations are maintained in [the UI copy module](src/bomaklc_ui/copy.rs).

## License

MIT License © 2026 Browser Sync Team
