//! Canonical Bash AST pretty-printer for `declare -f`, `type`, and `export -f`.

use crate::ast::{
    AndOrList, ArrayItem, AssignValue, CaseTerm, Command, CompoundCommand, Pipeline, Program,
    Redir, RedirTarget, SimpleCommand,
};
use crate::lexer::RedirOp;

/// Formats a full Bash function definition matching `declare -f` / `type` output.
pub fn format_func_def(name: &str, body: &Command) -> String {
    format!("{name} () \n{}", format_command(body, 0))
}

/// Formats a function body for `BASH_FUNC_name%%` export (`() { ... }`).
pub fn format_exported_func(body: &Command) -> String {
    format!("() {}", format_command(body, 0))
}

/// Formats any AST `Command` node into valid re-parseable Bash syntax.
pub fn format_command(cmd: &Command, indent: usize) -> String {
    match cmd {
        Command::Simple(sc) => format_simple(sc),
        Command::Compound { body, redirs, .. } => {
            let mut out = format_compound(body, indent);
            format_redirs_suffix(&mut out, redirs);
            out
        }
        Command::FuncDef(fd) => format_func_def(&fd.name, &fd.body),
    }
}

fn format_program(prog: &Program, indent: usize) -> String {
    let pad = " ".repeat(indent);
    let mut lines = Vec::with_capacity(prog.items.len());
    for (idx, item) in prog.items.iter().enumerate() {
        let mut s = format!("{pad}{}", format_and_or(&item.list, indent));
        if item.background {
            s.push_str(" &");
        } else if idx + 1 < prog.items.len() && !s.ends_with('\n') && !ends_with_heredoc(&s) {
            s.push(';');
        }
        lines.push(s);
    }
    lines.join("\n")
}

fn ends_with_heredoc(s: &str) -> bool {
    s.contains('\n')
        && !s.ends_with('}')
        && !s.ends_with(')')
        && !s.ends_with("fi")
        && !s.ends_with("done")
        && !s.ends_with("esac")
}

fn format_and_or(list: &AndOrList, indent: usize) -> String {
    let mut out = format_pipeline(&list.first, indent);
    for (op, pipe) in &list.rest {
        let sym = match op {
            crate::ast::LogicOp::And => " && ",
            crate::ast::LogicOp::Or => " || ",
        };
        out.push_str(sym);
        out.push_str(&format_pipeline(pipe, indent));
    }
    out
}

fn format_pipeline(pipe: &Pipeline, indent: usize) -> String {
    let mut out = String::new();
    if pipe.timed {
        out.push_str("time ");
    }
    if pipe.negated {
        out.push_str("! ");
    }
    for (i, seg) in pipe.segments.iter().enumerate() {
        if i > 0 {
            let prev_stderr = pipe.segments[i - 1].pipe_stderr;
            out.push_str(if prev_stderr { " |& " } else { " | " });
        }
        out.push_str(&format_command(&seg.command, indent));
    }
    out
}

fn format_simple(sc: &SimpleCommand) -> String {
    let mut parts: Vec<String> = Vec::new();
    for a in &sc.assigns {
        let idx = a
            .index
            .as_deref()
            .map(|k| format!("[{k}]"))
            .unwrap_or_default();
        let op = if a.append { "+=" } else { "=" };
        match &a.value {
            AssignValue::Scalar(v) => parts.push(format!("{}{idx}{op}{v}", a.name)),
            AssignValue::Array(items) => {
                let els: Vec<String> = items
                    .iter()
                    .map(|it| match it {
                        ArrayItem::Word(w) => w.clone(),
                        ArrayItem::Keyed { key, value, append } => {
                            let op = if *append { "+=" } else { "=" };
                            format!("[{key}]{op}{value}")
                        }
                    })
                    .collect();
                parts.push(format!("{}{idx}{op}({})", a.name, els.join(" ")));
            }
            AssignValue::Invalid(_) => parts.push(format!("{}{idx}{op}()", a.name)),
        }
    }
    parts.extend(sc.words.iter().cloned());
    let mut out = parts.join(" ");
    format_redirs_suffix(&mut out, &sc.redirs);
    out
}

fn format_redirs_suffix(out: &mut String, redirs: &[Redir]) {
    let mut non_hd = Vec::new();
    let mut hd_redirs = Vec::new();
    for r in redirs {
        if matches!(r.op, RedirOp::HereDoc { .. }) {
            hd_redirs.push(r);
        } else {
            non_hd.push(r);
        }
    }
    for r in non_hd.into_iter().chain(hd_redirs.iter().copied()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&format_one_redir(r));
    }
    for r in hd_redirs {
        if let Some(hd) = &r.heredoc {
            out.push('\n');
            out.push_str(&hd.content);
            if !hd.content.is_empty() && !hd.content.ends_with('\n') {
                out.push('\n');
            }
            let (delim, _) = crate::lexer::heredoc::parse_heredoc_delimiter(&r.word);
            out.push_str(&delim);
        }
    }
}

fn format_one_redir(r: &Redir) -> String {
    let tgt = match &r.target {
        RedirTarget::Default => String::new(),
        RedirTarget::Fd(fd) => fd.to_string(),
        RedirTarget::VarFd(v) => format!("{{{v}}}"),
    };
    let op = match r.op {
        RedirOp::Input => "<",
        RedirOp::Output => ">",
        RedirOp::Append => ">>",
        RedirOp::Clobber => ">|",
        RedirOp::ReadWrite => "<>",
        RedirOp::DupIn => "<&",
        RedirOp::DupOut => ">&",
        RedirOp::BothOut => "&>",
        RedirOp::BothAppend => "&>>",
        RedirOp::HereDoc { strip_tabs: false } => "<<",
        RedirOp::HereDoc { strip_tabs: true } => "<<-",
        RedirOp::HereString => "<<<",
    };
    if matches!(r.op, RedirOp::HereDoc { .. }) {
        format!("{tgt}{op}{}", r.word)
    } else {
        format!("{tgt}{op} {}", r.word)
    }
}

fn format_compound(body: &CompoundCommand, indent: usize) -> String {
    let pad = " ".repeat(indent);
    let inner = indent + 4;
    match body {
        CompoundCommand::BraceGroup(prog) => {
            let content = format_program(prog, inner);
            if content.is_empty() {
                format!("{{ \n{pad}}}")
            } else {
                format!("{{ \n{content}\n{pad}}}")
            }
        }
        CompoundCommand::Subshell(prog) => {
            let content = format_program(prog, inner);
            format!("( \n{content}\n{pad})")
        }
        CompoundCommand::ArithCmd(expr) => format!("(( {expr} ))"),
        CompoundCommand::CondCmd(_) => "[[ ... ]]".to_owned(),
        CompoundCommand::If {
            branches,
            else_branch,
        } => {
            let mut s = String::new();
            for (i, (cond, then_b)) in branches.iter().enumerate() {
                let kw = if i == 0 { "if " } else { "elif " };
                if i > 0 {
                    s.push_str(&pad);
                }
                s.push_str(kw);
                s.push_str(format_program(cond, 0).trim());
                s.push_str("; then\n");
                s.push_str(&format_program(then_b, inner));
                s.push('\n');
            }
            if let Some(eb) = else_branch {
                s.push_str(&pad);
                s.push_str("else\n");
                s.push_str(&format_program(eb, inner));
                s.push('\n');
            }
            s.push_str(&pad);
            s.push_str("fi");
            s
        }
        CompoundCommand::For { var, words, body } => {
            let in_part = match words {
                Some(ws) => format!(" in {}", ws.join(" ")),
                None => String::new(),
            };
            format!(
                "for {var}{in_part}; do\n{}\n{pad}done",
                format_program(body, inner)
            )
        }
        CompoundCommand::CFor {
            init,
            cond,
            step,
            body,
        } => format!(
            "for (({init}; {cond}; {step})); do\n{}\n{pad}done",
            format_program(body, inner)
        ),
        CompoundCommand::While { cond, body } => format!(
            "while {}; do\n{}\n{pad}done",
            format_program(cond, 0).trim(),
            format_program(body, inner)
        ),
        CompoundCommand::Until { cond, body } => format!(
            "until {}; do\n{}\n{pad}done",
            format_program(cond, 0).trim(),
            format_program(body, inner)
        ),
        CompoundCommand::Case { word, arms } => {
            let mut s = format!("case {word} in\n");
            let arm_pad = " ".repeat(inner);
            for arm in arms {
                s.push_str(&format!("{arm_pad}{})\n", arm.patterns.join(" | ")));
                let b = format_program(&arm.body, inner + 4);
                if !b.is_empty() {
                    s.push_str(&b);
                    s.push('\n');
                }
                let term = match arm.term {
                    CaseTerm::Break => ";;",
                    CaseTerm::Fallthrough => ";&",
                    CaseTerm::Continue => ";;&",
                };
                s.push_str(&format!("{arm_pad}{term}\n"));
            }
            s.push_str(&format!("{pad}esac"));
            s
        }
        CompoundCommand::Coproc { name, command } => {
            format!("coproc {name} {}", format_command(command, indent))
        }
    }
}
