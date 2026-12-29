use berm_lang::{Result, tool};

/// Open the inbox
#[tool(cron, ui = "inbox")]
fn inbox() -> Result<()> {
    Ok(())
}

fn main() {}
