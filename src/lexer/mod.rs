//! Bash-aligned lexer public API and unit tests.

pub mod alias;
pub mod heredoc;
pub mod scan;
pub mod subscan;
pub mod token;

use std::collections::HashMap;

pub use token::{IncompleteReason, LexError, RedirOp, Span, Token, TokenKind};

/// Tokenizes `input` without alias expansion.
pub fn tokenize(input: &str) -> Result<Vec<Token>, LexError> {
    scan::scan_tokens(input)
}

/// Tokenizes `input` and expands command-position aliases.
pub fn tokenize_with_aliases(
    input: &str,
    aliases: &HashMap<String, String>,
) -> Result<Vec<Token>, LexError> {
    let tokens = scan::scan_tokens(input)?;
    alias::expand_aliases(tokens, aliases)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(input: &str) -> Vec<TokenKind> {
        tokenize(input)
            .expect("tokenize")
            .into_iter()
            .map(|t| t.kind)
            .collect()
    }

    #[test]
    fn lexes_simple_words_and_quotes() {
        let k = kinds("echo 'a b' \"c $d\" $'e\\nf'");
        assert_eq!(
            k,
            vec![
                TokenKind::Word("echo".into()),
                TokenKind::Word("'a b'".into()),
                TokenKind::Word("\"c $d\"".into()),
                TokenKind::Word("$'e\\nf'".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_operators_and_redirs() {
        let k = kinds("cmd 2>&1 |& grep foo && cat <<< 'hi' &>> out.log");
        assert_eq!(
            k,
            vec![
                TokenKind::Word("cmd".into()),
                TokenKind::IoNumber(2),
                TokenKind::Redir(RedirOp::DupOut),
                TokenKind::Word("1".into()),
                TokenKind::PipeAnd,
                TokenKind::Word("grep".into()),
                TokenKind::Word("foo".into()),
                TokenKind::AndIf,
                TokenKind::Word("cat".into()),
                TokenKind::Redir(RedirOp::HereString),
                TokenKind::Word("'hi'".into()),
                TokenKind::Redir(RedirOp::BothAppend),
                TokenKind::Word("out.log".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn distinguishes_io_number_from_argument() {
        let k = kinds("echo 2 >file");
        assert_eq!(
            k,
            vec![
                TokenKind::Word("echo".into()),
                TokenKind::Word("2".into()),
                TokenKind::Redir(RedirOp::Output),
                TokenKind::Word("file".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_io_varname_redirection() {
        let k = kinds("exec {fd}>/tmp/x");
        assert_eq!(
            k,
            vec![
                TokenKind::Word("exec".into()),
                TokenKind::IoVarName("fd".into()),
                TokenKind::Redir(RedirOp::Output),
                TokenKind::Word("/tmp/x".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_heredoc_and_strip_tabs() {
        let src = "cat <<- 'END'\n\thello\n\t\tworld\n\tEND\necho ok";
        let k = kinds(src);
        assert_eq!(
            k[0..5],
            [
                TokenKind::Word("cat".into()),
                TokenKind::Redir(RedirOp::HereDoc { strip_tabs: true }),
                TokenKind::Word("'END'".into()),
                TokenKind::HereDocBody {
                    content: "hello\nworld\n".into(),
                    quoted: true,
                },
                TokenKind::Newline,
            ]
        );
        assert_eq!(k[5], TokenKind::Word("echo".into()));
    }

    #[test]
    fn lexes_multiple_heredocs_on_same_line() {
        let src = "cat <<A; cat <<B\nfirst\nA\nsecond\nB\n";
        let k = kinds(src);
        let bodies: Vec<&str> = k
            .iter()
            .filter_map(|t| match t {
                TokenKind::HereDocBody { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(bodies, vec!["first\n", "second\n"]);
    }

    #[test]
    fn lexes_process_substitution_as_word() {
        let k = kinds("source <(\"$HOME/.fzf/bin/fzf\" --zsh)");
        assert_eq!(
            k,
            vec![
                TokenKind::Word("source".into()),
                TokenKind::Word("<(\"$HOME/.fzf/bin/fzf\" --zsh)".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_arith_cmd_vs_nested_subshells() {
        let k1 = kinds("while (( i < 10 )); do (( i++ )); done");
        assert_eq!(k1[1], TokenKind::ArithCmd(" i < 10 ".into()));
        assert_eq!(k1[4], TokenKind::ArithCmd(" i++ ".into()));

        let k2 = kinds("((echo a); (echo b))");
        assert_eq!(k2[0], TokenKind::LParen);
        assert_eq!(k2[1], TokenKind::LParen);
    }

    #[test]
    fn lexes_nested_cmd_subst_and_case() {
        let k = kinds("x=$(case $a in foo) echo 1;; esac)");
        assert_eq!(
            k,
            vec![
                TokenKind::Word("x=$(case $a in foo) echo 1;; esac)".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn detects_incomplete_inputs() {
        assert_eq!(
            tokenize("echo 'unclosed"),
            Err(LexError::Incomplete(IncompleteReason::SingleQuote))
        );
        assert_eq!(
            tokenize("echo \"unclosed"),
            Err(LexError::Incomplete(IncompleteReason::DoubleQuote))
        );
        assert_eq!(
            tokenize("echo $(ls"),
            Err(LexError::Incomplete(IncompleteReason::CommandSubst))
        );
        assert_eq!(
            tokenize("echo ${foo"),
            Err(LexError::Incomplete(IncompleteReason::ParamBrace))
        );
        assert_eq!(
            tokenize("cat <<EOF\nhello"),
            Err(LexError::Incomplete(IncompleteReason::HereDoc(
                "EOF".into()
            )))
        );
        assert_eq!(
            tokenize("echo hi\\"),
            Err(LexError::Incomplete(IncompleteReason::TrailingBackslash))
        );
    }

    #[test]
    fn handles_line_continuation_and_comments() {
        let k = kinds("echo foo\\\nbar # comment here\necho baz");
        assert_eq!(
            k,
            vec![
                TokenKind::Word("echo".into()),
                TokenKind::Word("foobar".into()),
                TokenKind::Newline,
                TokenKind::Word("echo".into()),
                TokenKind::Word("baz".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn expands_aliases_with_chaining_and_recursion_guard() {
        let mut aliases = HashMap::new();
        aliases.insert("ll".into(), "ls -la".into());
        aliases.insert("sudo".into(), "sudo ".into());
        aliases.insert("ls".into(), "ls --color=auto".into());
        let toks = tokenize_with_aliases("sudo ll /tmp", &aliases).expect("alias");
        let words: Vec<&str> = toks.iter().filter_map(|t| t.kind.as_word()).collect();
        assert_eq!(words, vec!["sudo", "ls", "--color=auto", "-la", "/tmp"]);
    }

    #[test]
    fn lexes_array_assignment_tokens() {
        let k = kinds("path=(\"$HOME/.fzf/bin\" $path)");
        assert_eq!(
            k,
            vec![
                TokenKind::Word("path=".into()),
                TokenKind::LParen,
                TokenKind::Word("\"$HOME/.fzf/bin\"".into()),
                TokenKind::Word("$path".into()),
                TokenKind::RParen,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_extglob_patterns_as_single_words() {
        let k = kinds("ls @(foo|bar) !(*.o) +(a|b)");
        assert_eq!(
            k,
            vec![
                TokenKind::Word("ls".into()),
                TokenKind::Word("@(foo|bar)".into()),
                TokenKind::Word("!(*.o)".into()),
                TokenKind::Word("+(a|b)".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_mid_word_hash_not_as_comment() {
        let k = kinds("echo foo#bar # real comment");
        assert_eq!(
            k,
            vec![
                TokenKind::Word("echo".into()),
                TokenKind::Word("foo#bar".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_nested_arith_and_param_braces() {
        let k = kinds("echo $(( (a + b) * 3 )) ${foo:-\"a } b\"}");
        assert_eq!(
            k,
            vec![
                TokenKind::Word("echo".into()),
                TokenKind::Word("$(( (a + b) * 3 ))".into()),
                TokenKind::Word("${foo:-\"a } b\"}".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_backticks_and_utf8_words() {
        let k = kinds("echo `uname -s` 中文测试");
        assert_eq!(
            k,
            vec![
                TokenKind::Word("echo".into()),
                TokenKind::Word("`uname -s`".into()),
                TokenKind::Word("中文测试".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_case_terminators() {
        let k = kinds("case x in a) echo 1;; b) echo 2;& c) echo 3;;& esac");
        assert!(k.contains(&TokenKind::DSemi));
        assert!(k.contains(&TokenKind::SemiAnd));
        assert!(k.contains(&TokenKind::DSemiAnd));
    }

    #[test]
    fn lexes_redirection_variants() {
        let k = kinds("a <in >out >>app >|clob <>rw <&3 >&4 &>both &>>both2");
        let ops: Vec<RedirOp> = k
            .into_iter()
            .filter_map(|t| match t {
                TokenKind::Redir(op) => Some(op),
                _ => None,
            })
            .collect();
        assert_eq!(
            ops,
            vec![
                RedirOp::Input,
                RedirOp::Output,
                RedirOp::Append,
                RedirOp::Clobber,
                RedirOp::ReadWrite,
                RedirOp::DupIn,
                RedirOp::DupOut,
                RedirOp::BothOut,
                RedirOp::BothAppend,
            ]
        );
    }

    #[test]
    fn alias_expansion_ignores_non_command_position_and_cycles() {
        let mut aliases = HashMap::new();
        aliases.insert("a".into(), "b".into());
        aliases.insert("b".into(), "a".into());
        let toks = tokenize_with_aliases("a a", &aliases).expect("cycle safe");
        let words: Vec<&str> = toks.iter().filter_map(|t| t.kind.as_word()).collect();
        assert_eq!(words, vec!["a", "a"]);
    }

    #[test]
    fn alias_expansion_after_assignment_and_pipe() {
        let mut aliases = HashMap::new();
        aliases.insert("gst".into(), "git status".into());
        let toks = tokenize_with_aliases("FOO=1 gst | gst", &aliases).expect("expand");
        let words: Vec<&str> = toks.iter().filter_map(|t| t.kind.as_word()).collect();
        assert_eq!(words, vec!["FOO=1", "git", "status", "git", "status"]);
    }

    #[test]
    fn detects_incomplete_ansi_c_backtick_and_arith() {
        assert_eq!(
            tokenize("echo $'abc"),
            Err(LexError::Incomplete(IncompleteReason::AnsiCQuote))
        );
        assert_eq!(
            tokenize("echo `uname"),
            Err(LexError::Incomplete(IncompleteReason::Backtick))
        );
        assert_eq!(
            tokenize("(( x + 1"),
            Err(LexError::Incomplete(IncompleteReason::ArithExpr))
        );
        assert_eq!(
            tokenize("cat <(ls"),
            Err(LexError::Incomplete(IncompleteReason::ProcSubst))
        );
    }

    #[test]
    fn lexes_for_c_style_arith_header() {
        let k = kinds("for ((i=0; i<10; i++)); do echo $i; done");
        assert_eq!(k[0], TokenKind::Word("for".into()));
        assert_eq!(k[1], TokenKind::ArithCmd("i=0; i<10; i++".into()));
    }

    #[test]
    fn lexes_function_definition_tokens() {
        let k = kinds("xconsoler_invoke() { zle -I; xconsoler --summon \"$@\" </dev/tty; }");
        assert_eq!(k[0], TokenKind::Word("xconsoler_invoke".into()));
        assert_eq!(k[1], TokenKind::LParen);
        assert_eq!(k[2], TokenKind::RParen);
        assert_eq!(k[3], TokenKind::Word("{".into()));
    }
}
