use std::fs;
use std::path::PathBuf;

use super::omz_dirs::OMZ_DIR_ALIASES;
use super::omz_git::OMZ_GIT_ALIASES;
use super::{
    activate_omz, is_omz_script_path, load_startup_rc, resolve_rc_file, try_intercept_fast_source,
};
use crate::exec::eval_str_flow;
use crate::history::History;
use crate::jobs::JobTable;
use crate::line_editor::buffer::EditBuffer;
use crate::line_editor::EditorDelegate;
use crate::repl::ReplDelegate;
use crate::state::ShellState;

fn make_temp_home(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orsh_compat_test_{}_{}", std::process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn detects_oh_my_zsh_loader_and_fzf_process_subst() {
    assert!(is_omz_script_path("/home/m/.oh-my-zsh/oh-my-zsh.sh"));
    assert!(is_omz_script_path("oh-my-zsh.sh"));
    assert!(!is_omz_script_path("/home/m/.zshrc"));

    // Interactive mode enables built-in fzf by default; verify non-interactive interception too.
    let interactive_st = ShellState::from_env("orsh".into(), vec![], true, false);
    assert!(interactive_st.fzf_enabled);
    let mut st = ShellState::from_env("orsh".into(), vec![], false, false);
    assert!(!st.fzf_enabled);
    assert!(try_intercept_fast_source(
        &[
            "source".to_owned(),
            "<(\"$HOME/.fzf/bin/fzf\" --zsh)".to_owned()
        ],
        &mut st
    ));
    assert!(st.fzf_enabled);
    assert!(!try_intercept_fast_source(
        &["source".to_owned(), "/tmp/other.sh".to_owned()],
        &mut st
    ));
}

#[test]
fn omz_git_and_dir_tables_register_full_alias_sets() {
    assert!(OMZ_GIT_ALIASES.len() >= 140);
    assert!(OMZ_DIR_ALIASES.len() >= 20);

    let mut st = ShellState::from_env("orsh".into(), vec![], true, false);
    let mut jobs = JobTable::new();
    let _ = eval_str_flow(
        "ZSH_THEME=ys\nplugins=(\n  git\n  zsh-autosuggestions\n)\n",
        &mut st,
        &mut jobs,
    );
    activate_omz(&mut st, &mut jobs);

    assert_eq!(st.zsh_theme, "ys");
    assert!(st.autosuggest_enabled);
    assert_eq!(
        st.aliases.get("gst").map(String::as_str),
        Some("git status")
    );
    assert_eq!(
        st.aliases.get("gco").map(String::as_str),
        Some("git checkout")
    );
    assert_eq!(
        st.aliases.get("gcb").map(String::as_str),
        Some("git checkout -b")
    );
    assert_eq!(
        st.aliases.get("gcam").map(String::as_str),
        Some("git commit --all --message")
    );
    assert_eq!(st.aliases.get("...").map(String::as_str), Some("cd ../.."));
    assert_eq!(st.aliases.get("ll").map(String::as_str), Some("ls -lh"));
    assert!(st.functions.contains_key("git_current_branch"));
    assert!(st.functions.contains_key("git_main_branch"));
    assert!(st.functions.contains_key("git_develop_branch"));
}

#[test]
fn zsh_tied_path_array_prepends_and_deduplicates_without_truncating_path() {
    let mut st = ShellState::from_env("orsh".into(), vec![], true, false);
    let mut jobs = JobTable::new();
    st.set_var("HOME", "/tmp/fakehome".into()).unwrap();
    st.set_var(
        "PATH",
        "/usr/local/bin:/usr/bin:/bin:/tmp/fakehome/.fzf/bin".into(),
    )
    .unwrap();

    let script = r#"
typeset -U path
path=("$HOME/.fzf/bin" $path)
export PATH
"#;
    let _ = eval_str_flow(script, &mut st, &mut jobs);
    let path_after = st.get_var_str("PATH").unwrap();
    let segs: Vec<&str> = path_after.split(':').collect();
    assert_eq!(segs[0], "/tmp/fakehome/.fzf/bin");
    assert!(segs.contains(&"/usr/bin"));
    assert!(segs.contains(&"/bin"));
    assert_eq!(
        segs.iter()
            .filter(|&&s| s == "/tmp/fakehome/.fzf/bin")
            .count(),
        1
    );
}

#[test]
fn prefers_orshrc_over_zshrc_when_both_exist() {
    let home = make_temp_home("precedence");
    fs::write(home.join(".zshrc"), "RC_SRC=zshrc\n").unwrap();
    assert_eq!(resolve_rc_file(&home), Some(home.join(".zshrc")));

    fs::write(home.join(".orshrc"), "RC_SRC=orshrc\n").unwrap();
    assert_eq!(resolve_rc_file(&home), Some(home.join(".orshrc")));

    let mut st = ShellState::from_env("orsh".into(), vec![], true, false);
    st.set_var("HOME", home.to_string_lossy().into_owned())
        .unwrap();
    let mut jobs = JobTable::new();
    load_startup_rc(&mut st, &mut jobs, false, false);
    assert_eq!(st.get_var_str("RC_SRC").as_deref(), Some("orshrc"));

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn simulates_full_zshrc_with_omz_fzf_zle_bindkey_and_aliases() {
    let home = make_temp_home("full_zshrc");
    fs::write(
        home.join(".fzf.zsh"),
        "typeset -U path\npath=(\"$HOME/.fzf/bin\" $path)\nexport PATH\nsource <(\"$HOME/.fzf/bin/fzf\" --zsh)\n",
    )
    .unwrap();
    fs::write(
        home.join(".zshrc"),
        r#"
export ZSH="$HOME/.oh-my-zsh"
ZSH_THEME="ys"
plugins=(
  git
  zsh-autosuggestions
)
source $ZSH/oh-my-zsh.sh
[ -f ~/.fzf.zsh ] && source ~/.fzf.zsh
export MY_DEV_VAR="ready_42"
alias myalias='echo hello_compat'
my_widget_fn() { BUFFER="from_widget:$BUFFER"; }
zle -N my_widget_fn
bindkey '^g' my_widget_fn
"#,
    )
    .unwrap();

    let mut st = ShellState::from_env("orsh".into(), vec![], true, false);
    st.set_var("HOME", home.to_string_lossy().into_owned())
        .unwrap();
    let mut jobs = JobTable::new();
    load_startup_rc(&mut st, &mut jobs, false, false);

    assert_eq!(st.zsh_theme, "ys");
    assert!(st.fzf_enabled);
    assert!(st.autosuggest_enabled);
    assert_eq!(st.get_var_str("MY_DEV_VAR").as_deref(), Some("ready_42"));
    assert_eq!(
        st.aliases.get("gst").map(String::as_str),
        Some("git status")
    );
    assert_eq!(
        st.aliases.get("myalias").map(String::as_str),
        Some("echo hello_compat")
    );
    assert_eq!(
        st.key_bindings.get("^g").map(String::as_str),
        Some("my_widget_fn")
    );
    assert_eq!(
        st.zle_widgets.get("my_widget_fn").map(String::as_str),
        Some("my_widget_fn")
    );

    // Verify ReplDelegate executes custom ZLE widget and syncs BUFFER back
    let mut hist = History::new();
    hist.push("git status -sb", 1, 0);
    st.history = Some(hist);
    let mut del = ReplDelegate::new(&mut jobs);
    let mut buf = EditBuffer::new();
    buf.set_text("hello".into());
    del.on_custom_widget("my_widget_fn", &mut buf, &mut st);
    assert_eq!(buf.text(), "from_widget:hello");
    assert_eq!(del.suggest("git ", &st).as_deref(), Some("status -sb"));

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn norc_flag_skips_loading_rc_files() {
    let home = make_temp_home("norc");
    fs::write(home.join(".zshrc"), "SHOULD_NOT_LOAD=yes\n").unwrap();
    let mut st = ShellState::from_env("orsh".into(), vec![], true, false);
    st.set_var("HOME", home.to_string_lossy().into_owned())
        .unwrap();
    let mut jobs = JobTable::new();
    load_startup_rc(&mut st, &mut jobs, true, false);
    assert!(st.get_var_str("SHOULD_NOT_LOAD").is_none());
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn loads_real_local_zshrc_cleanly_in_memory() {
    let real_zshrc = std::path::Path::new("/home/m/.zshrc");
    if !real_zshrc.is_file() {
        return;
    }
    let mut st = ShellState::from_env("orsh".into(), vec![], true, false);
    st.set_var("HOME", "/home/m".into()).unwrap();
    let mut jobs = JobTable::new();
    let t0 = std::time::Instant::now();
    load_startup_rc(&mut st, &mut jobs, false, false);
    let elapsed_us = t0.elapsed().as_micros();

    assert_eq!(st.zsh_theme, "ys");
    assert!(st.fzf_enabled);
    assert!(st.autosuggest_enabled);
    assert!(st.aliases.contains_key("gst"));
    assert!(st.aliases.contains_key("vnc-node02"));
    assert!(st.aliases.contains_key("vpc-node02"));
    assert_eq!(st.get_var_str("GOPATH").as_deref(), Some("/home/m/go"));
    let path = st.get_var_str("PATH").unwrap_or_default();
    assert!(path.contains("/home/m/.fzf/bin"));
    assert!(path.contains("/usr/bin"));
    if std::path::Path::new("/home/m/.local/lib/antigravity/ag-tmux.sh").is_file() {
        assert!(st.functions.contains_key("ag"));
        assert!(st.functions.contains_key("al"));
        assert!(st.functions.contains_key("ad"));
        assert!(st.functions.contains_key("ar"));
        assert!(st.functions.contains_key("ac"));
    }
    eprintln!("[bench] real_zshrc_load_us={elapsed_us}");
}
