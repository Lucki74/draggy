//! Tool runtime: process spawning, shell commands, file tools, git and skills.

pub mod app_data;
#[cfg(any(windows, test))]
pub mod elevated;
pub mod elevated_dialog;
#[cfg(unix)]
pub mod elevated_unix;
pub mod files;
pub mod fs_guard;
pub mod git;
mod git_folder;
mod git_index;
pub mod ignored;
pub mod new_files;
pub mod plain_file;
mod same_disk;
pub mod sandbox;
pub mod shell;
pub mod shells;
pub mod skills;
pub mod spawn;
pub mod task_match;
pub mod task_text;
pub mod tasks;
pub mod vm;
pub mod worktree;
