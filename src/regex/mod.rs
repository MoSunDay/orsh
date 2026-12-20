//! Zero-dependency linear-time PikeVM POSIX ERE matcher supporting `BASH_REMATCH` captures.

pub mod ast;
pub mod compile;
#[cfg(test)]
mod tests;

use ast::{ClassAtom, CompiledRegex, Inst, PosixClass};
use compile::compile_ere;

/// Matches `pattern` anywhere inside `text` (like Bash `[[ text =~ pattern ]]`),
/// returning `Some(captures)` where `captures[0]` is the full match and `captures[1..]` are groups.
pub fn regex_search(
    pattern: &str,
    text: &str,
    ignore_case: bool,
) -> Result<Option<Vec<String>>, String> {
    let prog = compile_ere(pattern, ignore_case)?;
    Ok(exec_pike_vm(&prog, text))
}

#[derive(Clone)]
struct Thread {
    pc: usize,
    slots: Vec<Option<usize>>,
}

fn exec_pike_vm(prog: &CompiledRegex, text: &str) -> Option<Vec<String>> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let num_slots = prog.num_groups * 2;
    let num_insts = prog.insts.len();

    // Try each starting byte position leftmost-first (Bash/POSIX ERE leftmost semantics).
    for start_idx in 0..=chars.len() {
        let mut curr: Vec<Thread> = Vec::new();
        let mut next: Vec<Thread> = Vec::new();
        let mut visited = vec![false; num_insts];
        let mut best: Option<Vec<Option<usize>>> = None;

        let byte_pos = chars.get(start_idx).map(|(b, _)| *b).unwrap_or(text.len());
        add_thread(
            prog,
            &mut curr,
            &mut visited,
            Thread {
                pc: 0,
                slots: vec![None; num_slots],
            },
            byte_pos,
            text.len(),
        );

        let mut i = start_idx;
        loop {
            let cur_byte = chars.get(i).map(|(b, _)| *b).unwrap_or(text.len());
            let cur_char = chars.get(i).map(|(_, c)| *c);
            let next_byte = chars.get(i + 1).map(|(b, _)| *b).unwrap_or(text.len());

            visited.fill(false);
            next.clear();

            for th in curr.drain(..) {
                match &prog.insts[th.pc] {
                    Inst::Match => {
                        // Keep highest-priority match; greedy threads stay alive earlier in `curr`.
                        best = Some(th.slots);
                        break;
                    }
                    Inst::Char(expected) => {
                        if let Some(ch) = cur_char {
                            if char_eq(ch, *expected, prog.ignore_case) {
                                add_thread(
                                    prog,
                                    &mut next,
                                    &mut visited,
                                    Thread {
                                        pc: th.pc + 1,
                                        slots: th.slots,
                                    },
                                    next_byte,
                                    text.len(),
                                );
                            }
                        }
                    }
                    Inst::Any => {
                        if cur_char.is_some() {
                            add_thread(
                                prog,
                                &mut next,
                                &mut visited,
                                Thread {
                                    pc: th.pc + 1,
                                    slots: th.slots,
                                },
                                next_byte,
                                text.len(),
                            );
                        }
                    }
                    Inst::Class { negated, atoms } => {
                        if let Some(ch) = cur_char {
                            let hit = class_matches(ch, atoms, prog.ignore_case);
                            if hit ^ *negated {
                                add_thread(
                                    prog,
                                    &mut next,
                                    &mut visited,
                                    Thread {
                                        pc: th.pc + 1,
                                        slots: th.slots,
                                    },
                                    next_byte,
                                    text.len(),
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }

            if next.is_empty() || cur_char.is_none() {
                break;
            }
            let _ = cur_byte;
            std::mem::swap(&mut curr, &mut next);
            i += 1;
        }

        if let Some(slots) = best {
            let mut groups = Vec::with_capacity(prog.num_groups);
            for g in 0..prog.num_groups {
                let s = match (slots[g * 2], slots[g * 2 + 1]) {
                    (Some(a), Some(b)) if a <= b => text[a..b].to_owned(),
                    _ => String::new(),
                };
                groups.push(s);
            }
            return Some(groups);
        }
    }
    None
}

fn add_thread(
    prog: &CompiledRegex,
    list: &mut Vec<Thread>,
    visited: &mut [bool],
    mut th: Thread,
    byte_pos: usize,
    text_len: usize,
) {
    if visited[th.pc] {
        return;
    }
    visited[th.pc] = true;
    match prog.insts[th.pc] {
        Inst::Jmp(target) => {
            th.pc = target;
            add_thread(prog, list, visited, th, byte_pos, text_len);
        }
        Inst::Split(a, b) => {
            let th_b = Thread {
                pc: b,
                slots: th.slots.clone(),
            };
            th.pc = a;
            add_thread(prog, list, visited, th, byte_pos, text_len);
            add_thread(prog, list, visited, th_b, byte_pos, text_len);
        }
        Inst::Save(slot) => {
            if slot < th.slots.len() {
                th.slots[slot] = Some(byte_pos);
            }
            th.pc += 1;
            add_thread(prog, list, visited, th, byte_pos, text_len);
        }
        Inst::AnchorStart => {
            if byte_pos == 0 {
                th.pc += 1;
                add_thread(prog, list, visited, th, byte_pos, text_len);
            }
        }
        Inst::AnchorEnd => {
            if byte_pos == text_len {
                th.pc += 1;
                add_thread(prog, list, visited, th, byte_pos, text_len);
            }
        }
        _ => list.push(th),
    }
}

fn char_eq(a: char, b: char, ignore_case: bool) -> bool {
    if !ignore_case {
        a == b
    } else {
        a.eq_ignore_ascii_case(&b)
    }
}

fn class_matches(ch: char, atoms: &[ClassAtom], ignore_case: bool) -> bool {
    for atom in atoms {
        let ok = match atom {
            ClassAtom::Single(c) => char_eq(ch, *c, ignore_case),
            ClassAtom::Range(lo, hi) => {
                if ignore_case {
                    let c = ch.to_ascii_lowercase();
                    c >= lo.to_ascii_lowercase() && c <= hi.to_ascii_lowercase()
                } else {
                    ch >= *lo && ch <= *hi
                }
            }
            ClassAtom::Posix(pc) => match pc {
                PosixClass::Alnum => ch.is_ascii_alphanumeric(),
                PosixClass::Alpha => ch.is_ascii_alphabetic(),
                PosixClass::Blank => ch == ' ' || ch == '\t',
                PosixClass::Cntrl => ch.is_ascii_control(),
                PosixClass::Digit => ch.is_ascii_digit(),
                PosixClass::Graph => ch.is_ascii_graphic(),
                PosixClass::Lower => {
                    if ignore_case {
                        ch.is_ascii_alphabetic()
                    } else {
                        ch.is_ascii_lowercase()
                    }
                }
                PosixClass::Print => ch.is_ascii_graphic() || ch == ' ',
                PosixClass::Punct => ch.is_ascii_punctuation(),
                PosixClass::Space => ch.is_ascii_whitespace(),
                PosixClass::Upper => {
                    if ignore_case {
                        ch.is_ascii_alphabetic()
                    } else {
                        ch.is_ascii_uppercase()
                    }
                }
                PosixClass::XDigit => ch.is_ascii_hexdigit(),
                PosixClass::Word => ch.is_ascii_alphanumeric() || ch == '_',
            },
        };
        if ok {
            return true;
        }
    }
    false
}
