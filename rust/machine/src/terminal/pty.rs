//! A minimal pseudo-terminal (apps/server/src/terminal/Pty.ts; docs/plan/06-server.md, Terminal): run a command as the
//! session leader of a new terminal, read and write the terminal's other side, and resize it.
//!
//! The TypeScript host has no `openpty` and runs a Python helper for this; here it is the system's own pty, so
//! `python3` isn't needed. The first size is set before the command starts (HE-74: a resize that comes at once is the
//! size the command gets). Dropping the [`PtyProcess`] hangs the terminal up: its side is closed, and the command is
//! sent `SIGHUP`, as the helper's end does.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::process::Stdio;
use std::sync::Arc;

use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

/// What goes into the terminal: typed bytes, or a new size (`cols`, `rows`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyInput {
    Write(Vec<u8>),
    Resize(u16, u16),
}

/// A command in a terminal of its own, until it is dropped.
pub struct PtyProcess {
    /// The terminal's output. Ends once the command's side has closed (it exited, or was hung up).
    pub output: mpsc::Receiver<Vec<u8>>,
    /// Typed into the terminal, or a resize.
    pub input: mpsc::UnboundedSender<PtyInput>,
    pid: Option<i32>,
    exited: watch::Receiver<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl PtyProcess {
    /// Waits for the command to exit.
    pub async fn exited(&mut self) {
        let _ = self.exited.wait_for(|e| *e).await;
    }
}

impl Drop for PtyProcess {
    fn drop(&mut self) {
        // The reader and writer hold the terminal's side: stopping them closes it.
        for t in &self.tasks {
            t.abort();
        }
        if let Some(pid) = self.pid.filter(|_| !*self.exited.borrow()) {
            // SAFETY: kill(2) on the command's process group (it leads its session, and so a group); a group that has
            // gone gives ESRCH, which is ignored.
            unsafe {
                libc::kill(-pid, libc::SIGHUP);
            }
        }
    }
}

fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize {
        ws_row: rows.max(1),
        ws_col: cols.max(1),
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

fn set_size(fd: RawFd, cols: u16, rows: u16) {
    let ws = winsize(cols, rows);
    // SAFETY: TIOCSWINSZ on a pty's master with a winsize that lives across the call. The kernel tells the terminal's
    // foreground process group (SIGWINCH).
    unsafe {
        libc::ioctl(fd, libc::TIOCSWINSZ, &ws);
    }
}

/// A new pty, both sides close-on-exec: (master, slave).
fn open_pty(cols: u16, rows: u16) -> io::Result<(OwnedFd, OwnedFd)> {
    let mut master: RawFd = -1;
    let mut slave: RawFd = -1;
    let mut ws = winsize(cols, rows);
    // SAFETY: openpty writes the two descriptors it opens; a null name and termios are allowed.
    let r = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut ws,
        )
    };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both were just opened and are owned here alone.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    for fd in [&master, &slave] {
        // SAFETY: fcntl on a descriptor this owns.
        unsafe {
            libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
    // SAFETY: as above; the master is read and written without blocking, through tokio.
    unsafe {
        let flags = libc::fcntl(master.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(master.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
    Ok((master, slave))
}

/// Start `command` with `args` as the session leader of a new terminal of `cols` × `rows`, in `env` over the server's
/// environment (a value sets a variable, None removes it). Must be called within a tokio runtime.
pub fn spawn(
    command: &str,
    args: &[String],
    env: &[(String, Option<String>)],
    cols: u16,
    rows: u16,
) -> io::Result<PtyProcess> {
    let (master, slave) = open_pty(cols, rows)?;
    let mut cmd = tokio::process::Command::new(command);
    cmd.args(args)
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    for (k, v) in env {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    // SAFETY: only async-signal-safe calls between fork and exec: a new session, and the terminal (fd 0) its
    // controlling terminal.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    // The slave's copies the command was given are closed with `cmd`: once the command and what it started have closed
    // theirs, reading the master ends.
    drop(cmd);
    let pid = child.id().map(|p| p as i32);
    let (exited_tx, exited) = watch::channel(false);
    // Not stopped with the rest: it reaps the command whenever it exits.
    tokio::spawn(async move {
        let _ = child.wait().await;
        let _ = exited_tx.send(true);
    });

    // SAFETY: the master is an `OwnedFd` the AsyncFd owns from here: open, and the same, for as long as it lives.
    let fd = Arc::new(unsafe {
        AsyncFd::register_with_interest(master, Interest::READABLE | Interest::WRITABLE)
    }?);
    let (out_tx, output) = mpsc::channel::<Vec<u8>>(16);
    let reader = {
        let fd = fd.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 32 * 1024];
            loop {
                let Ok(mut ready) = fd.readable().await else {
                    return;
                };
                let got = ready.try_io(|inner| {
                    // SAFETY: read(2) into a buffer of `buf.len()` bytes this owns.
                    let n = unsafe {
                        libc::read(
                            inner.get_ref().as_raw_fd(),
                            buf.as_mut_ptr().cast(),
                            buf.len(),
                        )
                    };
                    if n < 0 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(n as usize)
                    }
                });
                match got {
                    Err(_would_block) => continue,
                    // EIO: every slave side is closed (Linux); 0 on other systems.
                    Ok(Err(_)) | Ok(Ok(0)) => return,
                    Ok(Ok(n)) => {
                        if out_tx.send(buf[..n].to_vec()).await.is_err() {
                            return;
                        }
                    }
                }
            }
        })
    };
    let (input, mut in_rx) = mpsc::unbounded_channel::<PtyInput>();
    let writer = tokio::spawn(async move {
        while let Some(i) = in_rx.recv().await {
            match i {
                PtyInput::Resize(c, r) => set_size(fd.get_ref().as_raw_fd(), c, r),
                PtyInput::Write(data) => {
                    let mut at = 0;
                    while at < data.len() {
                        let Ok(mut ready) = fd.writable().await else {
                            return;
                        };
                        let wrote = ready.try_io(|inner| {
                            // SAFETY: write(2) from a slice that lives across the call.
                            let n = unsafe {
                                libc::write(
                                    inner.get_ref().as_raw_fd(),
                                    data[at..].as_ptr().cast(),
                                    data.len() - at,
                                )
                            };
                            if n < 0 {
                                Err(io::Error::last_os_error())
                            } else {
                                Ok(n as usize)
                            }
                        });
                        match wrote {
                            Err(_would_block) => continue,
                            Ok(Ok(n)) => at += n,
                            Ok(Err(_)) => return,
                        }
                    }
                }
            }
        }
    });
    Ok(PtyProcess {
        output,
        input,
        pid,
        exited,
        tasks: vec![reader, writer],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Pty.test.ts. HE-74: the child set the first size after the fork, which could undo a resize already taken.
    #[tokio::test]
    async fn a_resize_as_soon_as_its_spawned_is_the_size_its_command_gets() {
        let script =
            r#"while [ "$(stty size)" = "24 80" ]; do sleep 0.05; done; echo "size: $(stty size)""#;
        let mut term = spawn("sh", &["-c".into(), script.into()], &[], 80, 24).unwrap();
        term.input.send(PtyInput::Resize(150, 40)).unwrap();
        let mut out = Vec::new();
        while let Some(chunk) = term.output.recv().await {
            out.extend(chunk);
        }
        assert!(
            String::from_utf8_lossy(&out).contains("size: 40 150"),
            "{}",
            String::from_utf8_lossy(&out)
        );
        term.exited().await;
    }

    #[tokio::test]
    async fn what_is_typed_reaches_the_command_and_its_output_comes_back() {
        let mut term = spawn("cat", &[], &[], 80, 24).unwrap();
        term.input
            .send(PtyInput::Write(b"hello\n".to_vec()))
            .unwrap();
        let mut out = Vec::new();
        while !String::from_utf8_lossy(&out).contains("hello\r\nhello") {
            out.extend(term.output.recv().await.expect("cat answers"));
        }
    }

    #[tokio::test]
    async fn dropping_it_hangs_the_command_up() {
        // The command's process group is sent SIGHUP: sh waiting on cat goes with it.
        let term = spawn("sh", &["-c".into(), "cat; echo never".into()], &[], 80, 24).unwrap();
        let pid = term.pid.unwrap();
        let mut exited = term.exited.clone();
        drop(term);
        let _ = exited.wait_for(|e| *e).await;
        // SAFETY: signal 0 only asks whether the process exists.
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
    }
}
