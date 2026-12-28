//! Whether a service's next manifest keeps working for the callers of this one.
//!
//! Arguments are read by the new service from callers built against the old
//! one; results and events are read by those callers from the new service.
//! Fields a reader does not know are ignored.

use crate::{EventSpec, Manifest, ToolSpec, schema};
use serde_json::Value;

/// One way the next manifest breaks a caller of this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Break {
    pub surface: Surface,
    pub reason: String,
}

/// What a [`Break`] is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Surface {
    Tool(String),
    Event(String),
}

impl std::fmt::Display for Break {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.surface {
            Surface::Tool(name) => write!(f, "tool {name}: {}", self.reason),
            Surface::Event(name) => write!(f, "event {name}: {}", self.reason),
        }
    }
}

impl Manifest {
    pub fn upgrade_requires_review(&self, next: &Self) -> bool {
        self.public != next.public
            || self.deps != next.deps
            || self.crons != next.crons
            || !self.breaks(next).is_empty()
            || next.tools.iter().any(|tool| {
                self.tools
                    .iter()
                    .find(|old| old.name == tool.name)
                    .map_or_else(
                        || tool.public || tool.webhook.is_some() || tool.cron || tool.socket,
                        |old| {
                            (
                                old.access(),
                                old.webhook,
                                old.cron,
                                old.socket,
                                &old.events,
                                old.price,
                            ) != (
                                tool.access(),
                                tool.webhook,
                                tool.cron,
                                tool.socket,
                                &tool.events,
                                tool.price,
                            )
                        },
                    )
            })
    }

    /// Every way `next` breaks a caller of this manifest: its public tools,
    /// its webhook tools, and its events. Empty when it is compatible.
    pub fn breaks(&self, next: &Manifest) -> Vec<Break> {
        let mut breaks = Vec::new();
        for old in self.tools.iter().filter(|tool| tool.public) {
            let surface = Surface::Tool(old.name.clone());
            let mut found = Vec::new();
            match next.tools.iter().find(|tool| tool.name == old.name) {
                None => found.push("removed".to_owned()),
                Some(new) => tool(old, new, &mut found),
            }
            breaks.extend(found.into_iter().map(|reason| Break {
                surface: surface.clone(),
                reason,
            }));
        }
        for old in self.tools.iter().filter(|tool| tool.webhook.is_some()) {
            if !next
                .tools
                .iter()
                .any(|tool| tool.webhook == old.webhook && tool.name == old.name)
            {
                breaks.push(Break {
                    surface: Surface::Tool(old.name.clone()),
                    reason: if next
                        .tools
                        .iter()
                        .any(|tool| tool.name == old.name && tool.webhook.is_some())
                    {
                        "webhook signature scheme changed"
                    } else {
                        "no longer takes webhooks"
                    }
                    .to_owned(),
                });
            }
        }
        for old in &self.events {
            let surface = Surface::Event(old.name.clone());
            let mut found = Vec::new();
            match next.events.iter().find(|event| event.name == old.name) {
                None => found.push("removed".to_owned()),
                Some(new) => event(old, new, &mut found),
            }
            breaks.extend(found.into_iter().map(|reason| Break {
                surface: surface.clone(),
                reason,
            }));
        }
        breaks
    }
}

fn tool(old: &ToolSpec, new: &ToolSpec, found: &mut Vec<String>) {
    if !new.public {
        found.push("no longer public".to_owned());
        return;
    }
    if new.access() < old.access() {
        found.push(if old.anonymous && !new.anonymous {
            "no longer takes anonymous calls".to_owned()
        } else {
            "takes fewer kinds of caller".to_owned()
        });
    }
    if old.query && !new.query {
        found.push("no longer a query".to_owned());
    }
    if old.socket != new.socket {
        found.push(
            if old.socket {
                "no longer takes WebSocket connections"
            } else {
                "takes WebSocket connections instead of calls"
            }
            .to_owned(),
        );
    }
    if old.events.is_some() && old.events != new.events {
        found.push("event source removed or renamed".to_owned());
    }
    accepts("arguments", &old.parameters, &new.parameters, found);
    match (&old.returns, &new.returns) {
        (Some(old), Some(new)) => writes("result", old, new, found),
        (Some(_), None) => found.push("result no longer declared".to_owned()),
        (None, _) => {}
    }
}

fn event(old: &EventSpec, new: &EventSpec, found: &mut Vec<String>) {
    writes("data", &old.fields, &new.fields, found);
}

/// Whether what `new` reads still takes everything callers wrote against `old`.
pub(crate) fn accepts(at: &str, old: &Value, new: &Value, found: &mut Vec<String>) {
    let old_inner = schema::nullable(old);
    let new_inner = schema::nullable(new);
    if old_inner.is_some() && new_inner.is_none() {
        found.push(format!("{at} no longer takes null"));
    }
    let old = old_inner.unwrap_or(old);
    let new = new_inner.unwrap_or(new);
    if payload_variants(at, old, new, found, false) {
        return;
    }
    if !same_type(at, old, new, found) {
        return;
    }
    if old.get("minimum").is_none() && new.get("minimum").is_some() {
        found.push(format!("{at} no longer takes a negative integer"));
    }
    match (schema::values(old), schema::values(new)) {
        (None, Some(_)) => found.push(format!("{at} takes only some strings")),
        (Some(old), Some(new)) => {
            for value in old.iter().filter(|value| !new.contains(value)) {
                found.push(format!("{at} no longer takes {value:?}"));
            }
        }
        _ => {}
    }
    let old_required = required(old);
    for name in required(new) {
        if !old_required.contains(&name) {
            found.push(format!("{at}.{name} is newly required"));
        }
    }
    each_shared(at, old, new, found, accepts);
}

/// Whether what `new` writes is still read by callers built against `old`.
pub(crate) fn writes(at: &str, old: &Value, new: &Value, found: &mut Vec<String>) {
    let old_inner = schema::nullable(old);
    let new_inner = schema::nullable(new);
    if old_inner.is_none() && new_inner.is_some() {
        found.push(format!("{at} may now be null"));
    }
    let old = old_inner.unwrap_or(old);
    let new = new_inner.unwrap_or(new);
    if payload_variants(at, old, new, found, true) {
        return;
    }
    if !same_type(at, old, new, found) {
        return;
    }
    if old.get("minimum").is_some() && new.get("minimum").is_none() {
        found.push(format!("{at} may now be a negative integer"));
    }
    match (schema::values(old), schema::values(new)) {
        (Some(_), None) => found.push(format!("{at} may now be any string")),
        (Some(old), Some(new)) => {
            for value in new.iter().filter(|value| !old.contains(value)) {
                found.push(format!("{at} may now be {value:?}"));
            }
        }
        _ => {}
    }
    let new_required = required(new);
    for name in required(old) {
        if !new_required.contains(&name) {
            found.push(format!("{at}.{name} is no longer always present"));
        }
    }
    each_shared(at, old, new, found, writes);
}

fn payload_variants(
    at: &str,
    old: &Value,
    new: &Value,
    found: &mut Vec<String>,
    output: bool,
) -> bool {
    if old.get("oneOf").is_none() && new.get("oneOf").is_none() {
        return false;
    }
    let (Some(old), Some(new)) = (schema::variants(old), schema::variants(new)) else {
        return false;
    };
    let branches = if output { &new } else { &old };
    for name in branches.keys() {
        let (Some(previous), Some(next)) = (old.get(name), new.get(name)) else {
            found.push(if output {
                format!("{at} may now be {name:?}")
            } else {
                format!("{at} no longer takes {name:?}")
            });
            continue;
        };
        match (previous, next) {
            (Some(previous), Some(next)) => {
                let compare = if output { writes } else { accepts };
                compare(&format!("{at}.{name}"), previous, next, found);
            }
            (None, None) => {}
            _ => found.push(format!("{at}.{name} changed its payload representation")),
        }
    }
    true
}

/// `false`, having said so, when the two do not have the same JSON type.
fn same_type(at: &str, old: &Value, new: &Value, found: &mut Vec<String>) -> bool {
    let (old_type, new_type) = (old.get("type"), new.get("type"));
    if old_type == new_type {
        return true;
    }
    let [old_type, new_type] =
        [old_type, new_type].map(|ty| ty.and_then(Value::as_str).unwrap_or("any"));
    found.push(format!("{at} changed from {old_type} to {new_type}"));
    false
}

/// Compare what the two have in common: properties by name, array items and
/// map values.
fn each_shared(
    at: &str,
    old: &Value,
    new: &Value,
    found: &mut Vec<String>,
    compare: fn(&str, &Value, &Value, &mut Vec<String>),
) {
    if let (Some(old), Some(new)) = (
        old.get("properties").and_then(Value::as_object),
        new.get("properties").and_then(Value::as_object),
    ) {
        for (name, old) in old {
            if let Some(new) = new.get(name) {
                compare(&format!("{at}.{name}"), old, new, found);
            }
        }
    }
    for key in ["items", "additionalProperties"] {
        if let (Some(old), Some(new)) = (old.get(key), new.get(key))
            && old.is_object()
            && new.is_object()
        {
            compare(&format!("{at}[]"), old, new, found);
        }
    }
}

fn required(schema: &Value) -> Vec<&str> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}
