//! The confinement of commands, tried with the real program.

use std::process::Command;

#[test]
fn a_confined_command_reads_everywhere_but_writes_only_where_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let (allowed, elsewhere) = (dir.path().join("allowed"), dir.path().join("elsewhere"));
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("readable.txt"), "can be read").unwrap();
    let script = "cat elsewhere/readable.txt && echo in > allowed/a.txt && echo out > elsewhere/b.txt; echo status=$?; echo more >> elsewhere/readable.txt; echo append=$?";
    let output = Command::new(env!("CARGO_BIN_EXE_serge-code"))
        .args(["sandbox-exec", "--write"])
        .arg(&allowed)
        .args(["--write", "/dev", "--", "bash", "-c", script])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    if String::from_utf8_lossy(&output.stderr).contains("does not support Landlock") {
        eprintln!("Landlock is not available on this machine: nothing to check");
        return;
    }
    assert!(text.contains("can be read"), "{text}");
    assert!(text.contains("status=1") && text.contains("append=1"), "{text}");
    assert_eq!(std::fs::read_to_string(allowed.join("a.txt")).unwrap(), "in\n");
    assert!(!elsewhere.join("b.txt").exists());
    assert_eq!(std::fs::read_to_string(elsewhere.join("readable.txt")).unwrap(), "can be read");
}
