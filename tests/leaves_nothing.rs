//! Runs the program itself, as the argument parser ends it there and then.

use std::process::Command;

/// A run that ends while reading its arguments leaves nothing in the
/// temporary folder.
#[test]
fn ending_at_the_arguments_leaves_nothing_behind() {
    for arg in ["--help", "--version", "--no-such-option"] {
        let temp = tempfile::tempdir().unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_transclip"))
            .arg(arg)
            .env("TEMP", temp.path())
            .env("TMP", temp.path())
            .env("TMPDIR", temp.path())
            .output()
            .unwrap();
        assert_eq!(out.status.success(), arg != "--no-such-option", "{arg}");
        let left: Vec<_> = std::fs::read_dir(temp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(left.is_empty(), "{arg} left {left:?}");
    }
}
