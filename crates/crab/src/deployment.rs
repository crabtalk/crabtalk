use crate::{
    cmd::{inspect, request},
    runtime,
};
use anyhow::{Result, bail};
use berm_api::{Deployed, digest};
use crabtalk_sdk::{
    account::request::{Request, RequestStatus},
    client::{Client, Error},
    services::service::{DeployRequest, DeployResult, DeploySetRequest, UploadRequest},
};
use std::collections::BTreeMap;

const UNAPPROVED: [&str; 2] = ["E0022", "E0026"];

pub(crate) fn submit(
    client: &Client,
    services: BTreeMap<String, DeployRequest>,
    copy_values: BTreeMap<String, BTreeMap<String, String>>,
    yes: bool,
) -> Result<()> {
    let Some(owner) = &client.owner else {
        return report_results(client, &runtime::wait(direct(client, services, yes))?);
    };
    if yes {
        match runtime::wait(direct(client, services.clone(), yes)) {
            Err(Error::Api {
                explain: Some(code),
                ..
            }) if UNAPPROVED.contains(&code.as_str()) => {
                eprintln!("this sign-in may not deploy by itself, so a person approves it");
            }
            deployed => return report_results(client, &deployed?),
        }
    }
    let asked = runtime::wait(client.ask_deploy_for(owner.name(), services, copy_values, ""))?;
    request::asked(&asked, false)
}

async fn direct(
    client: &Client,
    mut services: BTreeMap<String, DeployRequest>,
    yes: bool,
) -> Result<BTreeMap<String, DeployResult>, Error> {
    match services.pop_first() {
        Some((name, request)) if services.is_empty() => {
            let deployed = client.deploy(&name, &request).await?;
            Ok(BTreeMap::from([(name, DeployResult::from(deployed))]))
        }
        first => {
            services.extend(first);
            client
                .deploy_set(&DeploySetRequest {
                    services,
                    partial: !yes,
                })
                .await
        }
    }
}

fn report_results(client: &Client, results: &BTreeMap<String, DeployResult>) -> Result<()> {
    for (name, deployed) in results {
        match deployed {
            DeployResult::Live(deployed) => report(client, name, deployed)?,
            DeployResult::Failed {
                failure, explain, ..
            } => {
                eprintln!("{name}: {failure} {}", explain.as_deref().unwrap_or(""))
            }
        }
    }
    if results
        .values()
        .any(|one| matches!(one, DeployResult::Failed { .. }))
    {
        bail!("some services failed");
    }
    Ok(())
}

/// Fail naming each service `request` did not put live; each one live is
/// printed unless `json` already holds it.
pub(crate) fn outcome(request: &Request, json: bool) -> Result<()> {
    if let Some(failure) = &request.failure {
        match &request.explain {
            Some(code) => bail!("the approved deploy failed [{code}]: {failure}"),
            None => bail!("the approved deploy failed: {failure}"),
        }
    }
    let mut results = request.results.clone();
    for (name, deployed) in &request.deployed {
        results
            .entry(name.clone())
            .or_insert_with(|| deployed.clone().into());
    }
    let mut failed = false;
    for (name, result) in &results {
        match result {
            DeployResult::Live(_) if json => {}
            DeployResult::Live(deployed) => {
                println!("{name}  live");
                for broken in &deployed.breaks {
                    println!("  breaks  {broken}");
                }
            }
            DeployResult::Failed {
                failure, explain, ..
            } => {
                failed = true;
                eprintln!("{name}: {failure} {}", explain.as_deref().unwrap_or(""));
            }
        }
    }
    if failed || request.status == RequestStatus::Failed {
        bail!("some services failed");
    }
    Ok(())
}

/// Show what `name` serves now that `deployed` installed it, how it breaks
/// callers, and the secrets it needs that are not set.
fn report(client: &Client, name: &str, deployed: &Deployed) -> Result<()> {
    // The host compiled it to answer, so what comes back is what it will
    // serve.
    let (running, vars, terms, set) = runtime::wait(async {
        tokio::try_join!(
            client.runtime(name),
            client.vars(name),
            client.terms(name),
            client.secrets(name)
        )
    })?;
    inspect::show(&deployed.service, Some(&running), Some(&vars), &terms, None);
    for broken in &deployed.breaks {
        println!("  breaks  {broken}");
    }
    let unset: Vec<&String> = running
        .deps
        .secrets
        .iter()
        .filter(|secret| !set.iter().any(|one| one.name == **secret && one.sent()))
        .collect();
    for secret in &unset {
        println!("  unset   secret {secret}");
    }
    Ok(())
}

/// Upload `image` for `name`'s deploy unless the host holds it already,
/// answering the digest the deploy names it by.
pub(crate) fn send(client: &Client, name: &str, image: Vec<u8>) -> Result<String> {
    let sha256 = digest::hex(&image);
    let size = image.len() as u64;
    let request = UploadRequest {
        sha256: sha256.clone(),
        size,
    };
    if let Some(url) = runtime::wait(client.image(name, &request))?.upload {
        eprintln!("uploading the image, {size} bytes");
        runtime::wait(client.upload(&url, image, size))?;
    }
    Ok(digest::prefixed(&sha256))
}
