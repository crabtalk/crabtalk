use anyhow::Result;
use axum::http::StatusCode;
use berm_api::{Output, host::Caller};
use berm_build::fixture;
use berm_host::test::TestHost;
use serde_json::json;

#[tokio::test]
async fn a_tool_sees_its_caller_and_whether_it_stands_in_the_deployments_account() -> Result<()> {
    let host = TestHost::open(100).await?;
    host.deploy("acme/fixture", &fixture::image("berm-fixture")?)
        .await?;
    let user = json!({"issuer": "https://id.example", "subject": "42"});
    for (caller, said) in [
        (Some(json!({"id": "acme"})), "account acme owner"),
        (
            Some(json!({"id": "alice", "account": "acme"})),
            "account acme owner",
        ),
        (
            Some(json!({"id": "alice", "member": true})),
            "account alice owner",
        ),
        (Some(json!({"id": "bob"})), "account bob"),
        (
            Some(json!({"id": "acme", "app": "site"})),
            "app site acme owner",
        ),
        (
            Some(json!({"id": "bob", "app": "site", "user": user})),
            "app site bob user https://id.example 42",
        ),
    ] {
        let caller: Option<Caller> = caller.map(serde_json::from_value).transpose()?;
        let (_, output) = host
            .host
            .call(
                "acme/fixture",
                caller.as_ref(),
                "whoami",
                b"{}".to_vec(),
                false,
            )
            .await?;
        assert_eq!(
            output,
            Output::Done(serde_json::to_string(said)?),
            "{caller:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_public_tool_takes_every_signed_in_caller_and_no_other() -> Result<()> {
    let host = TestHost::open(100).await?;
    host.deploy("acme/fixture", &fixture::image("berm-fixture")?)
        .await?;
    let denied = host
        .host
        .call("acme/fixture", None, "guarded", b"{}".to_vec(), false)
        .await
        .unwrap_err();
    assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
    let app: Caller = serde_json::from_value(json!({"id": "acme", "app": "site"}))?;
    let (_, output) = host
        .host
        .call("acme/fixture", Some(&app), "guarded", b"{}".to_vec(), false)
        .await?;
    assert!(
        matches!(output, Output::Failed(_)),
        "an app's call reaches the tool, which refuses it itself"
    );
    Ok(())
}

#[tokio::test]
async fn a_private_tool_takes_its_own_account_and_is_absent_to_everyone_else() -> Result<()> {
    let host = TestHost::open(100).await?;
    host.deploy("acme/fixture", &fixture::image("berm-fixture")?)
        .await?;
    for (caller, reaches) in [
        (Some(json!({"id": "acme"})), true),
        (Some(json!({"id": "alice", "member": true})), true),
        (Some(json!({"id": "bob"})), false),
        (Some(json!({"id": "acme", "app": "site"})), false),
        (None, false),
    ] {
        let caller: Option<Caller> = caller.map(serde_json::from_value).transpose()?;
        let called = host
            .host
            .call(
                "acme/fixture",
                caller.as_ref(),
                "tick",
                br#"{"delay":60000}"#.to_vec(),
                false,
            )
            .await;
        match called {
            Ok((_, output)) => assert!(
                reaches && matches!(output, Output::Done(_)),
                "{caller:?}: {output:?}"
            ),
            Err(denied) => {
                assert!(!reaches, "{caller:?}: {}", denied.message);
                assert_eq!(denied.status, StatusCode::NOT_FOUND, "{caller:?}");
            }
        }
    }
    Ok(())
}
