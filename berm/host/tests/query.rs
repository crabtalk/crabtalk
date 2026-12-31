use anyhow::Result;
use axum::{
    Extension,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode, header},
};
use berm_api::{
    Meter,
    host::{Caller, METER, Outcome},
};
use berm_build::fixture;
use berm_host::{CalledOutcome, Layers, Named, Outside, deny, router, test::TestHost};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tower::{ServiceExt, layer::layer_fn, service_fn};

#[tokio::test]
async fn conditional_queries_use_the_same_tool_admission_as_other_queries() -> Result<()> {
    let refused = Arc::new(Mutex::new(None));
    let gate = refused.clone();
    let host = TestHost::open_with_layers(
        0,
        Layers::new(layer_fn(move |inner: Outside| {
            let gate = gate.clone();
            Outside::new(service_fn(move |call| {
                let refused = *gate.lock().unwrap();
                let inner = inner.clone();
                async move {
                    if let Some(status) = refused {
                        return Err(deny(status, "admission refused"));
                    }
                    inner.oneshot(call).await
                }
            }))
        })),
    )
    .await?;
    host.deploy("service", &fixture::image("berm-fixture")?)
        .await?;
    let router = router(host.host.clone()).layer(Extension(Named("service".into())));
    let caller: Caller = serde_json::from_value(json!({"id":"alice"}))?;
    let request = |tool: &str, tag, authenticated| {
        let mut request = Request::get(format!("/tools/{tool}?args=%7B%7D"))
            .body(Body::empty())
            .unwrap();
        if let Some(tag) = tag {
            request.headers_mut().insert(header::IF_NONE_MATCH, tag);
        }
        if authenticated {
            request.extensions_mut().insert(caller.clone());
        }
        request
    };

    let first = router.clone().oneshot(request("peek", None, true)).await?;
    assert_eq!(first.status(), StatusCode::OK);
    let tag = first.headers()[header::ETAG].clone();
    let cached = router
        .clone()
        .oneshot(request("peek", Some(tag.clone()), true))
        .await?;
    assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(cached.headers()[header::ETAG], tag);
    let meter: Meter = serde_json::from_slice(cached.headers()[METER].as_bytes())?;
    let run = Meter {
        runs: 1,
        ..Meter::default()
    };
    assert_eq!(meter, run);
    assert!(to_bytes(cached.into_body(), 1024).await?.is_empty());

    let mut headers = HeaderMap::new();
    headers.insert(header::IF_NONE_MATCH, tag.clone());
    let cached = host
        .host
        .outside(
            "service",
            "peek",
            true,
            b"{}".to_vec(),
            Some(caller.clone()),
            headers,
        )
        .await?;
    assert!(matches!(cached.outcome, CalledOutcome::NotModified));

    for condition in [None, Some(tag.clone())] {
        for (tool, allowed, status) in [
            ("missing", true, StatusCode::NOT_FOUND),
            ("note", true, StatusCode::METHOD_NOT_ALLOWED),
            ("peek", false, StatusCode::UNAUTHORIZED),
        ] {
            let response = router
                .clone()
                .oneshot(request(tool, condition.clone(), allowed))
                .await?;
            assert_eq!(response.status(), status, "{tool}");
        }
    }

    for refusal in [StatusCode::PAYMENT_REQUIRED, StatusCode::TOO_MANY_REQUESTS] {
        *refused.lock().unwrap() = Some(refusal);
        for condition in [None, Some(tag.clone())] {
            let response = router
                .clone()
                .oneshot(request("peek", condition, true))
                .await?;
            assert_eq!(response.status(), refusal);
        }
    }
    *refused.lock().unwrap() = None;

    assert!(host.host.stop("service").await?);
    for condition in [None, Some(tag)] {
        let response = router
            .clone()
            .oneshot(request("peek", condition, true))
            .await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024).await?)?;
        assert_eq!(body["explain"], "E0018");
    }
    Ok(())
}

#[tokio::test]
async fn a_tag_holds_for_one_caller_until_what_it_reads_changes() -> Result<()> {
    let host = TestHost::open(0).await?;
    let mut image = fixture::image("berm-fixture")?;
    host.deploy("service", &image).await?;
    let router = router(host.host.clone()).layer(Extension(Named("service".into())));
    let ask = async |id: &str, held: &str| -> Result<(StatusCode, String)> {
        let caller: Caller = serde_json::from_value(json!({"id": id}))?;
        let request = Request::get("/tools/peek?args=%7B%7D")
            .header(header::IF_NONE_MATCH, held)
            .extension(caller)
            .body(Body::empty())?;
        let response = router.clone().oneshot(request).await?;
        let tag = response.headers()[header::ETAG].to_str()?.to_owned();
        Ok((response.status(), tag))
    };

    let (_, alice) = ask("alice", "\"none\"").await?;
    let (status, bob) = ask("bob", &alice).await?;
    assert_eq!(status, StatusCode::OK);
    assert_ne!(alice, bob);
    for held in [
        alice.clone(),
        format!("W/{alice}"),
        format!("{bob}, W/{alice}"),
    ] {
        assert_eq!(
            ask("alice", &held).await?,
            (StatusCode::NOT_MODIFIED, alice.clone())
        );
    }

    host.call("service", "note", br#"{"word":"written"}"#)
        .await?;
    let (status, written) = ask("alice", &alice).await?;
    assert_eq!(status, StatusCode::OK);

    host.deploy_with_vars("service", &image, &[("greeting", "hi")])
        .await?;
    let (status, set) = ask("alice", &written).await?;
    assert_eq!(status, StatusCode::OK);

    image.extend([0, 2, 1, b'x']);
    host.deploy_with_vars("service", &image, &[("greeting", "hi")])
        .await?;
    let (status, _) = ask("alice", &set).await?;
    assert_eq!(status, StatusCode::OK);
    Ok(())
}

#[tokio::test]
async fn an_unchanged_answer_is_a_run_that_used_nothing() -> Result<()> {
    let host = TestHost::open(0).await?;
    let image = fixture::image("berm-fixture")?;
    host.deploy("acct/service", &image).await?;
    let caller: Caller = serde_json::from_value(json!({"id": "alice"}))?;
    let ask = |headers| {
        let args = b"{}".to_vec();
        host.host.outside(
            "acct/service",
            "peek",
            true,
            args,
            Some(caller.clone()),
            headers,
        )
    };
    let first = ask(HeaderMap::new()).await?;
    let held = HeaderMap::from_iter([(header::IF_NONE_MATCH, first.headers[header::ETAG].clone())]);
    ask(held).await?;

    let page = serde_json::from_value(json!({"outcome": "unchanged"}))?;
    let (calls, _) = host.host.calls("acct/service", page).await?;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].tool, "peek");
    assert_eq!(calls[0].caller, "alice");
    assert_eq!(calls[0].reason, None);
    let used = calls[0].meter.unwrap();
    assert_eq!((used.runs, used.calls, used.cpu), (1, 0, 0));

    let uses = host.host.usage("acct/service", None).await?;
    let ended = |outcome| {
        uses.iter()
            .find(|used| used.outcome == outcome)
            .unwrap()
            .calls
    };
    assert_eq!(ended(Outcome::Done), 1);
    assert_eq!(ended(Outcome::Unchanged), 1);
    Ok(())
}
