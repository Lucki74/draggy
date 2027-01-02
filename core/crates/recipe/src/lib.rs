//! A recipe is one `.draggy-recipe` file that bundles a prompt template, the skills it wants, MCP servers and a
//! permission mode, so people can share a setup. It never holds a key: every field is checked when it is read, any
//! field the format does not know is refused, and a value that looks like a credential is refused too.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

mod secret;

pub use secret::looks_secret;

/// The file extension, without the dot.
pub const EXTENSION: &str = "draggy-recipe";
/// The format this build reads and writes.
pub const VERSION: u32 = 1;
/// The largest recipe file read, in bytes.
pub const MAX_BYTES: usize = 64 * 1024;

const MAX_PROMPT: usize = 16_000;
const MAX_TEXT: usize = 2_000;
const MAX_PARAMETERS: usize = 16;
const MAX_SKILLS: usize = 32;
const MAX_SERVERS: usize = 16;
const MAX_ARGS: usize = 32;
const MAX_ENV: usize = 16;

/// The modes a recipe may ask for. A file from someone else never edits or runs commands unasked, so the ones that do
/// are left out, and Accept edits, which an older recipe may name, reads as Ask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Plan,
    #[default]
    #[serde(alias = "acceptEdits")]
    Ask,
}

/// How strong a model the recipe wants, as the subagent tiers name it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tier {
    Weak,
    #[default]
    Medium,
    Strong,
}

/// A value the prompt template asks for, written `{{name}}` in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Parameter {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// An MCP server as a recipe carries it: how to start or reach it, and only the names of the variables it needs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Server {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// An npm package, started the way the app starts catalogue servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Names of the environment variables the user fills in after import. Never their values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Recipe {
    pub draggy_recipe: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<Parameter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mcp_servers: BTreeMap<String, Server>,
    #[serde(default)]
    pub permission_mode: Mode,
    #[serde(default)]
    pub model_tier: Tier,
}

/// Reads a recipe file and checks it. The error says which field is wrong.
pub fn parse(text: &str) -> Result<Recipe, String> {
    if text.len() > MAX_BYTES {
        return Err(format!("A recipe is at most {} KB.", MAX_BYTES / 1024));
    }
    let recipe: Recipe = serde_json::from_str(text)
        .map_err(|error| format!("This is not a recipe Draggy can read: {error}."))?;
    recipe.validate()?;
    Ok(recipe)
}

/// Checks a recipe given as JSON, as the app sends one to export.
pub fn from_value(value: Value) -> Result<Recipe, String> {
    let recipe: Recipe = serde_json::from_value(value)
        .map_err(|error| format!("This is not a recipe Draggy can write: {error}."))?;
    recipe.validate()?;
    Ok(recipe)
}

fn id_like(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/' | '@'))
}

fn plain(field: &str, text: &str, max: usize) -> Result<(), String> {
    if text.chars().count() > max {
        return Err(format!("{field} is longer than {max} characters."));
    }
    if looks_secret(text) {
        return Err(format!(
            "{field} looks like it holds a key or a password. Recipes never carry one."
        ));
    }
    Ok(())
}

impl Recipe {
    /// Every rule a recipe must keep. Run on read and before write.
    pub fn validate(&self) -> Result<(), String> {
        if self.draggy_recipe != VERSION {
            return Err(format!(
                "This recipe uses format {}, and this Draggy reads format {VERSION}.",
                self.draggy_recipe
            ));
        }
        if self.name.trim().is_empty() {
            return Err("A recipe needs a name.".to_owned());
        }
        plain("The name", &self.name, 120)?;
        plain("The description", &self.description, MAX_TEXT)?;
        if self.prompt.trim().is_empty() {
            return Err("A recipe needs a prompt.".to_owned());
        }
        plain("The prompt", &self.prompt, MAX_PROMPT)?;

        if self.parameters.len() > MAX_PARAMETERS {
            return Err(format!("A recipe has at most {MAX_PARAMETERS} parameters."));
        }
        let mut names = HashSet::new();
        for parameter in &self.parameters {
            let valid = !parameter.name.is_empty()
                && parameter.name.len() <= 40
                && parameter
                    .name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !valid {
                return Err(format!(
                    "The parameter name `{}` may use only letters, digits and underscores.",
                    parameter.name
                ));
            }
            if !names.insert(parameter.name.as_str()) {
                return Err(format!(
                    "The parameter `{}` is listed twice.",
                    parameter.name
                ));
            }
            plain("A parameter description", &parameter.description, MAX_TEXT)?;
            if let Some(default) = &parameter.default {
                plain("A parameter default", default, MAX_TEXT)?;
            }
        }
        for name in placeholders(&self.prompt) {
            if !names.contains(name.as_str()) {
                return Err(format!(
                    "The prompt uses {{{{{name}}}}}, which no parameter defines."
                ));
            }
        }

        if self.skills.len() > MAX_SKILLS {
            return Err(format!("A recipe names at most {MAX_SKILLS} skills."));
        }
        for skill in &self.skills {
            if !id_like(skill) {
                return Err(format!("`{skill}` is not a skill id."));
            }
        }

        if self.mcp_servers.len() > MAX_SERVERS {
            return Err(format!("A recipe adds at most {MAX_SERVERS} MCP servers."));
        }
        for (id, server) in &self.mcp_servers {
            if !id_like(id) {
                return Err(format!("`{id}` is not an MCP server id."));
            }
            server.validate(id)?;
        }
        Ok(())
    }

    /// The prompt with each `{{name}}` replaced by the value given, or the parameter's default.
    pub fn render(&self, values: &Map<String, Value>) -> Result<String, String> {
        let mut out = String::with_capacity(self.prompt.len());
        let mut rest = self.prompt.as_str();
        while let Some(start) = rest.find("{{") {
            let Some(end) = rest[start + 2..].find("}}") else {
                break;
            };
            let name = rest[start + 2..start + 2 + end].trim();
            if !is_name(name) {
                out.push_str(&rest[..start + 2]);
                rest = &rest[start + 2..];
                continue;
            }
            let given = values
                .get(name)
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty());
            let fallback = self
                .parameters
                .iter()
                .find(|parameter| parameter.name == name)
                .and_then(|parameter| parameter.default.as_deref());
            let Some(value) = given.or(fallback) else {
                return Err(format!("The recipe needs a value for {name}."));
            };
            out.push_str(&rest[..start]);
            out.push_str(value);
            rest = &rest[start + 2 + end + 2..];
        }
        out.push_str(rest);
        Ok(out)
    }

    /// The file's text, pretty printed.
    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }
}

fn is_name(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The parameter names the template uses, in order, once each.
pub fn placeholders(prompt: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = prompt;
    while let Some(start) = rest.find("{{") {
        let Some(end) = rest[start + 2..].find("}}") else {
            break;
        };
        let name = rest[start + 2..start + 2 + end].trim();
        if is_name(name) && !found.iter().any(|seen| seen == name) {
            found.push(name.to_owned());
        }
        rest = &rest[start + 2 + end + 2..];
    }
    found
}

impl Server {
    fn validate(&self, id: &str) -> Result<(), String> {
        let ways = [
            self.package.is_some(),
            self.command.is_some(),
            self.url.is_some(),
        ]
        .iter()
        .filter(|set| **set)
        .count();
        if ways != 1 {
            return Err(format!(
                "The MCP server `{id}` needs exactly one of package, command or url."
            ));
        }
        for text in [&self.name, &self.description, &self.package, &self.command]
            .into_iter()
            .flatten()
        {
            plain(&format!("The MCP server `{id}`"), text, MAX_TEXT)?;
        }
        if let Some(package) = &self.package
            && !id_like(package)
        {
            return Err(format!(
                "The MCP server `{id}` names a package Draggy cannot read."
            ));
        }
        if self.args.len() > MAX_ARGS {
            return Err(format!(
                "The MCP server `{id}` has more than {MAX_ARGS} arguments."
            ));
        }
        for arg in &self.args {
            plain(&format!("An argument of `{id}`"), arg, MAX_TEXT)?;
        }
        // A flag and its value sit in two arguments, so they are read together too.
        plain(
            &format!("The arguments of `{id}`"),
            &self.args.join(" "),
            usize::MAX,
        )?;
        if let Some(url) = &self.url {
            check_url(id, url)?;
        }
        if self.env.len() > MAX_ENV {
            return Err(format!(
                "The MCP server `{id}` lists more than {MAX_ENV} variables."
            ));
        }
        for name in &self.env {
            let valid = !name.is_empty()
                && name.len() <= 64
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !valid {
                return Err(format!(
                    "`{name}` is not a variable name. A recipe lists only the names of the variables, never their values."
                ));
            }
        }
        Ok(())
    }

    /// The public part of a server as the app keeps it: its variables' values, headers, the folder it runs in and
    /// every other field are dropped. Fails when an argument or the address looks like it holds a key.
    pub fn from_config(id: &str, config: &Value) -> Result<Self, String> {
        let text = |key: &str| {
            config
                .get(key)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        let mut env: Vec<String> = config
            .get("env")
            .and_then(Value::as_object)
            .map(|env| env.keys().cloned().collect())
            .unwrap_or_default();
        env.sort();
        let server = Self {
            name: text("name"),
            description: text("description"),
            package: if config
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(|c| !c.is_empty())
            {
                None
            } else {
                text("package")
            },
            command: text("command"),
            args: config
                .get("args")
                .and_then(Value::as_array)
                .map(|args| {
                    args.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            url: if text("command").is_some() || text("package").is_some() {
                None
            } else {
                text("url")
            },
            env,
        };
        server.validate(id)?;
        Ok(server)
    }
}

fn check_url(id: &str, text: &str) -> Result<(), String> {
    let url = url::Url::parse(text)
        .map_err(|_| format!("The MCP server `{id}` has an address Draggy cannot read."))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "The MCP server `{id}` must use an http or https address."
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!(
            "The address of `{id}` carries a user name or password. Recipes never carry one."
        ));
    }
    for (key, value) in url.query_pairs() {
        let key = key.to_ascii_lowercase();
        if [
            "key",
            "token",
            "secret",
            "password",
            "auth",
            "sig",
            "signature",
        ]
        .iter()
        .any(|word| key.contains(word))
            || looks_secret(&value)
        {
            return Err(format!(
                "The address of `{id}` carries a key in its query. Recipes never carry one."
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
