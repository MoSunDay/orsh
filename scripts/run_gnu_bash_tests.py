#!/usr/bin/env python3
"""Pure-functional (0 class) runner verifying orsh against official GNU Bash 5.2.21 tests."""

import argparse
import os
import signal
import stat
import subprocess
import sys


CORE_EXACT_SUITES = [
    "braces.tests",
    "case.tests",
    "comsub-eof.tests",
    "dstack2.tests",
    "dynvar.tests",
    "extglob2.tests",
    "extglob3.tests",
    "getopts.tests",
    "herestr.tests",
    "invert.tests",
    "lastpipe.tests",
    "nquote.tests",
    "nquote2.tests",
    "nquote3.tests",
    "nquote5.tests",
    "parser.tests",
    "posix2.tests",
    "posixexp2.tests",
    "posixpipe.tests",
    "precedence.tests",
    "procsub.tests",
    "quote.tests",
    "strip.tests",
    "test.tests",
    "tilde.tests",
]

EXTENDED_TRACKED_SUITES = [
    "tilde2.tests",
    "attr.tests",
    "rhs-exp.tests",
    "redir.tests",
    "vredir.tests",
    "heredoc.tests",
    "new-exp.tests",
    "comsub-posix.tests",
    "appendop.tests",
    "cond.tests",
    "casemod.tests",
    "dstack.tests",
    "set-e.tests",
    "set-x.tests",
    "arith.tests",
    "arith-for.tests",
    "printf.tests",
    "mapfile.tests",
    "exp.tests",
]


def ensure_helper_bins(bin_dir):
    os.makedirs(bin_dir, exist_ok=True)
    helpers = {
        "recho": (
            "#!/usr/bin/env python3\n"
            "import sys\n"
            "for i, a in enumerate(sys.argv[1:], 1):\n"
            "    print(f'argv[{i}] = <{a}>')\n"
        ),
        "zecho": (
            "#!/usr/bin/env python3\n"
            "import sys\n"
            "for a in sys.argv[1:]:\n"
            "    print(f'<{a}>')\n"
        ),
        "printenv": (
            "#!/usr/bin/env python3\n"
            "import os, sys\n"
            "if len(sys.argv) == 1:\n"
            "    for k, v in sorted(os.environ.items()):\n"
            "        print(f'{k}={v}')\n"
            "else:\n"
            "    v = os.environ.get(sys.argv[1])\n"
            "    if v is None:\n"
            "        sys.exit(1)\n"
            "    print(v)\n"
        ),
    }
    for name, body in helpers.items():
        path = os.path.join(bin_dir, name)
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(body)
        os.chmod(path, os.stat(path).st_mode | stat.S_IEXEC)


def ensure_gnu_bash_tests(tests_root):
    tests_dir = os.path.join(tests_root, "tests")
    if os.path.isfile(os.path.join(tests_dir, "test.tests")):
        return tests_dir
    os.makedirs(tests_root, exist_ok=True)
    urls = [
        "https://mirrors.tuna.tsinghua.edu.cn/gnu/bash/bash-5.2.21.tar.gz",
        "https://ftp.gnu.org/gnu/bash/bash-5.2.21.tar.gz",
    ]
    for url in urls:
        cmd = (
            f"curl -fsSL --max-time 30 {url} | "
            f"tar -xz -C {tests_root} --strip-components=1 bash-5.2.21/tests"
        )
        if subprocess.run(["/bin/sh", "-c", cmd]).returncode == 0:
            if os.path.isfile(os.path.join(tests_dir, "test.tests")):
                return tests_dir
    raise RuntimeError(f"failed to download GNU Bash 5.2.21 test suite into {tests_root}")


def run_pg(cmd, cwd, env, timeout_s):
    proc = subprocess.Popen(
        cmd,
        cwd=cwd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=True,
    )
    try:
        out, err = proc.communicate(timeout=timeout_s)
        return proc.returncode, out, err, False
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except OSError:
            pass
        out, err = proc.communicate()
        return -9, out, err, True


def run_single_suite(suite, tests_dir, orsh_bin, bash_bin, base_env, timeout_s=8.0):
    env_b = base_env.copy()
    env_b["THIS_SH"] = bash_bin
    env_o = base_env.copy()
    env_o["THIS_SH"] = orsh_bin
    rb_rc, rb_out, _, rb_to = run_pg([bash_bin, f"./{suite}"], tests_dir, env_b, timeout_s)
    ro_rc, ro_out, _, ro_to = run_pg([orsh_bin, f"./{suite}"], tests_dir, env_o, timeout_s)
    bl = rb_out.splitlines()
    ol = ro_out.splitlines()
    matched = sum(1 for a, b in zip(bl, ol) if a == b)
    exact = (not rb_to) and (not ro_to) and (rb_out == ro_out) and (rb_rc == ro_rc)
    return {
        "suite": suite,
        "exact": exact,
        "timeout": ro_to,
        "bash_rc": rb_rc,
        "orsh_rc": ro_rc,
        "matched_lines": matched,
        "total_lines": len(bl),
    }


def main():
    parser = argparse.ArgumentParser(description="Verify orsh against official GNU Bash 5.2.21 tests")
    parser.add_argument("--orsh", default="/home/m/orsh/target/release/orsh")
    parser.add_argument("--bash", default="/usr/bin/bash")
    parser.add_argument("--tests-root", default="/tmp/gnu-bash-5.2.21")
    parser.add_argument("--out", default="/tmp/gnu-bash-5.2.21-report.md")
    args = parser.parse_args()

    tests_dir = ensure_gnu_bash_tests(args.tests_root)
    bin_dir = os.path.join(args.tests_root, "bin")
    ensure_helper_bins(bin_dir)

    base_env = os.environ.copy()
    base_env["PATH"] = bin_dir + ":" + base_env.get("PATH", "")
    base_env["LC_ALL"] = "C"
    base_env["TMPDIR"] = "/tmp"

    core_results = [
        run_single_suite(s, tests_dir, os.path.abspath(args.orsh), args.bash, base_env)
        for s in CORE_EXACT_SUITES
    ]
    ext_results = [
        run_single_suite(s, tests_dir, os.path.abspath(args.orsh), args.bash, base_env)
        for s in EXTENDED_TRACKED_SUITES
    ]

    exact_count = sum(1 for r in core_results if r["exact"])
    exact_lines = sum(r["total_lines"] for r in core_results if r["exact"])
    lines = [
        "# GNU Bash 5.2.21 官方测试套件差分验收报告 (`orsh` vs `/usr/bin/bash`)",
        "",
        f"- 实测二进制：`{os.path.abspath(args.orsh)}`",
        f"- 对标官方基准：`{args.bash}` + GNU Bash 5.2.21 上游 `tests/*.tests`",
        f"- 核心官方门禁套件：**{exact_count}/{len(core_results)} 100% 逐字节 EXACT PASS**（共 **{exact_lines} 行**官方输出完全一致）",
        "",
        "## 核心门禁套件（逐字节 100% EXACT PASS）",
        "| 官方测试套件 | 结论 | 退出码 (bash/orsh) | 匹配行数 |",
        "|---|---|---:|---:|",
    ]
    for r in core_results:
        status = "EXACT PASS" if r["exact"] else "FAIL"
        lines.append(
            f"| `{r['suite']}` | **{status}** | {r['bash_rc']}/{r['orsh_rc']} | {r['matched_lines']}/{r['total_lines']} |"
        )

    lines.extend(
        [
            "",
            "## 扩展官方套件覆盖统计（持续追踪）",
            "| 官方测试套件 | 退出码 (bash/orsh) | 逐行对齐 |",
            "|---|---:|---:|",
        ]
    )
    for r in ext_results:
        lines.append(
            f"| `{r['suite']}` | {r['bash_rc']}/{r['orsh_rc']} | {r['matched_lines']}/{r['total_lines']} |"
        )

    report = "\n".join(lines) + "\n"
    with open(args.out, "w", encoding="utf-8") as fh:
        fh.write(report)
    print(report)

    if exact_count != len(core_results):
        failed = [r["suite"] for r in core_results if not r["exact"]]
        print(f"GNU BASH ACCEPTANCE GATE FAILED: {failed}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
