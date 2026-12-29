//! `crab inspect` — what a service claims to be.

use crate::{format, project, runtime, terminal};
use anyhow::{Context, Result};
use berm_api::{Manifest, Runtime, Service, Setting, ToolSpec, digest};
use crabtalk_sdk::{
    client::{Client, Error},
    format as display,
    services::service::{Estimate, Measured, Terms},
    system::meta::Metering,
};
use serde_json::Value;
use std::{fs, path::Path};

/// Print `name` as its caller sees it: the runtime and the values its vars
/// hold too when the host answers them, which Cloud does for the service's
/// owners alone, and what one run of each tool costs at most when `cloud`
/// answers with its rates.
pub fn run(client: &Client, cloud: &Client, name: &str, json: bool) -> Result<()> {
    let (service, runtime, terms) = runtime::wait(async {
        tokio::try_join!(
            client.inspect(name),
            async {
                match client.runtime(name).await {
                    Ok(runtime) => Ok(Some(runtime)),
                    Err(Error::Api { status: 403, .. }) => Ok(None),
                    Err(e) => Err(e),
                }
            },
            client.terms(name),
        )
    })?;
    let vars = match runtime {
        Some(_) => Some(runtime::wait(client.vars(name))?),
        None => None,
    };
    if json {
        return terminal::json(&serde_json::json!({
            "service": service,
            "runtime": runtime,
            "vars": vars,
            "terms": terms,
        }));
    }
    let metering = runtime::wait(cloud.rates()).ok();
    show(
        &service,
        runtime.as_ref(),
        vars.as_deref(),
        &terms,
        metering.as_ref(),
    );
    Ok(())
}

pub fn directory(dir: &Path, packages: &[String], json: bool) -> Result<()> {
    anyhow::ensure!(dir.is_dir(), "inspect expects a service directory");
    let dir = dir
        .canonicalize()
        .context("cannot resolve the service directory")?;
    let selection = project::Selection::read(&dir, packages, true)?;
    anyhow::ensure!(
        !selection.services.is_empty(),
        "no service in this directory"
    );
    let mut manifests = Vec::new();
    for source in selection.services {
        let image = project::build(&source.dir).context("service build failed")?;
        let bytes = fs::read(image).context("cannot read the built service image")?;
        let manifest = Manifest::try_from(bytes.as_slice()).context("invalid service image")?;
        if !json {
            let service = Service {
                name: manifest.name.clone(),
                version: manifest.version.clone(),
                description: manifest.description.clone(),
                homepage: manifest.homepage.clone(),
                repository: manifest.repository.clone(),
                readme: manifest.readme.clone(),
                logo: manifest.logo.clone(),
                skills: manifest.skills.clone(),
                ui: manifest.ui.clone(),
                digest: digest::prefixed(&digest::hex(&bytes)),
                tools: manifest.tools.clone(),
                vars: manifest.deps.vars.clone(),
            };
            show(&service, None, None, &Terms::default(), None);
        }
        manifests.push(manifest);
    }
    if json {
        if manifests.len() == 1 {
            terminal::json(&manifests[0])?;
        } else {
            terminal::json(&manifests)?;
        }
    }
    Ok(())
}

pub fn show(
    service: &Service,
    runtime: Option<&Runtime>,
    vars: Option<&[Setting]>,
    terms: &Terms,
    metering: Option<&Metering>,
) {
    println!("{}", service.name);
    if !service.description.is_empty() {
        println!("  {}", service.description);
    }
    if !service.version.is_empty() {
        println!("  version {}", service.version);
    }
    println!("  digest  {}", service.digest);
    for (label, value) in [
        ("homepage", &service.homepage),
        ("repository", &service.repository),
    ] {
        if !value.is_empty() {
            println!("  {label} {value}");
        }
    }
    if !service.readme.is_empty() {
        println!();
        for line in service.readme.lines() {
            println!("  {line}");
        }
    }
    for skill in &service.skills {
        println!("  skill {}: {}", skill.name, skill.description());
    }
    for view in &service.ui {
        let linked = service
            .tools
            .iter()
            .filter(|tool| tool.ui.as_ref() == Some(&view.name))
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        match &view.title {
            Some(title) if !linked.is_empty() => {
                println!("  ui      {}: {title} (tools: {linked})", view.name)
            }
            Some(title) => println!("  ui      {}: {title}", view.name),
            None if !linked.is_empty() => println!("  ui      {} (tools: {linked})", view.name),
            None => println!("  ui      {}", view.name),
        }
    }
    match vars {
        Some(vars) => {
            for var in vars {
                match &var.value {
                    Some(value) => {
                        println!(
                            "  var     {} = {value:?}  (declared {:?})",
                            var.name, var.declared
                        )
                    }
                    None => println!("  var     {} = {:?}", var.name, var.declared),
                }
            }
        }
        None => {
            for (name, value) in &service.vars {
                println!("  var     {name} = {value:?}");
            }
        }
    }
    let Some(runtime) = runtime else {
        tools(service.tools.iter(), terms, metering);
        return;
    };
    let answered = |missing: bool| match missing {
        true => "  (nothing answers to it here)",
        false => "",
    };
    println!("  berm-lang {}", runtime.lang);
    println!("  host calls {}", runtime.imports.join(", "));
    if !runtime.deps.http.fetch.is_empty() {
        println!("  http fetch -> {}", runtime.deps.http.fetch.join(", "));
    }
    if runtime.deps.secret_resources {
        println!("  runtime secrets -> explicit service grants");
    }
    for name in &runtime.deps.secrets {
        let missing = runtime.unresolved.secrets.contains(name);
        let note = match missing && runtime.deps.optional(name) {
            true => "  (optional, not set here)",
            false => answered(missing),
        };
        println!("  secret  {name}{note}");
    }

    tools(service.tools.iter().chain(&runtime.tools), terms, metering);
    for event in &runtime.events {
        println!();
        match event.deprecated {
            true => println!("  event {} (deprecated)", event.name),
            false => println!("  event {}", event.name),
        }
        println!("    {}", event.description);
        for field in properties(&event.fields) {
            println!("    {field}");
        }
    }
}

/// `tools` as a table of each one's access, title, catalog job, price, marks
/// and description, then each one's arguments, reply, and what one call of it
/// is held to and costs.
fn tools<'a>(
    tools: impl Iterator<Item = &'a ToolSpec>,
    terms: &Terms,
    metering: Option<&Metering>,
) {
    let tools: Vec<&ToolSpec> = tools.collect();
    let rows: Vec<[String; 7]> = tools
        .iter()
        .map(|tool| {
            let access = tool.access().to_string();
            let mut marks: Vec<String> = [
                (tool.query, "query"),
                (tool.cron, "cron"),
                (tool.socket, "socket"),
                (tool.deprecated, "deprecated"),
            ]
            .into_iter()
            .filter_map(|(set, mark)| set.then_some(mark.to_owned()))
            .collect();
            if let Some(scheme) = tool.webhook {
                marks.push(format!("webhook={scheme}"));
            }
            let price = terms
                .tools
                .get(&tool.name)
                .and_then(|terms| terms.price.map(u64::from))
                .or(tool.price)
                .unwrap_or(0);
            let price = Some(format!("{price} USD micros"));
            let dash = |value: Option<String>| value.unwrap_or_else(|| "-".to_owned());
            [
                tool.name.clone(),
                access,
                dash(tool.title.clone()),
                dash(tool.catalog.clone()),
                dash(price),
                dash((!marks.is_empty()).then(|| marks.join(", "))),
                tool.description
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
            ]
        })
        .collect();
    let head = [
        "TOOL",
        "ACCESS",
        "TITLE",
        "CATALOG",
        "PRICE",
        "MARKS",
        "DESCRIPTION",
    ]
    .map(str::to_owned);
    let mut widths = [0; 6];
    for row in std::iter::once(&head).chain(&rows) {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    println!();
    for row in std::iter::once(&head).chain(&rows) {
        let mut line = String::from(" ");
        for (width, cell) in widths.iter().zip(row) {
            line.push_str(&format!(" {cell:<width$} "));
        }
        println!("{line} {}", row[6]);
    }

    for tool in tools {
        println!();
        println!("  {}", tool.name);
        if let Some(held) = terms.tools.get(&tool.name) {
            let budget = held.held.budget;
            println!(
                "    at most {}µs of CPU, {} rows read, {} written and {} of memory a call",
                budget.cpu,
                budget.read,
                budget.written,
                display::bytes(budget.memory)
            );
            if let Some(metering) = metering {
                let most = metering.most(&budget, terms.deadline);
                println!(
                    "    at most {} to run, its calls to other services aside",
                    format::usd(most.parse().unwrap_or(0.0))
                );
            }
            if let Some(estimate) = &held.estimate {
                let cost = |m: &Measured| format::usd(m.cost_micros_decimal.parse().unwrap_or(0.0));
                let slow = if estimate.runs >= Estimate::P99 {
                    "at p99"
                } else {
                    "at the slowest"
                };
                println!(
                    "    {} to run typically, {} {slow}, over {} runs",
                    cost(&estimate.typical),
                    cost(&estimate.slow),
                    format::count(estimate.runs)
                );
            }
        }
        if let Some(window) = tool.idempotency_ms {
            println!("    idempotency {window}ms");
        }
        for prompt in &tool.prompts {
            println!("    prompt {prompt}");
        }
        if !terms.tools.contains_key(&tool.name) {
            let budget = tool
                .budget
                .unwrap_or_default()
                .over(berm_host::Config::default().budget);
            println!(
                "    at most {}µs of CPU, {} rows read, {} written and {} of memory a call",
                budget.cpu,
                budget.read,
                budget.written,
                display::bytes(budget.memory)
            );
        }
        for parameter in properties(&tool.parameters) {
            println!("    {parameter}");
        }
        if let Some(returns) = &tool.returns {
            println!("    returns {}", format::schema(returns));
            for field in properties(returns) {
                println!("      {field}");
            }
        }
    }
}

/// Render an object's JSON Schema as the field list it describes. A schema
/// printed raw is something an operator has to read past to see the two fields
/// it declares.
fn properties(schema: &Value) -> Vec<String> {
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };

    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let width = properties.keys().map(String::len).max().unwrap_or(0);
    properties
        .iter()
        .map(|(name, schema)| {
            let kind = format::schema(schema);
            let required = if required.contains(&name.as_str()) {
                " (required)"
            } else {
                ""
            };
            let description = schema
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default();
            format!("{name:<width$}  {kind:<8}{required:<11}  {description}")
        })
        .collect()
}

/// Write `name`'s IDL to `{dir}/{name}.json`, for `declare_service!`.
pub fn idl(client: &Client, name: &str, dir: &Path) -> Result<()> {
    let mut service = runtime::wait(client.inspect(name))?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(format!("{}.json", service.name));
    service.tools.retain(|tool| tool.public);
    let mut idl = serde_json::to_value(&service)?;
    if let Some(owner) = name
        .split_once('/')
        .map(|(owner, _)| owner)
        .or_else(|| client.owner.as_ref().map(|owner| owner.name()))
    {
        idl["owner"] = owner.into();
    }
    let json = serde_json::to_string_pretty(&idl)?;
    fs::write(&path, json + "\n").with_context(|| format!("writing {}", path.display()))?;
    println!("{}", path.display());
    Ok(())
}
