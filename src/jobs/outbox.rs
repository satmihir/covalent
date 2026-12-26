//! Durable words waiting to reach a coding session.
use crate::store::Store;
use rusqlite::{OptionalExtension, Result};

#[derive(Debug)]
pub(crate) struct Delivery {
    pub request_id: String,
    pub chat_id: String,
    pub job_id: String,
    pub text: String,
    pub seat: String,
    pub message: bool,
    pub steer_run: Option<String>,
    pub prior_runs: Vec<String>,
    pub retry_key: Option<String>,
}

impl Delivery {
    /// New rows have their unique reference first so bounded history retains it.
    /// Older pending answers keep their original suffix when replayed.
    pub(crate) fn wire_text(&self) -> String {
        if self.message
            || self
                .text
                .starts_with(&format!("[Question reference: {}]\n\n", self.request_id))
        {
            self.text.clone()
        } else {
            // Preserve the exact wire format of pending answers from older versions.
            format!("{}\n\n[Question reference: {}]", self.text, self.request_id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Delivery;

    #[test]
    fn answer_references_distinguish_identical_payloads_without_changing_the_record() {
        let mut row = Delivery {
            request_id: "answer-one".into(),
            chat_id: "chat".into(),
            job_id: "job".into(),
            text: "Question: Which?\nAnswer: A".into(),
            seat: "seat".into(),
            message: false,
            steer_run: None,
            prior_runs: Vec::new(),
            retry_key: None,
        };
        let first = row.wire_text();
        row.request_id = "answer-two".into();
        assert_ne!(first, row.wire_text());
        assert_eq!(row.text, "Question: Which?\nAnswer: A");
        row.message = true;
        assert_eq!(row.wire_text(), row.text);
    }
}

impl Store {
    /// Persist an attributed run message observed before this row's first send.
    pub(crate) fn note_prior_run(&self, id: &str, run: &str) -> Result<()> {
        self.conn.execute("UPDATE job_outbox SET prior_runs = json_insert(prior_runs, '$[#]', ?2) WHERE request_id = ?1 AND state = 'pending' AND steer_run IS NULL AND retry_key IS NULL AND NOT EXISTS (SELECT 1 FROM json_each(prior_runs) WHERE value = ?2)", rusqlite::params![id, run])?;
        Ok(())
    }

    /// Record the target before admitting the steer, so a crash cannot forget it.
    pub(crate) fn steer_intent(&self, id: &str, run: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE job_outbox SET steer_run = ?2 WHERE request_id = ?1 AND state = 'pending'",
            rusqlite::params![id, run],
        )?;
        Ok(())
    }

    pub(crate) fn clear_steer(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE job_outbox SET steer_run = NULL WHERE request_id = ?1",
            [id],
        )?;
        Ok(())
    }

    pub(crate) fn stopped_steers(&self, run: &str, stopped: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE job_outbox SET stop_requested = ?2 WHERE steer_run = ?1",
            rusqlite::params![run, stopped],
        )?;
        Ok(())
    }

    pub(crate) fn steered_in(&self, chat: &str, run: &str) -> Result<Vec<Delivery>> {
        let mut stmt = self.conn.prepare("SELECT o.request_id, o.chat_id, o.job_id, o.text, j.seat, EXISTS(SELECT 1 FROM job_messages m WHERE m.request_id = o.request_id), o.steer_run, o.prior_runs, o.retry_key FROM job_outbox o JOIN jobs j ON j.id = o.job_id WHERE o.chat_id = ?1 AND o.steer_run = ?2 AND (o.retry_key IS NULL OR o.state = 'pending') AND o.stop_requested = 0 ORDER BY o.at_ms, o.rowid")?;
        let rows = stmt.query_map(rusqlite::params![chat, run], |r| {
            Ok(Delivery {
                request_id: r.get(0)?,
                chat_id: r.get(1)?,
                job_id: r.get(2)?,
                text: r.get(3)?,
                seat: r.get(4)?,
                message: r.get(5)?,
                steer_run: r.get(6)?,
                prior_runs: super::json_column(r, 7)?.unwrap_or_default(),
                retry_key: r.get(8)?,
            })
        })?;
        rows.collect()
    }

    /// Reserve at most one redelivery attempt. A crash after reservation is uncertain,
    /// so it must not be repeated without stronger evidence.
    pub(crate) fn claim_redelivery(&self, id: &str, run: &str, key: &str) -> Result<bool> {
        Ok(self.conn.execute("UPDATE job_outbox SET retry_key = ?3 WHERE request_id = ?1 AND steer_run = ?2 AND retry_key IS NULL AND stop_requested = 0", rusqlite::params![id, run, key])? == 1)
    }

    pub(crate) fn pending_delivery(&self, id: &str) -> Result<Option<Delivery>> {
        self.conn.query_row(
            "SELECT o.request_id, o.chat_id, o.job_id, o.text, j.seat, EXISTS(SELECT 1 FROM job_messages m WHERE m.request_id = o.request_id), o.steer_run, o.prior_runs, o.retry_key FROM job_outbox o JOIN jobs j ON j.id = o.job_id WHERE o.request_id = ?1 AND o.state = 'pending'",
            [id], |r| Ok(Delivery { request_id: r.get(0)?, chat_id: r.get(1)?, job_id: r.get(2)?, text: r.get(3)?, seat: r.get(4)?, message: r.get(5)?, steer_run: r.get(6)?, prior_runs: super::json_column(r, 7)?.unwrap_or_default(), retry_key: r.get(8)? })
        ).optional()
    }

    pub(crate) fn delivery_was_sent(&self, id: &str) -> Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM job_outbox WHERE request_id = ?1 AND state = 'sent')",
            [id],
            |r| r.get(0),
        )
    }

    pub(crate) fn pending_deliveries(&self) -> Result<Vec<String>> {
        let mut rows = self.conn.prepare(
            "SELECT request_id FROM job_outbox WHERE state = 'pending' ORDER BY at_ms, rowid",
        )?;
        let ids = rows.query_map([], |r| r.get(0))?;
        ids.collect()
    }

    pub(crate) fn message_request(
        &self,
        id: &str,
    ) -> Result<Option<(String, String, Option<String>)>> {
        self.conn
            .query_row(
                "SELECT source_job, text, target_job FROM job_messages WHERE request_id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
    }

    pub(crate) fn queue_message(
        &self,
        id: &str,
        chat: &str,
        job: &str,
        text: &str,
        now: i64,
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO job_messages (request_id, source_job, text) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, job, text],
        )?;
        // A unique delivery marker distinguishes this message from identical text
        // already in the session when recovering an interrupted delivery.
        let payload = format!(
            "[Message reference: {}]\n\nOwner's message:\n{text}",
            reagent::types::new_id()
        );
        tx.execute("INSERT INTO job_outbox (request_id, chat_id, job_id, text, state, at_ms, prior_runs) VALUES (?1, ?2, ?3, ?4, 'pending', ?5, (SELECT json_group_array(r.run_id) FROM job_runs r JOIN jobs prior ON prior.id = r.job_id JOIN jobs source ON source.id = ?3 WHERE prior.seat = source.seat AND prior.session_id = source.session_id AND r.state != 'working'))", rusqlite::params![id, chat, job, payload, now])?;
        tx.commit()
    }

    /// An uncertain admission cannot be retried automatically. Reopen the
    /// question (or free the message ID) in the same transaction as deletion.
    pub(crate) fn abandon_uncertain(&self, id: &str) -> Result<Option<super::Job>> {
        let tx = self.conn.unchecked_transaction()?;
        let row: Option<(String, bool)> = tx.query_row(
            "SELECT job_id, EXISTS(SELECT 1 FROM job_messages WHERE request_id = ?1) FROM job_outbox WHERE request_id = ?1 AND state = 'pending'",
            [id], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?;
        let Some((job_id, message)) = row else {
            tx.commit()?;
            return Ok(None);
        };
        let job = if message {
            tx.execute(
                "DELETE FROM job_outbox WHERE request_id = ?1 AND state = 'pending'",
                [id],
            )?;
            tx.execute(
                "DELETE FROM job_messages WHERE request_id = ?1 AND target_job IS NULL",
                [id],
            )?;
            None
        } else if let Some(question_id) = id.strip_prefix("answer-") {
            if super::reopen_question(&tx, &job_id, question_id, true)? {
                super::by_id(&tx, &job_id)?
            } else {
                None
            }
        } else {
            None
        };
        tx.commit()?;
        Ok(job)
    }

    pub(crate) fn discard_message(&self, id: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM job_outbox WHERE request_id = ?1 AND state = 'pending' AND steer_run IS NULL",
            [id],
        )?;
        tx.execute(
            "DELETE FROM job_messages WHERE request_id = ?1 AND target_job IS NULL AND NOT EXISTS (SELECT 1 FROM job_outbox WHERE request_id = ?1)",
            [id],
        )?;
        tx.commit()
    }

    pub(crate) fn job_for_run(&self, chat: &str, run: &str) -> Result<Option<super::Job>> {
        let id: Option<String> = self.conn.query_row("SELECT j.id FROM jobs j JOIN job_runs r ON r.job_id = j.id WHERE j.chat_id = ?1 AND r.run_id = ?2", rusqlite::params![chat, run], |r| r.get(0)).optional()?;
        id.map(|id| self.job(&id)).transpose().map(Option::flatten)
    }

    pub(crate) fn delivery_sent(
        &self,
        id: &str,
        target: Option<&str>,
        now: i64,
    ) -> Result<Option<super::Job>> {
        let tx = self.conn.unchecked_transaction()?;
        let job_id: Option<String> = tx
            .query_row(
                "SELECT job_id FROM job_outbox WHERE request_id = ?1 AND state = 'pending'",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "UPDATE job_outbox SET state = 'sent' WHERE request_id = ?1 AND state = 'pending'",
            [id],
        )?;
        let Some(job_id) = job_id else {
            tx.commit()?;
            return Ok(None);
        };
        if let Some((text, old_target)) = tx
            .query_row(
                "SELECT text, target_job FROM job_messages WHERE request_id = ?1",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?
        {
            if old_target.is_none() {
                let target = target.unwrap_or(&job_id);
                tx.execute(
                    "UPDATE job_messages SET target_job = ?2 WHERE request_id = ?1",
                    rusqlite::params![id, target],
                )?;
                // The turn these words began was recorded as a step; they are the same ask.
                let text = super::line(&text);
                tx.execute("DELETE FROM job_history WHERE job_id = ?1 AND kind = 'step' AND text = ?2 AND rowid > coalesce((SELECT max(rowid) FROM job_history WHERE job_id = ?1 AND kind = 'ended'), 0)", [target, &text])?;
                super::add_history(&tx, target, "message", &text, now)?;
            }
        }
        let changed = tx.execute("UPDATE jobs SET state = 'finished', ended_at_ms = ?2 WHERE id = ?1 AND state = 'waiting' AND coalesce(json_extract(question, '$.state'), '') != 'open' AND NOT EXISTS (SELECT 1 FROM job_outbox o WHERE job_id = ?1 AND state = 'pending' AND NOT EXISTS (SELECT 1 FROM job_messages m WHERE m.request_id = o.request_id)) AND NOT EXISTS (SELECT 1 FROM job_runs WHERE job_id = ?1 AND state = 'working')", rusqlite::params![job_id, now])?;
        let job = if changed != 0 {
            let job = super::by_id(&tx, &job_id)?.unwrap();
            super::add_history(&tx, &job_id, "ended", &super::ending_text(&job), now)?;
            Some(job)
        } else {
            None
        };
        tx.commit()?;
        Ok(job)
    }
}
