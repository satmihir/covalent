use super::{Job, Store};
use rusqlite::OptionalExtension;
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct ListedJob {
    #[serde(flatten)]
    job: Job,
    chat_title: String,
}

impl Store {
    /// Unended work first, then only the 50 most recently ended jobs. Archiving a chat puts its
    /// jobs out of sight, except those that a chat still in view passed something on to.
    pub(crate) fn all_jobs(&self) -> rusqlite::Result<Vec<ListedJob>> {
        const IN_VIEW: &str = "(chats.archived_at_ms IS NULL OR EXISTS (
            SELECT 1 FROM job_pointers p JOIN messages m ON m.id = p.message_id
            JOIN chats c ON c.id = m.chat_id WHERE p.job_id = jobs.id AND c.archived_at_ms IS NULL))";
        let mut query = self.conn.prepare(&format!(
            "SELECT jobs.id, COALESCE(NULLIF(chats.title, ''), 'New chat')
             FROM jobs JOIN chats ON chats.id = jobs.chat_id
             WHERE {IN_VIEW} AND jobs.ended_at_ms IS NULL
             ORDER BY jobs.started_at_ms DESC, jobs.rowid DESC",
        ))?;
        let mut ids = query
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut ended = self.conn.prepare(&format!(
            "SELECT jobs.id, COALESCE(NULLIF(chats.title, ''), 'New chat')
             FROM jobs JOIN chats ON chats.id = jobs.chat_id
             WHERE {IN_VIEW} AND jobs.ended_at_ms IS NOT NULL
             ORDER BY jobs.ended_at_ms DESC, jobs.rowid DESC LIMIT 50",
        ))?;
        ids.extend(
            ended
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        );
        let mut jobs = Vec::with_capacity(ids.len());
        for (id, chat_title) in ids {
            if let Some(job) = self.job(&id)? {
                jobs.push(ListedJob { job, chat_title });
            }
        }
        Ok(jobs)
    }

    /// Detail includes archived and older jobs, unlike the overview.
    pub(crate) fn job_detail(
        &self,
        id: &str,
    ) -> rusqlite::Result<Option<(Job, String, Vec<super::History>)>> {
        let Some(job) = self.job(id)? else {
            return Ok(None);
        };
        let title = self
            .chat_title(&job.chat_id)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        let history = self.history(id)?;
        Ok(Some((job, title, history)))
    }

    pub(crate) fn job_seat(&self, id: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row("SELECT seat FROM jobs WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()
    }
}
