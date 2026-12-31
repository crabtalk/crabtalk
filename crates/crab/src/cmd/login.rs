//! Sign in to Cloud by browser approval and keep the credential as a context.

use crate::{
    context::{Context, Contexts, Pending},
    runtime,
};
use anyhow::{Context as _, Result, bail};
use crabtalk_sdk::{
    account::{
        auth::Status,
        request::{DeviceAuthorization, DeviceToken, device},
    },
    client::{Client, Error, Owner},
};
use std::time::{SystemTime, UNIX_EPOCH};

/// The Cloud `crab auth login` signs in to unless told another.
pub const CLOUD: &str = "https://api.crabtalk.ai";

pub const CONTEXT: &str = "cloud";

const DECLINED: &str = "the person declined the sign-in";

/// The longest name a key takes.
const KEY_NAME: usize = 100;

enum Answer {
    Signed(DeviceToken),
    Pending,
    Expired,
    Declined,
}

/// Sign in to `host` with a key named `key`, or after this computer, kept as
/// context [`CONTEXT`]. The first run prints the link a person approves; a later one
/// keeps the key.
pub fn run(host: &str, key: Option<&str>) -> Result<()> {
    let host = host.trim_end_matches('/');
    let mut contexts = Contexts::load()?;
    if let Some(who) = signed_in(&contexts, CONTEXT, host)? {
        contexts.current = Some(CONTEXT.to_owned());
        contexts.save()?;
        eprintln!("already signed in as {who}, as context {CONTEXT}; no new key is needed");
        return Ok(());
    }
    let client = Client::new(host);
    let kept = contexts
        .pending
        .get(CONTEXT)
        .filter(|kept| kept.host == host && key.is_none_or(|key| key == kept.key))
        .cloned();
    let mut key = key.map_or_else(computer, str::to_owned);
    if let Some(kept) = kept {
        match poll(&client, &kept.asked)? {
            Answer::Signed(signed) => return finished(&mut contexts, host, signed),
            Answer::Pending => {
                eprintln!("nobody has approved this sign-in yet");
                hand_over(&kept);
                return Ok(());
            }
            Answer::Expired => {
                eprintln!("the last link expired; here is a new one");
                key = kept.key;
            }
            Answer::Declined => {
                forget(&mut contexts)?;
                bail!(DECLINED);
            }
        }
    }
    let asked = runtime::wait(client.ask_login(&key))?;
    let pending = Pending {
        host: host.to_owned(),
        key,
        expires_at: now() + asked.expires_in,
        asked,
    };
    contexts.pending.insert(CONTEXT.to_owned(), pending.clone());
    contexts.save()?;
    hand_over(&pending);
    Ok(())
}

/// Keep the key of a sign-in a person has approved since [`run`] asked for it, and
/// fail while there is one nobody has.
pub fn finish() -> Result<()> {
    let mut contexts = Contexts::load()?;
    let Some(kept) = contexts.pending.get(CONTEXT).cloned() else {
        return Ok(());
    };
    match poll(&Client::new(&kept.host), &kept.asked)? {
        Answer::Signed(signed) => finished(&mut contexts, &kept.host, signed),
        Answer::Pending => bail!(
            "nobody has approved this sign-in yet: {}\n{}",
            kept.asked.verification_uri_complete,
            kept.invitation()
        ),
        Answer::Expired => {
            forget(&mut contexts)?;
            bail!("the sign-in link expired; run `crab auth login` for a new one")
        }
        Answer::Declined => {
            forget(&mut contexts)?;
            bail!(DECLINED)
        }
    }
}

fn finished(contexts: &mut Contexts, host: &str, signed: DeviceToken) -> Result<()> {
    keep(contexts, CONTEXT, host, signed)?;
    contexts.pending.remove(CONTEXT);
    contexts.current = Some(CONTEXT.to_owned());
    contexts.save()
}

fn forget(contexts: &mut Contexts) -> Result<()> {
    contexts.pending.remove(CONTEXT);
    contexts.save()
}

fn poll(client: &Client, asked: &DeviceAuthorization) -> Result<Answer> {
    match runtime::wait(client.login_token(&asked.device_code)) {
        Ok(signed) => Ok(Answer::Signed(signed)),
        Err(Error::Api { status: 429, .. }) => Ok(Answer::Pending),
        Err(Error::Api {
            code: Some(code), ..
        }) => match code.as_str() {
            device::AUTHORIZATION_PENDING | device::SLOW_DOWN => Ok(Answer::Pending),
            device::ACCESS_DENIED => Ok(Answer::Declined),
            device::EXPIRED_TOKEN => Ok(Answer::Expired),
            other => bail!("sign-in failed: {other}"),
        },
        Err(error) => Err(error.into()),
    }
}

impl Pending {
    fn invitation(&self) -> String {
        format!(
            "open the link, or enter {} at {}, within {} minutes",
            self.asked.user_code,
            self.asked.verification_uri,
            (self.expires_at - now() + 59) / 60
        )
    }
}

fn hand_over(pending: &Pending) {
    eprintln!("sign crab in: {}", pending.invitation());
    println!("{}", pending.asked.verification_uri_complete);
    eprintln!("once they approve, finish with `crab auth status`");
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

/// Whom context `name` still signs in to `host` as. One whose credential was
/// revoked or expired does not, and is replaced.
pub(super) fn signed_in(contexts: &Contexts, name: &str, host: &str) -> Result<Option<String>> {
    let Some(context) = contexts.contexts.get(name).cloned() else {
        return Ok(None);
    };
    let Some(owner) = context.owner.as_ref().filter(|_| context.host == host) else {
        bail!(
            "context {name:?} is for {}; give it another name with `crab context rename {name} <name>` to sign in to {host}",
            context.host
        );
    };
    let who = owner.name().to_owned();
    match runtime::wait(Client::from(context).auth_status()) {
        Ok(_) => Ok(Some(who)),
        Err(Error::Api { status: 401, .. }) => Ok(None),
        Err(error) => {
            Err(error).with_context(|| format!("cannot check the sign-in kept as {name:?}"))
        }
    }
}

/// This computer's name, without its domain.
pub(super) fn computer() -> String {
    let host = gethostname::gethostname();
    let host = host.to_string_lossy();
    let name = host.split('.').next().unwrap_or_default().trim();
    if name.is_empty() {
        return "computer".to_owned();
    }
    name.chars().take(KEY_NAME).collect()
}

/// Put `signed` in `contexts` as context `name` on `host`.
pub(super) fn keep(
    contexts: &mut Contexts,
    name: &str,
    host: &str,
    signed: DeviceToken,
) -> Result<()> {
    let DeviceToken { token, account } = signed;
    let (id, handle) = match account {
        Some(account) => (account.id, account.handle),
        None => {
            let me = runtime::wait(Client::new(host).token(&token).me())?;
            (me.user.id, me.user.handle)
        }
    };
    let who = handle.unwrap_or_else(|| id.clone());
    contexts.insert(
        name,
        Context {
            host: host.to_owned(),
            token: Some(token.clone()),
            account_id: Some(id),
            owner: Some(Owner::User(who.clone())),
        },
    )?;
    eprintln!("signed in as {who} on {host}, as context {name}");
    if let Ok(Status::ApiKey { key }) = runtime::wait(Client::new(host).token(&token).auth_status())
    {
        eprintln!("this computer's key is named {:?}", key.label);
    }
    Ok(())
}
