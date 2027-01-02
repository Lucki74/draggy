use std::path::PathBuf;

use super::*;

#[test]
fn each_reason_git_is_off_has_its_own_case() {
    let notice = |git_off| Notice {
        planted: vec![PathBuf::from("/p/.git")],
        changed: Vec::new(),
        git_off: Some(git_off),
    };
    let unpinned = notice_json(notice(GitOff::Unpinned(PathBuf::from("/p/.git"))));
    assert_eq!(unpinned["planted"], json!(["/p/.git"]));
    assert_eq!(
        unpinned["gitOff"],
        json!({ "reason": "unpinned", "path": "/p/.git" })
    );
    assert_eq!(
        notice_json(notice(GitOff::Away(PathBuf::from("/p/.git"))))["gitOff"],
        json!({ "reason": "away", "path": "/p/.git" })
    );
    let unreadable = GitOff::Unreadable {
        file: PathBuf::from("/d/sandbox-git.json"),
        error: "bad".into(),
    };
    assert_eq!(
        notice_json(notice(unreadable))["gitOff"],
        json!({ "reason": "unreadable", "file": "/d/sandbox-git.json", "error": "bad" })
    );
    assert_eq!(notice_json(Notice::default())["gitOff"], Value::Null);
}

#[test]
fn a_notice_names_five_paths_and_counts_the_rest() {
    let paths = |name: &str, count: usize| {
        (0..count)
            .map(|n| PathBuf::from(format!("/p/{name}{n}/.git")))
            .collect()
    };
    let many = notice_json(Notice {
        planted: paths("planted", 3),
        changed: paths("changed", 2997),
        git_off: None,
    });
    assert_eq!(many["planted"].as_array().map(Vec::len), Some(3));
    assert_eq!(
        many["changed"],
        json!(["/p/changed0/.git", "/p/changed1/.git"])
    );
    assert_eq!(many["more"], 2995);
    assert_eq!(notice_json(Notice::default())["more"], 0);
}
