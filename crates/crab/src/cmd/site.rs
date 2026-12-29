//! `crab site` — the websites whose pages call the account's services, which
//! Cloud's API calls apps.

use crate::{runtime, terminal};
use anyhow::{Context, Result, bail};
use crabtalk_sdk::{
    account::app::{App, AppRequest, Issuer},
    client::Client,
};

pub fn ls(client: &Client, json: bool) -> Result<()> {
    let sites = runtime::wait(client.apps())?;
    if json {
        return terminal::json(&sites);
    }
    for site in &sites {
        println!("{}  {}", site.id, site.name);
        println!("  origins   {}", site.origins.join(", "));
        println!("  services  {}", site.services.join(", "));
        for issuer in &site.issuers {
            println!("  issuer    {} for {}", issuer.issuer, issuer.audience);
        }
        if site.mcp {
            println!("  mcp       its services' own MCP servers take its issuers' tokens");
        }
    }
    Ok(())
}

/// What a website is made or replaced with, `issuers` as `ISSUER=AUDIENCE`.
pub fn request(
    name: &str,
    origins: &[String],
    services: &[String],
    issuers: &[String],
    mcp: bool,
) -> Result<AppRequest> {
    let issuers = issuers
        .iter()
        .map(|pair| match pair.split_once('=') {
            Some((issuer, audience)) => Ok(Issuer {
                issuer: issuer.to_owned(),
                audience: audience.to_owned(),
            }),
            None => bail!("{pair:?} is not ISSUER=AUDIENCE"),
        })
        .collect::<Result<_>>()?;
    Ok(AppRequest {
        name: name.to_owned(),
        origins: origins.to_vec(),
        issuers,
        services: services.to_vec(),
        mcp,
    })
}

pub fn create(client: &Client, request: &AppRequest, json: bool) -> Result<()> {
    let site = runtime::wait(client.create_app(request))?;
    if json {
        return terminal::json(&site);
    }
    println!("{}", site.id);
    eprintln!("{} added: its pages send this id as X-App", site.name);
    Ok(())
}

pub fn find(client: &Client, site: &str) -> Result<App> {
    let mut sites = runtime::wait(client.apps())?;
    if let Some(at) = sites.iter().position(|listed| listed.id == site) {
        return Ok(sites.swap_remove(at));
    }
    sites.retain(|listed| listed.name == site);
    if sites.len() > 1 {
        let ids: Vec<_> = sites.iter().map(|listed| listed.id.as_str()).collect();
        bail!(
            "{} websites are named {site:?}; use an id: {}",
            ids.len(),
            ids.join(", ")
        );
    }
    sites.pop().with_context(|| {
        format!("no website {site:?} on this account; `crab site ls` lists them, and `--org` names an org's")
    })
}

pub fn update(client: &Client, id: &str, request: &AppRequest, json: bool) -> Result<()> {
    let site = runtime::wait(client.update_app(id, request))?;
    if json {
        return terminal::json(&site);
    }
    eprintln!("{} replaced", site.name);
    Ok(())
}

pub fn grant(client: &Client, site: &str, service: &str, json: bool) -> Result<()> {
    let mut site = find(client, site)?;
    if !site.services.iter().any(|listed| listed == service) {
        let id = site.id.clone();
        site.services.push(service.to_owned());
        site = runtime::wait(client.update_app(&id, &site.into()))?;
    }
    if json {
        return terminal::json(&site);
    }
    eprintln!("{} may call {}", site.name, site.services.join(", "));
    Ok(())
}

pub fn revoke(client: &Client, site: &str, service: &str, yes: bool, json: bool) -> Result<()> {
    let mut site = find(client, site)?;
    let Some(at) = site.services.iter().position(|listed| listed == service) else {
        bail!(
            "{} has no service {service}; it has {}",
            site.name,
            site.services.join(", ")
        );
    };
    terminal::confirm(yes, &format!("stop {} calling {service}", site.name))?;
    let id = site.id.clone();
    site.services.remove(at);
    let site = runtime::wait(client.update_app(&id, &site.into()))?;
    if json {
        return terminal::json(&site);
    }
    eprintln!("{} no longer calls {service}", site.name);
    Ok(())
}

pub fn rm(client: &Client, site: &str, yes: bool) -> Result<()> {
    let site = find(client, site)?;
    terminal::confirm(yes, &format!("delete the website {}", site.name))?;
    runtime::wait(client.delete_app(&site.id))?;
    eprintln!("deleted {}", site.name);
    Ok(())
}
