use crate::activity::Action;
use crate::coding::Outcome;
use crate::files::Attachment;
use crate::personalization::Personalization;
use reagent::session_api::{RunRef, Source};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// Chat is one conversation as the sidebar lists it; its id is the re:agent Session ID.
#[derive(Clone, Debug, Serialize)]
pub struct Chat {
    pub id: String,
    pub title: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// model is the Session's model as last opened or switched here; unknown for older chats.
    pub model: Option<String>,
    /// effort is the Session's reasoning effort as last opened or set here: empty where the
    /// model takes none, unknown for older chats.
    pub effort: Option<String>,
    /// archived_at_ms hides the chat from Covalent; its Session stays resumable from the CLI.
    pub archived_at_ms: Option<i64>,
    /// workspace names the chat's folder under `workspaces/`; chats made before folders have none.
    pub workspace: Option<String>,
}

/// Image is one picture a reply made: a path in the chat's folder, or the file name of a
/// picture made before chats had folders.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Image {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

/// Message is one turn as the thread shows it, independent of the model's context.
#[derive(Clone, Debug, Serialize)]
pub struct Message {
    pub id: String,
    pub chat_id: String,
    /// role is `user`, `assistant`, or `notice` for a line about a coding Session.
    pub role: String,
    pub text: String,
    /// status is `pending`, `complete`, `failed`, `cancelled` or `interrupted`.
    pub status: String,
    pub reason: Option<String>,
    pub created_at_ms: i64,
    /// sources lists the pages a reply cites from web search, in first-cited order.
    pub sources: Vec<Source>,
    /// images lists the pictures a reply made, in the order it made them.
    pub images: Vec<Image>,
    /// activity lists the tool calls a reply made, in the order it made them.
    pub activity: Vec<Action>,
    /// attachments lists the files the user sent with a message.
    pub attachments: Vec<Attachment>,
    /// A coding notice has a separately stored full reply, available on demand.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub has_coding_reply: bool,
}

/// NoticeContext is either a pending completion or recent informational context.
pub struct NoticeContext {
    pub id: String,
    pub text: String,
    pub completed: bool,
}

/// Store keeps chats and their displayed messages in one SQLite file.
pub struct Store {
    conn: Connection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativePhase {
    Preparing,
    Ready,
    Trust,
    Launching,
    Bound,
    Stopping,
    Stopped,
}

impl NativePhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Ready => "ready",
            Self::Trust => "trust_required",
            Self::Launching => "launch_unresolved",
            Self::Bound => "bound",
            Self::Stopping => "stop_unresolved",
            Self::Stopped => "stopped",
        }
    }
}

#[derive(Debug)]
pub struct NativeSession {
    pub id: String,
    pub label: String,
    pub repo: String,
    pub branch: String,
    pub worktree: Option<String>,
    pub phase: NativePhase,
    pub cli_id: Option<String>,
    pub revision: i64,
    pub launch_digest: Option<Vec<u8>>,
    /// The model and effort it was started with; absent for a session from before they were chosen.
    pub model: Option<String>,
    pub effort: Option<String>,
}

fn native_session(row: &Row<'_>) -> rusqlite::Result<NativeSession> {
    use NativePhase::*;
    let phase = match row.get::<_, String>(5)?.as_str() {
        "preparing" => Preparing,
        "ready" => Ready,
        "trust_required" => Trust,
        "launch_unresolved" => Launching,
        "bound" => Bound,
        "stop_unresolved" => Stopping,
        "stopped" => Stopped,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(NativeSession {
        id: row.get(0)?,
        label: row.get(1)?,
        repo: row.get(2)?,
        branch: row.get(3)?,
        worktree: row.get(4)?,
        phase,
        cli_id: row.get(6)?,
        revision: row.get(7)?,
        // Columns added later sit wherever SQLite put them, so they are read by name.
        launch_digest: row.get("launch_digest")?,
        model: row.get("model")?,
        effort: row.get("effort")?,
    })
}

/// Separate short-lived connections share the chat DB without holding its mutex during CLI calls.
/// Opening one must not run the chat-startup recovery in `Store::open`.
pub struct NativeStore(Connection);

impl NativeStore {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        Ok(Self(conn))
    }

    pub fn list(&self, limit: usize) -> rusqlite::Result<(Vec<NativeSession>, usize)> {
        let count = self
            .0
            .query_row("SELECT count(*) FROM native_sessions", [], |r| r.get(0))?;
        let mut stmt = self
            .0
            .prepare("SELECT * FROM native_sessions ORDER BY rowid DESC LIMIT ?1")?;
        let rows = stmt
            .query_map([limit], native_session)?
            .collect::<rusqlite::Result<_>>()?;
        Ok((rows, count))
    }

    pub fn find(&self, which: &str) -> rusqlite::Result<Vec<NativeSession>> {
        let mut stmt = self.0.prepare(
            "SELECT * FROM native_sessions WHERE id = ?1 OR branch = ?1 OR repo || '/' || branch = ?1",
        )?;
        let rows = stmt.query_map([which], native_session)?.collect();
        rows
    }

    pub fn for_branch(&self, repo: &str, branch: &str) -> rusqlite::Result<Option<NativeSession>> {
        self.0
            .query_row(
                "SELECT * FROM native_sessions WHERE repo = ?1 AND branch = ?2",
                [repo, branch],
                native_session,
            )
            .optional()
    }

    pub fn reserve(
        &self,
        id: &str,
        label: &str,
        repo: &str,
        branch: &str,
        digest: &[u8],
        model: &str,
        effort: &str,
    ) -> rusqlite::Result<bool> {
        self.0
            .execute(
                "INSERT INTO native_sessions (id, label, repo, branch, phase, launch_digest, model, effort)
                 VALUES (?1, ?2, ?3, ?4, 'preparing', ?5, ?6, ?7) ON CONFLICT(repo, branch) DO NOTHING",
                params![id, label, repo, branch, digest, model, effort],
            )
            .map(|n| n == 1)
    }

    /// Only the caller that reserved this ID may discard it on a known pre-launch error.
    /// This releases the registry name, not any files, worktrees, or branches.
    pub fn release_preparation(&self, id: &str) -> rusqlite::Result<bool> {
        self.0.execute(
            "DELETE FROM native_sessions
             WHERE id = ?1 AND phase = 'preparing' AND revision = 0 AND worktree IS NULL AND cli_id IS NULL",
            [id],
        ).map(|n| n == 1)
    }

    /// The launch claim independently requires the same immutable digest and phase/revision.
    /// An old row without a digest can be observed but can never admit a new dispatch.
    pub fn claim_launch(&self, session: &NativeSession, digest: &[u8]) -> rusqlite::Result<bool> {
        self.0
            .execute(
                "UPDATE native_sessions SET phase = 'launch_unresolved', revision = revision + 1
             WHERE id = ?1 AND phase = ?2 AND revision = ?3 AND launch_digest = ?4
               AND phase IN ('ready', 'trust_required') AND cli_id IS NULL",
                params![session.id, session.phase.as_str(), session.revision, digest],
            )
            .map(|n| n == 1)
    }

    pub fn prepared(&self, id: &str, path: &str) -> rusqlite::Result<()> {
        let n = self.0.execute(
            "UPDATE native_sessions SET worktree = ?2, phase = 'ready', revision = revision + 1
             WHERE id = ?1 AND phase = 'preparing'",
            [id, path],
        )?;
        if n == 1 {
            Ok(())
        } else {
            Err(rusqlite::Error::QueryReturnedNoRows)
        }
    }

    /// Compare-and-set is the admission lock across chats and processes. In-flight work is
    /// never made retryable by startup recovery or by inventory absence.
    pub fn transition(
        &self,
        id: &str,
        revision: i64,
        from: NativePhase,
        to: NativePhase,
        cli_id: Option<&str>,
    ) -> rusqlite::Result<bool> {
        self.0.execute(
            "UPDATE native_sessions SET phase = ?3, cli_id = coalesce(?4, cli_id), revision = revision + 1
             WHERE id = ?1 AND phase = ?2 AND revision = ?5",
            params![id, from.as_str(), to.as_str(), cli_id, revision],
        ).map(|n| n == 1)
    }
}

impl Store {
    /// Open creates the schema if needed and marks replies left pending by an earlier process.
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS chats (
                id TEXT PRIMARY KEY,
                title TEXT,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS messages (
                id TEXT PRIMARY KEY,
                chat_id TEXT NOT NULL REFERENCES chats(id),
                role TEXT NOT NULL,
                text TEXT NOT NULL,
                status TEXT NOT NULL,
                reason TEXT,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS messages_by_chat ON messages(chat_id);
            CREATE TABLE IF NOT EXISTS coding_notices (
                notice_id TEXT PRIMARY KEY NOT NULL REFERENCES messages(id),
                session_id TEXT NOT NULL,
                instance_id TEXT NOT NULL,
                run_id TEXT NOT NULL,
                outcome TEXT NOT NULL,
                reply_id TEXT REFERENCES messages(id),
                UNIQUE (session_id, instance_id, run_id, outcome)
            );
            CREATE TABLE IF NOT EXISTS coding_replies (
                notice_id TEXT PRIMARY KEY NOT NULL REFERENCES coding_notices(notice_id),
                text TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS personalization (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                fields TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS native_sessions (
                id TEXT PRIMARY KEY NOT NULL,
                label TEXT NOT NULL UNIQUE,
                repo TEXT NOT NULL,
                branch TEXT NOT NULL,
                worktree TEXT UNIQUE,
                phase TEXT NOT NULL,
                cli_id TEXT UNIQUE,
                revision INTEGER NOT NULL DEFAULT 0,
                UNIQUE (repo, branch)
            );",
        )?;
        // Columns added after the first release; SQLite has no ADD COLUMN IF NOT EXISTS.
        for (table, column, kind) in [
            ("chats", "model", "TEXT"),
            ("chats", "archived_at_ms", "INTEGER"),
            ("messages", "sources", "TEXT"),
            ("messages", "images", "TEXT"),
            ("chats", "workspace", "TEXT"),
            ("messages", "activity", "TEXT"),
            ("messages", "attachments", "TEXT"),
            ("chats", "personalization", "TEXT"),
            ("chats", "effort", "TEXT"),
            ("chats", "had_coding_session", "INTEGER NOT NULL DEFAULT 0"),
            ("native_sessions", "launch_digest", "BLOB"),
            ("native_sessions", "model", "TEXT"),
            ("native_sessions", "effort", "TEXT"),
        ] {
            let columns: Vec<String> = conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            if !columns.iter().any(|c| c == column) {
                conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"))?;
            }
        }
        // Every recorded coding observation proves session history, even without a full reply.
        conn.execute(
            "UPDATE chats SET had_coding_session = 1 WHERE had_coding_session = 0 AND id IN (
                SELECT m.chat_id FROM coding_notices n JOIN messages m ON m.id = n.notice_id
             )",
            [],
        )?;
        // re:agent never restarts work that was in flight, so neither does the display.
        conn.execute(
            "UPDATE messages SET status = 'interrupted',
                reason = 'The server stopped before this reply finished.'
             WHERE status = 'pending'",
            [],
        )?;
        Ok(Self { conn })
    }

    /// Chats lists every chat not archived, most recently active first.
    pub fn chats(&self) -> rusqlite::Result<Vec<Chat>> {
        let mut statement = self.conn.prepare(
            "SELECT * FROM chats WHERE archived_at_ms IS NULL
             ORDER BY updated_at_ms DESC, rowid DESC",
        )?;
        let rows = statement.query_map([], chat)?;
        rows.collect()
    }

    /// Chat returns one chat, if it exists.
    pub fn chat(&self, id: &str) -> rusqlite::Result<Option<Chat>> {
        self.conn
            .query_row("SELECT * FROM chats WHERE id = ?1", [id], chat)
            .optional()
    }

    /// Create_chat records a new untitled chat and the name of its folder.
    pub fn create_chat(
        &self,
        id: &str,
        model: &str,
        effort: &str,
        workspace: Option<&str>,
        now_ms: i64,
    ) -> rusqlite::Result<Chat> {
        self.conn.execute(
            "INSERT INTO chats (id, model, effort, workspace, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![id, model, effort, workspace, now_ms],
        )?;
        Ok(Chat {
            id: id.into(),
            title: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            model: Some(model.into()),
            effort: Some(effort.into()),
            archived_at_ms: None,
            workspace: workspace.map(str::to_owned),
        })
    }

    /// Set_model records the model and reasoning effort a chat's Session now runs at.
    pub fn set_model(&self, chat_id: &str, model: &str, effort: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE chats SET model = ?2, effort = ?3 WHERE id = ?1",
            params![chat_id, model, effort],
        )?;
        Ok(())
    }

    /// Archive hides a chat from the list without touching its messages or its Session.
    pub fn archive(&self, chat_id: &str, now_ms: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE chats SET archived_at_ms = ?2 WHERE id = ?1",
            params![chat_id, now_ms],
        )?;
        Ok(())
    }

    /// Set_title replaces a chat's title.
    pub fn set_title(&self, chat_id: &str, title: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE chats SET title = ?2 WHERE id = ?1",
            params![chat_id, title],
        )?;
        Ok(())
    }

    /// Personalization returns what the user set for all chats, empty until they set it.
    pub fn personalization(&self) -> rusqlite::Result<Personalization> {
        let fields: Option<String> = self
            .conn
            .query_row("SELECT fields FROM personalization", [], |row| row.get(0))
            .optional()?;
        Ok(fields
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default())
    }

    /// Set_personalization replaces what the user set for all chats.
    pub fn set_personalization(&self, p: &Personalization) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO personalization (id, fields) VALUES (1, ?1)",
            [serde_json::to_string(p).unwrap()],
        )?;
        Ok(())
    }

    /// Personalization_sent returns the personalization note a chat's model last received.
    pub fn personalization_sent(&self, chat_id: &str) -> rusqlite::Result<Option<String>> {
        self.conn.query_row(
            "SELECT personalization FROM chats WHERE id = ?1",
            [chat_id],
            |row| row.get(0),
        )
    }

    /// Messages lists a chat's messages in the order they were added.
    pub fn messages(&self, chat_id: &str) -> rusqlite::Result<Vec<Message>> {
        let mut statement = self.conn.prepare(
            "SELECT m.*, r.notice_id IS NOT NULL AS has_coding_reply
             FROM messages m LEFT JOIN coding_replies r ON r.notice_id = m.id
             WHERE m.chat_id = ?1 ORDER BY m.rowid",
        )?;
        let rows = statement.query_map([chat_id], message)?;
        rows.collect()
    }

    /// Message returns one message by ID.
    pub fn message(&self, id: &str) -> rusqlite::Result<Option<Message>> {
        find_message(&self.conn, id)
    }

    /// Record_coding_session keeps history even if a watched run stops without a notice or reply.
    pub fn record_coding_session(&self, chat_id: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE chats SET had_coding_session = 1 WHERE id = ?1 AND had_coding_session = 0",
            [chat_id],
        )?;
        Ok(())
    }

    /// Coding_chat_ids lists nonarchived chats that have ever issued a coding run.
    pub fn coding_chat_ids(&self) -> rusqlite::Result<Vec<String>> {
        let mut statement = self.conn.prepare(
            "SELECT id FROM chats WHERE had_coding_session = 1 AND archived_at_ms IS NULL",
        )?;
        let rows = statement.query_map([], |row| row.get(0))?;
        rows.collect()
    }

    /// Coding_reply_ids lists available replies by issuing chat, independently of notice delivery.
    pub fn coding_reply_ids(&self) -> rusqlite::Result<Vec<(String, String)>> {
        let mut statement = self.conn.prepare(
            "SELECT m.chat_id, r.notice_id FROM coding_replies r
             JOIN messages m ON m.id = r.notice_id
             JOIN chats c ON c.id = m.chat_id
             WHERE c.archived_at_ms IS NULL ORDER BY m.rowid",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect()
    }

    /// Coding_reply returns a full reply for a notice belonging to the requested chat.
    pub fn coding_reply(&self, chat_id: &str, notice_id: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT r.text FROM coding_replies r JOIN messages m ON m.id = r.notice_id
                 WHERE r.notice_id = ?1 AND m.chat_id = ?2",
                params![notice_id, chat_id],
                |row| row.get(0),
            )
            .optional()
    }

    /// Has_image reports whether some message records an image by this file name.
    pub fn has_image(&self, name: &str) -> rusqlite::Result<bool> {
        let recorded = serde_json::to_string(name).unwrap();
        self.conn
            .query_row(
                "SELECT 1 FROM messages WHERE instr(images, ?1) > 0 LIMIT 1",
                [format!("\"name\":{recorded}")],
                |_| Ok(()),
            )
            .optional()
            .map(|found| found.is_some())
    }

    #[cfg(test)]
    pub(crate) fn insert_message(&self, message: &Message) -> rusqlite::Result<()> {
        insert_message(&self.conn, message)
    }

    /// Notice_context takes pending completions in insertion order. A pending reply reserves its
    /// notices, a complete reply retires them, and other outcomes leave them eligible again.
    /// Untracked or non-completion notices retain the old since-last-user context only.
    pub fn notice_context(&self, chat_id: &str) -> rusqlite::Result<Vec<NoticeContext>> {
        let mut statement = self.conn.prepare(
            "SELECT m.id, m.text, COALESCE(n.outcome = 'completed', 0)
             FROM messages m
             LEFT JOIN coding_notices n ON n.notice_id = m.id
             LEFT JOIN messages reply ON reply.id = n.reply_id
             WHERE m.chat_id = ?1 AND m.role = 'notice' AND (
                 (n.outcome = 'completed' AND COALESCE(reply.status, '') NOT IN ('pending', 'complete'))
                 OR ((n.outcome IS NULL OR n.outcome != 'completed') AND m.rowid > COALESCE(
                     (SELECT MAX(rowid) FROM messages WHERE chat_id = ?1 AND role = 'user'), 0))
             ) ORDER BY m.rowid",
        )?;
        let rows = statement.query_map([chat_id], |row| {
            Ok(NoticeContext {
                id: row.get(0)?,
                text: row.get(1)?,
                completed: row.get(2)?,
            })
        })?;
        rows.collect()
    }

    /// Insert_notice atomically records the row, its source, and the full reply if available.
    /// An unknown observation must not suppress a later confirmed result of the same Run.
    pub fn insert_notice(
        &mut self,
        mut notice: Message,
        run: &RunRef,
        outcome: Outcome,
        reply: Option<&str>,
    ) -> rusqlite::Result<Option<Message>> {
        let reply = reply.filter(|text| outcome == Outcome::Completed && !text.trim().is_empty());
        let outcome = match outcome {
            Outcome::Completed => "completed",
            Outcome::Failed => "failed",
            Outcome::Unknown => "unknown",
            Outcome::NeedsInput => "needs_input",
        };
        let tx = self.conn.transaction()?;
        insert_message(&tx, &notice)?;
        let added = tx.execute(
            "INSERT INTO coding_notices (notice_id, session_id, instance_id, run_id, outcome)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (session_id, instance_id, run_id, outcome) DO NOTHING",
            params![
                notice.id,
                run.session.session_id,
                run.session.instance_id,
                run.run_id,
                outcome
            ],
        )?;
        if added == 0 {
            tx.rollback()?;
            return Ok(None);
        }
        tx.execute(
            "UPDATE chats SET had_coding_session = 1 WHERE id = ?1 AND had_coding_session = 0",
            [&notice.chat_id],
        )?;
        if let Some(text) = reply {
            tx.execute(
                "INSERT INTO coding_replies (notice_id, text) VALUES (?1, ?2)",
                params![notice.id, text],
            )?;
        }
        tx.commit()?;
        notice.has_coding_reply = reply.is_some();
        Ok(Some(notice))
    }

    /// Insert_turn writes the pair contiguously and associates exactly the notices in its note.
    pub fn insert_turn(
        &mut self,
        user: &Message,
        reply: &Message,
        personal: Option<&str>,
        offered: &[String],
    ) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        insert_message(&tx, user)?;
        insert_message(&tx, reply)?;
        for id in offered {
            tx.execute(
                "UPDATE coding_notices SET reply_id = ?2 WHERE notice_id = ?1",
                params![id, reply.id],
            )?;
        }
        tx.execute(
            "UPDATE chats SET personalization = ?2 WHERE id = ?1",
            params![user.chat_id, personal],
        )?;
        tx.commit()
    }

    /// Finish_message records a finished reply and returns the updated message. A refusal
    /// keeps its visible complete status but does not retire the notices it was offered.
    pub fn finish_message(&mut self, reply: &Message, refused: bool) -> rusqlite::Result<Message> {
        let id = &reply.id;
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE messages SET text = ?2, status = ?3, reason = ?4, sources = ?5, images = ?6,
                activity = ?7
             WHERE id = ?1",
            params![
                id,
                reply.text,
                reply.status,
                reply.reason,
                list(&reply.sources),
                list(&reply.images),
                list(&reply.activity)
            ],
        )?;
        if refused {
            tx.execute(
                "UPDATE coding_notices SET reply_id = NULL WHERE reply_id = ?1",
                [id],
            )?;
        }
        let reply = find_message(&tx, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        tx.commit()?;
        Ok(reply)
    }
}

/// Insert_message appends a row and marks its chat as active within the caller's transaction.
fn insert_message(conn: &Connection, m: &Message) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO messages (id, chat_id, role, text, status, reason, created_at_ms,
            attachments)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            m.id,
            m.chat_id,
            m.role,
            m.text,
            m.status,
            m.reason,
            m.created_at_ms,
            list(&m.attachments)
        ],
    )?;
    conn.execute(
        "UPDATE chats SET updated_at_ms = ?2 WHERE id = ?1",
        params![m.chat_id, m.created_at_ms],
    )?;
    Ok(())
}

fn chat(row: &Row) -> rusqlite::Result<Chat> {
    Ok(Chat {
        id: row.get("id")?,
        title: row.get("title")?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
        model: row.get("model")?,
        effort: row.get("effort")?,
        archived_at_ms: row.get("archived_at_ms")?,
        workspace: row.get("workspace")?,
    })
}

fn find_message(conn: &Connection, id: &str) -> rusqlite::Result<Option<Message>> {
    conn.query_row(
        "SELECT m.*, r.notice_id IS NOT NULL AS has_coding_reply
         FROM messages m LEFT JOIN coding_replies r ON r.notice_id = m.id WHERE m.id = ?1",
        [id],
        message,
    )
    .optional()
}

fn message(row: &Row) -> rusqlite::Result<Message> {
    Ok(Message {
        id: row.get("id")?,
        chat_id: row.get("chat_id")?,
        role: row.get("role")?,
        text: row.get("text")?,
        status: row.get("status")?,
        reason: row.get("reason")?,
        created_at_ms: row.get("created_at_ms")?,
        sources: column(row, "sources")?,
        images: column(row, "images")?,
        activity: column(row, "activity")?,
        attachments: column(row, "attachments")?,
        has_coding_reply: row.get("has_coding_reply")?,
    })
}

/// List writes a JSON list column, unset when empty.
fn list<T: Serialize>(items: &[T]) -> Option<String> {
    (!items.is_empty()).then(|| serde_json::to_string(items).unwrap())
}

/// Column reads a JSON list column, empty when unset or unreadable.
fn column<T: serde::de::DeserializeOwned>(row: &Row, column: &str) -> rusqlite::Result<Vec<T>> {
    Ok(row
        .get::<_, Option<String>>(column)?
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(id: &str, status: &str) -> Message {
        Message {
            id: id.into(),
            chat_id: "c".into(),
            role: "assistant".into(),
            text: String::new(),
            status: status.into(),
            reason: None,
            created_at_ms: 1,
            sources: vec![],
            images: vec![],
            activity: vec![],
            attachments: vec![],
            has_coding_reply: false,
        }
    }

    #[test]
    fn pending_replies_become_interrupted_when_the_store_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        {
            let store = Store::open(&path).unwrap();
            store.create_chat("c", "m", "", None, 1).unwrap();
            store.insert_message(&reply("pending", "pending")).unwrap();
            store.insert_message(&reply("done", "complete")).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let statuses: Vec<_> = store
            .messages("c")
            .unwrap()
            .into_iter()
            .map(|m| (m.id, m.status))
            .collect();
        assert_eq!(
            statuses,
            [
                ("pending".into(), "interrupted".into()),
                ("done".into(), "complete".into())
            ]
        );
    }

    #[test]
    fn coding_session_history_backfills_notices_without_replies() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        // A pre-history schema: plain notices alone are not proof of a coding session.
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE chats (id TEXT PRIMARY KEY, title TEXT,
                    created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL,
                    archived_at_ms INTEGER);
                 CREATE TABLE messages (id TEXT PRIMARY KEY, chat_id TEXT NOT NULL,
                    role TEXT NOT NULL, text TEXT NOT NULL, status TEXT NOT NULL,
                    reason TEXT, created_at_ms INTEGER NOT NULL);
                 CREATE TABLE coding_notices (notice_id TEXT PRIMARY KEY NOT NULL,
                    session_id TEXT NOT NULL, instance_id TEXT NOT NULL, run_id TEXT NOT NULL,
                    outcome TEXT NOT NULL, reply_id TEXT,
                    UNIQUE (session_id, instance_id, run_id, outcome));
                 INSERT INTO chats VALUES ('never', NULL, 1, 1, NULL),
                    ('plain', NULL, 1, 1, NULL), ('no-reply', NULL, 1, 1, NULL),
                    ('replied', NULL, 1, 1, NULL), ('archived', NULL, 1, 1, 2);
                 INSERT INTO messages VALUES
                    ('plain-notice', 'plain', 'notice', 'Old notice', 'complete', NULL, 1),
                    ('failed-notice', 'no-reply', 'notice', 'Failed', 'complete', NULL, 1),
                    ('done-notice', 'replied', 'notice', 'Done', 'complete', NULL, 1),
                    ('archived-notice', 'archived', 'notice', 'Unknown', 'complete', NULL, 1);
                 INSERT INTO coding_notices VALUES
                    ('failed-notice', 'session', 'opening', 'run-1', 'failed', NULL),
                    ('done-notice', 'session', 'opening', 'run-2', 'completed', NULL),
                    ('archived-notice', 'session', 'opening', 'run-3', 'unknown', NULL);
                 CREATE TABLE coding_replies (notice_id TEXT PRIMARY KEY NOT NULL, text TEXT NOT NULL);
                 INSERT INTO coding_replies VALUES ('done-notice', 'Full reply');",
            )
            .unwrap();
        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            let mut ids = store.coding_chat_ids().unwrap();
            ids.sort();
            assert_eq!(ids, ["no-reply", "replied"]);
            assert_eq!(
                store.coding_reply_ids().unwrap(),
                [("replied".into(), "done-notice".into())]
            );
            // Archiving hides history from the snapshot; it doesn't erase it.
            assert_eq!(
                store
                    .conn
                    .query_row(
                        "SELECT had_coding_session FROM chats WHERE id = 'archived'",
                        [],
                        |row| row.get::<_, i64>(0),
                    )
                    .unwrap(),
                1
            );
        }
    }

    #[test]
    fn only_offered_notices_retire_and_unsuccessful_replies_release_them() {
        use reagent::session_api::SessionRef;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        let mut legacy = reply("legacy", "complete");
        legacy.role = "notice".into();
        store.insert_message(&legacy).unwrap();
        let mut run = RunRef {
            session: SessionRef {
                session_id: "session".into(),
                instance_id: "opening".into(),
            },
            run_id: "committed-run".into(),
        };
        let record = |store: &mut Store, id: &str, run: &RunRef, outcome| {
            let mut notice = reply(id, "complete");
            notice.role = "notice".into();
            let body = match id {
                "offered" => Some("A complete coding reply.\n\nWith details beyond the notice."),
                "unknown" | "failed" => Some("Not a successful reply"),
                "omitted" => Some(" \n\t"),
                _ => None,
            };
            store
                .insert_notice(notice, run, outcome, body)
                .unwrap()
                .is_some()
        };
        assert!(record(&mut store, "unknown", &run, Outcome::Unknown));
        assert!(record(&mut store, "offered", &run, Outcome::Completed));
        assert!(!record(&mut store, "duplicate", &run, Outcome::Completed));
        assert!(store.message("duplicate").unwrap().is_none());
        run.run_id = "other-run".into();
        assert!(record(&mut store, "omitted", &run, Outcome::Completed));
        assert!(record(&mut store, "failed", &run, Outcome::Failed));
        let pending = |store: &Store| {
            store
                .notice_context("c")
                .unwrap()
                .into_iter()
                .map(|n| (n.id, n.completed))
                .collect::<Vec<_>>()
        };
        let offered = ("offered".to_owned(), true);
        let omitted = ("omitted".to_owned(), true);
        assert_eq!(
            pending(&store),
            [
                ("legacy".into(), false),
                ("unknown".into(), false),
                offered.clone(),
                omitted.clone(),
                ("failed".into(), false)
            ]
        );

        let available = |store: &Store| {
            assert_eq!(
                store.coding_reply_ids().unwrap(),
                [("c".into(), "offered".into())]
            );
            assert_eq!(
                store.coding_reply("c", "offered").unwrap().as_deref(),
                Some("A complete coding reply.\n\nWith details beyond the notice.")
            );
            assert_eq!(store.coding_reply("elsewhere", "offered").unwrap(), None);
            assert!(store.message("offered").unwrap().unwrap().has_coding_reply);
            for id in ["legacy", "unknown", "omitted", "failed"] {
                assert_eq!(store.coding_reply("c", id).unwrap(), None);
                assert!(!store.message(id).unwrap().unwrap().has_coding_reply);
            }
        };
        available(&store);
        let insert = |store: &mut Store, suffix: &str| {
            let mut user = reply(&format!("user-{suffix}"), "complete");
            user.role = "user".into();
            let assistant = reply(&format!("reply-{suffix}"), "pending");
            store
                .insert_turn(&user, &assistant, None, std::slice::from_ref(&offered.0))
                .unwrap();
            assistant
        };
        for (suffix, status, refused) in [
            ("cancelled", "cancelled", false),
            ("failed", "failed", false),
            ("refused", "complete", true),
        ] {
            let mut assistant = insert(&mut store, suffix);
            assert_eq!(pending(&store), std::slice::from_ref(&omitted));
            assistant.status = status.into();
            store.finish_message(&assistant, refused).unwrap();
            assert_eq!(pending(&store), [offered.clone(), omitted.clone()]);
        }
        insert(&mut store, "interrupted");
        assert_eq!(pending(&store), std::slice::from_ref(&omitted));
        drop(store);
        let mut store = Store::open(&path).unwrap();
        assert_eq!(pending(&store), [offered.clone(), omitted.clone()]);
        let mut assistant = insert(&mut store, "complete");
        assistant.status = "complete".into();
        store.finish_message(&assistant, false).unwrap();
        assert_eq!(pending(&store), std::slice::from_ref(&omitted));
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(pending(&store), [omitted]);
        available(&store);
    }

    #[test]
    fn chats_are_listed_by_latest_activity() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        store.create_chat("older", "m", "", None, 1).unwrap();
        store.create_chat("newer", "m", "", None, 2).unwrap();
        let mut m = reply("m", "complete");
        m.chat_id = "older".into();
        m.created_at_ms = 3;
        store.insert_message(&m).unwrap();
        let ids: Vec<_> = store.chats().unwrap().into_iter().map(|c| c.id).collect();
        assert_eq!(ids, ["older", "newer"]);
        store.archive("older", 4).unwrap();
        let ids: Vec<_> = store.chats().unwrap().into_iter().map(|c| c.id).collect();
        assert_eq!(ids, ["newer"]);
        assert_eq!(
            store.chat("older").unwrap().unwrap().archived_at_ms,
            Some(4)
        );
    }

    #[test]
    fn personalization_and_what_each_chat_was_told_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let set = Personalization {
            nickname: "Sam".into(),
            about: "Bakes on weekends.".into(),
            ..Personalization::default()
        };
        {
            let mut store = Store::open(&path).unwrap();
            assert_eq!(store.personalization().unwrap(), Personalization::default());
            store.create_chat("c", "m", "", None, 1).unwrap();
            assert_eq!(store.personalization_sent("c").unwrap(), None);
            store.set_personalization(&set).unwrap();
            let mut user = reply("user", "complete");
            user.role = "user".into();
            store
                .insert_turn(&user, &reply("reply", "pending"), Some("note"), &[])
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.personalization().unwrap(), set);
        assert_eq!(
            store.personalization_sent("c").unwrap().as_deref(),
            Some("note")
        );
    }

    #[test]
    fn a_store_from_before_models_and_archiving_gains_both_columns() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE chats (id TEXT PRIMARY KEY, title TEXT,
                    created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL);
                 INSERT INTO chats VALUES ('old', 'Old chat', 1, 1);",
            )
            .unwrap();
        let store = Store::open(&path).unwrap();
        let old = store.chat("old").unwrap().unwrap();
        assert_eq!(
            (old.model, old.effort, old.archived_at_ms),
            (None, None, None)
        );
        drop(store);
        Store::open(&path).unwrap();
    }
}
