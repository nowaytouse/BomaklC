# BomaklC original-bookmark helper

For normal Brave or Google Chrome profiles on Chromium 134 or later. In the macOS app choose **迁移与原件清理 → 安装扩展**. In the intended browser profile enable the browser's extension developer mode and load the unpacked folder **from the current app bundle**. Reload it after updating and accept the native messaging permission. If the existing extension came from the project's adjacent `browser-helper` directory, reload it there instead. BomaklC checks that its seven runtime files are identical to the bundled extension before accepting that location. Do not load both copies, or uninstall a copy with pending undo data.

1. Import the source browser directly or use **我已导出，找回审阅…** with the previous export and report. Re-select the original sources. Only matching profile snapshots can be used. Identical copies of a profile cannot be distinguished by their bookmark data alone. Check the active profile yourself.
2. Save a backup outside synced folders. Confirm the import in the destination yourself. In **迁移与原件清理**, choose **连接浏览器** and allow the temporary local connection. No bookmarks are removed by these steps.
3. Open the bundled extension in the source profile and choose **连接并核对**. Grant the optional extension-management permission to check for competing tools. Any change to the source identity, creation dates, folder order, selection or backup may block the request. Stop if any sync status is unknown.
4. Confirm the scope, sync state and count, then authorize. Leave the tab open and confirm in the app within two minutes. A missing result means inspect the browser; do not retry. Never share the report, recovery backup or export.

The app registers a [Native Messaging](https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging) host only for the bundled extension and its verified project location, during the requested session. On macOS [Brave uses Chrome’s shared host location](https://github.com/brave/brave-core/blob/master/app/brave_main_delegate.cc). No HTTP port, content script or online service is used. A private Unix socket exchanges bounded messages with a browser-launched relay. A matching profile digest is required before sending opaque occurrence fingerprints. The merged HTML and unrelated profiles stay in the app. If Safari removed the HTML after a verified backup, the open app can replay the exact exported bytes in memory without recreating a private file. A changed file is not ignored.

Use **恢复书签** to restore the last acknowledged batch with its recovery HTML. Restored entries receive new IDs and may have different positions and timestamps. The helper checks the original folders and identical siblings before restoration, and blocks replay.

If a batch was interrupted, the issuing profile was lost or the original folders changed, use the browser’s bookmark HTML import instead. Inspect the browser first: some candidates may still exist. The backup remains usable without the helper. There is no automatic retry or sync settings change.

Chrome's [per-node syncing property](https://developer.chrome.com/docs/extensions/reference/api/bookmarks#property-BookmarkTreeNode-syncing) concerns its built-in account only. External/native tools cannot be fully detected. **Do not proceed** if you cannot confirm that no other tool syncs these items. The browser API has no atomic compare-and-remove operation: refrain from editing bookmarks or sync settings during confirmation.

### Developer mode: manual fallback

For old helper handoffs or if the local connection is unavailable, disconnect before authorizing, enable Developer mode in the app’s settings, then expand **开发者模式 · 手动连接** in the extension. This is separate from the browser’s unpacked-extension switch. If needed use **保存书签给 App** and import that file by itself. For a deleted HTML export, use **重建导出 HTML** in the still-open app. Only byte-identical recreation without overwriting is allowed.

When prompted, reselect the downloaded bound HTML to verify it before import. After export, **用文件连接** opens a single-file picker if the directory picker is unavailable. The **.review-audit.json** file beside the export is a report, not authorization. In the app, preview the removal scope and click **Reveal plan**. Select only **plan.json** in the recovery folder, then choose the reviewed HTML in the next step. Leave **Recovery.html** in place. The extension compares the live bookmarks with the plan’s recovery digest; the app checks the backup on disk before issuing confirmation. For older plans without a digest, preview the scope again in the updated app to generate a new plan. Do not use the legacy plan button.

After browser approval, use **Import approval** in the app to open the latest downloaded **ready.json**. Review and confirm there, then select **confirm.json** from that recovery folder in the extension within the two-minute window. This last selection starts removal after validation. Import the downloaded **done.json** via **Import receipt**. If the completion receipt is missing, inspect the source browser; do not repeat removal. Keep all files private and outside synced folders.

### Troubleshooting

Open **诊断日志** before refreshing the tab. The last 80 events can be saved locally or cleared. Events include UTC time, operation codes, byte counts and limits, not names, paths, URLs, IDs, hashes or exception text. The helper accepts plans up to 128 MiB and HTML up to 256 MiB. Authorization markers remain limited to 2 KiB. Select the generated plan, not a browser's raw bookmark data. Never truncate a file to fit.

Large binding and restore maps use extension-private IndexedDB with an active reference in local extension storage. Existing inline mappings remain readable. The page log is independent of these records; clearing it does not invalidate a binding or undo.

To discard the local binding after review, uninstall the helper from the profile; no existing bookmarks will be changed by uninstalling it.
