//! POSIX Extended Regular Expression (ERE) parser targeting `regex::ast::CompiledRegex`.

use crate::regex::ast::{emit_expr, ClassAtom, CompiledRegex, Expr, Inst, PosixClass};

/// Compiles a POSIX ERE pattern into a PikeVM NFA program.
pub fn compile_ere(pattern: &str, ignore_case: bool) -> Result<CompiledRegex, String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut p = EreParser {
        chars: &chars,
        pos: 0,
        next_group: 1,
    };
    let ast = p.parse_alt()?;
    if p.pos < chars.len() {
        return Err(format!("regex: unexpected `{}`", chars[p.pos]));
    }
    let wrapped = Expr::Group {
        index: 0,
        inner: Box::new(ast),
    };
    let mut insts = Vec::with_capacity(chars.len() * 2 + 8);
    emit_expr(&wrapped, &mut insts);
    insts.push(Inst::Match);
    Ok(CompiledRegex {
        insts,
        num_groups: p.next_group,
        ignore_case,
    })
}

struct EreParser<'a> {
    chars: &'a [char],
    pos: usize,
    next_group: usize,
}

impl<'a> EreParser<'a> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn parse_alt(&mut self) -> Result<Expr, String> {
        let mut branches = vec![self.parse_concat()?];
        while self.peek() == Some('|') {
            self.pos += 1;
            branches.push(self.parse_concat()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap())
        } else {
            Ok(Expr::Alt(branches))
        }
    }

    fn parse_concat(&mut self) -> Result<Expr, String> {
        let mut seq = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            seq.push(self.parse_quantified()?);
        }
        match seq.len() {
            0 => Ok(Expr::Empty),
            1 => Ok(seq.pop().unwrap()),
            _ => Ok(Expr::Concat(seq)),
        }
    }

    fn parse_quantified(&mut self) -> Result<Expr, String> {
        let mut atom = self.parse_atom()?;
        while let Some(c) = self.peek() {
            match c {
                '*' => {
                    self.pos += 1;
                    atom = Expr::Repeat {
                        inner: Box::new(atom),
                        min: 0,
                        max: None,
                    };
                }
                '+' => {
                    self.pos += 1;
                    atom = Expr::Repeat {
                        inner: Box::new(atom),
                        min: 1,
                        max: None,
                    };
                }
                '?' => {
                    self.pos += 1;
                    atom = Expr::Repeat {
                        inner: Box::new(atom),
                        min: 0,
                        max: Some(1),
                    };
                }
                '{' => {
                    if let Some((min, max)) = self.try_parse_braced_bound() {
                        atom = Expr::Repeat {
                            inner: Box::new(atom),
                            min,
                            max,
                        };
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        Ok(atom)
    }

    fn try_parse_braced_bound(&mut self) -> Option<(usize, Option<usize>)> {
        let saved = self.pos;
        let res = self.parse_braced_bound_inner();
        if res.is_none() {
            self.pos = saved;
        }
        res
    }

    fn parse_braced_bound_inner(&mut self) -> Option<(usize, Option<usize>)> {
        self.pos += 1;
        let min = self.read_usize()?;
        let max = match self.peek()? {
            '}' => {
                self.pos += 1;
                Some(min)
            }
            ',' => {
                self.pos += 1;
                if self.peek() == Some('}') {
                    self.pos += 1;
                    None
                } else {
                    let m = self.read_usize()?;
                    if self.peek() != Some('}') || m < min {
                        return None;
                    }
                    self.pos += 1;
                    Some(m)
                }
            }
            _ => return None,
        };
        if min > 256 || max.is_some_and(|m| m > 256) {
            return None;
        }
        Some((min, max))
    }

    fn read_usize(&mut self) -> Option<usize> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.pos == start {
            return None;
        }
        self.chars[start..self.pos]
            .iter()
            .collect::<String>()
            .parse()
            .ok()
    }

    fn parse_atom(&mut self) -> Result<Expr, String> {
        let c = self
            .peek()
            .ok_or_else(|| "regex: unexpected end".to_owned())?;
        self.pos += 1;
        match c {
            '.' => Ok(Expr::Any),
            '^' => Ok(Expr::AnchorStart),
            '$' => Ok(Expr::AnchorEnd),
            '\\' => {
                let esc = self
                    .peek()
                    .ok_or_else(|| "regex: trailing backslash".to_owned())?;
                self.pos += 1;
                Ok(match esc {
                    'd' => Expr::Class {
                        negated: false,
                        atoms: vec![ClassAtom::Posix(PosixClass::Digit)],
                    },
                    'w' => Expr::Class {
                        negated: false,
                        atoms: vec![ClassAtom::Posix(PosixClass::Word)],
                    },
                    's' => Expr::Class {
                        negated: false,
                        atoms: vec![ClassAtom::Posix(PosixClass::Space)],
                    },
                    'n' => Expr::Char('\n'),
                    't' => Expr::Char('\t'),
                    'r' => Expr::Char('\r'),
                    other => Expr::Char(other),
                })
            }
            '(' => {
                let idx = self.next_group;
                self.next_group += 1;
                let inner = self.parse_alt()?;
                if self.peek() != Some(')') {
                    return Err("regex: unclosed `(`".to_owned());
                }
                self.pos += 1;
                Ok(Expr::Group {
                    index: idx,
                    inner: Box::new(inner),
                })
            }
            '[' => self.parse_class(),
            other => Ok(Expr::Char(other)),
        }
    }

    fn parse_class(&mut self) -> Result<Expr, String> {
        let negated = if self.peek() == Some('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut atoms = Vec::new();
        let mut first = true;
        while let Some(c) = self.peek() {
            if c == ']' && !first {
                self.pos += 1;
                return Ok(Expr::Class { negated, atoms });
            }
            first = false;
            if c == '[' && self.chars.get(self.pos + 1) == Some(&':') {
                if let Some(pc) = self.try_parse_posix_class() {
                    atoms.push(ClassAtom::Posix(pc));
                    continue;
                }
            }
            self.pos += 1;
            let ch = if c == '\\' {
                let next = self.peek().unwrap_or('\\');
                self.pos += 1;
                next
            } else {
                c
            };
            if self.peek() == Some('-') && self.chars.get(self.pos + 1).is_some_and(|&n| n != ']') {
                self.pos += 1;
                let end_c = self.chars[self.pos];
                self.pos += 1;
                atoms.push(ClassAtom::Range(ch, end_c));
            } else {
                atoms.push(ClassAtom::Single(ch));
            }
        }
        Err("regex: unclosed `[`".to_owned())
    }

    fn try_parse_posix_class(&mut self) -> Option<PosixClass> {
        let rest = &self.chars[self.pos + 2..];
        let end = rest.windows(2).position(|w| w == [':', ']'])?;
        let name: String = rest[..end].iter().collect();
        let pc = match name.as_str() {
            "alnum" => PosixClass::Alnum,
            "alpha" => PosixClass::Alpha,
            "blank" => PosixClass::Blank,
            "cntrl" => PosixClass::Cntrl,
            "digit" => PosixClass::Digit,
            "graph" => PosixClass::Graph,
            "lower" => PosixClass::Lower,
            "print" => PosixClass::Print,
            "punct" => PosixClass::Punct,
            "space" => PosixClass::Space,
            "upper" => PosixClass::Upper,
            "xdigit" => PosixClass::XDigit,
            "word" => PosixClass::Word,
            _ => return None,
        };
        self.pos += 2 + end + 2;
        Some(pc)
    }
}
