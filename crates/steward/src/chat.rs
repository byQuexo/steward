//! Chat over SSE, the user's live event stream, and the Warden approval webhook.

use std::convert::Infallible;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::StreamExt;
use rig_core::message::Message;
use serde::Deserialize;
use serde_json::{json, Value};
use steward_agents::{ChatEvent, Events, TurnInput};
use steward_config::AgentRole;
use tokio_stream::wrappers::ReceiverStream;

use crate::app::{err, Authed, Shared};
use crate::conversations::Conversations;

#[derive(Deserialize)]
pub struct ChatRequest {
    pub message: String,
}

fn sse_event(v: &Value) -> Event {
    let kind = v["type"].as_str().unwrap_or("message").to_string();
    Event::default().event(kind).data(v.to_string())
}

/// The conversation this request belongs to (the user's, or a test session's own).
fn conversation_key(a: &Authed) -> String {
    Conversations::key(&a.principal.subject.id, a.principal.impersonated_by.as_deref())
}

/// `POST /api/chat`: start one turn and stream its events (plus approval updates for this user).
///
/// The run and the recording of its events do not depend on this response: the browser may
/// close the stream (logout, reload, another user approving in the same browser) and pick the
/// turn up again from `GET /api/chat/history` and `GET /api/chat/turns/{id}/events`.
pub async fn chat(State(st): State<Shared>, a: Authed, Json(req): Json<ChatRequest>) -> Response {
    let message = req.message.trim().to_string();
    if message.is_empty() || message.chars().count() > 4000 {
        return err(StatusCode::BAD_REQUEST, "message must be 1-4000 characters");
    }
    let key = conversation_key(&a);
    let history = st.conversations.messages(&key);
    let Ok(turn) = st.conversations.begin(&key, &message) else {
        return err(StatusCode::CONFLICT, "a turn is already running in this conversation");
    };
    let (events, mut rx) = Events::channel();
    let mut bus = st.bus.subscribe(&a.principal.subject.id);
    let (answer_tx, answer_rx) = tokio::sync::oneshot::channel::<Option<String>>();

    let input = TurnInput {
        role: AgentRole::Orchestrator,
        principal: a.principal.clone(),
        token: a.session.access_token.clone(),
        message,
        history,
        session_id: Some(a.session.id.clone()),
        only_tools: None,
    };
    let st2 = st.clone();
    let run = tokio::spawn(async move {
        let answer = match st2.runtime.run(input, events.clone()).await {
            Ok(out) => Some(out.answer),
            Err(e) => {
                events.emit(ChatEvent::Error { message: e });
                events.emit(ChatEvent::Done { answer: String::new(), run_id: String::new(), eur: 0.0 });
                None
            }
        };
        let _ = answer_tx.send(answer);
    });
    st.conversations.set_abort(&key, &turn, run.abort_handle());

    // The recorder: every event of this run into the conversation, whoever is watching.
    let st2 = st.clone();
    let (key2, turn2) = (key.clone(), turn.clone());
    tokio::spawn(async move {
        // Only this run's approvals: the bus also carries decisions on requests this user approves.
        let mut mine: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut bus_open = true;
        loop {
            tokio::select! {
                e = rx.recv() => {
                    let Some(e) = e else { break };
                    let done = matches!(e, ChatEvent::Done { .. });
                    st2.conversations.record(&key2, &turn2, serde_json::to_value(&e).unwrap_or(Value::Null));
                    if done { break; }
                }
                b = bus.recv(), if bus_open => match b {
                    Ok(v) => {
                        let id = v["approval_id"].as_str().unwrap_or_default().to_string();
                        let keep = match v["type"].as_str() {
                            Some("approval_pending") => {
                                mine.insert(id);
                                true
                            }
                            Some("approval_decided") => mine.contains(&id),
                            _ => false,
                        };
                        if keep {
                            st2.conversations.record(&key2, &turn2, v);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(missed = n, "chat recorder lagged behind the event bus");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => bus_open = false,
                },
            }
        }
        // A panicked run drops the sender: the turn ends as an error instead of running forever.
        let answer = answer_rx.await.ok().flatten();
        st2.conversations.finish(&key2, &turn2, answer);
    });

    let mut r = follow(st, key, turn.clone());
    if let Ok(v) = turn.parse() {
        r.headers_mut().insert("x-steward-turn", v);
    }
    r
}

/// Stream a turn's events from the first one, then live until it ends.
fn follow(st: Shared, key: String, turn: String) -> Response {
    let Some(mut changed) = st.conversations.watch(&key, &turn) else { return err(StatusCode::NOT_FOUND, "no such turn") };
    let (tx, rx) = tokio::sync::mpsc::channel::<Event>(256);
    tokio::spawn(async move {
        let mut next = 0;
        while let Some(batch) = st.conversations.events_since(&key, &turn, next) {
            next += batch.events.len();
            for v in &batch.events {
                if tx.send(sse_event(v)).await.is_err() {
                    return;
                }
            }
            if batch.finished {
                break;
            }
            tokio::select! {
                // The browser went away: stop following (the turn itself goes on).
                () = tx.closed() => break,
                // Err: the turn was dropped (conversation cleared), nothing more will come.
                r = changed.changed() => if r.is_err() { break },
            }
        }
    });
    Sse::new(ReceiverStream::new(rx).map(Ok::<_, Infallible>))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
        .into_response()
}

/// `GET /api/chat/turns/{id}/events`: replay a turn of this conversation and follow it live.
pub async fn turn_events(State(st): State<Shared>, a: Authed, Path(id): Path<String>) -> Response {
    let key = conversation_key(&a);
    follow(st, key, id)
}

/// `POST /api/chat/turns/{id}/cancel`: stop a running turn. Its open approval requests are
/// withdrawn, so nobody can approve a write after the user cancelled it.
pub async fn cancel_turn(State(st): State<Shared>, a: Authed, Path(id): Path<String>) -> Response {
    let key = conversation_key(&a);
    let user = a.principal.subject.id.clone();
    let withdraw = |approval: &str| match st.inbox.withdraw(approval, &user) {
        Ok(w) => Some(json!({"type": "approval_decided", "approval_id": w.id, "status": w.status, "votes": w.votes})),
        Err(e) => {
            tracing::debug!(approval = %approval, error = ?e, "nothing to withdraw");
            None
        }
    };
    let Some(pending) = st.conversations.cancel(&key, &id, "Cancelled.", withdraw) else {
        return err(StatusCode::CONFLICT, "the turn is not running");
    };
    tracing::info!(user = %a.principal.subject.id, turn = %id, withdrawn = pending.len(), "turn cancelled");
    Json(json!({"ok": true, "withdrawn": pending})).into_response()
}

/// `GET /api/chat/history`: the conversation's turns with their full event logs (`turns`), and
/// the plain text exchange (`messages`) for simple API clients.
pub async fn history(State(st): State<Shared>, a: Authed) -> Response {
    let key = conversation_key(&a);
    let h = st.conversations.messages(&key);
    let items: Vec<Value> = h
        .iter()
        .filter_map(|m| match m {
            Message::User { content } => content.iter().find_map(|c| match c {
                rig_core::message::UserContent::Text(t) => Some(json!({"role": "user", "text": t.text})),
                _ => None,
            }),
            Message::Assistant(a) => a.content.iter().find_map(|c| match c {
                rig_core::message::AssistantContent::Text(t) => Some(json!({"role": "assistant", "text": t.text})),
                _ => None,
            }),
            _ => None,
        })
        .collect();
    Json(json!({"messages": items, "turns": st.conversations.turns(&key)})).into_response()
}

/// `DELETE /api/chat/history`: start a new conversation (a turn still running keeps its card).
pub async fn clear(State(st): State<Shared>, a: Authed) -> Response {
    st.conversations.clear(&conversation_key(&a));
    Json(json!({"ok": true})).into_response()
}

/// `GET /api/events`: live updates for this user (approval requests to decide, decisions).
pub async fn events(State(st): State<Shared>, a: Authed) -> Response {
    let mut bus = st.bus.subscribe(&a.principal.subject.id);
    let (tx, rx) = tokio::sync::mpsc::channel::<Event>(64);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                // The browser went away (EventSource reconnects on every page load): stop now,
                // not at the next event for this user, which may never come.
                () = tx.closed() => break,
                b = bus.recv() => match b {
                    Ok(v) => if tx.send(sse_event(&v)).await.is_err() { break },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => tracing::warn!(missed = n, "live stream lagged"),
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                },
            }
        }
    });
    Sse::new(ReceiverStream::new(rx).map(Ok::<_, Infallible>))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

/// `POST /hooks/warden/approval`: Warden's webhook protocol v1. Held open until decided.
pub async fn warden_webhook(State(st): State<Shared>, headers: HeaderMap, body: Bytes) -> Response {
    let sig = headers.get("x-warden-signature").or_else(|| headers.get("x-agent-scope-signature")).and_then(|v| v.to_str().ok());
    if !st.inbox.verify_signature(&body, sig) {
        return err(StatusCode::UNAUTHORIZED, "bad signature");
    }
    let Ok(req) = serde_json::from_slice::<Value>(&body) else { return err(StatusCode::BAD_REQUEST, "invalid JSON") };
    if req["v"] != 1 {
        return err(StatusCode::BAD_REQUEST, "unsupported protocol version");
    }
    Json(st.inbox.request(req).await).into_response()
}
