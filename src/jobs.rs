//! Bounded asynchronous background job registry with `wait_sec` long-polling.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::compact::compact_command_output;

const MAX_RETAINED_JOBS: usize = 64;
const MAX_WAIT_SEC: u64 = 25;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
    TimedOut,
}

impl JobStatus {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }
}

struct JobEntry {
    id: String,
    label: String,
    status: JobStatus,
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    redacted: usize,
    started_at: Instant,
    duration_ms: Option<u64>,
    notify: Arc<Notify>,
    cancel: CancellationToken,
}

#[derive(Default)]
pub struct JobManager {
    next_id: AtomicU64,
    jobs: Mutex<VecDeque<JobEntry>>,
}

impl JobManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, label: String, cancel: CancellationToken) -> (String, Arc<Notify>) {
        let id = format!("job-{}", self.next_id.fetch_add(1, Ordering::Relaxed) + 1);
        let notify = Arc::new(Notify::new());
        let mut guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        while guard.len() >= MAX_RETAINED_JOBS {
            if let Some(pos) = guard.iter().position(|j| j.status.is_terminal()) {
                guard.remove(pos);
            } else {
                guard.pop_front();
            }
        }
        guard.push_back(JobEntry {
            id: id.clone(),
            label,
            status: JobStatus::Running,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            redacted: 0,
            started_at: Instant::now(),
            duration_ms: None,
            notify: notify.clone(),
            cancel,
        });
        (id, notify)
    }

    pub fn finish(
        &self,
        id: &str,
        status: JobStatus,
        exit_code: Option<i32>,
        stdout: String,
        stderr: String,
        redacted: usize,
    ) {
        let notify = {
            let mut guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            let Some(job) = guard.iter_mut().find(|j| j.id == id) else {
                return;
            };
            job.status = status;
            job.exit_code = exit_code;
            job.stdout = stdout;
            job.stderr = stderr;
            job.redacted = redacted;
            job.duration_ms = Some(job.started_at.elapsed().as_millis() as u64);
            job.notify.clone()
        };
        notify.notify_waiters();
    }

    pub async fn wait_and_snapshot(
        &self,
        id: &str,
        wait_sec: u64,
        stdout_offset: usize,
        stderr_offset: usize,
        compact: bool,
        max_compact_chars: usize,
    ) -> Option<Value> {
        let wait = wait_sec.min(MAX_WAIT_SEC);
        if wait > 0 {
            let notify_opt = {
                let guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
                guard
                    .iter()
                    .find(|j| j.id == id)
                    .filter(|j| !j.status.is_terminal())
                    .map(|j| j.notify.clone())
            };
            if let Some(notify) = notify_opt {
                let _ = tokio::time::timeout(Duration::from_secs(wait), notify.notified()).await;
            }
        }
        let guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let job = guard.iter().find(|j| j.id == id)?;
        let elapsed_ms = job
            .duration_ms
            .unwrap_or_else(|| job.started_at.elapsed().as_millis() as u64);
        let out_slice = slice_from_char_offset(&job.stdout, stdout_offset);
        let err_slice = slice_from_char_offset(&job.stderr, stderr_offset);
        let (stdout_out, stderr_out, compact_meta) = if compact && job.status.is_terminal() {
            let combined = if err_slice.is_empty() {
                out_slice.to_owned()
            } else if out_slice.is_empty() {
                err_slice.to_owned()
            } else {
                format!("{out_slice}\n{err_slice}")
            };
            let ok = job.status == JobStatus::Completed && job.exit_code == Some(0);
            let res = compact_command_output(
                &combined,
                Some(&job.label),
                ok,
                max_compact_chars.clamp(300, 16_000),
            );
            (
                res.summary,
                String::new(),
                Some(json!({
                    "compacted": res.compacted,
                    "framework": res.framework,
                    "saved_pct": res.saved_pct,
                })),
            )
        } else {
            (out_slice.to_owned(), err_slice.to_owned(), None)
        };
        let mut payload = json!({
            "job_id": job.id,
            "label": job.label,
            "status": job.status,
            "exit_code": job.exit_code,
            "duration_ms": elapsed_ms,
            "stdout": stdout_out,
            "stderr": stderr_out,
            "next_stdout_offset": job.stdout.chars().count(),
            "next_stderr_offset": job.stderr.chars().count(),
            "redacted": job.redacted,
        });
        if let Some(meta) = compact_meta {
            payload["compaction"] = meta;
        }
        Some(payload)
    }

    pub fn list(&self, limit: usize) -> Value {
        let cap = limit.clamp(1, MAX_RETAINED_JOBS);
        let guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let items: Vec<Value> = guard
            .iter()
            .rev()
            .take(cap)
            .map(|j| {
                json!({
                    "job_id": j.id,
                    "label": j.label,
                    "status": j.status,
                    "exit_code": j.exit_code,
                    "duration_ms": j.duration_ms.unwrap_or_else(|| {
                        j.started_at.elapsed().as_millis() as u64
                    }),
                })
            })
            .collect();
        json!({ "jobs": items, "count": items.len() })
    }

    pub fn cancel(&self, id: &str) -> Option<Value> {
        let notify = {
            let mut guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            let job = guard.iter_mut().find(|j| j.id == id)?;
            if !job.status.is_terminal() {
                job.cancel.cancel();
                job.status = JobStatus::Cancelled;
                job.duration_ms = Some(job.started_at.elapsed().as_millis() as u64);
            }
            job.notify.clone()
        };
        notify.notify_waiters();
        Some(json!({ "job_id": id, "status": "cancelled" }))
    }
}

fn slice_from_char_offset(text: &str, char_offset: usize) -> &str {
    if char_offset == 0 {
        return text;
    }
    match text.char_indices().nth(char_offset) {
        Some((byte_idx, _)) => &text[byte_idx..],
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn long_poll_wakes_immediately_on_completion_and_tracks_offsets() {
        let mgr = Arc::new(JobManager::new());
        let (id, _) = mgr.register("cargo_check".into(), CancellationToken::new());
        let mgr_bg = mgr.clone();
        let id_bg = id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            mgr_bg.finish(
                &id_bg,
                JobStatus::Completed,
                Some(0),
                "hello world".into(),
                String::new(),
                0,
            );
        });
        let snap = mgr
            .wait_and_snapshot(&id, 5, 0, 0, false, 4000)
            .await
            .unwrap();
        assert_eq!(snap["status"], "completed");
        assert_eq!(snap["stdout"], "hello world");
        assert_eq!(snap["next_stdout_offset"], 11);

        let delta = mgr
            .wait_and_snapshot(&id, 0, 6, 0, false, 4000)
            .await
            .unwrap();
        assert_eq!(delta["stdout"], "world");
    }

    #[test]
    fn cancel_marks_running_job_cancelled_and_lists_jobs() {
        let mgr = JobManager::new();
        let token = CancellationToken::new();
        let (id, _) = mgr.register("test".into(), token.clone());
        let res = mgr.cancel(&id).unwrap();
        assert_eq!(res["status"], "cancelled");
        assert!(token.is_cancelled());
        let listed = mgr.list(10);
        assert_eq!(listed["count"], 1);
    }
}
