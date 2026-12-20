//! Additional parser edge-case unit tests.

use std::collections::HashMap;

use crate::ast::{Command, CompoundCommand};
use crate::parser::{parse_str, parse_str_with_aliases, ParseError};

#[test]
fn parses_with_aliases_into_ast() {
    let mut aliases = HashMap::new();
    aliases.insert("ll".into(), "ls -la".into());
    let p = parse_str_with_aliases("ll /tmp", &aliases).unwrap();
    let Command::Simple(sc) = &p.items[0].list.first.segments[0].command else {
        panic!("expected simple");
    };
    assert_eq!(sc.words, vec!["ls", "-la", "/tmp"]);
}

#[test]
fn parses_nested_subshells_not_confused_with_arith() {
    let p = parse_str("((echo a); (echo b))").unwrap();
    let Command::Compound {
        body: CompoundCommand::Subshell(inner),
        ..
    } = &p.items[0].list.first.segments[0].command
    else {
        panic!("expected subshell");
    };
    assert_eq!(inner.items.len(), 2);
}

#[test]
fn parses_until_with_pipeline_condition() {
    let p = parse_str("until grep -q ok file | cat; do sleep 1; done").unwrap();
    assert!(matches!(
        p.items[0].list.first.segments[0].command,
        Command::Compound {
            body: CompoundCommand::Until { .. },
            ..
        }
    ));
}

#[test]
fn parses_case_multi_pattern_with_pipe_and_newlines() {
    let src =
        "case \"$1\" in\n  start|run)\n    echo go\n    ;;\n  stop)\n    echo halt\n    ;;\nesac";
    let p = parse_str(src).unwrap();
    let Command::Compound {
        body: CompoundCommand::Case { arms, .. },
        ..
    } = &p.items[0].list.first.segments[0].command
    else {
        panic!("expected case");
    };
    assert_eq!(arms[0].patterns, vec!["start", "run"]);
    assert_eq!(arms[1].patterns, vec!["stop"]);
}

#[test]
fn rejects_invalid_for_identifier_and_malformed_cfor() {
    assert!(matches!(
        parse_str("for 123 in a b; do echo 1; done"),
        Err(ParseError::Syntax { .. })
    ));
    assert!(matches!(
        parse_str("for ((i=0; i<10)); do echo $i; done"),
        Err(ParseError::Syntax { .. })
    ));
}
