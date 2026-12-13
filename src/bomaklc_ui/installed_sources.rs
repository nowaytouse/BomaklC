//! The GUI imports from installed apps, unlike the CLI inventory of recoverable stores.
use std::collections::BTreeSet;
#[cfg(any(target_os = "macos", test))]
use std::path::{Component, Path, PathBuf};

use crate::data_types::models::{BrowserInstallation, BrowserKind};
use crate::sync::collector::BookmarkCollector as Collector;
#[cfg(target_os = "macos")]
use anyhow::Context;
use anyhow::Result;

pub(super) enum Profiles {
    Named(Vec<String>),
    SharedSafari,
    Unavailable,
}
pub(super) fn profiles(source: &BrowserInstallation) -> Profiles {
    if source.kind == BrowserKind::Safari {
        return Profiles::SharedSafari;
    }
    match Collector::discover_reading_list_profiles(source) {
        Ok(profiles) => Profiles::Named(
            profiles
                .iter()
                .map(|p| native_profile(&p.name, &p.id))
                .collect(),
        ),
        Err(_) => Profiles::Unavailable,
    }
}
fn native_profile(name: &str, id: &str) -> String {
    if name == id {
        id.to_owned()
    } else {
        format!("{name} ({id})")
    }
}

impl super::Workspace {
    pub(super) fn toggle_local_sources(&mut self, cx: &mut gpui::Context<'_, Self>) {
        use gpui::prelude::*;
        let Some(rows) = self.browser_picker.as_mut() else {
            return;
        };
        if self.picker_scope.local_visible {
            self.picker_scope
                .hide_local(rows, &mut self.browser_picker_issues);
            self.browser_picker_focus.truncate(rows.len() * 3);
            self.drag = None;
            cx.notify();
            return;
        }
        self.browser_picker_issues
            .truncate(self.picker_scope.base_issues);
        let installed: Vec<_> = rows.iter().map(|r| r.0.clone()).collect();
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this,cx| {
            let result = cx.background_spawn(async move {
                recoverable(&installed).map(|(extra,issues)| {
                    let names = extra.iter().map(profiles).collect::<Vec<_>>();
                    (extra,issues,names)
                })
            }).await;
            let _ = this.update(cx,|this,cx|{
                this.busy=false;
                let Some(rows)=this.browser_picker.as_mut() else {cx.notify();return};
                match result {
                    Ok((extra,issues,names))=>{
                        this.browser_picker_issues.extend(issues);
                        this.browser_picker_focus.extend((0..extra.len()*3).map(|_|cx.focus_handle().tab_stop(true)));
                        this.picker_scope.profiles.extend(names);
                        rows.extend(extra.into_iter().map(|s|(s,false,false)));
                        this.picker_scope.local_visible=true;
                    }
                    Err(e)=>this.browser_picker_issues.push(serde_json::json!({"source_type":"browser_discovery","status":"failed","error":format!("{e:#}")})),
                }
                cx.notify();
            });
        }).detach();
    }
}

pub(super) fn recoverable(installed: &[BrowserInstallation]) -> Result<Inventory> {
    let (stores, issues) = Collector::discover_installations_with_report()?;
    Ok(recoverable_from(installed, stores, issues))
}

fn recoverable_from(
    installed: &[BrowserInstallation],
    stores: Vec<BrowserInstallation>,
    mut issues: Vec<serde_json::Value>,
) -> Inventory {
    let present: BTreeSet<_> = installed
        .iter()
        .map(|s| Collector::installation_identity(&s.root_path))
        .collect();
    let mut rows = Vec::new();
    for store in stores {
        if present.contains(&Collector::installation_identity(&store.root_path)) {
            continue;
        }
        // A leftover directory or profiles.ini is not evidence of an importable collection.
        match Collector::discover_reading_list_profiles(&store) {
            Ok(p)
                if !p.is_empty()
                    && (store.kind != BrowserKind::Safari || store.root_path.is_file()) =>
            {
                rows.push(store)
            }
            Ok(_) => (),
            Err(e) => issues.push(Collector::discovery_issue(
                &store.root_path,
                Some(&store.name),
                &e,
            )),
        }
    }
    (rows, issues)
}

type Inventory = (Vec<BrowserInstallation>, Vec<serde_json::Value>);

#[derive(Default)]
pub(super) struct PickerScope {
    pub installed: usize,
    pub base_issues: usize,
    pub local_visible: bool,
    pub profiles: Vec<Profiles>,
}

impl PickerScope {
    pub fn hide_local(
        &mut self,
        rows: &mut Vec<super::source_selection::Row>,
        issues: &mut Vec<serde_json::Value>,
    ) {
        self.local_visible = false;
        rows.truncate(self.installed);
        self.profiles.truncate(self.installed);
        issues.truncate(self.base_issues);
    }
}

pub(super) fn discover() -> Result<Inventory> {
    #[cfg(not(target_os = "macos"))]
    anyhow::bail!("Installed-browser discovery is currently available on macOS. Open an exported HTML file instead.");
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::{NSString, NSURL};
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .context("Home directory unavailable")?;
        // Launch Services lookup only: no URL is opened, and no browser is launched.
        let url = NSURL::URLWithString(&NSString::from_str("https://example.invalid/"))
            .context("Invalid lookup URL")?;
        let mut apps: BTreeSet<_> = NSWorkspace::sharedWorkspace()
            .URLsForApplicationsToOpenURL(&url)
            .iter()
            .filter_map(|u| u.to_file_path())
            .collect();
        let mut issues = Vec::new();
        for dir in [
            PathBuf::from("/Applications"),
            PathBuf::from("/System/Applications"),
            home.join("Applications"),
        ] {
            match std::fs::read_dir(&dir) {
                Ok(entries) => {
                    for e in entries {
                        match e {
                            Ok(e) => {
                                if e.path().extension().is_some_and(|x| x == "app") {
                                    apps.insert(e.path());
                                }
                            }
                            Err(err) => {
                                issues.push(Collector::discovery_issue(&dir, None, &err.into()))
                            }
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => issues.push(Collector::discovery_issue(&dir, None, &e.into())),
            }
        }
        Ok(from_apps(&home, apps, issues))
    }
}

// Match bundle IDs, not app filenames: a renamed app still works and release channels remain distinct.
#[cfg(any(target_os = "macos", test))]
fn catalog_name(id: &str) -> Option<&'static str> {
    Some(match id.to_ascii_lowercase().as_str() {
        "com.apple.safari" => "Safari",
        "com.apple.safaritechnologypreview" => "Safari Technology Preview",
        "com.google.chrome" => "Google Chrome",
        "com.google.chrome.beta" => "Google Chrome Beta",
        "com.google.chrome.dev" => "Google Chrome Dev",
        "com.google.chrome.canary" => "Google Chrome Canary",
        "com.brave.browser" => "Brave",
        "com.brave.browser.beta" => "Brave Beta",
        "com.brave.browser.nightly" => "Brave Nightly",
        "com.microsoft.edgemac" => "Microsoft Edge",
        "com.microsoft.edgemac.beta" => "Microsoft Edge Beta",
        "com.microsoft.edgemac.dev" => "Microsoft Edge Dev",
        "com.microsoft.edgemac.canary" => "Microsoft Edge Canary",
        "org.chromium.chromium" => "Chromium",
        "company.thebrowser.browser" => "Arc",
        "com.vivaldi.vivaldi" => "Vivaldi",
        "org.mozilla.firefox" => "Firefox",
        "org.mozilla.nightly" => "Firefox Nightly",
        "net.waterfox.waterfox" | "org.waterfoxproject.waterfox" => "Waterfox",
        "io.gitlab.librewolf-community" => "LibreWolf",
        "one.ablaze.floorp" | "org.mozilla.floorp" => "Floorp",
        "app.zen-browser.zen" => "Zen Browser",
        _ => return None,
    })
}

#[cfg(any(target_os = "macos", test))]
fn plain_name(name: &str) -> bool {
    matches!(Path::new(name).components().next(), Some(Component::Normal(part)) if part == name)
}

#[cfg(any(target_os = "macos", test))]
fn from_apps(
    home: &Path,
    apps: BTreeSet<PathBuf>,
    mut issues: Vec<serde_json::Value>,
) -> Inventory {
    let known = Collector::known_installations(home);
    let support = home.join("Library/Application Support");
    let mut installed = Vec::new();
    for app in apps {
        if app.extension().is_none_or(|x| x != "app")
            || app
                .components()
                .any(|c| c.as_os_str() == ".Trash" || c.as_os_str() == ".Trashes")
        {
            continue;
        }
        let Ok(info) = plist::Value::from_file(app.join("Contents/Info.plist")) else {
            continue;
        };
        let Some(info) = info.as_dictionary() else {
            continue;
        };
        let field = |k| info.get(k).and_then(plist::Value::as_string);
        let Some(id) = field("CFBundleIdentifier").filter(|id| !id.is_empty()) else {
            continue;
        };
        let Some(exe) = field("CFBundleExecutable").filter(|s| plain_name(s)) else {
            continue;
        };
        if field("CFBundlePackageType") != Some("APPL") {
            continue;
        }
        let Ok(meta) = app.join("Contents/MacOS").join(exe).metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o111 == 0 {
                continue;
            }
        }
        if let Some(name) = catalog_name(id) {
            if let Some(source) = known.iter().find(|s| s.name == name) {
                match source.root_path.metadata() {
                    Ok(m)
                        if if source.kind == BrowserKind::Safari {
                            m.is_file()
                        } else {
                            m.is_dir()
                        } =>
                    {
                        installed.push(source.clone())
                    }
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => issues.push(
                        Collector::discovery_issue(&source.root_path, Some(name), &e.into()),
                    ),
                    _ => (),
                }
            }
            continue;
        }
        let schemes: BTreeSet<_> = info
            .get("CFBundleURLTypes")
            .and_then(plist::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(plist::Value::as_dictionary)
            .filter_map(|d| d.get("CFBundleURLSchemes")?.as_array())
            .flatten()
            .filter_map(plist::Value::as_string)
            .map(str::to_ascii_lowercase)
            .collect();
        if !schemes.contains("http") || !schemes.contains("https") {
            continue;
        }
        let mut roots = BTreeSet::new();
        for name in [
            field("CFBundleName"),
            field("CFBundleDisplayName"),
            app.file_stem().and_then(|s| s.to_str()),
        ]
        .into_iter()
        .flatten()
        .filter(|s| plain_name(s))
        {
            roots.insert(support.join(name));
        }
        if let Some(relative) = field("CrProductDirName").filter(|s| {
            !s.is_empty()
                && Path::new(s)
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))
        }) {
            roots.insert(support.join(relative));
        }
        for base in roots {
            for root in [base.clone(), base.join("User Data")] {
                if known.iter().any(|s| s.root_path == root) {
                    continue;
                }
                match root.metadata() {
                    Ok(m) if m.is_dir() => match Collector::browser_at_root(&root) {
                        Ok(Some(mut source)) => {
                            source.name = field("CFBundleDisplayName")
                                .or(field("CFBundleName"))
                                .unwrap_or(exe)
                                .to_owned();
                            installed.push(source);
                            break;
                        }
                        Ok(None) => (),
                        Err(e) => issues.push(Collector::discovery_issue(&root, Some(exe), &e)),
                    },
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        issues.push(Collector::discovery_issue(&root, Some(exe), &e.into()))
                    }
                    _ => (),
                }
            }
        }
    }
    Collector::deduplicate_installations(&mut installed);
    installed.sort_by(|a, b| a.name.cmp(&b.name).then(a.root_path.cmp(&b.root_path)));
    (installed, issues)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bomaklc_ui::source_selection, native_sources, sync::cancellation::Cancellation};
    use std::fs;

    #[test]
    fn local_only_safari_reading_list_imports_without_application_support() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("Library/Safari");
        fs::create_dir_all(&folder)?;
        fs::write(folder.join("Bookmarks.plist"),br#"<?xml version="1.0"?><plist version="1.0"><dict><key>Children</key><array><dict><key>Title</key><string>com.apple.ReadingList</string><key>Children</key><array><dict><key>ReadingList</key><dict/><key>URLString</key><string>https://read.invalid/story</string></dict></array></dict></array></dict></plist>"#)?;
        let (installed, _) = from_apps(dir.path(), BTreeSet::new(), vec![]);
        assert!(installed.is_empty());
        let (stores, issues) =
            Collector::discover_installations_from_home(Some(dir.path().into()))?;
        let (local, issues) = recoverable_from(&installed, stores, issues);
        assert!(!issues.is_empty());
        assert_eq!(local.len(), 1);
        assert!(matches!(profiles(&local[0]), Profiles::SharedSafari));
        let imported =
            native_sources::collect_selected_browser_copy(vec![], local, &Cancellation::default())?;
        assert_eq!(imported.document.items.len(), 1);
        assert_eq!(imported.document.items[0].url, "https://read.invalid/story");
        assert!(imported
            .sources
            .iter()
            .all(|r| r.collection == "reading_list"));
        assert!(native_sources::imported_profiles(&imported.sources).is_empty());
        Ok(())
    }

    #[test]
    fn orphan_is_opt_in_and_hidden_choices_cannot_import() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let mut apps = BTreeSet::new();
        for (app, id, executable) in [
            ("Renamed", "com.google.Chrome", true),
            ("Stale", "com.google.Chrome.beta", false),
        ] {
            let path = home.join(format!("{app}.app"));
            fs::create_dir_all(path.join("Contents/MacOS"))?;
            fs::write(
                path.join("Contents/Info.plist"),
                format!(
                    r#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundlePackageType</key><string>APPL</string><key>CFBundleIdentifier</key><string>{id}</string><key>CFBundleExecutable</key><string>Browser</string></dict></plist>"#
                ),
            )?;
            if executable {
                let exe = path.join("Contents/MacOS/Browser");
                fs::write(&exe, "synthetic fixture, never launched")?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(exe, fs::Permissions::from_mode(0o700))?;
                }
            }
            apps.insert(path);
        }
        let support = home.join("Library/Application Support/Google");
        for (browser, profile) in [
            ("Chrome", "Default"),
            ("Chrome", "Profile 1"),
            ("Chrome Beta", "Default"),
        ] {
            let root = support.join(browser).join(profile);
            fs::create_dir_all(&root)?;
            fs::write(
                root.join("Bookmarks"),
                format!(
                    r#"{{"roots":{{"bookmark_bar":{{"type":"folder","name":"Bar","children":[{{"type":"url","name":"{browser}","url":"https://test.invalid/{profile}"}}]}}}}}}"#
                ),
            )?;
        }
        fs::create_dir_all(support.join("Chrome Dev/Default"))?;
        fs::write(
            support.join("Chrome/Local State"),
            r#"{"profile":{"info_cache":{"Default":{"name":"Personal"},"Profile 1":{"name":"Work"}}}}"#,
        )?;
        let (installed, issues) = from_apps(home, apps, vec![]);
        assert!(issues.is_empty());
        assert_eq!(
            installed
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            ["Google Chrome"]
        );
        assert!(
            matches!(profiles(&installed[0]),Profiles::Named(names) if names == ["Personal (Default)", "Work (Profile 1)"])
        );
        let (stores, issues) = Collector::discover_installations_from_home(Some(home.to_owned()))?;
        let (local, issues) = recoverable_from(&installed, stores, issues);
        assert!(issues.is_empty());
        assert_eq!(
            local.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["Google Chrome Beta"]
        );
        let cancel = Cancellation::default();
        let imported =
            native_sources::collect_selected_browser_copy(local.clone(), vec![], &cancel)?;
        assert_eq!(imported.document.items.len(), 1);
        assert_eq!(
            native_sources::imported_profiles(&imported.sources),
            ["Google Chrome Beta · Default"]
        );
        let mut scope = PickerScope {
            installed: installed.len(),
            local_visible: true,
            ..Default::default()
        };
        let mut rows: Vec<_> = installed
            .into_iter()
            .chain(local)
            .map(|s| (s, false, false))
            .collect();
        source_selection::apply(&mut rows, source_selection::Bulk::All);
        scope.hide_local(&mut rows, &mut Vec::new());
        assert!(!scope.local_visible);
        assert_eq!(rows.len(), 1);
        let imported = native_sources::collect_selected_browser_copy(
            rows.into_iter().filter(|r| r.1).map(|r| r.0).collect(),
            vec![],
            &cancel,
        )?;
        assert_eq!(imported.document.items.len(), 2);
        assert_eq!(
            native_sources::imported_profiles(&imported.sources),
            [
                "Google Chrome · Personal (Default)",
                "Google Chrome · Work (Profile 1)"
            ]
        );
        Ok(())
    }
}
