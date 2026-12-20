//! Core `ShellState` aggregating variable scopes, options, functions, aliases, traps, and runtime metadata.

pub mod array_ops;
pub mod dynvars;
pub mod options;
pub mod scope;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_extra;
pub mod var;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::CString;
use std::sync::Arc;
use std::time::Instant;

use crate::ast::Command;
use crate::builtins::complete_cmd::CompSpec;
use crate::history::History;
use crate::state::options::ShellOptions;
use crate::state::scope::ScopeStack;
use crate::state::var::{VarAttrs, VarEntry, VarValue};
use crate::sys;

/// Complete mutable runtime state of a shell instance (explicitly threaded through pure functions).
#[derive(Debug, Clone)]
pub struct ShellState {
    pub scopes: ScopeStack,
    pub options: ShellOptions,
    pub functions: HashMap<String, Arc<Command>>,
    pub exported_functions: HashSet<String>,
    pub aliases: HashMap<String, String>,
    pub dir_stack: Vec<String>,
    pub traps: HashMap<String, String>,
    pub cmd_hash: HashMap<String, String>,
    pub zle_widgets: HashMap<String, String>,
    pub key_bindings: HashMap<String, String>,
    pub completions: BTreeMap<String, CompSpec>,
    pub default_completion: Option<CompSpec>,
    pub history: Option<History>,
    pub argv0: String,
    pub bash_argv0_unset: bool,
    pub bash_command: String,
    pub bash_source: Vec<String>,
    pub bash_lineno: Vec<usize>,
    pub saved_local_opts: Vec<Option<ShellOptions>>,
    pub in_heredoc_expand: bool,
    pub positional_stack: Vec<Vec<String>>,
    pub func_names: Vec<String>,
    pub last_status: i32,
    pub last_bg_pid: Option<i32>,
    pub pipestatus: Vec<i32>,
    pub bash_rematch: Vec<String>,
    pub last_arg: String,
    pub line_no: usize,
    pub getopts_char_off: usize,
    pub loop_depth: usize,
    pub stdin_redir_depth: usize,
    pub saved_redir_fds: Vec<i32>,
    pub procsub_pids: Vec<i32>,
    pub in_subshell: bool,
    pub exec_in_place: bool,
    pub subshell_level: u32,
    pub root_pid: i32,
    pub login: bool,
    pub exiting: Option<i32>,
    pub zsh_theme: String,
    pub omz_plugins: Vec<String>,
    pub fzf_enabled: bool,
    pub autosuggest_enabled: bool,
    pub start_instant: Instant,
    pub random_state: u64,
}

impl ShellState {
    /// Initializes shell state from current OS process environment.
    pub fn from_env(
        argv0: String,
        positional: Vec<String>,
        interactive: bool,
        login: bool,
    ) -> Self {
        let mut scopes = ScopeStack::new();
        let mut functions = HashMap::new();
        let mut exported_functions = HashSet::new();
        let exported = VarAttrs::from_bits(VarAttrs::EXPORTED);
        for (k, v) in std::env::vars() {
            if let Some(fn_name) = k
                .strip_prefix("BASH_FUNC_")
                .and_then(|r| r.strip_suffix("%%"))
            {
                if let Some(body) = dynvars::parse_imported_func(fn_name, &v) {
                    functions.insert(fn_name.to_owned(), Arc::new(body));
                    exported_functions.insert(fn_name.to_owned());
                }
                continue;
            }
            let _ = scopes.declare_var(
                &k,
                Some(VarValue::Scalar(v)),
                exported,
                VarAttrs::empty(),
                true,
            );
        }

        // Ensure essential defaults exist
        if scopes.get("IFS").is_none() {
            let _ = scopes.set_scalar("IFS", " \t\n".to_owned(), false);
        }
        if scopes.get("OPTIND").is_none() {
            let _ = scopes.set_scalar("OPTIND", "1".to_owned(), false);
        }
        if let Ok(cwd) = std::env::current_dir() {
            let pwd_matches_cwd = scopes
                .get("PWD")
                .and_then(VarEntry::as_scalar_cow)
                .is_some_and(|p| same_file_inode(p.as_ref(), &cwd));
            if !pwd_matches_cwd {
                let _ = scopes.set_scalar("PWD", cwd.to_string_lossy().into_owned(), true);
            }
        }
        let shlvl: i64 = scopes.get("SHLVL").and_then(VarEntry::as_i64).unwrap_or(0) + 1;
        let _ = scopes.set_scalar("SHLVL", shlvl.to_string(), true);
        let _ = scopes.set_scalar("SHELL", "/usr/local/bin/orsh".to_owned(), false);
        let _ = scopes.set_scalar("ORSH_VERSION", env!("CARGO_PKG_VERSION").to_owned(), false);
        let _ = scopes.set_scalar("BASH_VERSION", "5.2.21(1)-release".to_owned(), false);
        let _ = scopes.set_scalar("HOSTTYPE", "x86_64".to_owned(), false);
        let _ = scopes.set_scalar("MACHTYPE", "x86_64-pc-linux-gnu".to_owned(), false);
        let _ = scopes.set_scalar("OSTYPE", "linux-gnu".to_owned(), false);
        let _ = scopes.set_scalar("HOSTNAME", sys::current_hostname(), false);
        if let Ok(exe) = std::env::current_exe() {
            let _ = scopes.set_scalar("BASH", exe.to_string_lossy().into_owned(), false);
        }
        dynvars::init_bash_versinfo(&mut scopes);
        // Populate Bash `GROUPS` indexed array from effective + supplementary group IDs.
        {
            let mut gids = vec![0 as libc::gid_t; 64];
            let n = unsafe { libc::getgroups(gids.len() as libc::c_int, gids.as_mut_ptr()) };
            let mut items: Vec<(Option<usize>, String)> = Vec::new();
            let egid = unsafe { libc::getegid() };
            items.push((None, egid.to_string()));
            if n > 0 {
                for &g in &gids[..n as usize] {
                    if g != egid {
                        items.push((None, g.to_string()));
                    }
                }
            }
            let _ = scopes.set_indexed_array("GROUPS", items, false, false);
        }

        // Initialize `path` array tied to `$PATH`
        if let Some(p) = scopes
            .get("PATH")
            .and_then(VarEntry::as_scalar_cow)
            .map(|c| c.into_owned())
        {
            let _ = scopes.set_scalar("PATH", p, true);
        }

        let cwd = scopes
            .get("PWD")
            .and_then(VarEntry::as_scalar_cow)
            .map(|c| c.into_owned())
            .unwrap_or_else(|| ".".to_owned());

        let options = ShellOptions {
            interactive,
            monitor: interactive,
            expand_aliases: interactive,
            ..ShellOptions::default()
        };

        let seed = (sys::proc::get_pid() as u64)
            .wrapping_mul(6364136223846793005)
            .wrapping_add(sys::unix_now_secs());

        Self {
            scopes,
            options,
            functions,
            exported_functions,
            aliases: HashMap::new(),
            dir_stack: vec![cwd],
            traps: HashMap::new(),
            cmd_hash: HashMap::new(),
            zle_widgets: HashMap::new(),
            key_bindings: HashMap::new(),
            completions: BTreeMap::new(),
            default_completion: None,
            history: None,
            bash_source: vec![argv0.clone()],
            bash_lineno: vec![0],
            saved_local_opts: Vec::new(),
            bash_argv0_unset: false,
            bash_command: String::new(),
            in_heredoc_expand: false,
            argv0,
            positional_stack: vec![positional],
            func_names: Vec::new(),
            last_status: 0,
            last_bg_pid: None,
            pipestatus: vec![0],
            bash_rematch: Vec::new(),
            last_arg: String::new(),
            line_no: 1,
            getopts_char_off: 0,
            loop_depth: 0,
            stdin_redir_depth: 0,
            saved_redir_fds: Vec::new(),
            procsub_pids: Vec::new(),
            in_subshell: false,
            exec_in_place: false,
            subshell_level: 0,
            root_pid: sys::proc::get_pid(),
            login,
            exiting: None,
            zsh_theme: String::new(),
            omz_plugins: Vec::new(),
            fzf_enabled: interactive,
            autosuggest_enabled: interactive,
            start_instant: Instant::now(),
            random_state: seed | 1,
        }
    }

    pub fn positional(&self) -> &[String] {
        self.positional_stack
            .last()
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn positional_mut(&mut self) -> &mut Vec<String> {
        self.positional_stack
            .last_mut()
            .expect("positional stack non-empty")
    }

    pub fn get_var_str(&self, name: &str) -> Option<String> {
        match name {
            "?" => return Some(self.last_status.to_string()),
            "$" => return Some(self.root_pid.to_string()),
            "BASHPID" => return Some(sys::proc::get_pid().to_string()),
            "BASH_SUBSHELL" => return Some(self.subshell_level.to_string()),
            "!" => return self.last_bg_pid.map(|p| p.to_string()),
            "#" => return Some(self.positional().len().to_string()),
            "-" => return Some(self.options.flags_string()),
            "0" => return Some(self.argv0.clone()),
            "_" => return Some(self.last_arg.clone()),
            "LINENO" => return Some(self.line_no.to_string()),
            "PPID" => return Some(sys::proc::get_ppid().to_string()),
            "UID" => return Some(sys::proc::get_uid().to_string()),
            "EUID" => return Some(sys::proc::get_euid().to_string()),
            "SECONDS" => return Some(self.start_instant.elapsed().as_secs().to_string()),
            "EPOCHSECONDS" => return Some(dynvars::epoch_seconds()),
            "EPOCHREALTIME" => return Some(dynvars::epoch_realtime()),
            "BASH_COMMAND" => return Some(self.bash_command.clone()),
            "BASH_ARGV0" if !self.bash_argv0_unset => return Some(self.argv0.clone()),
            "DIRSTACK" => return self.dir_stack.first().cloned(),
            "BASH_SOURCE" => return self.bash_source.last().cloned(),
            "BASH_LINENO" => return self.bash_lineno.last().map(|n| n.to_string()),
            "FUNCNAME" => return self.func_names.last().cloned(),
            "PIPESTATUS" => return self.pipestatus.first().map(|c| c.to_string()),
            "BASH_REMATCH" => return self.bash_rematch.first().cloned(),
            _ => {}
        }
        if let Ok(idx) = name.parse::<usize>() {
            if idx == 0 {
                return Some(self.argv0.clone());
            }
            return self.positional().get(idx - 1).cloned();
        }
        self.scopes
            .get(name)
            .and_then(VarEntry::as_scalar_cow)
            .map(|c| c.into_owned())
    }

    /// Reads variable string allowing `$RANDOM` state mutation.
    pub fn get_var_str_mut(&mut self, name: &str) -> Option<String> {
        if name == "SRANDOM" {
            return Some(dynvars::srandom_u32());
        }
        if name == "RANDOM" {
            self.random_state = self
                .random_state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let val = ((self.random_state >> 33) & 0x7FFF) as u32;
            return Some(val.to_string());
        }
        self.get_var_str(name)
    }

    pub fn set_var(&mut self, name: &str, value: String) -> Result<(), String> {
        if name == "RANDOM" {
            self.random_state = value.trim().parse::<u64>().unwrap_or(1) | 1;
            return Ok(());
        }
        if name == "SECONDS" {
            self.start_instant = Instant::now();
            return Ok(());
        }
        if name == "OPTIND" {
            self.getopts_char_off = 0;
        }
        if name == "BASH_ARGV0" && !self.bash_argv0_unset {
            self.argv0 = value.clone();
        }
        if name == "ZSH_THEME" {
            self.zsh_theme = value.clone();
        }
        if name == "PATH" {
            self.cmd_hash.clear();
        }
        self.scopes.set_scalar(name, value, self.options.allexport)
    }

    pub fn set_int_fast(&mut self, name: &str, val: i64) -> Result<(), String> {
        self.scopes.set_int_fast(name, val, self.options.allexport)
    }

    pub fn get_int_fast(&self, name: &str) -> Option<i64> {
        self.scopes.get(name).and_then(VarEntry::as_i64)
    }

    pub fn ifs(&self) -> String {
        self.scopes
            .get("IFS")
            .and_then(VarEntry::as_scalar_cow)
            .map(|c| c.into_owned())
            .unwrap_or_else(|| " \t\n".to_owned())
    }

    /// Builds `envp` `Vec<CString>` for child `execve`, merging temporary prefix assignments.
    pub fn export_env_cstrings(&self, extra: &[(String, String)]) -> Vec<CString> {
        let mut map: HashMap<&str, String> = HashMap::new();
        for (name, entry) in self.scopes.merged_entries() {
            if entry.attrs.is_exported() {
                if let Some(val) = entry.as_scalar_cow() {
                    map.insert(name, val.into_owned());
                }
            }
        }
        for (k, v) in extra {
            map.insert(k.as_str(), v.clone());
        }
        let mut out = Vec::with_capacity(map.len() + self.exported_functions.len());
        for (k, v) in map {
            let mut s = String::with_capacity(k.len() + 1 + v.len());
            s.push_str(k);
            s.push('=');
            s.push_str(&v);
            if let Ok(cs) = CString::new(s) {
                out.push(cs);
            }
        }
        for name in &self.exported_functions {
            if let Some(body) = self.functions.get(name) {
                let def = crate::ast::fmt::format_exported_func(body);
                if let Ok(cs) = CString::new(format!("BASH_FUNC_{name}%%={def}")) {
                    out.push(cs);
                }
            }
        }
        out
    }

    pub fn update_pwd(&mut self, new_pwd: String) {
        if let Some(old) = self.get_var_str("PWD") {
            let _ = self.scopes.set_scalar("OLDPWD", old, true);
        }
        let _ = self.scopes.set_scalar("PWD", new_pwd.clone(), true);
        if let Some(top) = self.dir_stack.first_mut() {
            *top = new_pwd;
        } else {
            self.dir_stack.push(new_pwd);
        }
    }

    /// Closes parent's saved redirection backup FDs inside a newly forked child process.
    pub fn close_saved_redir_fds(&mut self) {
        for fd in self.saved_redir_fds.drain(..) {
            sys::fd::close_fd(fd);
        }
    }
}

fn same_file_inode(a: &str, b: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
        _ => false,
    }
}
