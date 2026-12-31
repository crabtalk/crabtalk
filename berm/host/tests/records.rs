//! A host's written calls and logs as its fleet pulls them: past the cursors
//! it stored, those up to them deleted, ids never reused, and replays and a
//! cron's last run kept past the deletion.

use anyhow::Result;
use axum::http::StatusCode;
use berm::{
    Callsite, Changes, Enter, Scope, abi,
    tape::{Answer, Tape},
};
use berm_api::{
    Output,
    host::{CallPage, Caller, RecordedLog, Records, RecordsPage},
};
use berm_build::fixture;
use berm_host::{self as host, Config, test::TestHost};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::time;

const FIXTURE: &str = "acct/fixture";

/// 2026-10-12T00:00:00Z.
const NOW: u64 = 1_791_763_200_000;

fn caller() -> Caller {
    Caller {
        account: None,
        id: "acct".to_owned(),
        app: None,
        user: None,
        client: None,
        agent: None,
        member: false,
        key: None,
    }
}

fn page() -> CallPage {
    CallPage {
        service: None,
        project: None,
        tool: None,
        event: None,
        q: None,
        outcome: None,
        since: None,
        until: None,
        before: None,
        limit: 100,
    }
}

async fn fixture() -> Result<TestHost> {
    let host = TestHost::open(NOW).await?;
    host.deploy(FIXTURE, &fixture::image("berm-fixture")?)
        .await?;
    Ok(host)
}

/// Call `note` on the fixture with `word`, from outside.
async fn note(host: &TestHost, word: &str) -> Result<Output> {
    let args = format!(r#"{{"word":"{word}"}}"#).into_bytes();
    let (_, output) = host
        .host
        .call(FIXTURE, Some(&caller()), "note", args, false)
        .await?;
    Ok(output)
}

async fn records(host: &TestHost, calls: u64, logs: u64, limit: u32) -> Result<Records> {
    host.host
        .records(RecordsPage {
            calls,
            logs,
            limit,
            replays: false,
        })
        .await
}

/// The cursors that store everything in `records`.
fn stored(records: &Records) -> (u64, u64) {
    (
        records.calls.last().map_or(0, |call| call.call.id),
        records.logs.last().map_or(0, |log| log.id),
    )
}

fn words(logs: &[RecordedLog]) -> Vec<String> {
    logs.iter().map(|log| log.log.data.clone()).collect()
}

#[tokio::test]
async fn boot_persists_local_records_without_waiting_for_minute_maintenance() -> Result<()> {
    let host = fixture().await?;
    note(&host, "one").await?;
    assert!(records(&host, 0, 0, 10).await?.calls.is_empty());
    host.host.boot();
    let written = time::timeout(Duration::from_secs(5), async {
        loop {
            let written = records(&host, 0, 0, 10).await?;
            if !written.calls.is_empty() {
                return Ok::<_, anyhow::Error>(written);
            }
            time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await??;
    assert_eq!(written.calls.len(), 1);
    assert_eq!(words(&written.logs), [r#"{"word":"one","bytes":3}"#]);
    assert_eq!(written.calls[0].call.reason, None);
    Ok(())
}

#[tokio::test]
async fn records_answers_past_the_cursors_and_deletes_up_to_them() -> Result<()> {
    let host = fixture().await?;
    note(&host, "one").await?;
    note(&host, "two").await?;
    note(&host, "three").await?;
    host.flush().await?;

    let first = records(&host, 0, 0, 2).await?;
    assert_eq!(first.calls.len(), 2);
    assert_eq!(first.logs.len(), 2);
    assert!(first.calls[0].call.id < first.calls[1].call.id);
    assert!(first.logs[0].id < first.logs[1].id);
    for (call, log) in first.calls.iter().zip(&first.logs) {
        assert_eq!(
            (call.scope.as_str(), call.service.as_str()),
            ("acct", "fixture")
        );
        assert_eq!(call.call.tool, "note");
        assert_eq!(call.call.logs, 1);
        assert_eq!(log.log.call, Some(call.call.id));
        assert_eq!(
            (log.scope.as_str(), log.service.as_str()),
            ("acct", "fixture")
        );
    }

    let (calls, logs) = stored(&first);
    let rest = records(&host, calls, logs, 10).await?;
    assert_eq!(rest.calls.len(), 1);
    assert!(rest.calls[0].call.id > calls);
    assert_eq!(rest.calls[0].call.logs, 1);
    assert_eq!(rest.logs.len(), 1);
    assert!(rest.logs[0].id > logs);
    assert!(words(&rest.logs)[0].contains("three"));

    // What was stored is gone from the host, and what was not is still there.
    let (written, _) = host.host.calls(FIXTURE, page()).await?;
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].id, rest.calls[0].call.id);
    assert_eq!(host.logs(FIXTURE, None).await?.len(), 1);

    let (calls, logs) = stored(&rest);
    let none = records(&host, calls, logs, 10).await?;
    assert!(none.calls.is_empty() && none.logs.is_empty());
    assert!(host.host.calls(FIXTURE, page()).await?.0.is_empty());
    assert!(host.logs(FIXTURE, None).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn ids_are_not_reused_once_deleted() -> Result<()> {
    let mut host = fixture().await?;
    note(&host, "one").await?;
    host.flush().await?;
    let first = records(&host, 0, 0, 10).await?;
    let (calls, logs) = stored(&first);
    assert!(calls > 0 && logs > 0);
    records(&host, calls, logs, 10).await?;

    host.reopen().await?;
    note(&host, "two").await?;
    host.flush().await?;
    let next = records(&host, 0, 0, 10).await?;
    assert_eq!(next.calls.len(), 1);
    assert!(next.calls[0].call.id > calls);
    assert_eq!(next.logs.len(), 1);
    assert!(next.logs[0].id > logs);
    Ok(())
}

#[tokio::test]
async fn a_failed_calls_replay_outlives_its_deletion() -> Result<()> {
    let host = fixture().await?;
    let output = note(&host, "fail").await?;
    let Output::Failed(told) = output else {
        panic!("{output:?}");
    };
    host.flush().await?;
    let failed = records(&host, 0, 0, 10).await?;
    let id = failed.calls[0].call.id;
    assert_eq!(failed.calls[0].call.reason.as_ref(), Some(&told));
    let (calls, logs) = stored(&failed);
    records(&host, calls, logs, 10).await?;
    assert!(host.host.calls(FIXTURE, page()).await?.0.is_empty());

    let input = host.host.call_input(FIXTURE, id).await?;
    assert_eq!(input.tool, "note");
    assert_eq!(input.args, r#"{"word":"fail"}"#);
    assert_eq!(
        input.caller.map(|caller| caller.id).as_deref(),
        Some("acct")
    );
    host.host.call_tape(FIXTURE, id).await?;
    Ok(())
}

#[tokio::test]
async fn a_refused_call_keeps_what_it_was_told() -> Result<()> {
    let host = fixture().await?;
    let refused = host
        .host
        .call(FIXTURE, None, "note", br#"{"word":"one"}"#.to_vec(), false)
        .await
        .expect_err("a refusal");
    host.flush().await?;
    let kept = records(&host, 0, 0, 10).await?;
    assert_eq!(kept.calls[0].call.reason, Some(refused.message));
    Ok(())
}

#[tokio::test]
async fn a_crons_last_run_outlives_its_deletion() -> Result<()> {
    const FEED: &str = "http://127.0.0.1/feed.xml";
    let host = TestHost::open(NOW).await?;
    host.deploy("feed", &fixture::image("berm-feed")?).await?;
    host.arrange(
        "GET",
        FEED,
        200,
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Feed</title></channel></rss>"#,
    );
    let wakes = host.wakes().await?;
    host.set_now(wakes[0].1);
    assert_eq!(host.fire().await?.len(), 1);

    let unsaved = host.host.crons("feed").await?.crons;
    host.flush().await?;
    let written = host.host.crons("feed").await?.crons;
    let last = written[0].last.clone().expect("the tick ran");
    assert_eq!(last.tool, "tick");
    assert_eq!(
        serde_json::to_value(&unsaved[0].last)?,
        serde_json::to_value(&written[0].last)?
    );

    let pulled = records(&host, 0, 0, 10).await?;
    assert_eq!(pulled.calls.len(), 1);
    let (calls, logs) = stored(&pulled);
    records(&host, calls, logs, 10).await?;
    assert!(host.host.calls("feed", page()).await?.0.is_empty());

    let kept = host.host.crons("feed").await?.crons;
    assert_eq!(
        serde_json::to_value(&kept[0].last)?,
        serde_json::to_value(&written[0].last)?
    );
    Ok(())
}

#[tokio::test]
async fn replay_artifacts_are_retried_until_their_cursor_is_acknowledged() -> Result<()> {
    let host = fixture().await?;
    note(&host, "fail").await?;
    host.flush().await?;
    let first = host
        .host
        .records(RecordsPage {
            calls: 0,
            logs: 0,
            limit: 10,
            replays: true,
        })
        .await?;
    let failed = &first.calls[0];
    let input = failed.input.as_ref().expect("failed input");
    assert_eq!(input.tool, "note");
    assert_eq!(input.args, r#"{"word":"fail"}"#);
    assert_eq!(
        input.digest,
        host.host.call_input(FIXTURE, failed.call.id).await?.digest
    );
    let tape = failed.tape.as_ref().expect("failed tape");
    assert_eq!(tape, &host.host.call_tape(FIXTURE, failed.call.id).await?);

    let retry = host
        .host
        .records(RecordsPage {
            calls: 0,
            logs: 0,
            limit: 10,
            replays: true,
        })
        .await?;
    assert_eq!(retry.calls[0].tape, failed.tape);
    let (calls, logs) = stored(&first);
    let next = host
        .host
        .records(RecordsPage {
            calls,
            logs,
            limit: 10,
            replays: true,
        })
        .await?;
    assert!(next.calls.is_empty());
    assert!(host.host.call_input(FIXTURE, failed.call.id).await.is_err());
    assert!(host.host.call_tape(FIXTURE, failed.call.id).await.is_err());
    Ok(())
}

#[tokio::test]
async fn a_failed_runs_kept_input_leaves_a_secret_out() -> Result<()> {
    let host = fixture().await?;
    host.host
        .call(
            FIXTURE,
            Some(&caller()),
            "save_secret",
            br#"{"value":"shop-key","host":"127.0.0.1","fail":true}"#.to_vec(),
            false,
        )
        .await?;
    host.flush().await?;
    let page = records(&host, 0, 0, 10).await?;
    let input = host.host.call_input(FIXTURE, page.calls[0].call.id).await?;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&input.args)?,
        serde_json::json!({"value":"[secret]","host":"127.0.0.1","fail":true})
    );
    Ok(())
}

#[tokio::test]
async fn replay_pages_bound_tapes_without_skipping_the_rest() -> Result<()> {
    let host = fixture().await?;
    const URL: &str = "http://127.0.0.1/large-failure";
    host.arrange("GET", URL, 503, vec![b'x'; 3 << 20]);
    for _ in 0..3 {
        host.host
            .call(
                FIXTURE,
                Some(&caller()),
                "flaky",
                format!(r#"{{"url":"{URL}"}}"#).into_bytes(),
                false,
            )
            .await?;
    }
    host.flush().await?;
    let first = host
        .host
        .records(RecordsPage {
            calls: 0,
            logs: 0,
            limit: 100,
            replays: true,
        })
        .await?;
    assert!(first.more);
    assert_eq!(first.calls.len(), 2);
    let (calls, logs) = stored(&first);
    let rest = host
        .host
        .records(RecordsPage {
            calls,
            logs,
            limit: 100,
            replays: true,
        })
        .await?;
    assert!(!rest.more);
    assert_eq!(rest.calls.len(), 1);
    assert!(rest.calls[0].call.id > calls);
    assert!(rest.calls[0].tape.is_some());
    Ok(())
}

#[derive(Default)]
struct Scopes {
    entered: Mutex<Vec<(String, u64, u32)>>,
    closed: AtomicUsize,
    dropped: AtomicUsize,
    refuse: AtomicBool,
}

struct InvocationScope(Arc<Scopes>);

impl Drop for InvocationScope {
    fn drop(&mut self) {
        self.0.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

impl Scope for InvocationScope {
    fn own(&self) -> bool {
        false
    }

    fn close(
        self: Box<Self>,
        changes: Changes,
    ) -> Pin<Box<dyn Future<Output = Result<Changes>> + Send>> {
        Box::pin(async move {
            self.0.closed.fetch_add(1, Ordering::Relaxed);
            Ok(changes)
        })
    }
}

impl Scopes {
    fn enter(self: &Arc<Self>) -> Enter {
        let scopes = self.clone();
        Arc::new(move |_, at: &Callsite| {
            let scopes = scopes.clone();
            let entry = (at.service.to_string(), at.chain, at.span);
            Box::pin(async move {
                if scopes.refuse.load(Ordering::Relaxed) {
                    return Err(host::deny(
                        StatusCode::PAYMENT_REQUIRED,
                        "execution credit exhausted",
                    )
                    .into());
                }
                scopes.entered.lock().unwrap().push(entry);
                Ok(Box::new(InvocationScope(scopes)) as Box<dyn Scope>)
            })
        })
    }
}

#[tokio::test]
async fn invocation_scopes_cover_nested_calls_and_failed_writes() -> Result<()> {
    let scopes = Arc::new(Scopes::default());
    let host = TestHost::open_with_scope(NOW, Config::default(), Some(scopes.enter())).await?;
    let image = fixture::image("berm-fixture")?;
    host.deploy(FIXTURE, &image).await?;
    host.deploy("acct/inner", &image).await?;
    let ran = host.call(FIXTURE, "relay", br#"{"word":"hello"}"#).await?;
    assert!(matches!(ran.result, Output::Done(_)));
    {
        let entered = scopes.entered.lock().unwrap();
        assert_eq!(entered.len(), 2);
        assert_eq!(entered[0].0, FIXTURE);
        assert_eq!(entered[1].0, "acct/inner");
        assert_eq!(entered[0].1, entered[1].1);
        assert_ne!(entered[0].2, entered[1].2);
    }
    assert_eq!(scopes.closed.load(Ordering::Relaxed), 2);
    assert_eq!(scopes.dropped.load(Ordering::Relaxed), 2);
    let failed = host.call(FIXTURE, "note", br#"{"word":"fail"}"#).await?;
    assert!(matches!(failed.result, Output::Failed(_)));
    assert_eq!(scopes.closed.load(Ordering::Relaxed), 2);
    assert_eq!(scopes.dropped.load(Ordering::Relaxed), 3);
    let state = host
        .call_json(FIXTURE, "peek", serde_json::json!({}))
        .await?;
    assert!(state["note"].is_null());
    Ok(())
}

#[tokio::test]
async fn refused_invocation_scope_prevents_writes() -> Result<()> {
    let scopes = Arc::new(Scopes::default());
    let host = TestHost::open_with_scope(NOW, Config::default(), Some(scopes.enter())).await?;
    host.deploy(FIXTURE, &fixture::image("berm-fixture")?)
        .await?;
    scopes.refuse.store(true, Ordering::Relaxed);
    let denied = host
        .host
        .call(
            FIXTURE,
            Some(&caller()),
            "note",
            br#"{"word":"blocked"}"#.to_vec(),
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(denied.status, StatusCode::PAYMENT_REQUIRED);
    assert!(scopes.entered.lock().unwrap().is_empty());
    scopes.refuse.store(false, Ordering::Relaxed);
    let state = host
        .call_json(FIXTURE, "peek", serde_json::json!({}))
        .await?;
    assert!(state["note"].is_null());
    Ok(())
}

#[tokio::test]
async fn guest_call_id_matches_the_host_record() -> Result<()> {
    let host = fixture().await?;
    let (_, output) = host
        .host
        .call(
            FIXTURE,
            Some(&caller()),
            "call_context",
            b"{}".to_vec(),
            false,
        )
        .await?;
    let Output::Done(context) = output else {
        panic!("{output:?}")
    };
    let context: serde_json::Value = serde_json::from_str(&context)?;
    let (calls, _) = host.host.calls(FIXTURE, page()).await?;
    assert_eq!(calls.len(), 1);
    assert_eq!(context["id"], calls[0].id.to_string());
    Ok(())
}

#[tokio::test]
async fn a_failed_calls_tape_keeps_the_upstream_reply_and_hashes_before_injection() -> Result<()> {
    const TOKEN: &str = "dummy-tape-value";
    let host = fixture().await?;
    let url = "http://127.0.0.1/tape";
    let args = serde_json::to_vec(&serde_json::json!({
        "urls":[url],"header":"Authorization: {secret:fixture}","fail":true
    }))?;
    let mut digests = Vec::new();
    for (credential, body) in [("first-dummy", "reply"), (TOKEN, TOKEN)] {
        host.grant(FIXTURE, "fixture", "127.0.0.1", credential);
        host.arrange("GET", url, 200, body);
        let called = host
            .host
            .outside(
                FIXTURE,
                "http_batch_probe",
                false,
                args.clone(),
                Some(caller()),
                Default::default(),
            )
            .await?;
        let host::CalledOutcome::Ran { output, id } = called.outcome else {
            anyhow::bail!("the probe did not run");
        };
        assert!(matches!(output, Output::Failed(_)));
        assert_eq!(host.fetched().last().unwrap().headers[0].1, credential);
        host.flush().await?;
        let bytes = host.host.call_tape(FIXTURE, id).await?;
        assert_eq!(
            bytes
                .windows(credential.len())
                .any(|w| w == credential.as_bytes()),
            credential == TOKEN
        );
        let tape = Tape::try_from(bytes.as_slice())?;
        let entry = tape
            .entries
            .iter()
            .find(|entry| entry.syscall == abi::HTTP_FETCH_ALL)
            .unwrap();
        let Answer::Done(answer) = &entry.answer else {
            panic!("{entry:?}")
        };
        assert!(answer.windows(body.len()).any(|w| w == body.as_bytes()));
        digests.push(entry.asked);
    }
    assert_eq!(digests[0], digests[1]);
    Ok(())
}

#[tokio::test]
async fn logs_are_kept_seven_days_and_calls_thirty() -> Result<()> {
    const DAY: u64 = 86_400_000;
    let host = fixture().await?;
    note(&host, "one").await?;
    host.flush().await?;
    host.advance(7 * DAY);
    host.flush().await?;
    assert_eq!(host.logs(FIXTURE, None).await?.len(), 1);
    host.advance(1);
    host.flush().await?;
    assert!(host.logs(FIXTURE, None).await?.is_empty());
    assert_eq!(records(&host, 0, 0, 10).await?.calls.len(), 1);
    Ok(())
}
