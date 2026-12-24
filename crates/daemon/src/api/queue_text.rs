//! Types the recorded text of a queue task into the session opened for it.

use super::*;

/// What the session of a queue task still has to receive. Only in memory: after a restart nothing
/// is typed again.
pub(super) struct PendingText {
    /// `None` once the text was typed and only Enter is left.
    text: Option<String>,
    pub(super) due: Instant,
    latest: Instant,
}
impl PendingText {
    /// Waits for the first output, at most `max_wait_ms`.
    pub(super) fn new(text: &str, max_wait_ms: u64) -> Self {
        let latest = Instant::now() + Duration::from_millis(max_wait_ms);
        Self {
            text: Some(typed(text)),
            due: latest,
            latest,
        }
    }
    /// Output puts the text off until the session is quiet; Enter keeps its own time.
    pub(super) fn output_seen(&mut self, quiet_ms: u64) {
        if self.text.is_some() {
            let quiet = Instant::now() + Duration::from_millis(quiet_ms);
            self.due = quiet.min(self.latest);
        }
    }
}

/// `text` on one line and free of control characters, so that nothing in it submits a part of it
/// or reaches the terminal as a sequence: each run of them becomes one space, none at the ends.
pub(super) fn typed(text: &str) -> String {
    text.split(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Service {
    pub(super) fn queue_text_due(&self) -> Option<Instant> {
        self.queue_texts.values().map(|pending| pending.due).min()
    }
    /// Writes the pending text, or the Enter after it, that is due first. Each is written once: a
    /// write that fails ends the task and closes its session. Only a lost host is an error.
    pub(super) async fn send_queue_text(&mut self) -> Result<(), ApiError> {
        let first = self.queue_texts.iter().min_by_key(|(_, p)| p.due);
        let Some((id, text)) = first.map(|(id, p)| (id.clone(), p.text.clone())) else {
            return Ok(());
        };
        // The session was closed or lost: its task already has an outcome.
        if !self.queue_runs.contains_key(&id) {
            self.queue_texts.remove(&id);
            return Ok(());
        }
        let data = STANDARD.encode(text.as_deref().unwrap_or("\r"));
        let params = json!({"session_id": id, "data": data});
        let deadline = Instant::now() + Duration::from_millis(self.config.host_timeout_ms);
        // The entry stays during the write: a session that ends meanwhile did not get its text.
        let written = self.execute("session.write", &params, None, deadline).await;
        let Some(mut pending) = self.queue_texts.remove(&id) else {
            return Ok(());
        };
        match written {
            Ok(_) if text.is_some() && self.config.queue_text_submit => {
                pending.text = None;
                pending.due =
                    Instant::now() + Duration::from_millis(self.config.queue_text_submit_delay_ms);
                self.queue_texts.insert(id, pending);
            }
            Ok(_) => (),
            Err(ApiError::Unavailable) => return Err(ApiError::Unavailable),
            Err(_) => {
                eprintln!("ads-daemon: queue task text not sent; closing its session");
                if let Some(run) = self.queue_runs.remove(&id) {
                    self.ended_runs.push_back((run, TaskOutcome::TextNotSent));
                }
                if let Some(session) = self.sessions.get(&id)
                    && let Ok(session_id) = SessionId::new(&id)
                {
                    let generation = session.generation;
                    self.schedule_close(&session_id, generation);
                }
            }
        }
        Ok(())
    }
}
