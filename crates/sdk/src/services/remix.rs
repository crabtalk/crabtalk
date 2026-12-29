//! A remix's folder file, `crab.remix.toml`, as `crab remix owner/name`
//! writes it from an image.

use crate::services::service::Image;
use berm_api::ToolSpec;
use bytesize::ByteSize;
use std::{collections::BTreeMap, fmt::Write as _};

/// The file a remix's folder holds its settings and tool text in.
pub const FILE: &str = "crab.remix.toml";

/// The README a remix's folder holds beside [`FILE`].
pub const README: &str = "README.md";

impl Image {
    /// [`FILE`] for a remix of this image named `name`: each var, the ones in
    /// `values` set and an empty one to fill, and the image's settings and
    /// tool text commented out, each to uncomment and change.
    pub fn remix_template(&self, name: &str, values: &BTreeMap<String, String>) -> String {
        let base = &self.manifest;
        let quote = |text: &str| toml::Value::String(text.to_owned()).to_string();
        let mut out = String::new();
        let _ = writeln!(out, "[remix]");
        let _ = writeln!(
            out,
            "base = {}",
            quote(&format!("{}/{}:{}", self.owner, self.name, base.version))
        );
        let _ = writeln!(out, "name = {}", quote(name));
        let _ = writeln!(out, "public = false");
        if !base.deps.vars.is_empty() {
            let _ = writeln!(out, "\n[vars]");
            for (var, declared) in &base.deps.vars {
                let required = declared.is_empty();
                if required {
                    let _ = writeln!(out, "# Required: see {README}");
                }
                match values.get(var) {
                    Some(value) => {
                        let _ = writeln!(out, "{var} = {}", quote(value));
                    }
                    None if required => {
                        let _ = writeln!(out, "{var} = \"\"");
                    }
                    None => {
                        let _ = writeln!(out, "# {var} = {}", quote(declared));
                    }
                }
            }
        }
        if base.keeps_database() {
            let _ = writeln!(out, "\n# [storage]");
            let _ = writeln!(
                out,
                "# size = {}",
                quote(&ByteSize::b(base.database_size).to_string())
            );
        }
        if !base.crons.is_empty() {
            let _ = writeln!(out, "\n# [schedules]");
            for (tool, cron) in &base.crons {
                let _ = writeln!(out, "# {tool} = {}", quote(cron));
            }
        }
        for tool in base.tools.iter().filter(|tool| !tool.hosted()) {
            commented_tool(&mut out, tool, &quote);
        }
        out
    }
}

fn commented_tool(out: &mut String, tool: &ToolSpec, quote: &dyn Fn(&str) -> String) {
    let _ = writeln!(out, "\n# [tools.{}]", tool.name);
    if let Some(title) = &tool.title {
        let _ = writeln!(out, "# title = {}", quote(title));
    }
    let _ = writeln!(out, "# description = {}", quote(&tool.description));
    if !tool.prompts.is_empty() {
        let prompts: Vec<String> = tool.prompts.iter().map(|prompt| quote(prompt)).collect();
        let _ = writeln!(out, "# prompts = [{}]", prompts.join(", "));
    }
}
