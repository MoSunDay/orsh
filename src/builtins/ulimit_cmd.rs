//! POSIX/Bash `ulimit` builtin backed by `libc::getrlimit` and `libc::setrlimit`.

use std::io::Write;

use crate::exec::ExecFlow;

#[derive(Clone, Copy)]
struct LimitSpec {
    flag: char,
    desc: &'static str,
    unit: &'static str,
    resource: libc::__rlimit_resource_t,
    factor: u64,
}

const SPECS: &[LimitSpec] = &[
    LimitSpec {
        flag: 'c',
        desc: "core file size",
        unit: "blocks",
        resource: libc::RLIMIT_CORE,
        factor: 512,
    },
    LimitSpec {
        flag: 'd',
        desc: "data seg size",
        unit: "kbytes",
        resource: libc::RLIMIT_DATA,
        factor: 1024,
    },
    LimitSpec {
        flag: 'f',
        desc: "file size",
        unit: "blocks",
        resource: libc::RLIMIT_FSIZE,
        factor: 512,
    },
    LimitSpec {
        flag: 'l',
        desc: "max locked memory",
        unit: "kbytes",
        resource: libc::RLIMIT_MEMLOCK,
        factor: 1024,
    },
    LimitSpec {
        flag: 'm',
        desc: "max memory size",
        unit: "kbytes",
        resource: libc::RLIMIT_RSS,
        factor: 1024,
    },
    LimitSpec {
        flag: 'n',
        desc: "open files",
        unit: "",
        resource: libc::RLIMIT_NOFILE,
        factor: 1,
    },
    LimitSpec {
        flag: 's',
        desc: "stack size",
        unit: "kbytes",
        resource: libc::RLIMIT_STACK,
        factor: 1024,
    },
    LimitSpec {
        flag: 't',
        desc: "cpu time",
        unit: "seconds",
        resource: libc::RLIMIT_CPU,
        factor: 1,
    },
    LimitSpec {
        flag: 'u',
        desc: "max user processes",
        unit: "",
        resource: libc::RLIMIT_NPROC,
        factor: 1,
    },
    LimitSpec {
        flag: 'v',
        desc: "virtual memory",
        unit: "kbytes",
        resource: libc::RLIMIT_AS,
        factor: 1024,
    },
];

pub fn cmd_ulimit(args: &[String]) -> ExecFlow {
    let mut soft = false;
    let mut hard = false;
    let mut show_all = false;
    let mut flags: Vec<char> = Vec::new();
    let mut idx = 0;

    while idx < args.len() {
        let a = &args[idx];
        if a == "--" {
            idx += 1;
            break;
        }
        if !a.starts_with('-') || a.len() == 1 {
            break;
        }
        for ch in a[1..].chars() {
            match ch {
                'S' => soft = true,
                'H' => hard = true,
                'a' => show_all = true,
                c if find_spec(c).is_some() => flags.push(c),
                _ => {
                    let _ = writeln!(std::io::stderr(), "orsh: ulimit: -{ch}: invalid option");
                    return ExecFlow::Normal(2);
                }
            }
        }
        idx += 1;
    }

    if show_all {
        let use_hard = hard && !soft;
        let mut out = std::io::stdout().lock();
        for sp in SPECS {
            if let Ok(rl) = get_rlimit(sp.resource) {
                let raw = if use_hard { rl.rlim_max } else { rl.rlim_cur };
                let unit_part = if sp.unit.is_empty() {
                    format!("(-{})", sp.flag)
                } else {
                    format!("({}, -{})", sp.unit, sp.flag)
                };
                let label = format!("{} {unit_part}", sp.desc);
                let _ = writeln!(out, "{label:<36} {}", fmt_limit(raw, sp.factor));
            }
        }
        return ExecFlow::Normal(0);
    }

    if flags.is_empty() {
        flags.push('f');
    }

    if let Some(val_arg) = args.get(idx) {
        let sp = find_spec(*flags.last().unwrap()).unwrap();
        let mut rl = match get_rlimit(sp.resource) {
            Ok(r) => r,
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "orsh: ulimit: {e}");
                return ExecFlow::Normal(1);
            }
        };
        let target: libc::rlim_t = match val_arg.as_str() {
            "unlimited" => libc::RLIM_INFINITY,
            "soft" => rl.rlim_cur,
            "hard" => rl.rlim_max,
            s => match s.parse::<u64>() {
                Ok(n) => n.saturating_mul(sp.factor) as libc::rlim_t,
                Err(_) => {
                    let _ = writeln!(std::io::stderr(), "orsh: ulimit: {s}: invalid number");
                    return ExecFlow::Normal(1);
                }
            },
        };
        let set_both = !soft && !hard;
        if soft || set_both {
            rl.rlim_cur = target;
        }
        if hard || set_both {
            rl.rlim_max = target;
        }
        if let Err(e) = set_rlimit(sp.resource, &rl) {
            let _ = writeln!(std::io::stderr(), "orsh: ulimit: cannot modify limit: {e}");
            return ExecFlow::Normal(1);
        }
        return ExecFlow::Normal(0);
    }

    let use_hard = hard && !soft;
    let mut out = std::io::stdout().lock();
    for ch in &flags {
        let sp = find_spec(*ch).unwrap();
        match get_rlimit(sp.resource) {
            Ok(rl) => {
                let raw = if use_hard { rl.rlim_max } else { rl.rlim_cur };
                if flags.len() > 1 {
                    let _ = writeln!(
                        out,
                        "{} (-{}) {}",
                        sp.desc,
                        sp.flag,
                        fmt_limit(raw, sp.factor)
                    );
                } else {
                    let _ = writeln!(out, "{}", fmt_limit(raw, sp.factor));
                }
            }
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "orsh: ulimit: {e}");
                return ExecFlow::Normal(1);
            }
        }
    }
    ExecFlow::Normal(0)
}

fn find_spec(ch: char) -> Option<LimitSpec> {
    SPECS.iter().copied().find(|s| s.flag == ch)
}

fn fmt_limit(raw: libc::rlim_t, factor: u64) -> String {
    if raw == libc::RLIM_INFINITY {
        "unlimited".to_owned()
    } else {
        (raw / factor).to_string()
    }
}

fn get_rlimit(res: libc::__rlimit_resource_t) -> std::io::Result<libc::rlimit> {
    let mut rl = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: Valid `rlimit` struct pointer passed to POSIX `getrlimit`.
    if unsafe { libc::getrlimit(res, &mut rl) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(rl)
}

fn set_rlimit(res: libc::__rlimit_resource_t, rl: &libc::rlimit) -> std::io::Result<()> {
    // SAFETY: Valid `rlimit` struct pointer passed to POSIX `setrlimit`.
    if unsafe { libc::setrlimit(res, rl) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
