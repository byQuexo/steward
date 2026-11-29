#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A conversation belongs to the user, not to the browser session: a turn waiting for an
//! approval survives the requester logging out (to log in as the approver in the same browser)
//! and comes back, finished, after the next login. Cancelling a turn withdraws its approvals.

use std::time::Duration;

use serde_json::{json, Value};
use steward::dev::{dev_app, DevApp, DevOptions};
use steward::stack::{ApproverMode, Stack, StackOptions};
use steward_config::Profile;

struct Env {
    base: String,
    stack: Stack,
    _app: DevApp,
}

async fn env() -> Env {
    std::env::remove_var("OPENROUTER_API_KEY");
    let profile = Profile::load(concat!(env!("CARGO_MANIFEST_DIR"), "/../../profiles/acme")).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let opts = StackOptions {
        approver: ApproverMode::Webhook { url: format!("{base}/hooks/warden/approval"), secret: None },
        ..Default::default()
    };
    let stack = Stack::start(profile, opts).await.unwrap();
    let app = dev_app(&stack, DevOptions { public_url: base.clone(), ui_dir: None, data_dir: None, otlp_traces: None, offline: true })
        .await
        .unwrap();
    let router = steward::app::router(app.state.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Env { base, stack, _app: app }
}

struct B {
    base: String,
    http: reqwest::Client,
}

impl B {
    async fn login(base: &str, user: &str) -> B {
        let http = reqwest::Client::builder().cookie_store(true).build().unwrap();
        let r = http.post(format!("{base}/api/dev-login")).header("x-steward", "1").json(&json!({"user": user})).send().await.unwrap();
        assert!(r.status().is_success(), "login {user}");
        B { base: base.into(), http }
    }
    async fn get(&self, path: &str) -> reqwest::Response {
        self.http.get(format!("{}{path}", self.base)).send().await.unwrap()
    }
    async fn post(&self, path: &str, body: Value) -> reqwest::Response {
        self.http.post(format!("{}{path}", self.base)).header("x-steward", "1").json(&body).send().await.unwrap()
    }
    /// The first request this user may decide (or confirm), waiting for it to show up.
    async fn first_to_decide(&self) -> Value {
        for _ in 0..200 {
            let v: Value = self.get("/api/approvals").await.json().await.unwrap();
            if let Some(a) = v["to_decide"].as_array().and_then(|a| a.first()) {
                return a.clone();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("nothing to decide");
    }
    async fn history(&self) -> Value {
        self.get("/api/chat/history").await.json().await.unwrap()
    }
}

fn sse_events(text: &str) -> Vec<Value> {
    text.split("\n\n")
        .filter_map(|b| b.lines().find_map(|l| l.strip_prefix("data:")))
        .filter_map(|d| serde_json::from_str(d.trim()).ok())
        .collect()
}

/// Start a turn in a browser tab that is later closed (the task is aborted mid-stream).
fn start_in_tab(base: &str, user: &'static str, message: &'static str) -> tokio::task::JoinHandle<()> {
    let base = base.to_string();
    tokio::spawn(async move {
        let b = B::login(&base, user).await;
        let _ = b.post("/api/chat", json!({"message": message})).await.text().await;
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_waiting_for_approval_survives_logout_and_comes_back_after_login() {
    let e = env().await;
    let sven = B::login(&e.base, "sven").await;
    let tab = start_in_tab(&e.base, "sven", "Set deal d-1007 to 80,000 euros");

    // Sven confirms his own request, then logs out to let Sara approve in the same browser.
    let held = sven.first_to_decide().await;
    let id = held["id"].as_str().unwrap().to_string();
    assert_eq!(sven.post(&format!("/api/approvals/{id}"), json!({"decision": "approve"})).await.status(), 200);
    tab.abort();
    assert_eq!(sven.post("/api/logout", json!({})).await.status(), 200);
    assert_eq!(sven.get("/api/me").await.status(), 401);

    let sara = B::login(&e.base, "sara").await;
    assert_eq!(sara.first_to_decide().await["id"], id.as_str());
    assert_eq!(sara.post(&format!("/api/approvals/{id}"), json!({"decision": "approve"})).await.status(), 200);
    assert_eq!(sara.post("/api/logout", json!({})).await.status(), 200);

    // Sven is back: the whole turn is there, finished while nobody watched.
    let sven = B::login(&e.base, "sven").await;
    let mut turn = Value::Null;
    for _ in 0..200 {
        let h = sven.history().await;
        turn = h["turns"][0].clone();
        if turn["status"] == "done" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(turn["status"], "done", "{turn:#}");
    assert_eq!(turn["question"], "Set deal d-1007 to 80,000 euros");
    let events = turn["events"].as_array().unwrap();
    let has = |t: &str| events.iter().any(|e| e["type"] == t);
    assert!(has("approval_pending") && has("approval_decided"), "the approval card comes back: {events:#?}");
    assert!(events.iter().any(|e| e["type"] == "tool_result" && e["ok"] == true), "{events:#?}");
    assert_eq!(events.last().unwrap()["type"], "done");
    assert!(e.stack.effects.executed("crm.update_deal"));
    assert_eq!(sven.history().await["messages"].as_array().unwrap().len(), 2, "the exchange is in the model history");

    // Following a finished turn replays it and ends.
    let tid = turn["id"].as_str().unwrap();
    let replay = sse_events(&sven.get(&format!("/api/chat/turns/{tid}/events")).await.text().await.unwrap());
    assert_eq!(replay.len(), events.len());

    // Other users never see it.
    let sara = B::login(&e.base, "sara").await;
    assert!(sara.history().await["turns"].as_array().unwrap().is_empty());
    assert_eq!(sara.get(&format!("/api/chat/turns/{tid}/events")).await.status(), 404);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_a_turn_withdraws_its_approval_and_frees_the_conversation() {
    let e = env().await;
    let sven = B::login(&e.base, "sven").await;
    let tab = start_in_tab(&e.base, "sven", "Set deal d-1007 to 80,000 euros");
    let held = sven.first_to_decide().await;
    let approval = held["id"].as_str().unwrap().to_string();
    let running = sven.history().await["turns"][0].clone();
    assert_eq!(running["status"], "running");
    // Another tab cannot start a second turn meanwhile.
    assert_eq!(sven.post("/api/chat", json!({"message": "hello"})).await.status(), 409);

    let tid = running["id"].as_str().unwrap();
    let r: Value = sven.post(&format!("/api/chat/turns/{tid}/cancel"), json!({})).await.json().await.unwrap();
    assert_eq!(r["withdrawn"], json!([approval]), "{r}");
    tab.abort();
    // The request is gone for good: nobody can approve it any more.
    assert_eq!(sven.post(&format!("/api/approvals/{approval}"), json!({"decision": "approve"})).await.status(), 409);
    let mine: Value = sven.get("/api/approvals").await.json().await.unwrap();
    let it = mine["mine"].as_array().unwrap().iter().find(|a| a["id"] == approval.as_str()).unwrap().clone();
    assert_eq!(it["status"], "denied", "{it:#}");
    assert!(!e.stack.effects.executed("crm.update_deal"));

    let turn = sven.history().await["turns"][0].clone();
    assert_ne!(turn["status"], "running");
    // After a reload the card must show as withdrawn, not as still waiting for Sven.
    let decided = turn["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "approval_decided" && e["approval_id"] == approval.as_str())
        .cloned();
    assert_eq!(decided.expect("the withdrawal is in the turn's log")["status"], "denied");
    assert_eq!(sven.post(&format!("/api/chat/turns/{tid}/cancel"), json!({})).await.status(), 409);
    // The conversation is free again.
    let r = sven.post("/api/chat", json!({"message": "Which deals do I have in DACH?"})).await;
    assert_eq!(r.status(), 200);
    let _ = r.text().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_answer_carries_the_security_headers_and_ready_checks_the_gateway() {
    let e = env().await;
    let r = reqwest::get(format!("{}/api/info", e.base)).await.unwrap();
    let csp = r.headers()["content-security-policy"].to_str().unwrap().to_string();
    assert!(csp.contains("img-src 'self'") && csp.contains("frame-ancestors 'none'"), "{csp}");
    assert_eq!(r.headers()["x-content-type-options"], "nosniff");
    let ready = reqwest::get(format!("{}/ready", e.base)).await.unwrap();
    assert_eq!(ready.status(), 200, "{}", ready.text().await.unwrap());
}
