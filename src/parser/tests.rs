//! Unit tests for the Bash-aligned recursive-descent parser.

use crate::ast::{
    ArrayItem, AssignValue, CaseTerm, Command, CompoundCommand, CondExpr, LogicOp, RedirTarget,
};
use crate::lexer::RedirOp;
use crate::parser::{parse_str, ParseError};

fn first_cmd(src: &str) -> Command {
    parse_str(src).unwrap().items[0].list.first.segments[0]
        .command
        .clone()
}

#[test]
fn parses_simple_command_and_assignments() {
    let Command::Simple(sc) = first_cmd("FOO=1 BAR+=2 echo hello world >out.txt 2>&1") else {
        panic!("expected simple");
    };
    assert_eq!(sc.assigns.len(), 2);
    assert_eq!(sc.assigns[0].name, "FOO");
    assert!(!sc.assigns[0].append);
    assert_eq!(sc.assigns[1].name, "BAR");
    assert!(sc.assigns[1].append);
    assert_eq!(sc.words, vec!["echo", "hello", "world"]);
    assert_eq!(sc.redirs.len(), 2);
    assert_eq!(sc.redirs[0].op, RedirOp::Output);
    assert_eq!(sc.redirs[1].target, RedirTarget::Fd(2));
}

#[test]
fn parses_indexed_and_keyed_arrays() {
    let Command::Simple(sc) = first_cmd("arr=(one two [5]=five) arr[0]=zero") else {
        panic!("expected simple");
    };
    assert_eq!(
        sc.assigns[0].value,
        AssignValue::Array(vec![
            ArrayItem::Word("one".into()),
            ArrayItem::Word("two".into()),
            ArrayItem::Keyed {
                key: "5".into(),
                value: "five".into(),
                append: false,
            },
        ])
    );
    assert_eq!(sc.assigns[1].index.as_deref(), Some("0"));
}

#[test]
fn parses_pipeline_and_or_background() {
    let p = parse_str("! cmd1 |& cmd2 && cmd3 || cmd4 &").unwrap();
    assert_eq!(p.items.len(), 1);
    assert!(p.items[0].background);
    assert!(p.items[0].list.first.negated);
    assert_eq!(p.items[0].list.first.segments.len(), 2);
    assert!(p.items[0].list.first.segments[0].pipe_stderr);
    assert_eq!(p.items[0].list.rest[0].0, LogicOp::And);
    assert_eq!(p.items[0].list.rest[1].0, LogicOp::Or);
}

#[test]
fn parses_if_elif_else_fi() {
    let Command::Compound {
        body: CompoundCommand::If {
            branches,
            else_branch,
        },
        ..
    } = first_cmd("if true; then echo 1; elif false; then echo 2; else echo 3; fi")
    else {
        panic!("expected if");
    };
    assert_eq!(branches.len(), 2);
    assert!(else_branch.is_some());
}

#[test]
fn parses_for_in_and_default_positional() {
    let Command::Compound {
        body: CompoundCommand::For { var, words, .. },
        ..
    } = first_cmd("for x in a b c; do echo $x; done")
    else {
        panic!("expected for");
    };
    assert_eq!(var, "x");
    assert_eq!(words.as_ref().unwrap(), &vec!["a", "b", "c"]);

    let Command::Compound {
        body: CompoundCommand::For { words, .. },
        ..
    } = first_cmd("for x; do echo $x; done")
    else {
        panic!("expected for");
    };
    assert!(words.is_none());
}

#[test]
fn parses_c_style_for_loop() {
    let Command::Compound {
        body: CompoundCommand::CFor {
            init, cond, step, ..
        },
        ..
    } = first_cmd("for ((i=0; i<10; i++)); do sum=$((sum+i)); done")
    else {
        panic!("expected cfor");
    };
    assert_eq!(
        (init.as_str(), cond.as_str(), step.as_str()),
        ("i=0", "i<10", "i++")
    );
}

#[test]
fn parses_while_until_subshell_brace() {
    assert!(parse_str("while (( i < 10 )); do (( i++ )); done").is_ok());
    assert!(parse_str("until false; do break; done").is_ok());
    assert!(parse_str("( cd /tmp && ls ) > /tmp/out").is_ok());
    assert!(parse_str("{ echo a; echo b; } 2>&1").is_ok());
}

#[test]
fn parses_case_with_all_terminators() {
    let Command::Compound {
        body: CompoundCommand::Case { word, arms },
        ..
    } = first_cmd("case $x in (a|b) echo 1;; c) echo 2;& *) echo 3;;& esac")
    else {
        panic!("expected case");
    };
    assert_eq!(word, "$x");
    assert_eq!(arms.len(), 3);
    assert_eq!(arms[0].patterns, vec!["a", "b"]);
    assert_eq!(arms[0].term, CaseTerm::Break);
    assert_eq!(arms[1].term, CaseTerm::Fallthrough);
    assert_eq!(arms[2].term, CaseTerm::Continue);
}

#[test]
fn parses_cond_expressions_including_regex() {
    let Command::Compound {
        body: CompoundCommand::CondCmd(CondExpr::And(l, r)),
        ..
    } = first_cmd("[[ -f /etc/hosts && ( $a == foo* || ! $b =~ ^(ab|cd)[0-9]+$ ) ]]")
    else {
        panic!("expected cond");
    };
    assert!(matches!(l.as_ref(), CondExpr::Unary { op, .. } if op == "-f"));
    let CondExpr::Or(_, rr) = r.as_ref() else {
        panic!("expected or");
    };
    let CondExpr::Not(inner) = rr.as_ref() else {
        panic!("expected not");
    };
    assert!(matches!(
        inner.as_ref(),
        CondExpr::Binary { op, right, .. } if op == "=~" && right == "^(ab|cd)[0-9]+$"
    ));
}

#[test]
fn parses_function_defs_and_zsh_no_semicolon_brace() {
    assert!(matches!(
        first_cmd(
            "xconsoler_invoke() { zle -I; xconsoler --summon \"$@\" </dev/tty; zle reset-prompt }"
        ),
        Command::FuncDef(_)
    ));
    assert!(matches!(
        first_cmd("function greet() {\n echo hi\n}"),
        Command::FuncDef(_)
    ));
    assert!(matches!(
        first_cmd("function helper { echo ok; }"),
        Command::FuncDef(_)
    ));
}

#[test]
fn parses_heredoc_and_decl_inline_array() {
    let p = parse_str("cat <<EOF\nhello $USER\nEOF\nlocal arr=(a b c)").unwrap();
    assert_eq!(p.items.len(), 2);
    let Command::Simple(sc0) = &p.items[0].list.first.segments[0].command else {
        panic!("expected simple");
    };
    assert_eq!(
        sc0.redirs[0].heredoc.as_ref().unwrap().content,
        "hello $USER\n"
    );
    let Command::Simple(sc1) = &p.items[1].list.first.segments[0].command else {
        panic!("expected simple");
    };
    assert_eq!(sc1.words, vec!["local", "arr=(a b c)"]);
}

#[test]
fn parses_context_sensitive_keywords_as_arguments() {
    let Command::Simple(sc) = first_cmd("echo if then else fi in do done case esac }") else {
        panic!("expected simple");
    };
    assert_eq!(sc.words.len(), 11);
    assert_eq!(sc.words[10], "}");
}

#[test]
fn detects_incomplete_compound_statements() {
    for src in [
        "if true; then echo hi",
        "for x in a b; do echo $x",
        "while true; do",
        "case x in a) echo 1;;",
        "echo a |",
        "echo a &&",
        "( echo hi",
        "[[ -f a",
    ] {
        assert!(
            matches!(parse_str(src), Err(ParseError::Incomplete(_))),
            "failed on: {src}"
        );
    }
}

#[test]
fn parses_real_local_ag_tmux_fzf_and_zshrc() {
    for path in [
        "/home/m/.local/lib/antigravity/ag-tmux.sh",
        "/home/m/.fzf.zsh",
        "/home/m/.zshrc",
    ] {
        if let Ok(content) = std::fs::read_to_string(path) {
            let prog = parse_str(&content).unwrap_or_else(|e| panic!("{path}: {e}"));
            assert!(!prog.items.is_empty());
        }
    }
}

#[test]
fn parses_time_pipeline_and_nested_subshells() {
    let p = parse_str("time -p (echo a; echo b) | wc -l").unwrap();
    assert!(p.items[0].list.first.timed);
    assert_eq!(p.items[0].list.first.segments.len(), 2);
}

#[test]
fn parses_cond_string_comparisons_lt_gt() {
    let Command::Compound {
        body: CompoundCommand::CondCmd(CondExpr::And(l, r)),
        ..
    } = first_cmd("[[ abc < def && xyz > abc ]]")
    else {
        panic!("expected and");
    };
    assert!(matches!(l.as_ref(), CondExpr::Binary { op, .. } if op == "<"));
    assert!(matches!(r.as_ref(), CondExpr::Binary { op, .. } if op == ">"));
}

#[test]
fn parses_multiline_pipeline_and_andor() {
    let p = parse_str("echo hi |\ngrep hi &&\necho ok ||\necho fail").unwrap();
    assert_eq!(p.items[0].list.first.segments.len(), 2);
    assert_eq!(p.items[0].list.rest.len(), 2);
}

#[test]
fn rejects_stray_closing_tokens() {
    assert!(matches!(parse_str(")"), Err(ParseError::Syntax { .. })));
    assert!(matches!(
        parse_str("echo >"),
        Err(ParseError::Syntax { .. })
    ));
    assert!(matches!(
        parse_str("echo a;;\n"),
        Err(ParseError::Syntax { .. })
    ));
}

#[test]
fn parses_empty_input_and_comments_only() {
    assert!(parse_str("").unwrap().items.is_empty());
    assert!(parse_str("# just a comment\n\n  # another")
        .unwrap()
        .items
        .is_empty());
}

#[test]
fn parses_redirection_only_and_var_fd() {
    let Command::Simple(sc) = first_cmd("> /tmp/truncate_me") else {
        panic!("expected simple");
    };
    assert!(sc.words.is_empty());
    assert_eq!(sc.redirs.len(), 1);

    let p = parse_str("exec {myfd}>/dev/null; read -r line <<< 'hello world'").unwrap();
    let Command::Simple(sc0) = &p.items[0].list.first.segments[0].command else {
        panic!("expected simple");
    };
    assert_eq!(sc0.redirs[0].target, RedirTarget::VarFd("myfd".into()));
}

#[test]
fn parses_array_append_and_multiline_array() {
    let Command::Simple(sc1) = first_cmd("arr+=(x y z)") else {
        panic!("expected simple");
    };
    assert!(sc1.assigns[0].append);
    let Command::Simple(sc2) = first_cmd("plugins=(\n  git\n  zsh-autosuggestions\n)\n") else {
        panic!("expected simple");
    };
    assert!(matches!(sc2.assigns[0].value, AssignValue::Array(ref v) if v.len() == 2));
}

#[test]
fn parses_case_empty_arm_and_optional_dsemi() {
    let Command::Compound {
        body: CompoundCommand::Case { arms, .. },
        ..
    } = first_cmd("case $a in foo) ;; bar) echo ok; esac")
    else {
        panic!("expected case");
    };
    assert_eq!(arms.len(), 2);
    assert!(arms[0].body.items.is_empty());
}

#[test]
fn parses_compound_trailing_redirs_and_nested_loops() {
    let Command::Compound { redirs, .. } = first_cmd("for i in 1 2; do echo $i; done >out 2>&1")
    else {
        panic!("expected compound");
    };
    assert_eq!(redirs.len(), 2);
    assert!(parse_str(
        "while read -r l; do for w in $l; do if [[ $w == a* ]]; then echo $w; fi; done; done"
    )
    .is_ok());
}

#[test]
fn parses_arith_cmd_cfor_empty_and_cond_single_word() {
    assert_eq!(
        parse_str("(( a = 1 + 2 )) && (( a == 3 )) && echo ok")
            .unwrap()
            .items[0]
            .list
            .rest
            .len(),
        2
    );
    assert!(parse_str("[[ ! $empty && $nonempty ]]").is_ok());
    let Command::Compound {
        body: CompoundCommand::CFor {
            init, cond, step, ..
        },
        ..
    } = first_cmd("for ((;;)); do break; done")
    else {
        panic!("expected cfor");
    };
    assert_eq!((init.as_str(), cond.as_str(), step.as_str()), ("", "", ""));
}

#[test]
fn parses_multiple_semicolons_and_elif_chain() {
    assert_eq!(parse_str("echo a; ; echo b").unwrap().items.len(), 2);
    assert!(parse_str("if a; then b; elif c; then d; elif e; then f; fi").is_ok());
}

#[test]
fn parses_process_subst_func_heredoc_and_quotes() {
    let Command::Simple(sc) = first_cmd("diff <(ls /tmp) >(cat)") else {
        panic!("expected simple");
    };
    assert_eq!(sc.words, vec!["diff", "<(ls /tmp)", ">(cat)"]);
    assert!(matches!(
        first_cmd("f() ( echo hi ) >out.txt"),
        Command::FuncDef(_)
    ));
    assert!(parse_str("if true; then\ncat <<EOF\nline1\nEOF\nfi").is_ok());
    let p = parse_str("! false && ! false | true").unwrap();
    assert!(p.items[0].list.first.negated && p.items[0].list.rest[0].1.negated);
    let Command::Simple(sc2) = first_cmd("\"if\" 'then' \\else") else {
        panic!("expected simple");
    };
    assert_eq!(sc2.words, vec!["\"if\"", "'then'", "\\else"]);
}
