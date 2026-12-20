//! Unit tests for line_editor: wcwidth, ANSI key decoding, UTF-8 buffer, syntax highlight, and rendering.

use crate::line_editor::buffer::EditBuffer;
use crate::line_editor::highlight::highlight_line;
use crate::line_editor::render::{
    build_commit_frame, build_render_frame, split_multiline_prompt, FrameInput, RenderState,
};
use crate::line_editor::term::{key_to_bindkey_str, parse_key_event, KeyEvent};
use crate::line_editor::wcwidth::{
    char_display_width, last_line_visible_width, str_display_width, visible_width_ansi,
};
use crate::state::ShellState;

#[test]
fn wcwidth_ascii_cjk_combining_and_emoji() {
    assert_eq!(char_display_width('a'), 1);
    assert_eq!(char_display_width('中'), 2);
    assert_eq!(char_display_width('文'), 2);
    assert_eq!(char_display_width('\u{0301}'), 0);
    assert_eq!(char_display_width('🚀'), 2);
    assert_eq!(str_display_width("hi中文"), 6);
}

#[test]
fn visible_width_strips_csi_and_osc_escapes() {
    let prompt = "\x1b[1;34m#\x1b[0m \x1b[36mm\x1b[0m \x1b]0;title\x07$ ";
    assert_eq!(visible_width_ansi(prompt), 6);
    let multi = "\x1b[34m# m @ m\x1b[0m\n\x1b[31m$ \x1b[0m";
    assert_eq!(last_line_visible_width(multi), 2);
}

#[test]
fn parses_ascii_ctrl_alt_and_utf8_keys() {
    assert_eq!(parse_key_event(b"a", false), Some((KeyEvent::Char('a'), 1)));
    assert_eq!(parse_key_event(b"\r", false), Some((KeyEvent::Enter, 1)));
    assert_eq!(parse_key_event(b"\t", false), Some((KeyEvent::Tab, 1)));
    assert_eq!(
        parse_key_event(b"\x7f", false),
        Some((KeyEvent::Backspace, 1))
    );
    assert_eq!(
        parse_key_event(b"\x07", false),
        Some((KeyEvent::Ctrl('g'), 1))
    );
    assert_eq!(
        parse_key_event(b"\x12", false),
        Some((KeyEvent::Ctrl('r'), 1))
    );
    assert_eq!(
        parse_key_event(b"\x00", false),
        Some((KeyEvent::CtrlSpace, 1))
    );
    assert_eq!(
        parse_key_event(b"\x1bc", false),
        Some((KeyEvent::Alt('c'), 2))
    );
    assert_eq!(
        parse_key_event("中".as_bytes(), false),
        Some((KeyEvent::Char('中'), 3))
    );
    assert_eq!(parse_key_event(&"中".as_bytes()[..2], false), None);
}

#[test]
fn parses_csi_ss3_modifiers_and_bracketed_paste() {
    assert_eq!(parse_key_event(b"\x1b[A", false), Some((KeyEvent::Up, 3)));
    assert_eq!(parse_key_event(b"\x1b[B", false), Some((KeyEvent::Down, 3)));
    assert_eq!(
        parse_key_event(b"\x1b[C", false),
        Some((KeyEvent::Right, 3))
    );
    assert_eq!(parse_key_event(b"\x1b[D", false), Some((KeyEvent::Left, 3)));
    assert_eq!(
        parse_key_event(b"\x1b[Z", false),
        Some((KeyEvent::BackTab, 3))
    );
    assert_eq!(
        parse_key_event(b"\x1b[3~", false),
        Some((KeyEvent::Delete, 4))
    );
    assert_eq!(
        parse_key_event(b"\x1b[1;5C", false),
        Some((KeyEvent::CtrlRight, 6))
    );
    assert_eq!(
        parse_key_event(b"\x1b[1;5D", false),
        Some((KeyEvent::CtrlLeft, 6))
    );
    assert_eq!(parse_key_event(b"\x1bOH", false), Some((KeyEvent::Home, 3)));
    assert_eq!(parse_key_event(b"\x1bOF", false), Some((KeyEvent::End, 3)));
    let paste = b"\x1b[200~echo hi\x1b[201~";
    assert_eq!(
        parse_key_event(paste, false),
        Some((KeyEvent::Paste("echo hi".into()), paste.len()))
    );
}

#[test]
fn esc_waits_unless_flushed_and_bindkey_formatting() {
    assert_eq!(parse_key_event(b"\x1b", false), None);
    assert_eq!(parse_key_event(b"\x1b", true), Some((KeyEvent::Esc, 1)));
    assert_eq!(
        key_to_bindkey_str(&KeyEvent::Ctrl('g')).as_deref(),
        Some("^g")
    );
    assert_eq!(
        key_to_bindkey_str(&KeyEvent::Alt('c')).as_deref(),
        Some("\\ec")
    );
}

#[test]
fn buffer_utf8_edit_cursor_and_word_motions() {
    let mut b = EditBuffer::new();
    b.insert_str("echo 中文 test");
    assert_eq!(b.cursor(), b.text().len());
    b.move_word_left();
    assert_eq!(&b.text()[b.cursor()..], "test");
    b.move_word_left();
    assert_eq!(&b.text()[b.cursor()..], "中文 test");
    b.move_left();
    b.backspace();
    assert_eq!(b.text(), "ech 中文 test");
    b.move_end();
    b.move_left();
    b.delete_char();
    assert_eq!(b.text(), "ech 中文 tes");
}

#[test]
fn buffer_kill_ring_yank_and_undo() {
    let mut b = EditBuffer::new();
    b.insert_str("one two three");
    b.kill_word_back();
    assert_eq!(b.text(), "one two ");
    b.move_home();
    b.yank();
    assert_eq!(b.text(), "threeone two ");
    b.undo();
    assert_eq!(b.text(), "one two ");
    b.move_end();
    b.kill_to_start();
    assert_eq!(b.text(), "");
    b.yank();
    assert_eq!(b.text(), "one two ");
    b.move_home();
    b.kill_word_forward();
    assert_eq!(b.text(), " two ");
    b.kill_to_end();
    assert_eq!(b.text(), "");
}

#[test]
fn buffer_accepts_full_and_partial_autosuggestion() {
    let mut b = EditBuffer::new();
    b.insert_str("git ");
    b.accept_suggestion_word("commit --amend -m msg");
    assert_eq!(b.text(), "git commit");
    b.accept_suggestion_full(" --amend");
    assert_eq!(b.text(), "git commit --amend");
}

#[test]
fn syntax_highlighter_colors_valid_invalid_strings_flags_ops() {
    let st = ShellState::from_env("orsh".into(), vec![], true, false);
    let ok = highlight_line("echo -n 'hi' | no_such_cmd_xyz", &st);
    assert!(ok.contains("\x1b[32mecho"));
    assert!(ok.contains("\x1b[36m-n"));
    assert!(ok.contains("\x1b[33m'hi'"));
    assert!(ok.contains("\x1b[1;35m|"));
    assert!(ok.contains("\x1b[31mno_such_cmd_xyz"));
}

#[test]
fn syntax_highlighter_underlines_existing_paths_and_comments() {
    let st = ShellState::from_env("orsh".into(), vec![], true, false);
    let hl = highlight_line("echo /etc/hosts # note", &st);
    assert!(hl.contains("\x1b[4m/etc/hosts"));
    assert!(hl.contains("\x1b[90m# note"));
}

#[test]
fn renderer_produces_atomic_frame_with_ghost_menu_and_commit() {
    let (pre, last) = split_multiline_prompt("# m @ m\n$ ");
    assert_eq!((pre, last), ("# m @ m\n", "$ "));

    let mut b = EditBuffer::new();
    b.insert_str("git st");
    let mut rs = RenderState::default();
    let menu = vec!["status   stash".into()];
    let frame = build_render_frame(
        &FrameInput {
            prompt_last_line: "$ ",
            rprompt: Some("[ok]"),
            buffer: &b,
            highlighted: "git st",
            suggestion: Some("atus"),
            suggestion_style: None,
            menu_lines: &menu,
            cols: 80,
        },
        &mut rs,
    );
    let s = String::from_utf8(frame).unwrap();
    assert!(s.contains("\x1b[38;5;242matus\x1b[0m"));
    assert!(s.contains("[ok]"));
    assert!(s.contains("status   stash"));
    assert_eq!(rs.menu_rows, 1);

    let commit = build_commit_frame(
        &FrameInput {
            prompt_last_line: "$ ",
            rprompt: None,
            buffer: &b,
            highlighted: "git st",
            suggestion: None,
            suggestion_style: None,
            menu_lines: &[],
            cols: 80,
        },
        &mut rs,
    );
    let cs = String::from_utf8(commit).unwrap();
    assert!(cs.ends_with("\r\n"));
    assert_eq!(rs.menu_rows, 0);
}
