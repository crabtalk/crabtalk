//! Shared MCP contracts for service discovery, inspection and calls.

use berm_api::{Service, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, str::FromStr};

pub mod skill;
pub mod ui;

pub const STATUS: &str = "status";
pub const SEARCH: &str = "search";
pub const INSPECT: &str = "inspect";
pub const CALL: &str = "call";
pub const QUERY: &str = "query";
pub const SERVICES: &str = "services";
pub const FOUND: usize = 10;
pub const QUERY_EXPLAIN: &str = "E0077";
pub const CHANGED_EXPLAIN: &str = "E0078";

/// The resource template naming a service's README.
pub const TEMPLATE: &str = "crab://{+service}";

/// The resource template naming a file of a service's skill.
pub const SKILL_TEMPLATE: &str = "crab://{+service}/skills/{skill}/{+path}";

/// The segment between a service and its skills in a `crab://` URI.
const SKILLS: &str = "skills";

const SCHEME: &str = "crab://";
pub const REQUEST_SCHEME: &str = "crab-request://";
pub const REQUEST_TEMPLATE: &str = "crab-request://{code}";

pub const INSTRUCTIONS: &str = "Use `status` to inspect your current credential and access. Use `services` for your account's and organizations' services, or `search` for public services. \
    Use `inspect` on a service address to read its README, input schemas and prices before calling. \
    Run a tool marked query with `query`; use `call` for other tools and respect client confirmations. \
    Both take service, tool and input. Paid Cloud calls require the key's service grant and budget. \
    Relay operations use this same path.";

pub const STATUS_DESCRIPTION: &str = "Read the current credential type, account and access. API keys report their permissions, expiry, priced-service grants and daily budget and spend. Requires no account-wide key permission. Local caller identities are unverified.";
pub const SEARCH_DESCRIPTION: &str = "Find public services and tools by text; local nodes search running services. Returns service addresses, descriptions and tool names and titles, without input schemas. Inspect a result before calling it.";
pub const SERVICES_DESCRIPTION: &str = "List the connected account's and organizations' services, or services on a local node. Inspect a service to read its tools, input schemas and prices.";
pub const INSPECT_DESCRIPTION: &str = "Read one service's README, tools, input schemas, prices in USD micros and skills. Supply an address returned by services or search, or an address the user supplied.";
pub const QUERY_DESCRIPTION: &str = "Run a service tool marked query. Refuses other tools and names call as the alternative. Supply service, tool and input from inspect; paid calls use the key's grants and budget.";
pub const CALL_DESCRIPTION: &str = "Run a service tool with possible side effects. Supply service, tool and input from inspect; respect the client's confirmation and the key's grants and budget.";
pub const TEMPLATE_DESCRIPTION: &str =
    "A service's README. Use inspect for tool schemas and prices.";
pub const SKILL_TEMPLATE_DESCRIPTION: &str =
    "A file of a service's skill. Use inspect for each skill's SKILL.md.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Status,
    Search,
    Services,
    Inspect,
    Query,
    Call,
}

impl Action {
    pub const ALL: [Self; 6] = [
        Self::Status,
        Self::Search,
        Self::Services,
        Self::Inspect,
        Self::Query,
        Self::Call,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Status => STATUS,
            Self::Search => SEARCH,
            Self::Services => SERVICES,
            Self::Inspect => INSPECT,
            Self::Query => QUERY,
            Self::Call => CALL,
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Status => "Check access",
            Self::Search => "Find public apps",
            Self::Services => "List your apps",
            Self::Inspect => "Read an app's tools",
            Self::Query => "Run a read-only tool",
            Self::Call => "Run a tool that can make changes",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Self::Status => STATUS_DESCRIPTION,
            Self::Search => SEARCH_DESCRIPTION,
            Self::Services => SERVICES_DESCRIPTION,
            Self::Inspect => INSPECT_DESCRIPTION,
            Self::Query => QUERY_DESCRIPTION,
            Self::Call => CALL_DESCRIPTION,
        }
    }
    pub fn read_only(self) -> bool {
        self != Self::Call
    }
    pub fn schema(self) -> Map<String, Value> {
        match self {
            Self::Search => search_schema(),
            Self::Status | Self::Services => object(json!({"type":"object", "properties":{}})),
            Self::Inspect => inspect_schema(),
            Self::Query | Self::Call => call_schema(),
        }
    }
    pub fn check_tool(self, tool: &ToolSpec) -> Result<(), String> {
        if self == Self::Query && !tool.query {
            Err(format!(
                "tool {:?} is not marked query; use call",
                tool.name
            ))
        } else {
            Ok(())
        }
    }
}
impl FromStr for Action {
    type Err = String;
    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|action| action.name() == name)
            .ok_or_else(|| format!("no tool named {name:?}"))
    }
}

/// `search`'s input schema.
pub fn search_schema() -> Map<String, Value> {
    object(json!({
        "type": "object",
        "properties": {
            "query": {
                "type": "string",
                "description": "Words describing what a tool does.",
            },
        },
        "required": ["query"],
    }))
}

pub fn inspect_schema() -> Map<String, Value> {
    object(json!({
        "type": "object",
        "properties": {
            "service": {
                "type": "string",
                "description": "The service address from services or search; local nodes use an unqualified name.",
            },
        },
        "required": ["service"],
    }))
}

/// `call`'s input schema.
pub fn call_schema() -> Map<String, Value> {
    object(json!({
        "type": "object",
        "properties": {
            "service": {
                "type": "string",
                "description": "The service address from services or search; local nodes use an unqualified name.",
            },
            "tool": {
                "type": "string",
                "description": "The tool, as the service's IDL names it.",
            },
            "input": {
                "type": "object",
                "description": "The tool's arguments, as its schema in the IDL lays out.",
            },
        },
        "required": ["service", "tool"],
    }))
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// What a `crab://` resource URI names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resource<'a> {
    /// A service's README: `crab://{service}`.
    Readme(&'a str),
    /// A file of a service's skill: `crab://{service}/skills/{skill}/{path}`.
    Skill {
        service: &'a str,
        skill: &'a str,
        path: &'a str,
    },
}

impl<'a> Resource<'a> {
    /// What `uri` names on a host whose service addresses are `segments`
    /// `/`-separated segments: 2 on Cloud (`owner/name`), 1 locally.
    pub fn parse(uri: &'a str, segments: usize) -> Option<Self> {
        let rest = uri.strip_prefix(SCHEME)?;
        let mut split = rest.match_indices('/').map(|(at, _)| at);
        let Some(end) = split.nth(segments - 1) else {
            return (rest.split('/').count() == segments && !rest.split('/').any(str::is_empty))
                .then_some(Self::Readme(rest));
        };
        let service = &rest[..end];
        if service.split('/').any(str::is_empty) {
            return None;
        }
        let (skill, path) = rest[end + 1..]
            .strip_prefix(SKILLS)?
            .strip_prefix('/')?
            .split_once('/')?;
        (!skill.is_empty() && !path.is_empty()).then_some(Self::Skill {
            service,
            skill,
            path,
        })
    }
}

/// The root of `service`'s skill `skill`: `crab://{service}/skills/{skill}`.
pub fn skill_root(service: &str, skill: &str) -> String {
    format!("{SCHEME}{service}/{SKILLS}/{skill}")
}

/// The service-request code a resource URI names.
pub fn request(uri: &str) -> Option<&str> {
    uri.strip_prefix(REQUEST_SCHEME).filter(|code| {
        !code.is_empty()
            && code
                .bytes()
                .all(|byte| byte.is_ascii_alphabetic() || byte == b'-')
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Inspection {
    pub service: String,
    /// Its IDL, its skills left to [`Inspection::skills`].
    pub definition: Service,
    /// USD micros per call, keyed by tool name; omitted entries are free.
    pub prices: BTreeMap<String, i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<InspectedSkill>,
}

impl Inspection {
    pub fn new(service: String, mut definition: Service, prices: BTreeMap<String, i64>) -> Self {
        let skills = std::mem::take(&mut definition.skills)
            .into_iter()
            .map(|skill| InspectedSkill {
                uri: format!(
                    "{}/{}",
                    skill_root(&service, &skill.name),
                    berm_api::skill::SKILL_FILE
                ),
                description: skill.description().to_owned(),
                name: skill.name,
            })
            .collect();
        Self {
            service,
            definition,
            prices,
            skills,
        }
    }
}

/// A skill an [`Inspection`] names.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectedSkill {
    pub name: String,
    pub description: String,
    /// Its `SKILL.md`, read with `resources/read`.
    pub uri: String,
}

/// A service `search` found.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Found {
    /// What `call` and the resource name it by.
    pub service: String,
    pub description: String,
    pub tools: Vec<Tool>,
}

/// A tool of a [`Found`] service.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    /// Its display name, MCP's tool `title`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}
