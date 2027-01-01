//! Local post-export ledger. This module never opens or modifies a browser store.
//! Only a completed export supplies checklist rows. Link assessments live
//! separately from that checklist and from the automatic health database.
use super::{PreferencesStore, ReviewDocument};
use crate::health::review::ReviewAudit;
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Seek, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const NAME: &str = "BomaklC-history.sqlite";
const SCHEMA: &str = "
PRAGMA application_id=1112361804;
PRAGMA user_version=1;
CREATE TABLE owner (token TEXT PRIMARY KEY);
CREATE TABLE batches (id TEXT PRIMARY KEY, label TEXT NOT NULL, created TEXT NOT NULL,
 input_hash TEXT NOT NULL, output_hash TEXT NOT NULL, retained INTEGER NOT NULL, excluded INTEGER NOT NULL);
CREATE TABLE items (batch TEXT NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
 position INTEGER NOT NULL, browser TEXT NOT NULL, profile TEXT NOT NULL, kind TEXT NOT NULL,
 folder TEXT NOT NULL, title TEXT NOT NULL, url TEXT NOT NULL,
 excluded INTEGER NOT NULL, done INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (batch,position)) WITHOUT ROWID;
CREATE TABLE events (id INTEGER PRIMARY KEY, entry TEXT NOT NULL);
";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct Location {
    pub path: PathBuf,
    token: String,
}
#[derive(Clone)]
pub(super) struct Store {
    root: PathBuf,
}

#[derive(Clone, Debug)]
pub(super) struct Batch {
    pub id: String,
    pub label: String,
    pub created: String,
    pub retained: usize,
    pub excluded: usize,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Source {
    pub browser: String,
    pub profile: String,
    pub kind: String,
}
#[derive(Debug)]
pub(super) struct Entry {
    pub id: usize,
    pub source: Source,
    pub folder: String,
    pub title: String,
    pub url: String,
    pub excluded: bool,
    pub done: bool,
}
impl Store {
    #[cfg(test)]
    pub(super) fn for_test(root: &Path) -> Self {
        Self {
            root: root.join("history"),
        }
    }

    pub fn local() -> Result<Self> {
        Ok(Self {
            root: PreferencesStore::local()?
                .path()
                .parent()
                .context("No local directory")?
                .to_owned(),
        })
    }
    fn pointer(&self) -> PathBuf {
        self.root.join("history-location.json")
    }
    fn lease(&self) -> Result<File> {
        let mut dirs = fs::DirBuilder::new();
        dirs.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dirs.mode(0o700);
        }
        dirs.create(&self.root)?;
        ensure!(
            self.root.symlink_metadata()?.is_dir(),
            "Unexpected data directory"
        );
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(self.root.join(".history.lock"))?;
        file.try_lock().context("History is busy")?;
        Ok(file)
    }
    pub fn location(&self) -> Result<Option<Location>> {
        let path = self.pointer();
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
            Ok(meta) => {
                ensure!(meta.is_file() && meta.len() < 65536, "Invalid location");
                let loc: Location = serde_json::from_slice(&fs::read(path)?)?;
                ensure!(
                    loc.path.is_absolute()
                        && loc.path.file_name() == Some(NAME.as_ref())
                        && uuid::Uuid::parse_str(&loc.token).is_ok(),
                    "Invalid location"
                );
                Ok(Some(loc))
            }
        }
    }
    fn point_to(&self, location: &Location) -> Result<()> {
        let mut file = NamedTempFile::new_in(&self.root)?;
        file.write_all(&serde_json::to_vec(location)?)?;
        file.as_file().sync_all()?;
        file.persist(self.pointer())?;
        Ok(())
    }
    fn open(path: &Path) -> Result<Connection> {
        ensure!(
            path.symlink_metadata()?.is_file(),
            "History must be a regular file"
        );
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(std::time::Duration::from_millis(350))?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;",
        )?;
        Ok(db)
    }
    fn owned(loc: &Location) -> Result<Connection> {
        let db = Self::open(&loc.path)?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let app: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        ensure!(
            app == 1112361804 && version == 1,
            "Not a supported history database"
        );
        let token: String = db.query_row("SELECT token FROM owner", [], |r| r.get(0))?;
        ensure!(token == loc.token, "Database replaced");
        Ok(db)
    }
    fn initialize(&self) -> Result<Location> {
        // /var on macOS is a system alias. Resolve the existing parent, never
        // the database itself: SQLite must still reject a replaced link.
        let root = self.root.canonicalize()?;
        let loc = Location {
            path: root.join(NAME),
            token: uuid::Uuid::new_v4().to_string(),
        };
        let file = NamedTempFile::new_in(root)?;
        let db = Self::open(file.path())?;
        db.execute_batch(SCHEMA)?;
        db.execute("INSERT INTO owner VALUES (?)", [&loc.token])?;
        drop(db);
        file.as_file().sync_all()?;
        let created = file.persist_noclobber(&loc.path)?;
        if let Err(e) = self.point_to(&loc) {
            remove_owned(&loc.path, &created)?;
            return Err(e);
        }
        Ok(loc)
    }
    fn write<T>(&self, create: bool, op: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let _lease = self.lease()?;
        let loc = match self.location()? {
            Some(v) => v,
            None if create => self.initialize()?,
            None => anyhow::bail!("History missing"),
        };
        let mut db = Self::owned(&loc)?;
        let tx = db.transaction()?;
        let value = op(&tx)?;
        tx.commit()?;
        Ok(value)
    }
    pub fn record(&self, doc: &ReviewDocument, audit: &ReviewAudit) -> Result<String> {
        ensure!(
            doc.input_hash == audit.input_hash
                && doc.items.len() == audit.source_count
                && audit.source_count.checked_sub(audit.removed_count)
                    == Some(audit.retained_count),
            "Export changed"
        );
        let id = uuid::Uuid::new_v4().to_string();
        let label = audit
            .output_path
            .file_name()
            .context("Missing export name")?
            .to_string_lossy();
        let created = audit
            .generated_at
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        self.write(true, |db| {
            db.execute(
                "INSERT INTO batches(id, label, created, input_hash, output_hash, retained, excluded)
                 VALUES(?,?,?,?,?,?,?)",
                params![id, label, created, audit.input_hash, audit.output_hash,
                    i64::try_from(audit.retained_count)?, i64::try_from(audit.removed_count)?],
            )?;
            let mut stmt = db.prepare(
                "INSERT INTO items(batch, position, browser, profile, kind, folder, title, url, excluded)
                 VALUES(?,?,?,?,?,?,?,?,?)",
            )?;
            let mut excluded = audit.removed_items.iter().peekable();
            let mut ranges = doc.origins.iter().peekable();
            for (i, item) in doc.items.iter().enumerate() {
                ensure!(i == item.id, "Bad item index");
                while ranges.peek().is_some_and(|s| s.start + s.len <= i) {
                    ranges.next();
                }
                let (browser, profile, kind) = ranges.peek()
                    .filter(|s| s.start <= i)
                    .map(|s| (s.browser.as_str(), s.profile.as_str(), s.kind))
                    .unwrap_or(("", "", "unknown"));
                // Drop the synthetic profile wrapper, never a real folder.
                let folders = if kind == "bookmarks" {
                    item.path.get(1..).unwrap_or_default()
                } else {
                    &item.path
                };
                let folder = folders.join("  ›  ");
                let omit = excluded.next_if(|row| row.id == i).is_some();
                stmt.execute(params![id, i64::try_from(i)?, browser, profile, kind, folder,
                    item.title, item.url, omit])?;
            }
            ensure!(
                excluded.next().is_none() && audit.removed_items.len() == audit.removed_count,
                "Invalid exclusions"
            );
            Ok(())
        })?;
        Ok(id)
    }
    pub fn batches(&self) -> Result<Vec<Batch>> {
        let Some(loc) = self.location()? else {
            return Ok(Vec::new());
        };
        let db = Self::owned(&loc)?;
        let mut s = db.prepare(
            "SELECT id,label,created,retained,excluded FROM batches ORDER BY rowid DESC",
        )?;
        let rows = s.query_map([], |r| {
            Ok(Batch {
                id: r.get(0)?,
                label: r.get(1)?,
                created: r.get(2)?,
                retained: r.get::<_, u32>(3)? as usize,
                excluded: r.get::<_, u32>(4)? as usize,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn entries(&self, b: &Batch) -> Result<Vec<Entry>> {
        let db = Self::owned(&self.location()?.context("History unavailable")?)?;
        let mut s=db.prepare("SELECT position,browser,profile,kind,folder,title,url,excluded,done FROM items WHERE batch=? ORDER BY position")?;
        let rows = s.query_map([&b.id], |r| {
            Ok(Entry {
                id: r.get::<_, u32>(0)? as usize,
                source: Source {
                    browser: r.get(1)?,
                    profile: r.get(2)?,
                    kind: r.get(3)?,
                },
                folder: r.get(4)?,
                title: r.get(5)?,
                url: r.get(6)?,
                excluded: r.get(7)?,
                done: r.get(8)?,
            })
        })?;
        let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(
            b.retained.checked_add(b.excluded) == Some(rows.len())
                && rows.iter().filter(|r| r.excluded).count() == b.excluded,
            "Incomplete checklist"
        );
        Ok(rows)
    }
    // The positions are occurrences, not URLs. Refuse the entire change if
    // any row is stale, including when undoing the most recent batch.
    pub fn mark(&self, b: &str, ids: &[usize], excluded: bool, done: bool) -> Result<()> {
        self.write(false, |db| {
            let mut statement = db.prepare(
                "UPDATE items SET done=? WHERE batch=? AND position=? AND excluded=? AND done=?",
            )?;
            for &id in ids {
                ensure!(
                    statement.execute(params![done, b, i64::try_from(id)?, excluded, !done])? == 1,
                    "Checklist changed"
                );
            }
            Ok(())
        })
    }
    pub fn forget(&self, b: &str) -> Result<()> {
        self.write(false, |db| {
            ensure!(
                db.execute("DELETE FROM batches WHERE id=?", [b])? == 1,
                "Unknown batch"
            );
            Ok(())
        })
    }
    pub fn events(&self) -> Result<std::collections::VecDeque<String>> {
        let Some(loc) = self.location()? else {
            return Ok(Default::default());
        };
        let db = Self::owned(&loc)?;
        let mut s = db.prepare(
            "SELECT entry FROM (SELECT id,entry FROM events ORDER BY id DESC LIMIT 80) ORDER BY id",
        )?;
        let rows = s.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn log(&self, event: &str) -> Result<()> {
        self.write(true, |db| {
            db.execute("INSERT INTO events(entry) VALUES(?)", [event])?;
            db.execute(
                "DELETE FROM events WHERE id NOT IN (SELECT id FROM events ORDER BY id DESC LIMIT 80)",
                [],
            )?;
            Ok(())
        })
    }
    pub fn clear_log(&self) -> Result<()> {
        if self.location()?.is_some() {
            self.write(false, |db| {
                db.execute("DELETE FROM events", [])?;
                Ok(())
            })?;
        }
        Ok(())
    }

    pub fn link_notes(&self, input: &str) -> Result<super::link_review::Notes> {
        let Some(loc) = self.location()? else {
            return Ok(Default::default());
        };
        let db = Self::owned(&loc)?;
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='link_notes')",
            [],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(Default::default());
        }
        let mut query = db.prepare("SELECT position,note FROM link_notes WHERE input_hash=?")?;
        let mut rows = query.query([input])?;
        let mut notes = super::link_review::Notes::new();
        while let Some(row) = rows.next()? {
            notes.insert(
                usize::try_from(row.get::<_, i64>(0)?)?,
                serde_json::from_str(row.get_ref(1)?.as_str()?)?,
            );
        }
        Ok(notes)
    }

    // The input digest plus occurrence distinguishes even two identical URLs.
    // No title, folder, URL or response is copied to the manual record.
    pub fn save_link_notes(
        &self,
        input: &str,
        changes: &[(usize, Option<super::link_review::Note>)],
    ) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        self.write(true,|db|{
            db.execute_batch("CREATE TABLE IF NOT EXISTS link_notes (
                input_hash TEXT NOT NULL, position INTEGER NOT NULL, note TEXT NOT NULL,
                PRIMARY KEY (input_hash,position)) WITHOUT ROWID;")?;
            let mut save=db.prepare("INSERT INTO link_notes VALUES (?1,?2,?3) ON CONFLICT(input_hash,position) DO UPDATE SET note=excluded.note")?;
            for (id,note) in changes {
                let id=i64::try_from(*id)?;
                if let Some(note)=note {
                    save.execute(params![input,id,serde_json::to_string(note)?])?;
                } else {
                    db.execute("DELETE FROM link_notes WHERE input_hash=? AND position=?",params![input,id])?;
                }
            }
            Ok(())
        })
    }
    /// Only the app-owned, self-contained database can move or be deleted.
    /// Hold the writer lease across copy, verification and pointer publication.
    pub fn relocate(&self, expected: &Location, destination: Option<&Path>) -> Result<()> {
        let _lease = self.lease()?;
        ensure!(
            self.location()?.as_ref() == Some(expected),
            "Location changed"
        );
        let old = &expected.path;
        let original = File::open(old)?;
        let db = Self::owned(expected)?;
        let journal: String = db.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
        ensure!(journal == "delete", "Expected self-contained database");
        db.execute_batch("BEGIN EXCLUSIVE")?;
        ensure!(same(old, &original)?, "Database replaced");
        if let Some(dir) = destination {
            let dir = dir.canonicalize()?;
            let path = dir.join(NAME);
            ensure!(dir.is_dir() && path != *old, "Select another folder");
            for suffix in ["", "-wal", "-shm", "-journal"] {
                ensure!(
                    matches!(dir.join(format!("{NAME}{suffix}")).symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
                    "Destination in use"
                );
            }
            let mut tmp = NamedTempFile::new_in(&dir)?;
            let mut reader = &original;
            let n = std::io::copy(&mut reader, &mut tmp)?;
            tmp.as_file().sync_all()?;
            // Reuse the open descriptors: closing a second handle to the
            // original could release SQLite's process-wide POSIX locks.
            ensure!(
                n == original.metadata()?.len() && checksum(&original)? == checksum(tmp.as_file())?,
                "Incomplete copy"
            );
            let probe = Self::owned(&Location {
                path: tmp.path().into(),
                token: expected.token.clone(),
            })?;
            let check: String = probe.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
            ensure!(check == "ok", "Validation failed");
            drop(probe);
            let created = tmp.persist_noclobber(&path)?;
            let next = Location {
                path,
                token: expected.token.clone(),
            };
            ensure!(same(&next.path, &created)?, "Destination changed");
            if let Err(e) = self.point_to(&next) {
                remove_owned(&next.path, &created)?;
                return Err(e);
            }
            ensure!(
                same(&next.path, &created)? && self.location()?.as_ref() == Some(&next),
                "Destination changed"
            );
        }
        drop(db);
        remove_owned(old, &original)?;
        if destination.is_none() {
            ensure!(
                self.location()?.as_ref() == Some(expected),
                "Location changed"
            );
            fs::remove_file(self.pointer())?;
        }
        Ok(())
    }
}

fn checksum(mut file: &File) -> Result<blake3::Hash> {
    file.rewind()?;
    let mut hash = blake3::Hasher::new();
    std::io::copy(&mut file, &mut hash)?;
    Ok(hash.finalize())
}
fn same(path: &Path, file: &File) -> Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let a = path.symlink_metadata()?;
        let b = file.metadata()?;
        Ok(a.is_file() && a.nlink() == 1 && a.dev() == b.dev() && a.ino() == b.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = (path, file);
        Ok(false)
    }
}
fn remove_owned(path: &Path, file: &File) -> Result<()> {
    ensure!(same(path, file)?, "Cannot verify file identity");
    fs::remove_file(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{health::review::Decision, native_sources::Span};
    #[test]
    fn browser_import_to_reopened_checklist_preserves_each_occurrence() -> Result<()> {
        use crate::data_types::models::{BrowserInstallation, BrowserKind};
        use crate::native_sources::collect_selected_browser_copy;
        let temp = tempfile::tempdir()?;
        let history = Store {
            root: temp.path().join("history"),
        };
        let brave = BrowserInstallation {
            name: "Brave Nightly".into(),
            kind: BrowserKind::Chromium("Brave Nightly".into()),
            channel: None,
            root_path: temp.path().join("brave"),
        };
        for user in ["Default", "Profile 1"] {
            let folder = brave.root_path.join(user);
            fs::create_dir_all(&folder)?;
            let b = serde_json::json!({"roots":{"bookmark_bar":{"id":"1","type":"folder","name":"Bar","children":[
                {"id":"2","type":"url","name":user,"url":"https://example.invalid/shared"}
            ]}}});
            fs::write(folder.join("Bookmarks"), serde_json::to_vec(&b)?)?;
        }
        let safari = BrowserInstallation {
            name: "Safari".into(),
            kind: BrowserKind::Safari,
            channel: None,
            root_path: temp.path().join("Bookmarks.plist"),
        };
        fs::write(&safari.root_path, br#"<?xml version="1.0"?><plist version="1.0"><dict><key>Children</key><array><dict><key>Title</key><string>com.apple.ReadingList</string><key>Children</key><array><dict><key>ReadingList</key><dict/><key>URLString</key><string>https://example.invalid/shared</string><key>URIDictionary</key><dict><key>title</key><string>Reading</string></dict></dict></array></dict></array></dict></plist>"#)?;
        let import = collect_selected_browser_copy(vec![brave], vec![safari], &Default::default())?;
        let doc = &import.document;
        let omitted = doc
            .items
            .iter()
            .find(|row| row.title == "Profile 1")
            .unwrap()
            .id;
        let audit = doc.export_copy(
            &[(omitted, Decision::Remove)].into(),
            &temp.path().join("out.html"),
            true,
        )?;
        history.record(doc, &audit)?;
        drop(import);
        let rows = history.entries(&history.batches()?[0])?;
        assert_eq!(rows.len(), 3);
        assert!(rows
            .iter()
            .all(|r| r.url == "https://example.invalid/shared"));
        assert_eq!(rows[0].source.browser, "Safari");
        assert_eq!(rows[0].source.kind, "reading");
        assert!(!rows[0].excluded);
        for row in &rows[1..] {
            assert_eq!(row.source.browser, "Brave Nightly");
            assert_eq!(row.source.kind, "bookmarks");
            assert!(row.source.profile.contains(&row.title));
            assert_eq!(row.excluded, row.title == "Profile 1");
        }
        Ok(())
    }

    #[test]
    fn finished_exports_resume_independently_after_html_disappears_and_move() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let history = Store {
            root: tmp.path().join("history"),
        };
        let original = tmp.path().join("input.html");
        let html = r#"<DL><A HREF="https://fixture.invalid/dup">Read</A>
        <DT><H3>Brave Nightly (Work)</H3><DL><DT><H3>Dev</H3>
        <DL><DT><A HREF="https://fixture.invalid/dup">Keep</A>
        <DT><A HREF="https://fixture.invalid/dup">Exclude</A></DL></DL></DL>"#;
        fs::write(&original, html)?;
        let mut doc = ReviewDocument::load(&original, None, None)?;
        doc.origins = vec![
            Span {
                start: 0,
                len: 1,
                browser: "Safari".into(),
                profile: "Shared".into(),
                kind: "reading",
            },
            Span {
                start: 1,
                len: 2,
                browser: "Brave Nightly".into(),
                profile: "Work (Profile 1)".into(),
                kind: "bookmarks",
            },
        ];
        let output = tmp.path().join("moved.html");
        let audit = doc.export_copy(&[(2, Decision::Remove)].into(), &output, true)?;
        let id = history.record(&doc, &audit)?;
        let second = history.record(&doc, &audit)?;
        fs::remove_file(&output)?;
        fs::remove_file(crate::health::review::audit_path_for(&output))?;
        history.mark(&id, &[1], false, true)?;
        assert!(history.mark(&id, &[0, 1], false, true).is_err());
        assert!(history.mark(&id, &[0, 2], false, true).is_err());
        let batches = history.batches()?;
        assert_eq!(batches[0].id, second);
        assert!(!history.entries(&batches[0])?.iter().any(|r| r.done));
        let rows = history.entries(&batches[1])?;
        assert!(
            !rows[0].done,
            "a stale or out-of-scope write must roll back"
        );
        assert_eq!(rows[0].source.kind, "reading");
        assert_eq!(rows[1].source.profile, "Work (Profile 1)");
        assert_eq!(rows[1].folder, "Dev");
        assert!(rows[1].done && !rows[2].done && rows[2].excluded);
        let old = history.location()?.unwrap();
        let destination = tempfile::tempdir()?;
        history.relocate(&old, Some(destination.path()))?;
        assert!(!old.path.exists());
        let reopened = Store {
            root: history.root.clone(),
        };
        assert!(reopened.entries(&reopened.batches()?[1])?[1].done);
        reopened.mark(&id, &[1], false, false)?;
        reopened.mark(&id, &[0, 1], false, true)?;
        assert!(reopened.entries(&batches[1])?[..2].iter().all(|r| r.done));
        reopened.mark(&id, &[0, 1], false, false)?;
        reopened.forget(&second)?;
        assert!(reopened.entries(&batches[0]).is_err());
        assert_eq!(reopened.batches()?.len(), 1);
        let current = reopened.location()?.unwrap();
        assert!(reopened.relocate(&old, None).is_err());
        reopened.relocate(&current, None)?;
        assert!(!current.path.exists() && reopened.location()?.is_none());
        assert_eq!(fs::read_to_string(original)?, html);
        Ok(())
    }
    #[test]
    fn log_bounds_and_foreign_database_protection() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let history = Store {
            root: tmp.path().join("history"),
        };
        for n in 0..84 {
            history.log(&format!("event.{n}"))?;
        }
        assert_eq!(history.events()?.len(), 80);
        assert_eq!(history.events()?[0], "event.4");
        history.clear_log()?;
        assert!(history.events()?.is_empty());
        let loc = history.location()?.unwrap();
        let foreign = tmp.path().join(NAME);
        fs::write(&foreign, b"not ours")?;
        assert!(history.relocate(&loc, Some(tmp.path())).is_err());
        assert_eq!(fs::read(foreign)?, b"not ours");
        assert_eq!(history.location()?.unwrap(), loc);
        fs::write(&loc.path, b"replaced")?;
        assert!(history.relocate(&loc, None).is_err());
        assert_eq!(fs::read(&loc.path)?, b"replaced");
        Ok(())
    }
}
