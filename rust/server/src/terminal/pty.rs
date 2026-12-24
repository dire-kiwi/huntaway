//! A program in a terminal of its own.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::Stdio;

use tokio::io::unix::AsyncFd;
use tokio::process::{Child, Command};

fn check(result: i32) -> io::Result<i32> {
    if result < 0 { Err(io::Error::last_os_error()) } else { Ok(result) }
}
fn size(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize { ws_row: rows.max(1), ws_col: cols.max(1), ws_xpixel: 0, ws_ypixel: 0 }
}
fn open(mut size: libc::winsize) -> io::Result<(OwnedFd, OwnedFd)> {
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty writes the two descriptors it is given places for, and reads the size; the rest may be null.
    check(unsafe { libc::openpty(&raw mut master, &raw mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &raw mut size) })?;
    // SAFETY: both were just opened, and nothing else has them.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    for fd in [&master, &slave] {
        // SAFETY: a flag of a descriptor that is open.
        check(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) })?;
    }
    // SAFETY: the same.
    check(unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) })?;
    Ok((master, slave))
}

pub struct Pty {
    master: AsyncFd<OwnedFd>,
    child: Child,
}
impl Pty {
    /// Starts a program as the leader of a session of its own, which ends with this.
    pub fn start(mut command: Command, cols: u16, rows: u16) -> io::Result<Self> {
        let (master, slave) = open(size(cols, rows))?;
        command.stdin(Stdio::from(slave.try_clone()?)).stdout(Stdio::from(slave.try_clone()?)).stderr(Stdio::from(slave)).kill_on_drop(true);
        let own_terminal = || {
            // SAFETY: both are plain system calls, which may be made between fork and exec.
            unsafe {
                check(libc::setsid())?;
                check(libc::ioctl(0, libc::TIOCSCTTY as _, 0))?;
            }
            Ok(())
        };
        // SAFETY: it makes system calls alone, as what runs there has to.
        unsafe { command.pre_exec(own_terminal) };
        let child = command.spawn()?;
        // SAFETY: the descriptor is this one's own for as long as it is registered.
        let master = unsafe { AsyncFd::register(master) }?;
        Ok(Self { master, child })
    }
    /// What it writes next: nothing once it has ended.
    pub async fn read(&self, into: &mut [u8]) -> usize {
        loop {
            let Ok(mut ready) = self.master.readable().await else { return 0 };
            // SAFETY: the buffer is this long, and ours alone.
            let read = ready.try_io(|fd| {
                usize::try_from(unsafe { libc::read(fd.as_raw_fd(), into.as_mut_ptr().cast(), into.len()) }).map_err(|_| io::Error::last_os_error())
            });
            match read {
                Ok(Ok(n)) => return n,
                Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                // Linux says that everybody has gone with an error.
                Ok(Err(_)) => return 0,
                Err(_) => {}
            }
        }
    }
    pub async fn write(&self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            let mut ready = self.master.writable().await?;
            // SAFETY: the bytes are there for as long as this reads them.
            let written = ready
                .try_io(|fd| usize::try_from(unsafe { libc::write(fd.as_raw_fd(), data.as_ptr().cast(), data.len()) }).map_err(|_| io::Error::last_os_error()));
            match written {
                Ok(Ok(n)) => data = &data[n..],
                Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                Ok(Err(e)) => return Err(e),
                Err(_) => {}
            }
        }
        Ok(())
    }
    pub fn resize(&self, cols: u16, rows: u16) {
        let size = size(cols, rows);
        // SAFETY: the size is read, and the descriptor is open.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ as _, &raw const size) };
    }
    pub async fn ended(&mut self) {
        let _ = self.child.wait().await;
    }
}
