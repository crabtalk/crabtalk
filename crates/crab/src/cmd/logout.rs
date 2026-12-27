//! `crab auth logout` — forget the credential a context holds.

use crate::context::Contexts;
use anyhow::{Result, bail};

/// Drop the token of context `name`, or of the one in use.
pub fn run(name: Option<&str>) -> Result<()> {
    let mut contexts = Contexts::load()?;
    let Some(name) = name.or(contexts.current.as_deref()).map(str::to_owned) else {
        bail!("no context in use; name one with `--context`");
    };
    let Some(context) = contexts.contexts.get_mut(&name) else {
        bail!("{name:?} holds no credential");
    };
    context.token = None;
    contexts.save()?;
    eprintln!("signed out of {name}");
    Ok(())
}
