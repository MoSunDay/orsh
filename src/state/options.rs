//! POSIX `set` options and Bash `shopt` options.

/// Shell execution flags (`set -o` and `shopt`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellOptions {
    // POSIX / `set` options
    pub errexit: bool,
    pub nounset: bool,
    pub pipefail: bool,
    pub xtrace: bool,
    pub noglob: bool,
    pub allexport: bool,
    pub noclobber: bool,
    pub monitor: bool,
    pub interactive: bool,
    pub hashall: bool,
    pub verbose: bool,
    pub noexec: bool,
    pub vi_mode: bool,
    pub emacs_mode: bool,
    pub ignoreeof: bool,
    pub posix: bool,
    // Bash `shopt` options
    pub extglob: bool,
    pub globstar: bool,
    pub nullglob: bool,
    pub dotglob: bool,
    pub nocaseglob: bool,
    pub nocasematch: bool,
    pub failglob: bool,
    pub autocd: bool,
    pub cdspell: bool,
    pub histappend: bool,
    pub expand_aliases: bool,
    pub lastpipe: bool,
    pub shift_verbose: bool,
    pub xpg_echo: bool,
    pub extquote: bool,
    pub inherit_errexit: bool,
}

impl Default for ShellOptions {
    fn default() -> Self {
        Self {
            errexit: false,
            nounset: false,
            pipefail: false,
            xtrace: false,
            noglob: false,
            allexport: false,
            noclobber: false,
            monitor: false,
            interactive: false,
            hashall: true,
            verbose: false,
            noexec: false,
            vi_mode: false,
            emacs_mode: true,
            ignoreeof: false,
            posix: false,
            extglob: false,
            globstar: false,
            nullglob: false,
            dotglob: false,
            nocaseglob: false,
            nocasematch: false,
            failglob: false,
            autocd: false,
            cdspell: false,
            histappend: true,
            expand_aliases: false,
            lastpipe: false,
            shift_verbose: false,
            xpg_echo: false,
            extquote: true,
            inherit_errexit: false,
        }
    }
}

impl ShellOptions {
    /// Returns the compact `$-` option string matching Bash conventions.
    pub fn flags_string(&self) -> String {
        let mut s = String::with_capacity(10);
        if self.allexport {
            s.push('a');
        }
        if self.errexit {
            s.push('e');
        }
        if self.noglob {
            s.push('f');
        }
        if self.hashall {
            s.push('h');
        }
        if self.interactive {
            s.push('i');
        }
        if self.monitor {
            s.push('m');
        }
        if self.noexec {
            s.push('n');
        }
        if self.nounset {
            s.push('u');
        }
        if self.verbose {
            s.push('v');
        }
        if self.xtrace {
            s.push('x');
        }
        if self.noclobber {
            s.push('C');
        }
        s.push('B');
        s
    }

    /// Sets a short `set -x` / `set +x` option flag.
    pub fn set_short_flag(&mut self, ch: char, enabled: bool) -> Result<(), String> {
        match ch {
            'a' => self.allexport = enabled,
            'e' => self.errexit = enabled,
            'f' => self.noglob = enabled,
            'h' => self.hashall = enabled,
            'm' => self.monitor = enabled,
            'n' => self.noexec = enabled,
            'u' => self.nounset = enabled,
            'v' => self.verbose = enabled,
            'x' => self.xtrace = enabled,
            'C' => self.noclobber = enabled,
            'B' | 'H' | 'b' | 'k' | 'p' | 't' => {}
            _ => return Err(format!("set: -{ch}: invalid option")),
        }
        Ok(())
    }

    /// Sets a named `set -o <name>` / `set +o <name>` option.
    pub fn set_named_option(&mut self, name: &str, enabled: bool) -> Result<(), String> {
        match name {
            "allexport" => self.allexport = enabled,
            "errexit" => self.errexit = enabled,
            "noglob" => self.noglob = enabled,
            "hashall" => self.hashall = enabled,
            "monitor" => self.monitor = enabled,
            "noexec" => self.noexec = enabled,
            "nounset" => self.nounset = enabled,
            "pipefail" => self.pipefail = enabled,
            "verbose" => self.verbose = enabled,
            "xtrace" => self.xtrace = enabled,
            "noclobber" => self.noclobber = enabled,
            "ignoreeof" => self.ignoreeof = enabled,
            "posix" => self.posix = enabled,
            "vi" => {
                self.vi_mode = enabled;
                if enabled {
                    self.emacs_mode = false;
                }
            }
            "emacs" => {
                self.emacs_mode = enabled;
                if enabled {
                    self.vi_mode = false;
                }
            }
            "braceexpand"
            | "histexpand"
            | "history"
            | "interactive-comments"
            | "keyword"
            | "onecmd"
            | "physical"
            | "privileged"
            | "notify" => {}
            _ => return Err(format!("set: {name}: invalid option name")),
        }
        Ok(())
    }

    /// Queries a `set -o` option by name.
    pub fn get_named_option(&self, name: &str) -> Option<bool> {
        let val = match name {
            "allexport" => self.allexport,
            "errexit" => self.errexit,
            "noglob" => self.noglob,
            "hashall" => self.hashall,
            "interactive" => self.interactive,
            "monitor" => self.monitor,
            "noexec" => self.noexec,
            "nounset" => self.nounset,
            "pipefail" => self.pipefail,
            "verbose" => self.verbose,
            "xtrace" => self.xtrace,
            "noclobber" => self.noclobber,
            "ignoreeof" => self.ignoreeof,
            "posix" => self.posix,
            "vi" => self.vi_mode,
            "emacs" => self.emacs_mode,
            _ => return None,
        };
        Some(val)
    }

    /// Lists all `set -o` options as `(name, enabled)` pairs.
    pub fn list_named_options(&self) -> Vec<(&'static str, bool)> {
        vec![
            ("allexport", self.allexport),
            ("emacs", self.emacs_mode),
            ("errexit", self.errexit),
            ("hashall", self.hashall),
            ("ignoreeof", self.ignoreeof),
            ("monitor", self.monitor),
            ("noclobber", self.noclobber),
            ("noexec", self.noexec),
            ("noglob", self.noglob),
            ("nounset", self.nounset),
            ("pipefail", self.pipefail),
            ("posix", self.posix),
            ("verbose", self.verbose),
            ("vi", self.vi_mode),
            ("xtrace", self.xtrace),
        ]
    }

    /// Sets a Bash `shopt` option.
    pub fn set_shopt(&mut self, name: &str, enabled: bool) -> Result<(), String> {
        match name {
            "extglob" => self.extglob = enabled,
            "globstar" => self.globstar = enabled,
            "nullglob" => self.nullglob = enabled,
            "dotglob" => self.dotglob = enabled,
            "nocaseglob" => self.nocaseglob = enabled,
            "nocasematch" => self.nocasematch = enabled,
            "failglob" => self.failglob = enabled,
            "autocd" => self.autocd = enabled,
            "cdspell" => self.cdspell = enabled,
            "histappend" => self.histappend = enabled,
            "expand_aliases" => self.expand_aliases = enabled,
            "lastpipe" => self.lastpipe = enabled,
            "shift_verbose" => self.shift_verbose = enabled,
            "xpg_echo" => self.xpg_echo = enabled,
            "extquote" => self.extquote = enabled,
            "inherit_errexit" => self.inherit_errexit = enabled,
            _ => return Err(format!("shopt: {name}: invalid shell option name")),
        }
        Ok(())
    }

    /// Lists all `shopt` options as `(name, enabled)` pairs.
    pub fn list_shopts(&self) -> Vec<(&'static str, bool)> {
        vec![
            ("autocd", self.autocd),
            ("cdspell", self.cdspell),
            ("dotglob", self.dotglob),
            ("expand_aliases", self.expand_aliases),
            ("extglob", self.extglob),
            ("extquote", self.extquote),
            ("failglob", self.failglob),
            ("globstar", self.globstar),
            ("histappend", self.histappend),
            ("inherit_errexit", self.inherit_errexit),
            ("lastpipe", self.lastpipe),
            ("nocaseglob", self.nocaseglob),
            ("nocasematch", self.nocasematch),
            ("nullglob", self.nullglob),
            ("shift_verbose", self.shift_verbose),
            ("xpg_echo", self.xpg_echo),
        ]
    }
}
