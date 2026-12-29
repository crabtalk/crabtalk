//! The reference guest keeping a database: its `berm.set` writes land
//! in the database beside its own `words` table.
//!
//! `put` writes a word every way the database takes one, `count` reads the
//! table back, `hook` writes the word a webhook carries, `forget` removes a
//! key, and `relay` calls `put` and `count` on `inner`. It uses `berm-kit`,
//! whose table `note` writes to.

#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

use alloc::{format, string::String, vec::Vec};
use berm_lang::{Result, Schema, tool};

/// Put
///
/// Inserts `word` into `words`, writes it under `last` and emits it under
/// the topic `put`.
#[tool(access = "public")]
pub fn put(word: String) -> Result<()> {
    let params = berm_lang::json::to(&[&word])?;
    berm_lang::sql("INSERT INTO words (word) VALUES (?)", &params)?;
    berm_lang::set_raw("last", word.as_bytes())?;
    berm_lang::emit(&["put"], &word)?;
    Ok(())
}

/// Inserts the `word` a webhook carries into `words`
///
/// Inserts the `word` a webhook carries into `words`.
#[tool(webhook, access = "private")]
pub fn hook(word: String) -> Result<()> {
    let params = berm_lang::json::to(&[&word])?;
    berm_lang::sql("INSERT INTO words (word) VALUES (?)", &params)?;
    Ok(())
}

/// Answers how many rows `words` holds
///
/// Answers how many rows `words` holds.
#[tool(access = "public", query)]
pub fn count() -> Result<u64> {
    let answer = berm_lang::sql("SELECT COUNT(*) FROM words", "[]")?;
    let Counted { rows } = berm_lang::json::from(&answer)?;
    Ok(rows
        .first()
        .and_then(|row| row.first())
        .copied()
        .unwrap_or(0))
}

/// Note
///
/// Adds `text` to `berm-kit`'s table, and answers how many notes it holds.
#[tool(access = "public")]
pub fn note(text: String) -> Result<u64> {
    berm_kit::note(&text)
}

/// Relay
///
/// Writes `word` under `last`, calls `put` on `inner` with it, then `count`
/// on `inner`, and answers what `count` did.
#[tool(access = "public")]
pub fn relay(word: String) -> Result<u64> {
    berm_lang::set_raw("last", word.as_bytes())?;
    let args = format!(r#"{{"word":{}}}"#, berm_lang::json::to(&word)?);
    berm_lang::call("inner", "put", &args)?;
    let counted = berm_lang::call("inner", "count", "")?;
    Ok(berm_lang::json::from(&counted)?)
}

/// The rows of what `berm.sql` answers a count with.
#[derive(Schema)]
pub struct Counted {
    pub rows: Vec<Vec<u64>>,
}

#[derive(Schema)]
pub struct Forgot {
    pub before: bool,
    pub after: bool,
}

/// Forget
///
/// Removes `key`, answering whether it held a value before and after.
#[tool(access = "public")]
pub fn forget(key: String) -> Result<Forgot> {
    let before = berm_lang::get_raw(&key)?.is_some();
    berm_lang::delete(&key)?;
    let after = berm_lang::get_raw(&key)?.is_some();
    Ok(Forgot { before, after })
}
