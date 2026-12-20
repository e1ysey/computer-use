//! Cross-platform local IPC stream: a unix-domain socket on POSIX, a Windows
//! named pipe on Windows. Mirrors `src/shared/paths.js` (`winPipeName`).
//!
//! The API is deliberately small: connect / bind / accept, a timed read that
//! returns `WouldBlock` on timeout, blocking write, and `try_clone` for the
//! daemon's per-connection writer handle.

use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

#[cfg(unix)]
pub use unix_impl::{Listener, Stream};

#[cfg(windows)]
pub use windows_impl::{Listener, Stream};

#[cfg(unix)]
mod unix_impl {
    use super::*;
    use std::os::unix::net::{UnixListener, UnixStream};

    pub struct Stream(UnixStream);

    impl Stream {
        pub fn connect(path: &Path) -> io::Result<Stream> {
            UnixStream::connect(path).map(Stream)
        }

        pub fn try_clone(&self) -> io::Result<Stream> {
            self.0.try_clone().map(Stream)
        }

        /// Read up to `buf.len()` bytes, waiting at most `timeout`.
        /// Returns `ErrorKind::WouldBlock` / `TimedOut` when nothing arrived.
        pub fn read_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
            self.0.set_read_timeout(Some(timeout))?;
            self.0.read(buf)
        }

        pub fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
            Write::write_all(&mut self.0, data)
        }

        pub fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }

        pub fn shutdown(&mut self) {
            let _ = self.0.shutdown(std::net::Shutdown::Both);
        }
    }

    impl Read for Stream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for Stream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    pub struct Listener(UnixListener);

    impl Listener {
        pub fn bind(path: &Path) -> io::Result<Listener> {
            UnixListener::bind(path).map(Listener)
        }

        pub fn accept(&self) -> io::Result<Stream> {
            self.0.accept().map(|(s, _)| Stream(s))
        }
    }
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use std::time::Instant;

    type Handle = *mut c_void;

    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;
    const ERROR_BROKEN_PIPE: u32 = 109;
    const ERROR_PIPE_CONNECTED: u32 = 535;
    const DUPLICATE_SAME_ACCESS: u32 = 0x0000_0002;

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: Handle,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buf: u32,
            in_buf: u32,
            timeout: u32,
            security: *mut c_void,
        ) -> Handle;
        fn ConnectNamedPipe(h: Handle, ov: *mut Overlapped) -> i32;
        fn DisconnectNamedPipe(h: Handle) -> i32;
        fn CloseHandle(h: Handle) -> i32;
        fn PeekNamedPipe(
            h: Handle,
            buf: *mut c_void,
            buf_size: u32,
            read: *mut u32,
            avail: *mut u32,
            left: *mut u32,
        ) -> i32;
        fn GetLastError() -> u32;
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            sec: *mut c_void,
            disp: u32,
            flags: u32,
            template: Handle,
        ) -> Handle;
        fn ReadFile(h: Handle, buf: *mut c_void, n: u32, read: *mut u32, ov: *mut Overlapped) -> i32;
        fn WriteFile(h: Handle, buf: *const c_void, n: u32, written: *mut u32, ov: *mut Overlapped) -> i32;
        fn GetCurrentProcess() -> Handle;
        fn DuplicateHandle(
            src_proc: Handle,
            src: Handle,
            dst_proc: Handle,
            dst: *mut Handle,
            access: u32,
            inherit: i32,
            options: u32,
        ) -> i32;
    }

    fn to_wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub struct Stream {
        handle: Handle,
    }

    // A pipe handle is usable from one thread at a time; callers wrap it in
    // Mutex/own it per connection thread.
    unsafe impl Send for Stream {}

    impl Stream {
        pub fn connect(path: &Path) -> io::Result<Stream> {
            let wide = to_wide(path.as_os_str());
            let h = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    ptr::null_mut(),
                    OPEN_EXISTING,
                    0,
                    ptr::null_mut(),
                )
            };
            if h == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(Stream { handle: h })
        }

        pub fn try_clone(&self) -> io::Result<Stream> {
            let mut out: Handle = ptr::null_mut();
            let cur = unsafe { GetCurrentProcess() };
            let ok = unsafe { DuplicateHandle(cur, self.handle, cur, &mut out, 0, 0, DUPLICATE_SAME_ACCESS) };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Stream { handle: out })
        }

        fn peek_available(&self) -> io::Result<u32> {
            let mut avail: u32 = 0;
            let ok = unsafe {
                PeekNamedPipe(
                    self.handle,
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    &mut avail,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(avail)
        }

        /// Poll with `PeekNamedPipe` instead of a blocking `ReadFile`: a
        /// synchronous pipe handle serializes pending I/O, so an outstanding
        /// read would block writes on the same pipe instance.
        pub fn read_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let deadline = Instant::now() + timeout;
            loop {
                match self.peek_available() {
                    Ok(0) => {
                        if Instant::now() >= deadline {
                            return Err(io::Error::new(io::ErrorKind::WouldBlock, "timed out"));
                        }
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Ok(avail) => {
                        let want = (avail as usize).min(buf.len());
                        return self.read(&mut buf[..want]);
                    }
                    Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => return Ok(0),
                    Err(e) => return Err(e),
                }
            }
        }

        pub fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
            Write::write_all(self, data)
        }

        pub fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }

        pub fn shutdown(&mut self) {
            if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
                unsafe { CloseHandle(self.handle) };
                self.handle = ptr::null_mut();
            }
        }
    }

    impl Read for Stream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let mut n: u32 = 0;
            let ok = unsafe {
                ReadFile(
                    self.handle,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len().min(u32::MAX as usize) as u32,
                    &mut n,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                let e = io::Error::last_os_error();
                if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
                    return Ok(0);
                }
                return Err(e);
            }
            Ok(n as usize)
        }
    }

    impl Write for Stream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let mut n: u32 = 0;
            let ok = unsafe {
                WriteFile(
                    self.handle,
                    buf.as_ptr() as *const c_void,
                    buf.len().min(u32::MAX as usize) as u32,
                    &mut n,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(n as usize)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
                unsafe { CloseHandle(self.handle) };
                self.handle = ptr::null_mut();
            }
        }
    }

    pub struct Listener {
        name: Vec<u16>,
    }

    impl Listener {
        pub fn bind(path: &Path) -> io::Result<Listener> {
            Ok(Listener { name: to_wide(path.as_os_str()) })
        }

        pub fn accept(&self) -> io::Result<Stream> {
            let h = unsafe {
                CreateNamedPipeW(
                    self.name.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    PIPE_UNLIMITED_INSTANCES,
                    65536,
                    65536,
                    0,
                    ptr::null_mut(),
                )
            };
            if h == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let ok = unsafe { ConnectNamedPipe(h, ptr::null_mut()) };
            if ok != 0 {
                return Ok(Stream { handle: h });
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_CONNECTED {
                return Ok(Stream { handle: h });
            }
            unsafe {
                DisconnectNamedPipe(h);
                CloseHandle(h);
            }
            Err(io::Error::from_raw_os_error(err as i32))
        }
    }
}
