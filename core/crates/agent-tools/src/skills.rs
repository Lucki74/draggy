//! `use_skill` from `app/src/tools/skills.ts`, over `draggy_agent::skills::use_skill`. Skills are read from disk by
//! `FsSkillSource`, or from any other `SkillSource` a host passes in.

use std::collections::BTreeMap;

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::skills::{LoadedSkill, SkillFile, SkillLookup, SkillSource, use_skill};
use draggy_tools::skills::{ReadOptions, Roots, Skills};
use serde_json::Value;

use crate::js;
use crate::registry::{TextLookup, ToolGroup};
use crate::spec::{ToolSpec, parse_specs};

/// The workspace id the app falls back to when a call has none.
const DEFAULT_WORKSPACE: &str = "default";

/// Skills on disk under fixed roots, with the user's switches. Only switched-on skills may be read.
pub struct FsSkillSource {
    skills: Skills,
    roots: Roots,
    overrides: BTreeMap<String, bool>,
}

impl FsSkillSource {
    pub fn new(roots: Roots, overrides: BTreeMap<String, bool>) -> Self {
        Self {
            skills: Skills::default(),
            roots,
            overrides,
        }
    }
}

impl SkillSource for FsSkillSource {
    fn lookup(&mut self, _workspace_id: &str, id: &str, file: Option<&str>) -> SkillLookup {
        let options = ReadOptions {
            overrides: self.overrides.clone(),
            enabled_only: true,
            file: file.map(str::to_owned),
        };
        match self.skills.read(&self.roots, id, &options) {
            Ok(read) => SkillLookup::Found {
                skill: LoadedSkill {
                    id: read.skill.skill.id,
                    name: read.skill.skill.name,
                    body: read.skill.body,
                    files: read.skill.files,
                },
                file: read.file.map(|found| SkillFile {
                    name: found.name,
                    content: found.content,
                }),
            },
            Err(error) => SkillLookup::Missing {
                error: Some(error.to_string()),
            },
        }
    }
}

pub struct SkillsGroup {
    specs: Vec<ToolSpec>,
    source: Box<dyn SkillSource>,
    workspace_id: String,
}

impl SkillsGroup {
    /// An empty `workspace_id` reads as the default workspace, as the app sends it.
    pub fn new(source: Box<dyn SkillSource>, workspace_id: impl Into<String>) -> Self {
        let workspace_id = workspace_id.into();
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/skills.json")),
            source,
            workspace_id: if workspace_id.is_empty() {
                DEFAULT_WORKSPACE.to_owned()
            } else {
                workspace_id
            },
        }
    }
}

impl ToolGroup for SkillsGroup {
    fn group(&self) -> &'static str {
        "skill"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        _name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        let id = js::string(args.get("id"));
        let file = args.get("file").and_then(Value::as_str);
        use_skill(
            ctx,
            self.source.as_mut(),
            &self.workspace_id,
            &id,
            file,
            &|key| text.text(key),
        )
    }
}
