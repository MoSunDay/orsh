//! Native Oh-My-Zsh directory navigation & common shell aliases (`-`, `...`, `1`..`9`, `ll`, `la`, `l`, `md`, `rd`, `_`).

use crate::state::ShellState;

pub const OMZ_DIR_ALIASES: &[(&str, &str)] = &[
    ("-", "cd -"),
    ("..", "cd .."),
    ("...", "cd ../.."),
    ("....", "cd ../../.."),
    (".....", "cd ../../../.."),
    ("......", "cd ../../../../.."),
    ("1", "cd -1"),
    ("2", "cd -2"),
    ("3", "cd -3"),
    ("4", "cd -4"),
    ("5", "cd -5"),
    ("6", "cd -6"),
    ("7", "cd -7"),
    ("8", "cd -8"),
    ("9", "cd -9"),
    ("md", "mkdir -p"),
    ("rd", "rmdir"),
    ("l", "ls -lah"),
    ("la", "ls -lAh"),
    ("ll", "ls -lh"),
    ("lsa", "ls -lah"),
    ("ls", "ls --color=tty"),
    ("grep", "grep --color=auto"),
    ("_", "sudo "),
];

/// Registers Oh-My-Zsh directory & ls aliases into `state` (respecting `DISABLE_LS_COLORS`).
pub fn install_omz_dirs(state: &mut ShellState) {
    let disable_ls = state.get_var_str("DISABLE_LS_COLORS").as_deref() == Some("true");
    state.aliases.reserve(OMZ_DIR_ALIASES.len());
    for &(k, v) in OMZ_DIR_ALIASES {
        if disable_ls && k == "ls" {
            continue;
        }
        state.aliases.insert(k.to_owned(), v.to_owned());
    }
}
