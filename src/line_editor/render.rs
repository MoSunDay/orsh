//! Flicker-free single-write ANSI frame renderer for multi-line prompts, soft-wrapped UTF-8/CJK
//! command buffers, ghost autosuggestions, `$RPROMPT`, and interactive completion menus.

use std::fmt::Write as _;

use crate::line_editor::buffer::EditBuffer;
use crate::line_editor::wcwidth::{last_line_visible_width, str_display_width, visible_width_ansi};

const GHOST_STYLE_DEFAULT: &str = "\x1b[38;5;242m";
const RESET: &str = "\x1b[0m";

/// Tracks vertical cursor offset across renders so previous frames erase cleanly without flicker.
#[derive(Debug, Default, Clone, Copy)]
pub struct RenderState {
    pub cursor_row_from_prompt_last: usize,
    pub menu_rows: usize,
}

/// Parameters for rendering a single editor frame into a byte buffer.
pub struct FrameInput<'a> {
    pub prompt_last_line: &'a str,
    pub rprompt: Option<&'a str>,
    pub buffer: &'a EditBuffer,
    pub highlighted: &'a str,
    pub suggestion: Option<&'a str>,
    pub suggestion_style: Option<&'a str>,
    pub menu_lines: &'a [String],
    pub cols: u16,
}

/// Splits a multi-line prompt into `(prefix_lines_with_newlines, last_line)`.
/// Printing `prefix_lines` once at start of `read_line` avoids scrolling flicker on every keypress!
pub fn split_multiline_prompt(prompt: &str) -> (&str, &str) {
    match prompt.rfind('\n') {
        Some(pos) => (&prompt[..=pos], &prompt[pos + 1..]),
        None => ("", prompt),
    }
}

/// Renders one complete, flicker-free terminal update frame into a single `Vec<u8>`.
pub fn build_render_frame(input: &FrameInput<'_>, rstate: &mut RenderState) -> Vec<u8> {
    let cols = (input.cols as usize).max(1);
    let mut out = String::with_capacity(input.highlighted.len() + 256);

    // Hide cursor during frame paint to eliminate visible cursor jump.
    out.push_str("\x1b[?25l");

    // Move back up to row 0 (the prompt's last line) and clear to end of screen.
    if rstate.cursor_row_from_prompt_last > 0 {
        let _ = write!(out, "\x1b[{}A", rstate.cursor_row_from_prompt_last);
    }
    out.push_str("\r\x1b[J");

    // Draw final prompt line + syntax-highlighted input buffer.
    out.push_str(input.prompt_last_line);
    out.push_str(input.highlighted);

    // Draw dim-gray ghost autosuggestion suffix when cursor is at end of buffer.
    let suggestion_str = if input.buffer.at_end() {
        input.suggestion.unwrap_or("")
    } else {
        ""
    };
    if !suggestion_str.is_empty() {
        out.push_str(input.suggestion_style.unwrap_or(GHOST_STYLE_DEFAULT));
        out.push_str(suggestion_str);
        out.push_str(RESET);
    }

    let prompt_w = last_line_visible_width(input.prompt_last_line);
    let buf_text = input.buffer.text();
    let total_visible_w =
        prompt_w + str_display_width(buf_text) + str_display_width(suggestion_str);

    // Render optional right-aligned `$RPROMPT` on single-line buffers when it fits with >= 2 cols gap.
    if let Some(rp) = input.rprompt {
        if !rp.is_empty() && !buf_text.contains('\n') {
            let rp_w = visible_width_ansi(rp);
            if total_visible_w + rp_w + 2 <= cols {
                let pad = cols - total_visible_w - rp_w;
                for _ in 0..pad {
                    out.push(' ');
                }
                out.push_str(rp);
            }
        }
    }

    let end_row = compute_row(total_visible_w, cols, buf_text);
    let (cursor_row, cursor_col) =
        compute_cursor_pos(prompt_w, buf_text, input.buffer.cursor(), cols);

    // Draw optional completion menu below the command buffer.
    let menu_rows = input.menu_lines.len();
    let total_rows_drawn = if menu_rows > 0 {
        for line in input.menu_lines {
            out.push_str("\r\n");
            out.push_str(line);
        }
        end_row + menu_rows
    } else {
        end_row
    };

    // Move cursor back up from `total_rows_drawn` to `(cursor_row, cursor_col)`.
    if total_rows_drawn > cursor_row {
        let _ = write!(out, "\x1b[{}A", total_rows_drawn - cursor_row);
    }
    out.push('\r');
    if cursor_col > 0 {
        let _ = write!(out, "\x1b[{}C", cursor_col);
    }

    // Re-show cursor.
    out.push_str("\x1b[?25h");

    rstate.cursor_row_from_prompt_last = cursor_row;
    rstate.menu_rows = menu_rows;
    out.into_bytes()
}

/// Clears any visible completion menu and ghost suggestion right before executing Enter.
pub fn build_commit_frame(input: &FrameInput<'_>, rstate: &mut RenderState) -> Vec<u8> {
    let clean = FrameInput {
        suggestion: None,
        menu_lines: &[],
        ..*input
    };
    let mut bytes = build_render_frame(&clean, rstate);
    // Move past wrapped lines if cursor wasn't on the last row, then emit CRLF.
    let cols = (input.cols as usize).max(1);
    let prompt_w = last_line_visible_width(input.prompt_last_line);
    let end_row = compute_row(
        prompt_w + str_display_width(input.buffer.text()),
        cols,
        input.buffer.text(),
    );
    if end_row > rstate.cursor_row_from_prompt_last {
        let down = format!("\x1b[{}B", end_row - rstate.cursor_row_from_prompt_last);
        bytes.extend_from_slice(down.as_bytes());
    }
    bytes.extend_from_slice(b"\r\n");
    rstate.cursor_row_from_prompt_last = 0;
    rstate.menu_rows = 0;
    bytes
}

fn compute_row(total_w: usize, cols: usize, text: &str) -> usize {
    if !text.contains('\n') {
        if total_w == 0 {
            0
        } else {
            (total_w - 1) / cols
        }
    } else {
        text.matches('\n').count()
    }
}

fn compute_cursor_pos(
    prompt_w: usize,
    text: &str,
    cursor_byte: usize,
    cols: usize,
) -> (usize, usize) {
    let prefix = &text[..cursor_byte.min(text.len())];
    if !prefix.contains('\n') {
        let w = prompt_w + str_display_width(prefix);
        (w / cols, w % cols)
    } else {
        let mut row = 0usize;
        let mut col = prompt_w;
        for ch in prefix.chars() {
            if ch == '\n' {
                row += 1;
                col = 0;
            } else {
                let cw = crate::line_editor::wcwidth::char_display_width(ch);
                if col + cw > cols {
                    row += 1;
                    col = cw;
                } else {
                    col += cw;
                }
            }
        }
        (row, col)
    }
}
