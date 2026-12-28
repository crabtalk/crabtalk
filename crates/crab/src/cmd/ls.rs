//! `crab ls` — what an account runs.

use crate::{runtime, terminal};
use anyhow::{Result, bail};
use crabtalk_sdk::{
    client::Client,
    services::service::{Owned, Status},
};

/// Enough of a digest to tell two images apart at a glance, which is all a
/// listing is for. `inspect` prints the whole one.
const SHORT: usize = 12;

/// List the services of `account`, or of the context's own account.
pub fn run(client: &Client, account: Option<&str>, json: bool) -> Result<()> {
    if account.is_some() && client.owner.is_none() {
        bail!("the local node has no accounts: list its services with `crab ls`");
    }
    let services = runtime::wait(client.list(account))?;
    if json {
        return terminal::json(&services);
    }
    if services.is_empty() {
        println!("no services deployed");
        return Ok(());
    }

    let width = services
        .iter()
        .map(|owned| owned.service.name.len())
        .max()
        .unwrap_or(0)
        .max("NAME".len());

    println!(
        "{:<width$}  {:<SHORT$}  {:<7}  TOOLS",
        "NAME", "DIGEST", "STATE"
    );
    for owned in &services {
        let state = match owned.status {
            Status::Running => "running",
            Status::Stopped => "stopped",
            Status::Failing => "failing",
        };
        println!(
            "{:<width$}  {:<SHORT$}  {state:<7}  {}",
            owned.service.name,
            digest(owned),
            tools(owned),
        );
    }
    Ok(())
}

fn digest(owned: &Owned) -> &str {
    let digest = &owned.service.digest;
    digest.get(..SHORT).unwrap_or(digest)
}

fn tools(owned: &Owned) -> String {
    owned
        .service
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
