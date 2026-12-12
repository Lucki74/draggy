//! `update_plan` from `app/src/tools/plan.ts`: the whole checklist in one string on every call.

use draggy_agent::agent_loop::{PlanStatus, ToolContext, parse_plan, render_plan};
use draggy_agent::resume::SearchStep;
use serde_json::Value;

use crate::js;
use crate::registry::{TextLookup, ToolGroup};
use crate::spec::{ToolSpec, parse_specs};

pub struct PlanGroup {
    specs: Vec<ToolSpec>,
}

impl Default for PlanGroup {
    fn default() -> Self {
        Self::new()
    }
}

impl PlanGroup {
    pub fn new() -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/plan.json")),
        }
    }
}

impl ToolGroup for PlanGroup {
    fn group(&self) -> &'static str {
        "plan"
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
        let steps = js::string_or_empty(args.get("steps"));
        let items = parse_plan(&steps);
        if items.is_empty() {
            return "TOOL RESULT (update_plan): That plan was empty. Send one step per line."
                .to_owned();
        }

        // One step in the timeline, the first time only: after that the panel is where the plan lives.
        if !ctx.steps.iter().any(|step| step.kind == "plan") {
            let id = ctx.new_id();
            ctx.steps.push(SearchStep {
                id: Some(id),
                kind: "plan".to_owned(),
                content: Some(format!("{} **{}**", text.text("planned"), items.len())),
                is_complete: Some(true),
                ..SearchStep::default()
            });
        }

        let done = items
            .iter()
            .filter(|item| item.status == PlanStatus::Done)
            .count();
        let total = items.len();
        let rendered = render_plan(&items);
        ctx.plan = Some(items);
        format!(
            "TOOL RESULT (update_plan): Plan recorded, {done} of {total} done. The user can see it and may edit it.\n{rendered}"
        )
    }
}
