//! Conversations per user, independent of browser sessions.
//!
//! A turn can outlive the browser tab that started it: a held write waits for an approver, who
//! may be the same person in the same browser after logging out and back in as someone else.
//! So the server owns the conversation: the model history (text, for the next turn) and every
//! turn's full event log (tool calls, decisions, approval cards, citations, the answer). A
//! client that comes back replays the log and, while the turn still runs, follows it live.
//!
//! The key is the user, or the user plus the operator for a read-only test session, so a test
//! session never mixes into the real user's conversation.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rig_core::message::Message;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::watch;

/// Model history kept per conversation (messages, user and assistant).
const MAX_MESSAGES: usize = 40;
/// Turns kept per conversation for the UI.
const MAX_TURNS: usize = 50;
/// Events kept per turn. Past this, token events are dropped (the final `done` event carries
/// the whole answer) and other events up to twice the limit.
const MAX_EVENTS: usize = 4000;
/// Conversations untouched for this long are dropped (when no turn runs).
const RETENTION: Duration = Duration::from_secs(7 * 24 * 3600);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnStatus {
    Running,
    Done,
    Error,
}

struct TurnRecord {
    id: String,
    question: String,
    started_ms: u64,
    status: TurnStatus,
    events: Vec<Value>,
    /// Bumped on every new event and on the end of the turn.
    changed: watch::Sender<u64>,
    /// Stops the run (cancel).
    abort: Option<tokio::task::AbortHandle>,
}

struct Conversation {
    messages: Vec<Message>,
    turns: VecDeque<TurnRecord>,
    touched: Instant,
}

impl Default for Conversation {
    fn default() -> Self {
        Self { messages: vec![], turns: VecDeque::new(), touched: Instant::now() }
    }
}

impl Conversation {
    fn running(&self) -> bool {
        self.turns.iter().any(|t| t.status == TurnStatus::Running)
    }

    fn turn_mut(&mut self, id: &str) -> Option<&mut TurnRecord> {
        self.turns.iter_mut().find(|t| t.id == id)
    }
}

/// A turn is already running in this conversation.
#[derive(Debug)]
pub struct Busy;

/// Events of a turn from some index on, and whether the turn has ended with them.
pub struct Batch {
    pub events: Vec<Value>,
    pub finished: bool,
}

#[derive(Default)]
pub struct Conversations {
    inner: Mutex<HashMap<String, Conversation>>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or_default()
}

impl Conversations {
    /// The conversation a session belongs to.
    pub fn key(user: &str, impersonated_by: Option<&str>) -> String {
        match impersonated_by {
            Some(op) => format!("{user}#test-as:{op}"),
            None => user.to_string(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Conversation>> {
        // A panic while holding the lock leaves plain data behind; keep serving it.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The model history for the next turn.
    pub fn messages(&self, key: &str) -> Vec<Message> {
        self.lock().get(key).map(|c| c.messages.clone()).unwrap_or_default()
    }

    /// Start a turn; refused while another one runs in this conversation.
    pub fn begin(&self, key: &str, question: &str) -> Result<String, Busy> {
        let mut m = self.lock();
        m.retain(|k, c| k == key || c.running() || c.touched.elapsed() < RETENTION);
        let c = m.entry(key.to_string()).or_default();
        if c.running() {
            return Err(Busy);
        }
        let id = format!("turn-{}", hex::encode(rand::random::<[u8; 12]>()));
        c.turns.push_back(TurnRecord {
            id: id.clone(),
            question: question.to_string(),
            started_ms: now_ms(),
            status: TurnStatus::Running,
            events: vec![],
            changed: watch::channel(0).0,
            abort: None,
        });
        while c.turns.len() > MAX_TURNS {
            c.turns.pop_front();
        }
        c.touched = Instant::now();
        Ok(id)
    }

    /// Append one event to a running turn. A `done` event ends it.
    pub fn record(&self, key: &str, turn: &str, event: Value) {
        let mut m = self.lock();
        let Some(t) = m.get_mut(key).and_then(|c| c.turn_mut(turn)) else { return };
        if t.status != TurnStatus::Running {
            return;
        }
        let kind = event["type"].as_str().unwrap_or_default();
        let full = if kind == "token" { t.events.len() >= MAX_EVENTS } else { t.events.len() >= 2 * MAX_EVENTS };
        if kind == "done" {
            t.status = TurnStatus::Done;
        }
        if !full || kind == "done" {
            t.events.push(event);
        }
        t.changed.send_modify(|n| *n += 1);
    }

    /// The turn's run ended. On success the exchange joins the model history; a turn that never
    /// reported `done` (the run failed or panicked) ends as an error with a closing event, so a
    /// client following it stops waiting.
    pub fn finish(&self, key: &str, turn: &str, answer: Option<String>) {
        let mut m = self.lock();
        let Some(c) = m.get_mut(key) else { return };
        c.touched = Instant::now();
        let mut question = None;
        if let Some(t) = c.turn_mut(turn) {
            if t.status == TurnStatus::Running {
                t.status = TurnStatus::Error;
                t.events.push(json!({"type": "error", "message": "the run ended without an answer"}));
                t.events.push(json!({"type": "done", "answer": "", "run_id": "", "eur": 0.0}));
            }
            t.changed.send_modify(|n| *n += 1);
            question = Some(t.question.clone());
        }
        if let (Some(q), Some(a)) = (question, answer) {
            c.messages.push(Message::user(q));
            c.messages.push(Message::assistant(a));
            let len = c.messages.len();
            if len > MAX_MESSAGES {
                c.messages.drain(..len - MAX_MESSAGES);
            }
        }
    }

    /// Remember how to stop the turn's run.
    pub fn set_abort(&self, key: &str, turn: &str, handle: tokio::task::AbortHandle) {
        if let Some(t) = self.lock().get_mut(key).and_then(|c| c.turn_mut(turn)) {
            t.abort = Some(handle);
        }
    }

    /// Cancel a running turn: stop the run, withdraw the approvals it still waits for and close
    /// the turn with a notice. `withdraw` is called for each open approval id and returns the
    /// decision event to record, so the turn's log shows the card as decided when it is replayed
    /// (the inbox's own event arrives after the turn has ended and would be ignored). Returns the
    /// withdrawn ids, or `None` when the turn is unknown or has already ended.
    pub fn cancel(&self, key: &str, turn: &str, notice: &str, mut withdraw: impl FnMut(&str) -> Option<Value>) -> Option<Vec<String>> {
        let mut m = self.lock();
        let t = m.get_mut(key)?.turn_mut(turn)?;
        if t.status != TurnStatus::Running {
            return None;
        }
        if let Some(h) = t.abort.take() {
            h.abort();
        }
        let mut pending: Vec<String> = vec![];
        for e in &t.events {
            let id = e["approval_id"].as_str().unwrap_or_default().to_string();
            match e["type"].as_str() {
                Some("approval_pending") if !pending.contains(&id) => pending.push(id),
                Some("approval_decided") => pending.retain(|p| *p != id),
                _ => {}
            }
        }
        for id in &pending {
            if let Some(decided) = withdraw(id) {
                t.events.push(decided);
            }
        }
        t.status = TurnStatus::Done;
        t.events.push(json!({"type": "error", "message": notice}));
        t.events.push(json!({"type": "done", "answer": "", "run_id": "", "eur": 0.0}));
        t.changed.send_modify(|n| *n += 1);
        Some(pending)
    }

    /// Watch a turn for changes; subscribe before reading so no event is missed.
    pub fn watch(&self, key: &str, turn: &str) -> Option<watch::Receiver<u64>> {
        let m = self.lock();
        let t = m.get(key)?.turns.iter().find(|t| t.id == turn)?;
        Some(t.changed.subscribe())
    }

    /// The events from index `from` on; `None` when the turn is gone (cleared).
    pub fn events_since(&self, key: &str, turn: &str, from: usize) -> Option<Batch> {
        let m = self.lock();
        let t = m.get(key)?.turns.iter().find(|t| t.id == turn)?;
        let events = t.events.get(from..).map(<[Value]>::to_vec).unwrap_or_default();
        Some(Batch { finished: t.status != TurnStatus::Running && from + events.len() >= t.events.len(), events })
    }

    /// Every kept turn with its events, oldest first.
    pub fn turns(&self, key: &str) -> Vec<Value> {
        let m = self.lock();
        let Some(c) = m.get(key) else { return vec![] };
        c.turns
            .iter()
            .map(|t| json!({"id": t.id, "question": t.question, "status": t.status, "started_ms": t.started_ms, "events": t.events}))
            .collect()
    }

    /// Forget a conversation, except a turn that is still running (it keeps its card).
    pub fn clear(&self, key: &str) {
        let mut m = self.lock();
        let Some(c) = m.get_mut(key) else { return };
        c.messages.clear();
        c.turns.retain(|t| t.status == TurnStatus::Running);
        if c.turns.is_empty() {
            m.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_survives_without_any_client_and_ends_once() {
        let c = Conversations::default();
        let key = Conversations::key("sven", None);
        let id = c.begin(&key, "Set deal d-1007 to 80,000 euros").unwrap();
        assert!(c.begin(&key, "again").is_err(), "one running turn per conversation");
        c.record(&key, &id, json!({"type": "approval_pending", "approval_id": "a1"}));
        let w = c.watch(&key, &id).unwrap();
        c.record(&key, &id, json!({"type": "done", "answer": "Done.", "run_id": "r", "eur": 0.0}));
        assert!(w.has_changed().unwrap());
        c.finish(&key, &id, Some("Done.".into()));
        let b = c.events_since(&key, &id, 0).unwrap();
        assert_eq!(b.events.len(), 2);
        assert!(b.finished);
        assert_eq!(c.messages(&key).len(), 2);
        // Late events after the end are ignored; the next turn may start.
        c.record(&key, &id, json!({"type": "token", "text": "x"}));
        assert_eq!(c.events_since(&key, &id, 0).unwrap().events.len(), 2);
        assert!(c.begin(&key, "next").is_ok());
    }

    #[test]
    fn a_run_without_done_ends_as_error_and_test_sessions_are_separate() {
        let c = Conversations::default();
        let key = Conversations::key("hanna", None);
        let test = Conversations::key("hanna", Some("ines"));
        assert_ne!(key, test);
        let id = c.begin(&key, "q").unwrap();
        assert!(c.begin(&test, "q").is_ok(), "the test session has its own conversation");
        c.finish(&key, &id, None);
        let turns = c.turns(&key);
        assert_eq!(turns[0]["status"], "error");
        assert_eq!(turns[0]["events"].as_array().unwrap().last().unwrap()["type"], "done");
        assert!(c.messages(&key).is_empty());
    }

    #[tokio::test]
    async fn cancel_stops_the_run_and_names_the_open_approvals() {
        let c = Conversations::default();
        let id = c.begin("sven", "q").unwrap();
        let run = tokio::spawn(std::future::pending::<()>());
        c.set_abort("sven", &id, run.abort_handle());
        c.record("sven", &id, json!({"type": "approval_pending", "approval_id": "a1"}));
        c.record("sven", &id, json!({"type": "approval_pending", "approval_id": "a2"}));
        c.record("sven", &id, json!({"type": "approval_decided", "approval_id": "a1"}));
        let withdraw = |a: &str| Some(json!({"type": "approval_decided", "approval_id": a, "status": "denied"}));
        assert_eq!(c.cancel("sven", &id, "Cancelled.", withdraw).unwrap(), vec!["a2".to_string()]);
        assert!(run.await.unwrap_err().is_cancelled());
        assert!(c.cancel("sven", &id, "Cancelled.", withdraw).is_none(), "only once");
        let log = c.events_since("sven", &id, 0).unwrap();
        assert!(log.finished);
        // Replayed later, the withdrawn card is decided, not waiting.
        assert!(log.events.iter().any(|e| e["type"] == "approval_decided" && e["approval_id"] == "a2" && e["status"] == "denied"));
        assert!(c.begin("sven", "next").is_ok());
    }

    #[test]
    fn clear_keeps_a_running_turn() {
        let c = Conversations::default();
        let done = c.begin("u", "a").unwrap();
        c.finish("u", &done, Some("A".into()));
        let running = c.begin("u", "b").unwrap();
        c.clear("u");
        let turns = c.turns("u");
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0]["id"], running.as_str());
        assert!(c.messages("u").is_empty());
    }
}
