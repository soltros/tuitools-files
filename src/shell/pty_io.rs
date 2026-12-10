use std::{
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::net::UnixStream,
    },
};

use portable_pty::MasterPty;

pub(super) struct PtyIo {
    file: File,
    shutdown: UnixStream,
}

impl PtyIo {
    pub(super) fn pair(master: &dyn MasterPty) -> io::Result<(Self, Self, UnixStream)> {
        let fd = master
            .as_raw_fd()
            .ok_or_else(|| io::Error::other("PTY has no file descriptor"))?;
        // The master keeps fd open while we duplicate it for the workers.
        let master_fd = unsafe { BorrowedFd::borrow_raw(fd) };
        let reader = File::from(master_fd.try_clone_to_owned()?);
        let writer = reader.try_clone()?;
        let (close, shutdown) = UnixStream::pair()?;
        let read_shutdown = shutdown.try_clone()?;
        // Both duplicates share the same status flags. Nonblocking I/O lets each
        // worker return to poll if readiness changes before the syscall.
        let flags = unsafe { libc::fcntl(reader.as_raw_fd(), libc::F_GETFL) };
        if flags == -1
            || unsafe { libc::fcntl(reader.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) }
                == -1
        {
            return Err(io::Error::last_os_error());
        }
        Ok((
            Self {
                file: reader,
                shutdown: read_shutdown,
            },
            Self {
                file: writer,
                shutdown,
            },
            close,
        ))
    }

    fn access<T>(
        &mut self,
        events: libc::c_short,
        mut operation: impl FnMut(&mut File) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut fds = [
            libc::pollfd {
                fd: self.shutdown.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: self.file.as_raw_fd(),
                events,
                revents: 0,
            },
        ];
        loop {
            // Both descriptors are owned by this worker and live throughout poll.
            if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if fds[0].revents != 0 {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "Shell closed"));
            }
            match operation(&mut self.file) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                result => return result,
            }
        }
    }
}

impl Read for PtyIo {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.access(libc::POLLIN, |file| file.read(buffer))
    }
}

impl Write for PtyIo {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.access(libc::POLLOUT, |file| file.write(buffer))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
