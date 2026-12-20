use std::collections::VecDeque;
use std::env;
use std::ffi::{CString, OsStr};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

const TEMP_DIR_PREFIX: &str = "tty-graphics-protocol-chrominal-";
const MAX_UNREAD_TEMP_FILES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferMode {
    SharedMem,
    LocalTempFile,
    InlineZlib,
}

pub enum LocalTransfer {
    SharedMem(ShmWriter),
    TempFile(TempFrameDir),
    Inline,
}

impl LocalTransfer {
    pub fn is_local(&self) -> bool {
        !matches!(self, Self::Inline)
    }
}

pub struct ShmWriter {
    counter: u64,
    recent: VecDeque<CString>,
}

impl ShmWriter {
    pub fn new() -> Self {
        Self {
            counter: 0,
            recent: VecDeque::new(),
        }
    }

    pub fn write_rgb(&mut self, rgb: &[u8]) -> Result<String, String> {
        self.counter += 1;
        // Keep POSIX shm name <= 31 bytes (macOS PSHMNAMLEN).
        let name = format!("/chr-{}-{}", std::process::id(), self.counter);
        let c_name = CString::new(name.as_bytes()).map_err(|_| "invalid shm name".to_string())?;
        let fd = unsafe {
            libc::shm_open(
                c_name.as_ptr(),
                libc::O_CREAT | libc::O_RDWR | libc::O_EXCL,
                0o600,
            )
        };
        if fd < 0 {
            return Err(format!("shm_open failed: {}", io::Error::last_os_error()));
        }
        let len = rgb.len();
        if unsafe { libc::ftruncate(fd, len as libc::off_t) } != 0 {
            let err = io::Error::last_os_error();
            unsafe {
                libc::close(fd);
                libc::shm_unlink(c_name.as_ptr());
            }
            return Err(format!("ftruncate shm failed: {err}"));
        }
        if len > 0 {
            let ptr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    fd,
                    0,
                )
            };
            if ptr == libc::MAP_FAILED {
                let err = io::Error::last_os_error();
                unsafe {
                    libc::close(fd);
                    libc::shm_unlink(c_name.as_ptr());
                }
                return Err(format!("mmap shm failed: {err}"));
            }
            unsafe {
                std::ptr::copy_nonoverlapping(rgb.as_ptr(), ptr as *mut u8, len);
                libc::munmap(ptr, len);
            }
        }
        unsafe {
            libc::close(fd);
        }
        self.recent.push_back(c_name);
        while self.recent.len() > MAX_UNREAD_TEMP_FILES {
            if let Some(old) = self.recent.pop_front() {
                unsafe {
                    libc::shm_unlink(old.as_ptr());
                }
            }
        }
        Ok(name)
    }
}

impl Drop for ShmWriter {
    fn drop(&mut self) {
        for name in self.recent.drain(..) {
            unsafe {
                libc::shm_unlink(name.as_ptr());
            }
        }
    }
}

pub struct TempFrameDir {
    dir: PathBuf,
    counter: u64,
    recent: VecDeque<PathBuf>,
}

impl TempFrameDir {
    pub fn create() -> Result<Self, String> {
        cleanup_stale_temp_dirs();
        let candidates = [PathBuf::from("/tmp"), env::temp_dir()];
        let mut last_err = String::from("no writable temp directory");
        for base in candidates {
            let template = base.join(format!("{TEMP_DIR_PREFIX}{}-XXXXXX", std::process::id()));
            let Ok(c_tmpl) = CString::new(template.as_os_str().as_bytes()) else {
                continue;
            };
            let mut buf = c_tmpl.into_bytes_with_nul();
            let ptr = unsafe { libc::mkdtemp(buf.as_mut_ptr() as *mut libc::c_char) };
            if !ptr.is_null() {
                buf.pop(); // remove trailing NUL
                let dir = PathBuf::from(OsStr::from_bytes(&buf));
                return Ok(Self {
                    dir,
                    counter: 0,
                    recent: VecDeque::new(),
                });
            }
            last_err = format!("mkdtemp failed: {}", io::Error::last_os_error());
        }
        Err(last_err)
    }

    pub fn write_rgb_file(&mut self, rgb: &[u8]) -> Result<PathBuf, String> {
        self.counter += 1;
        let path = self
            .dir
            .join(format!("tty-graphics-protocol-frame-{}.rgb", self.counter));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("failed to create temp frame {}: {e}", path.display()))?;
        f.write_all(rgb)
            .map_err(|e| format!("failed to write temp frame: {e}"))?;
        self.recent.push_back(path.clone());
        while self.recent.len() > MAX_UNREAD_TEMP_FILES {
            if let Some(old) = self.recent.pop_front() {
                let _ = fs::remove_file(old);
            }
        }
        Ok(path)
    }
}

impl Drop for TempFrameDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn cleanup_stale_temp_dirs() {
    let base = env::temp_dir();
    let Ok(entries) = fs::read_dir(&base) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let Some(rest) = name_str.strip_prefix(TEMP_DIR_PREFIX) else {
            continue;
        };
        let Some((pid_str, _)) = rest.split_once('-') else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<libc::pid_t>() else {
            continue;
        };
        if pid > 0 && pid != std::process::id() as libc::pid_t {
            let alive = unsafe { libc::kill(pid, 0) == 0 };
            if !alive {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shm_writer_creates_readable_object() {
        let mut shm = ShmWriter::new();
        let data = [10u8, 20, 30, 40, 50, 60];
        let name = shm.write_rgb(&data).unwrap();
        assert!(name.len() <= 31);
        let c_name = CString::new(name.as_bytes()).unwrap();
        let fd = unsafe { libc::shm_open(c_name.as_ptr(), libc::O_RDONLY, 0) };
        assert!(fd >= 0);
        let mut read_buf = [0u8; 6];
        let n = unsafe { libc::read(fd, read_buf.as_mut_ptr() as *mut _, read_buf.len()) };
        unsafe {
            libc::close(fd);
            libc::shm_unlink(c_name.as_ptr());
        }
        assert_eq!(n, 6);
        assert_eq!(read_buf, data);
    }
}
