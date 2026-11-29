#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Every demo scenario of every profile, replayed over HTTP against the full stack.

use std::path::Path;

async fn replay(profile: &str) {
    std::env::remove_var("OPENROUTER_API_KEY");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../profiles").join(profile);
    let results = steward::replay::run_all(&dir).await.unwrap();
    assert!(!results.is_empty(), "no scenarios in {profile}");
    let mut failed = Vec::new();
    for r in &results {
        println!("{} {:<24} {:>4} events {:>6} ms  {}", if r.passed { "PASS" } else { "FAIL" }, r.id, r.events, r.millis, r.title);
        for f in &r.failures {
            println!("       {f}");
        }
        if !r.passed {
            failed.push(r.id.clone());
        }
    }
    assert!(failed.is_empty(), "failed scenarios: {failed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acme_demo_scenarios() {
    replay("acme").await;
}

/// The same binaries with another company: no code change between profiles.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn devteam_demo_scenarios() {
    replay("devteam").await;
}

/// The suggestion chips are what presenters tell people to click: each must be a scripted turn,
/// so it works in the offline demo exactly as rehearsed, and each role must belong to someone.
fn suggestions_are_scripted(profile: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../profiles").join(profile);
    let p = steward_config::Profile::load(&dir).unwrap();
    let book = steward_agents::scripted::ScriptBook::new(&p.scenarios, "");
    let scripted: std::collections::HashSet<String> = book.prompts().into_iter().collect();
    assert!(!p.meta.suggestions.is_empty(), "{profile}: no suggestions");
    for (role, list) in &p.meta.suggestions {
        assert!(p.users.iter().any(|u| u.roles.contains(role)), "{profile}: nobody has the role `{role}`");
        for s in list {
            let key = steward_agents::scripted::normalize(s);
            assert!(
                scripted.contains(&key),
                "{profile}: the `{role}` suggestion {s:?} has no script, so offline it only gets the fallback"
            );
        }
    }
}

#[test]
fn acme_suggestions_are_scripted() {
    suggestions_are_scripted("acme");
}

#[test]
fn devteam_suggestions_are_scripted() {
    suggestions_are_scripted("devteam");
}
