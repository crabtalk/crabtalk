//! `crab request` — what the account asked a person to do, by its code: where
//! it stands, or once it is no longer pending.

use crate::{deployment, format, runtime, terminal};
use anyhow::{Result, bail};
use crabtalk_sdk::{
    account::request::{Purchase, Request, RequestKind, RequestStatus},
    client::{Client, Error},
};
use serde::Serialize;
use std::time::{Duration, Instant};

/// Seconds Cloud holds each ask of `--wait` while the request is pending.
const HOLD: u64 = 60;

/// `result`'s value, or `None` once the request a session must approve in the
/// browser, `E0105`, is approved and done: its page is opened and waited on.
pub fn approved<T>(client: &Client, result: Result<T, Error>) -> Result<Option<T>> {
    match result {
        Err(Error::Api {
            explain: Some(explain),
            request: Some(link),
            ..
        }) if explain == "E0105" => {
            terminal::open(&link.url);
            let request = runtime::wait(client.request(&link.code, 0))?;
            let timeout = request.expires_at.saturating_sub(request.created_at) as u64;
            run(client, &link.code, true, timeout, false)?;
            Ok(None)
        }
        other => Ok(Some(other?)),
    }
}

/// Print a request just made: its page, what it asks, and how to wait for it.
pub fn asked(request: &Request, json: bool) -> Result<()> {
    let wait = format!("crab request {} --wait", request.code);
    if json {
        #[derive(Serialize)]
        struct Next<'a> {
            command: &'a str,
            until: &'a str,
        }
        #[derive(Serialize)]
        struct Asked<'a> {
            #[serde(flatten)]
            request: &'a Request,
            next: Next<'a>,
        }
        return terminal::json(&Asked {
            request,
            next: Next {
                command: &wait,
                until: "status is no longer pending",
            },
        });
    }
    let section = request
        .url
        .trim_end_matches(&request.code)
        .trim_end_matches('/');
    for credential in &request.credentials {
        if let Some(id) = &credential.secret_id {
            eprintln!("secret resource: {id}");
        }
    }
    println!("{}", request.url);
    eprintln!(
        "{}: open the link, or enter {} at {section}, within {} minutes",
        describe(request),
        request.code,
        (request.expires_at - request.created_at) / 60
    );
    eprintln!("then `{wait}`");
    Ok(())
}

/// What `request` asks, priced when it is a payment.
fn describe(request: &Request) -> String {
    if request.kind == RequestKind::Login {
        return "sign crab in".to_owned();
    }
    if request.kind == RequestKind::Deploy {
        let services: Vec<&str> = request.deploys.keys().map(String::as_str).collect();
        return format!("approve deploying {}, signed in", services.join(", "));
    }
    if let Some(access) = &request.access {
        let mut asked: Vec<String> = access
            .scope
            .iter()
            .map(|scope| format!("hold {scope}"))
            .collect();
        asked.extend(
            access
                .services
                .iter()
                .map(|granted| format!("call {}", granted.service)),
        );
        if let Some(budget) = access.budget {
            asked.push(format!("spend {} a day", format::usd(budget as f64)));
        }
        return format!(
            "let key {} {}, signed in",
            access.label,
            asked.join(" and ")
        );
    }
    if request.kind == RequestKind::Grant {
        return "let a key spend, signed in".to_owned();
    }
    if request.kind == RequestKind::Secret {
        let asked: Vec<&str> = request
            .credentials
            .iter()
            .map(|credential| match credential.title.is_empty() {
                true => credential.id.as_str(),
                false => credential.title.as_str(),
            })
            .collect();
        return format!(
            "set {} of {}, signed in",
            asked.join(", "),
            request.service.as_deref().unwrap_or_default()
        );
    }
    if let Some(action) = &request.action {
        return format!(
            "approve {} from {}, signed in",
            action.title, action.service
        );
    }
    let plan = request.plan.as_deref().unwrap_or_default();
    let monthly = request
        .price_micros
        .map(|micros| format!("{} a month", format::usd(micros as f64)))
        .unwrap_or_default();
    match request.purchase {
        Some(Purchase::Plan) => format!("{plan} at {monthly}"),
        Some(Purchase::Credit) => "credit, the amount chosen at checkout".to_owned(),
        None => String::new(),
    }
}

/// End request `code` now, and print it.
pub fn expire(client: &Client, code: &str, json: bool) -> Result<()> {
    let request = runtime::wait(client.expire_request(code))?;
    if json {
        return terminal::json(&request);
    }
    println!(
        "{}  {}  {}",
        request.code,
        request.status,
        describe(&request)
    );
    Ok(())
}

/// Request `code` once it is no longer pending, or as it stands after
/// `timeout` seconds.
pub fn settled(client: &Client, code: &str, timeout: u64) -> Result<Request> {
    let mut deploying = false;
    let until = Instant::now() + Duration::from_secs(timeout);
    loop {
        let left = until.saturating_duration_since(Instant::now()).as_secs();
        let request = runtime::wait(client.request(code, left.min(HOLD)))?;
        if request.status == RequestStatus::Deploying && !deploying {
            eprintln!("deploying…");
            deploying = true;
        }
        if !matches!(
            request.status,
            RequestStatus::Pending | RequestStatus::Deploying | RequestStatus::Running
        ) || left == 0
        {
            return Ok(request);
        }
    }
}

/// Where request `code` stands. With `wait`, once it is no longer pending,
/// giving up after `timeout` seconds. Fails unless it completed or, without
/// `wait`, is still pending.
pub fn run(client: &Client, code: &str, wait: bool, timeout: u64, json: bool) -> Result<()> {
    let request = settled(client, code, if wait { timeout } else { 0 })?;
    if json {
        terminal::json(&request)?;
    } else {
        println!(
            "{}  {}  {}",
            request.code,
            request.status,
            describe(&request)
        );
    }
    if request.kind == RequestKind::Deploy
        && !json
        && matches!(
            request.status,
            RequestStatus::Completed | RequestStatus::Failed
        )
    {
        return deployment::outcome(&request);
    }
    match request.status {
        RequestStatus::Completed => Ok(()),
        RequestStatus::Pending | RequestStatus::Deploying | RequestStatus::Running if wait => {
            bail!("still pending after {timeout}s")
        }
        RequestStatus::Pending | RequestStatus::Deploying | RequestStatus::Running => Ok(()),
        RequestStatus::Declined => bail!("the person declined it"),
        RequestStatus::Failed if request.explain.as_deref() == Some("E0106") => {
            bail!(
                "{}",
                request
                    .failure
                    .as_deref()
                    .unwrap_or("create a new removal request")
            )
        }
        RequestStatus::Failed => bail!(
            "{}; reopen {} to resume the same request",
            request.failure.as_deref().unwrap_or("the action failed"),
            request.url
        ),
        RequestStatus::Expired => bail!("it expired; ask again for a new code"),
    }
}
