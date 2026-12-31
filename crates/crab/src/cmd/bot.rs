use crate::{
    cmd::login,
    context::{Contexts, Mailbox},
    runtime,
};
use anyhow::{Context as _, Result, bail};
use crabtalk_sdk::client::Client;

pub const CONTEXT: &str = "bot";

pub fn login(email: &str, host: &str, handle: Option<&str>) -> Result<()> {
    let host = host.trim_end_matches('/');
    let mailbox = Mailbox {
        host: host.to_owned(),
        email: email.trim().to_ascii_lowercase(),
    };
    let mut contexts = Contexts::load()?;
    if let Some(who) = login::signed_in(&contexts, CONTEXT, host)? {
        if contexts.bot.as_ref() == Some(&mailbox) {
            eprintln!("already signed in as {who}, as context {CONTEXT}; no new key is needed");
            return Ok(());
        }
        bail!(
            "{who} is the bot on this computer; work on the person's account with `crab auth login`, or give {who} another name with `crab context rename {CONTEXT} <name>`"
        );
    }
    runtime::wait(Client::new(host).email_code(&mailbox.email, handle))?;
    eprintln!(
        "emailed a code to {}; finish with `crab bot verify <code>` within 10 minutes",
        mailbox.email
    );
    contexts.bot = Some(mailbox);
    contexts.save()
}

pub fn verify(code: &str) -> Result<()> {
    let mut contexts = Contexts::load()?;
    let Mailbox { host, email } = contexts
        .bot
        .clone()
        .context("no code was asked for; run `crab bot login <email>` first")?;
    let signed = runtime::wait(Client::new(&host).redeem_code(&email, code, &login::computer()))?;
    login::keep(&mut contexts, CONTEXT, &host, signed)?;
    if contexts.current.is_none() {
        contexts.current = Some(CONTEXT.to_owned());
    }
    contexts.save()?;
    eprintln!("add `--context {CONTEXT}` to every command that works on this account");
    Ok(())
}

pub fn link(context: Option<&str>) -> Result<()> {
    let contexts = Contexts::load()?;
    let name = context.unwrap_or(CONTEXT);
    if context.is_none() && !contexts.contexts.contains_key(name) {
        bail!("no bot is signed in on this computer; run `crab bot login <email>`");
    }
    let link = runtime::wait(Client::from(contexts.get(Some(name))?).browser_link())?;
    println!("{}", link.url);
    eprintln!("opens this account in a browser, once, within 10 minutes");
    Ok(())
}
