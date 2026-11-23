//! Local cache of the Teams account: sidebar, messages, profiles and sync cursors.
//!
//! Rows keep the server's JSON as-is plus a few indexed columns, so new or
//! unknown fields survive round-trips and schema changes stay rare.

pub mod sync;

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use teams_core::chat::Message;
use teams_core::csa::Sidebar;
use teams_core::mt::Profile;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Teams(#[from] teams_core::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// See `teams_core::Error::is_transient`.
    pub fn is_transient(&self) -> bool {
        matches!(self, Error::Teams(e) if e.is_transient())
    }
}

const SCHEMA_VERSION: i32 = 2;

pub struct Store {
    conn: Connection,
}

/// Per-conversation server cursor for scrolling back in history.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Cursors {
    /// Returns the next page of older history; `None` once fully loaded.
    pub backward_link: Option<String>,
}

pub fn default_path() -> PathBuf {
    teams_core::data_dir().join("cache.sqlite")
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version != SCHEMA_VERSION {
            // Pure cache: on schema change, drop and resync from the server.
            conn.execute_batch(
                "DROP TABLE IF EXISTS kv; DROP TABLE IF EXISTS messages;
                 DROP TABLE IF EXISTS cursors; DROP TABLE IF EXISTS profiles;",
            )?;
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, json TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS messages (
                 conv TEXT NOT NULL, id INTEGER NOT NULL, json TEXT NOT NULL,
                 PRIMARY KEY (conv, id)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS cursors (
                 conv TEXT PRIMARY KEY, backward_link TEXT);
             CREATE TABLE IF NOT EXISTS profiles (
                 mri TEXT PRIMARY KEY, json TEXT NOT NULL, fetched_at INTEGER NOT NULL);",
        )?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(Self { conn })
    }

    /// Small app values (e.g. settings) as JSON text.
    pub fn get_kv(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT json FROM kv WHERE key = ?1", params![key], |r| r.get(0)).optional()?)
    }

    pub fn set_kv(&self, key: &str, json: &str) -> Result<()> {
        self.conn.execute("INSERT OR REPLACE INTO kv (key, json) VALUES (?1, ?2)", params![key, json])?;
        Ok(())
    }

    pub fn save_sidebar(&self, sidebar: &Sidebar) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO kv (key, json) VALUES ('sidebar', ?1)",
            params![serde_json::to_string(sidebar)?],
        )?;
        Ok(())
    }

    pub fn sidebar(&self) -> Result<Option<Sidebar>> {
        let json: Option<String> =
            self.conn.query_row("SELECT json FROM kv WHERE key = 'sidebar'", [], |r| r.get(0)).optional()?;
        Ok(json.map(|j| serde_json::from_str(&j)).transpose()?)
    }

    /// Inserts or replaces (edits and deletes arrive as new versions of the same id).
    pub fn upsert_messages(&mut self, conv: &str, messages: &[Message]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare("INSERT OR REPLACE INTO messages (conv, id, json) VALUES (?1, ?2, ?3)")?;
            for m in messages.iter().filter(|m| !m.is_control()) {
                stmt.execute(params![conv, m.arrival_ms(), serde_json::to_string(m)?])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The `limit` most recent messages, oldest first (display order).
    pub fn messages(&self, conv: &str, limit: u32) -> Result<Vec<Message>> {
        let mut stmt = self.conn.prepare(
            // id 0: control pushes stored before they were filtered out.
            "SELECT json FROM (SELECT id, json FROM messages WHERE conv = ?1 AND id > 0 ORDER BY id DESC LIMIT ?2) ORDER BY id",
        )?;
        let rows = stmt.query_map(params![conv, limit], |r| r.get::<_, String>(0))?;
        rows.map(|j| Ok(serde_json::from_str(&j?)?)).collect()
    }

    /// One cached message by id (= its arrival time).
    pub fn message(&self, conv: &str, id: &str) -> Result<Option<Message>> {
        let Ok(ms) = id.parse::<i64>() else { return Ok(None) };
        let json: Option<String> =
            self.conn.query_row("SELECT json FROM messages WHERE conv = ?1 AND id = ?2", params![conv, ms], |r| r.get(0)).optional()?;
        Ok(json.map(|j| serde_json::from_str(&j)).transpose()?)
    }

    /// How many cached messages arrived at or after `ms` (= the window size reaching that message).
    pub fn count_since(&self, conv: &str, ms: i64) -> Result<u32> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM messages WHERE conv = ?1 AND id >= ?2", params![conv, ms], |r| r.get(0))?)
    }

    /// Arrival time (= id) of the newest cached message.
    pub fn newest_message_ms(&self, conv: &str) -> Result<Option<i64>> {
        Ok(self.conn.query_row("SELECT MAX(id) FROM messages WHERE conv = ?1", params![conv], |r| r.get(0))?)
    }

    /// Whether the conversation had its first page fetched (which always saves cursors).
    pub fn has_cursors(&self, conv: &str) -> Result<bool> {
        Ok(self.conn.query_row("SELECT 1 FROM cursors WHERE conv = ?1", params![conv], |_| Ok(())).optional()?.is_some())
    }

    pub fn cursors(&self, conv: &str) -> Result<Cursors> {
        Ok(self
            .conn
            .query_row("SELECT backward_link FROM cursors WHERE conv = ?1", params![conv], |r| {
                Ok(Cursors { backward_link: r.get(0)? })
            })
            .optional()?
            .unwrap_or_default())
    }

    pub fn set_cursors(&self, conv: &str, c: &Cursors) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO cursors (conv, backward_link) VALUES (?1, ?2)",
            params![conv, c.backward_link],
        )?;
        Ok(())
    }

    pub fn upsert_profiles(&mut self, profiles: &[Profile], now_ms: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare("INSERT OR REPLACE INTO profiles (mri, json, fetched_at) VALUES (?1, ?2, ?3)")?;
            for p in profiles {
                stmt.execute(params![p.mri, serde_json::to_string(p)?, now_ms])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn profile(&self, mri: &str) -> Result<Option<Profile>> {
        let json: Option<String> =
            self.conn.query_row("SELECT json FROM profiles WHERE mri = ?1", params![mri], |r| r.get(0)).optional()?;
        Ok(json.map(|j| serde_json::from_str(&j)).transpose()?)
    }

    /// MRIs from `mris` that have no cached profile.
    pub fn missing_profiles<'a>(&self, mris: impl IntoIterator<Item = &'a str>) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT 1 FROM profiles WHERE mri = ?1")?;
        let mut missing = Vec::new();
        for mri in mris {
            if !stmt.exists(params![mri])? {
                missing.push(mri.to_string());
            }
        }
        missing.sort();
        missing.dedup();
        Ok(missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, content: &str) -> Message {
        Message { id: id.into(), content: content.into(), ..Default::default() }
    }

    #[test]
    fn messages_upsert_and_order() {
        let mut s = Store::open_in_memory().unwrap();
        s.upsert_messages("c", &[msg("3", "c"), msg("1", "a"), msg("2", "b")]).unwrap();
        s.upsert_messages("c", &[msg("2", "b-edited")]).unwrap();
        let got: Vec<_> = s.messages("c", 10).unwrap().into_iter().map(|m| m.content).collect();
        assert_eq!(got, ["a", "b-edited", "c"]);
        let last2: Vec<_> = s.messages("c", 2).unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(last2, ["2", "3"]);
        assert!(s.messages("other", 10).unwrap().is_empty());
        assert_eq!(s.newest_message_ms("c").unwrap(), Some(3));
        assert_eq!(s.newest_message_ms("other").unwrap(), None);
        assert_eq!(s.count_since("c", 2).unwrap(), 2);
        assert_eq!(s.count_since("c", 4).unwrap(), 0);
        assert_eq!(s.message("c", "2").unwrap().map(|m| m.content).as_deref(), Some("b-edited"));
        assert!(s.message("c", "9").unwrap().is_none() && s.message("c", "x").unwrap().is_none());
    }

    #[test]
    fn control_messages_not_stored() {
        let mut s = Store::open_in_memory().unwrap();
        let horizon = Message { message_type: "ThreadActivity/MemberConsumptionHorizonUpdate".into(), ..msg("", "{}") };
        s.upsert_messages("c", &[horizon, msg("5", "a")]).unwrap();
        let got: Vec<_> = s.messages("c", 10).unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(got, ["5"]);
    }

    /// Live pushes can fill the cache before the first fetch; only cursors mark it as synced.
    #[test]
    fn has_cursors_marks_first_fetch() {
        let mut s = Store::open_in_memory().unwrap();
        s.upsert_messages("c", &[msg("5", "pushed")]).unwrap();
        assert!(!s.has_cursors("c").unwrap());
        s.set_cursors("c", &Cursors { backward_link: None }).unwrap();
        assert!(s.has_cursors("c").unwrap());
    }

    #[test]
    fn cursors_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.cursors("c").unwrap(), Cursors::default());
        let c = Cursors { backward_link: Some("b".into()) };
        s.set_cursors("c", &c).unwrap();
        assert_eq!(s.cursors("c").unwrap(), c);
    }

    #[test]
    fn profiles_missing() {
        let mut s = Store::open_in_memory().unwrap();
        s.upsert_profiles(&[Profile { mri: "8:a".into(), ..Default::default() }], 0).unwrap();
        assert_eq!(s.missing_profiles(["8:a", "8:b", "8:b"]).unwrap(), ["8:b"]);
        assert!(s.profile("8:a").unwrap().is_some());
    }

    #[test]
    fn kv_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.get_kv("settings").unwrap(), None);
        s.set_kv("settings", r#"{"a":1}"#).unwrap();
        assert_eq!(s.get_kv("settings").unwrap().as_deref(), Some(r#"{"a":1}"#));
    }

    #[test]
    fn sidebar_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.sidebar().unwrap().is_none());
        let mut sb = Sidebar::default();
        sb.chats.push(Default::default());
        s.save_sidebar(&sb).unwrap();
        assert_eq!(s.sidebar().unwrap().unwrap().chats.len(), 1);
    }
}
