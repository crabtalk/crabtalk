//! A failed call's tape: recorded on the host, replayed in a runtime of its own
//! with nothing reachable, and refused where the call asks differently.

use anyhow::Result;
use berm::{
    Berm, Budget, Calls, Config, Engine, Output, chain,
    tape::{Answer, Tape, Taping},
};
use berm_api::host::{CallPage, Caller, Outcome};
use berm_build::fixture;
use berm_host::test::TestHost;
use std::sync::Arc;

const URL: &str = "http://127.0.0.1/status";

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
        limit: 10,
    }
}

/// Replay `tape` as a call of `tool` with `args`, in a runtime that reaches
/// nothing.
async fn replay(image: &[u8], tool: &str, args: &str, tape: Tape) -> Result<Output> {
    let engine = Engine::new(&Config::default())?;
    let berm = Berm::new(&engine, Calls::by_name(Calls::DEFAULT_DEPTH), Vec::new());
    let service = berm.deploy("fixture", image)?;
    let outcome = service
        .call_as(
            None,
            None,
            None,
            Default::default(),
            tool,
            args,
            Arc::default(),
            chain::next(),
            Taping::Replay {
                tape,
                through: Vec::new(),
            },
            true,
        )
        .await?;
    Ok(outcome.result)
}

#[tokio::test]
async fn a_failed_call_replays_to_the_same_failure() -> Result<()> {
    let host = TestHost::open(0).await?;
    let image = fixture::image("berm-fixture")?;
    host.deploy("acct/fixture", &image).await?;
    host.arrange("GET", URL, 503, "busy");
    let args = format!(r#"{{"url":"{URL}"}}"#);
    let (_, output) = host
        .host
        .call(
            "acct/fixture",
            Some(&caller()),
            "flaky",
            args.clone().into_bytes(),
            false,
        )
        .await?;
    let Output::Failed(failure) = output else {
        panic!("{output:?}")
    };

    let (calls, _) = host.host.calls("acct/fixture", page()).await?;
    let tape = Tape::try_from(&host.host.call_tape("acct/fixture", calls[0].id).await?[..])?;
    assert!(tape.complete);
    assert_eq!(tape.entries.len(), 2);
    assert!(matches!(tape.entries[1].answer, Answer::Done(ref bytes) if bytes.len() == 4));
    assert_eq!(Tape::try_from(&Vec::from(&tape)[..])?, tape);

    // Nothing is reachable here: the fetch and the random bytes come off the tape.
    let replayed = replay(&image, "flaky", &args, tape.clone()).await?;
    assert_eq!(replayed, Output::Failed(failure));

    let other = replay(&image, "flaky", r#"{"url":"http://127.0.0.1/other"}"#, tape)
        .await
        .unwrap_err();
    assert!(
        format!("{other:#}").contains("diverged at syscall 1"),
        "{other:#}"
    );
    Ok(())
}

#[tokio::test]
async fn a_done_call_keeps_no_tape() -> Result<()> {
    let host = TestHost::open(0).await?;
    host.deploy("acct/fixture", &fixture::image("berm-fixture")?)
        .await?;
    host.host
        .call("acct/fixture", Some(&caller()), "random", Vec::new(), false)
        .await?;
    let (calls, _) = host.host.calls("acct/fixture", page()).await?;
    assert!(
        host.host
            .call_tape("acct/fixture", calls[0].id)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn a_trapped_call_is_recorded_as_failed_with_its_input_and_tape() -> Result<()> {
    let defaults = berm_host::Config::default();
    let host = TestHost::open_with(
        0,
        berm_host::Config {
            budget: Budget {
                cpu: 5_000,
                ..defaults.budget
            },
            ..defaults
        },
    )
    .await?;
    host.deploy("acct/fixture", &fixture::image("berm-fixture")?)
        .await?;
    let trapped = host
        .host
        .call(
            "acct/fixture",
            Some(&caller()),
            "spin",
            br#"{"rounds":10000000000}"#.to_vec(),
            false,
        )
        .await;
    assert!(trapped.is_err());
    let (calls, _) = host.host.calls("acct/fixture", page()).await?;
    assert_eq!(calls[0].outcome, Outcome::Failed);
    let input = host.host.call_input("acct/fixture", calls[0].id).await?;
    assert_eq!(input.tool, "spin");
    host.host.call_tape("acct/fixture", calls[0].id).await?;
    Ok(())
}

#[tokio::test]
async fn a_tape_keeps_no_working_signed_url_and_replays_past_storing_it() -> Result<()> {
    let host = TestHost::open(0).await?;
    let image = fixture::image("berm-fixture")?;
    host.deploy("acct/fixture", &image).await?;
    host.grant("acct/fixture", "bucket_id", "127.0.0.1", "AKIDEXAMPLE");
    host.grant("acct/fixture", "bucket_key", "127.0.0.1", "s3cret");
    let args = format!(r#"{{"url":"{URL}","key_id":"bucket_id","seconds":300,"fail":true}}"#);
    let (_, output) = host
        .host
        .call(
            "acct/fixture",
            Some(&caller()),
            "sign_url_probe",
            args.clone().into_bytes(),
            false,
        )
        .await?;
    let (calls, _) = host.host.calls("acct/fixture", page()).await?;
    let tape = Tape::try_from(&host.host.call_tape("acct/fixture", calls[0].id).await?[..])?;
    let Answer::Done(url) = &tape.entries[0].answer else {
        panic!("{:?}", tape.entries[0])
    };
    let (_, signature) = std::str::from_utf8(url)?
        .split_once("X-Amz-Signature=")
        .unwrap();
    assert_eq!(signature, "0".repeat(64));
    assert_eq!(replay(&image, "sign_url_probe", &args, tape).await?, output);
    Ok(())
}
