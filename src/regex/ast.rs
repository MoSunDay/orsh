//! Regex AST and NFA bytecode emitter for the zero-dependency PikeVM engine.

/// Single character-class matcher item.
#[derive(Debug, Clone)]
pub enum ClassAtom {
    Single(char),
    Range(char, char),
    Posix(PosixClass),
}

#[derive(Debug, Clone, Copy)]
pub enum PosixClass {
    Alnum,
    Alpha,
    Blank,
    Cntrl,
    Digit,
    Graph,
    Lower,
    Print,
    Punct,
    Space,
    Upper,
    XDigit,
    Word,
}

/// Bytecode instruction for the PikeVM NFA engine.
#[derive(Debug, Clone)]
pub enum Inst {
    Char(char),
    Any,
    Class {
        negated: bool,
        atoms: Vec<ClassAtom>,
    },
    AnchorStart,
    AnchorEnd,
    Split(usize, usize),
    Jmp(usize),
    Save(usize),
    Match,
}

#[derive(Debug, Clone)]
pub struct CompiledRegex {
    pub insts: Vec<Inst>,
    pub num_groups: usize,
    pub ignore_case: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum Expr {
    Empty,
    Char(char),
    Any,
    Class {
        negated: bool,
        atoms: Vec<ClassAtom>,
    },
    AnchorStart,
    AnchorEnd,
    Concat(Vec<Expr>),
    Alt(Vec<Expr>),
    Repeat {
        inner: Box<Expr>,
        min: usize,
        max: Option<usize>,
    },
    Group {
        index: usize,
        inner: Box<Expr>,
    },
}

pub(crate) fn emit_expr(expr: &Expr, out: &mut Vec<Inst>) {
    match expr {
        Expr::Empty => {}
        Expr::Char(c) => out.push(Inst::Char(*c)),
        Expr::Any => out.push(Inst::Any),
        Expr::Class { negated, atoms } => out.push(Inst::Class {
            negated: *negated,
            atoms: atoms.clone(),
        }),
        Expr::AnchorStart => out.push(Inst::AnchorStart),
        Expr::AnchorEnd => out.push(Inst::AnchorEnd),
        Expr::Concat(seq) => {
            for e in seq {
                emit_expr(e, out);
            }
        }
        Expr::Alt(branches) => {
            let mut jmp_patches = Vec::with_capacity(branches.len());
            for (idx, b) in branches.iter().enumerate() {
                if idx + 1 < branches.len() {
                    let split_pos = out.len();
                    out.push(Inst::Split(split_pos + 1, 0));
                    emit_expr(b, out);
                    let jmp_pos = out.len();
                    out.push(Inst::Jmp(0));
                    jmp_patches.push(jmp_pos);
                    let next_branch = out.len();
                    out[split_pos] = Inst::Split(split_pos + 1, next_branch);
                } else {
                    emit_expr(b, out);
                }
            }
            let end = out.len();
            for j in jmp_patches {
                out[j] = Inst::Jmp(end);
            }
        }
        Expr::Repeat { inner, min, max } => {
            for _ in 0..*min {
                emit_expr(inner, out);
            }
            match max {
                Some(m) => {
                    for _ in *min..*m {
                        let sp = out.len();
                        out.push(Inst::Split(sp + 1, 0));
                        emit_expr(inner, out);
                        let end = out.len();
                        out[sp] = Inst::Split(sp + 1, end);
                    }
                }
                None => {
                    let loop_start = out.len();
                    out.push(Inst::Split(loop_start + 1, 0));
                    emit_expr(inner, out);
                    out.push(Inst::Jmp(loop_start));
                    let end = out.len();
                    out[loop_start] = Inst::Split(loop_start + 1, end);
                }
            }
        }
        Expr::Group { index, inner } => {
            out.push(Inst::Save(index * 2));
            emit_expr(inner, out);
            out.push(Inst::Save(index * 2 + 1));
        }
    }
}
