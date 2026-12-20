//! Pure-Rust zero-fork `fzf` extended-search parser & v2-style fuzzy scorer.
//!
//! Supports space-separated multi-term AND queries with smart-case matching:
//! `term` (fuzzy), `'term` (exact substring), `^term` (prefix), `term$` (suffix),
//! `^term$` (exact full), and `!` negation (`!term`, `!'term`, `!^term`, `!term$`).

/// Kind of a single parsed extended-search query term.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermKind {
    Fuzzy,
    ExactSub,
    Prefix,
    Suffix,
    ExactFull,
}

/// Pre-compiled query term for fast repeated candidate evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchTerm {
    pub kind: TermKind,
    pub negated: bool,
    pub case_sensitive: bool,
    pub pattern: String,
    pub lower_bytes: Vec<u8>,
    pub is_ascii: bool,
}

/// Score and sorted character match positions for a candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchScore {
    pub score: i32,
    pub positions: Vec<usize>,
}

/// Ranked candidate result referencing the original candidate slice index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankedMatch {
    pub index: usize,
    pub score: i32,
    pub positions: Vec<usize>,
}

/// Parses an fzf extended-search query into space-separated AND terms.
pub fn parse_query(raw: &str) -> Vec<SearchTerm> {
    raw.split_ascii_whitespace()
        .filter_map(parse_single_term)
        .collect()
}

fn parse_single_term(tok: &str) -> Option<SearchTerm> {
    if tok.is_empty() {
        return None;
    }
    let (negated, rest) = match tok.strip_prefix('!') {
        Some(r) if !r.is_empty() => (true, r),
        _ => (false, tok),
    };
    let (kind, pat) = if let Some(p) = rest.strip_prefix('\'') {
        (TermKind::ExactSub, p)
    } else if rest.len() >= 2 && rest.starts_with('^') && rest.ends_with('$') {
        (TermKind::ExactFull, &rest[1..rest.len() - 1])
    } else if let Some(p) = rest.strip_prefix('^') {
        (TermKind::Prefix, p)
    } else if let Some(p) = rest.strip_suffix('$') {
        (TermKind::Suffix, p)
    } else if negated {
        (TermKind::ExactSub, rest)
    } else {
        (TermKind::Fuzzy, rest)
    };
    if pat.is_empty() {
        return None;
    }
    let case_sensitive = pat.chars().any(char::is_uppercase);
    let is_ascii = pat.is_ascii();
    let lower_bytes = if is_ascii {
        pat.bytes().map(|b| b.to_ascii_lowercase()).collect()
    } else {
        Vec::new()
    };
    Some(SearchTerm {
        kind,
        negated,
        case_sensitive,
        pattern: pat.to_owned(),
        lower_bytes,
        is_ascii,
    })
}

/// Evaluates `candidate` against all pre-parsed `terms` (logical AND).
pub fn score_candidate(candidate: &str, terms: &[SearchTerm]) -> Option<MatchScore> {
    if terms.is_empty() {
        return Some(MatchScore {
            score: 0,
            positions: Vec::new(),
        });
    }
    let cand_ascii = candidate.is_ascii();
    let mut total_score: i32 = 0;
    let mut all_positions: Vec<usize> = Vec::new();
    let mut multi = false;

    for term in terms {
        let matched = if cand_ascii && term.is_ascii {
            match_ascii_term(candidate.as_bytes(), term)
        } else {
            match_unicode_term(candidate, term)
        };
        if term.negated {
            if matched.is_some() {
                return None;
            }
            continue;
        }
        let m = matched?;
        total_score = total_score.saturating_add(m.score);
        if all_positions.is_empty() {
            all_positions = m.positions;
        } else {
            multi = true;
            all_positions.extend(m.positions);
        }
    }
    if multi {
        all_positions.sort_unstable();
        all_positions.dedup();
    }
    Some(MatchScore {
        score: total_score,
        positions: all_positions,
    })
}

/// Filters and ranks `candidates` against `query`.
///
/// When `preserve_order_tiebreak` is true (e.g. history), equal scores keep earlier indices first.
pub fn filter_and_rank(
    candidates: &[String],
    query: &str,
    preserve_order_tiebreak: bool,
) -> Vec<RankedMatch> {
    let terms = parse_query(query);
    if terms.is_empty() {
        return (0..candidates.len())
            .map(|index| RankedMatch {
                index,
                score: 0,
                positions: Vec::new(),
            })
            .collect();
    }
    let mut ranked: Vec<RankedMatch> = candidates
        .iter()
        .enumerate()
        .filter_map(|(index, cand)| {
            score_candidate(cand, &terms).map(|m| RankedMatch {
                index,
                score: m.score,
                positions: m.positions,
            })
        })
        .collect();

    ranked.sort_unstable_by(|a, b| {
        b.score.cmp(&a.score).then_with(|| {
            if preserve_order_tiebreak {
                a.index.cmp(&b.index)
            } else {
                candidates[a.index]
                    .len()
                    .cmp(&candidates[b.index].len())
                    .then_with(|| a.index.cmp(&b.index))
            }
        })
    });
    ranked
}

#[inline]
fn eq_byte(cand_b: u8, pat_b: u8, cs: bool) -> bool {
    (if cs {
        cand_b
    } else {
        cand_b.to_ascii_lowercase()
    }) == pat_b
}

#[inline]
fn slice_eq_ascii(slice: &[u8], pat: &[u8], cs: bool) -> bool {
    slice.len() == pat.len() && slice.iter().zip(pat).all(|(&a, &b)| eq_byte(a, b, cs))
}

fn finish_span(hay: &[u8], start: usize, len: usize, bonus: i32, negated: bool) -> MatchScore {
    let positions: Vec<usize> = if negated {
        Vec::new()
    } else {
        (start..start + len).collect()
    };
    let score = if negated {
        0
    } else {
        score_ascii_positions(hay, &positions) + bonus
    };
    MatchScore { score, positions }
}

fn match_ascii_term(hay: &[u8], term: &SearchTerm) -> Option<MatchScore> {
    let pat = if term.case_sensitive {
        term.pattern.as_bytes()
    } else {
        term.lower_bytes.as_slice()
    };
    let plen = pat.len();
    if plen == 0 || plen > hay.len() {
        return None;
    }
    match term.kind {
        TermKind::ExactFull => slice_eq_ascii(hay, pat, term.case_sensitive)
            .then(|| finish_span(hay, 0, plen, 64, term.negated)),
        TermKind::Prefix => slice_eq_ascii(&hay[..plen], pat, term.case_sensitive)
            .then(|| finish_span(hay, 0, plen, 32, term.negated)),
        TermKind::Suffix => {
            let s = hay.len() - plen;
            slice_eq_ascii(&hay[s..], pat, term.case_sensitive)
                .then(|| finish_span(hay, s, plen, 24, term.negated))
        }
        TermKind::ExactSub => {
            let s = find_ascii_sub(hay, pat, term.case_sensitive)?;
            Some(finish_span(hay, s, plen, 16, term.negated))
        }
        TermKind::Fuzzy => fuzzy_ascii(hay, pat, term.case_sensitive, term.negated),
    }
}

fn find_ascii_sub(hay: &[u8], pat: &[u8], cs: bool) -> Option<usize> {
    let plen = pat.len();
    let mut best: Option<(i32, usize)> = None;
    for start in 0..=(hay.len() - plen) {
        if eq_byte(hay[start], pat[0], cs) && slice_eq_ascii(&hay[start..start + plen], pat, cs) {
            let bonus = boundary_bonus_ascii(hay, start);
            if best.is_none_or(|(b, _)| bonus > b) {
                best = Some((bonus, start));
                if bonus >= 16 {
                    break;
                }
            }
        }
    }
    best.map(|(_, idx)| idx)
}

fn tighten_backward_ascii(hay: &[u8], pat: &[u8], end_idx: usize, cs: bool) -> Option<Vec<usize>> {
    let mut pos = vec![0usize; pat.len()];
    let mut p = pat.len();
    let mut hi = end_idx + 1;
    while p > 0 && hi > 0 {
        hi -= 1;
        if eq_byte(hay[hi], pat[p - 1], cs) {
            p -= 1;
            pos[p] = hi;
        }
    }
    (p == 0).then_some(pos)
}

/// Fast O(N) forward-then-backward tightest-span ASCII fuzzy matcher.
fn fuzzy_ascii(hay: &[u8], pat: &[u8], cs: bool, negated: bool) -> Option<MatchScore> {
    let mut pi = 0usize;
    let mut end_idx = 0usize;
    for (hi, &hb) in hay.iter().enumerate() {
        if eq_byte(hb, pat[pi], cs) {
            pi += 1;
            if pi == pat.len() {
                end_idx = hi;
                break;
            }
        }
    }
    if pi < pat.len() {
        return None;
    }
    if negated {
        return Some(MatchScore {
            score: 0,
            positions: Vec::new(),
        });
    }
    let mut best_pos = tighten_backward_ascii(hay, pat, end_idx, cs)?;
    let mut best_score = score_ascii_positions(hay, &best_pos);
    if let Some(last_hi) = hay
        .iter()
        .rposition(|&b| eq_byte(b, pat[pat.len() - 1], cs))
    {
        if last_hi > end_idx {
            if let Some(alt_pos) = tighten_backward_ascii(hay, pat, last_hi, cs) {
                let alt_score = score_ascii_positions(hay, &alt_pos);
                if alt_score > best_score {
                    best_score = alt_score;
                    best_pos = alt_pos;
                }
            }
        }
    }
    Some(MatchScore {
        score: best_score,
        positions: best_pos,
    })
}

fn boundary_bonus_ascii(hay: &[u8], idx: usize) -> i32 {
    if idx == 0 {
        return 16;
    }
    match hay[idx - 1] {
        b'/' => 14,
        b' ' | b'\t' | b'-' | b'_' | b'.' | b':' | b'=' | b'\\' => 12,
        prev if prev.is_ascii_lowercase() && hay[idx].is_ascii_uppercase() => 10,
        _ => 0,
    }
}

fn score_ascii_positions(hay: &[u8], positions: &[usize]) -> i32 {
    let mut score: i32 = 0;
    let mut prev: Option<usize> = None;
    let mut consecutive = 0i32;
    for &idx in positions {
        score += 16 + boundary_bonus_ascii(hay, idx);
        if let Some(p) = prev {
            if idx == p + 1 {
                consecutive += 1;
                score += 15 + consecutive.min(6) * 2;
            } else {
                consecutive = 0;
                score -= 3 + ((idx - p - 1) as i32 - 1).min(20);
            }
        }
        prev = Some(idx);
    }
    score
}

fn match_unicode_term(candidate: &str, term: &SearchTerm) -> Option<MatchScore> {
    let fold = |s: &str| -> Vec<char> {
        if term.case_sensitive {
            s.chars().collect()
        } else {
            s.chars()
                .map(|c| c.to_lowercase().next().unwrap_or(c))
                .collect()
        }
    };
    let hay = fold(candidate);
    let pat = fold(&term.pattern);
    let plen = pat.len();
    if plen == 0 || plen > hay.len() {
        return None;
    }
    let positions: Vec<usize> = match term.kind {
        TermKind::ExactFull => (hay == pat).then(|| (0..plen).collect())?,
        TermKind::Prefix => hay.starts_with(&pat).then(|| (0..plen).collect())?,
        TermKind::Suffix => hay
            .ends_with(&pat)
            .then(|| (hay.len() - plen..hay.len()).collect())?,
        TermKind::ExactSub => {
            let s = hay.windows(plen).position(|w| w == pat.as_slice())?;
            (s..s + plen).collect()
        }
        TermKind::Fuzzy => {
            let mut pi = 0usize;
            let end_idx = hay.iter().position(|&ch| {
                if ch == pat[pi] {
                    pi += 1;
                    pi == plen
                } else {
                    false
                }
            })?;
            let (mut pos, mut p, mut hi) = (vec![0usize; plen], plen, end_idx + 1);
            while p > 0 && hi > 0 {
                hi -= 1;
                if hay[hi] == pat[p - 1] {
                    p -= 1;
                    pos[p] = hi;
                }
            }
            pos
        }
    };
    Some(MatchScore {
        score: (positions.len() as i32) * 16,
        positions,
    })
}
