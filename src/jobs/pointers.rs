//! Where a chat passed something on to work whose card is in another chat.
use super::Job;
use crate::store::Store;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;

/// Pointer stands under the reply that gave a session of another chat more to do.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pointer {
    pub message_id: String,
    pub job_id: String,
    /// title is the job's.
    pub title: String,
}

impl Store {
    /// Point_to_job puts a pointer to a job under the reply a chat is writing, once for each
    /// reply. The chat that has the card gets none.
    pub(crate) fn point_to_job(
        &self,
        chat_id: &str,
        job: &Job,
    ) -> rusqlite::Result<Option<Pointer>> {
        if job.chat_id == chat_id {
            return Ok(None);
        }
        let Some(message_id) = self.replying(chat_id)? else {
            return Ok(None);
        };
        self.conn.execute(
            "INSERT OR IGNORE INTO job_pointers (message_id, job_id) VALUES (?1, ?2)",
            params![message_id, job.id],
        )?;
        Ok(Some(Pointer {
            message_id,
            job_id: job.id.clone(),
            title: job.title.clone(),
        }))
    }

    /// Pointers lists those of a chat's replies, in the order they were made.
    pub fn pointers(&self, chat_id: &str) -> rusqlite::Result<Vec<Pointer>> {
        let mut rows = self.conn.prepare(
            "SELECT p.message_id, p.job_id, j.title FROM job_pointers p
             JOIN messages m ON m.id = p.message_id JOIN jobs j ON j.id = p.job_id
             WHERE m.chat_id = ?1 ORDER BY p.rowid",
        )?;
        let pointers = rows.query_map([chat_id], |row| {
            Ok(Pointer {
                message_id: row.get(0)?,
                job_id: row.get(1)?,
                title: row.get(2)?,
            })
        })?;
        pointers.collect()
    }

    /// Reached_jobs lists a chat's own jobs and those of other chats that it passed something
    /// on to.
    pub(crate) fn reached_jobs(&self, chat_id: &str) -> rusqlite::Result<Vec<Job>> {
        let mut jobs = self.jobs(chat_id)?;
        for pointer in self.pointers(chat_id)? {
            if !jobs.iter().any(|job| job.id == pointer.job_id) {
                jobs.extend(self.job(&pointer.job_id)?);
            }
        }
        Ok(jobs)
    }

    /// Chat_title is the name a chat goes by.
    pub(crate) fn chat_title(&self, chat_id: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT COALESCE(NULLIF(title, ''), 'New chat') FROM chats WHERE id = ?1",
                [chat_id],
                |row| row.get(0),
            )
            .optional()
    }
}
