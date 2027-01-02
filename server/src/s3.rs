//! Optional persistent S3 transport for plain rclone S3 remotes. Only the
//! bounded object transfer slots borrow workers. No listener or shared files.
use std::io::{self, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

struct Worker {
    python: String,
    remote: String,
    child: Child,
}

impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

static IDLE: Mutex<Vec<Worker>> = Mutex::new(Vec::new());

pub(super) fn upload(python: &str, remote: &str, path: &str, data: &[u8]) -> io::Result<bool> {
    let mut idle = IDLE.lock().unwrap_or_else(|e| e.into_inner()).pop();
    if let Some(w) = &mut idle {
        if w.child.try_wait()?.is_some() {
            idle = None;
        }
    }
    let mut worker = match idle {
        Some(w) if w.python == python && w.remote == remote => w,
        _ => Worker {
            python: python.to_owned(),
            remote: remote.to_owned(),
            child: Command::new(python)
                .args(["-I", "-u", "-c", include_str!("s3_worker.py"), remote])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?,
        },
    };
    let input = worker.child.stdin.as_mut().unwrap();
    writeln!(input, "{path} {}", data.len())?;
    input.write_all(data)?;
    let mut response = [0; 65];
    worker.child.stdout.as_mut().unwrap().read_exact(&mut response)?;
    if !path.as_bytes().ends_with(&response[1..]) {
        return Err(io::Error::other("S3 object mismatch"));
    }
    let checksum = match response[0] {
        b'C' => true,
        b'R' => false,
        _ => return Err(io::Error::other("invalid S3 verification response")),
    };
    IDLE.lock().unwrap_or_else(|e| e.into_inner()).push(worker);
    Ok(checksum)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn reuse_verified_workers_and_discard_broken_ones() {
        let dir = std::env::temp_dir().join(mysync_core::crypto::new_id().unwrap());
        std::fs::create_dir(&dir).unwrap();
        let python = dir.join("client");
        std::fs::write(
            &python,
            r#"#!/bin/sh
exec python3 -c '
import sys
inp = sys.stdin.buffer
for i in range(3):
    key, size = inp.readline().split()
    assert inp.read(int(size)) == bytes([7])*1000
    sys.stdout.buffer.write([b"C",b"R",b"C"][i] + (key[-64:] if i < 2 else b"0"*64))
    sys.stdout.buffer.flush()
'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o700)).unwrap();
        let bytes = vec![7; 1000];
        let path = format!("1/{}", mysync_core::files::digest(&bytes));
        let send = || upload(python.to_str().unwrap(), "test:bucket", &path, &bytes);
        assert!(send().unwrap());
        assert!(!send().unwrap());
        assert!(send().is_err());
        assert!(send().unwrap());
        IDLE.lock().unwrap().clear();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
