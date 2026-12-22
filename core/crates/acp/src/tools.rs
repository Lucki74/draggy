//! The built-in tools `draggy acp` can offer, by name, for `--tools`. They run in `draggy-agent-tools`; an editor's MCP
//! tools come on top and are never filtered here.

/// Every built-in tool, in the order the groups are mounted.
const ACP_TOOLS: [&str; 26] = [
    "read_file",
    "write_file",
    "edit_file",
    "create_file",
    "run_command",
    "task_output",
    "task_list",
    "task_stop",
    "task_wait",
    "task_input",
    "git_status",
    "git_diff",
    "pr_create",
    "pr_comment",
    "pr_comments",
    "ci_logs",
    "issue_read",
    "repo_map",
    "code_search",
    "search_web",
    "read_url",
    "update_plan",
    "use_skill",
    "video_info",
    "video_view",
    "video_frame",
];

pub fn all_acp_tool_names() -> Vec<String> {
    ACP_TOOLS.iter().map(|name| (*name).to_owned()).collect()
}

/// The tool names `--tools` asks for: `all`, `none`, or names joined by commas.
pub fn choose(list: &str) -> Result<Vec<String>, String> {
    let offered = all_acp_tool_names();
    match list.trim() {
        "all" => return Ok(offered),
        "none" => return Ok(Vec::new()),
        _ => {}
    }
    let mut chosen = Vec::new();
    for name in list
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        if !offered.iter().any(|known| known == name) {
            return Err(format!(
                "Unknown tool `{name}`. The tools are {}.",
                offered.join(", ")
            ));
        }
        if !chosen.iter().any(|kept| kept == name) {
            chosen.push(name.to_owned());
        }
    }
    if chosen.is_empty() {
        return Err("--tools needs `all`, `none` or tool names.".to_owned());
    }
    Ok(chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_chosen_by_name() {
        let all = choose("all").unwrap();
        assert!(all.contains(&"run_command".to_owned()));
        assert!(all.contains(&"search_web".to_owned()) && all.contains(&"read_url".to_owned()));
        assert_eq!(all.len(), 26);
        assert!(choose("none").unwrap().is_empty());
        assert_eq!(
            choose("read_file, git_diff,read_file").unwrap(),
            ["read_file", "git_diff"]
        );
        let refused = choose("read_file,search_chats").unwrap_err();
        assert!(refused.contains("search_chats"), "{refused}");
        assert!(choose(",").is_err());
    }

    #[test]
    fn every_name_has_a_shared_spec() {
        let shared = [
            include_str!("../../../../shared/tools/files.json"),
            include_str!("../../../../shared/tools/documents.json"),
            include_str!("../../../../shared/tools/commands.json"),
            include_str!("../../../../shared/tools/tasks.json"),
            include_str!("../../../../shared/tools/git.json"),
            include_str!("../../../../shared/tools/github.json"),
            include_str!("../../../../shared/tools/repomap.json"),
            include_str!("../../../../shared/tools/web.json"),
            include_str!("../../../../shared/tools/plan.json"),
            include_str!("../../../../shared/tools/skills.json"),
            include_str!("../../../../shared/tools/video.json"),
        ];
        let names: Vec<String> = shared
            .iter()
            .flat_map(|json| draggy_agent_tools::parse_specs(json))
            .map(|spec| spec.name().to_owned())
            // The app's ways past its sandbox, which acp has no card for.
            .filter(|name| !matches!(name.as_str(), "request_outside_sandbox" | "run_as_admin"))
            .collect();
        assert_eq!(names, all_acp_tool_names());
    }
}
