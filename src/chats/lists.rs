use super::{Chats, Failure};
use crate::jobs::ListedJob;
use crate::repos::{self, FileChange};

impl Chats {
    pub(crate) fn all_jobs(&self) -> Result<Vec<ListedJob>, Failure> {
        Ok(self.store.lock().unwrap().all_jobs()?)
    }

    pub(crate) fn job_detail(
        &self,
        id: &str,
    ) -> Result<(crate::jobs::Job, String, Vec<crate::jobs::History>), Failure> {
        self.store
            .lock()
            .unwrap()
            .job_detail(id)?
            .ok_or_else(|| Failure::new(404, "not_found", "That job was not found."))
    }

    pub(crate) fn job_changes(&self, id: &str) -> Result<(Vec<FileChange>, bool), Failure> {
        let (job, seat) = {
            let store = self.store.lock().unwrap();
            let job = store
                .job(id)?
                .ok_or_else(|| Failure::new(404, "not_found", "That job was not found."))?;
            let seat = store
                .job_seat(id)?
                .ok_or_else(|| Failure::new(404, "not_found", "That job was not found."))?;
            (job, seat)
        };
        let path = self.coding.known_workspace(&seat).or_else(|| {
            let (owner, name) = repos::repo(&job.repo).ok()?;
            Some(repos::worktree_path(
                &self.launch.data,
                owner,
                name,
                &job.name,
            ))
        });
        let Some(path) = path.filter(|path| path.is_dir()) else {
            return Ok((Vec::new(), false));
        };
        repos::changes(&path).map_err(|error| {
            Failure::new(
                500,
                "changes",
                format!("Could not read the job's changes: {error}"),
            )
        })
    }
}
