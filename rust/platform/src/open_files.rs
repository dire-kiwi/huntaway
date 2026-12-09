//! How many files this process may have open. A login shell and systemd give 1024 and let a process ask for far more:
//! each agent, terminal and socket takes some, so the server asks at its start, as Node does for the TypeScript host.

/// Raises the limit to the most this process may have. What it starts inherits it, as Node's children do.
pub fn raise() {
    let Some(mut limit) = get() else { return };
    let (mut least, mut most) = (limit.rlim_cur, limit.rlim_max);
    if least >= most || set(&limit_of(most, limit)) {
        return;
    }
    // macOS says there's no limit and refuses more than the kernel's own: the most it takes is searched for, as Node
    // does, from no more than anyone needs.
    most = most.min(1 << 20);
    while least + 1 < most {
        limit.rlim_cur = least + (most - least) / 2;
        if set(&limit) {
            least = limit.rlim_cur;
        } else {
            most = limit.rlim_cur;
        }
    }
}

fn limit_of(soft: libc::rlim_t, limit: libc::rlimit) -> libc::rlimit {
    libc::rlimit {
        rlim_cur: soft,
        ..limit
    }
}

fn get() -> Option<libc::rlimit> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit(2) writes the struct it's given, which outlives the call.
    (unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } == 0).then_some(limit)
}

fn set(limit: &libc::rlimit) -> bool {
    // SAFETY: setrlimit(2) only reads the struct it's given.
    unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, limit) == 0 }
}
