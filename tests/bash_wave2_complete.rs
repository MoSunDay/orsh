//! Wave 2 TODO 09-3 tests: Bash 5.2 `complete`, `compgen`, `bind`, programmable
//! `CompletionEngine` (`-W` / `-F` / `COMP_*` / `COMPREPLY`), `history -c/-d/-a/-r/-w/-s`,
//! and `$HISTCONTROL` (`ignorespace`, `ignoredups`, `ignoreboth`, `erasedups`).

use std::process::Command;

use orsh::complete::CompletionEngine;
use orsh::exec::eval_str;
use orsh::history::History;
use orsh::jobs::JobTable;
use orsh::line_editor::buffer::EditBuffer;
use orsh::state::ShellState;

fn run_orsh(script: &str) -> (i32, String, String) {
    let bin = env!("CARGO_BIN_EXE_orsh");
    let out = Command::new(bin)
        .args(["--norc", "-c", script])
        .output()
        .expect("run orsh");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn compgen_wordlist_prefix_suffix_filter_and_exit_code() {
    for (cmd, want_code, want_out) in [
        (
            "compgen -W 'alpha alpine beta gamma' al",
            0,
            "alpha\nalpine\n",
        ),
        ("compgen -W 'foo bar' -P '--' -S '=' f", 0, "--foo=\n"),
        ("compgen -W 'a.rs b.tmp c.rs' -X '*.tmp'", 0, "a.rs\nc.rs\n"),
        ("compgen -W 'a.rs b.tmp c.rs' -X '!*.rs'", 0, "a.rs\nc.rs\n"),
        ("compgen -W 'alpha beta' zzz", 1, ""),
    ] {
        let (c, out, _) = run_orsh(cmd);
        assert_eq!((c, out.as_str()), (want_code, want_out), "cmd={cmd}");
    }
}

#[test]
fn compgen_actions_builtin_alias_function_var_export_keyword_shopt() {
    let script = "alias my_al_1='echo hi'; my_fn_1() { :; }; MY_LOCAL_VAR=1; export MY_EXPORT_VAR=2; \
        echo \"B:$(compgen -b compg)\"; echo \"A:$(compgen -a my_al)\"; echo \"F:$(compgen -A function my_fn)\"; \
        echo \"V:$(compgen -v MY_LOCAL)\"; echo \"E:$(compgen -e MY_EXPORT)\"; echo \"K:$(compgen -k whi)\"; \
        echo \"S:$(compgen -A shopt progc)\"";
    let (code, out, err) = run_orsh(script);
    assert_eq!(code, 0, "stderr={err}");
    assert!(
        out.contains("B:compgen\n") && out.contains("A:my_al_1\n") && out.contains("F:my_fn_1\n")
    );
    assert!(out.contains("V:MY_LOCAL_VAR\n") && out.contains("E:MY_EXPORT_VAR\n"));
    assert!(out.contains("K:while\n") && out.contains("S:progcomp\n"));
}

#[test]
fn compgen_files_and_directories() {
    let dir = std::env::temp_dir().join(format!("orsh_compgen_fs_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub_alpha")).unwrap();
    std::fs::write(dir.join("file_alpha.txt"), "x").unwrap();

    let script = format!(
        "cd '{}' && echo D:$(compgen -d sub_) && echo F:$(compgen -f file_)",
        dir.display()
    );
    let (code, out, err) = run_orsh(&script);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "stderr={err}");
    assert!(out.contains("D:sub_alpha"));
    assert!(out.contains("F:file_alpha.txt"));
}

#[test]
fn complete_register_print_remove_and_errors() {
    let script = r#"
complete -W 'start stop restart' myctl
complete -o nospace -F _my_fn -P '%' myfn
complete -p myctl
complete -p myfn
complete -p missing_cmd
echo "MISS_P=$?"
complete -r myctl
complete -r missing_cmd
echo "MISS_R=$?"
complete -r
echo "AFTER:$(complete -p)"
"#;
    let (code, out, err) = run_orsh(script);
    assert_eq!(code, 0);
    assert!(out.contains("complete -W 'start stop restart' myctl\n"));
    assert!(out.contains("complete -o nospace -F _my_fn -P '%' myfn\n"));
    assert!(out.contains("MISS_P=1\n"));
    assert!(out.contains("MISS_R=1\n"));
    assert!(out.contains("AFTER:\n"));
    assert!(err.contains("complete: missing_cmd: no completion specification"));
}

#[test]
fn completion_engine_runs_programmable_wordlist_and_default_spec() {
    let mut state = ShellState::from_env("orsh".to_owned(), vec![], true, false);
    let mut jobs = JobTable::new();
    eval_str(
        "complete -W 'alpha alpine beta' mytool; complete -D -W 'fallback_one fallback_two'",
        &mut state,
        &mut jobs,
    );

    let mut eng = CompletionEngine::new();
    let mut buf = EditBuffer::new();
    buf.set_text("mytool be".to_owned());
    eng.on_tab_mut(&mut buf, false, &mut state, &mut jobs, 80);
    assert_eq!(buf.text(), "mytool beta ");

    // Multiple matches -> longest common prefix + open menu
    let mut buf2 = EditBuffer::new();
    buf2.set_text("mytool a".to_owned());
    let menu = eng.on_tab_mut(&mut buf2, false, &mut state, &mut jobs, 80);
    assert_eq!(buf2.text(), "mytool alp");
    assert!(menu.active);

    // Unregistered command uses `-D` default spec
    let mut buf3 = EditBuffer::new();
    buf3.set_text("unknown_cmd fallback_o".to_owned());
    eng.on_tab_mut(&mut buf3, false, &mut state, &mut jobs, 80);
    assert_eq!(buf3.text(), "unknown_cmd fallback_one ");
}

#[test]
fn completion_engine_executes_minus_f_function_with_comp_vars_and_compreply() {
    let mut state = ShellState::from_env("orsh".to_owned(), vec![], true, false);
    let mut jobs = JobTable::new();
    eval_str(
        r#"
_my_comp() {
    local cmd="$1" cur="$2" prev="$3"
    CAPTURED="${cmd}|${cur}|${prev}|${COMP_CWORD}|${COMP_WORDS[0]}|${COMP_WORDS[1]}|${COMP_LINE}|${COMP_POINT}"
    COMPREPLY=( $(compgen -W 'deploy describe destroy' -- "$cur") )
    return 9
}
complete -o nospace -F _my_comp opsctl
"#,
        &mut state,
        &mut jobs,
    );

    state.last_status = 42;
    let mut eng = CompletionEngine::new();
    let mut buf = EditBuffer::new();
    buf.set_text("opsctl dep".to_owned());
    eng.on_tab_mut(&mut buf, false, &mut state, &mut jobs, 80);

    // `-o nospace` omits trailing space, and `$?` is preserved despite `return 9`
    assert_eq!(buf.text(), "opsctl deploy");
    assert_eq!(state.last_status, 42);
    assert_eq!(
        state.get_var_str("CAPTURED").as_deref(),
        Some("opsctl|dep|opsctl|1|opsctl|dep|opsctl dep|10")
    );
}

#[test]
fn bind_list_print_query_register_and_unbind() {
    let script = r#"
bind -l | grep -q reverse-search-history && echo L_OK
bind -p | grep -q 'beginning-of-line' && echo P_OK
bind -q reverse-search-history
bind -q nonexistent_readline_fn
echo "MISS=$?"
bind '"\C-g": custom_widget'
bind -q custom_widget
bind -r '\C-g'
bind -q custom_widget
echo "AFTER_RM=$?"
"#;
    let (code, out, err) = run_orsh(script);
    assert_eq!(code, 0, "stderr={err}");
    assert!(out.contains("L_OK\n"));
    assert!(out.contains("P_OK\n"));
    assert!(out.contains("reverse-search-history can be invoked via \"\\C-r\".\n"));
    assert!(out.contains("MISS=1\n"));
    assert!(out.contains("custom_widget can be invoked via \"^g\".\n"));
    assert!(out.contains("AFTER_RM=1\n"));
}

#[test]
fn history_builtin_s_c_d_w_r_and_a_lifecycle() {
    let dir = std::env::temp_dir().join(format!("orsh_hist_builtin_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let hfile = dir.join("hist.txt");
    let hfile2 = dir.join("hist_append.txt");

    let script = format!(
        "HISTFILE='{hf}'; history -c; history -s echo one; history -s echo two; \
         history -s echo three; history -s echo four; history -d 2; history -d -1; \
         history -w '{hf}'; history -c; echo EMPTY:$(history | wc -l); \
         history -r '{hf}'; history; history -s echo five; \
         history -a '{hf2}'; history -a '{hf2}'; echo APPEND_LINES:$(wc -l < '{hf2}')",
        hf = hfile.display(),
        hf2 = hfile2.display()
    );
    let (code, out, err) = run_orsh(&script);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "stderr={err}");
    assert!(out.contains("EMPTY:0\n"), "out={out}");
    assert!(out.contains("    1  echo one\n"), "out={out}");
    assert!(out.contains("    2  echo three\n"), "out={out}");
    assert!(!out.contains("echo two"), "out={out}");
    assert!(!out.contains("echo four"), "out={out}");
    // Second `history -a` must append 0 lines -> file has exactly 1 appended entry (`echo five`).
    assert!(out.contains("APPEND_LINES:1\n"), "out={out}");
}

#[test]
fn history_histcontrol_ignorespace_ignoredups_ignoreboth_erasedups() {
    let mut h = History::new();
    h.config.inc_append = false;

    // ignorespace
    assert!(!h.push_with_control(" secret", 1, 0, Some("ignorespace")));
    assert!(h.push_with_control("cmd1", 2, 0, Some("ignorespace")));
    assert!(h.push_with_control("cmd1", 3, 0, Some("ignorespace")));
    assert_eq!(h.len(), 2);

    // ignoreboth = ignorespace + ignoredups
    h.clear();
    assert!(!h.push_with_control(" hidden", 1, 0, Some("ignoreboth")));
    assert!(h.push_with_control("alpha", 2, 0, Some("ignoreboth")));
    assert!(!h.push_with_control("alpha", 3, 0, Some("ignoreboth")));
    assert_eq!(h.len(), 1);

    // erasedups removes older non-adjacent duplicates
    h.clear();
    assert!(h.push_with_control("first", 1, 0, Some("erasedups")));
    assert!(h.push_with_control("second", 2, 0, Some("erasedups")));
    assert!(h.push_with_control("first", 3, 0, Some("erasedups")));
    assert_eq!(h.len(), 2);
    assert_eq!(h.get(0), Some("second"));
    assert_eq!(h.get(1), Some("first"));

    // empty HISTCONTROL allows leading space and consecutive duplicates
    h.clear();
    assert!(h.push_with_control(" spaced", 1, 0, Some("")));
    assert!(h.push_with_control(" spaced", 2, 0, Some("")));
    assert_eq!(h.len(), 2);
}

#[test]
fn history_delete_range_and_out_of_range_error() {
    let hfile = std::env::temp_dir().join(format!("orsh_hist_rng_{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&hfile);
    let script = format!(
        r#"
HISTFILE='{}'
history -c
history -s a
history -s b
history -s c
history -s d
history -d 2-3
history
history -d 99
echo "ERR=$?"
"#,
        hfile.display()
    );
    let (code, out, err) = run_orsh(&script);
    let _ = std::fs::remove_file(&hfile);
    assert_eq!(code, 0);
    assert!(out.contains("    1  a\n    2  d\n"), "out={out}");
    assert!(out.contains("ERR=1\n"));
    assert!(err.contains("out of range"));
}

#[test]
fn compgen_command_signal_glob_and_func() {
    let dir = std::env::temp_dir().join(format!("orsh_cg_glob_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("one.rs"), "").unwrap();
    std::fs::write(dir.join("two.txt"), "").unwrap();

    let script = format!(
        r#"
cd '{}'
echo "G:$(compgen -G '*.rs')"
echo "SIG:$(compgen -A signal SIGK)"
_fgen() {{ COMPREPLY=(x1 x2); }}
echo "FN:$(compgen -F _fgen | tr '\n' ',')"
compgen -c sh | grep -q '^sh$' && echo "CMD_OK"
"#,
        dir.display()
    );
    let (code, out, err) = run_orsh(&script);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "stderr={err}");
    assert!(out.contains("G:one.rs\n"));
    assert!(out.contains("SIG:SIGKILL\n"));
    assert!(out.contains("FN:x1,x2,\n"));
    assert!(out.contains("CMD_OK\n"));
}

#[test]
fn shopt_u_progcomp_disables_programmable_completion() {
    let mut state = ShellState::from_env("orsh".to_owned(), vec![], true, false);
    let mut jobs = JobTable::new();
    eval_str(
        "complete -W 'custom_only' myprog; shopt -u progcomp",
        &mut state,
        &mut jobs,
    );
    let mut eng = CompletionEngine::new();
    let (_, _, cands) = eng.complete_at_mut("myprog custom_", 14, &mut state, &mut jobs);
    assert!(
        !cands.iter().any(|c| c.value == "custom_only"),
        "progcomp=off should bypass custom complete specs"
    );
}

#[test]
fn complete_options_default_and_plusdirs() {
    let dir = std::env::temp_dir().join(format!("orsh_comp_opts_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("subdir_x")).unwrap();
    std::fs::write(dir.join("note_x.txt"), "hi").unwrap();

    let mut state = ShellState::from_env("orsh".to_owned(), vec![], true, false);
    let mut jobs = JobTable::new();
    eval_str(
        &format!(
            "cd '{}' && complete -o default -W 'alpha' myd && complete -o plusdirs -W 'sub_word' myp",
            dir.display()
        ),
        &mut state,
        &mut jobs,
    );
    let mut eng = CompletionEngine::new();
    let (_, _, c1) = eng.complete_at_mut("myd note_", 9, &mut state, &mut jobs);
    assert!(c1.iter().any(|c| c.value == "note_x.txt"));

    let (_, _, c2) = eng.complete_at_mut("myp sub", 7, &mut state, &mut jobs);
    assert!(c2.iter().any(|c| c.value == "sub_word"));
    assert!(c2.iter().any(|c| c.value == "subdir_x/"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gnu_bash_complete_tests_runs_cleanly_with_all_specs() {
    let path = std::path::Path::new("/tmp/gnu-bash-5.2.21/tests/complete.tests");
    if !path.is_file() {
        return;
    }
    let bin = env!("CARGO_BIN_EXE_orsh");
    let out = Command::new(bin)
        .args(["--norc", path.to_str().unwrap()])
        .output()
        .expect("run complete.tests");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout.contains("complete -f -X '!*.+(ps|PS)' gs\n"));
    assert!(stdout.contains("complete -o bashdefault -o filenames -o nospace -F _comp_cd cd\n"));
    assert!(stderr.contains("complete: notthere: no completion specification"));
}

#[test]
fn complete_empty_print_and_default_remove() {
    let (code, out, _) = run_orsh(
        "complete -D -W 'def1 def2'; complete -p -D; complete -r -D; complete -p -D; echo AFTER=$?",
    );
    assert_eq!(code, 0);
    assert!(out.contains("complete -W 'def1 def2' -D\n") && out.contains("AFTER=1\n"));
}
