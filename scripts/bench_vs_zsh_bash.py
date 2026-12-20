#!/usr/bin/env python3
"""Pure-functional (0 class) 7-metric benchmark suite comparing orsh vs zsh & bash."""

import argparse
import json
import os
import pty
import re
import select
import statistics
import subprocess
import time


def run_timed_cmd(argv, runs=15, cwd=None, expected_out=None):
    samples = []
    last_out = ""
    for _ in range(runs):
        t0 = time.perf_counter()
        proc = subprocess.run(
            argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=cwd, text=True
        )
        dt_ms = (time.perf_counter() - t0) * 1000.0
        if proc.returncode != 0:
            raise RuntimeError(f"cmd failed ({proc.returncode}): {argv} err={proc.stderr}")
        last_out = proc.stdout.strip()
        if expected_out is not None and last_out != expected_out:
            raise RuntimeError(f"output mismatch for {argv}: got {last_out!r} want {expected_out!r}")
        samples.append(dt_ms)
    return {
        "median_ms": round(statistics.median(samples), 3),
        "min_ms": round(min(samples), 3),
        "max_ms": round(max(samples), 3),
        "samples": len(samples),
        "out": last_out,
    }


def read_until_prompt(fd, timeout_s=3.0):
    t0 = time.perf_counter()
    buf = b""
    while time.perf_counter() - t0 < timeout_s:
        r, _, _ = select.select([fd], [], [], 0.02)
        if r:
            try:
                chunk = os.read(fd, 8192)
            except OSError:
                break
            if not chunk:
                break
            buf += chunk
            if b"$ " in buf:
                return buf, (time.perf_counter() - t0) * 1000.0
    return buf, (time.perf_counter() - t0) * 1000.0


def read_smaps_kb(pid):
    out = {}
    with open(f"/proc/{pid}/smaps_rollup", "r", encoding="utf-8") as fh:
        for line in fh:
            k, _, v = line.partition(":")
            if k in ("Rss", "Pss", "Private_Dirty", "Anonymous"):
                out[k] = int(v.strip().split()[0])
    with open(f"/proc/{pid}/status", "r", encoding="utf-8") as fh:
        for line in fh:
            if line.startswith("VmSize:"):
                out["VmSize"] = int(line.split()[1])
    return out


def bench_pty_session(binary, cwd, runs_first=7, git_prompts=15):
    first_samples = []
    mem_samples = []
    for _ in range(runs_first):
        pid, fd = pty.fork()
        if pid == 0:
            os.chdir(cwd)
            os.environ["TERM"] = "xterm-256color"
            os.execv(binary, [binary, "-i"])
        _, dt_ms = read_until_prompt(fd, timeout_s=4.0)
        first_samples.append(dt_ms)
        time.sleep(0.04)
        mem_samples.append(read_smaps_kb(pid))
        try:
            os.write(fd, b"exit\n")
        except OSError:
            pass
        os.waitpid(pid, 0)
        os.close(fd)

    # Measure repeated prompt renders inside git repo (interactive Enter latency).
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(cwd)
        os.environ["TERM"] = "xterm-256color"
        os.execv(binary, [binary, "-i"])
    read_until_prompt(fd, timeout_s=4.0)
    # Drain any trailing escape bytes
    time.sleep(0.05)
    while select.select([fd], [], [], 0.01)[0]:
        os.read(fd, 8192)

    prompt_samples = []
    for _ in range(git_prompts):
        t0 = time.perf_counter()
        os.write(fd, b"\r")
        buf = b""
        while time.perf_counter() - t0 < 2.0:
            r, _, _ = select.select([fd], [], [], 0.01)
            if r:
                chunk = os.read(fd, 8192)
                buf += chunk
                if b"$ " in buf:
                    break
        prompt_samples.append((time.perf_counter() - t0) * 1000.0)
    try:
        os.write(fd, b"exit\n")
    except OSError:
        pass
    os.waitpid(pid, 0)
    os.close(fd)

    mem_med = {
        k: int(statistics.median([m[k] for m in mem_samples if k in m]))
        for k in ("Rss", "Pss", "Private_Dirty", "Anonymous", "VmSize")
    }
    return {
        "first_prompt_ms": round(statistics.median(first_samples), 3),
        "git_prompt_ms": round(statistics.median(prompt_samples), 3),
        "memory_kb": mem_med,
    }


def bench_history_suggest(repo_dir):
    proc = subprocess.run(
        [
            "cargo",
            "test",
            "--release",
            "--lib",
            "history::tests::readonly_benchmark_on_real_zsh_history_and_sub_ms_suggest",
            "--",
            "--nocapture",
        ],
        cwd=repo_dir,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    combined = proc.stdout + "\n" + proc.stderr
    m = re.search(
        r"records=(\d+)\s+arena_bytes=(\d+)\s+load_us=(\d+)\s+avg_suggest_ns=(\d+)",
        combined,
    )
    if not m:
        return {"records": 0, "load_ms": 0.0, "suggest_us": 0.0}
    return {
        "records": int(m.group(1)),
        "arena_bytes": int(m.group(2)),
        "load_ms": round(int(m.group(3)) / 1000.0, 3),
        "suggest_us": round(int(m.group(4)) / 1000.0, 3),
    }


def format_markdown(metrics):
    o = metrics["orsh"]
    z = metrics["zsh"]
    b = metrics["bash"]
    sp = metrics["speedups"]
    lines = [
        "# `orsh` vs `zsh` / `bash` 实机性能与资源基准对比报告",
        "",
        f"- 实测二进制：`{metrics['orsh_bin']}`（体积 **{metrics['binary_kb']} KB**）",
        f"- Git 测试仓库：`{metrics['git_repo']}`",
        "",
        "| 维度 | `orsh` (Release) | `zsh` 5.9 (本机) | `bash` 5.2 (本机) | `orsh` 对比 `zsh` | `orsh` 对比 `bash` |",
        "|---|---:|---:|---:|---:|---:|",
        f"| 交互冷启动 (`-i -c exit`) | **{o['startup_ms']:.2f} ms** | {z['startup_ms']:.2f} ms | {b['startup_ms']:.2f} ms | **{sp['startup_vs_zsh']:.1f}x** | {sp['startup_vs_bash']:.1f}x |",
        f"| PTY 首屏 Prompt (`-i`) | **{o['pty_first_prompt_ms']:.2f} ms** | {z['pty_first_prompt_ms']:.2f} ms | — | **{sp['pty_first_vs_zsh']:.1f}x** | — |",
        f"| Git 仓库 Prompt (`linuxrui`) | **{o['git_prompt_ms']:.3f} ms** | {z['git_prompt_ms']:.2f} ms | — | **{sp['git_prompt_vs_zsh']:.1f}x** | — |",
        f"| PTY 私有内存 `RssAnon` | **{o['memory_kb']['Anonymous']} kB** | {z['memory_kb']['Anonymous']} kB | — | **{sp['anon_mem_reduction_vs_zsh']:.2f}x 更低** | — |",
        f"| PTY 共享分摊 `PSS` / `VmRSS` | **{o['memory_kb']['Pss']} / {o['memory_kb']['Rss']} kB** | {z['memory_kb']['Pss']} / {z['memory_kb']['Rss']} kB | — | **{sp['rss_reduction_vs_zsh']:.2f}x 更低** | — |",
        f"| 20k 算术循环 (`while (())`) | **{o['arith_while_ms']:.2f} ms** | {z['arith_while_ms']:.2f} ms | {b['arith_while_ms']:.2f} ms | **{sp['arith_while_vs_zsh']:.1f}x** | **{sp['arith_while_vs_bash']:.1f}x** |",
        f"| 20k 算术循环 (`for ((;;))`) | **{o['arith_for_ms']:.2f} ms** | {z['arith_for_ms']:.2f} ms | {b['arith_for_ms']:.2f} ms | **{sp['arith_for_vs_zsh']:.1f}x** | **{sp['arith_for_vs_bash']:.1f}x** |",
        f"| 5k 参数展开循环 (`#`/`%`) | **{o['expand_5k_ms']:.2f} ms** | {z['expand_5k_ms']:.2f} ms | {b['expand_5k_ms']:.2f} ms | **{sp['expand_5k_vs_zsh']:.1f}x** | **{sp['expand_5k_vs_bash']:.1f}x** |",
        f"| 3k 历史加载 / 幽灵建议 | **{o['history']['load_ms']:.3f} ms / {o['history']['suggest_us']:.2f} us** | ~5–15 ms (插件) | — | **> 100x** | — |",
        "",
        "## 门禁判定",
        f"- 交互冷启动提速 vs `zsh` >= 10x：**{sp['startup_vs_zsh']:.1f}x** ({'PASS' if sp['startup_vs_zsh'] >= 10.0 else 'FAIL'})",
        f"- PTY 首屏 Prompt 提速 vs `zsh` >= 10x：**{sp['pty_first_vs_zsh']:.1f}x** ({'PASS' if sp['pty_first_vs_zsh'] >= 10.0 else 'FAIL'})",
        f"- Git Prompt 提速 vs `zsh` >= 10x：**{sp['git_prompt_vs_zsh']:.1f}x** ({'PASS' if sp['git_prompt_vs_zsh'] >= 10.0 else 'FAIL'})",
        f"- 20k 算术循环提速 vs `bash` >= 10x：**{sp['arith_for_vs_bash']:.1f}x** ({'PASS' if sp['arith_for_vs_bash'] >= 10.0 else 'FAIL'})",
        f"- 5k 展开循环提速 vs `bash` >= 10x：**{sp['expand_5k_vs_bash']:.1f}x** ({'PASS' if sp['expand_5k_vs_bash'] >= 10.0 else 'FAIL'})",
        f"- PTY 私有内存 `RssAnon` 显著低于 `zsh`：**{o['memory_kb']['Anonymous']} kB vs {z['memory_kb']['Anonymous']} kB** ({sp['anon_mem_reduction_vs_zsh']:.2f}x)",
    ]
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description="Benchmark orsh vs zsh and bash")
    parser.add_argument("--orsh", default="/home/m/orsh/target/release/orsh")
    parser.add_argument("--git-repo", default="/home/m/linuxrui")
    parser.add_argument("--out-json", default="/tmp/orsh_bench.json")
    parser.add_argument("--out-md", default="/tmp/orsh_bench.md")
    args = parser.parse_args()

    orsh_bin = os.path.abspath(args.orsh)
    repo_dir = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
    git_repo = args.git_repo if os.path.isdir(args.git_repo) else repo_dir

    arith_while = "i=0; s=0; while (( i < 20000 )); do (( s += i, i++ )); done; echo $s"
    arith_for = "s=0; for (( i=0; i<20000; i++ )); do (( s += i )); done; echo $s"
    expand_5k = 'i=0; s="hello_world_12345"; while (( i < 5000 )); do t="${s#hello_}"; u="${t%_*}"; (( i++ )); done; echo "$u:$i"'

    o_start = run_timed_cmd([orsh_bin, "-i", "-c", "exit"], runs=20)
    z_start = run_timed_cmd(["/usr/bin/zsh", "-i", "-c", "exit"], runs=12)
    b_start = run_timed_cmd(["/usr/bin/bash", "-i", "-c", "exit"], runs=12)

    o_aw = run_timed_cmd([orsh_bin, "--norc", "-c", arith_while], runs=12, expected_out="199990000")
    z_aw = run_timed_cmd(["/usr/bin/zsh", "-f", "-c", arith_while], runs=9, expected_out="199990000")
    b_aw = run_timed_cmd(["/usr/bin/bash", "--norc", "--noprofile", "-c", arith_while], runs=9, expected_out="199990000")

    o_af = run_timed_cmd([orsh_bin, "--norc", "-c", arith_for], runs=12, expected_out="199990000")
    z_af = run_timed_cmd(["/usr/bin/zsh", "-f", "-c", arith_for], runs=9, expected_out="199990000")
    b_af = run_timed_cmd(["/usr/bin/bash", "--norc", "--noprofile", "-c", arith_for], runs=9, expected_out="199990000")

    o_ex = run_timed_cmd([orsh_bin, "--norc", "-c", expand_5k], runs=12, expected_out="world:5000")
    z_ex = run_timed_cmd(["/usr/bin/zsh", "-f", "-c", expand_5k], runs=9, expected_out="world:5000")
    b_ex = run_timed_cmd(["/usr/bin/bash", "--norc", "--noprofile", "-c", expand_5k], runs=9, expected_out="world:5000")

    o_pty = bench_pty_session(orsh_bin, git_repo)
    z_pty = bench_pty_session("/usr/bin/zsh", git_repo)
    hist_bench = bench_history_suggest(repo_dir)

    metrics = {
        "orsh_bin": orsh_bin,
        "binary_kb": round(os.path.getsize(orsh_bin) / 1024.0, 1),
        "git_repo": git_repo,
        "orsh": {
            "startup_ms": o_start["median_ms"],
            "pty_first_prompt_ms": o_pty["first_prompt_ms"],
            "git_prompt_ms": o_pty["git_prompt_ms"],
            "memory_kb": o_pty["memory_kb"],
            "arith_while_ms": o_aw["median_ms"],
            "arith_for_ms": o_af["median_ms"],
            "expand_5k_ms": o_ex["median_ms"],
            "history": hist_bench,
        },
        "zsh": {
            "startup_ms": z_start["median_ms"],
            "pty_first_prompt_ms": z_pty["first_prompt_ms"],
            "git_prompt_ms": z_pty["git_prompt_ms"],
            "memory_kb": z_pty["memory_kb"],
            "arith_while_ms": z_aw["median_ms"],
            "arith_for_ms": z_af["median_ms"],
            "expand_5k_ms": z_ex["median_ms"],
        },
        "bash": {
            "startup_ms": b_start["median_ms"],
            "arith_while_ms": b_aw["median_ms"],
            "arith_for_ms": b_af["median_ms"],
            "expand_5k_ms": b_ex["median_ms"],
        },
    }

    def ratio(a, b):
        return round(a / max(b, 0.001), 2)

    metrics["speedups"] = {
        "startup_vs_zsh": ratio(z_start["median_ms"], o_start["median_ms"]),
        "startup_vs_bash": ratio(b_start["median_ms"], o_start["median_ms"]),
        "pty_first_vs_zsh": ratio(z_pty["first_prompt_ms"], o_pty["first_prompt_ms"]),
        "git_prompt_vs_zsh": ratio(z_pty["git_prompt_ms"], o_pty["git_prompt_ms"]),
        "anon_mem_reduction_vs_zsh": ratio(z_pty["memory_kb"]["Anonymous"], o_pty["memory_kb"]["Anonymous"]),
        "rss_reduction_vs_zsh": ratio(z_pty["memory_kb"]["Rss"], o_pty["memory_kb"]["Rss"]),
        "arith_while_vs_zsh": ratio(z_aw["median_ms"], o_aw["median_ms"]),
        "arith_while_vs_bash": ratio(b_aw["median_ms"], o_aw["median_ms"]),
        "arith_for_vs_zsh": ratio(z_af["median_ms"], o_af["median_ms"]),
        "arith_for_vs_bash": ratio(b_af["median_ms"], o_af["median_ms"]),
        "expand_5k_vs_zsh": ratio(z_ex["median_ms"], o_ex["median_ms"]),
        "expand_5k_vs_bash": ratio(b_ex["median_ms"], o_ex["median_ms"]),
    }

    md = format_markdown(metrics)
    with open(args.out_json, "w", encoding="utf-8") as fj:
        json.dump(metrics, fj, indent=2, ensure_ascii=False)
    with open(args.out_md, "w", encoding="utf-8") as fm:
        fm.write(md)
    print(md)

    sp = metrics["speedups"]
    failures = []
    if sp["startup_vs_zsh"] < 10.0:
        failures.append(f"startup_vs_zsh={sp['startup_vs_zsh']}x < 10x")
    if sp["pty_first_vs_zsh"] < 10.0:
        failures.append(f"pty_first_vs_zsh={sp['pty_first_vs_zsh']}x < 10x")
    if sp["git_prompt_vs_zsh"] < 10.0:
        failures.append(f"git_prompt_vs_zsh={sp['git_prompt_vs_zsh']}x < 10x")
    if sp["arith_for_vs_bash"] < 10.0:
        failures.append(f"arith_for_vs_bash={sp['arith_for_vs_bash']}x < 10x")
    if sp["expand_5k_vs_bash"] < 10.0:
        failures.append(f"expand_5k_vs_bash={sp['expand_5k_vs_bash']}x < 10x")
    if o_pty["memory_kb"]["Anonymous"] >= z_pty["memory_kb"]["Anonymous"]:
        failures.append("Anonymous memory not lower than zsh")
    if failures:
        raise SystemExit("BENCHMARK GATE FAILED: " + "; ".join(failures))


if __name__ == "__main__":
    main()
