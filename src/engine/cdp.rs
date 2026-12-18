use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::io::{FromRawFd, RawFd};

use serde_json::Value;

pub fn encode_frame(msg: &Value) -> Result<Vec<u8>, String> {
    let mut bytes = serde_json::to_vec(msg).map_err(|e| format!("CDP encode error: {e}"))?;
    bytes.push(0);
    Ok(bytes)
}

#[derive(Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
    scan_pos: usize,
}

impl FrameDecoder {
    pub fn push_raw(&mut self, chunk: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(rel) = self.buf[self.scan_pos..].iter().position(|&b| b == 0) {
            let pos = self.scan_pos + rel;
            if pos > 0 {
                let mut frame = self.buf.split_off(pos + 1);
                std::mem::swap(&mut self.buf, &mut frame);
                frame.pop(); // strip trailing NUL
                out.push(frame);
            } else {
                self.buf.drain(..=pos);
            }
            self.scan_pos = 0;
        }
        self.scan_pos = self.buf.len();
        out
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<Result<Value, String>> {
        self.push_raw(chunk)
            .into_iter()
            .map(|raw| {
                serde_json::from_slice::<Value>(&raw).map_err(|e| format!("CDP decode error: {e}"))
            })
            .collect()
    }
}

pub struct CdpPipePair {
    pub parent_write: File,
    pub parent_read: File,
    pub child_read_fd: RawFd,
    pub child_write_fd: RawFd,
}

fn make_pipe_high() -> io::Result<(RawFd, RawFd)> {
    let mut fds = [0 as RawFd; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut lifted = [0 as RawFd; 2];
    for (i, &fd) in fds.iter().enumerate() {
        let new_fd = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10) };
        unsafe { libc::close(fd) };
        if new_fd < 0 {
            if i == 1 {
                unsafe { libc::close(lifted[0]) };
            }
            return Err(io::Error::last_os_error());
        }
        lifted[i] = new_fd;
    }
    Ok((lifted[0], lifted[1]))
}

impl CdpPipePair {
    pub fn create() -> io::Result<Self> {
        let (child_read_fd, parent_write_fd) = make_pipe_high()?;
        let (parent_read_fd, child_write_fd) = match make_pipe_high() {
            Ok(pair) => pair,
            Err(e) => {
                unsafe {
                    libc::close(child_read_fd);
                    libc::close(parent_write_fd);
                }
                return Err(e);
            }
        };
        Ok(Self {
            parent_write: unsafe { File::from_raw_fd(parent_write_fd) },
            parent_read: unsafe { File::from_raw_fd(parent_read_fd) },
            child_read_fd,
            child_write_fd,
        })
    }

    pub fn close_child_ends(&self) {
        unsafe {
            libc::close(self.child_read_fd);
            libc::close(self.child_write_fd);
        }
    }
}

/// Called inside `CommandExt::pre_exec` (async-signal-safe only).
pub unsafe fn setup_child_fds(child_read_fd: RawFd, child_write_fd: RawFd) -> io::Result<()> {
    if libc::dup2(child_read_fd, 3) < 0 {
        return Err(io::Error::last_os_error());
    }
    if libc::dup2(child_write_fd, 4) < 0 {
        return Err(io::Error::last_os_error());
    }
    // Clear FD_CLOEXEC on fds 3 and 4 so Chrome inherits them.
    for fd in [3, 4] {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    if child_read_fd != 3 && child_read_fd != 4 {
        libc::close(child_read_fd);
    }
    if child_write_fd != 3 && child_write_fd != 4 {
        libc::close(child_write_fd);
    }
    #[cfg(target_os = "linux")]
    {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
    }
    Ok(())
}

pub fn write_frame<W: Write>(writer: &mut W, msg: &Value) -> Result<(), String> {
    let bytes = encode_frame(msg)?;
    write_raw_frame(writer, &bytes)
}

pub fn write_raw_frame<W: Write>(writer: &mut W, frame_with_nul: &[u8]) -> Result<(), String> {
    writer
        .write_all(frame_with_nul)
        .map_err(|e| format!("CDP write error: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("CDP flush error: {e}"))?;
    Ok(())
}

pub fn read_next_chunk<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    reader.read(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encode_and_decode_split_chunks() {
        let m1 = json!({"id": 1, "method": "Browser.getVersion"});
        let m2 = json!({"method": "Page.loadEventFired", "params": {"timestamp": 1.5}});
        let mut wire = encode_frame(&m1).unwrap();
        wire.extend_from_slice(&encode_frame(&m2).unwrap());

        let mut dec = FrameDecoder::default();
        let mut got = Vec::new();
        for chunk in wire.chunks(7) {
            for res in dec.push(chunk) {
                got.push(res.unwrap());
            }
        }
        assert_eq!(got, vec![m1, m2]);
    }
}
