use anyhow::Result;
use berm_api::{
    Output,
    host::{Caller, Link},
};
use berm_build::fixture;
use berm_host::test::TestHost;
use serde_json::{Value, json};
use std::collections::HashMap;

#[tokio::test]
async fn calls_use_deployment_addresses_without_an_allowlist() -> Result<()> {
    let host = TestHost::open(0).await?;
    let image = fixture::image("berm-fixture")?;
    host.deploy("alice/a", &image).await?;
    host.deploy("alice/b", &image).await?;
    for target in ["b", "alice/b"] {
        let args = json!({"service":target,"tool":"whoami","args":"{}"}).to_string();
        let ran = host.call("alice/a", "invoke", args.as_bytes()).await?;
        assert_eq!(
            ran.result,
            Output::Done(serde_json::to_string(&serde_json::to_string(
                "service alice/a owner"
            )?)?)
        );
    }
    host.deploy("bob/b", &image).await?;
    let args = json!({"service":"bob/b","tool":"whoami","args":"{}"}).to_string();
    let ran = host.call("alice/a", "invoke", args.as_bytes()).await?;
    assert!(matches!(ran.result, Output::Failed(message) if message.contains("account gateway")));
    Ok(())
}

#[tokio::test]
async fn authenticated_key_ids_survive_nested_calls_and_are_absent_for_sessions() -> Result<()> {
    let host = TestHost::open(0).await?;
    let image = fixture::image("berm-fixture")?;
    host.deploy("alice/a", &image).await?;
    host.deploy("alice/b", &image).await?;
    let caller = Caller {
        account: None,
        id: "alice".into(),
        key: Some("research-key".into()),
        app: None,
        user: None,
        client: None,
        agent: None,
        member: false,
    };
    let (_, direct) = host
        .host
        .call("alice/a", Some(&caller), "whoami", b"{}".to_vec(), false)
        .await?;
    assert_eq!(
        direct,
        Output::Done(serde_json::to_string(
            "account alice owner key research-key"
        )?)
    );
    let args = json!({"service":"b","tool":"whoami","args":"{}"});
    let (_, nested) = host
        .host
        .call(
            "alice/a",
            Some(&caller),
            "invoke",
            serde_json::to_vec(&args)?,
            false,
        )
        .await?;
    assert_eq!(
        nested,
        Output::Done(serde_json::to_string(&serde_json::to_string(
            "service alice/a owner key research-key"
        )?)?)
    );
    let link = Link {
        account: None,
        scheduled: false,
        retained_until: None,
        replay: None,
        caller: Some("alice/a".into()),
        from: "alice/a".into(),
        key: caller.key.clone(),
        user: None,
        client: None,
        client_ip: None,
        depth: 2,
        query: false,
        timeout: 5000,
        stack: vec!["alice/a".into(), "alice/b".into()],
        left: None,
    };
    let transported = serde_json::from_slice(&serde_json::to_vec(&link)?)?;
    let linked = host
        .host
        .link("alice/b", "whoami", b"{}".to_vec(), transported)
        .await?;
    assert_eq!(
        linked.result,
        Output::Done(serde_json::to_string(
            "service alice/a owner key research-key"
        )?)
    );
    let session = Caller {
        key: None,
        ..caller
    };
    let (_, output) = host
        .host
        .call("alice/a", Some(&session), "whoami", b"{}".to_vec(), false)
        .await?;
    assert_eq!(
        output,
        Output::Done(serde_json::to_string("account alice owner")?)
    );
    Ok(())
}

#[tokio::test]
async fn a_service_is_told_of_by_its_owners_handle_and_keeps_its_account() -> Result<()> {
    let host = TestHost::open(0).await?;
    let image = fixture::image("berm-fixture")?;
    host.deploy("a1/fixture", &image).await?;
    let read = async |tool: &str, args: Value| -> Result<Value> {
        let ran = host
            .call("a1/fixture", tool, args.to_string().as_bytes())
            .await?;
        let Output::Done(answer) = ran.result else {
            panic!("{tool}: {:?}", ran.result);
        };
        Ok(serde_json::from_str(&answer)?)
    };
    let named = |handle: &str| HashMap::from([("a1".to_owned(), handle.to_owned())]);
    for (handles, address) in [
        (HashMap::new(), "a1/fixture"),
        (named("alice"), "alice/fixture"),
        (named("alicia"), "alicia/fixture"),
    ] {
        host.host.name(handles);
        let own = read("call_context", json!({})).await?;
        assert_eq!(own["address"], address);
        assert_eq!(own["account"], "a1");
        let calling = json!({"service": "fixture", "tool": "calling", "args": "{}"});
        let told = read("invoke", calling).await?;
        let told: Value = serde_json::from_str(told.as_str().unwrap())?;
        assert_eq!(told, json!([address, "a1"]));
        assert_eq!(
            read("vouched", json!({"subject": "ada"})).await?,
            format!("service {address} owner user a1/fixture ada")
        );
    }
    Ok(())
}
