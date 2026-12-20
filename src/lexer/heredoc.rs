//! Here-document delimiter unquoting and body consumption helpers.

use crate::lexer::token::{IncompleteReason, LexError, Token, TokenKind};

/// Pending here-doc waiting for its body lines after the current newline.
#[derive(Debug, Clone)]
pub struct PendingHereDoc {
    pub token_index: usize,
    pub delimiter: String,
    pub strip_tabs: bool,
    pub quoted: bool,
}

/// Strips quotes/escapes from a here-doc delimiter word and reports whether any quoting occurred.
pub fn parse_heredoc_delimiter(raw: &str) -> (String, bool) {
    let mut out = String::with_capacity(raw.len());
    let mut quoted = false;
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                quoted = true;
                i += 1;
                if i < bytes.len() {
                    let ch = raw[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
            b'\'' => {
                quoted = true;
                i += 1;
                while i < bytes.len() && bytes[i] != b'\'' {
                    let ch = raw[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
            b'"' => {
                quoted = true;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        let next = bytes[i + 1];
                        if matches!(next, b'"' | b'\\' | b'$' | b'`' | b'\n') {
                            i += 1;
                        }
                    }
                    let ch = raw[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
            _ => {
                let ch = raw[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    (out, quoted)
}

/// Consumes pending here-doc bodies starting right after a newline at `*pos`.
/// When `allow_eof` is true (non-interactive scripts/`$(...)`), EOF delimits with a warning.
pub fn consume_pending_heredocs(
    src: &str,
    pos: &mut usize,
    line: &mut usize,
    pending: &mut Vec<PendingHereDoc>,
    tokens: &mut [Token],
    allow_eof: bool,
) -> Result<(), LexError> {
    let items = std::mem::take(pending);
    for item in items {
        let mut body = String::new();
        let mut closed = false;
        while *pos < src.len() {
            let line_start = *pos;
            let nl = src[*pos..].find('\n');
            let (raw_line, next_pos) = match nl {
                Some(rel) => (&src[line_start..line_start + rel], line_start + rel + 1),
                None => (&src[line_start..], src.len()),
            };
            *pos = next_pos;
            if nl.is_some() {
                *line += 1;
            }
            let cmp_line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            let stripped = if item.strip_tabs {
                cmp_line.trim_start_matches('\t')
            } else {
                cmp_line
            };
            if stripped == item.delimiter
                || (allow_eof
                    && nl.is_none()
                    && stripped.trim_end_matches([' ', '\t']) == item.delimiter)
            {
                closed = true;
                break;
            }
            let content_line = if item.strip_tabs {
                raw_line.trim_start_matches('\t')
            } else {
                raw_line
            };
            body.push_str(content_line);
            if nl.is_some() {
                body.push('\n');
            }
        }
        if !closed {
            if !allow_eof {
                return Err(LexError::Incomplete(IncompleteReason::HereDoc(
                    item.delimiter,
                )));
            }
            let _ = std::io::Write::write_fmt(
                &mut std::io::stderr(),
                format_args!(
                    "orsh: warning: here-document delimited by end-of-file (wanted `{}')\n",
                    item.delimiter
                ),
            );
        }
        if let Some(tok) = tokens.get_mut(item.token_index) {
            tok.kind = TokenKind::HereDocBody {
                content: body,
                quoted: item.quoted,
            };
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unquotes_heredoc_delimiters() {
        assert_eq!(parse_heredoc_delimiter("EOF"), ("EOF".into(), false));
        assert_eq!(parse_heredoc_delimiter("'EOF'"), ("EOF".into(), true));
        assert_eq!(parse_heredoc_delimiter("\"EOF\""), ("EOF".into(), true));
        assert_eq!(parse_heredoc_delimiter("\\EOF"), ("EOF".into(), true));
    }
}
