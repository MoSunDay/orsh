//! Oh-My-Zsh & `~/.zshrc` / `~/.orshrc` zero-overhead compatibility layer.

pub mod omz_dirs;
pub mod omz_git;
pub mod zshrc;

#[cfg(test)]
mod tests;

pub use omz_dirs::install_omz_dirs;
pub use omz_git::install_omz_git;
pub use zshrc::{
    activate_omz, is_omz_script_path, load_startup_rc, resolve_rc_file, try_intercept_fast_source,
};
