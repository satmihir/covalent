use crate::activity::Action;
use crate::coding::Outcome;
use crate::confirmation::{
    self, Answer, Receipt, Response, Source as AnswerSource, Value as AnswerValue, Widget,
};
use crate::files::Attachment;
use crate::personalization::Personalization;
use reagent::session_api::{RunRef, Source};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::path::Path;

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
    /// Another chat, possibly archived, also owns this folder.
    pub workspace_shared: bool,
    pub mcp_disabled: Vec<String>,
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
    /// An MCP invocation may have changed remote state without a confirmed outcome.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mcp_effect_unknown: bool,
    /// attachments lists the files the user sent with a message.
    pub attachments: Vec<Attachment>,
    /// A coding notice has a separately stored full reply, available on demand.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub has_coding_reply: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub widget: Option<Widget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirmation_response: Option<Answer>,
}

/// NoticeContext is either a pending completion or recent informational context.
pub struct NoticeContext {
    pub id: String,
    pub text: String,
    pub completed: bool,
}

/// Store keeps chats and their displayed messages in one SQLite file.
pub struct Store {
    pub(crate) conn: Connection,
}

const CHAT_SELECT: &str = "SELECT c.*, EXISTS (SELECT 1 FROM chats other
    WHERE other.workspace = c.workspace AND other.id != c.id) AS workspace_shared FROM chats c";

impl Store {
    /// Open creates the schema if needed and marks replies left pending by an earlier process.
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.pragma_update(None, "secure_delete", true)?;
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
            CREATE TABLE IF NOT EXISTS chat_tool_images (
                chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
                id TEXT NOT NULL,
                png BLOB NOT NULL CHECK (length(png) BETWEEN 1 AND 524288),
                PRIMARY KEY (chat_id, id)
            );
            CREATE TABLE IF NOT EXISTS conversation_confirmations (
                id TEXT PRIMARY KEY NOT NULL,
                chat_id TEXT NOT NULL REFERENCES chats(id),
                message_id TEXT NOT NULL UNIQUE REFERENCES messages(id),
                source_call_id TEXT NOT NULL,
                version INTEGER NOT NULL CHECK (version = 1),
                prompt TEXT NOT NULL CHECK (length(CAST(prompt AS BLOB)) BETWEEN 1 AND 2048),
                state TEXT NOT NULL CHECK (state IN ('pending','submitting','resolved','stale','unresolved')),
                revision INTEGER NOT NULL CHECK (revision > 0),
                reason TEXT CHECK (reason IN ('superseded','archived','context_changed','admission_rejected','admission_unknown')),
                request_id TEXT UNIQUE,
                value TEXT CHECK (value IN ('yes','no')),
                source TEXT CHECK (source IN ('button','text','voice')),
                submitted_text TEXT,
                spoken INTEGER CHECK (spoken IN (0,1)),
                request_fingerprint TEXT,
                user_message_id TEXT UNIQUE REFERENCES messages(id),
                reply_message_id TEXT UNIQUE REFERENCES messages(id),
                CHECK ((request_id IS NULL AND value IS NULL AND source IS NULL AND submitted_text IS NULL AND spoken IS NULL AND request_fingerprint IS NULL AND user_message_id IS NULL AND reply_message_id IS NULL)
                    OR (request_id IS NOT NULL AND value IS NOT NULL AND source IS NOT NULL AND submitted_text IS NOT NULL AND spoken IS NOT NULL AND request_fingerprint IS NOT NULL)),
                CHECK (state != 'pending' OR request_id IS NULL),
                CHECK (state NOT IN ('submitting','resolved','unresolved') OR request_id IS NOT NULL),
                CHECK ((state = 'resolved' AND user_message_id IS NOT NULL AND reply_message_id IS NOT NULL)
                    OR (state != 'resolved' AND user_message_id IS NULL AND reply_message_id IS NULL))
            );
            CREATE UNIQUE INDEX IF NOT EXISTS confirmation_active_chat ON conversation_confirmations(chat_id)
                WHERE state IN ('pending','submitting');
            CREATE TABLE IF NOT EXISTS widget_voice_clarifications (
                request_id TEXT PRIMARY KEY NOT NULL REFERENCES messages(id),
                chat_id TEXT NOT NULL REFERENCES chats(id),
                old_widget_id TEXT NOT NULL REFERENCES conversation_confirmations(id),
                new_widget_id TEXT NOT NULL UNIQUE REFERENCES conversation_confirmations(id),
                fingerprint TEXT NOT NULL,
                history TEXT NOT NULL
            );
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
            CREATE TABLE IF NOT EXISTS personalization_offers (
                reply_id TEXT PRIMARY KEY NOT NULL REFERENCES messages(id),
                context TEXT NOT NULL
            );",
        )?;
        crate::jobs::migrate(&conn)?;
        // Columns added after the first release; SQLite has no ADD COLUMN IF NOT EXISTS.
        for (table, column, kind) in [
            ("chats", "model", "TEXT"),
            ("chats", "archived_at_ms", "INTEGER"),
            ("messages", "sources", "TEXT"),
            ("messages", "images", "TEXT"),
            ("chats", "workspace", "TEXT"),
            ("chats", "mcp_disabled", "TEXT NOT NULL DEFAULT '[]'"),
            ("messages", "activity", "TEXT"),
            ("messages", "attachments", "TEXT"),
            ("messages", "fork_origin_id", "TEXT"),
            (
                "messages",
                "mcp_allow_unsettled",
                "INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "messages",
                "mcp_effect_unknown",
                "INTEGER NOT NULL DEFAULT 0",
            ),
            ("chats", "personalization", "TEXT"),
            ("chats", "personalization_seq", "INTEGER NOT NULL DEFAULT 0"),
            ("chats", "effort", "TEXT"),
            ("chats", "had_coding_session", "INTEGER NOT NULL DEFAULT 0"),
            ("conversation_confirmations", "interpretation", "TEXT"),
            ("coding_notices", "durable", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            let columns: Vec<String> = conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            if !columns.iter().any(|c| c == column) {
                conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"))?;
            }
        }
        conn.execute_batch("CREATE INDEX IF NOT EXISTS chats_by_workspace ON chats(workspace)")?;
        migrate_widget_storage(&conn)?;
        // Every recorded coding observation proves session history, even without a full reply.
        conn.execute(
            "UPDATE chats SET had_coding_session = 1 WHERE had_coding_session = 0 AND id IN (
                SELECT m.chat_id FROM coding_notices n JOIN messages m ON m.id = n.notice_id
             )",
            [],
        )?;
        // re:agent never restarts work that was in flight, so neither does the display.
        // Change the activity and the message status atomically, including across a
        // second crash during recovery.
        {
            let tx = conn.unchecked_transaction()?;
            let pending = {
                let mut rows = tx.prepare("SELECT id, activity FROM messages WHERE status = 'pending' AND activity IS NOT NULL")?;
                let values = rows.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                values.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for (id, raw) in pending {
                if let Ok(mut actions) = serde_json::from_str::<Vec<Action>>(&raw) {
                    crate::activity::stop(&mut actions);
                    tx.execute(
                        "UPDATE messages SET activity = ?2 WHERE id = ?1 AND status = 'pending'",
                        params![id, list(&actions)],
                    )?;
                }
            }
            tx.execute(
                "UPDATE messages SET status = 'interrupted',
                    reason = 'The server stopped before this reply finished.',
                    mcp_effect_unknown = mcp_effect_unknown OR mcp_allow_unsettled,
                    mcp_allow_unsettled = 0
                 WHERE status = 'pending'",
                [],
            )?;
            tx.commit()?;
        }
        // A durable claim without an atomic pair is an unknown admission, never retryable.
        conn.execute(
            "UPDATE conversation_confirmations SET state = 'unresolved', reason = 'admission_unknown', revision = revision + 1 WHERE state = 'submitting'",
            [],
        )?;
        conn.execute(
            "UPDATE conversation_confirmations SET state = 'stale', reason = 'archived', revision = revision + 1
             WHERE state = 'pending' AND chat_id IN (SELECT id FROM chats WHERE archived_at_ms IS NOT NULL)",
            [],
        )?;
        Ok(Self { conn })
    }

    /// Chats lists every chat not archived, most recently active first.
    pub fn chats(&self) -> rusqlite::Result<Vec<Chat>> {
        let mut statement = self.conn.prepare(&format!(
            "{CHAT_SELECT} WHERE archived_at_ms IS NULL ORDER BY updated_at_ms DESC, c.rowid DESC"
        ))?;
        let rows = statement.query_map([], chat)?;
        rows.collect()
    }

    /// Chat returns one chat, if it exists.
    pub fn chat(&self, id: &str) -> rusqlite::Result<Option<Chat>> {
        self.conn
            .query_row(&format!("{CHAT_SELECT} WHERE c.id = ?1"), [id], chat)
            .optional()
    }

    /// Create_chat records a new untitled chat and the name of its folder.
    #[cfg(test)]
    pub fn create_chat(
        &self,
        id: &str,
        model: &str,
        effort: &str,
        workspace: Option<&str>,
        now_ms: i64,
    ) -> rusqlite::Result<Chat> {
        self.create_chat_with_mcp(id, model, effort, workspace, now_ms, vec![])
    }

    pub fn create_chat_with_mcp(
        &self,
        id: &str,
        model: &str,
        effort: &str,
        workspace: Option<&str>,
        now_ms: i64,
        disabled: Vec<String>,
    ) -> rusqlite::Result<Chat> {
        let aliases = serde_json::to_string(&disabled).unwrap();
        self.conn.execute(
            "INSERT INTO chats (id, model, effort, workspace, created_at_ms, updated_at_ms, mcp_disabled)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)",
            params![id, model, effort, workspace, now_ms, aliases],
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
            workspace_shared: false,
            mcp_disabled: disabled,
        })
    }

    /// Fork_chat keeps the displayed conversation through one settled message, in the same
    /// row order as messages(). The new Session shares the folder, not requests or tool state.
    pub fn fork_chat(
        &mut self,
        source_id: &str,
        through_id: &str,
        id: &str,
        model: &str,
        effort: &str,
        now_ms: i64,
    ) -> rusqlite::Result<Chat> {
        let tx = self.conn.transaction()?;
        let fork = tx.query_row(
            "INSERT INTO chats (id, title, model, effort, workspace, mcp_disabled, created_at_ms, updated_at_ms)
             SELECT ?2, 'Fork of ' || coalesce(title, 'Untitled chat'), ?3, ?4, workspace, mcp_disabled, ?5, ?5
             FROM chats WHERE id = ?1 AND archived_at_ms IS NULL
             RETURNING *, workspace IS NOT NULL AS workspace_shared",
            params![source_id, id, model, effort, now_ms],
            chat,
        )?;
        let copied = tx.execute(
            "INSERT INTO messages (id, chat_id, role, text, status, reason, created_at_ms,
                attachments, sources, images, mcp_effect_unknown, fork_origin_id)
             SELECT lower(hex(randomblob(8))), ?3, role, text, status, reason, created_at_ms,
                attachments, sources, images, mcp_effect_unknown, coalesce(fork_origin_id, id)
             FROM messages WHERE chat_id = ?1 AND role IN ('user', 'assistant') AND status != 'pending'
                AND rowid <= (SELECT rowid FROM messages WHERE chat_id = ?1 AND id = ?2
                    AND role IN ('user', 'assistant') AND status != 'pending')
             ORDER BY rowid",
            params![source_id, through_id, id],
        )?;
        if copied == 0 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        tx.commit()?;
        Ok(fork)
    }

    /// The request or run ID retained in Session history, even across nested forks and
    /// deletion of the original chat. It is attribution, not a live request in this chat.
    pub fn fork_origin_id(&self, chat_id: &str, message_id: &str) -> rusqlite::Result<String> {
        self.conn.query_row(
            "SELECT coalesce(fork_origin_id, id) FROM messages WHERE chat_id = ?1 AND id = ?2",
            params![chat_id, message_id],
            |row| row.get(0),
        )
    }

    /// Disable_everywhere turns one server off in every chat that has it on.
    pub fn disable_everywhere(&self, alias: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE chats SET mcp_disabled = json_insert(mcp_disabled, '$[#]', ?1)
             WHERE NOT EXISTS (SELECT 1 FROM json_each(mcp_disabled) WHERE value = ?1)",
            [alias],
        )?;
        Ok(())
    }

    pub fn set_mcp_disabled(&self, id: &str, disabled: &[String]) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE chats SET mcp_disabled = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(disabled).unwrap()],
        )?;
        Ok(())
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

    /// Offers are ordered by admission; the caller checks which Runs are still live.
    pub fn personalization_pending(
        &self,
        chat_id: &str,
    ) -> rusqlite::Result<Vec<(String, Option<String>)>> {
        let mut query = self.conn.prepare(
            "SELECT o.reply_id, o.context FROM personalization_offers o JOIN messages m ON m.id = o.reply_id
             WHERE m.chat_id = ?1 AND m.status = 'pending' ORDER BY m.rowid DESC",
        )?;
        let rows = query.query_map([chat_id], |row| {
            let context: String = row.get(1)?;
            Ok((
                row.get(0)?,
                (context != crate::personalization::CLEARED).then_some(context),
            ))
        })?;
        rows.collect()
    }

    pub fn personalization_offer_ids(&self, chat_id: &str) -> rusqlite::Result<Vec<String>> {
        let mut query = self.conn.prepare(
            "SELECT o.reply_id FROM personalization_offers o JOIN messages m ON m.id = o.reply_id WHERE m.chat_id = ?1",
        )?;
        let rows = query.query_map([chat_id], |row| row.get(0))?;
        rows.collect()
    }

    /// After examining saved history, offers for finished Runs with no Entry can be discarded.
    pub fn cleanup_personalization_offers(&self, chat_id: &str) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM personalization_offers WHERE reply_id IN (SELECT id FROM messages WHERE chat_id = ?1 AND status != 'pending')", [chat_id])?;
        Ok(())
    }

    /// A published user Entry is durable evidence that this offer entered the Session history.
    pub fn personalization_started(&mut self, reply_id: &str) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE chats SET personalization = (SELECT CASE WHEN o.context = ?2 THEN NULL ELSE o.context END
                     FROM personalization_offers o WHERE o.reply_id = ?1),
                 personalization_seq = (SELECT rowid FROM messages WHERE id = ?1)
             WHERE id = (SELECT chat_id FROM messages WHERE id = ?1)
               AND personalization_seq < (SELECT rowid FROM messages WHERE id = ?1)
               AND EXISTS (SELECT 1 FROM personalization_offers WHERE reply_id = ?1)",
            params![reply_id, crate::personalization::CLEARED],
        )?;
        tx.execute(
            "DELETE FROM personalization_offers WHERE reply_id = ?1",
            [reply_id],
        )?;
        tx.commit()
    }

    /// Retell existing personalization, or its later clearing, after compaction.
    /// A NULL marker means no personalization is known to have been delivered;
    /// keep it unchanged rather than falsely telling the model it was cleared.
    /// Empty string forces re-delivery and is not a possible personalization context.
    pub fn invalidate_personalization(&self, chat_id: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE chats SET personalization = '' WHERE id = ?1 AND personalization IS NOT NULL",
            [chat_id],
        )?;
        Ok(())
    }

    /// Messages lists a chat's messages in the order they were added.
    pub fn messages(&self, chat_id: &str) -> rusqlite::Result<Vec<Message>> {
        let mut statement = self.conn.prepare(
            "SELECT m.*, r.notice_id IS NOT NULL AS has_coding_reply
             FROM messages m LEFT JOIN coding_replies r ON r.notice_id = m.id
             WHERE m.chat_id = ?1 ORDER BY m.rowid",
        )?;
        let rows = statement.query_map([chat_id], message)?;
        rows.map(|row| {
            row.map(|mut m| {
                decorate_message(&self.conn, &mut m);
                m
            })
        })
        .collect()
    }

    /// Turns lists what was said in one chat or, without one, in all of them, in order. Coding
    /// notices are left out: nobody said them. Never index a fork copy under its new ID:
    /// doing so could make a forgotten turn searchable again.
    pub fn turns(&self, chat_id: Option<&str>) -> rusqlite::Result<Vec<distill::Turn>> {
        let mut statement = self.conn.prepare(
            "SELECT id, chat_id, role, created_at_ms, text FROM messages
             WHERE role IN ('user', 'assistant') AND status != 'pending' AND fork_origin_id IS NULL
                AND (?1 IS NULL OR chat_id = ?1) ORDER BY rowid",
        )?;
        let rows = statement.query_map([chat_id], |row| {
            let role: String = row.get(2)?;
            let role = match role.as_str() {
                "user" => distill::Role::User,
                _ => distill::Role::Assistant,
            };
            let (id, chat, text): (String, String, String) =
                (row.get(0)?, row.get(1)?, row.get(4)?);
            Ok(distill::Turn::said(&id, &chat, role, row.get(3)?, &text))
        })?;
        rows.collect()
    }

    /// Day_start gives the first millisecond of a day written YYYY-MM-DD, or of the one after
    /// it, where this server is; None if there is no such day.
    pub fn day_start(&self, day: &str, after: bool) -> rusqlite::Result<Option<i64>> {
        self.conn.query_row(
            "SELECT CASE WHEN date(?1) = ?1 THEN unixepoch(?1, ?2, 'utc') * 1000 END",
            [day, if after { "+1 day" } else { "+0 days" }],
            |row| row.get(0),
        )
    }

    /// Day writes the day of a time where this server is, as YYYY-MM-DD.
    pub fn day(&self, at_ms: i64) -> rusqlite::Result<String> {
        self.conn.query_row(
            "SELECT date(?1 / 1000, 'unixepoch', 'localtime')",
            [at_ms],
            |row| row.get(0),
        )
    }

    /// Delete_chat removes a chat and every row about it. SQLite overwrites what it deletes, as
    /// Open asks of it, so that the text does not stay in the file.
    pub fn delete_chat(&mut self, chat_id: &str) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        // Rows go before the ones they refer to.
        const MESSAGES: &str = "(SELECT id FROM messages WHERE chat_id = ?1)";
        const JOBS: &str = "(SELECT id FROM jobs WHERE chat_id = ?1)";
        // A job of another chat may have been told of here, before a session had only one card.
        tx.execute(
            &format!(
                "UPDATE jobs SET notice_id = NULL WHERE chat_id != ?1 AND notice_id IN {MESSAGES}"
            ),
            [chat_id],
        )?;
        for (table, rows) in [
            (
                "job_pointers",
                format!("job_id IN {JOBS} OR message_id IN {MESSAGES}"),
            ),
            ("job_runs", format!("job_id IN {JOBS}")),
            ("job_history", format!("job_id IN {JOBS}")),
            ("job_questions", format!("job_id IN {JOBS}")),
            // A message's text is kept by the job it was sent to and the one that took it up.
            (
                "job_messages",
                format!("source_job IN {JOBS} OR target_job IN {JOBS}"),
            ),
            ("job_outbox", format!("chat_id = ?1 OR job_id IN {JOBS}")),
            ("jobs", "chat_id = ?1".to_owned()),
            ("widget_voice_clarifications", "chat_id = ?1".to_owned()),
            ("conversation_confirmations", "chat_id = ?1".to_owned()),
            ("coding_replies", format!("notice_id IN {MESSAGES}")),
            ("coding_notices", format!("notice_id IN {MESSAGES}")),
            ("personalization_offers", format!("reply_id IN {MESSAGES}")),
            ("messages", "chat_id = ?1".to_owned()),
            ("chats", "id = ?1".to_owned()),
        ] {
            tx.execute(&format!("DELETE FROM {table} WHERE {rows}"), [chat_id])?;
        }
        tx.commit()
    }

    /// Replying returns the ID of the reply a chat is writing now, if it is writing one.
    pub fn replying(&self, chat_id: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT id FROM messages WHERE chat_id = ?1 AND role = 'assistant' AND status = 'pending'
                 ORDER BY rowid LIMIT 1",
                [chat_id],
                |row| row.get(0),
            )
            .optional()
    }

    /// Message returns one message by ID.
    pub fn message(&self, id: &str) -> rusqlite::Result<Option<Message>> {
        find_message(&self.conn, id)
    }

    pub fn confirmation(&self, chat_id: &str, id: &str) -> rusqlite::Result<Option<Widget>> {
        self.conn
            .query_row(
                &format!("{CONFIRMATION_SELECT} WHERE c.chat_id = ?1 AND c.id = ?2"),
                [chat_id, id],
                confirmation_row,
            )
            .optional()
    }

    pub fn active_confirmation(&self, chat_id: &str) -> rusqlite::Result<Option<Widget>> {
        self.conn.query_row(
            &format!("{CONFIRMATION_SELECT} WHERE c.chat_id = ?1 AND c.state IN ('pending','submitting')"),
            [chat_id], confirmation_row,
        ).optional()
    }

    pub fn confirmation_receipt(&self, request_id: &str) -> rusqlite::Result<Option<Receipt>> {
        self.conn
            .query_row(
                &format!("{CONFIRMATION_SELECT} WHERE c.request_id = ?1"),
                [request_id],
                |row| {
                    Ok(Receipt {
                        widget: confirmation_row(row)?,
                        chat_id: row.get("chat_id")?,
                        fingerprint: row.get("request_fingerprint")?,
                        message_id: row.get("message_id")?,
                    })
                },
            )
            .optional()
    }

    /// A completed local clarification is idempotent independently of answer receipts.
    pub fn widget_clarification_receipt(
        &self,
        request_id: &str,
    ) -> rusqlite::Result<Option<(String, String)>> {
        self.conn.query_row(
            "SELECT chat_id, fingerprint FROM widget_voice_clarifications WHERE request_id = ?1",
            [request_id], |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()
    }

    /// Prior raw transcripts belong only to the current, unanswered clarification widget.
    pub fn widget_voice_context(
        &self,
        chat_id: &str,
        widget_id: &str,
    ) -> rusqlite::Result<Vec<String>> {
        let widget = self
            .active_confirmation(chat_id)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        if widget.id != widget_id || widget.kind != "widget" || widget.state != "pending" {
            return Err(rusqlite::Error::InvalidQuery);
        }
        clarification_history(&self.conn, chat_id, widget_id)
    }

    /// Preserve an unanswered question with an ordinary transcript/reply pair, without Session admission.
    pub fn insert_widget_clarification(
        &mut self,
        old: &Widget,
        user: &Message,
        reply: &Message,
        fingerprint: &str,
        history: &[String],
    ) -> rusqlite::Result<()> {
        validate_voice_history(history, &user.text)?;
        let next = reply.widget.as_ref().ok_or(rusqlite::Error::InvalidQuery)?;
        let old_spec = old.spec.as_ref().ok_or(rusqlite::Error::InvalidQuery)?;
        let next_spec = next.spec.as_ref().ok_or(rusqlite::Error::InvalidQuery)?;
        if user.id.trim().is_empty()
            || user.id.len() > 128
            || fingerprint.is_empty()
            || user.role != "user"
            || user.status != "complete"
            || user.widget.is_some()
            || user.confirmation_response.is_some()
            || reply.confirmation_response.is_some()
            || user.chat_id != reply.chat_id
            || user.id == reply.id
            || old.kind != "widget"
            || old.state != "pending"
            || old.response.is_some()
            || next.kind != "widget"
            || next.state != "pending"
            || next.id == old.id
            || next.source_call_id != old.source_call_id
            || next_spec.components != old_spec.components
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let tx = self.conn.transaction()?;
        let current = tx.query_row(
            &format!("{CONFIRMATION_SELECT} WHERE c.chat_id = ?1 AND c.id = ?2"),
            params![user.chat_id, old.id],
            confirmation_row,
        )?;
        let prior_history = clarification_history(&tx, &user.chat_id, &old.id)?;
        let cumulative_overflow = prior_history.len() + 1 > 8
            || prior_history.iter().map(String::len).sum::<usize>() + user.text.len() > 16384;
        let reset_question =
            "Please restate all your choices together, in the order I read the fields.";
        let mut reset_spec = old_spec.clone();
        reset_spec.spoken = reset_question.into();
        // A near-limit question may not fit the additional restatement wording.
        // Repeating its exact full form is also a request to restate every field,
        // but only permit that reset when the fixed wording truly cannot fit.
        let repeats_bounded_form = next_spec == old_spec
            && next.prompt == old.prompt
            && crate::widget::validate(&serde_json::to_value(&reset_spec).unwrap()).is_err();
        let bounded_reset = cumulative_overflow
            && (next_spec.spoken == reset_question || repeats_bounded_form)
            && history.len() == 1
            && history[0] == user.text;
        if current != *old || (prior_history != history[..history.len() - 1] && !bounded_reset) {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let collision: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM conversation_confirmations WHERE request_id IN (?1, ?2))
                OR EXISTS (SELECT 1 FROM widget_voice_clarifications WHERE request_id IN (?1, ?2))",
            params![user.id, reply.id],
            |row| row.get(0),
        )?;
        if collision {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let updated = tx.execute(
            "UPDATE conversation_confirmations SET state = 'stale', reason = 'superseded', revision = revision + 1
             WHERE id = ?1 AND chat_id = ?2 AND state = 'pending' AND revision = ?3
                AND EXISTS (SELECT 1 FROM chats WHERE id = ?2 AND archived_at_ms IS NULL)
                AND NOT EXISTS (SELECT 1 FROM messages WHERE chat_id = ?2 AND role = 'assistant' AND status = 'pending')
                AND message_id = (SELECT id FROM messages WHERE chat_id = ?2 AND role IN ('user','assistant') ORDER BY rowid DESC LIMIT 1)",
            params![old.id, user.chat_id, old.revision],
        )?;
        if updated != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        insert_message(&tx, user)?;
        insert_message(&tx, reply)?;
        publish_widget(&tx, reply, false, Some(old))?;
        let history = serde_json::to_string(history).map_err(|_| rusqlite::Error::InvalidQuery)?;
        tx.execute(
            "INSERT INTO widget_voice_clarifications (request_id, chat_id, old_widget_id, new_widget_id, fingerprint, history)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![user.id, user.chat_id, old.id, next.id, fingerprint, history],
        )?;
        tx.commit()
    }

    /// The durable CAS precedes Session admission. Claims and request IDs are never cleared.
    #[allow(clippy::too_many_arguments)]
    pub fn claim_confirmation(
        &mut self,
        chat_id: &str,
        id: &str,
        request_id: &str,
        value: AnswerValue,
        source: AnswerSource,
        text: &str,
        spoken: bool,
        fingerprint: &str,
    ) -> rusqlite::Result<Message> {
        self.claim_confirmation_inner(
            chat_id,
            id,
            request_id,
            value,
            source,
            text,
            spoken,
            fingerprint,
            None,
        )
    }

    /// Only internally validated model output may use this path; evidence is never HTTP input.
    #[allow(clippy::too_many_arguments)]
    pub fn claim_interpreted_confirmation(
        &mut self,
        chat_id: &str,
        id: &str,
        request_id: &str,
        value: AnswerValue,
        text: &str,
        fingerprint: &str,
        history: &[String],
    ) -> rusqlite::Result<Message> {
        self.claim_confirmation_inner(
            chat_id,
            id,
            request_id,
            value,
            AnswerSource::Voice,
            text,
            true,
            fingerprint,
            Some(history),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn claim_confirmation_inner(
        &mut self,
        chat_id: &str,
        id: &str,
        request_id: &str,
        value: AnswerValue,
        source: AnswerSource,
        text: &str,
        spoken: bool,
        fingerprint: &str,
        history: Option<&[String]>,
    ) -> rusqlite::Result<Message> {
        if request_id.trim().is_empty()
            || request_id.len() > 128
            || fingerprint.is_empty()
            || spoken != (source == AnswerSource::Voice)
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let tx = self.conn.transaction()?;
        let widget = tx.query_row(
            &format!("{CONFIRMATION_SELECT} WHERE c.chat_id = ?1 AND c.id = ?2"),
            [chat_id, id],
            confirmation_row,
        )?;
        let interpretation = if let Some(history) = history {
            let evidence = VoiceInterpretation {
                spec: widget.spec.clone().ok_or(rusqlite::Error::InvalidQuery)?,
                transcripts: history.to_vec(),
                values: value.clone(),
            };
            validate_interpretation(&widget, &value, source, text, spoken, &evidence)?;
            Some(serde_json::to_string(&evidence).map_err(|_| rusqlite::Error::InvalidQuery)?)
        } else {
            validate_submission(&widget, &value, source, text)?;
            None
        };
        let (legacy_value, answer_json) = match &value {
            AnswerValue::Fields(fields) => (None, Some(fields.to_string())),
            _ => (Some(value.as_str()), None),
        };
        let n = tx.execute(
            "UPDATE conversation_confirmations SET state = 'submitting', revision = revision + 1,
                request_id = ?3, value = ?4, source = ?5, submitted_text = ?6, spoken = ?7, request_fingerprint = ?8, answer_json = ?9, interpretation = ?10
             WHERE chat_id = ?1 AND id = ?2 AND state = 'pending'
                AND NOT EXISTS (SELECT 1 FROM messages WHERE id = ?3)
                AND NOT EXISTS (SELECT 1 FROM widget_voice_clarifications WHERE request_id = ?3)
                AND EXISTS (SELECT 1 FROM chats WHERE id = ?1 AND archived_at_ms IS NULL)
                AND NOT EXISTS (SELECT 1 FROM messages WHERE chat_id = ?1 AND role = 'assistant' AND status = 'pending')
                AND message_id = (SELECT id FROM messages WHERE chat_id = ?1 AND role IN ('user','assistant') ORDER BY rowid DESC LIMIT 1)",
            params![chat_id, id, request_id, legacy_value, source.as_str(), text, spoken, fingerprint, answer_json, interpretation],
        )?;
        if n != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        let message =
            find_message(&tx, &widget.message_id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        tx.commit()?;
        Ok(message)
    }

    pub fn close_confirmation(&mut self, id: &str, reason: &str) -> rusqlite::Result<Message> {
        let state = match reason {
            "admission_rejected" => "stale",
            "admission_unknown" => "unresolved",
            _ => return Err(rusqlite::Error::InvalidQuery),
        };
        let tx = self.conn.transaction()?;
        let n = tx.execute(
            "UPDATE conversation_confirmations SET state = ?2, reason = ?3, revision = revision + 1 WHERE id = ?1 AND state = 'submitting'",
            params![id, state, reason],
        )?;
        if n != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        let message_id: String = tx.query_row(
            "SELECT message_id FROM conversation_confirmations WHERE id = ?1",
            [id],
            |r| r.get(0),
        )?;
        let message =
            find_message(&tx, &message_id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        tx.commit()?;
        Ok(message)
    }

    pub fn stale_confirmation(
        &mut self,
        chat_id: &str,
        reason: &str,
    ) -> rusqlite::Result<Option<Message>> {
        if !matches!(reason, "superseded" | "archived" | "context_changed") {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let tx = self.conn.transaction()?;
        let id: Option<String> = tx.query_row("SELECT message_id FROM conversation_confirmations WHERE chat_id = ?1 AND state = 'pending'", [chat_id], |r| r.get(0)).optional()?;
        let Some(id) = id else {
            return Ok(None);
        };
        tx.execute("UPDATE conversation_confirmations SET state = 'stale', reason = ?2, revision = revision + 1 WHERE chat_id = ?1 AND state = 'pending'", [chat_id, reason])?;
        let message = find_message(&tx, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        tx.commit()?;
        Ok(Some(message))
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

    /// Coding_reply returns a full reply for a notice belonging to the requested chat, or to a
    /// job that has its card there.
    pub fn coding_reply(&self, chat_id: &str, notice_id: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT r.text FROM coding_replies r JOIN messages m ON m.id = r.notice_id
                 WHERE r.notice_id = ?1 AND (m.chat_id = ?2 OR EXISTS (
                    SELECT 1 FROM coding_notices n JOIN job_runs t ON t.run_id = n.run_id
                    JOIN jobs j ON j.id = t.job_id WHERE n.notice_id = ?1 AND j.chat_id = ?2))",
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

    /// Notice_context takes tracked pending notices in insertion order. A pending reply reserves
    /// its notices, a complete reply retires them, and other outcomes leave them eligible again.
    /// Legacy failure and untracked notices retain their old since-last-user behavior.
    pub fn notice_context(&self, chat_id: &str) -> rusqlite::Result<Vec<NoticeContext>> {
        let mut statement = self.conn.prepare(
            "SELECT m.id, m.text, COALESCE(n.outcome = 'completed', 0)
             FROM messages m
             LEFT JOIN coding_notices n ON n.notice_id = m.id
             LEFT JOIN messages reply ON reply.id = n.reply_id
             WHERE m.chat_id = ?1 AND m.role = 'notice' AND (
                 ((n.outcome = 'completed' OR n.durable = 1) AND COALESCE(reply.status, '') NOT IN ('pending', 'complete'))
                 OR ((n.outcome IS NULL OR (n.outcome != 'completed' AND n.durable = 0)) AND m.rowid > COALESCE(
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
        };
        let tx = self.conn.transaction()?;
        insert_message(&tx, &notice)?;
        let added = tx.execute(
            "INSERT INTO coding_notices (notice_id, session_id, instance_id, run_id, outcome, durable)
             VALUES (?1, ?2, ?3, ?4, ?5, 1)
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
        let claimed = tx
            .query_row(
                &format!("{CONFIRMATION_SELECT} WHERE c.request_id = ?1"),
                [&user.id],
                |row| {
                    Ok((
                        confirmation_row(row)?,
                        row.get::<_, String>("chat_id")?,
                        row.get::<_, String>("submitted_text")?,
                    ))
                },
            )
            .optional()?;
        if let Some((widget, chat_id, text)) = claimed {
            let response = widget
                .response
                .as_ref()
                .ok_or(rusqlite::Error::InvalidQuery)?;
            let expected = Answer {
                widget_id: widget.id.clone(),
                value: response.value.clone(),
                source: response.source,
            };
            if chat_id != user.chat_id
                || widget.state != "submitting"
                || text != user.text
                || user.role != "user"
                || reply.role != "assistant"
                || reply.chat_id != chat_id
                || user
                    .confirmation_response
                    .as_ref()
                    .is_some_and(|a| a != &expected)
            {
                return Err(rusqlite::Error::InvalidQuery);
            }
            let n = tx.execute("UPDATE conversation_confirmations SET state = 'resolved', revision = revision + 1, user_message_id = ?2, reply_message_id = ?3 WHERE id = ?1 AND state = 'submitting'",
                params![widget.id, user.id, reply.id])?;
            if n != 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
        } else if user.confirmation_response.is_some() {
            return Err(rusqlite::Error::InvalidQuery);
        }
        for id in offered {
            tx.execute(
                "UPDATE coding_notices SET reply_id = ?2 WHERE notice_id = ?1",
                params![id, reply.id],
            )?;
        }
        if let Some(context) = personal {
            tx.execute(
                "INSERT INTO personalization_offers (reply_id, context) VALUES (?1, ?2)",
                params![reply.id, context],
            )?;
        }
        tx.commit()
    }

    /// The Run ID is the assistant message's ID. The caller checks the live opening and
    /// serializes this marker with the consent decision and reply completion.
    pub fn mcp_allow_state(&self, run: &RunRef) -> rusqlite::Result<Option<(bool, bool)>> {
        self.conn
            .query_row(
                "SELECT status = 'pending', mcp_allow_unsettled FROM messages
                 WHERE id = ?1 AND chat_id = ?2 AND role = 'assistant'",
                params![run.run_id, run.session.session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
    }

    pub fn set_mcp_allow_unsettled(&self, run: &RunRef, unsettled: bool) -> rusqlite::Result<()> {
        let changed = self.conn.execute(
            "UPDATE messages SET mcp_allow_unsettled = ?3
             WHERE id = ?1 AND chat_id = ?2 AND role = 'assistant' AND status = 'pending'",
            params![run.run_id, run.session.session_id, unsettled],
        )?;
        if changed != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        Ok(())
    }

    /// Commit visible activity and its new media together, without overwriting a finished reply.
    pub fn pending_activity(
        &mut self,
        chat_id: &str,
        id: &str,
        activity: &[Action],
        images: &[crate::tool_images::Capture],
    ) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE messages SET activity = ?3 WHERE id = ?1 AND chat_id = ?2 AND role = 'assistant' AND status = 'pending'",
            params![id, chat_id, list(activity)],
        )?;
        if changed != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        for image in images {
            tx.execute(
                "INSERT INTO chat_tool_images (chat_id, id, png) VALUES (?1, ?2, ?3)",
                params![chat_id, image.id, image.png],
            )?;
        }
        tx.commit()
    }

    pub fn tool_image(&self, chat_id: &str, id: &str) -> rusqlite::Result<Option<Vec<u8>>> {
        self.conn
            .query_row(
                "SELECT png FROM chat_tool_images WHERE chat_id = ?1 AND id = ?2",
                params![chat_id, id],
                |row| row.get(0),
            )
            .optional()
    }

    /// Finish_message records a finished reply and returns the updated message. A refusal
    /// keeps its visible complete status but does not retire the notices it was offered.
    pub fn finish_message(&mut self, reply: &Message, refused: bool) -> rusqlite::Result<Message> {
        let id = &reply.id;
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE messages SET text = ?2, status = ?3, reason = ?4, sources = ?5, images = ?6,
                activity = ?7, mcp_effect_unknown = ?8, mcp_allow_unsettled = 0
             WHERE id = ?1",
            params![
                id,
                reply.text,
                reply.status,
                reply.reason,
                list(&reply.sources),
                list(&reply.images),
                list(&reply.activity),
                reply.mcp_effect_unknown
            ],
        )?;
        publish_widget(&tx, reply, refused, None)?;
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

/// Shared publication checks for model replies and atomic voice clarifications.
fn publish_widget(
    conn: &Connection,
    reply: &Message,
    refused: bool,
    previous: Option<&Widget>,
) -> rusqlite::Result<()> {
    let Some(widget) = &reply.widget else {
        return Ok(());
    };
    // A clarification may repeat the exact validated old spec/prompt when replacing
    // its question with current wording would exceed the observation limit.
    let legacy_repeat = previous.is_some_and(|old| {
        old.kind == "widget"
            && widget.spec == old.spec
            && widget.prompt == old.prompt
            && widget.source_call_id == old.source_call_id
    });
    if refused
        || reply.role != "assistant"
        || reply.status != "complete"
        || widget.message_id != reply.id
        || widget.version != 1
        || widget.revision != 1
        || widget.response.is_some()
        || widget.id.is_empty()
        || widget.source_call_id.is_empty()
        || !matches!(widget.state.as_str(), "pending" | "stale")
        || (widget.state == "pending" && widget.reason.is_some())
        || (widget.state == "stale"
            && !matches!(
                widget.reason.as_deref(),
                Some("superseded" | "archived" | "context_changed")
            ))
        || validate_question(widget).is_err()
        || (!legacy_repeat
            && widget.spec.as_ref().is_some_and(|spec| {
                serde_json::to_value(spec)
                    .ok()
                    .is_none_or(|json| crate::widget::validate(&json).is_err())
            }))
        || !confirmation::has_fallback(&reply.text, &widget.fallback())
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let owner = find_message(conn, &reply.id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    if owner.chat_id != reply.chat_id || owner.role != "assistant" {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let spec = widget
        .spec
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    conn.execute("INSERT INTO conversation_confirmations (id, chat_id, message_id, source_call_id, version, prompt, state, revision, reason, spec)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![widget.id, reply.chat_id, reply.id, widget.source_call_id, widget.version, widget.prompt, widget.state, widget.revision, widget.reason, spec])?;
    Ok(())
}

/// Old databases constrain every claimed value to yes/no and prompts to 2048 bytes.
/// Rebuild only this pre-widget table, atomically preserving receipts, foreign keys, and indexes.
/// The nullable interpretation column is added first and copied even during this legacy rebuild.
fn migrate_widget_storage(conn: &Connection) -> rusqlite::Result<()> {
    let has_spec: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('conversation_confirmations') WHERE name = 'spec')",
        [], |row| row.get(0),
    )?;
    if has_spec {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch("CREATE TABLE conversation_confirmations_widgets (
        id TEXT PRIMARY KEY NOT NULL,
        chat_id TEXT NOT NULL REFERENCES chats(id),
        message_id TEXT NOT NULL UNIQUE REFERENCES messages(id),
        source_call_id TEXT NOT NULL,
        version INTEGER NOT NULL CHECK (version = 1),
        prompt TEXT NOT NULL CHECK (length(CAST(prompt AS BLOB)) BETWEEN 1 AND 16384),
        state TEXT NOT NULL CHECK (state IN ('pending','submitting','resolved','stale','unresolved')),
        revision INTEGER NOT NULL CHECK (revision > 0),
        reason TEXT CHECK (reason IN ('superseded','archived','context_changed','admission_rejected','admission_unknown')),
        request_id TEXT UNIQUE,
        value TEXT CHECK (value IN ('yes','no')),
        source TEXT CHECK (source IN ('button','text','voice')),
        submitted_text TEXT,
        spoken INTEGER CHECK (spoken IN (0,1)),
        request_fingerprint TEXT,
        user_message_id TEXT UNIQUE REFERENCES messages(id),
        reply_message_id TEXT UNIQUE REFERENCES messages(id),
        spec TEXT,
        answer_json TEXT,
        interpretation TEXT,
        CHECK ((request_id IS NULL AND value IS NULL AND answer_json IS NULL AND source IS NULL AND submitted_text IS NULL AND spoken IS NULL AND request_fingerprint IS NULL AND user_message_id IS NULL AND reply_message_id IS NULL)
            OR (request_id IS NOT NULL AND source IS NOT NULL AND submitted_text IS NOT NULL AND spoken IS NOT NULL AND request_fingerprint IS NOT NULL
                AND ((spec IS NULL AND value IS NOT NULL AND answer_json IS NULL) OR (spec IS NOT NULL AND value IS NULL AND answer_json IS NOT NULL)))),
        CHECK (state != 'pending' OR request_id IS NULL),
        CHECK (state NOT IN ('submitting','resolved','unresolved') OR request_id IS NOT NULL),
        CHECK ((state = 'resolved' AND user_message_id IS NOT NULL AND reply_message_id IS NOT NULL)
            OR (state != 'resolved' AND user_message_id IS NULL AND reply_message_id IS NULL))
    );
    INSERT INTO conversation_confirmations_widgets
        (id,chat_id,message_id,source_call_id,version,prompt,state,revision,reason,request_id,value,source,submitted_text,spoken,request_fingerprint,user_message_id,reply_message_id,interpretation)
        SELECT id,chat_id,message_id,source_call_id,version,prompt,state,revision,reason,request_id,value,source,submitted_text,spoken,request_fingerprint,user_message_id,reply_message_id,interpretation FROM conversation_confirmations;
    DROP TABLE conversation_confirmations;
    ALTER TABLE conversation_confirmations_widgets RENAME TO conversation_confirmations;
    CREATE UNIQUE INDEX confirmation_active_chat ON conversation_confirmations(chat_id) WHERE state IN ('pending','submitting');")?;
    tx.commit()
}

fn validate_question(widget: &Widget) -> rusqlite::Result<()> {
    let valid = match &widget.spec {
        Some(spec) if widget.kind == "widget" => {
            let json = serde_json::to_value(spec).map_err(|_| rusqlite::Error::InvalidQuery)?;
            crate::widget::validate_stored(&json).is_ok_and(|canonical| canonical == *spec)
                && crate::widget::matches_fallback(spec, &widget.prompt)
        }
        None if widget.kind == "confirmation" => {
            widget.prompt.trim() == widget.prompt
                && confirmation::answer(&serde_json::json!({"prompt":widget.prompt})).ok
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(rusqlite::Error::InvalidQuery)
    }
}

fn clarification_history(
    conn: &Connection,
    chat_id: &str,
    widget_id: &str,
) -> rusqlite::Result<Vec<String>> {
    let stored: Option<(String, String, String, String, String)> = conn.query_row(
        "SELECT v.history, m.text, m.chat_id, m.role, m.status FROM widget_voice_clarifications v
         JOIN messages m ON m.id = v.request_id WHERE v.chat_id = ?1 AND v.new_widget_id = ?2",
        [chat_id, widget_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    ).optional()?;
    let Some((raw, text, owner_chat, role, status)) = stored else {
        return Ok(vec![]);
    };
    let history: Vec<String> =
        serde_json::from_str(&raw).map_err(|_| rusqlite::Error::InvalidQuery)?;
    validate_voice_history(&history, &text)?;
    if owner_chat != chat_id || role != "user" || status != "complete" {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(history)
}

/// Private provenance is persisted separately from the public response JSON.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoiceInterpretation {
    spec: crate::widget::Spec,
    transcripts: Vec<String>,
    values: AnswerValue,
}

fn validate_voice_history(history: &[String], text: &str) -> rusqlite::Result<()> {
    if history.is_empty()
        || history.len() > 8
        || history.iter().map(String::len).sum::<usize>() > 16384
        || history.last().map(String::as_str) != Some(text)
        || history.iter().any(|text| {
            text.trim().is_empty()
                || text.len() > 8192
                || text
                    .chars()
                    .any(|c| c.is_control() && c != '\n' && c != '\t')
        })
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(())
}

fn validate_interpretation(
    widget: &Widget,
    value: &AnswerValue,
    source: AnswerSource,
    text: &str,
    spoken: bool,
    evidence: &VoiceInterpretation,
) -> rusqlite::Result<()> {
    validate_question(widget)?;
    validate_voice_history(&evidence.transcripts, text)?;
    if widget.kind != "widget"
        || widget.spec.as_ref() != Some(&evidence.spec)
        || source != AnswerSource::Voice
        || !spoken
        || evidence.values != *value
        || widget
            .validate_value(value)
            .map_err(|_| rusqlite::Error::InvalidQuery)?
            != *value
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(())
}

fn validate_submission(
    widget: &Widget,
    value: &AnswerValue,
    source: AnswerSource,
    text: &str,
) -> rusqlite::Result<()> {
    let canonical = widget
        .validate_value(value)
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    if canonical != *value {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let valid = match source {
        AnswerSource::Button => match value {
            AnswerValue::Fields(_) => {
                serde_json::from_str(text)
                    .ok()
                    .and_then(|fields| widget.validate_value(&AnswerValue::Fields(fields)).ok())
                    .as_ref()
                    == Some(value)
            }
            _ => text == value.text(),
        },
        AnswerSource::Text | AnswerSource::Voice => widget.normalize(text).as_ref() == Some(value),
    };
    if valid {
        Ok(())
    } else {
        Err(rusqlite::Error::InvalidQuery)
    }
}

const CONFIRMATION_SELECT: &str = "SELECT c.*, m.role AS owner_role, m.status AS owner_status, m.chat_id AS owner_chat, m.text AS owner_text
    FROM conversation_confirmations c JOIN messages m ON m.id = c.message_id";

fn parse_answer(value: &str) -> rusqlite::Result<AnswerValue> {
    match value {
        "yes" => Ok(AnswerValue::Yes),
        "no" => Ok(AnswerValue::No),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}
fn parse_source(source: &str) -> rusqlite::Result<AnswerSource> {
    match source {
        "button" => Ok(AnswerSource::Button),
        "text" => Ok(AnswerSource::Text),
        "voice" => Ok(AnswerSource::Voice),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

/// Strict decoding never turns a damaged or future record into an actionable default.
fn confirmation_row(row: &Row) -> rusqlite::Result<Widget> {
    let state: String = row.get("state")?;
    let prompt: String = row.get("prompt")?;
    let reason: Option<String> = row.get("reason")?;
    let revision: u64 = row.get("revision")?;
    let version: u32 = row.get("version")?;
    let id: String = row.get("id")?;
    let source_call_id: String = row.get("source_call_id")?;
    let request: Option<String> = row.get("request_id")?;
    let value: Option<String> = row.get("value")?;
    let source: Option<String> = row.get("source")?;
    let text: Option<String> = row.get("submitted_text")?;
    let spoken = match row.get::<_, Option<i64>>("spoken")? {
        None => None,
        Some(0) => Some(false),
        Some(1) => Some(true),
        Some(_) => return Err(rusqlite::Error::InvalidQuery),
    };
    let fingerprint: Option<String> = row.get("request_fingerprint")?;
    let user_message_id: Option<String> = row.get("user_message_id")?;
    let reply_message_id: Option<String> = row.get("reply_message_id")?;
    let spec = row
        .get::<_, Option<String>>("spec")?
        .map(|raw| {
            let json: serde_json::Value =
                serde_json::from_str(&raw).map_err(|_| rusqlite::Error::InvalidQuery)?;
            crate::widget::validate_stored(&json).map_err(|_| rusqlite::Error::InvalidQuery)
        })
        .transpose()?;
    let answer_json: Option<String> = row.get("answer_json")?;
    let interpretation: Option<VoiceInterpretation> = row
        .get::<_, Option<String>>("interpretation")?
        .map(|raw| serde_json::from_str(&raw).map_err(|_| rusqlite::Error::InvalidQuery))
        .transpose()?;
    let mut widget = Widget {
        kind: if spec.is_some() {
            "widget"
        } else {
            "confirmation"
        }
        .into(),
        version,
        id: id.clone(),
        revision,
        prompt: prompt.clone(),
        spec,
        state: state.clone(),
        response: None,
        reason: reason.clone(),
        message_id: row.get("message_id")?,
        source_call_id: source_call_id.clone(),
    };
    validate_question(&widget)?;
    if version != 1
        || revision == 0
        || id.is_empty()
        || source_call_id.is_empty()
        || row.get::<_, String>("owner_role")? != "assistant"
        || row.get::<_, String>("owner_status")? != "complete"
        || row.get::<_, String>("owner_chat")? != row.get::<_, String>("chat_id")?
        || !confirmation::has_fallback(&row.get::<_, String>("owner_text")?, &widget.fallback())
        || !matches!(
            state.as_str(),
            "pending" | "submitting" | "resolved" | "stale" | "unresolved"
        )
        || reason.as_deref().is_some_and(|r| {
            !matches!(
                r,
                "superseded"
                    | "archived"
                    | "context_changed"
                    | "admission_rejected"
                    | "admission_unknown"
            )
        })
        || (matches!(state.as_str(), "pending" | "submitting" | "resolved") && reason.is_some())
        || (state == "unresolved" && reason.as_deref() != Some("admission_unknown"))
        || (state == "stale" && reason.is_none())
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let response = if let Some(request_id) = request {
        let value = match (&widget.spec, value.as_deref(), answer_json.as_deref()) {
            (None, Some(value), None) => parse_answer(value)?,
            (Some(_), None, Some(fields)) => {
                let fields =
                    serde_json::from_str(fields).map_err(|_| rusqlite::Error::InvalidQuery)?;
                AnswerValue::Fields(fields)
            }
            _ => return Err(rusqlite::Error::InvalidQuery),
        };
        let source = parse_source(source.as_deref().ok_or(rusqlite::Error::InvalidQuery)?)?;
        if request_id.trim().is_empty()
            || request_id.len() > 128
            || state == "pending"
            || text.as_deref().is_none_or(|text| match &interpretation {
                Some(evidence) => validate_interpretation(
                    &widget,
                    &value,
                    source,
                    text,
                    spoken == Some(true),
                    evidence,
                )
                .is_err(),
                None => validate_submission(&widget, &value, source, text).is_err(),
            })
            || spoken != Some(source == AnswerSource::Voice)
            || fingerprint.as_deref().is_none_or(str::is_empty)
            || (state == "resolved"
                && (user_message_id.as_deref() != Some(&request_id) || reply_message_id.is_none()))
            || (state != "resolved" && (user_message_id.is_some() || reply_message_id.is_some()))
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
        Some(Response {
            request_id,
            value,
            source,
            user_message_id,
            reply_message_id,
        })
    } else {
        if !matches!(state.as_str(), "pending" | "stale")
            || value.is_some()
            || answer_json.is_some()
            || interpretation.is_some()
            || source.is_some()
            || text.is_some()
            || spoken.is_some()
            || fingerprint.is_some()
            || user_message_id.is_some()
            || reply_message_id.is_some()
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
        None
    };
    widget.response = response;
    Ok(widget)
}

fn decorate_message(conn: &Connection, message: &mut Message) {
    if !matches!(message.role.as_str(), "assistant" | "user") {
        return;
    }
    let column = if message.role == "assistant" {
        "message_id"
    } else {
        "user_message_id"
    };
    let widget = conn
        .query_row(
            &format!("{CONFIRMATION_SELECT} WHERE c.{column} = ?1"),
            [&message.id],
            confirmation_row,
        )
        .optional();
    match widget {
        Ok(Some(widget)) if message.role == "assistant" => message.widget = Some(widget),
        Ok(Some(widget)) => {
            if let Some(response) = widget.response {
                message.confirmation_response = Some(Answer {
                    widget_id: widget.id,
                    value: response.value,
                    source: response.source,
                });
            }
        }
        Ok(None) => {}
        Err(error) => eprintln!("covalent: disabling unreadable confirmation metadata: {error}"),
    }
}

/// Insert_message appends a row and marks its chat as active within the caller's transaction.
fn insert_message(conn: &Connection, m: &Message) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO messages (id, chat_id, role, text, status, reason, created_at_ms,
            attachments, mcp_effect_unknown)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            m.id,
            m.chat_id,
            m.role,
            m.text,
            m.status,
            m.reason,
            m.created_at_ms,
            list(&m.attachments),
            m.mcp_effect_unknown
        ],
    )?;
    conn.execute(
        "UPDATE chats SET updated_at_ms = ?2 WHERE id = ?1",
        params![m.chat_id, m.created_at_ms],
    )?;
    Ok(())
}

fn chat(row: &Row) -> rusqlite::Result<Chat> {
    // Never silently re-enable servers if the saved selection is corrupt.
    let index = row.as_ref().column_index("mcp_disabled")?;
    let mcp_disabled = serde_json::from_str(&row.get::<_, String>(index)?).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(Chat {
        mcp_disabled,
        id: row.get("id")?,
        title: row.get("title")?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
        model: row.get("model")?,
        effort: row.get("effort")?,
        archived_at_ms: row.get("archived_at_ms")?,
        workspace: row.get("workspace")?,
        workspace_shared: row.get("workspace_shared")?,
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
    .map(|m| {
        m.map(|mut m| {
            decorate_message(conn, &mut m);
            m
        })
    })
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
        mcp_effect_unknown: row.get("mcp_effect_unknown")?,
        attachments: column(row, "attachments")?,
        has_coding_reply: row.get("has_coding_reply")?,
        widget: None,
        confirmation_response: None,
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
            mcp_effect_unknown: false,
            attachments: vec![],
            has_coding_reply: false,
            widget: None,
            confirmation_response: None,
        }
    }

    fn question(store: &mut Store, id: &str) -> Message {
        let mut message = reply(id, "pending");
        store.insert_message(&message).unwrap();
        message.status = "complete".into();
        message.text = confirmation::fallback("Question?");
        message.widget = Some(Widget {
            kind: "confirmation".into(),
            version: 1,
            id: format!("widget-{id}"),
            revision: 1,
            prompt: "Question?".into(),
            spec: None,
            state: "pending".into(),
            response: None,
            reason: None,
            message_id: id.into(),
            source_call_id: format!("call-{id}"),
        });
        store.finish_message(&message, false).unwrap()
    }

    fn claim(store: &mut Store, widget: &str, request: &str) -> rusqlite::Result<Message> {
        store.claim_confirmation(
            "c",
            widget,
            request,
            AnswerValue::Yes,
            AnswerSource::Button,
            "Yes",
            false,
            "fingerprint",
        )
    }

    fn generic_question(store: &mut Store, id: &str) -> Message {
        let spec = crate::widget::validate(&serde_json::json!({
            "spoken":"Choose a format.", "components":[{
                "type":"single_choice", "id":"length", "label":"Length",
                "options":[{"value":"short","label":"Short"},{"value":"long","label":"Long"}]
            }]
        }))
        .unwrap();
        let mut message = reply(id, "pending");
        store.insert_message(&message).unwrap();
        message.status = "complete".into();
        message.text = crate::widget::fallback(&spec);
        message.widget = Some(Widget {
            kind: "widget".into(),
            version: 1,
            id: format!("widget-{id}"),
            revision: 1,
            prompt: message.text.clone(),
            spec: Some(spec),
            state: "pending".into(),
            response: None,
            reason: None,
            message_id: id.into(),
            source_call_id: format!("call-{id}"),
        });
        store.finish_message(&message, false).unwrap()
    }

    fn generic_claim(store: &mut Store, source: AnswerSource) -> rusqlite::Result<Message> {
        let value = AnswerValue::Fields(serde_json::json!({"length":"short"}));
        let text = if source == AnswerSource::Button {
            value.text()
        } else {
            "SHORT!".into()
        };
        store.claim_confirmation(
            "c",
            "widget-question",
            "answer",
            value,
            source,
            &text,
            source == AnswerSource::Voice,
            "generic-fingerprint",
        )
    }

    fn clarification_pair(
        old: &Widget,
        request: &str,
        response: &str,
        text: &str,
    ) -> (Message, Message) {
        let mut user = reply(request, "complete");
        user.role = "user".into();
        user.text = text.into();
        let mut assistant = reply(response, "complete");
        let mut widget = old.clone();
        widget.id = format!("widget-{response}");
        widget.message_id = response.into();
        widget.revision = 1;
        widget.spec.as_mut().unwrap().spoken = "Which length would you like?".into();
        widget.prompt = crate::widget::fallback(widget.spec.as_ref().unwrap());
        assistant.text = widget.fallback();
        assistant.widget = Some(widget);
        (user, assistant)
    }

    #[test]
    fn interpreted_voice_persists_canonical_answer_and_raw_transcript_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        generic_question(&mut store, "question");
        let value = AnswerValue::Fields(serde_json::json!({"length":"short"}));
        let text = "Keep it brief, please.";
        assert!(store
            .claim_confirmation(
                "c",
                "widget-question",
                "answer",
                value.clone(),
                AnswerSource::Voice,
                text,
                true,
                "fp"
            )
            .is_err());
        let claimed = store
            .claim_interpreted_confirmation(
                "c",
                "widget-question",
                "answer",
                value.clone(),
                text,
                "fp",
                &[text.into()],
            )
            .unwrap();
        assert_eq!(claimed.widget.unwrap().response.unwrap().value, value);
        let raw: String = store
            .conn
            .query_row(
                "SELECT interpretation FROM conversation_confirmations",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let evidence: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(evidence["transcripts"], serde_json::json!([text]));
        assert_eq!(evidence["values"], serde_json::json!({"length":"short"}));
        let mut user = reply("answer", "complete");
        user.role = "user".into();
        user.text = text.into();
        store
            .insert_turn(&user, &reply("continuation", "pending"), None, &[])
            .unwrap();
        drop(store);
        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            let receipt = store.confirmation_receipt("answer").unwrap().unwrap();
            assert_eq!(receipt.widget.state, "resolved");
            let response = receipt.widget.response.as_ref().unwrap();
            assert_eq!(response.value, value);
            assert_eq!(response.source, AnswerSource::Voice);
            let wire = serde_json::to_value(&receipt.widget).unwrap();
            assert!(wire.get("interpretation").is_none());
            assert_eq!(wire["response"]["source"], "voice");
            let user = store.message("answer").unwrap().unwrap();
            assert_eq!(user.text, text);
            assert_eq!(user.confirmation_response.unwrap().value, value);
            let reopened: String = store
                .conn
                .query_row(
                    "SELECT interpretation FROM conversation_confirmations",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(reopened, raw);
        }
    }

    #[test]
    fn interpretation_rejects_bad_history_values_and_legacy_questions_without_claiming() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        generic_question(&mut store, "question");
        let valid = AnswerValue::Fields(serde_json::json!({"length":"short"}));
        let text = "Keep it brief.";
        for history in [
            vec![],
            vec!["other".into()],
            vec!["\0".into(), text.into()],
            vec!["x".repeat(8193), text.into()],
            vec!["x".repeat(8192), "y".repeat(8192), text.into()],
            vec![text.into(); 9],
        ] {
            assert!(store
                .claim_interpreted_confirmation(
                    "c",
                    "widget-question",
                    "answer",
                    valid.clone(),
                    text,
                    "fp",
                    &history
                )
                .is_err());
        }
        for value in [
            AnswerValue::Yes,
            AnswerValue::Fields(serde_json::json!({})),
            AnswerValue::Fields(serde_json::json!({"length":"unknown"})),
            AnswerValue::Fields(serde_json::json!({"length":"short","extra":"x"})),
        ] {
            assert!(store
                .claim_interpreted_confirmation(
                    "c",
                    "widget-question",
                    "answer",
                    value,
                    text,
                    "fp",
                    &[text.into()]
                )
                .is_err());
        }
        assert_eq!(
            store.active_confirmation("c").unwrap().unwrap().state,
            "pending"
        );
        store.stale_confirmation("c", "superseded").unwrap();
        question(&mut store, "legacy");
        assert!(store
            .claim_interpreted_confirmation(
                "c",
                "widget-legacy",
                "answer",
                AnswerValue::Yes,
                "Yes",
                "fp",
                &["Yes".into()]
            )
            .is_err());
    }

    #[test]
    fn interpreted_receipts_fail_closed_on_changed_provenance_or_question() {
        for case in 0..11 {
            let mut store = Store::open(Path::new(":memory:")).unwrap();
            store.create_chat("c", "m", "", None, 1).unwrap();
            generic_question(&mut store, "question");
            let text = "Keep it brief.";
            store
                .claim_interpreted_confirmation(
                    "c",
                    "widget-question",
                    "answer",
                    AnswerValue::Fields(serde_json::json!({"length":"short"})),
                    text,
                    "fp",
                    &[text.into()],
                )
                .unwrap();
            let raw: String = store
                .conn
                .query_row(
                    "SELECT interpretation FROM conversation_confirmations",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            let mut evidence: serde_json::Value = serde_json::from_str(&raw).unwrap();
            match case {
                0 => {
                    store
                        .conn
                        .execute("UPDATE conversation_confirmations SET source = 'text'", [])
                        .unwrap();
                }
                1 => {
                    store
                        .conn
                        .execute("UPDATE conversation_confirmations SET spoken = 0", [])
                        .unwrap();
                }
                2 => {
                    store
                        .conn
                        .execute(
                            "UPDATE conversation_confirmations SET submitted_text = 'Other'",
                            [],
                        )
                        .unwrap();
                }
                3 => {
                    store.conn.execute("UPDATE conversation_confirmations SET answer_json = '{\"length\":\"long\"}'", []).unwrap();
                }
                4 => evidence["spec"]["spoken"] = serde_json::json!("Different question"),
                5 => evidence["values"] = serde_json::json!({"length":"long"}),
                6 => evidence["transcripts"] = serde_json::json!(["Different transcript"]),
                7 => evidence["transcripts"] = serde_json::json!(["\u{0000}", text]),
                8 => evidence["extra"] = serde_json::json!(true),
                9 => {
                    store
                        .conn
                        .execute(
                            "UPDATE conversation_confirmations SET interpretation = NULL",
                            [],
                        )
                        .unwrap();
                }
                _ => {
                    store
                        .conn
                        .execute(
                            "UPDATE conversation_confirmations SET prompt = 'Changed'",
                            [],
                        )
                        .unwrap();
                }
            }
            if (4..=8).contains(&case) {
                store
                    .conn
                    .execute(
                        "UPDATE conversation_confirmations SET interpretation = ?1",
                        [evidence.to_string()],
                    )
                    .unwrap();
            }
            assert!(store.confirmation_receipt("answer").is_err(), "case {case}");
            assert!(store.message("question").unwrap().unwrap().widget.is_none());
        }
    }

    #[test]
    fn interpretation_migration_adds_column_to_existing_generic_database_and_recovers_claim() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        generic_question(&mut store, "question");
        store
            .conn
            .execute_batch("ALTER TABLE conversation_confirmations DROP COLUMN interpretation;")
            .unwrap();
        drop(store);
        let mut store = Store::open(&path).unwrap();
        let text = "Keep it brief.";
        store
            .claim_interpreted_confirmation(
                "c",
                "widget-question",
                "answer",
                AnswerValue::Fields(serde_json::json!({"length":"short"})),
                text,
                "fp",
                &[text.into()],
            )
            .unwrap();
        drop(store);
        let mut store = Store::open(&path).unwrap();
        let receipt = store.confirmation_receipt("answer").unwrap().unwrap();
        assert_eq!(receipt.widget.state, "unresolved");
        assert_eq!(receipt.widget.reason.as_deref(), Some("admission_unknown"));
        assert!(store
            .claim_interpreted_confirmation(
                "c",
                "widget-question",
                "new",
                AnswerValue::Fields(serde_json::json!({"length":"short"})),
                text,
                "fp",
                &[text.into()]
            )
            .is_err());
    }

    #[test]
    fn legacy_generic_fallback_migrates_pending_claims_and_replays_resolved_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        let widget = generic_question(&mut store, "question").widget.unwrap();
        let legacy = crate::widget::legacy_fallback(widget.spec.as_ref().unwrap());
        let current = crate::widget::fallback(widget.spec.as_ref().unwrap());
        store
            .conn
            .execute(
                "UPDATE conversation_confirmations SET prompt = ?1",
                [&legacy],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE messages SET text = ?1 WHERE id = 'question'",
                [&legacy],
            )
            .unwrap();
        // Simulate the generic-widget database from before interpretation evidence existed.
        store
            .conn
            .execute_batch("ALTER TABLE conversation_confirmations DROP COLUMN interpretation;")
            .unwrap();
        drop(store);
        let mut store = Store::open(&path).unwrap();
        let old = store.active_confirmation("c").unwrap().unwrap();
        assert_eq!(old.prompt, legacy);
        assert_eq!(old.fallback(), legacy);
        assert_eq!(
            store.message("question").unwrap().unwrap().widget,
            Some(old.clone())
        );
        let value = AnswerValue::Fields(serde_json::json!({"length":"short"}));
        store
            .claim_confirmation(
                "c",
                &old.id,
                "answer",
                value.clone(),
                AnswerSource::Button,
                &value.text(),
                false,
                "fp",
            )
            .unwrap();
        let mut user = reply("answer", "complete");
        user.role = "user".into();
        user.text = value.text();
        store
            .insert_turn(&user, &reply("continuation", "pending"), None, &[])
            .unwrap();
        drop(store);
        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            let receipt = store.confirmation_receipt("answer").unwrap().unwrap();
            assert_eq!(receipt.widget.state, "resolved");
            assert_eq!(receipt.widget.prompt, legacy);
            assert_eq!(receipt.fingerprint, "fp");
            assert_eq!(receipt.widget.response.unwrap().value, value);
            assert_eq!(store.message("question").unwrap().unwrap().text, legacy);
            assert_eq!(
                store
                    .message("answer")
                    .unwrap()
                    .unwrap()
                    .confirmation_response
                    .unwrap()
                    .value,
                value
            );
        }
        // Both wordings are valid, but they must never be mixed within one durable record.
        assert_ne!(current, legacy);
        let store = Store::open(&path).unwrap();
        store
            .conn
            .execute(
                "UPDATE messages SET text = ?1 WHERE id = 'question'",
                [&current],
            )
            .unwrap();
        assert!(store.confirmation_receipt("answer").is_err());
        assert!(store.message("question").unwrap().unwrap().widget.is_none());
    }

    #[test]
    fn legacy_comma_list_voice_receipt_keeps_its_meaning_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        let original = generic_question(&mut store, "question").widget.unwrap();
        let raw = serde_json::json!({"spoken":"Which colors?", "components":[{
            "type":"multi_choice", "id":"color", "label":"Color", "options":[
                {"value":"red", "label":"Red"}, {"value":"blue", "label":"Blue"},
                {"value":"both", "label":"Red, Blue"}
            ]
        }]});
        let spec = crate::widget::validate(&raw).unwrap();
        let legacy = crate::widget::legacy_fallback(&spec);
        store
            .conn
            .execute(
                "UPDATE conversation_confirmations SET spec = ?1, prompt = ?2 WHERE id = ?3",
                params![raw.to_string(), legacy, original.id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE messages SET text = ?1 WHERE id = 'question'",
                [&legacy],
            )
            .unwrap();
        let value = AnswerValue::Fields(serde_json::json!({"color":["red", "blue"]}));
        assert_eq!(
            store
                .active_confirmation("c")
                .unwrap()
                .unwrap()
                .normalize("red, blue"),
            Some(value.clone())
        );
        store
            .claim_confirmation(
                "c",
                &original.id,
                "answer",
                value.clone(),
                AnswerSource::Voice,
                "red, blue",
                true,
                "comma-list-fingerprint",
            )
            .unwrap();
        let mut user = reply("answer", "complete");
        user.role = "user".into();
        user.text = "red, blue".into();
        store
            .insert_turn(&user, &reply("continuation", "pending"), None, &[])
            .unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        let receipt = store.confirmation_receipt("answer").unwrap().unwrap();
        assert_eq!(receipt.widget.state, "resolved");
        assert_eq!(receipt.widget.response.unwrap().value, value);
        assert_eq!(receipt.fingerprint, "comma-list-fingerprint");
        assert!(store.message("question").unwrap().unwrap().widget.is_some());
        assert_eq!(
            store
                .message("answer")
                .unwrap()
                .unwrap()
                .confirmation_response
                .unwrap()
                .value,
            value
        );
    }

    #[test]
    fn legacy_fallback_near_byte_limit_remains_readable_when_current_wording_exceeds_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        generic_question(&mut store, "question");
        let components: Vec<_> = (0..12)
            .map(|index| {
                serde_json::json!({
                    "type":"text_input", "id":format!("field{index}"),
                    "label":format!("Field {index} {}", "x".repeat(90))
                })
            })
            .collect();
        let json = serde_json::json!({"spoken":"q".repeat(2048), "components":components});
        let spec = crate::widget::validate_stored(&json).unwrap();
        assert!(crate::widget::validate(&json).is_err());
        let legacy = crate::widget::legacy_fallback(&spec);
        store
            .conn
            .execute(
                "UPDATE conversation_confirmations SET spec = ?1, prompt = ?2",
                params![serde_json::to_string(&spec).unwrap(), legacy],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE messages SET text = ?1 WHERE id = 'question'",
                [&legacy],
            )
            .unwrap();
        drop(store);
        let mut store = Store::open(&path).unwrap();
        let old = store.active_confirmation("c").unwrap().unwrap();
        assert_eq!(old.prompt, legacy);
        assert!(store.message("question").unwrap().unwrap().widget.is_some());
        let (user, mut repeated) = clarification_pair(
            &old,
            "clarify",
            "clarifying",
            "Please repeat those choices.",
        );
        let next = repeated.widget.as_mut().unwrap();
        next.spec = old.spec.clone();
        next.prompt = old.prompt.clone();
        repeated.text = old.prompt.clone();
        // The legacy exception permits an exact repeat, never arbitrary changed
        // oversized wording that only happens to retain the same components.
        let mut changed = repeated.clone();
        let next = changed.widget.as_mut().unwrap();
        next.spec.as_mut().unwrap().spoken = "r".repeat(2048);
        next.prompt = crate::widget::legacy_fallback(next.spec.as_ref().unwrap());
        changed.text = next.prompt.clone();
        assert!(store
            .insert_widget_clarification(&old, &user, &changed, "changed", &[user.text.clone()])
            .is_err());
        assert_eq!(store.active_confirmation("c").unwrap().unwrap(), old);
        store
            .insert_widget_clarification(&old, &user, &repeated, "repeat", &[user.text.clone()])
            .unwrap();
        let stale = store.confirmation("c", &old.id).unwrap().unwrap();
        assert_eq!(stale.state, "stale");
        assert!(stale.response.is_none());
        drop(store);
        let mut store = Store::open(&path).unwrap();
        let old = store.active_confirmation("c").unwrap().unwrap();
        assert_eq!(old.prompt, legacy);
        assert_eq!(old.spec, Some(spec));
        assert_eq!(
            store.widget_voice_context("c", &old.id).unwrap(),
            vec![user.text]
        );
        let values: serde_json::Map<_, _> = (0..12)
            .map(|index| (format!("field{index}"), serde_json::json!("answer")))
            .collect();
        let value = AnswerValue::Fields(serde_json::Value::Object(values));
        store
            .claim_confirmation(
                "c",
                &old.id,
                "answer",
                value.clone(),
                AnswerSource::Button,
                &value.text(),
                false,
                "fp",
            )
            .unwrap();
        let mut user = reply("answer", "complete");
        user.role = "user".into();
        user.text = value.text();
        store
            .insert_turn(&user, &reply("continuation", "pending"), None, &[])
            .unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        let receipt = store.confirmation_receipt("answer").unwrap().unwrap();
        assert_eq!(receipt.widget.prompt, legacy);
        assert_eq!(receipt.widget.state, "resolved");
        assert_eq!(receipt.widget.response.unwrap().value, value);
    }

    #[test]
    fn legacy_pending_fallback_can_be_clarified_into_current_wording_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        let widget = generic_question(&mut store, "question").widget.unwrap();
        let legacy = crate::widget::legacy_fallback(widget.spec.as_ref().unwrap());
        store
            .conn
            .execute(
                "UPDATE conversation_confirmations SET prompt = ?1",
                [&legacy],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE messages SET text = ?1 WHERE id = 'question'",
                [&legacy],
            )
            .unwrap();
        drop(store);
        let mut store = Store::open(&path).unwrap();
        let old = store.active_confirmation("c").unwrap().unwrap();
        let (user, assistant) =
            clarification_pair(&old, "clarify", "clarifying", "Make it readable.");
        let expected =
            crate::widget::fallback(assistant.widget.as_ref().unwrap().spec.as_ref().unwrap());
        assert_eq!(assistant.widget.as_ref().unwrap().prompt, expected);
        store
            .insert_widget_clarification(&old, &user, &assistant, "fp", &[user.text.clone()])
            .unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        let previous = store.confirmation("c", &old.id).unwrap().unwrap();
        assert_eq!(previous.prompt, legacy);
        assert_eq!(previous.state, "stale");
        assert_eq!(previous.reason.as_deref(), Some("superseded"));
        let pending = store.active_confirmation("c").unwrap().unwrap();
        assert_eq!(pending.prompt, expected);
        assert_eq!(
            pending.spec.as_ref().unwrap().components,
            old.spec.as_ref().unwrap().components
        );
        assert_eq!(
            store.widget_voice_context("c", &pending.id).unwrap(),
            vec![user.text]
        );
    }

    #[test]
    fn clarification_atomically_preserves_question_receipt_context_and_next_click() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        let old = generic_question(&mut store, "question").widget.unwrap();
        assert!(store.widget_voice_context("c", &old.id).unwrap().is_empty());
        let (user, assistant) =
            clarification_pair(&old, "clarify", "clarifying", "I want something readable.");
        let history = vec![user.text.clone()];
        store
            .insert_widget_clarification(&old, &user, &assistant, "fp", &history)
            .unwrap();
        assert!(store
            .insert_widget_clarification(&old, &user, &assistant, "fp", &history)
            .is_err());
        assert_eq!(
            store.widget_clarification_receipt("clarify").unwrap(),
            Some(("c".into(), "fp".into()))
        );
        assert!(store.confirmation_receipt("clarify").unwrap().is_none());
        let stale = store.confirmation("c", &old.id).unwrap().unwrap();
        assert_eq!(stale.state, "stale");
        assert_eq!(stale.reason.as_deref(), Some("superseded"));
        assert_eq!(stale.revision, 2);
        assert!(stale.response.is_none());
        assert!(store.widget_voice_context("c", &old.id).is_err());
        let messages = store.messages("c").unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[1].id, user.id);
        assert!(messages[1].confirmation_response.is_none());
        assert_eq!(messages[2].widget, assistant.widget);
        let next = store.active_confirmation("c").unwrap().unwrap();
        assert_eq!(
            next.spec.as_ref().unwrap().components,
            old.spec.as_ref().unwrap().components
        );
        assert_eq!(next.revision, 1);
        drop(store);
        let mut store = Store::open(&path).unwrap();
        assert_eq!(store.widget_voice_context("c", &next.id).unwrap(), history);
        assert_eq!(
            store.widget_clarification_receipt("clarify").unwrap(),
            Some(("c".into(), "fp".into()))
        );
        let value = AnswerValue::Fields(serde_json::json!({"length":"short"}));
        assert!(store
            .claim_confirmation(
                "c",
                &old.id,
                "answer",
                value.clone(),
                AnswerSource::Button,
                &value.text(),
                false,
                "click"
            )
            .is_err());
        store
            .claim_confirmation(
                "c",
                &next.id,
                "answer",
                value.clone(),
                AnswerSource::Button,
                &value.text(),
                false,
                "click",
            )
            .unwrap();
        let mut answer = reply("answer", "complete");
        answer.role = "user".into();
        answer.text = value.text();
        store
            .insert_turn(&answer, &reply("continuation", "pending"), None, &[])
            .unwrap();
        assert_eq!(
            store
                .message("answer")
                .unwrap()
                .unwrap()
                .confirmation_response
                .unwrap()
                .value,
            value
        );
    }

    #[test]
    fn clarification_carries_cumulative_raw_context_to_later_interpretation() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        let old = generic_question(&mut store, "question").widget.unwrap();
        let (user, assistant) =
            clarification_pair(&old, "clarify1", "clarifying1", "Make it readable.");
        store
            .insert_widget_clarification(&old, &user, &assistant, "fp1", &[user.text.clone()])
            .unwrap();
        let old = store.active_confirmation("c").unwrap().unwrap();
        let (user2, assistant2) =
            clarification_pair(&old, "clarify2", "clarifying2", "Not the long version.");
        assert!(store
            .insert_widget_clarification(&old, &user2, &assistant2, "fp2", &[user2.text.clone()])
            .is_err());
        let mut history = store.widget_voice_context("c", &old.id).unwrap();
        history.push(user2.text.clone());
        store
            .insert_widget_clarification(&old, &user2, &assistant2, "fp2", &history)
            .unwrap();
        let next = store.active_confirmation("c").unwrap().unwrap();
        assert_eq!(store.widget_voice_context("c", &next.id).unwrap(), history);
        history.push("Yes, keep it brief.".into());
        store
            .claim_interpreted_confirmation(
                "c",
                &next.id,
                "answer",
                AnswerValue::Fields(serde_json::json!({"length":"short"})),
                history.last().unwrap(),
                "fp3",
                &history,
            )
            .unwrap();
        assert_eq!(
            store
                .confirmation_receipt("answer")
                .unwrap()
                .unwrap()
                .widget
                .response
                .unwrap()
                .source,
            AnswerSource::Voice
        );
    }

    #[test]
    fn clarification_history_reset_requires_actual_overflow_and_exact_restatement_question() {
        let reset_question =
            "Please restate all your choices together, in the order I read the fields.";
        for (prior, overflow) in [
            (vec!["partial".into(); 8], true),
            (vec!["partial".into(); 7], false),
            (vec!["x".repeat(8192), "y".repeat(8192)], true),
            (vec!["x".repeat(8192), "y".repeat(8191)], false),
        ] {
            let mut store = Store::open(Path::new(":memory:")).unwrap();
            store.create_chat("c", "m", "", None, 1).unwrap();
            generic_question(&mut store, "question");
            let mut accumulated = Vec::new();
            for (index, text) in prior.iter().enumerate() {
                let old = store.active_confirmation("c").unwrap().unwrap();
                let (user, assistant) = clarification_pair(
                    &old,
                    &format!("clarify-{index}"),
                    &format!("clarifying-{index}"),
                    text,
                );
                accumulated.push(text.clone());
                store
                    .insert_widget_clarification(&old, &user, &assistant, "prior", &accumulated)
                    .unwrap();
            }
            let old = store.active_confirmation("c").unwrap().unwrap();
            let (user, mut assistant) = clarification_pair(&old, "reset", "resetting", "z");
            let singleton = vec![user.text.clone()];
            // Overflow alone never authorizes a model-generated or paraphrased reset question.
            assert!(store
                .insert_widget_clarification(&old, &user, &assistant, "reset", &singleton)
                .is_err());
            let next = assistant.widget.as_mut().unwrap();
            next.spec.as_mut().unwrap().spoken = reset_question.into();
            next.prompt = crate::widget::fallback(next.spec.as_ref().unwrap());
            assistant.text = next.prompt.clone();
            // A reset cannot retain an arbitrary subset of the old context either.
            assert!(store
                .insert_widget_clarification(
                    &old,
                    &user,
                    &assistant,
                    "reset",
                    &["discarded subset".into(), user.text.clone()]
                )
                .is_err());
            let result =
                store.insert_widget_clarification(&old, &user, &assistant, "reset", &singleton);
            if overflow {
                result.unwrap();
                let next = store.active_confirmation("c").unwrap().unwrap();
                assert_eq!(
                    store.widget_voice_context("c", &next.id).unwrap(),
                    singleton
                );
                assert_eq!(
                    store.confirmation("c", &old.id).unwrap().unwrap().state,
                    "stale"
                );
                assert_eq!(
                    store.widget_clarification_receipt("reset").unwrap(),
                    Some(("c".into(), "reset".into()))
                );
                // The next turn can grow context normally instead of remaining permanently full.
                let (user, assistant) = clarification_pair(
                    &next,
                    "after-reset",
                    "after-reset-reply",
                    "Now make it brief.",
                );
                let history = vec!["z".into(), user.text.clone()];
                store
                    .insert_widget_clarification(&next, &user, &assistant, "next", &history)
                    .unwrap();
                let active = store.active_confirmation("c").unwrap().unwrap();
                assert_eq!(
                    store.widget_voice_context("c", &active.id).unwrap(),
                    history
                );
            } else {
                assert!(result.is_err());
                assert_eq!(store.active_confirmation("c").unwrap().unwrap(), old);
                assert!(store
                    .widget_clarification_receipt("reset")
                    .unwrap()
                    .is_none());
                // Exactly eight transcripts or 16384 bytes remain valid without resetting.
                accumulated.push(user.text.clone());
                store
                    .insert_widget_clarification(&old, &user, &assistant, "full", &accumulated)
                    .unwrap();
                let active = store.active_confirmation("c").unwrap().unwrap();
                assert_eq!(
                    store.widget_voice_context("c", &active.id).unwrap(),
                    accumulated
                );
            }
        }
    }

    #[test]
    fn clarification_failures_roll_back_pair_and_supersession() {
        for case in 0..10 {
            let mut store = Store::open(Path::new(":memory:")).unwrap();
            store.create_chat("c", "m", "", None, 1).unwrap();
            if case == 8 {
                generic_question(&mut store, "prior");
                store
                    .claim_confirmation(
                        "c",
                        "widget-prior",
                        "clarify",
                        AnswerValue::Fields(serde_json::json!({"length":"short"})),
                        AnswerSource::Button,
                        "{\"length\":\"short\"}",
                        false,
                        "prior",
                    )
                    .unwrap();
                store
                    .close_confirmation("widget-prior", "admission_rejected")
                    .unwrap();
            }
            let old = generic_question(&mut store, "question").widget.unwrap();
            let (mut user, mut assistant) =
                clarification_pair(&old, "clarify", "clarifying", "Maybe something else.");
            let mut submitted_old = old.clone();
            match case {
                0 => store.insert_message(&reply("busy", "pending")).unwrap(),
                1 => {
                    store
                        .conn
                        .execute("UPDATE chats SET archived_at_ms = 2", [])
                        .unwrap();
                }
                2 => submitted_old.revision += 1,
                3 => assistant
                    .widget
                    .as_mut()
                    .unwrap()
                    .spec
                    .as_mut()
                    .unwrap()
                    .components
                    .clear(),
                4 => assistant.text = "Not the fallback".into(),
                5 => assistant.id = "question".into(),
                6 => assistant.widget.as_mut().unwrap().source_call_id = "untrusted".into(),
                7 => {
                    user.confirmation_response = Some(Answer {
                        widget_id: old.id.clone(),
                        value: AnswerValue::Yes,
                        source: AnswerSource::Voice,
                    })
                }
                8 => {}
                _ => {
                    store.insert_message(&reply("newer", "complete")).unwrap();
                }
            }
            let count = store.messages("c").unwrap().len();
            assert!(
                store
                    .insert_widget_clarification(
                        &submitted_old,
                        &user,
                        &assistant,
                        "fp",
                        &[user.text.clone()]
                    )
                    .is_err(),
                "case {case}"
            );
            assert_eq!(store.messages("c").unwrap().len(), count, "case {case}");
            assert_eq!(
                store.confirmation("c", &old.id).unwrap().unwrap(),
                old,
                "case {case}"
            );
            assert!(store
                .widget_clarification_receipt("clarify")
                .unwrap()
                .is_none());
        }
    }

    #[test]
    fn generic_buttons_text_and_voice_resolve_to_identical_durable_field_objects() {
        for source in [
            AnswerSource::Button,
            AnswerSource::Text,
            AnswerSource::Voice,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("covalent.db");
            let mut store = Store::open(&path).unwrap();
            store.create_chat("c", "m", "", None, 1).unwrap();
            let original = generic_question(&mut store, "question");
            drop(store);
            let mut store = Store::open(&path).unwrap();
            assert_eq!(store.active_confirmation("c").unwrap(), original.widget);
            let claimed = generic_claim(&mut store, source).unwrap();
            let response = claimed.widget.unwrap().response.unwrap();
            assert_eq!(
                response.value,
                AnswerValue::Fields(serde_json::json!({"length":"short"}))
            );
            let (legacy, structured): (Option<String>, Option<String>) = store
                .conn
                .query_row(
                    "SELECT value, answer_json FROM conversation_confirmations",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert!(legacy.is_none());
            assert_eq!(structured.as_deref(), Some("{\"length\":\"short\"}"));
            let mut user = reply("answer", "complete");
            user.role = "user".into();
            user.text = if source == AnswerSource::Button {
                response.value.text()
            } else {
                "SHORT!".into()
            };
            user.confirmation_response = Some(Answer {
                widget_id: "widget-question".into(),
                value: response.value.clone(),
                source,
            });
            store
                .insert_turn(&user, &reply("continuation", "pending"), None, &[])
                .unwrap();
            drop(store);
            let mut store = Store::open(&path).unwrap();
            let receipt = store.confirmation_receipt("answer").unwrap().unwrap();
            assert_eq!(receipt.widget.state, "resolved");
            assert_eq!(receipt.widget.revision, 3);
            assert_eq!(receipt.fingerprint, "generic-fingerprint");
            assert_eq!(
                receipt.widget.response.as_ref().unwrap().value,
                response.value
            );
            assert_eq!(
                store
                    .message("answer")
                    .unwrap()
                    .unwrap()
                    .confirmation_response,
                user.confirmation_response
            );
            assert!(generic_claim(&mut store, source).is_err());
        }
    }

    #[test]
    fn generic_forms_preserve_long_fallbacks_and_canonical_complete_answers() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        let spec = crate::widget::validate(&serde_json::json!({
            "spoken":"Context ".repeat(200),
            "components":[{"type":"text","text":"Detail ".repeat(90)},
                {"type":"group","label":"Preferences","components":[
                    {"type":"multi_choice","id":"colors","label":"Colors","options":[
                        {"value":"red","label":"Red"},{"value":"blue","label":"Blue"}]},
                    {"type":"text_input","id":"notes","label":"Notes"}]}]
        }))
        .unwrap();
        let mut message = reply("question", "pending");
        store.insert_message(&message).unwrap();
        message.status = "complete".into();
        message.text = crate::widget::fallback(&spec);
        assert!(message.text.len() > 2048);
        message.widget = Some(Widget {
            kind: "widget".into(),
            version: 1,
            id: "widget-question".into(),
            revision: 1,
            prompt: message.text.clone(),
            spec: Some(spec),
            state: "pending".into(),
            response: None,
            reason: None,
            message_id: "question".into(),
            source_call_id: "call-question".into(),
        });
        let message = store.finish_message(&message, false).unwrap();
        let widget = message.widget.unwrap();
        let canonical = widget
            .validate_value(&AnswerValue::Fields(serde_json::json!({
                "notes":"  Detailed  ","colors":["blue","red"]
            })))
            .unwrap();
        assert_eq!(
            canonical,
            AnswerValue::Fields(serde_json::json!({"notes":"Detailed","colors":["red","blue"]}))
        );
        assert_eq!(
            widget.normalize("Colors: blue, red; Notes: Detailed"),
            Some(canonical.clone())
        );
        for text in [
            "not JSON",
            "[]",
            "{}",
            r#"{"notes":"Detailed","colors":["red"]}"#,
            r#"{"notes":"Detailed","colors":["red","blue"],"unknown":"x"}"#,
        ] {
            assert!(store
                .claim_confirmation(
                    "c",
                    "widget-question",
                    "answer",
                    canonical.clone(),
                    AnswerSource::Button,
                    text,
                    false,
                    "fingerprint"
                )
                .is_err());
        }
        // Preserve the raw UI payload, but compare semantically after canonicalizing.
        let raw_text = r#"{ "notes": "  Detailed  ", "colors": ["blue", "red"] }"#;
        let claimed = store
            .claim_confirmation(
                "c",
                "widget-question",
                "answer",
                canonical.clone(),
                AnswerSource::Button,
                raw_text,
                false,
                "fingerprint",
            )
            .unwrap();
        assert_eq!(claimed.widget.unwrap().response.unwrap().value, canonical);
        let saved_text: String = store
            .conn
            .query_row(
                "SELECT submitted_text FROM conversation_confirmations",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(saved_text, raw_text);
        let mut user = reply("answer", "complete");
        user.role = "user".into();
        user.text = raw_text.into();
        user.confirmation_response = Some(Answer {
            widget_id: "widget-question".into(),
            value: canonical.clone(),
            source: AnswerSource::Button,
        });
        store
            .insert_turn(&user, &reply("continuation", "pending"), None, &[])
            .unwrap();
        let receipt = store.confirmation_receipt("answer").unwrap().unwrap();
        assert_eq!(receipt.widget.state, "resolved");
        assert_eq!(receipt.widget.response.unwrap().value, canonical);
        assert_eq!(
            store
                .confirmation_receipt("answer")
                .unwrap()
                .unwrap()
                .widget
                .prompt,
            message.text
        );
    }

    #[test]
    fn generic_claims_validate_whole_values_and_exact_speech_before_claiming() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        generic_question(&mut store, "question");
        for fields in [
            serde_json::json!({}),
            serde_json::json!({"length":"unknown"}),
            serde_json::json!({"length":"short","extra":"x"}),
            serde_json::json!({"length":["short"]}),
            serde_json::json!([]),
        ] {
            let value = AnswerValue::Fields(fields);
            assert!(store
                .claim_confirmation(
                    "c",
                    "widget-question",
                    "answer",
                    value.clone(),
                    AnswerSource::Button,
                    &value.text(),
                    false,
                    "fingerprint"
                )
                .is_err());
        }
        let value = AnswerValue::Fields(serde_json::json!({"length":"short"}));
        for text in ["Yes", "short please", "short or long", "Long", "short!!"] {
            assert!(store
                .claim_confirmation(
                    "c",
                    "widget-question",
                    "answer",
                    value.clone(),
                    AnswerSource::Voice,
                    text,
                    true,
                    "fingerprint"
                )
                .is_err());
        }
        assert!(store
            .claim_confirmation(
                "c",
                "widget-question",
                "answer",
                AnswerValue::Yes,
                AnswerSource::Button,
                "Yes",
                false,
                "fingerprint"
            )
            .is_err());
        assert_eq!(
            store.active_confirmation("c").unwrap().unwrap().state,
            "pending"
        );
        generic_claim(&mut store, AnswerSource::Button).unwrap();
    }

    #[test]
    fn generic_corrupt_specs_questions_and_receipts_fail_closed_without_losing_text() {
        for sql in [
            "UPDATE conversation_confirmations SET spec = '{'",
            "UPDATE conversation_confirmations SET spec = '{\"spoken\":\"Question\",\"components\":[],\"url\":\"x\"}'",
            "UPDATE conversation_confirmations SET prompt = 'Changed question'",
            "UPDATE messages SET text = 'Changed question' WHERE id = 'question'",
            "UPDATE conversation_confirmations SET answer_json = '[]'",
            "UPDATE conversation_confirmations SET answer_json = '{}'",
            "UPDATE conversation_confirmations SET answer_json = '{\"length\":\"unknown\"}'",
            "UPDATE conversation_confirmations SET answer_json = '{\"length\":\"short\",\"unknown\":\"x\"}'",
            "UPDATE conversation_confirmations SET source = 'unknown'",
            "UPDATE conversation_confirmations SET submitted_text = 'long'",
        ] {
            let mut store = Store::open(Path::new(":memory:")).unwrap();
            store.create_chat("c", "m", "", None, 1).unwrap();
            let original = generic_question(&mut store, "question");
            generic_claim(&mut store, AnswerSource::Voice).unwrap();
            store.conn.pragma_update(None, "ignore_check_constraints", true).unwrap();
            store.conn.execute(sql, []).unwrap();
            assert!(store.confirmation_receipt("answer").is_err(), "{sql}");
            assert!(store.active_confirmation("c").is_err(), "{sql}");
            let displayed = store.message("question").unwrap().unwrap();
            assert!(displayed.widget.is_none(), "{sql}");
            if !sql.starts_with("UPDATE messages") { assert_eq!(displayed.text, original.text); }
        }
    }

    #[test]
    fn generic_interrupted_and_archived_questions_never_reopen() {
        for claimed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("covalent.db");
            let mut store = Store::open(&path).unwrap();
            store.create_chat("c", "m", "", None, 1).unwrap();
            generic_question(&mut store, "question");
            if claimed {
                generic_claim(&mut store, AnswerSource::Button).unwrap();
            } else {
                store
                    .conn
                    .execute("UPDATE chats SET archived_at_ms = 2 WHERE id = 'c'", [])
                    .unwrap();
            }
            drop(store);
            let mut store = Store::open(&path).unwrap();
            let widget = store.confirmation("c", "widget-question").unwrap().unwrap();
            assert_eq!(widget.state, if claimed { "unresolved" } else { "stale" });
            assert_eq!(
                widget.reason.as_deref(),
                Some(if claimed {
                    "admission_unknown"
                } else {
                    "archived"
                })
            );
            assert!(generic_claim(&mut store, AnswerSource::Button).is_err());
        }
    }

    #[test]
    fn legacy_confirmation_database_migrates_without_changing_receipts_or_wire_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE chats (id TEXT PRIMARY KEY, title TEXT, created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL);
            CREATE TABLE messages (id TEXT PRIMARY KEY, chat_id TEXT NOT NULL REFERENCES chats(id), role TEXT NOT NULL, text TEXT NOT NULL, status TEXT NOT NULL, reason TEXT, created_at_ms INTEGER NOT NULL);
            CREATE TABLE conversation_confirmations (
                id TEXT PRIMARY KEY NOT NULL, chat_id TEXT NOT NULL REFERENCES chats(id), message_id TEXT NOT NULL UNIQUE REFERENCES messages(id), source_call_id TEXT NOT NULL,
                version INTEGER NOT NULL CHECK (version = 1), prompt TEXT NOT NULL CHECK (length(CAST(prompt AS BLOB)) BETWEEN 1 AND 2048),
                state TEXT NOT NULL CHECK (state IN ('pending','submitting','resolved','stale','unresolved')), revision INTEGER NOT NULL CHECK (revision > 0),
                reason TEXT, request_id TEXT UNIQUE, value TEXT CHECK (value IN ('yes','no')), source TEXT, submitted_text TEXT, spoken INTEGER, request_fingerprint TEXT,
                user_message_id TEXT UNIQUE REFERENCES messages(id), reply_message_id TEXT UNIQUE REFERENCES messages(id));
            INSERT INTO chats VALUES ('c',NULL,1,1);
            INSERT INTO messages VALUES ('question','c','assistant','Question?' || char(10) || char(10) || 'Reply Yes or No.','complete',NULL,1);
            INSERT INTO messages VALUES ('answer','c','user','Yes','complete',NULL,2);
            INSERT INTO messages VALUES ('continuation','c','assistant','Done','complete',NULL,3);
            INSERT INTO conversation_confirmations VALUES ('widget-question','c','question','call-question',1,'Question?','resolved',3,NULL,'answer','yes','button','Yes',0,'fingerprint','answer','continuation');").unwrap();
        drop(conn);
        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            let receipt = store.confirmation_receipt("answer").unwrap().unwrap();
            assert_eq!(
                receipt.widget.response.as_ref().unwrap().value,
                AnswerValue::Yes
            );
            assert_eq!(receipt.widget.state, "resolved");
            assert_eq!(receipt.fingerprint, "fingerprint");
            let wire = serde_json::to_value(&receipt.widget).unwrap();
            assert_eq!(wire["type"], "confirmation");
            assert_eq!(wire["response"]["value"], "yes");
            assert!(wire.get("spec").is_none());
            assert!(store
                .conn
                .execute(
                    "UPDATE conversation_confirmations SET value = 'unknown'",
                    []
                )
                .is_err());
        }
    }

    #[test]
    fn confirmation_claim_pair_and_recovery_are_durable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        let original = question(&mut store, "question");
        assert_eq!(original.widget.as_ref().unwrap().revision, 1);
        drop(store);
        let mut store = Store::open(&path).unwrap();
        assert_eq!(
            store.active_confirmation("c").unwrap().unwrap().state,
            "pending"
        );
        assert_eq!(
            claim(&mut store, "widget-question", "answer")
                .unwrap()
                .widget
                .unwrap()
                .revision,
            2
        );
        assert!(claim(&mut store, "widget-question", "other").is_err());
        let mut user = reply("answer", "complete");
        user.role = "user".into();
        user.text = "Yes".into();
        let next = reply("continuation", "pending");
        store.insert_turn(&user, &next, None, &[]).unwrap();
        let messages = store.messages("c").unwrap();
        assert_eq!(
            messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["question", "answer", "continuation"]
        );
        assert_eq!(messages[0].widget.as_ref().unwrap().revision, 3);
        assert_eq!(
            messages[1]
                .confirmation_response
                .as_ref()
                .unwrap()
                .widget_id,
            "widget-question"
        );
        assert!(serde_json::to_value(&messages[2])
            .unwrap()
            .get("widget")
            .is_none());
        drop(store);
        let store = Store::open(&path).unwrap();
        let receipt = store.confirmation_receipt("answer").unwrap().unwrap();
        assert_eq!(receipt.widget.state, "resolved");
        assert_eq!(
            receipt.widget.response.unwrap().reply_message_id.as_deref(),
            Some("continuation")
        );
        assert_eq!(
            store.message("continuation").unwrap().unwrap().status,
            "interrupted"
        );
        assert_eq!(receipt.fingerprint, "fingerprint");
    }

    #[test]
    fn uncertain_and_rejected_claims_never_reopen_or_release_request_ids() {
        for rejected in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("covalent.db");
            let mut store = Store::open(&path).unwrap();
            store.create_chat("c", "m", "", None, 1).unwrap();
            question(&mut store, "question");
            claim(&mut store, "widget-question", "answer").unwrap();
            if rejected {
                store
                    .close_confirmation("widget-question", "admission_rejected")
                    .unwrap();
            }
            drop(store);
            let mut store = Store::open(&path).unwrap();
            let receipt = store.confirmation_receipt("answer").unwrap().unwrap();
            assert_eq!(
                receipt.widget.state,
                if rejected { "stale" } else { "unresolved" }
            );
            assert_eq!(receipt.widget.revision, 3);
            assert!(store.message("answer").unwrap().is_none());
            assert!(claim(&mut store, "widget-question", "new").is_err());
            question(&mut store, "new-question");
            assert!(claim(&mut store, "widget-new-question", "answer").is_err());
            assert_eq!(
                store.active_confirmation("c").unwrap().unwrap().state,
                "pending"
            );
            assert_eq!(
                store
                    .confirmation_receipt("answer")
                    .unwrap()
                    .unwrap()
                    .widget
                    .id,
                "widget-question"
            );
        }
    }

    #[test]
    fn confirmation_pair_failure_rolls_back_and_keeps_claim() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        question(&mut store, "question");
        claim(&mut store, "widget-question", "answer").unwrap();
        let mut user = reply("answer", "complete");
        user.role = "user".into();
        user.text = "Yes".into();
        let duplicate = reply("question", "pending");
        assert!(store.insert_turn(&user, &duplicate, None, &[]).is_err());
        assert!(store.message("answer").unwrap().is_none());
        assert_eq!(
            store
                .confirmation_receipt("answer")
                .unwrap()
                .unwrap()
                .widget
                .state,
            "submitting"
        );
        store
            .close_confirmation("widget-question", "admission_unknown")
            .unwrap();
        assert!(store
            .insert_turn(&user, &reply("continuation", "pending"), None, &[])
            .is_err());
        assert!(store.message("answer").unwrap().is_none());
    }

    #[test]
    fn confirmation_constraints_and_corruption_fail_closed() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        question(&mut store, "question");
        assert!(store
            .confirmation("other", "widget-question")
            .unwrap()
            .is_none());
        assert!(store
            .conn
            .execute(
                "UPDATE conversation_confirmations SET state = 'unknown'",
                []
            )
            .is_err());
        assert!(store
            .conn
            .execute(
                "UPDATE conversation_confirmations SET state = 'resolved'",
                []
            )
            .is_err());
        let mut other = reply("another", "pending");
        store.insert_message(&other).unwrap();
        other.status = "complete".into();
        other.text = confirmation::fallback("Question?");
        other.widget = Some(Widget {
            id: "other-widget".into(),
            message_id: "another".into(),
            ..store.active_confirmation("c").unwrap().unwrap()
        });
        assert!(store.finish_message(&other, false).is_err());
        assert_eq!(store.message("another").unwrap().unwrap().status, "pending");
        store
            .conn
            .execute(
                "UPDATE conversation_confirmations SET prompt = 'Different question?'",
                [],
            )
            .unwrap();
        assert!(store.active_confirmation("c").is_err());
        assert!(store.message("question").unwrap().unwrap().widget.is_none());
        assert_eq!(
            store.messages("c").unwrap()[0].text,
            confirmation::fallback("Question?")
        );
    }

    #[test]
    fn superseded_questions_stay_stale_and_refusals_cannot_publish_widgets() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        let question = question(&mut store, "question");
        let stale = store
            .stale_confirmation("c", "superseded")
            .unwrap()
            .unwrap();
        assert_eq!(stale.widget.as_ref().unwrap().revision, 2);
        assert_eq!(
            stale.widget.as_ref().unwrap().reason.as_deref(),
            Some("superseded")
        );
        assert!(store
            .stale_confirmation("c", "superseded")
            .unwrap()
            .is_none());
        assert!(claim(&mut store, "widget-question", "answer").is_err());
        let mut refused = question.clone();
        refused.id = "refused".into();
        refused.widget.as_mut().unwrap().id = "widget-refused".into();
        refused.widget.as_mut().unwrap().message_id = "refused".into();
        store.insert_message(&reply("refused", "pending")).unwrap();
        assert!(store.finish_message(&refused, true).is_err());
        assert_eq!(store.message("refused").unwrap().unwrap().status, "pending");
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
                .insert_turn(
                    &user,
                    &assistant,
                    None,
                    &["unknown".into(), offered.0.clone(), "failed".into()],
                )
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
            assert_eq!(
                pending(&store),
                [
                    ("unknown".into(), false),
                    offered.clone(),
                    omitted.clone(),
                    ("failed".into(), false)
                ]
            );
        }
        insert(&mut store, "interrupted");
        assert_eq!(pending(&store), std::slice::from_ref(&omitted));
        drop(store);
        let mut store = Store::open(&path).unwrap();
        assert_eq!(
            pending(&store),
            [
                ("unknown".into(), false),
                offered.clone(),
                omitted.clone(),
                ("failed".into(), false)
            ]
        );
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
    fn fork_copies_only_the_inclusive_conversation_and_shares_the_folder_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        store
            .create_chat_with_mcp("c", "m", "", Some("folder"), 1, vec!["off".into()])
            .unwrap();
        store.set_title("c", "Plans").unwrap();
        let mut user = reply("u", "complete");
        user.role = "user".into();
        user.text = "Read this".into();
        user.attachments.push(Attachment {
            path: "plans.pdf".into(),
            size: 20,
        });
        store.insert_message(&user).unwrap();
        let mut notice = reply("n", "complete");
        notice.role = "notice".into();
        store.insert_message(&notice).unwrap();
        let answer = question(&mut store, "a");
        store.insert_message(&reply("later", "complete")).unwrap();
        let fork = store.fork_chat("c", "a", "f", "new", "high", 7).unwrap();
        assert_eq!(fork.title.as_deref(), Some("Fork of Plans"));
        assert_eq!(fork.model.as_deref(), Some("new"));
        assert_eq!(fork.effort.as_deref(), Some("high"));
        assert_eq!(fork.updated_at_ms, 7);
        assert_eq!(fork.mcp_disabled, ["off"]);
        assert_eq!(fork.workspace.as_deref(), Some("folder"));
        assert!(fork.workspace_shared);
        assert!(store.chats().unwrap().iter().all(|c| c.workspace_shared));
        let messages = store.messages("f").unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].text, user.text);
        assert_eq!(messages[0].attachments[0].path, "plans.pdf");
        assert_eq!(messages[1].text, answer.text);
        assert!(messages[1].widget.is_none());
        assert!(store.active_confirmation("c").unwrap().is_some());
        assert!(store.active_confirmation("f").unwrap().is_none());
        assert_ne!(messages[0].id, user.id);
        assert_ne!(messages[1].id, answer.id);
        assert_eq!(store.fork_origin_id("c", &answer.id).unwrap(), answer.id);
        assert_eq!(
            store.fork_origin_id("f", &messages[1].id).unwrap(),
            answer.id
        );
        assert!(store.fork_origin_id("c", &messages[1].id).is_err());
        assert!(store.turns(Some("f")).unwrap().is_empty());
        let searchable = store.turns(None).unwrap();
        let ids: Vec<_> = searchable.iter().map(|turn| turn.id.as_str()).collect();
        assert_eq!(ids, ["u", "a", "later"]);
        store
            .fork_chat("f", &messages[0].id, "nested", "m", "", 8)
            .unwrap();
        store.delete_chat("f").unwrap();
        store.archive("c", 9).unwrap();
        drop(store);

        let mut store = Store::open(&path).unwrap();
        assert!(store.chat("nested").unwrap().unwrap().workspace_shared);
        let visible = store.chats().unwrap();
        assert_eq!(visible.len(), 1);
        assert!(visible[0].workspace_shared);
        store.delete_chat("c").unwrap();
        assert!(!store.chat("nested").unwrap().unwrap().workspace_shared);
        let mut next = reply("next", "complete");
        next.chat_id = "nested".into();
        store.insert_message(&next).unwrap();
        let nested = store.messages("nested").unwrap();
        assert_eq!(nested.len(), 2);
        assert_eq!(nested[0].text, user.text);
        assert_eq!(
            store.fork_origin_id("nested", &nested[0].id).unwrap(),
            user.id
        );
        assert_eq!(nested[1].id, next.id);
        for scope in [None, Some("nested")] {
            let turns = store.turns(scope).unwrap();
            assert_eq!(turns.len(), 1);
            assert_eq!(turns[0].id, next.id);
        }
    }

    #[test]
    fn fork_invalid_boundaries_roll_back_the_whole_chat() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        store.create_chat("c", "m", "", None, 1).unwrap();
        store.create_chat("other", "m", "", None, 1).unwrap();
        assert!(!store.chat("c").unwrap().unwrap().workspace_shared);
        store.insert_message(&reply("first", "complete")).unwrap();
        let mut notice = reply("notice", "complete");
        notice.role = "notice".into();
        store.insert_message(&notice).unwrap();
        store.insert_message(&reply("pending", "pending")).unwrap();
        let mut foreign = reply("foreign", "complete");
        foreign.chat_id = "other".into();
        store.insert_message(&foreign).unwrap();
        for boundary in ["foreign", "missing", "notice", "pending"] {
            assert!(store.fork_chat("c", boundary, "f", "m", "", 2).is_err());
            assert!(store.chat("f").unwrap().is_none());
        }
        store.archive("c", 3).unwrap();
        assert!(store.fork_chat("c", "first", "f", "m", "", 4).is_err());
        assert!(store.chat("f").unwrap().is_none());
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
            assert_eq!(store.personalization_sent("c").unwrap(), None);
            store.personalization_started("reply").unwrap();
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
