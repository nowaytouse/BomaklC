# Bookmark review

Home, Review and Settings are views of the same workspace. Home does not stop a link check or reset review marks. Its progress bar describes the named phase, not the entire job. Open a saved check by selecting the directory containing `input.html`. The same directory or an individual bookmark HTML can be passed to `bomaklc --input`; opening one never starts a network check.

Use **Choose sources** to combine selected browser profiles and multiple local bookmark files. **Combine local files** skips browser discovery entirely. Settings contains the opt-in removal of recursively empty folders on export. Empty folders stay by default. Exact duplicate occurrences are preserved unless marked for removal.

Removing original bookmarks is separate from exporting. Only an unmixed, bound Google Chrome helper export can produce a cleanup plan. The helper verifies the new export, previews exact marked occurrences and requires a separate recovery HTML before deletion. See the [helper instructions and sync limits](../browser-helper/README.md).

Review an exported bookmark HTML file or import supported browser stores into a private temporary copy. The input is never the output. Exact duplicate occurrences can be removed and restored independently; links with uncertain or missing health evidence stay in the export unless a person chooses otherwise.

The health database and scan reports are optional. Results belong to a specific full URL, check scope, configuration and rule version. Reusing an eligible success preserves the original visit time; a site root is not evidence for a particular article. Saved decisions are not network observations. See [health accuracy](health-accuracy.md) for the evidence requirements.

Use a synthetic HTML fixture for UI acceptance. Verify selection, Undo, keyboard navigation, the retained list after re-import, and that saving twice does not overwrite the first file. Never use personal bookmarks, production reports or private machine paths as public examples.
