//! Additional unit tests for line_editor (wcwidth, escapes, buffer boundaries, highlight, render).

use crate::line_editor::buffer::EditBuffer;
use crate::line_editor::highlight::highlight_line;
use crate::line_editor::render::{
    build_render_frame, split_multiline_prompt, FrameInput, RenderState,
};
use crate::line_editor::term::{key_to_bindkey_str, parse_key_event, KeyEvent};
use crate::line_editor::wcwidth::{char_display_width, str_display_width, visible_width_ansi};
use crate::state::ShellState;

#[test]
fn wcwidth_control_and_zero_chars() {
    assert_eq!(char_display_width('\0'), 0);
    assert_eq!(char_display_width('\x1b'), 0);
    assert_eq!(char_display_width('\x7f'), 0);
}

#[test]
fn wcwidth_fullwidth_punctuation_and_hangul() {
    assert_eq!(char_display_width('！'), 2);
    assert_eq!(char_display_width('한'), 2);
    assert_eq!(char_display_width('あ'), 2);
}

#[test]
fn parses_home_end_tilde_variants_and_alt_arrows() {
    assert_eq!(
        parse_key_event(b"\x1b[1~", false),
        Some((KeyEvent::Home, 4))
    );
    assert_eq!(parse_key_event(b"\x1b[4~", false), Some((KeyEvent::End, 4)));
    assert_eq!(
        parse_key_event(b"\x1b[7~", false),
        Some((KeyEvent::Home, 4))
    );
    assert_eq!(parse_key_event(b"\x1b[8~", false), Some((KeyEvent::End, 4)));
    assert_eq!(
        parse_key_event(b"\x1b[1;3C", false),
        Some((KeyEvent::AltRight, 6))
    );
    assert_eq!(
        parse_key_event(b"\x1b[1;3D", false),
        Some((KeyEvent::AltLeft, 6))
    );
}

#[test]
fn parses_alt_backspace_and_ctrl_underscore() {
    assert_eq!(
        parse_key_event(b"\x1b\x7f", false),
        Some((KeyEvent::Alt('\x7f'), 2))
    );
    assert_eq!(
        parse_key_event(b"\x1f", false),
        Some((KeyEvent::Ctrl('_'), 1))
    );
}

#[test]
fn parses_incomplete_csi_and_paste_returns_none() {
    assert_eq!(parse_key_event(b"\x1b[1;5", false), None);
    assert_eq!(parse_key_event(b"\x1b[200~partial", false), None);
}

#[test]
fn parses_ss3_arrows_and_invalid_utf8_fallback() {
    assert_eq!(parse_key_event(b"\x1bOA", false), Some((KeyEvent::Up, 3)));
    assert_eq!(parse_key_event(b"\x1bOB", false), Some((KeyEvent::Down, 3)));
    assert_eq!(
        parse_key_event(b"\x1bOC", false),
        Some((KeyEvent::Right, 3))
    );
    assert_eq!(parse_key_event(b"\x1bOD", false), Some((KeyEvent::Left, 3)));
    assert_eq!(
        parse_key_event(&[0xFF], false),
        Some((KeyEvent::Char('\u{FFFD}'), 1))
    );
}

#[test]
fn buffer_replace_range_and_clear_and_bounds() {
    let mut b = EditBuffer::new();
    b.insert_str("git chek");
    b.replace_range(4, 8, "checkout");
    assert_eq!(b.text(), "git checkout");
    assert!(b.at_end());
    b.move_left();
    assert!(!b.at_end());
    b.clear();
    assert!(b.is_empty() && b.cursor() == 0);
}

#[test]
fn buffer_backspace_and_delete_at_boundaries_are_safe() {
    let mut b = EditBuffer::new();
    assert!(!b.backspace());
    assert!(!b.delete_char());
    b.insert_char('x');
    assert!(!b.delete_char());
    b.move_home();
    assert!(!b.backspace());
    assert!(b.delete_char());
    assert!(b.is_empty());
}

#[test]
fn buffer_word_motions_on_empty_and_punctuation() {
    let mut b = EditBuffer::new();
    b.move_word_left();
    b.move_word_right();
    assert_eq!(b.cursor(), 0);
    b.insert_str("  foo/bar  baz  ");
    b.move_word_left();
    assert_eq!(&b.text()[b.cursor()..], "baz  ");
    b.move_word_left();
    assert_eq!(&b.text()[b.cursor()..], "bar  baz  ");
    b.move_word_right();
    assert_eq!(&b.text()[b.cursor()..], "  baz  ");
}

#[test]
fn buffer_undo_empty_returns_false_and_set_text_moves_cursor() {
    let mut b = EditBuffer::new();
    assert!(!b.undo());
    b.set_text("hello".into());
    assert_eq!(b.cursor(), 5);
    assert!(b.undo());
    assert_eq!(b.text(), "");
}

#[test]
fn buffer_suggestion_partial_accept_handles_leading_spaces() {
    let mut b = EditBuffer::new();
    b.insert_str("ssh");
    b.accept_suggestion_word(" root@node03");
    assert_eq!(b.text(), "ssh root");
}

#[test]
fn highlight_handles_empty_env_assign_and_alias() {
    let mut st = ShellState::from_env("orsh".into(), vec![], true, false);
    st.aliases.insert("gst".into(), "git status".into());
    assert_eq!(highlight_line("", &st), "");
    let hl = highlight_line("FOO=1 gst --short", &st);
    assert!(hl.contains("\x1b[36mFOO=1"));
    assert!(hl.contains("\x1b[32mgst"));
    assert!(hl.contains("\x1b[36m--short"));
}

#[test]
fn highlight_recognizes_functions_and_keywords_and_double_quotes() {
    let mut st = ShellState::from_env("orsh".into(), vec![], true, false);
    st.functions.insert(
        "myfn".into(),
        std::sync::Arc::new(crate::ast::Command::Simple(crate::ast::SimpleCommand {
            assigns: vec![],
            words: vec!["true".into()],
            redirs: vec![],
            line: 1,
        })),
    );
    let hl = highlight_line("if myfn \"hello\"; then echo ok; fi", &st);
    assert!(hl.contains("\x1b[32mif"));
    assert!(hl.contains("\x1b[32mmyfn"));
    assert!(hl.contains("\x1b[33m\"hello\""));
}

#[test]
fn highlight_preserves_visible_width_exactly() {
    let st = ShellState::from_env("orsh".into(), vec![], true, false);
    let raw = "echo '中文' -n | grep x # cmt";
    let hl = highlight_line(raw, &st);
    assert_eq!(visible_width_ansi(&hl), str_display_width(raw));
}

#[test]
fn renderer_handles_soft_wrapping_and_cursor_mid_buffer() {
    let mut b = EditBuffer::new();
    b.insert_str("0123456789abcdef");
    b.move_home();
    b.move_right();
    let mut rs = RenderState::default();
    let frame = build_render_frame(
        &FrameInput {
            prompt_last_line: "$ ",
            rprompt: None,
            buffer: &b,
            highlighted: b.text(),
            suggestion: Some("ignored_mid_cursor"),
            suggestion_style: None,
            menu_lines: &[],
            cols: 10,
        },
        &mut rs,
    );
    let s = String::from_utf8(frame).unwrap();
    assert!(!s.contains("ignored_mid_cursor"));
    assert_eq!(rs.cursor_row_from_prompt_last, 0);
    assert!(s.contains("\x1b[1A"));
}

#[test]
fn renderer_handles_single_line_prompt_split() {
    assert_eq!(split_multiline_prompt("$ "), ("", "$ "));
}

#[test]
fn renderer_omits_rprompt_when_line_is_too_narrow() {
    let mut b = EditBuffer::new();
    b.insert_str("1234567890");
    let mut rs = RenderState::default();
    let frame = build_render_frame(
        &FrameInput {
            prompt_last_line: "$ ",
            rprompt: Some("[RIGHT]"),
            buffer: &b,
            highlighted: b.text(),
            suggestion: None,
            suggestion_style: None,
            menu_lines: &[],
            cols: 15,
        },
        &mut rs,
    );
    assert!(!String::from_utf8(frame).unwrap().contains("[RIGHT]"));
}

#[test]
fn renderer_uses_custom_autosuggest_highlight_style() {
    let mut b = EditBuffer::new();
    b.insert_str("ls");
    let mut rs = RenderState::default();
    let frame = build_render_frame(
        &FrameInput {
            prompt_last_line: "$ ",
            rprompt: None,
            buffer: &b,
            highlighted: "ls",
            suggestion: Some(" -la"),
            suggestion_style: Some("\x1b[90m"),
            menu_lines: &[],
            cols: 80,
        },
        &mut rs,
    );
    assert!(String::from_utf8(frame)
        .unwrap()
        .contains("\x1b[90m -la\x1b[0m"));
}

#[test]
fn bindkey_str_returns_none_for_plain_chars() {
    assert_eq!(key_to_bindkey_str(&KeyEvent::Char('a')), None);
    assert_eq!(key_to_bindkey_str(&KeyEvent::Enter), None);
}
