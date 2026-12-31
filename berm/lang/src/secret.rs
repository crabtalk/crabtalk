use crate::{CallError, Schema, abi::wire, host, schema::Shape, sys};
use alloc::{string::String, vec::Vec};
use core::{
    fmt::{Debug, Formatter, Result as FmtResult},
    ops::Deref,
};
use serde::{Deserialize, Serialize};

/// A tool argument a person's secret is typed in. The host leaves its value out
/// of the input it keeps of a failed call.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl Deref for Secret {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl Debug for Secret {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.write_str("Secret(..)")
    }
}

impl Schema for Secret {
    const SHAPE: Shape = Shape::Secret;
}

/// Save `value` as a runtime secret this service holds, sent to `hosts` alone,
/// and answer its ID for `{secret:ID}`. Every call of this service may use it,
/// scheduled ones included. It is saved at once and stays when the call fails.
pub fn put(name: &str, value: &str, hosts: &[&str]) -> Result<String, CallError> {
    let fields: Vec<&[u8]> = [name, value]
        .iter()
        .chain(hosts)
        .map(|field| field.as_bytes())
        .collect();
    one(&host::call(sys::SECRET_PUT, &wire::request(&fields))?)?.ok_or_else(unreadable)
}

/// Delete a secret this service saved with [`put`]. `false` when it holds none
/// by that ID.
pub fn remove(id: &str) -> Result<bool, CallError> {
    let reply = host::call(sys::SECRET_REMOVE, &wire::request(&[id.as_bytes()]))?;
    Ok(one(&reply)?.is_some())
}

/// Owner of a resource granted to this deployment at `destination`, without its value.
pub fn owner(id: &str, destination: &str) -> Result<Option<String>, CallError> {
    resource(sys::SECRET_RESOURCE, id, destination)
}

/// Bind a granted runtime secret for scheduled calls by this deployment.
pub fn bind(id: &str, destination: &str) -> Result<bool, CallError> {
    Ok(resource(sys::SECRET_BIND, id, destination)?.is_some())
}

fn resource(
    syscall: fn(usize, usize) -> u64,
    id: &str,
    destination: &str,
) -> Result<Option<String>, CallError> {
    one(&host::call(
        syscall,
        &wire::request(&[id.as_bytes(), destination.as_bytes()]),
    )?)
}

/// The one field of `reply`, when it has one.
fn one(reply: &[u8]) -> Result<Option<String>, CallError> {
    match wire::fields(reply).map_err(|_| unreadable())?.as_slice() {
        [] => Ok(None),
        [field] => core::str::from_utf8(field)
            .map(|field| Some(String::from(field)))
            .map_err(|_| unreadable()),
        _ => Err(unreadable()),
    }
}

fn unreadable() -> CallError {
    CallError::Failed(String::from("host framed invalid secret metadata"))
}
