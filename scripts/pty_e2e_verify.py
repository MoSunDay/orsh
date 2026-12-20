#!/usr/bin/env python3
"""Pure-functional (0 class) real-PTY E2E test suite verifying 14 interactive orsh scenarios."""

import argparse
import fcntl
import os
import pty
import re
import select
import shutil
import struct
import sys
import tempfile
import termios
import time


ANSI_RE = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07]*\x07")


def strip_ansi(raw):
    text = raw.decode("utf-8", errors="replace") if isinstance(raw, bytes) else raw
    return ANSI_RE.sub("", text)


def spawn_pty(argv, env_overrides=None, cwd=None, cols=120, rows=35):
    pid, fd = pty.fork()
    if pid == 0:
        if cwd:
            os.chdir(cwd)
        os.environ["TERM"] = "xterm-256color"
        if env_overrides:
            for k, v in env_overrides.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
        os.execv(argv[0], argv)
    winsz = struct.pack("HHHH", rows, cols, 0, 0)
    try:
        fcntl.ioctl(fd, termios.TIOCSWINSZ, winsz)
    except OSError:
        pass
    return pid, fd


def read_until(fd, predicate, timeout_s=4.0):
    buf = b""
    cpr_handled = 0
    deadline = time.perf_counter() + timeout_s
    while time.perf_counter() < deadline:
        rem = max(0.01, min(0.05, deadline - time.perf_counter()))
        r, _, _ = select.select([fd], [], [], rem)
        if r:
            try:
                chunk = os.read(fd, 8192)
            except OSError:
                break
            if not chunk:
                break
            buf += chunk
            # Answer terminal Device Status Report (`ESC[6n`) like xterm/terminator for fzf --height.
            cpr_count = buf.count(b"\x1b[6n")
            while cpr_handled < cpr_count:
                try:
                    os.write(fd, b"\x1b[10;1R")
                except OSError:
                    break
                cpr_handled += 1
            if predicate(buf):
                return buf, True
    return buf, predicate(buf)


def drain_pty(fd, wait_s=0.05):
    out = b""
    deadline = time.perf_counter() + wait_s
    while time.perf_counter() < deadline:
        r, _, _ = select.select([fd], [], [], 0.01)
        if r:
            try:
                chunk = os.read(fd, 8192)
            except OSError:
                break
            if not chunk:
                break
            out += chunk
    return out


def close_pty(pid, fd):
    try:
        os.write(fd, b"\x04")
        time.sleep(0.05)
        os.write(fd, b"exit\r")
    except OSError:
        pass
    deadline = time.perf_counter() + 1.5
    while time.perf_counter() < deadline:
        wpid, _ = os.waitpid(pid, os.WNOHANG)
        if wpid == pid:
            os.close(fd)
            return
        time.sleep(0.02)
    try:
        os.kill(pid, 9)
    except OSError:
        pass
    try:
        os.waitpid(pid, 0)
    except OSError:
        pass
    os.close(fd)


def prepare_isolated_histfile(tmpdir):
    dst = os.path.join(tmpdir, "test_zsh_history")
    src = os.path.expanduser("~/.zsh_history")
    if os.path.isfile(src):
        shutil.copyfile(src, dst)
    with open(dst, "ab") as fh:
        fh.write(b": 1700009001:0;echo ORSH_AUTOSUGGEST_TARGET_777\n")
        fh.write(b": 1700009002:0;echo ORSH_FZF_CTRLR_MAGIC_888\n")
    return dst


def has_prompt(buf):
    return b"$ " in buf


def run_all_scenarios(orsh_bin):
    tmpdir = tempfile.mkdtemp(prefix="orsh_pty_e2e_")
    histfile = prepare_isolated_histfile(tmpdir)
    work_dir = os.path.join(tmpdir, "work")
    os.makedirs(work_dir, exist_ok=True)
    with open(os.path.join(work_dir, "report_alpha.txt"), "w", encoding="utf-8") as f:
        f.write("ALPHA_CONTENT\n")
    with open(os.path.join(work_dir, "report_beta.txt"), "w", encoding="utf-8") as f:
        f.write("BETA_CONTENT\n")

    results = []

    def record(idx, name, ok, detail):
        results.append({"id": idx, "name": name, "ok": ok, "detail": detail})

    try:
        # Scenarios 1, 2, 3, 7, 8, 9, 10 in one clean interactive session
        pid, fd = spawn_pty([orsh_bin, "-i"], env_overrides={"HISTFILE": histfile}, cwd=work_dir)
        try:
            # 1. First-screen ys theme prompt
            b1, ok1 = read_until(fd, has_prompt, 4.0)
            p1 = strip_ansi(b1)
            ys_ok = ok1 and ("# " in p1) and (" @ " in p1) and (" in " in p1) and ("$ " in p1)
            record(1, "ys 主题首屏渲染", ys_ok, p1.strip().splitlines()[-2:] if p1.strip() else [])

            # 2. Git repo prompt (/home/m/linuxrui)
            git_repo = "/home/m/linuxrui" if os.path.isdir("/home/m/linuxrui/.git") else "/home/m/orsh"
            os.write(fd, f"cd {git_repo}\r".encode())
            b2, ok2 = read_until(fd, lambda b: b"on" in b and b"git:" in b and b"$ " in b, 4.0)
            p2 = strip_ansi(b2)
            git_ok = ok2 and ("on git:" in p2) and ((" o " in p2) or (" x " in p2))
            record(2, "Git 仓库实时状态 (on git:<branch> o/x)", git_ok, p2.strip().splitlines()[-2:] if p2.strip() else [])

            # 3. Non-zero exit renders C:<exit_code>
            os.write(fd, b"false\r")
            b3, ok3 = read_until(fd, lambda b: b"C:" in b and b"$ " in b, 4.0)
            p3 = strip_ansi(b3)
            err_ok = ok3 and ("C:1" in p3)
            record(3, "失败退出码 C:1 提示符渲染", err_ok, "C:1 detected" if err_ok else p3[-160:])

            # 4. Inline ghost autosuggestions + Right arrow accept + execute
            os.write(fd, b"echo ORSH_AUTOSUGGEST_")
            b4a, _ = read_until(fd, lambda b: b"TARGET_777" in b, 2.0)
            os.write(fd, b"\x1b[C\r")
            b4b, ok4 = read_until(fd, lambda b: b"ORSH_AUTOSUGGEST_TARGET_777" in b and b"$ " in b, 3.0)
            p4 = strip_ansi(b4a + b4b)
            as_ok = ok4 and ("ORSH_AUTOSUGGEST_TARGET_777" in p4)
            record(4, ".zsh_history 幽灵建议 + Right 键采纳执行", as_ok, "accepted & printed" if as_ok else p4[-160:])

            # 5. Tab completion menu + navigation + Enter accept
            os.write(fd, f"cd {work_dir}\r".encode())
            read_until(fd, has_prompt, 3.0)
            drain_pty(fd)
            os.write(fd, b"cat rep\t")
            b5a, ok5a = read_until(fd, lambda b: b"report_alpha.txt" in b and b"report_beta.txt" in b, 3.0)
            os.write(fd, b"\t\r\r")
            b5b, ok5b = read_until(fd, lambda b: b"BETA_CONTENT" in b and b"$ " in b, 3.0)
            tab_ok = ok5a and ok5b
            record(5, "Tab 上下文补全与交互菜单选择", tab_ok, "selected report_beta.txt" if tab_ok else strip_ansi(b5a + b5b)[-180:])

            # 7. Ctrl+C interrupts foreground sleep without exiting orsh
            os.write(fd, b"sleep 30\r")
            time.sleep(0.15)
            os.write(fd, b"\x03")
            b7a, _ = read_until(fd, has_prompt, 3.0)
            os.write(fd, b"echo STILL_ALIVE_7\r")
            b7b, ok7 = read_until(fd, lambda b: b"STILL_ALIVE_7" in b and b"$ " in b, 3.0)
            record(7, "Ctrl+C 中断前台 sleep 30 且 Shell 存活", ok7, "recovered & alive" if ok7 else strip_ansi(b7a + b7b)[-160:])

            # 8. Background job control: sleep 0.4 & + jobs + wait
            drain_pty(fd)
            os.write(fd, b"sleep 0.4 &\r")
            b8a, _ = read_until(fd, lambda b: b"[1]" in b and b.rfind(b"$ ") > b.find(b"[1]"), 3.0)
            drain_pty(fd)
            os.write(fd, b"jobs; wait; echo JOB_DONE_8_OUT\r")
            b8b, ok8 = read_until(fd, lambda b: b"\r\nJOB_DONE_8_OUT" in b, 4.0)
            p8 = strip_ansi(b8a + b8b)
            job_ok = ok8 and ("[1]" in p8) and ("Running" in p8)
            record(8, "后台作业 sleep & + jobs + wait", job_ok, "job tracked & reaped" if job_ok else p8[-180:])

            # 9. Compat: OMZ git aliases + ag-tmux.sh + xconsoler ^g bindkey
            drain_pty(fd)
            os.write(fd, b"type gst gco ag al ad ar ac; bindkey; echo COMPAT_END_9\r")
            b9, ok9 = read_until(fd, lambda b: b"\r\nCOMPAT_END_9" in b, 3.0)
            p9 = strip_ansi(b9)
            compat_ok = ok9 and ("git status" in p9) and ("git checkout" in p9)
            if os.path.isfile(os.path.expanduser("~/.local/lib/antigravity/ag-tmux.sh")):
                compat_ok = compat_ok and ("ag is a function" in p9) and ("al is a function" in p9)
            if shutil.which("xconsoler"):
                compat_ok = compat_ok and ("xconsoler_invoke" in p9)
            record(9, "OMZ 别名 + ag-tmux.sh + xconsoler Ctrl+G 绑定", compat_ok, "all compat hooks present" if compat_ok else p9[-240:])

            # 10. Multiline if/then/fi continuation + exit code
            drain_pty(fd)
            os.write(fd, b"if true; then\r")
            b10a, ok10a = read_until(fd, lambda b: b"> " in b, 3.0)
            os.write(fd, b"echo MULTILINE_OK_10\r")
            read_until(fd, lambda b: b"> " in b, 2.0)
            os.write(fd, b"fi\r")
            b10b, ok10b = read_until(fd, lambda b: "\nMULTILINE_OK_10" in strip_ansi(b), 3.0)
            ml_ok = ok10a and ok10b
            record(10, "多行 if/then/fi 续行编辑与执行", ml_ok, "PS2 & execution OK" if ml_ok else strip_ansi(b10a + b10b)[-160:])
        finally:
            close_pty(pid, fd)

        # Scenario 6: Built-in Ctrl+R fzf activation in a fresh PTY (--norc proves built-in!)
        pid2, fd2 = spawn_pty([orsh_bin, "-i", "--norc"], env_overrides={"HISTFILE": histfile}, cwd=work_dir)
        try:
            read_until(fd2, has_prompt, 3.0)
            drain_pty(fd2)
            os.write(fd2, b"\x12")
            read_until(fd2, lambda b: b"/" in b or b">" in b, 3.0)
            os.write(fd2, b"CTRLR_MAGIC_888")
            read_until(fd2, lambda b: b"1/" in b, 3.0)
            os.write(fd2, b"\r")
            b6a, ok6a = read_until(fd2, lambda b: b"ORSH_FZF_CTRLR_MAGIC_888" in b, 3.0)
            os.write(fd2, b"\r")
            b6b, ok6b = read_until(fd2, lambda b: "\nORSH_FZF_CTRLR_MAGIC_888" in strip_ansi(b), 3.0)
            fzf_ok = ok6a and ok6b
            record(6, "原生内置 Ctrl+R 唤起 fzf 模糊历史检索（--norc 开箱可用）", fzf_ok, "selected & ran magic cmd" if fzf_ok else strip_ansi(b6a + b6b)[-200:])
        finally:
            close_pty(pid2, fd2)

        # Scenario 11: Native pure-Rust zero-fork Ctrl+R TUI (ORSH_FZF_MODE=native, minimal PATH)
        pid11, fd11 = spawn_pty(
            [orsh_bin, "-i", "--norc"],
            env_overrides={"HISTFILE": histfile, "ORSH_FZF_MODE": "native", "PATH": "/usr/bin:/bin"},
            cwd=work_dir,
        )
        try:
            read_until(fd11, has_prompt, 3.0)
            drain_pty(fd11)
            os.write(fd11, b"\x12")
            b11p, ok11p = read_until(fd11, lambda b: b"HIST>" in b, 3.0)
            os.write(fd11, b"CTRLR_MAGIC_888")
            read_until(fd11, lambda b: b"1/" in b, 3.0)
            os.write(fd11, b"\r")
            b11a, ok11a = read_until(fd11, lambda b: b"ORSH_FZF_CTRLR_MAGIC_888" in b, 3.0)
            os.write(fd11, b"\r")
            b11b, ok11b = read_until(fd11, lambda b: "\nORSH_FZF_CTRLR_MAGIC_888" in strip_ansi(b), 3.0)
            ok11 = ok11p and ok11a and ok11b
            record(11, "纯 Rust 零 fork 原生 Ctrl+R TUI (ORSH_FZF_MODE=native)", ok11, "HIST> TUI zero-fork OK" if ok11 else strip_ansi(b11p + b11a + b11b)[-180:])
        finally:
            close_pty(pid11, fd11)

        # Scenario 12: External fzf fallback mode (ORSH_FZF_MODE=external + CPR response)
        pid12, fd12 = spawn_pty(
            [orsh_bin, "-i", "--norc"],
            env_overrides={"HISTFILE": histfile, "ORSH_FZF_MODE": "external"},
            cwd=work_dir,
        )
        try:
            read_until(fd12, has_prompt, 3.0)
            drain_pty(fd12)
            os.write(fd12, b"\x12")
            read_until(fd12, lambda b: b"/" in b or b">" in b, 3.0)
            os.write(fd12, b"CTRLR_MAGIC_888")
            read_until(fd12, lambda b: b"1/" in b, 3.0)
            os.write(fd12, b"\r")
            b12a, ok12a = read_until(fd12, lambda b: b"ORSH_FZF_CTRLR_MAGIC_888" in b, 3.0)
            os.write(fd12, b"\r")
            b12b, ok12b = read_until(fd12, lambda b: "\nORSH_FZF_CTRLR_MAGIC_888" in strip_ansi(b), 3.0)
            ok12 = ok12a and ok12b
            record(12, "外部 fzf 回退模式 (ORSH_FZF_MODE=external)", ok12, "external fzf fallback OK" if ok12 else strip_ansi(b12a + b12b)[-180:])
        finally:
            close_pty(pid12, fd12)

        # Scenarios 13 & 14: Live theme/PS1 hot-switch + PROMPT_COMMAND + Programmable complete -W/-F
        pid13, fd13 = spawn_pty([orsh_bin, "-i", "--norc"], env_overrides={"HISTFILE": histfile}, cwd=work_dir)
        try:
            read_until(fd13, has_prompt, 3.0)
            drain_pty(fd13)
            # 13: PROMPT_COMMAND + gentoo -> unset ZSH_THEME; PS1 -> avit
            os.write(fd13, b"PC_CNT=0; PROMPT_COMMAND='PC_CNT=$((PC_CNT+1))'; ZSH_THEME=gentoo; echo T13_G\r")
            b13a, ok13a = read_until(fd13, lambda b: b"T13_G\r\n" in b and b"@" in b.split(b"T13_G\r\n", 1)[1], 3.0)
            drain_pty(fd13)
            os.write(fd13, b"echo PC=$PC_CNT; unset ZSH_THEME; PS1='HOTPS1:\\W\\$ '\r")
            b13b, ok13b = read_until(fd13, lambda b: b"HOTPS1:work$ " in b, 3.0)
            drain_pty(fd13)
            os.write(fd13, b"ZSH_THEME=avit\r")
            b13c, ok13c = read_until(fd13, lambda b: "\u25b6".encode() in b, 3.0)
            p13 = strip_ansi(b13a + b13b + b13c)
            ok13 = ok13a and ok13b and ok13c and ("PC=1" in p13 or "PC=2" in p13)
            record(13, "ZSH_THEME/PS1 实时热切换与 PROMPT_COMMAND 执行", ok13, "gentoo -> PS1 -> avit + PROMPT_COMMAND OK" if ok13 else p13[-200:])

            # 14: Programmable complete -W & complete -F Tab completion
            drain_pty(fd13)
            os.write(fd13, b"complete -W 'alpha beta gamma' mycmd; _f14() { COMPREPLY=( $(compgen -W 'deploy describe' -- \"$2\") ); }; complete -F _f14 ops14; echo READY_14\r")
            read_until(fd13, lambda b: b"READY_14\r\n" in b and "\u25b6".encode() in b.split(b"READY_14\r\n", 1)[1], 3.0)
            drain_pty(fd13)
            os.write(fd13, b"mycmd al\t")
            b14a, ok14a = read_until(fd13, lambda b: b"alpha " in b, 3.0)
            os.write(fd13, b"\x15ops14 de\t")
            b14b, ok14b = read_until(fd13, lambda b: b"deploy" in b and b"describe" in b, 3.0)
            ok14 = ok14a and ok14b
            record(14, "可编程 Bash 补全 complete -W / -F 实时 Tab 补全与菜单", ok14, "-W & -F COMPREPLY Tab OK" if ok14 else strip_ansi(b14a + b14b)[-200:])
        finally:
            close_pty(pid13, fd13)
    finally:
        shutil.rmtree(tmpdir, ignore_errors=True)

    results.sort(key=lambda r: r["id"])
    return results


def main():
    parser = argparse.ArgumentParser(description="Real PTY E2E verification for orsh")
    parser.add_argument("--bin", default="/home/m/orsh/target/release/orsh")
    parser.add_argument("--out", default="/tmp/orsh_pty_e2e.md")
    args = parser.parse_args()

    orsh_bin = os.path.abspath(args.bin)
    results = run_all_scenarios(orsh_bin)
    passed = sum(1 for r in results if r["ok"])

    lines = [
        "# `orsh` 真实 PTY 全交互 E2E 验收报告",
        "",
        f"- 实测二进制：`{orsh_bin}`",
        f"- 总计：**{passed}/{len(results)} PASS**（历史文件已隔离至临时目录，未改动用户真实 `~/.zsh_history`）",
        "",
        "| # | 交互场景 | 结果 | 详情 |",
        "|---:|---|---|---|",
    ]
    for r in results:
        status = "PASS" if r["ok"] else "FAIL"
        lines.append(f"| {r['id']} | {r['name']} | **{status}** | `{r['detail']}` |")

    report = "\n".join(lines) + "\n"
    with open(args.out, "w", encoding="utf-8") as fh:
        fh.write(report)
    print(report)
    if passed != len(results):
        sys.exit(1)


if __name__ == "__main__":
    main()
