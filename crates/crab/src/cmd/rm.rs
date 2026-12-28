//! `crab rm` — take services out of service.

use crate::{cmd::request, project, runtime, terminal};
use anyhow::{Result, bail};
use crabtalk_sdk::client::Client;
use std::io::{self, IsTerminal};

/// Delete the services `names` permanently, or with none, the services the
/// current directory selects, once confirmed; `yes` confirms only named ones.
/// On Cloud a CLI session's
/// removal waits for an owner to approve it in the browser.
pub fn run(client: &Client, names: &[String], yes: bool) -> Result<()> {
    let named = !names.is_empty();
    let names = project::selected(client, names)?;
    if !named && !io::stdin().is_terminal() {
        bail!(
            "without a terminal, name what to delete: `crab rm {} --yes`",
            names.join(" ")
        );
    }
    terminal::confirm(
        yes && named,
        &format!(
            "delete {} permanently, with no undo; a new service under the same name starts empty",
            names.join(", ")
        ),
    )?;
    for name in &names {
        request::approved(client, runtime::wait(client.undeploy(name)))?;
        eprintln!("removed {name}");
    }
    Ok(())
}
