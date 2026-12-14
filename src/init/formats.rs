use super::Launch;
use anyhow::{ensure, Context, Result};
use jsonc_parser::cst::{CstInputValue, CstRootNode};
use jsonc_parser::{parse_to_serde_value, ParseOptions};
use serde_json::Value;
use toml_edit::{value, Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike};
use yaml_edit::{Document, Mapping, Sequence};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ConfigFormat {
    Standard,
    Stdio,
    Copilot,
    VsCode,
    Local,
    Zed,
    OpenClaw,
    Codex,
    Vibe,
    Hermes,
    Goose,
}

use ConfigFormat::*;

pub(super) struct ServerEntry {
    pub enabled: bool,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub data_dir: Option<String>,
}

impl ConfigFormat {
    fn keys(self) -> &'static [&'static str] {
        match self {
            VsCode => &["servers"],
            Local => &["mcp"],
            Zed => &["context_servers"],
            OpenClaw => &["mcp", "servers"],
            Standard | Stdio | Copilot => &["mcpServers"],
            Codex | Vibe | Hermes => &["mcp_servers"],
            Goose => &["extensions"],
        }
    }

    fn options(self) -> ParseOptions {
        let json5 = self == OpenClaw;
        ParseOptions {
            allow_missing_commas: false,
            allow_loose_object_property_names: json5,
            allow_single_quoted_strings: json5,
            allow_hexadecimal_numbers: json5,
            allow_unary_plus_numbers: json5,
            allow_bare_decimal_point_numbers: json5,
            allow_non_finite_numbers: json5,
            allow_extended_string_escapes: json5,
            ..Default::default()
        }
    }

    // A disabled entry is still removable and retains its user-defined tool policy.
    pub fn entry(self, raw: &str) -> Result<Option<bool>> {
        Ok(self.inspect(raw)?.map(|entry| entry.enabled))
    }

    pub(super) fn inspect(self, raw: &str) -> Result<Option<ServerEntry>> {
        if raw.trim().is_empty() {
            return Ok(None);
        }
        match self {
            Codex | Vibe => {
                let doc = raw.parse::<DocumentMut>()?;
                let servers = doc.get("mcp_servers");
                let entry = if self == Vibe {
                    servers
                        .and_then(Item::as_array_of_tables)
                        .and_then(|list| list.iter().find(|t| is_capy(t)))
                        .map(|t| t as &dyn TableLike)
                } else {
                    servers
                        .and_then(|s| s.get("capy"))
                        .and_then(Item::as_table_like)
                };
                Ok(entry.map(|e| ServerEntry {
                    enabled: e.get("enabled").is_none_or(|v| v.as_bool() == Some(true)),
                    command: e.get("command").and_then(Item::as_str).map(String::from),
                    args: e
                        .get("args")
                        .and_then(Item::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|a| a.as_str().map(String::from))
                        .collect(),
                    data_dir: e
                        .get("env")
                        .and_then(|v| v.get("CAPY_DATA_DIR"))
                        .and_then(Item::as_str)
                        .map(String::from),
                }))
            }
            Hermes | Goose => {
                let doc = raw.parse::<Document>()?;
                let program = if self == Goose { "cmd" } else { "command" };
                Ok(doc
                    .get_mapping(self.keys()[0])
                    .and_then(|s| s.get_mapping("capy"))
                    .map(|e| ServerEntry {
                        enabled: e
                            .get("enabled")
                            .is_none_or(|v| v.as_scalar().and_then(|s| s.as_bool()) == Some(true)),
                        command: e
                            .get(program)
                            .and_then(|v| Some(v.as_scalar()?.as_string())),
                        args: e
                            .get_sequence("args")
                            .map(|seq| {
                                seq.values()
                                    .filter_map(|v| Some(v.as_scalar()?.as_string()))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        data_dir: e
                            .get_mapping("env")
                            .and_then(|env| env.get("CAPY_DATA_DIR"))
                            .and_then(|v| Some(v.as_scalar()?.as_string())),
                    }))
            }
            _ => {
                let root: Value = parse_to_serde_value(raw, &self.options())?;
                let servers = self.keys().iter().try_fold(&root, |v, k| v.get(*k));
                Ok(servers.and_then(|s| s.get("capy")).map(|e| {
                    let array = e.get("command").and_then(Value::as_array);
                    let (cmd, args) = match array {
                        Some(items) => (items.first(), items.get(1..).unwrap_or_default()),
                        None => (
                            e.get("command"),
                            e.get("args")
                                .and_then(Value::as_array)
                                .map(Vec::as_slice)
                                .unwrap_or_default(),
                        ),
                    };
                    ServerEntry {
                        enabled: e.is_object()
                            && e.get("disabled").is_none_or(|v| v == false)
                            && e.get("enabled").is_none_or(|v| v == true),
                        command: cmd.and_then(Value::as_str).map(String::from),
                        args: args
                            .iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect(),
                        data_dir: e
                            .pointer("/env/CAPY_DATA_DIR")
                            .or_else(|| e.pointer("/environment/CAPY_DATA_DIR"))
                            .and_then(Value::as_str)
                            .map(String::from),
                    }
                }))
            }
        }
    }

    pub fn edit(self, raw: &str, launch: Option<&Launch>) -> Result<String> {
        match self {
            Codex | Vibe => self.edit_toml(raw, launch),
            Goose | Hermes => self.edit_yaml(raw, launch),
            _ => self.edit_json(raw, launch),
        }
    }

    fn edit_json(self, raw: &str, launch: Option<&Launch>) -> Result<String> {
        let doc = CstRootNode::parse(raw, &self.options())?;
        let mut servers = doc
            .object_value_or_create()
            .context("Expected a JSON object")?;
        for key in self.keys() {
            servers = servers
                .object_value_or_create(key)
                .with_context(|| format!("Expected an object at {key}"))?;
        }
        if let Some(launch) = launch {
            let entry = servers
                .object_value_or_create("capy")
                .context("Expected a capy object")?;
            ensure!(
                ["url", "serverUrl", "httpUrl"]
                    .iter()
                    .all(|k| entry.get(k).is_none()),
                "An existing remote server named capy must be removed first"
            );
            let set = |key: &str, val: CstInputValue| {
                if let Some(prop) = entry.get(key) {
                    prop.set_value(val);
                } else {
                    entry.append(key, val);
                }
            };
            if self == Local {
                set("type", "local".into());
                let mut cmd = vec![launch.command.clone()];
                cmd.extend_from_slice(&launch.args);
                set("command", cmd.into());
                if let Some(args) = entry.get("args") {
                    args.remove();
                }
            } else {
                match self {
                    Stdio | VsCode => set("type", "stdio".into()),
                    Copilot => {
                        set("type", "local".into());
                        if entry.get("tools").is_none() {
                            set("tools", vec!["*"].into());
                        }
                    }
                    OpenClaw => set("transport", "stdio".into()),
                    _ => {}
                }
                set("command", launch.command.clone().into());
                set("args", launch.args.clone().into());
            }
            if self == Local || entry.get("enabled").is_some() {
                set("enabled", true.into());
            }
            if entry.get("disabled").is_some() {
                set("disabled", false.into());
            }
        } else if let Some(prop) = servers.get("capy") {
            prop.remove();
        }
        let mut content = doc.to_string();
        if !content.ends_with('\n') {
            content.push('\n');
        }
        Ok(content)
    }

    fn edit_toml(self, raw: &str, launch: Option<&Launch>) -> Result<String> {
        let mut doc = raw.parse::<DocumentMut>()?;
        // Vibe may start with an empty inline list. Use array-of-tables for additions.
        if self == Vibe
            && doc
                .get("mcp_servers")
                .and_then(Item::as_array)
                .is_some_and(Array::is_empty)
        {
            doc.remove("mcp_servers");
        }
        let servers = doc.entry("mcp_servers");
        let entry: &mut dyn TableLike = if self == Vibe {
            let list = servers
                .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
                .as_array_of_tables_mut()
                .context("Expected [[mcp_servers]]")?;
            let index = list.iter().position(is_capy);
            match (index, launch) {
                (Some(i), None) => {
                    list.remove(i);
                    return Ok(doc.to_string());
                }
                (Some(i), _) => list.get_mut(i).unwrap(),
                _ => {
                    let mut t = Table::new();
                    t["name"] = value("capy");
                    list.push(t);
                    list.get_mut(list.len() - 1).unwrap()
                }
            }
        } else {
            let servers = servers.or_insert(Item::Table(Table::new()));
            let inline = servers.is_inline_table();
            let servers = servers
                .as_table_like_mut()
                .context("Expected [mcp_servers]")?;
            if launch.is_none() {
                servers.remove("capy");
                return Ok(doc.to_string());
            }
            servers
                .entry("capy")
                .or_insert_with(|| {
                    if inline {
                        value(InlineTable::new())
                    } else {
                        Item::Table(Table::new())
                    }
                })
                .as_table_like_mut()
                .context("Expected [mcp_servers.capy]")?
        };
        if let Some(launch) = launch {
            ensure!(
                !entry.contains_key("url"),
                "An existing remote server named capy must be removed first"
            );
            if self == Vibe {
                entry.insert("transport", value("stdio"));
            }
            if self == Codex || entry.contains_key("enabled") {
                entry.insert("enabled", value(true));
            }
            entry.insert("command", value(&launch.command));
            entry.insert("args", value(launch.args.iter().collect::<Array>()));
        }
        Ok(doc.to_string())
    }

    fn edit_yaml(self, raw: &str, launch: Option<&Launch>) -> Result<String> {
        let doc = if raw.trim().is_empty() {
            Document::new_mapping()
        } else {
            raw.parse::<Document>()?
        };
        let root = doc.as_mapping().context("Expected a YAML mapping")?;
        let key = self.keys()[0];
        let servers = yaml_mapping(&root, key)?;
        if let Some(launch) = launch {
            let entry = yaml_mapping(&servers, "capy")?;
            ensure!(
                entry.get("url").is_none(),
                "An existing remote server named capy must be removed first"
            );
            if self == Goose {
                entry.set("name", "capy");
                entry.set("type", "stdio");
                entry.set("cmd", launch.command.as_str());
            } else {
                entry.set("command", launch.command.as_str());
            }
            let args = Sequence::new();
            for arg in &launch.args {
                args.push(arg.as_str());
            }
            entry.set("args", args);
            if self == Goose || entry.get("enabled").is_some() {
                entry.set("enabled", true);
            }
        } else {
            servers.remove("capy");
            if servers.is_empty() {
                root.remove(key);
            }
        }
        Ok(doc.to_string())
    }
}

fn is_capy(t: &Table) -> bool {
    t.get("name").and_then(Item::as_str) == Some("capy")
}

fn yaml_mapping(parent: &Mapping, key: &str) -> Result<Mapping> {
    if parent.get(key).is_none() {
        parent.set(key, Mapping::new());
    }
    parent
        .get_mapping(key)
        .with_context(|| format!("Expected mapping at {key}"))
}
