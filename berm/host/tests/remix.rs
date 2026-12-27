//! A remix: an image's code with its own text and cron schedules.

use anyhow::Result;
use axum::http::StatusCode;
use berm_api::{
    digest,
    host::{self, Deploy},
    remix::Text,
};
use berm_build::fixture;
use berm_host::test::TestHost;
use serde_json::json;
use std::collections::BTreeMap;

/// 2026-11-29T00:00:30Z.
const NOW: u64 = 1_795_910_430_000;

fn remix(image: &[u8], text: Option<Text>, schedules: &[(&str, &str)]) -> Deploy {
    Deploy {
        storage_id: None,
        reference: "test/feed".to_owned(),
        digest: digest::of(image),
        force: true,
        size: host::database_size(),
        stopped: false,
        check_secrets: false,
        project: None,
        exempt: Vec::new(),
        vars: BTreeMap::new(),
        text,
        schedules: schedules
            .iter()
            .map(|(tool, cron)| (tool.to_string(), cron.to_string()))
            .collect(),
        rollback: false,
    }
}

#[tokio::test]
async fn a_remix_serves_its_own_text_and_schedule_through_a_restart() -> Result<()> {
    let mut host = TestHost::open(NOW).await?;
    let image = fixture::image("berm-feed")?;
    host.deploy("feed", &image).await?;
    let published = host.host.idl("feed")?;
    let tool = published.tools[0].name.clone();
    let skill = "---\nname: acme\ndescription: Read Acme's feed\n---\nAsk for today's items.\n";
    let text: Text = serde_json::from_value(json!({
        "readme": "# Acme feed\n\ncrab call {{service}} read",
        "tools": { &tool: { "prompts": ["What changed today?"] } },
        "skills": { "acme": { "SKILL.md": skill } },
    }))?;

    host.host
        .deploy(
            "feed",
            remix(&image, Some(text), &[("tick", "0 * * * *")]),
            None,
        )
        .await?;
    host.reopen().await?;
    let idl = host.host.idl("feed")?;
    assert_eq!(idl.readme, "# Acme feed\n\ncrab call feed read");
    assert_eq!(idl.tools[0].prompts, ["What changed today?"]);
    assert_eq!(idl.tools[0].description, published.tools[0].description);
    assert!(idl.skills.iter().any(|entry| entry.name == "acme"));
    assert_eq!(
        host.host.skill_file("feed", "acme", "SKILL.md")?,
        skill.as_bytes()
    );
    let tick = host.host.crons("feed").await?.crons.remove(0);
    assert_eq!(tick.cron.as_deref(), Some("0 * * * *"));

    for (text, schedules) in [
        (json!({"tools": {"missing": {"title": "Missing"}}}), vec![]),
        (json!({}), vec![("posts", "0 * * * *")]),
        (json!({}), vec![("tick", "every hour")]),
        (
            json!({"skills": {"acme": {"SKILL.md": "no frontmatter"}}}),
            vec![],
        ),
        (
            json!({"skills": {"acme": {"SKILL.md": skill, "big.md": "x".repeat(1 << 20)}}}),
            vec![],
        ),
    ] {
        let Err(refused) = host
            .host
            .deploy(
                "feed",
                remix(&image, Some(serde_json::from_value(text)?), &schedules),
                None,
            )
            .await
        else {
            panic!("a remix naming what the image lacks is refused");
        };
        assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    }

    host.host
        .deploy("feed", remix(&image, None, &[]), None)
        .await?;
    assert_eq!(host.host.idl("feed")?.readme, published.readme);
    assert_eq!(
        host.host.crons("feed").await?.crons[0].cron.as_deref(),
        Some("* * * * *")
    );
    Ok(())
}

#[tokio::test]
async fn a_remixable_image_lists_each_tool_once_between_its_idl_and_runtime() -> Result<()> {
    let host = TestHost::open(NOW).await?;
    host.deploy("feed", &fixture::image("berm-feed")?).await?;
    let idl = host.host.idl("feed")?;
    let runtime = host.host.runtime("feed").await?;
    assert!(idl.tools.iter().any(|spec| spec.name == "tick"));
    assert!(runtime.tools.is_empty());
    Ok(())
}
