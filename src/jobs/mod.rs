//! Background & stopped job table with POSIX process-group foreground/background control.

use crate::sys::proc::{kill_pid, waitpid_any_nohang, waitpid_blocking, WaitStatus};
use crate::sys::tty::{is_tty, tcsetpgrp_fd};

/// Lifecycle state of a tracked job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Running,
    Stopped(i32),
    Done(i32),
}

/// Entry representing a background or stopped pipeline/command.
#[derive(Debug, Clone)]
pub struct Job {
    pub id: usize,
    pub pgid: libc::pid_t,
    pub pids: Vec<libc::pid_t>,
    pub command: String,
    pub status: JobStatus,
    pub notified: bool,
}

/// Shell job table managing background/stopped jobs and `SIGCHLD` reaping.
#[derive(Debug, Default)]
pub struct JobTable {
    jobs: Vec<Job>,
    exited_pids: Vec<(libc::pid_t, i32)>,
    current_id: Option<usize>,
    previous_id: Option<usize>,
}

impl JobTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn jobs(&self) -> &[Job] {
        &self.jobs
    }

    pub fn active_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|j| !matches!(j.status, JobStatus::Done(_)))
            .count()
    }

    pub fn add_job(
        &mut self,
        pgid: libc::pid_t,
        pids: Vec<libc::pid_t>,
        command: String,
        status: JobStatus,
    ) -> usize {
        let id = self.next_free_id();
        self.previous_id = self.current_id;
        self.current_id = Some(id);
        self.jobs.push(Job {
            id,
            pgid,
            pids,
            command,
            status,
            notified: false,
        });
        id
    }

    fn next_free_id(&self) -> usize {
        let mut id = 1;
        while self.jobs.iter().any(|j| j.id == id) {
            id += 1;
        }
        id
    }

    /// Reaps any exited or stopped children without blocking.
    pub fn poll_and_reap(&mut self) {
        while let Ok(Some((pid, st))) = waitpid_any_nohang() {
            self.update_pid_status(pid, st);
        }
    }

    fn update_pid_status(&mut self, pid: libc::pid_t, st: WaitStatus) {
        for job in &mut self.jobs {
            if job.pids.contains(&pid) || job.pgid == pid {
                match st {
                    WaitStatus::Exited(c) => {
                        job.pids.retain(|&p| p != pid);
                        if job.pids.is_empty() {
                            job.status = JobStatus::Done(c);
                            job.notified = false;
                        }
                    }
                    WaitStatus::Signaled(sig) => {
                        job.pids.retain(|&p| p != pid);
                        if job.pids.is_empty() {
                            job.status = JobStatus::Done(128 + sig);
                            job.notified = false;
                        }
                    }
                    WaitStatus::Stopped(sig) => {
                        job.status = JobStatus::Stopped(sig);
                        job.notified = false;
                    }
                    WaitStatus::Continued => {
                        job.status = JobStatus::Running;
                        job.notified = false;
                    }
                }
                return;
            }
        }
        if matches!(st, WaitStatus::Exited(_) | WaitStatus::Signaled(_)) {
            if self.exited_pids.len() >= 64 {
                self.exited_pids.remove(0);
            }
            self.exited_pids.push((pid, st.exit_code()));
        }
    }

    /// Collects human-readable notifications for completed/stopped jobs and purges finished entries.
    pub fn take_notifications(&mut self) -> Vec<String> {
        self.poll_and_reap();
        let mut msgs = Vec::new();
        for job in &mut self.jobs {
            if !job.notified {
                match job.status {
                    JobStatus::Done(code) => {
                        let tag = if code == 0 {
                            "Done".to_owned()
                        } else {
                            format!("Exit {code}")
                        };
                        msgs.push(format!("[{}]  {tag}\t\t{}", job.id, job.command));
                        job.notified = true;
                    }
                    JobStatus::Stopped(sig) => {
                        msgs.push(format!("[{}]  Stopped({sig})\t{}", job.id, job.command));
                        job.notified = true;
                    }
                    JobStatus::Running => {}
                }
            }
        }
        self.jobs
            .retain(|j| !matches!(j.status, JobStatus::Done(_)));
        msgs
    }

    /// Resolves a job spec (`%1`, `%+`, `%%`, `%-`, `%prefix`, or raw job id / pid).
    pub fn resolve_spec(&self, spec: Option<&str>) -> Result<usize, String> {
        let Some(raw) = spec else {
            return self
                .current_id
                .filter(|id| self.jobs.iter().any(|j| j.id == *id))
                .or_else(|| self.jobs.last().map(|j| j.id))
                .ok_or_else(|| "no current job".to_owned());
        };
        let s = raw.strip_prefix('%').unwrap_or(raw);
        if s.is_empty() || s == "+" || s == "%" {
            return self
                .current_id
                .filter(|id| self.jobs.iter().any(|j| j.id == *id))
                .or_else(|| self.jobs.last().map(|j| j.id))
                .ok_or_else(|| format!("{raw}: no such job"));
        }
        if s == "-" {
            return self
                .previous_id
                .filter(|id| self.jobs.iter().any(|j| j.id == *id))
                .or_else(|| self.jobs.first().map(|j| j.id))
                .ok_or_else(|| format!("{raw}: no such job"));
        }
        if let Ok(num) = s.parse::<usize>() {
            if self.jobs.iter().any(|j| j.id == num) {
                return Ok(num);
            }
            if let Some(j) = self.jobs.iter().find(|j| j.pgid == num as libc::pid_t) {
                return Ok(j.id);
            }
        }
        if let Some(j) = self.jobs.iter().rev().find(|j| j.command.starts_with(s)) {
            return Ok(j.id);
        }
        Err(format!("{raw}: no such job"))
    }

    /// Brings a job to the foreground, handing over TTY control and waiting for exit or stop.
    pub fn foreground_job(
        &mut self,
        job_id: usize,
        shell_pgid: libc::pid_t,
    ) -> Result<i32, String> {
        let idx = self
            .jobs
            .iter()
            .position(|j| j.id == job_id)
            .ok_or_else(|| format!("%{job_id}: no such job"))?;
        let pgid = self.jobs[idx].pgid;
        let pids = self.jobs[idx].pids.clone();
        self.jobs[idx].status = JobStatus::Running;

        let interactive_tty = is_tty(0);
        if interactive_tty {
            let _ = tcsetpgrp_fd(0, pgid);
        }
        let _ = kill_pid(-pgid, libc::SIGCONT);

        let mut last_status = 0;
        let mut stopped_sig = None;
        for pid in pids {
            match waitpid_blocking(pid, true) {
                Ok(WaitStatus::Stopped(sig)) => {
                    stopped_sig = Some(sig);
                    last_status = 128 + sig;
                    break;
                }
                Ok(st) => last_status = st.exit_code(),
                Err(_) => {}
            }
        }
        if interactive_tty {
            let _ = tcsetpgrp_fd(0, shell_pgid);
        }
        if let Some(sig) = stopped_sig {
            if let Some(j) = self.jobs.iter_mut().find(|j| j.id == job_id) {
                j.status = JobStatus::Stopped(sig);
                j.notified = false;
            }
        } else {
            self.jobs.retain(|j| j.id != job_id);
        }
        Ok(last_status)
    }

    /// Resumes a stopped job in the background.
    pub fn background_job(&mut self, job_id: usize) -> Result<String, String> {
        let job = self
            .jobs
            .iter_mut()
            .find(|j| j.id == job_id)
            .ok_or_else(|| format!("%{job_id}: no such job"))?;
        job.status = JobStatus::Running;
        job.notified = true;
        let _ = kill_pid(-job.pgid, libc::SIGCONT);
        Ok(format!("[{}] {} &", job.id, job.command))
    }

    /// Waits for a specific job or PID to finish.
    pub fn wait_pid_or_job(&mut self, target: Option<&str>) -> i32 {
        self.poll_and_reap();
        let Some(spec) = target else {
            let pids: Vec<libc::pid_t> = self
                .jobs
                .iter()
                .filter(|j| matches!(j.status, JobStatus::Running))
                .flat_map(|j| j.pids.iter().copied())
                .collect();
            for pid in pids {
                let _ = waitpid_blocking(pid, false);
            }
            self.jobs.clear();
            return 0;
        };
        if let Ok(pid) = spec.parse::<libc::pid_t>() {
            if let Some(pos) = self.exited_pids.iter().position(|&(p, _)| p == pid) {
                return self.exited_pids.remove(pos).1;
            }
            if let Some(done) = self
                .jobs
                .iter()
                .find(|j| j.pgid == pid && matches!(j.status, JobStatus::Done(_)))
            {
                let code = match done.status {
                    JobStatus::Done(c) => c,
                    _ => 0,
                };
                self.jobs.retain(|j| j.pgid != pid);
                return code;
            }
            let code = match waitpid_blocking(pid, false) {
                Ok(st) => st.exit_code(),
                Err(_) => 127,
            };
            self.jobs.retain(|j| j.pgid != pid);
            return code;
        }
        if let Ok(jid) = self.resolve_spec(Some(spec)) {
            if let Some(idx) = self.jobs.iter().position(|j| j.id == jid) {
                let pids = self.jobs[idx].pids.clone();
                let mut code = 0;
                for pid in pids {
                    if let Ok(st) = waitpid_blocking(pid, false) {
                        code = st.exit_code();
                    }
                }
                self.jobs.remove(idx);
                return code;
            }
        }
        127
    }

    /// Waits for any single child (or one of `targets` if non-empty), returning `(pid, exit_code)`.
    pub fn wait_any_single(&mut self, targets: &[String]) -> Option<(libc::pid_t, i32)> {
        let wanted: Vec<libc::pid_t> = targets
            .iter()
            .filter_map(|t| {
                t.parse::<libc::pid_t>().ok().or_else(|| {
                    self.resolve_spec(Some(t))
                        .ok()
                        .and_then(|jid| self.jobs.iter().find(|j| j.id == jid).map(|j| j.pgid))
                })
            })
            .collect();
        self.poll_and_reap();
        let matches_pid = |p: libc::pid_t| wanted.is_empty() || wanted.contains(&p);
        if let Some(pos) = self.exited_pids.iter().position(|&(p, _)| matches_pid(p)) {
            return Some(self.exited_pids.remove(pos));
        }
        if let Some(pos) = self
            .jobs
            .iter()
            .position(|j| matches!(j.status, JobStatus::Done(_)) && matches_pid(j.pgid))
        {
            let j = self.jobs.remove(pos);
            let code = match j.status {
                JobStatus::Done(c) => c,
                _ => 0,
            };
            return Some((j.pgid, code));
        }
        loop {
            let mut status: libc::c_int = 0;
            // SAFETY: Valid stack integer pointer passed to POSIX `waitpid(-1, ...)`.
            let rc = unsafe { libc::waitpid(-1, &mut status, 0) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return None;
            }
            let st = crate::sys::proc::decode_wait_status(status);
            let code = st.exit_code();
            self.jobs.retain(|j| j.pgid != rc);
            if matches_pid(rc) {
                return Some((rc, code));
            }
            if self.exited_pids.len() >= 64 {
                self.exited_pids.remove(0);
            }
            self.exited_pids.push((rc, code));
        }
    }

    pub fn disown_job(&mut self, job_id: usize) -> Result<(), String> {
        let before = self.jobs.len();
        self.jobs.retain(|j| j.id != job_id);
        if self.jobs.len() == before {
            return Err(format!("disown: %{job_id}: no such job"));
        }
        Ok(())
    }

    pub fn disown_all(&mut self) {
        self.jobs.clear();
    }

    pub fn format_marker(&self, job_id: usize) -> char {
        if self.current_id == Some(job_id) {
            '+'
        } else if self.previous_id == Some(job_id) {
            '-'
        } else {
            ' '
        }
    }
}
