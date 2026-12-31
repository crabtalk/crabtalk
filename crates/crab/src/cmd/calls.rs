//! `crab call ls` — a service's calls over the last 7 days, newest first.

use crate::{format, runtime, terminal};
use anyhow::Result;
use crabtalk_sdk::client::Client;

pub fn run(
    client: &Client,
    name: &str,
    tool: Option<&str>,
    outcome: Option<&str>,
    limit: u32,
    json: bool,
) -> Result<()> {
    let calls = runtime::wait(client.calls(name, tool, outcome, limit))?;
    if json {
        return terminal::json(&calls);
    }
    if calls.is_empty() {
        println!("no calls in the last 7 days");
        return Ok(());
    }
    println!(
        "{:<20}  {:<20}  {:<9}  {:>8}  {:<28}  COST",
        "AT", "TOOL", "OUTCOME", "MS", "CALLER"
    );
    for costed in &calls {
        let call = &costed.call;
        let cost = costed
            .cost_micros_decimal
            .as_deref()
            .and_then(|micros| micros.parse::<f64>().ok())
            .map_or_else(|| "-".to_owned(), format::usd);
        println!(
            "{:<20}  {:<20}  {:<9}  {:>8}  {:<28}  {cost}",
            format::instant(call.at),
            call.tool,
            call.outcome,
            call.ms,
            format!("{} {}", call.source, call.caller),
        );
        for line in call.reason.iter().flat_map(|reason| reason.lines()) {
            println!("  {line}");
        }
    }
    Ok(())
}
