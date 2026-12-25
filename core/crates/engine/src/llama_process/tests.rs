use super::*;

#[test]
fn a_complete_split_or_a_single_file_has_no_missing_parts() {
    let dir = tempfile::tempdir().expect("temp dir");
    for name in ["m-00001-of-00002.gguf", "m-00002-of-00002.gguf"] {
        fs::write(dir.path().join(name), "x").expect("part");
    }
    assert!(missing_parts(&dir.path().join("m-00001-of-00002.gguf")).is_none());
    assert!(missing_parts(&dir.path().join("single.gguf")).is_none());
}

#[cfg(unix)]
#[test]
fn a_spawn_error_carries_the_system_code_and_names_the_binary() {
    let error = std::io::Error::from_raw_os_error(13);
    assert_eq!(errno_code(&error), "EACCES");
    assert_eq!(errno_code(&std::io::Error::from_raw_os_error(8)), "ENOEXEC");
    assert_eq!(errno_code(&std::io::Error::other("no code")), "");
    let failure = spawn_failure("seer.gguf", Path::new("/engine/llama-server"), &error);
    assert_eq!(failure.kind, FailureKind::StoppedLoading);
    assert_eq!(
        failure.params["reason"],
        "spawn /engine/llama-server EACCES"
    );
}

#[test]
fn a_split_with_a_part_gone_names_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("m-00001-of-00002.gguf"), "x").expect("part");
    let (total, missing) =
        missing_parts(&dir.path().join("m-00001-of-00002.gguf")).expect("missing");
    assert_eq!(total, 2);
    assert_eq!(missing, vec!["m-00002-of-00002.gguf".to_owned()]);
}
