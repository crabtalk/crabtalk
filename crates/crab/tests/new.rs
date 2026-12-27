use anyhow::Result;
use berm_api::{
    Output,
    host::{Caller, Deploy},
};
use crabtalk::host::Node;
use serde_json::json;
use std::{fs, path::Path, process::Command, time::Duration};
use tokio::time;

#[tokio::test]
async fn renamed_starter_tools_build_and_state_survives_callers_and_restarts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let output = Command::new(env!("CARGO_BIN_EXE_crab"))
        .args(["new", "notes"])
        .current_dir(root.path())
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let project = root.path().join("notes");
    assert!(!project.join("tests/tools.rs").exists());
    let manifest = project.join("Cargo.toml");
    let lang = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../berm/lang")
        .canonicalize()?;
    let text = fs::read_to_string(&manifest)?;
    let dependency = text
        .lines()
        .find(|line| line.starts_with("berm-lang ="))
        .unwrap();
    fs::write(
        &manifest,
        text.replace(dependency, &format!("berm-lang = {{ path = {:?} }}", lang)),
    )?;
    let source = project.join("src/lib.rs");
    fs::write(
        &source,
        fs::read_to_string(&source)?.replace("pub fn echo(", "pub fn greeting(").replace("#[tool(access = \"public\", prompt = \"echo back hello world\")]\npub fn greeting", "#[tool(access = \"public\", price = 2000, idempotency = \"24h\", catalog = \"web.search\", prompt = \"Echo a greeting\", prompt = \"Greet a new teammate\", prompt = \"Say hello in French\")]\npub fn greeting"),
    )?;
    let image = fs::read(berm_build::build(&project, None)?)?;
    let manifest = berm_api::Manifest::try_from(image.as_slice())?;
    let greeting = manifest
        .tools
        .iter()
        .find(|tool| tool.name == "greeting")
        .unwrap();
    assert_eq!(greeting.price, Some(2000));
    assert_eq!(greeting.idempotency_ms, Some(86_400_000));
    assert_eq!(
        greeting.prompts,
        [
            "Echo a greeting",
            "Greet a new teammate",
            "Say hello in French"
        ]
    );
    assert_eq!(greeting.catalog.as_deref(), Some("web.search"));
    let state = root.path().join("host");
    let node = Node::new(
        state.clone(),
        state.join("secrets.toml"),
        4,
        Duration::from_secs(1),
        Duration::from_secs(30),
    )
    .await?;
    let digest = node.keep(&image).await?;
    let deploy: Deploy =
        serde_json::from_value(json!({"reference":digest,"digest":digest,"force":true}))?;
    node.deploy("notes", deploy).await?;
    let alice: Caller = serde_json::from_value(json!({"id":"alice"}))?;
    let bob: Caller = serde_json::from_value(json!({"id":"bob"}))?;
    assert!(matches!(
        node.host
            .call(
                "notes",
                Some(&alice),
                "greeting",
                br#"{"query":"hi"}"#.to_vec(),
                false
            )
            .await?
            .1,
        Output::Done(_)
    ));
    node.host
        .call(
            "notes",
            Some(&alice),
            "remember",
            br#"{"message":"kept"}"#.to_vec(),
            false,
        )
        .await?;
    let result = node
        .host
        .call("notes", Some(&bob), "recall", b"{}".to_vec(), false)
        .await?
        .1;
    assert!(matches!(result, Output::Done(value) if value == r#""kept""#));
    drop(node);
    let node = Node::new(
        state.clone(),
        state.join("secrets.toml"),
        4,
        Duration::from_secs(1),
        Duration::from_secs(30),
    )
    .await?;
    time::timeout(Duration::from_secs(5), async {
        while node.get("notes").is_none() {
            time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    let result = node
        .host
        .call("notes", Some(&bob), "recall", b"{}".to_vec(), false)
        .await?
        .1;
    assert!(matches!(result, Output::Done(value) if value == r#""kept""#));
    Ok(())
}
