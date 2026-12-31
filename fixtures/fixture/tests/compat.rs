//! A saved pair of images of every ABI version a host runs, from
//! `MIN_ABI_VERSION` to `ABI_VERSION`: each keeps loading, its tools reach
//! their host calls and answer as built, a deploy takes each but one declaring
//! what the host no longer knows, and a rollback deploys any of them.

use anyhow::{Context, Result};
use berm_abi::{ABI_VERSION, MIN_ABI_VERSION};
use berm_api::{Manifest, Output};
use berm_build::fixture::{COMPAT, Compat};
use berm_host::{Denied, test::TestHost};
use serde_json::{Value, json};

#[test]
fn every_saved_pair_is_of_a_version_a_host_runs() {
    for pair in COMPAT {
        assert!(
            (MIN_ABI_VERSION..=ABI_VERSION).contains(&pair.version),
            "ABI version {} is retired; delete its row",
            pair.version
        );
    }
}

#[tokio::test]
async fn every_abi_version_keeps_loading_deploys_unless_it_declares_what_is_gone_and_rolls_back()
-> Result<()> {
    for version in MIN_ABI_VERSION..=ABI_VERSION {
        let pair = COMPAT
            .iter()
            .find(|pair| pair.version == version)
            .with_context(|| {
                format!("no saved pair of ABI version {version}; add its row to COMPAT")
            })?;
        for (service, sha256) in pair.images() {
            let image = Compat::image(sha256)?;
            let deployed = TestHost::open(0).await?.deploy(service, &image).await;
            if declares_removed(service, version) {
                let refused = deployed.err().expect("a deploy refuses what is gone");
                let denied = refused.downcast_ref::<Denied>().expect("a refusal");
                assert_eq!(denied.explain, Some("E0118"), "{}", denied.message);
            } else {
                deployed.with_context(|| format!("{service} of ABI version {version}"))?;
            }
            let manifest = Manifest::retained(&image)
                .with_context(|| format!("{service} of ABI version {version} as a rollback"))?;
            assert_eq!(manifest.abi_version, Some(version), "{service}");
            TestHost::open(0)
                .await?
                .rolled_back(service, &image)
                .await
                .with_context(|| format!("{service} of ABI version {version} rolled back"))?;
            let host = TestHost::open(0).await?;
            host.restored(service, &image).await?;
            let loaded = host
                .host
                .get(service)
                .with_context(|| format!("{service} of ABI version {version} did not load"))?;
            let mut tools: Vec<_> = loaded.tools().collect();
            tools.sort_unstable();
            let declared: Vec<_> = manifest
                .tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect();
            assert_eq!(tools, declared, "{service} of ABI version {version}");
        }
    }
    Ok(())
}

/// Whether `service`'s saved image of ABI version `version` declares a record
/// the host no longer knows: version 8's fixture has workflows.
fn declares_removed(service: &str, version: u32) -> bool {
    service == "fixture" && version == 8
}

/// Where the fixture's fetching tools reach, answered by the test host.
const URL: &str = "http://127.0.0.1/compat";

/// Arguments that carry `tool` past its own parsing to its host calls.
fn args(tool: &str) -> Value {
    let secret = format!("secret_{}", "0".repeat(32));
    match tool {
        "ask_note" => json!({"target": "fixture", "word": "w"}),
        "remove_secret" => json!({"id": secret}),
        "save_secret" => json!({"value": "key", "host": "127.0.0.1"}),
        "bind_secret" | "secret_owner" => json!({"id": secret, "host": "127.0.0.1"}),
        "echo" | "nest" => json!({"query": "hi"}),
        "fetch" | "flaky" | "reach" => json!({"url": URL}),
        "forget" => json!({"key": "k"}),
        "http_batch_probe" | "http_reply_probe" => json!({"urls": [URL]}),
        "invoke" => json!({"service": "keeper", "tool": "count", "args": "{}"}),
        "lowered" => json!({"memory": 8 << 20, "rounds": 1}),
        "note" | "put" | "relay" | "hook" => json!({"word": "w", "text": "t"}),
        "recurse" => json!({"depth": 1}),
        "spin" => json!({"rounds": 1}),
        "stored_text" => json!({"key": "k", "text": "t"}),
        "tick" => json!({"delay": 0}),
        "vouched" => json!({"subject": "someone"}),
        "workflow_item" => json!({"index": 0}),
        "workflow_mail" => json!({"url": URL, "idempotency_key": "k"}),
        _ => json!({}),
    }
}

/// The failure `tool` of ABI version `version` answers by design once it
/// reaches its host calls; `None` for a tool that finishes.
fn refusal(service: &str, tool: &str, version: u32) -> Option<&'static str> {
    match (service, tool) {
        ("fixture", "boom") => Some("boom, as requested"),
        ("fixture", "guarded") => Some("services only"),
        ("fixture", "undeclared") => Some("is not declared in [vars]"),
        ("fixture", "flaky") => Some("upstream said ok"),
        ("fixture", "nest") | ("keeper", "relay") => Some("no service named \"inner\""),
        ("fixture", "call_context") if version < 9 => Some("berm.workflow.run is retired"),
        _ => None,
    }
}

#[tokio::test]
async fn every_abi_versions_tools_reach_their_host_calls_and_answer_as_built() -> Result<()> {
    for pair in COMPAT {
        let host = TestHost::open(0).await?;
        host.arrange("GET", URL, 200, "ok");
        host.arrange("POST", URL, 200, "ok");
        let images = pair
            .images()
            .into_iter()
            .map(|(service, sha256)| Ok((service, Compat::image(sha256)?)))
            .collect::<Result<Vec<_>>>()?;
        for (service, image) in &images {
            host.restored(service, image).await?;
        }
        for (service, image) in &images {
            for tool in Manifest::accepted(image)?.tools {
                let at = format!("{service}.{} of ABI version {}", tool.name, pair.version);
                let ran = host
                    .call(service, &tool.name, args(&tool.name).to_string().as_bytes())
                    .await
                    .with_context(|| at.clone())?;
                match (refusal(service, &tool.name, pair.version), &ran.result) {
                    (None, Output::Done(_)) => {}
                    (Some(expected), Output::Failed(failure)) if failure.contains(expected) => {}
                    (_, result) => panic!("{at} answered {result:?}"),
                }
            }
        }
    }
    Ok(())
}
