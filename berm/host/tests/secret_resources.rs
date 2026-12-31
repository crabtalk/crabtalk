use anyhow::Result;
use berm_api::{
    Output,
    host::{Caller, Failure},
};
use berm_build::fixture;
use berm_host::test::TestHost;
use serde_json::json;

#[tokio::test]
async fn secret_resources_use_service_and_host_grants_without_declaring_each_id() -> Result<()> {
    let host = TestHost::open(0).await?;
    let image = fixture::image("berm-fixture")?;
    host.deploy("publisher/relay", &image).await?;
    host.deploy("publisher/other", &image).await?;
    let id = "secret_1111111111111111111111111111111111111111111111111111111111111111";
    let url = "http://127.0.0.1/routine";
    let input = json!({"url":url,"header":format!("Authorization: Bearer {{secret:{id}}}")});
    host.arrange("GET", url, 200, "ok");
    assert!(matches!(
        host.call("publisher/relay", "fetch", input.to_string().as_bytes())
            .await?
            .result,
        Output::Failed(_)
    ));
    assert!(host.fetched().is_empty());
    host.grant_resource("publisher/relay", id, "127.0.0.1", "publisher", "first-key");
    let publisher: Caller = serde_json::from_value(json!({"id":"publisher"}))?;
    let (_, output) = host
        .host
        .call(
            "publisher/relay",
            Some(&publisher),
            "fetch",
            serde_json::to_vec(&input)?,
            false,
        )
        .await?;
    assert!(matches!(output, Output::Done(_)));
    assert_eq!(
        host.fetched()[0].headers,
        [("Authorization".into(), "Bearer first-key".into())]
    );
    host.grant("publisher/relay", id, "127.0.0.1", "rotated-key");
    let (_, output) = host
        .host
        .call(
            "publisher/relay",
            Some(&publisher),
            "fetch",
            serde_json::to_vec(&input)?,
            false,
        )
        .await?;
    assert!(matches!(output, Output::Done(_)));
    assert_eq!(
        host.fetched()[1].headers,
        [("Authorization".into(), "Bearer rotated-key".into())]
    );
    assert!(matches!(
        host.call("publisher/other", "fetch", input.to_string().as_bytes())
            .await?
            .result,
        Output::Failed(_)
    ));
    let missing = input
        .to_string()
        .replace(id, "secret_22222222222222222222222222222222");
    assert!(matches!(
        host.call("publisher/relay", "fetch", missing.as_bytes())
            .await?
            .result,
        Output::Failed(_)
    ));
    assert_eq!(host.fetched().len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_wake_requires_a_binding_and_an_authenticated_owner_can_bind_it() -> Result<()> {
    let mut host = TestHost::open(0).await?;
    host.deploy("publisher/relay", &fixture::image("berm-fixture")?)
        .await?;
    let id = "secret_11111111111111111111111111111111";
    let url = "http://127.0.0.1/routine";
    let input = json!({"url":url,"header":format!("Authorization: Bearer {{secret:{id}}}")});
    let args = serde_json::to_vec(&input)?;
    let mut caller: Caller = serde_json::from_value(json!({"id":"member", "account":"account-b"}))?;
    host.arrange("GET", url, 200, "ok");
    host.grant_resource("publisher/relay", id, "127.0.0.1", "account-a", "key-a");

    let error = host
        .call("publisher/relay", "fetch", &args)
        .await
        .expect_err("an unscheduled invocation without a caller must be refused");
    let failure = error.downcast_ref::<Failure>().unwrap();
    assert_eq!(failure.status, 403);
    assert_eq!(failure.body["explain"], "E0089");

    let refused = host
        .host
        .call(
            "publisher/relay",
            Some(&caller),
            "fetch",
            args.clone(),
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(refused.status.as_u16(), 403);
    assert_eq!(refused.failure.unwrap().body["explain"], "E0089");
    assert!(host.fetched().is_empty());

    caller.account = Some("account-a".into());
    let (_, output) = host
        .host
        .call("publisher/relay", Some(&caller), "fetch", args, false)
        .await?;
    assert!(matches!(output, Output::Done(_)));

    let scheduled = serde_json::from_value(json!({
        "scheduled":true,
        "from":"publisher/relay",
        "depth":1,
        "query":false,
        "timeout":1000,
        "stack":["publisher/relay"]
    }))?;
    let refused = host
        .host
        .link(
            "publisher/relay",
            "fetch",
            serde_json::to_vec(&input)?,
            scheduled,
        )
        .await
        .unwrap_err();
    assert_eq!(refused.status.as_u16(), 403);
    assert_eq!(refused.failure.unwrap().body["explain"], "E0089");

    let wake = json!({"service":"","tool":"fetch","args":input.to_string(),"delay":0});
    host.call_json("publisher/relay", "invoke", wake.clone())
        .await?;
    assert!(host.fire().await.is_err());
    assert_eq!(host.fetched().len(), 1);

    let binding = serde_json::to_vec(&json!({"id":id,"host":"127.0.0.1"}))?;
    let outsider: Caller = serde_json::from_value(json!({"id":"account-b"}))?;
    let denied = host
        .host
        .call(
            "publisher/relay",
            Some(&outsider),
            "bind_secret",
            binding.clone(),
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(denied.failure.unwrap().body["explain"], "E0089");
    for _ in 0..2 {
        let (_, bound) = host
            .host
            .call(
                "publisher/relay",
                Some(&caller),
                "bind_secret",
                binding.clone(),
                false,
            )
            .await?;
        assert_eq!(bound, Output::Done("true".into()));
    }
    host.reopen().await?;
    host.call_json("publisher/relay", "invoke", wake).await?;
    let wakes = host.fire().await?;
    assert_eq!(wakes.len(), 1);
    assert!(matches!(wakes[0].1.result, Output::Done(_)));
    assert_eq!(host.fetched().len(), 2);
    for request in host.fetched() {
        assert_eq!(
            request.headers,
            [("Authorization".into(), "Bearer key-a".into())]
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_service_cannot_use_its_own_runtime_secret_for_another_account() -> Result<()> {
    let host = TestHost::open(0).await?;
    host.deploy("publisher/relay", &fixture::image("berm-fixture")?)
        .await?;
    let id = "secret_11111111111111111111111111111111";
    let url = "http://127.0.0.1/routine";
    let caller: Caller = serde_json::from_value(json!({"id":"member","account":"customer"}))?;
    let input = json!({"url":url,"header":format!("Authorization: Bearer {{secret:{id}}}")});
    host.arrange("GET", url, 200, "ok");
    host.grant_resource("publisher/relay", id, "127.0.0.1", "publisher", "key");
    host.deploy("publisher/wrapper", &fixture::image("berm-fixture")?)
        .await?;
    let direct = serde_json::to_vec(&input)?;
    let nested = serde_json::to_vec(&json!({
        "service":"relay","tool":"fetch","args":input.to_string()
    }))?;
    for (service, tool, args) in [
        ("publisher/relay", "fetch", direct),
        ("publisher/wrapper", "invoke", nested),
    ] {
        let denied = host
            .host
            .call(service, Some(&caller), tool, args, false)
            .await
            .unwrap_err();
        assert_eq!(denied.status.as_u16(), 403);
        assert_eq!(denied.failure.unwrap().body["explain"], "E0089");
    }
    assert!(host.fetched().is_empty());
    Ok(())
}

#[tokio::test]
async fn a_runtime_secret_refusal_aborts_the_batch_after_an_allowed_sibling_dispatches()
-> Result<()> {
    let host = TestHost::open(0).await?;
    let service = "publisher/relay";
    host.deploy(service, &fixture::image("berm-fixture")?)
        .await?;
    let id = "secret_11111111111111111111111111111111";
    let allowed = "http://127.0.0.1/batch";
    let refused = "http://127.0.0.1/refused";
    for url in [allowed, refused] {
        host.arrange("GET", url, 200, "ok");
    }
    host.grant_resource(service, id, "127.0.0.1", "other-tenant", "dummy-other");
    let caller = serde_json::from_value(json!({"id":"member","account":"customer"}))?;
    let denied = host.host.outside(
        service, "http_batch_probe", false,
        serde_json::to_vec(&json!({"urls":[refused, allowed], "header":format!("Authorization: {{secret:{id}}}")}))?,
        Some(caller), Default::default(),
    ).await.unwrap_err();
    assert_eq!(denied.status.as_u16(), 403);
    assert_eq!(denied.failure.unwrap().body["explain"], "E0089");
    assert_eq!(host.fetched().len(), 1);
    assert_eq!(host.fetched()[0].url, allowed);
    Ok(())
}

#[tokio::test]
async fn literal_bodies_skip_substitution_and_optional_headers_can_be_omitted() -> Result<()> {
    let host = TestHost::open(0).await?;
    let service = "publisher/relay";
    host.deploy(service, &fixture::image("berm-fixture")?)
        .await?;
    let url = "http://127.0.0.1/body";
    let body = "literal {secret:spare}";
    host.arrange("POST", url, 200, "ok");
    let input = |literal| {
        json!({
            "urls":[url], "header":"X-Optional: {secret:spare}", "body":body, "literal":literal
        })
    };
    assert_eq!(
        host.call_json(service, "http_batch_probe", input(false))
            .await?,
        json!([0])
    );
    assert!(host.fetched().is_empty());
    assert_eq!(
        host.call_json(service, "http_batch_probe", input(true))
            .await?,
        json!([200])
    );
    assert!(host.fetched()[0].headers.is_empty());
    assert_eq!(host.fetched()[0].body, body.as_bytes());
    Ok(())
}

#[tokio::test]
async fn a_google_credentials_hosts_get_its_token_unless_the_request_authorizes_itself()
-> Result<()> {
    let host = TestHost::open(0).await?;
    let service = "publisher/relay";
    host.deploy(service, &fixture::image("berm-fixture")?)
        .await?;
    let url = "https://fixture.googleapis.com/v1";
    host.arrange("GET", url, 200, "ok");
    let probe = |header: Option<&str>| json!({"urls":[url], "header":header});
    host.call_json(service, "http_batch_probe", probe(None))
        .await?;
    host.grant(service, "GOOGLE", "fixture.googleapis.com", "ya29.fixture");
    host.call_json(service, "http_batch_probe", probe(None))
        .await?;
    host.call_json(
        service,
        "http_batch_probe",
        probe(Some("authorization: Bearer own")),
    )
    .await?;
    let sent: Vec<_> = host
        .fetched()
        .iter()
        .map(|request| request.headers.clone())
        .collect();
    assert_eq!(
        sent,
        [
            vec![],
            vec![("Authorization".to_owned(), "Bearer ya29.fixture".to_owned())],
            vec![("authorization".to_owned(), "Bearer own".to_owned())],
        ]
    );
    Ok(())
}

#[tokio::test]
async fn resource_owner_metadata_requires_the_destination_grant_and_calling_account() -> Result<()>
{
    let host = TestHost::open(0).await?;
    let service = "publisher/relay";
    host.deploy(service, &fixture::image("berm-fixture")?)
        .await?;
    let id = "secret_11111111111111111111111111111111";
    host.grant_resource(service, id, "127.0.0.1", "customer", "dummy-value");
    let customer: Caller = serde_json::from_value(json!({"id":"customer"}))?;
    let lookup = |dest| serde_json::to_vec(&json!({"id":id,"host":dest})).unwrap();
    let (_, found) = host
        .host
        .call(
            service,
            Some(&customer),
            "secret_owner",
            lookup("127.0.0.1"),
            false,
        )
        .await?;
    assert_eq!(found, Output::Done(r#""customer""#.to_owned()));
    let (_, absent) = host
        .host
        .call(
            service,
            Some(&customer),
            "secret_owner",
            lookup("other.example.com"),
            false,
        )
        .await?;
    assert_eq!(absent, Output::Done("null".to_owned()));
    let other = serde_json::from_value(json!({"id":"other"}))?;
    let denied = host
        .host
        .call(
            service,
            Some(&other),
            "secret_owner",
            lookup("127.0.0.1"),
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(denied.status.as_u16(), 403);
    assert_eq!(denied.failure.unwrap().body["explain"], "E0089");
    assert!(host.fetched().is_empty());
    Ok(())
}

#[tokio::test]
async fn a_secret_a_service_saved_works_for_any_of_its_calls_and_only_at_its_host() -> Result<()> {
    let host = TestHost::open(0).await?;
    let image = fixture::image("berm-fixture")?;
    let service = "publisher/relay";
    host.deploy(service, &image).await?;
    host.deploy("publisher/other", &image).await?;
    let customer: Caller = serde_json::from_value(json!({"id":"customer"}))?;
    let (_, saved) = host
        .host
        .call(
            service,
            Some(&customer),
            "save_secret",
            serde_json::to_vec(&json!({"value":"shop-key","host":"127.0.0.1"}))?,
            false,
        )
        .await?;
    let Output::Done(saved) = saved else {
        panic!("saved: {saved:?}")
    };
    let id: String = serde_json::from_str(&saved)?;
    let url = "http://127.0.0.1/orders";
    let elsewhere = "http://fixture.googleapis.com/orders";
    host.arrange("GET", url, 200, "ok");
    host.arrange("GET", elsewhere, 200, "ok");
    let input = |url: &str| json!({"url":url,"header":format!("X-Token: {{secret:{id}}}")});

    let stranger: Caller = serde_json::from_value(json!({"id":"stranger"}))?;
    let (_, output) = host
        .host
        .call(
            service,
            Some(&stranger),
            "fetch",
            serde_json::to_vec(&input(url))?,
            false,
        )
        .await?;
    assert!(matches!(output, Output::Done(_)), "{output:?}");
    let unattended = host
        .call(service, "fetch", input(url).to_string().as_bytes())
        .await?;
    assert!(matches!(unattended.result, Output::Done(_)));
    let wake = json!({"service":"","tool":"fetch","args":input(url).to_string(),"delay":0});
    host.call_json(service, "invoke", wake).await?;
    assert!(matches!(host.fire().await?[0].1.result, Output::Done(_)));
    assert_eq!(host.fetched().len(), 3);
    for request in host.fetched() {
        assert_eq!(request.headers, [("X-Token".into(), "shop-key".into())]);
    }

    for (service, url) in [(service, elsewhere), ("publisher/other", url)] {
        let refused = host
            .call(service, "fetch", input(url).to_string().as_bytes())
            .await?;
        assert!(matches!(refused.result, Output::Failed(_)));
    }
    let remove = json!({"id":id});
    assert_eq!(
        host.call_json("publisher/other", "remove_secret", remove.clone())
            .await?,
        json!(false)
    );
    assert_eq!(
        host.call_json(service, "remove_secret", remove.clone())
            .await?,
        json!(true)
    );
    assert_eq!(
        host.call_json(service, "remove_secret", remove).await?,
        json!(false)
    );
    let removed = host
        .call(service, "fetch", input(url).to_string().as_bytes())
        .await?;
    assert!(matches!(removed.result, Output::Failed(_)));
    assert_eq!(host.fetched().len(), 3);
    Ok(())
}

#[tokio::test]
async fn a_service_saves_no_secret_from_a_query() -> Result<()> {
    let host = TestHost::open(0).await?;
    let service = "publisher/relay";
    host.deploy(service, &fixture::image("berm-fixture")?)
        .await?;
    let told = host.call_json(service, "peek", json!({})).await?;
    assert_ne!(told["attempts"]["secret"], "allowed");
    let refused = host
        .call(
            service,
            "save_secret",
            br#"{"value":"key","host":"*.example.com"}"#,
        )
        .await?;
    assert!(matches!(refused.result, Output::Failed(_)));
    Ok(())
}
