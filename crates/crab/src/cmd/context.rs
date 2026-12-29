//! `crab context` — name the hosts `crab` talks to, and pick one.

use crate::{
    context::{Context, Contexts},
    terminal,
};
use anyhow::{Context as _, Result};
use crabtalk_sdk::client::Owner;
use serde::Serialize;
use std::io::Read;

/// Name `host` as `name`: a local node, or with a key, Cloud. The key is
/// `token`, or read from stdin when `token_stdin`.
pub fn add(name: &str, host: &str, token: Option<&str>, token_stdin: bool) -> Result<()> {
    let token = match token_stdin {
        true => {
            let mut token = String::new();
            std::io::stdin()
                .read_to_string(&mut token)
                .context("reading the key from stdin")?;
            Some(token.trim().to_owned())
        }
        false => token.map(str::to_owned),
    };
    let mut contexts = Contexts::load()?;
    let context = match token {
        Some(token) => Context::signed(host.to_owned(), token)?,
        None => Context {
            host: host.to_owned(),
            token: None,
            account_id: None,
            owner: None,
        },
    };
    let who = context
        .owner
        .as_ref()
        .map(|owner| format!(" as {}", owner.name()))
        .unwrap_or_default();
    contexts.insert(name, context)?;
    contexts.save()?;
    eprintln!("added {name}{who}");
    Ok(())
}

/// Send every later call to `name`.
pub fn use_(name: &str) -> Result<()> {
    let mut contexts = Contexts::load()?;
    contexts.get(Some(name))?;
    contexts.current = Some(name.to_owned());
    contexts.save()?;
    eprintln!("using {name}");
    Ok(())
}

/// One context as `crab context ls --json` lists it, its token left out.
#[derive(Serialize)]
struct Listed<'a> {
    name: &'a str,
    host: &'a str,
    owner: &'a Option<Owner>,
    signed_in: bool,
    current: bool,
}

pub fn ls(json: bool) -> Result<()> {
    let contexts = Contexts::load()?;
    let (all, current) = contexts.all()?;
    if json {
        let listed: Vec<Listed> = all
            .iter()
            .map(|(name, at)| Listed {
                name,
                host: &at.host,
                owner: &at.owner,
                signed_in: at.token.is_some(),
                current: name == current,
            })
            .collect();
        return terminal::json(&listed);
    }
    for (name, at) in &all {
        let mark = if name == current { "*" } else { " " };
        match &at.owner {
            Some(Owner::Org(org)) => println!("{mark} {name}  {}  org {org}", at.host),
            Some(Owner::User(user)) => {
                println!("{mark} {name}  {}  user {user}", at.host)
            }
            None => println!("{mark} {name}  {}", at.host),
        }
    }
    Ok(())
}

/// Name context `old` `new`.
pub fn rename(old: &str, new: &str) -> Result<()> {
    let mut contexts = Contexts::load()?;
    contexts.rename(old, new)?;
    contexts.save()?;
    eprintln!("renamed {old} to {new}");
    Ok(())
}

pub fn rm(name: &str) -> Result<()> {
    let mut contexts = Contexts::load()?;
    contexts.remove(name)?;
    contexts.save()?;
    eprintln!("removed {name}");
    Ok(())
}
