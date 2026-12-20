//! Immutable AST definitions for Bash-aligned shell programs.

pub mod fmt;

use crate::lexer::RedirOp;

/// A sequence of commands separated by `;`, `&`, or newlines.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Program {
    pub items: Vec<ListItem>,
}

/// A single `AndOrList` optionally launched in the background (`&`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    pub list: AndOrList,
    pub background: bool,
}

/// Logical short-circuit connector (`&&` or `||`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogicOp {
    And,
    Or,
}

/// Chain of pipelines joined by `&&` / `||`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndOrList {
    pub first: Pipeline,
    pub rest: Vec<(LogicOp, Pipeline)>,
}

/// A single stage inside a pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeSegment {
    pub command: Command,
    /// True when connected to the next stage via `|&` (stdout + stderr).
    pub pipe_stderr: bool,
}

/// Pipeline of one or more commands (`!`, `time`, `cmd1 | cmd2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pipeline {
    pub negated: bool,
    pub timed: bool,
    pub segments: Vec<PipeSegment>,
}

/// Executable command node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Simple(SimpleCommand),
    Compound {
        body: CompoundCommand,
        redirs: Vec<Redir>,
        line: usize,
    },
    FuncDef(FuncDef),
}

/// Simple command with optional prefix assignments, argument words, and redirections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleCommand {
    pub assigns: Vec<Assignment>,
    pub words: Vec<String>,
    pub redirs: Vec<Redir>,
    pub line: usize,
}

/// Variable or array assignment (`x=1`, `x+=2`, `a[i]=v`, `a=(x y [k]=v)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub name: String,
    pub index: Option<String>,
    pub append: bool,
    pub value: AssignValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssignValue {
    Scalar(String),
    Array(Vec<ArrayItem>),
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayItem {
    Word(String),
    Keyed {
        key: String,
        value: String,
        append: bool,
    },
}

/// Target file descriptor for a redirection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedirTarget {
    Default,
    Fd(i32),
    VarFd(String),
}

/// Here-document payload attached to a `<<` or `<<-` redirection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HereDocData {
    pub content: String,
    pub quoted: bool,
}

/// Single I/O redirection attached to a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redir {
    pub target: RedirTarget,
    pub op: RedirOp,
    pub word: String,
    pub heredoc: Option<HereDocData>,
}

/// Case clause terminator (`;;`, `;&`, `;;&`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseTerm {
    Break,
    Fallthrough,
    Continue,
}

/// One pattern branch inside a `case` statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseArm {
    pub patterns: Vec<String>,
    pub body: Program,
    pub term: CaseTerm,
}

/// Compound shell control-flow and grouping constructs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompoundCommand {
    If {
        branches: Vec<(Program, Program)>,
        else_branch: Option<Program>,
    },
    For {
        var: String,
        words: Option<Vec<String>>,
        body: Program,
    },
    CFor {
        init: String,
        cond: String,
        step: String,
        body: Program,
    },
    While {
        cond: Program,
        body: Program,
    },
    Until {
        cond: Program,
        body: Program,
    },
    Case {
        word: String,
        arms: Vec<CaseArm>,
    },
    Subshell(Program),
    BraceGroup(Program),
    ArithCmd(String),
    CondCmd(CondExpr),
    Coproc {
        name: String,
        command: Box<Command>,
    },
}

/// Function definition (`name() body` or `function name [()] body`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncDef {
    pub name: String,
    pub body: Box<Command>,
}

/// Conditional expression inside Bash `[[ ... ]]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CondExpr {
    Not(Box<CondExpr>),
    And(Box<CondExpr>, Box<CondExpr>),
    Or(Box<CondExpr>, Box<CondExpr>),
    Unary {
        op: String,
        arg: String,
    },
    Binary {
        left: String,
        op: String,
        right: String,
    },
    Word(String),
}
