//! Durable push state, opened only when first used.
use super::{
    apple::Phone,
    send::{self, Subscription},
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::OpenOptions,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Prefs {
    pub question: bool,
    pub ended: bool,
    pub late: bool,
    /// pull is about a job's pull request: it needs something, or is ready to merge.
    pub pull: bool,
}
#[derive(Default, Deserialize)]
pub struct PrefsUpdate {
    pub question: Option<bool>,
    pub ended: Option<bool>,
    pub late: Option<bool>,
    pub pull: Option<bool>,
}

/// KEPT is how many entries the log holds; the oldest make room for new ones.
const KEPT: i64 = 2000;

/// Entry is what became of one notification to one device.
pub struct Entry {
    pub at_ms: i64,
    /// said is the notification itself.
    pub said: Value,
    /// device is `browser` or `iphone`.
    pub device: String,
    pub service: String,
    /// reason says why the service did not take it, None if it did.
    pub reason: Option<String>,
}

pub struct Store {
    path: PathBuf,
}
impl Store {
    pub fn new(data: impl AsRef<Path>) -> Self {
        Self {
            path: data.as_ref().join("push.db"),
        }
    }
    fn open(&self) -> Result<Connection, String> {
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = OpenOptions::new();
        options.write(true).create(true);
        #[cfg(unix)]
        options.mode(0o600);
        options
            .open(&self.path)
            .map_err(|e| format!("Could not create push database: {e}"))?;
        let db = Connection::open(&self.path)
            .map_err(|e| format!("Could not open push database: {e}"))?;
        db.busy_timeout(Duration::from_secs(10))
            .map_err(|e| e.to_string())?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS identity (id INTEGER PRIMARY KEY CHECK(id=1), key BLOB NOT NULL);
            CREATE TABLE IF NOT EXISTS prefs (id INTEGER PRIMARY KEY CHECK(id=1), question INTEGER NOT NULL, ended INTEGER NOT NULL, late INTEGER NOT NULL, pull INTEGER NOT NULL DEFAULT 1);
            INSERT OR IGNORE INTO prefs (id,question,ended,late) VALUES (1,1,1,1);
            CREATE TABLE IF NOT EXISTS subscriptions (endpoint TEXT PRIMARY KEY, p256dh TEXT NOT NULL, auth TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS phones (token TEXT PRIMARY KEY, app TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS sent (kind TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY(kind,id));
            CREATE TABLE IF NOT EXISTS log (id INTEGER PRIMARY KEY AUTOINCREMENT, at_ms INTEGER NOT NULL, kind TEXT NOT NULL, job TEXT, title TEXT NOT NULL, body TEXT NOT NULL, url TEXT NOT NULL, device TEXT NOT NULL, service TEXT NOT NULL, reason TEXT);").map_err(|e| format!("Could not initialize push database: {e}"))?;
        // Databases from before pull requests were followed. Another thread may add it first.
        if db.prepare("SELECT pull FROM prefs").is_err() {
            let added =
                db.execute_batch("ALTER TABLE prefs ADD COLUMN pull INTEGER NOT NULL DEFAULT 1");
            if db.prepare("SELECT pull FROM prefs").is_err() {
                added.map_err(|e| format!("Could not upgrade push database: {e}"))?;
            }
        }
        Ok(db)
    }
    pub fn key(&self) -> Result<Vec<u8>, String> {
        let mut db = self.open()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let existing: Option<Vec<u8>> = tx
            .query_row("SELECT key FROM identity WHERE id=1", [], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        let key = match existing {
            Some(key) => key,
            None => {
                let key = send::generate_key()?;
                tx.execute("INSERT INTO identity VALUES (1,?1)", params![key])
                    .map_err(|e| e.to_string())?;
                key
            }
        };
        tx.commit().map_err(|e| e.to_string())?;
        Ok(key)
    }
    pub fn prefs(&self) -> Result<Prefs, String> {
        self.open()?
            .query_row(
                "SELECT question,ended,late,pull FROM prefs WHERE id=1",
                [],
                |r| {
                    Ok(Prefs {
                        question: r.get(0)?,
                        ended: r.get(1)?,
                        late: r.get(2)?,
                        pull: r.get(3)?,
                    })
                },
            )
            .map_err(|e| e.to_string())
    }
    pub fn update_prefs(&self, update: PrefsUpdate) -> Result<Prefs, String> {
        let mut db = self.open()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        tx.execute("UPDATE prefs SET question=COALESCE(?1,question), ended=COALESCE(?2,ended), late=COALESCE(?3,late), pull=COALESCE(?4,pull) WHERE id=1", params![update.question, update.ended, update.late, update.pull]).map_err(|e| e.to_string())?;
        let prefs = tx
            .query_row(
                "SELECT question,ended,late,pull FROM prefs WHERE id=1",
                [],
                |r| {
                    Ok(Prefs {
                        question: r.get(0)?,
                        ended: r.get(1)?,
                        late: r.get(2)?,
                        pull: r.get(3)?,
                    })
                },
            )
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(prefs)
    }
    pub fn add(&self, sub: &Subscription) -> Result<(), String> {
        sub.validate()?;
        self.open()?.execute("INSERT INTO subscriptions VALUES (?1,?2,?3) ON CONFLICT(endpoint) DO UPDATE SET p256dh=excluded.p256dh,auth=excluded.auth", params![sub.endpoint,sub.keys.p256dh,sub.keys.auth]).map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn remove(&self, endpoint: &str) -> Result<(), String> {
        self.open()?
            .execute("DELETE FROM subscriptions WHERE endpoint=?1", [endpoint])
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    /// Do not remove a replacement subscription registered while a request was in flight.
    pub fn remove_matching(&self, sub: &Subscription) -> Result<(), String> {
        self.open()?
            .execute(
                "DELETE FROM subscriptions WHERE endpoint=?1 AND p256dh=?2 AND auth=?3",
                params![sub.endpoint, sub.keys.p256dh, sub.keys.auth],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn list(&self) -> Result<Vec<Subscription>, String> {
        let db = self.open()?;
        let mut stmt = db
            .prepare("SELECT endpoint,p256dh,auth FROM subscriptions ORDER BY endpoint")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Subscription {
                    endpoint: r.get(0)?,
                    keys: send::Keys {
                        p256dh: r.get(1)?,
                        auth: r.get(2)?,
                    },
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
    pub fn add_phone(&self, phone: &Phone) -> Result<(), String> {
        phone.validate()?;
        self.open()?
            .execute(
                "INSERT INTO phones VALUES (?1,?2) ON CONFLICT(token) DO UPDATE SET app=excluded.app",
                params![phone.token, phone.app],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn remove_phone(&self, token: &str) -> Result<(), String> {
        self.open()?
            .execute("DELETE FROM phones WHERE token=?1", [token])
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn phones(&self) -> Result<Vec<Phone>, String> {
        let db = self.open()?;
        let mut stmt = db
            .prepare("SELECT token,app FROM phones ORDER BY token")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Phone {
                    token: r.get(0)?,
                    app: r.get(1)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
    /// Log keeps what became of a notification.
    pub fn log(&self, entry: &Entry) -> Result<(), String> {
        let text = |key: &str| entry.said[key].as_str().unwrap_or("");
        let mut db = self.open()?;
        let tx = db.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO log (at_ms,kind,job,title,body,url,device,service,reason) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                entry.at_ms,
                text("kind"),
                entry.said["job"].as_str(),
                text("title"),
                text("body"),
                text("url"),
                entry.device,
                entry.service,
                entry.reason
            ],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM log WHERE id <= (SELECT max(id) FROM log) - ?1",
            [KEPT],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }
    /// Entries lists the log, newest first.
    pub fn entries(&self) -> Result<Vec<Value>, String> {
        let db = self.open()?;
        let mut stmt = db
            .prepare("SELECT at_ms,kind,job,title,body,url,device,service,reason FROM log ORDER BY id DESC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                let text = |at: usize| r.get::<_, Option<String>>(at);
                let reason = text(8)?;
                Ok(json!({
                    "at_ms": r.get::<_, i64>(0)?, "kind": text(1)?, "job": text(2)?,
                    "title": text(3)?, "body": text(4)?, "url": text(5)?, "device": text(6)?,
                    "service": text(7)?, "accepted": reason.is_none(), "reason": reason,
                }))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
    pub fn mark_once(&self, kind: &str, id: &str) -> Result<bool, String> {
        Ok(self
            .open()?
            .execute(
                "INSERT OR IGNORE INTO sent VALUES (?1,?2)",
                params![kind, id],
            )
            .map_err(|e| e.to_string())?
            == 1)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    #[test]
    fn older_preferences_are_kept_and_gain_pull_requests() {
        let dir = tempfile::tempdir().unwrap();
        let old = Connection::open(dir.path().join("push.db")).unwrap();
        old.execute_batch("CREATE TABLE prefs (id INTEGER PRIMARY KEY CHECK(id=1), question INTEGER NOT NULL, ended INTEGER NOT NULL, late INTEGER NOT NULL); INSERT INTO prefs VALUES (1,1,0,1);").unwrap();
        let store = Store::new(dir.path());
        let prefs = store.prefs().unwrap();
        assert_eq!((prefs.ended, prefs.pull), (false, true));
        let update = PrefsUpdate {
            pull: Some(false),
            ..Default::default()
        };
        assert!(!store.update_prefs(update).unwrap().pull);
        assert!(!store.prefs().unwrap().pull);
    }
    #[test]
    fn durable_and_concurrent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let store = Store::new(&path);
        assert!(!path.join("push.db").exists());
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || Store::new(path).key().unwrap())
            })
            .collect();
        let keys: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert!(keys.iter().all(|k| k == &keys[0]));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(path.join("push.db"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        assert_eq!(
            store.prefs().unwrap(),
            Prefs {
                question: true,
                ended: true,
                late: true,
                pull: true
            }
        );
        store
            .update_prefs(PrefsUpdate {
                question: Some(false),
                ..Default::default()
            })
            .unwrap();
        assert!(!Store::new(&path).prefs().unwrap().question);
        assert!(store.mark_once("question", "1").unwrap());
        assert!(!Store::new(&path).mark_once("question", "1").unwrap());
        let mut sub = Subscription {
            endpoint: "https://example.com/push".into(),
            keys: send::Keys {
                p256dh: URL_SAFE_NO_PAD.encode([&[4][..], &[1; 64]].concat()),
                auth: URL_SAFE_NO_PAD.encode([1; 16]),
            },
        };
        store.add(&sub).unwrap();
        sub.keys.auth = URL_SAFE_NO_PAD.encode([2; 16]);
        store.add(&sub).unwrap();
        let list = store.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].keys.auth, sub.keys.auth);
        store.remove(&sub.endpoint).unwrap();
        assert!(store.list().unwrap().is_empty());
    }
}
