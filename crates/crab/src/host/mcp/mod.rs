//! Requests may carry the local node's unverified caller header.

use crate::host::Node;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts};
use base64::{Engine, engine::general_purpose::STANDARD};
use berm_api::{Output, Service, host::Caller};
use crabtalk_sdk::{
    account::auth::Status,
    mcp::{self, Action, Found, Inspection, Resource, Tool as FoundTool, skill},
};
use rmcp::{
    ErrorData as McpError, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResult, ContentBlock, CustomRequest, CustomResult,
        ErrorCode, ExtensionCapabilities, Implementation, ListResourceTemplatesResult,
        ListToolsResult, PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResult,
        ResourceContents, ResourceTemplate, ServerCapabilities, ServerInfo, Tool, ToolAnnotations,
    },
    service::{RequestContext, RoleServer},
};
use std::sync::{Arc, LazyLock};

/// The tools the local node's MCP server lists.
static TOOLS: LazyLock<Vec<Tool>> = LazyLock::new(|| {
    Action::ALL
        .map(|action| {
            Tool::new(
                action.name(),
                action.description(),
                Arc::new(action.schema()),
            )
            .with_title(action.title())
            .annotate(
                ToolAnnotations::new()
                    .read_only(action.read_only())
                    .destructive(!action.read_only())
                    .open_world(true),
            )
        })
        .into()
});

pub struct Mcp {
    node: Arc<Node>,
}

impl Mcp {
    pub fn new(node: Arc<Node>) -> Self {
        Self { node }
    }

    /// Whether `deployed` runs here and lists a tool `caller` may call.
    fn accessible(&self, deployed: &berm::Service, caller: Option<&Caller>) -> bool {
        !deployed.name.contains('/')
            && !self.node.host.stopped(&deployed.name)
            && deployed
                .manifest
                .tools
                .iter()
                .any(|tool| deployed.listed(tool) && tool.callable_by(Caller::standing(caller, "")))
    }

    fn definition(&self, name: &str, caller: Option<&Caller>) -> Option<Service> {
        if name.contains('/') || self.node.host.stopped(name) {
            return None;
        }
        let mut service = self.node.host.idl(name).ok()?;
        service
            .tools
            .retain(|tool| tool.callable_by(Caller::standing(caller, "")));
        (!service.tools.is_empty()).then_some(service)
    }

    fn search(&self, query: &str, caller: Option<&Caller>) -> Vec<Found> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let count = |text: &str| {
            let text = text.to_lowercase();
            words
                .iter()
                .filter(|word| text.contains(word.as_str()))
                .count()
        };
        let mut found: Vec<(usize, Found)> = self
            .node
            .list()
            .iter()
            .filter(|deployed| !self.node.host.stopped(&deployed.name))
            .filter_map(|deployed| {
                let manifest = &deployed.manifest;
                let tools: Vec<_> = manifest
                    .tools
                    .iter()
                    .filter(|tool| tool.callable_by(Caller::standing(caller, "")))
                    .collect();
                let score = 3 * count(&deployed.name)
                    + 2 * count(&manifest.description)
                    + tools
                        .iter()
                        .map(|tool| {
                            let title = tool.title.as_deref().unwrap_or_default();
                            count(&format!("{} {title} {}", tool.name, tool.description))
                        })
                        .sum::<usize>();
                (score > 0 && !tools.is_empty()).then(|| {
                    let found = Found {
                        service: deployed.name.to_string(),
                        description: manifest.description.clone(),
                        tools: tools
                            .into_iter()
                            .map(|tool| FoundTool {
                                name: tool.name.clone(),
                                title: tool.title.clone(),
                            })
                            .collect(),
                    };
                    (score, found)
                })
            })
            .collect();
        found
            .sort_by(|(a, one), (b, other)| b.cmp(a).then_with(|| one.service.cmp(&other.service)));
        found
            .into_iter()
            .take(mcp::FOUND)
            .map(|(_, found)| found)
            .collect()
    }
}

impl ServerHandler for Mcp {
    fn get_info(&self) -> ServerInfo {
        let mut capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .build();
        capabilities.extensions = Some(ExtensionCapabilities::from([(
            skill::EXTENSION.to_owned(),
            Default::default(),
        )]));

        // crab's own name; rmcp's build environment would report rmcp.
        ServerInfo::new(capabilities)
            .with_server_info(Implementation::new(
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(mcp::INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(TOOLS.clone()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let caller = context
            .extensions
            .get::<Parts>()
            .and_then(|parts| parts.extensions.get::<Caller>());
        let arguments = request.arguments.unwrap_or_default();
        let field = |key: &str| {
            arguments
                .get(key)
                .and_then(|value| value.as_str())
                .ok_or_else(|| McpError::invalid_params(format!("`{key}` is a string"), None))
        };
        let action = request
            .name
            .parse::<Action>()
            .map_err(|error| McpError::invalid_params(error, None))?;
        match action {
            Action::Status => {
                return Ok(CallToolResult::structured(
                    serde_json::to_value(Status::Local {
                        caller: caller.map(|caller| caller.id.clone()),
                    })
                    .map_err(|error| McpError::internal_error(error.to_string(), None))?,
                ));
            }
            Action::Services => {
                let names: Vec<_> = self
                    .node
                    .list()
                    .into_iter()
                    .filter(|deployed| self.accessible(deployed, caller))
                    .map(|deployed| deployed.name.clone())
                    .collect();
                return Ok(CallToolResult::success(vec![ContentBlock::text(
                    serde_json::to_string(&names)
                        .map_err(|error| McpError::internal_error(error.to_string(), None))?,
                )]));
            }
            Action::Search => {
                let found = serde_json::to_string(&self.search(field("query")?, caller))
                    .map_err(|error| McpError::internal_error(error.to_string(), None))?;
                return Ok(CallToolResult::success(vec![ContentBlock::text(found)]));
            }
            Action::Inspect => {
                let name = field("service")?;
                let Some(definition) = self.definition(name, caller) else {
                    return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                        "no accessible running service named {name:?}"
                    ))]));
                };
                let inspection = Inspection::new(name.to_owned(), definition, Default::default());
                let inspection = serde_json::to_string(&inspection)
                    .map_err(|error| McpError::internal_error(error.to_string(), None))?;
                return Ok(CallToolResult::success(vec![ContentBlock::text(
                    inspection,
                )]));
            }
            Action::Call | Action::Query => {}
        }
        let service = field("service")?;
        let tool = field("tool")?;
        if service.contains('/') {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                "the local node has no accounts: name a service it runs",
            )]));
        }
        let mut headers = HeaderMap::new();
        if action == Action::Query {
            let definition = self.definition(service, caller);
            let Some(spec) = definition
                .as_ref()
                .and_then(|definition| definition.tools.iter().find(|spec| spec.name == tool))
            else {
                return Ok(CallToolResult::error(vec![ContentBlock::text(
                    "no accessible tool with that name",
                )]));
            };
            if let Err(error) = action.check_tool(spec) {
                return Ok(CallToolResult::structured_error(
                    serde_json::json!({"error":error.to_string(), "status":400, "explain":mcp::QUERY_EXPLAIN}),
                ));
            }
            let digest = definition.as_ref().unwrap().digest.as_str();
            headers.insert(
                header::IF_MATCH,
                HeaderValue::from_str(&format!("\"{digest}\""))
                    .map_err(|error| McpError::internal_error(error.to_string(), None))?,
            );
        }
        // A service reads its arguments as the JSON its manifest advertised a
        // schema for, so the object goes across as it arrived.
        let args = match arguments.get("input") {
            Some(input) => serde_json::to_vec(input)
                .map_err(|error| McpError::invalid_params(error.to_string(), None))?,
            None => b"{}".to_vec(),
        };

        match self
            .node
            .host
            .outside(
                service,
                tool,
                action == Action::Query,
                args,
                caller.cloned(),
                headers,
            )
            .await
            .and_then(berm_host::Called::into_output)
        {
            Ok((_, Output::Done(result))) => {
                Ok(CallToolResult::success(vec![ContentBlock::text(result)]))
            }
            // The service ran and reported failure: a tool result.
            Ok((_, Output::Failed(failure))) => {
                Ok(CallToolResult::error(vec![ContentBlock::text(failure)]))
            }
            Err(error)
                if action == Action::Query
                    && matches!(
                        error.status,
                        StatusCode::PRECONDITION_FAILED | StatusCode::METHOD_NOT_ALLOWED
                    ) =>
            {
                Ok(CallToolResult::structured_error(
                    serde_json::json!({"error":"The service changed after inspection; inspect it again before using query or call", "status":412, "explain":mcp::CHANGED_EXPLAIN}),
                ))
            }
            Err(error) => Ok(CallToolResult::error(vec![ContentBlock::text(
                error.to_string(),
            )])),
        }
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, McpError> {
        Ok(ListResourceTemplatesResult::with_all_items(vec![
            ResourceTemplate::new(mcp::TEMPLATE, "service")
                .with_description(mcp::TEMPLATE_DESCRIPTION),
            ResourceTemplate::new(mcp::SKILL_TEMPLATE, "skill file")
                .with_description(mcp::SKILL_TEMPLATE_DESCRIPTION),
        ]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResult, McpError> {
        let caller = context
            .extensions
            .get::<Parts>()
            .and_then(|parts| parts.extensions.get::<Caller>());
        let missing = || McpError::resource_not_found(request.uri.clone(), None);
        if let Some((name, path)) = skill::parse(&request.uri) {
            let bytes = skill::own().file(name, path).ok_or_else(missing)?;
            return Ok(ReadResourceResult::new(vec![contents(
                path,
                bytes.to_vec(),
                &request.uri,
            )]));
        }
        match Resource::parse(&request.uri, 1).ok_or_else(missing)? {
            Resource::Readme(name) => {
                let service = self.definition(name, caller).ok_or_else(missing)?;
                Ok(ReadResourceResult::new(vec![
                    ResourceContents::text(service.readme, request.uri.clone())
                        .with_mime_type("text/markdown"),
                ]))
            }
            Resource::Skill {
                service,
                skill,
                path,
            } => {
                self.node
                    .host
                    .get(service)
                    .filter(|deployed| self.accessible(deployed, caller))
                    .ok_or_else(missing)?;
                let bytes = self
                    .node
                    .host
                    .skill_file(service, skill, path)
                    .map_err(|_| missing())?;
                Ok(ReadResourceResult::new(vec![contents(
                    path,
                    bytes,
                    &request.uri,
                )]))
            }
        }
    }

    async fn on_custom_request(
        &self,
        request: CustomRequest,
        _context: RequestContext<RoleServer>,
    ) -> Result<CustomResult, McpError> {
        let result = match request.method.as_str() {
            skill::LIST => serde_json::to_value(skill::listed()),
            skill::GET => {
                let get: skill::Get = serde_json::from_value(request.params.unwrap_or_default())
                    .map_err(|error| McpError::invalid_params(error.to_string(), None))?;
                let got = skill::got(&get.uri).ok_or_else(|| {
                    McpError::invalid_params(format!("no skill at {}", get.uri), None)
                })?;
                serde_json::to_value(got)
            }
            _ => {
                return Err(McpError::new(
                    ErrorCode::METHOD_NOT_FOUND,
                    request.method,
                    None,
                ));
            }
        };
        result
            .map(CustomResult)
            .map_err(|error| McpError::internal_error(error.to_string(), None))
    }
}

/// A skill file's contents: text when it is UTF-8, base64 otherwise.
fn contents(path: &str, bytes: Vec<u8>, uri: &str) -> ResourceContents {
    let mime = skill::mime(path, &bytes);
    match String::from_utf8(bytes) {
        Ok(text) => ResourceContents::text(text, uri),
        Err(error) => ResourceContents::blob(STANDARD.encode(error.into_bytes()), uri),
    }
    .with_mime_type(mime)
}
