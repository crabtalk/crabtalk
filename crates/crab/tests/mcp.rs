use anyhow::Result;
use axum::{
    Router,
    body::{self, Body},
    http::{HeaderMap, Request, StatusCode},
};
use berm_api::host::{self, Deploy};
use berm_build::fixture;
use crabtalk::host::Node;
use crabtalk_sdk::mcp::{Inspection, skill};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time;
use tower::ServiceExt;

struct Client {
    router: Router,
    session: Option<String>,
}

impl Client {
    async fn post(
        &self,
        message: Value,
        caller: Option<&str>,
    ) -> Result<(StatusCode, HeaderMap, Value)> {
        let mut request = Request::post("/mcp")
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18");
        if let Some(session) = &self.session {
            request = request.header("mcp-session-id", session);
        }
        if let Some(caller) = caller {
            request = request.header(host::CALLER, caller);
        }
        let response = self
            .router
            .clone()
            .oneshot(request.body(Body::from(message.to_string()))?)
            .await?;
        let (parts, body) = response.into_parts();
        let bytes = time::timeout(Duration::from_secs(10), body::to_bytes(body, 1 << 20)).await??;
        let value = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            String::from_utf8_lossy(&bytes)
                .lines()
                .filter_map(|line| line.strip_prefix("data: "))
                .find_map(|data| serde_json::from_str(data).ok())
                .unwrap_or(Value::Null)
        });
        Ok((parts.status, parts.headers, value))
    }

    async fn call(&self, name: &str, arguments: Value, caller: Option<&str>) -> Result<Value> {
        let (status, _, message) = self
            .post(
                json!({
                    "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                    "params": {"name": name, "arguments": arguments}
                }),
                caller,
            )
            .await?;
        assert_eq!(status, StatusCode::OK);
        assert!(message.get("error").is_none(), "{message}");
        Ok(message["result"].clone())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_uses_each_requests_caller_for_discovery_and_execution() -> Result<()> {
    let image = fixture::image("berm-fixture")?;
    let root = tempfile::tempdir()?;
    let node = Node::new(
        root.path().into(),
        root.path().join("secrets.toml"),
        8,
        Duration::from_secs(1),
        Duration::from_secs(30),
    )
    .await?;
    let digest = node.keep(&image).await?;
    let deploy: Deploy =
        serde_json::from_value(json!({"reference": digest, "digest": digest, "force": true}))?;
    node.deploy("fixture", deploy).await?;
    let mut client = Client {
        router: node.clone().router(),
        session: None,
    };
    let (status, headers, initialized) = client
        .post(
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "test", "version": "0"}}
            }),
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert!(initialized["result"].is_object(), "{initialized}");
    assert_eq!(
        initialized["result"]["capabilities"]["extensions"][skill::EXTENSION],
        json!({})
    );
    client.session = Some(headers["mcp-session-id"].to_str()?.to_owned());
    let (status, _, _) = client
        .post(
            json!({
                "jsonrpc": "2.0", "method": "notifications/initialized"
            }),
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    for (header, expected) in [
        (None, Value::Null),
        (Some(r#"{"id":"alice"}"#), json!("alice")),
    ] {
        let result = client.call("status", json!({}), header).await?;
        let value = result.get("structuredContent").cloned().unwrap_or_else(|| {
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
        });
        assert_eq!(value, json!({"kind":"local","caller":expected}));
    }

    let (_, _, listed) = client
        .post(
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            None,
        )
        .await?;
    let advertised = listed["result"]["tools"].as_array().unwrap();
    assert_eq!(advertised.len(), 6);
    for tool in advertised {
        assert!(tool["title"].is_string(), "{tool}");
    }
    for (name, read_only) in [
        ("status", true),
        ("services", true),
        ("query", true),
        ("call", false),
    ] {
        let tool = advertised.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], read_only);
        assert_eq!(tool["annotations"]["destructiveHint"], !read_only);
    }
    let inspect = advertised
        .iter()
        .find(|tool| tool["name"] == "inspect")
        .unwrap();
    assert_eq!(inspect["annotations"]["readOnlyHint"], true);
    assert_eq!(inspect["inputSchema"]["required"], json!(["service"]));

    let anonymous = client
        .call("search", json!({"query": "fixture"}), None)
        .await?;
    assert_eq!(anonymous["content"][0]["text"], "[]");
    let alice = r#"{"id":"alice"}"#;
    let found = client
        .call("search", json!({"query": "fixture"}), Some(alice))
        .await?;
    let found: Value = serde_json::from_str(found["content"][0]["text"].as_str().unwrap())?;
    let tools = found[0]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "whoami"));
    assert!(!tools.iter().any(|tool| tool["name"] == "tick"));

    let inspected = client
        .call(
            "inspect",
            json!({"service": found[0]["service"]}),
            Some(alice),
        )
        .await?;
    let inspection: Inspection =
        serde_json::from_str(inspected["content"][0]["text"].as_str().unwrap())?;
    assert_eq!(inspection.service, "fixture");
    assert!(inspection.prices.is_empty());
    let names: Vec<_> = inspection
        .definition
        .tools
        .iter()
        .map(|tool| &tool.name)
        .collect();
    let found_names: Vec<_> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, found_names);
    let echo = inspection
        .definition
        .tools
        .iter()
        .find(|tool| tool.name == "echo")
        .unwrap();
    assert_eq!(echo.parameters["properties"]["query"]["type"], "string");
    let echoed = client
        .call(
            "call",
            json!({
                "service": inspection.service, "tool": echo.name, "input": {"query": "hello"}
            }),
            Some(alice),
        )
        .await?;
    let echoed: Value = serde_json::from_str(echoed["content"][0]["text"].as_str().unwrap())?;
    assert_eq!(echoed["query"], "hello");

    let (_, _, resource) = client
        .post(
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "resources/read",
                "params": {"uri": "crab://fixture"}
            }),
            Some(alice),
        )
        .await?;
    assert_eq!(
        resource["result"]["contents"][0]["text"],
        inspection.definition.readme
    );
    assert_eq!(resource["result"]["contents"].as_array().unwrap().len(), 1);

    let guide = "crab://fixture/skills/fixture-guide/SKILL.md";
    assert_eq!(inspection.skills.len(), 1);
    assert_eq!(inspection.skills[0].name, "fixture-guide");
    assert_eq!(
        inspection.skills[0].description,
        "Call the fixture service's echo tool."
    );
    assert_eq!(inspection.skills[0].uri, guide);
    assert!(inspection.definition.skills.is_empty());
    for (uri, caller, expected) in [
        (guide, Some(alice), Some("# Fixture guide")),
        (
            "crab://fixture/skills/fixture-guide/references/notes.md",
            Some(alice),
            Some("Echo answers what it was sent."),
        ),
        (guide, None, None),
        (
            "crab://fixture/skills/fixture-guide/missing.md",
            Some(alice),
            None,
        ),
    ] {
        let (_, _, read) = client
            .post(
                json!({"jsonrpc": "2.0", "id": 3, "method": "resources/read", "params": {"uri": uri}}),
                caller,
            )
            .await?;
        match expected {
            Some(text) => {
                let contents = &read["result"]["contents"][0];
                assert!(contents["text"].as_str().unwrap().contains(text), "{read}");
                assert_eq!(contents["mimeType"], "text/markdown");
            }
            None => assert_eq!(read["error"]["code"], -32002, "{read}"),
        }
    }

    let response = client
        .router
        .clone()
        .oneshot(
            Request::get(format!(
                "/services/{}/fixture/skills/fixture-guide/references/notes.md",
                crabtalk_sdk::client::LOCAL
            ))
            .header("host", "localhost")
            .header(host::CALLER, alice)
            .body(Body::empty())?,
        )
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let notes = body::to_bytes(response.into_body(), 1 << 20).await?;
    assert_eq!(&notes[..], b"Echo answers what it was sent.\n");

    let (_, _, listed) = client
        .post(
            json!({"jsonrpc": "2.0", "id": 5, "method": skill::LIST}),
            None,
        )
        .await?;
    let skills = listed["result"]["skills"].as_array().unwrap();
    assert_eq!(listed["result"]["resultType"], "complete");
    assert!(
        skills
            .iter()
            .all(|entry| !entry["uri"].as_str().unwrap().starts_with("crab://"))
    );
    let crab = skills
        .iter()
        .find(|entry| entry["uri"] == "skill://crab/SKILL.md")
        .unwrap();
    assert_eq!(crab["frontmatter"]["name"], "crab");
    let (_, _, got) = client
        .post(
            json!({"jsonrpc": "2.0", "id": 6, "method": skill::GET, "params": {"uri": "skill://crab/SKILL.md"}}),
            None,
        )
        .await?;
    assert_eq!(got["result"]["skill"], *crab);
    let (_, _, read) = client
        .post(
            json!({"jsonrpc": "2.0", "id": 7, "method": "resources/read", "params": {"uri": "skill://crab/SKILL.md"}}),
            None,
        )
        .await?;
    let text = read["result"]["contents"][0]["text"].as_str().unwrap();
    let file = &crab["resources"][0];
    assert_eq!(file["uri"], "skill://crab/SKILL.md");
    assert_eq!(file["size"], text.len());
    assert_eq!(file["digest"], berm_api::digest::of(text.as_bytes()));
    for uri in [
        guide,
        "skill://missing/SKILL.md",
        "skill://crab/references/cli.md",
    ] {
        let (_, _, got) = client
            .post(
                json!({"jsonrpc": "2.0", "id": 8, "method": skill::GET, "params": {"uri": uri}}),
                None,
            )
            .await?;
        assert_eq!(got["error"]["code"], -32602, "{got}");
    }

    for (service, caller) in [
        ("fixture", None),
        ("missing", Some(alice)),
        ("owner/fixture", Some(alice)),
    ] {
        let inspected = client
            .call("inspect", json!({"service": service}), caller)
            .await?;
        assert_eq!(inspected["isError"], true, "{inspected}");
        let (_, _, resource) = client
            .post(
                json!({
                    "jsonrpc": "2.0", "id": 4, "method": "resources/read",
                    "params": {"uri": format!("crab://{service}")}
                }),
                caller,
            )
            .await?;
        assert_eq!(resource["error"]["code"], -32002, "{resource}");
    }

    let owned = client.call("services", json!({}), Some(alice)).await?;
    assert_eq!(owned["content"][0]["text"], "[\"fixture\"]");
    let hidden = client.call("services", json!({}), None).await?;
    assert_eq!(hidden["content"][0]["text"], "[]");
    assert!(tools.iter().all(|tool| tool.get("parameters").is_none()
        && tool.get("description").is_none()
        && tool.get("price").is_none()));
    let queried = client
        .call(
            "query",
            json!({"service":"fixture", "tool":"peek", "input":{}}),
            Some(alice),
        )
        .await?;
    assert_ne!(queried["isError"], true, "{queried}");
    let refused = client
        .call(
            "query",
            json!({"service":"fixture", "tool":"whoami", "input":{}}),
            Some(alice),
        )
        .await?;
    assert_eq!(refused["isError"], true);
    assert_eq!(refused["structuredContent"]["explain"], "E0077");
    assert!(
        refused["structuredContent"]["error"]
            .as_str()
            .unwrap()
            .contains("use call")
    );
    let input = json!({"service": "fixture", "tool": "whoami"});
    let called = client.call("call", input.clone(), Some(alice)).await?;
    assert_eq!(called["content"][0]["text"], r#""account alice owner""#);
    let called = client
        .call("call", input.clone(), Some(r#"{"id":"bob"}"#))
        .await?;
    assert_eq!(called["content"][0]["text"], r#""account bob owner""#);
    for caller in [None] {
        let called = client.call("call", input.clone(), caller).await?;
        assert_eq!(called["isError"], true);
        let found = client
            .call("search", json!({"query": "fixture"}), caller)
            .await?;
        assert_eq!(found["content"][0]["text"], "[]");
    }
    let called = client
        .call(
            "call",
            json!({"service": "fixture", "tool": "tick"}),
            Some(alice),
        )
        .await?;
    assert_eq!(called["isError"], true);
    let called = client.call("call", input, Some(r#"{"id":"alice","app":"app","user":{"issuer":"https://id.example","subject":"42"}}"#)).await?;
    assert_eq!(
        called["content"][0]["text"],
        r#""app app alice owner user https://id.example 42""#
    );
    assert!(node.run("fixture", false).await?);
    let stopped = client
        .call("inspect", json!({"service": "fixture"}), Some(alice))
        .await?;
    assert_eq!(stopped["isError"], true);
    let stopped = client
        .call("search", json!({"query": "fixture"}), Some(alice))
        .await?;
    assert_eq!(stopped["content"][0]["text"], "[]");

    let (status, _, _) = client
        .post(
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
            Some("invalid"),
        )
        .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    Ok(())
}
