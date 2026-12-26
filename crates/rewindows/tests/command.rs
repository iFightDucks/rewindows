//! Runs the real program, but only the parts that change nothing.

use std::process::{Command, Output};

fn rewindows(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rewindows"))
        .args(arguments)
        .output()
        .unwrap()
}

#[test]
fn wrong_use_shows_the_help_and_exits_with_2() {
    for arguments in [
        &[][..],
        &["dance"],
        &["undo"],
        &["off"],
        &["undo", "time", "now"],
    ] {
        let output = rewindows(arguments);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        let help = String::from_utf8(output.stderr).unwrap();
        assert!(help.contains("rewindows undo <piece>"), "{help}");
    }
}

#[test]
fn an_unknown_piece_is_refused_with_the_ones_there_are() {
    for action in ["off", "undo"] {
        let output = rewindows(&[action, "kernel"]);
        assert_eq!(output.status.code(), Some(1));
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            error.contains("kernel") && error.contains("time"),
            "{error}"
        );
    }
}

#[test]
fn status_lists_the_clock() {
    let output = rewindows(&["status"]);
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("time") && text.contains("W32Time"), "{text}");
}
