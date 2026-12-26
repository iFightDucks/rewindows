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
        &["try"],
        &["off"],
        &["install"],
        &["undo", "time", "now"],
    ] {
        let output = rewindows(arguments);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        let help = String::from_utf8(output.stderr).unwrap();
        for action in ["install", "try", "off", "undo"] {
            let line = format!("rewindows {action} <piece>");
            assert!(help.contains(&line), "{help}");
        }
    }
}

#[test]
fn an_unknown_piece_is_refused_with_the_ones_there_are() {
    for action in ["install", "try", "off", "undo"] {
        let output = rewindows(&[action, "kernel"]);
        assert_eq!(output.status.code(), Some(1));
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            ["kernel", "time", "search"]
                .iter()
                .all(|w| error.contains(w)),
            "{error}"
        );
    }
}

/// Two services would correct the same clock.
#[test]
fn the_clock_cannot_run_next_to_windows_own() {
    let output = rewindows(&["try", "time"]);
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("next to Windows Time"), "{error}");
}

#[test]
fn status_lists_every_piece() {
    let output = rewindows(&["status"]);
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    for word in ["time", "W32Time", "search", "WSearch"] {
        assert!(text.contains(word), "{text}");
    }
}
