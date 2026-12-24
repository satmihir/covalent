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
    /// Unended work first, then only the 50 most recently ended jobs in visible chats.
    pub(crate) fn all_jobs(&self) -> rusqlite::Result<Vec<ListedJob>> {
        let mut query = self.conn.prepare(
            "SELECT jobs.id, COALESCE(NULLIF(chats.title, ''), 'New chat')
             FROM jobs JOIN chats ON chats.id = jobs.chat_id
             WHERE chats.archived_at_ms IS NULL AND jobs.ended_at_ms IS NULL
             ORDER BY jobs.started_at_ms DESC, jobs.rowid DESC",
        )?;
        let mut ids = query
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut ended = self.conn.prepare(
            "SELECT jobs.id, COALESCE(NULLIF(chats.title, ''), 'New chat')
             FROM jobs JOIN chats ON chats.id = jobs.chat_id
             WHERE chats.archived_at_ms IS NULL AND jobs.ended_at_ms IS NOT NULL
             ORDER BY jobs.ended_at_ms DESC, jobs.rowid DESC LIMIT 50",
        )?;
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
        let title: String = self.conn.query_row(
            "SELECT COALESCE(NULLIF(title, ''), 'New chat') FROM chats WHERE id = ?1",
            [&job.chat_id],
            |row| row.get(0),
        )?;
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
