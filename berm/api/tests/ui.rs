use berm_abi::{ABI_SECTION, ABI_VERSION, SERVICE_SECTION, UI_SECTION};
use berm_api::{
    Deps, Image, Manifest, ServiceRecord, ToolSpec, digest, host,
    project::Project,
    ui::{Bundle, Csp, MAX_FILE_BYTES, MAX_FILES, MAX_TOTAL_BYTES, Meta, check_name, typescript},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs};

/// A wasm module holding one custom section, `padding`, empty.
const EMPTY: &[u8] = b"\0asm\x01\0\0\0\0\x08\x07padding";

fn view(name: &str, html: &str) -> (String, Vec<u8>) {
    (name.to_owned(), html.as_bytes().to_vec())
}

#[test]
fn ui_bundle_packs_named_html_views_and_metadata() {
    let mut meta = BTreeMap::new();
    meta.insert(
        "inbox".to_owned(),
        Meta {
            title: Some("Feedback Inbox".into()),
            description: Some("Browse submitted feedback".into()),
            csp: Csp {
                connect_domains: vec!["https://api.example.com".into()],
                resource_domains: vec!["https://cdn.example.com".into()],
                ..Default::default()
            },
        },
    );
    let bundle = Bundle::new(
        [
            view("detail", "<!doctype html><p>detail</p>"),
            view("inbox", "<!doctype html><h1>inbox</h1>"),
        ],
        &meta,
    )
    .unwrap();

    assert_eq!(bundle.index.len(), 2);
    assert_eq!(bundle.index[0].name, "detail");
    assert_eq!(bundle.index[1].name, "inbox");
    assert_eq!(bundle.index[1].title.as_deref(), Some("Feedback Inbox"));
    assert_eq!(
        bundle.index[1].digest,
        digest::of(b"<!doctype html><h1>inbox</h1>")
    );
    assert_eq!(
        bundle.file("inbox"),
        Some(&b"<!doctype html><h1>inbox</h1>"[..])
    );
    assert_eq!(
        bundle.file("detail"),
        Some(&b"<!doctype html><p>detail</p>"[..])
    );
    assert_eq!(bundle.file("missing"), None);

    let header = bundle.index[1].csp.header();
    assert!(header.contains("connect-src https://api.example.com"));
    assert!(header.contains("script-src 'unsafe-inline' https://cdn.example.com"));
    assert!(header.contains("frame-src 'none'"));
}

#[test]
fn ui_bundle_reads_disk_directory_and_enforces_limits() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("inbox.html"), "<h1>ok</h1>").unwrap();
    fs::write(dir.path().join(".DS_Store"), "ignored").unwrap();
    fs::write(dir.path().join("crab.d.ts"), "// ignored").unwrap();
    fs::create_dir(dir.path().join("assets")).unwrap();
    fs::write(dir.path().join("assets/nested.html"), "<p>ignored</p>").unwrap();
    let bundle = Bundle::read(dir.path(), &BTreeMap::new()).unwrap();
    assert_eq!(bundle.index.len(), 1);
    assert_eq!(bundle.index[0].name, "inbox");
    assert_eq!(bundle.file("inbox"), Some(&b"<h1>ok</h1>"[..]));

    for bad in [
        "",
        "inbox.html",
        "Inbox",
        "views/inbox",
        "../inbox",
        ".hidden",
        "has space",
    ] {
        assert!(check_name(bad).is_err(), "{bad}");
    }

    let oversized = vec![b'a'; (MAX_FILE_BYTES + 1) as usize];
    assert!(Bundle::new([("big".into(), oversized)], &BTreeMap::new()).is_err());

    let five_two_mib: Vec<_> = (0..5)
        .map(|i| (format!("p{i}"), vec![b'a'; MAX_FILE_BYTES as usize]))
        .collect();
    const { assert!(5 * MAX_FILE_BYTES > MAX_TOTAL_BYTES) };
    assert!(Bundle::new(five_two_mib, &BTreeMap::new()).is_err());

    let too_many: Vec<_> = (0..=MAX_FILES)
        .map(|i| view(&format!("p{i}"), "<p>ok</p>"))
        .collect();
    assert!(Bundle::new(too_many, &BTreeMap::new()).is_err());

    let mut bad_meta = BTreeMap::new();
    bad_meta.insert("missing".into(), Meta::default());
    assert!(Bundle::new([view("inbox", "<p>ok</p>")], &bad_meta).is_err());

    for bad_domain in [
        "",
        "https://evil.com; script-src *",
        "javascript:alert(1)",
        "https://user:pass@example.com",
        "https://example.com?q=1",
    ] {
        let csp = Csp {
            connect_domains: vec![bad_domain.into()],
            ..Default::default()
        };
        assert!(csp.check().is_err(), "{bad_domain}");
    }
}

#[test]
fn project_reads_the_ui_table_and_defaults_its_directories() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("crab.toml");
    fs::write(&path, "[image]\nname = \"acme/feedback\"\n").unwrap();
    let project = Project::read(&path).unwrap();
    assert_eq!(project.ui.dir(dir.path()), dir.path().join("ui"));
    assert_eq!(project.ui.dist(dir.path()), dir.path().join("ui/dist"));
    assert_eq!(project.ui.build, None);

    let toml = r#"
[image]
name = "acme/feedback"

[ui]
dir = "web"
dist = "."
build = "npm run build"
watch = "npm run watch"

[ui.pages.inbox]
title = "Inbox"
csp = { connect_domains = ["https://api.example.com"], resource_domains = ["*.cdn.example.com"] }
"#;
    fs::write(&path, toml).unwrap();
    let project = Project::read(&path).unwrap();
    assert_eq!(project.ui.dir(dir.path()), dir.path().join("web"));
    assert_eq!(project.ui.dist(dir.path()), dir.path().join("web/."));
    assert_eq!(project.ui.build.as_deref(), Some("npm run build"));
    assert_eq!(project.ui.watch.as_deref(), Some("npm run watch"));
    let meta = &project.ui.pages["inbox"];
    assert_eq!(meta.title.as_deref(), Some("Inbox"));
    assert_eq!(meta.csp.connect_domains, vec!["https://api.example.com"]);
    assert_eq!(meta.csp.resource_domains, vec!["*.cdn.example.com"]);

    for refused in [
        "[ui.inbox]\ntitle = \"Inbox\"\n",
        "[ui.pages.inbox]\ntools = [\"list\"]\n",
        "[ui.pages.Inbox]\n",
        "[image]\nname = \"acme/feedback\"\nui = \"web\"\n",
    ] {
        fs::write(&path, refused).unwrap();
        assert!(Project::read(&path).is_err(), "{refused}");
    }
}

/// An image of the service `demo` with `tools` in its ABI section and
/// `pages` packed.
fn image(tools: &[Value], pages: &[(&str, &str)]) -> Vec<u8> {
    let abi: String = tools
        .iter()
        .map(|tool| json!({"tool": tool, "abi_version": ABI_VERSION, "crate": "demo"}).to_string())
        .collect();
    let bundle = Bundle::new(
        pages.iter().map(|(name, html)| view(name, html)),
        &BTreeMap::new(),
    )
    .unwrap();
    let record = ServiceRecord {
        remix: false,
        public: false,
        lang: String::new(),
        name: "demo".to_owned(),
        version: "0.1.0".to_owned(),
        description: String::new(),
        homepage: String::new(),
        repository: String::new(),
        readme: String::new(),
        logo: None,
        skills: Vec::new(),
        ui: bundle.index,
        buffer: 1024,
        deps: Deps::default(),
        credential_hosts: BTreeMap::new(),
        database: None,
        caller_storage: None,
        database_size: host::DATABASE_SIZE,
        crons: BTreeMap::new(),
    };
    let image = Image(EMPTY)
        .with_section(ABI_SECTION, abi.as_bytes())
        .unwrap();
    let image = Image(&image)
        .with_section(SERVICE_SECTION, &serde_json::to_vec(&record).unwrap())
        .unwrap();
    match bundle.content.is_empty() {
        true => image,
        false => Image(&image)
            .with_section(UI_SECTION, &bundle.content)
            .unwrap(),
    }
}

fn tool(name: &str, access: &str, ui: Option<&str>) -> Value {
    let mut tool = json!({"name": name, "description": "d", "parameters": {"type": "object"}, "access": access});
    if let Some(ui) = ui {
        tool["ui"] = json!(ui);
    }
    tool
}

#[test]
fn a_deploy_refuses_pages_and_tools_that_do_not_name_each_other() {
    let inbox = [("inbox", "<p>inbox</p>")];
    let manifest = Manifest::try_from(
        image(
            &[
                tool("list", "public", Some("inbox")),
                tool("search", "anonymous", Some("inbox")),
                tool("refresh", "public", None),
            ],
            &inbox,
        )
        .as_slice(),
    )
    .unwrap();
    let named: Vec<_> = manifest
        .tools
        .iter()
        .map(|tool| (tool.name.as_str(), tool.ui.as_deref()))
        .collect();
    assert_eq!(
        named,
        [
            ("list", Some("inbox")),
            ("refresh", None),
            ("search", Some("inbox"))
        ]
    );

    for (tools, pages) in [
        // A tool naming a page the image does not carry.
        (vec![tool("list", "public", Some("inbox"))], &[][..]),
        // A page no tool names.
        (vec![tool("list", "public", None)], &inbox[..]),
        // A page name no file can carry.
        (vec![tool("list", "public", Some("In box"))], &inbox[..]),
    ] {
        assert!(
            Manifest::try_from(image(&tools, pages).as_slice()).is_err(),
            "{tools:?}"
        );
    }
}

#[test]
fn an_entrypoint_is_a_query_naming_a_page_that_needs_no_argument() {
    let spec = |extra: Value| -> ToolSpec {
        let mut tool = json!({"name": "inbox", "description": "d", "public": true, "query": true, "ui": "inbox", "parameters": {"type": "object", "properties": {"limit": {"type": "integer"}}}});
        tool.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(tool).unwrap()
    };
    assert!(spec(json!({})).entrypoint());
    assert!(spec(json!({"parameters": {"type": "object", "required": []}})).entrypoint());
    for not in [
        json!({"ui": null}),
        json!({"query": false}),
        json!({"parameters": {"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"]}}),
    ] {
        assert!(!spec(not.clone()).entrypoint(), "{not}");
    }
}

#[test]
fn crab_d_ts_declares_each_callable_tool_and_every_titled_schema() {
    let message = json!({
        "type": "object",
        "title": "Message",
        "description": "One message.",
        "properties": {
            "id": {"type": "string"},
            "tags": {"type": "array", "items": {"type": "string"}},
            "folder": {"type": "string", "title": "Folder", "enum": ["inbox", "archive"]},
            "reply": {"anyOf": [{"type": "integer", "minimum": 0}, {"type": "null"}]},
            "headers": {"type": "object", "additionalProperties": {"type": "string"}},
            "body": {
                "title": "Body",
                "oneOf": [
                    {"type": "string", "enum": ["empty"]},
                    {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"], "additionalProperties": false},
                ],
            },
            "read": {"type": "boolean", "description": "Opened by its owner."},
            "x-score": {"type": "number"},
        },
        "required": ["id", "tags", "folder", "headers", "body", "read"],
    });
    let tools: Vec<ToolSpec> = serde_json::from_value(json!([
        {
            "name": "list_messages", "description": "d", "public": true, "query": true, "ui": "inbox",
            "parameters": {"type": "object", "properties": {"limit": {"type": "integer", "minimum": 0}, "folder": {"type": "string", "enum": ["inbox", "archive"]}}, "required": ["folder"]},
            "returns": {"type": "array", "items": message},
        },
        {"name": "archive", "description": "d", "public": true, "parameters": {"type": "object"}},
        {"name": "lookup", "description": "d", "public": true, "parameters": {"type": "object"}, "returns": {"anyOf": [{"type": "string"}, {"type": "integer"}]}},
        {"name": "sweep", "description": "d", "cron": true, "parameters": {"type": "object"}, "returns": {"type": "object", "title": "Hidden", "properties": {}}},
        {"name": "events", "description": "d", "public": true, "socket": true, "parameters": {"type": "object"}},
    ]))
    .unwrap();
    assert_eq!(
        typescript::declarations(&tools),
        r#"// Generated by crab build from this service's tools. Do not edit.

export interface Tools {
  "list_messages": { arguments: { folder: "inbox" | "archive"; limit?: number | null }; result: Message[] };
  "archive": { arguments: Record<string, never>; result: null };
  "lookup": { arguments: Record<string, never>; result: string | number };
}

export type ToolName = keyof Tools;

export type Body = "empty" | { text: string };

export type Folder = "inbox" | "archive";

/** One message. */
export interface Message {
  body: Body;
  folder: Folder;
  headers: Record<string, string>;
  id: string;
  /** Opened by its owner. */
  read: boolean;
  reply?: number | null;
  tags: string[];
  "x-score"?: number;
}
"#
    );
}
