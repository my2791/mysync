//! Ship the helpers in the same verified download as the server. Never run
//! existing shell code to discover settings or put credentials in the binary.
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const BACKUP: &[u8] = include_bytes!("../deploy/files-backup.py");
const LAUNCHER: &[u8] = include_bytes!("../deploy/myos/run-backup.sh");
const UPDATER: &[u8] = include_bytes!("../deploy/update.sh");

fn private_dir(path: &Path) -> io::Result<()> {
    let mut dir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    dir.recursive(true).create(path)?;
    // One made before, or by hand, holds the same credentials.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = fs::set_permissions(path, fs::Permissions::from_mode(0o700)) {
            eprintln!(
                "{} can be read by other users of this machine, and that could not be changed: {e}",
                path.display()
            );
        }
    }
    Ok(())
}

// Reject symlinks and special files. A missing file is a fresh install.
fn existing(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => fs::read(path).map(Some),
        Ok(_) => Err(io::Error::other(format!("expected a regular file at {}", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

// The first hand-installed launcher kept the destination inline and combined
// both rclone configs. Only migrate that layout, never source the old script.
fn migrate(dir: &Path) -> io::Result<()> {
    let Some(old) = existing(&dir.join("run-backup.sh"))? else { return Ok(()) };
    let text = String::from_utf8_lossy(&old);
    if !text.contains("python3 files-staged.py") {
        return Ok(());
    }
    let remote = dir.join("backup.remote");
    if !remote.try_exists()? {
        let target = text
            .lines()
            .find_map(|line| line.strip_prefix("export RCLONE_CRYPT_REMOTE="))
            .filter(|s| {
                s.starts_with("backblaze:")
                    && s.ends_with("/archive")
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b":/.-_".contains(&b))
            })
            .ok_or_else(|| io::Error::other("set backup.remote to the existing archive destination before updating"))?;
        create(&remote, format!("{target}\n").as_bytes(), false)?;
    }
    let reuse = dir.join("reuse-primary");
    if text.contains("cat rclone.conf; echo; cat backup-rclone.conf") && !reuse.try_exists()? {
        create(&reuse, b"", false)?;
    }
    Ok(())
}

fn create(path: &Path, bytes: &[u8], executable: bool) -> io::Result<()> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if executable { 0o755 } else { 0o600 });
    }
    #[cfg(not(unix))]
    let _ = executable;
    let mut file = options.open(path)?;
    if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(path);
        return Err(e);
    }
    Ok(())
}

struct Change {
    path: PathBuf,
    staged: PathBuf,
    previous: Option<PathBuf>,
}

impl Drop for Change {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.staged);
    }
}

// Native myos without Alpine has no backup helpers to install.
pub fn install_updater(app: &Path) -> io::Result<()> {
    install_files(vec![(app.join("update.sh"), UPDATER)])
}

pub fn install(app: &Path, alpine: Option<&Path>) -> io::Result<()> {
    let mut tools: Vec<(PathBuf, &[u8])> = Vec::new();
    if let Some(root) = alpine {
        let dir = root.join("etc/mysync");
        private_dir(&dir)?;
        private_dir(&app.join("bin"))?;
        migrate(&dir)?;
        tools.push((dir.join("files-backup.py"), BACKUP));
        tools.push((dir.join("set-password.py"), include_bytes!("../deploy/myos/set-password.py")));
        tools.push((app.join("bin/s3-python"), include_bytes!("../deploy/myos/s3-python")));
        tools.push((app.join("bin/rclone"), include_bytes!("../deploy/myos/rclone")));
        tools.push((dir.join("run-backup.sh"), LAUNCHER));
        tools.push((app.join("backup.sh"), include_bytes!("../deploy/myos/backup.sh")));
    } else {
        tools.push((app.join("files-backup.py"), BACKUP));
    }

    // Older updaters already invoke this command. Replace the updater
    // last, by rename, so the running shell finishes reading its old file.
    tools.push((app.join("update.sh"), UPDATER));
    install_files(tools)
}

fn install_files(tools: Vec<(PathBuf, &[u8])>) -> io::Result<()> {
    // Stage every change before replacing any script. Keep the previous version
    // alongside it, including the original hand-installed launcher.
    let mut changes = Vec::new();
    for (path, bytes) in tools {
        let old = existing(&path)?;
        let executable = path.ends_with("s3-python") || path.ends_with("rclone") || path.ends_with("update.sh");
        if old.as_deref() == Some(bytes) {
            #[cfg(unix)]
            if executable {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
            }
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy();
        let staged = path.with_file_name(format!(".{name}.new.{}", std::process::id()));
        let previous = if let Some(old) = old {
            let prev = path.with_file_name(format!("{name}.previous"));
            let tmp = path.with_file_name(format!(".{name}.old.{}", std::process::id()));
            create(&tmp, &old, executable)?;
            fs::rename(tmp, &prev)?;
            Some(prev)
        } else {
            None
        };
        create(&staged, bytes, executable)?;
        changes.push(Change { path, staged, previous });
    }
    for (i, change) in changes.iter().enumerate() {
        if let Err(e) = fs::rename(&change.staged, &change.path) {
            for done in changes[..i].iter().rev() {
                let result = match &done.previous {
                    Some(prev) => fs::rename(prev, &done.path),
                    None => fs::remove_file(&done.path),
                };
                if let Err(err) = result {
                    eprintln!("could not revert {}: {err}", done.path.display());
                }
            }
            return Err(e);
        }
    }
    Ok(())
}
