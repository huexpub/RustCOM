//! The updater runs from a temporary copy so Windows can release the main image.
use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

const APP: &str = "rustcom.exe";
const FLAG: &str = "--rustcom-apply-update";
const PREFIX: &str = ".rustcom-update-";
const CLEANUP: &str = "RUSTCOM_FINISHED_UPDATER";

fn helper_name(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|s| s.strip_suffix(".exe"))
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn regular(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("更新文件不能是重解析点"));
        }
    }
    if !meta.is_file() {
        return Err(io::Error::other("更新需要普通文件"));
    }
    Ok(())
}

fn copy_into(source: &Path, mut output: File) -> io::Result<()> {
    regular(source)?;
    io::copy(&mut File::open(source)?, &mut output)?;
    output.sync_all()
}

pub(super) fn launch(verified: &Path) -> Result<(), String> {
    prepare(verified).map_err(|e| format!("无法准备更新，请检查程序目录写入权限：{e}"))
}

fn prepare(verified: &Path) -> io::Result<()> {
    let app = env::current_exe()?;
    if !app
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(APP))
    {
        return Err(io::Error::other("请使用原始文件名 rustcom.exe"));
    }
    let helper = tempfile::Builder::new()
        .prefix(PREFIX)
        .rand_bytes(16)
        .suffix(".exe")
        .tempfile_in(app.parent().unwrap())?;
    let (file, mut helper) = helper.into_parts();
    copy_into(&app, file)?;
    let staged = helper.with_extension("pending");
    let mut options = File::options();
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1);
    let file = options.write(true).create_new(true).open(&staged)?;
    let mut staged = tempfile::TempPath::try_from_path(staged)?;
    let guard = file.try_clone()?;
    copy_into(verified, file)?;
    let mut child = Command::new(&helper)
        .arg(FLAG)
        .stdin(Stdio::piped())
        .spawn()?;
    // Keep the pipe open through GPUI shutdown. Windows closes it on process exit,
    // even if the user is still closing another window or saving a session.
    let mut pipe = child.stdin.take().unwrap();
    pipe.write_all(b"U")?;
    // Keep the verified bytes protected from writes and renames until exit.
    std::mem::forget((pipe, guard));
    staged.disable_cleanup(true);
    helper.disable_cleanup(true);
    Ok(())
}

fn retry(attempts: usize, mut action: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..attempts {
        match action() {
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
    action()
}

fn install(
    app: &Path,
    staged: &Path,
    backup: &Path,
    mut start: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    regular(app)?;
    let replace = || {
        regular(staged)?;
        copy_into(app, File::create_new(backup)?)?;
        // Keep the original name present throughout the swap, including on error.
        retry(100, || fs::rename(staged, app))
    };
    if let Err(error) = replace() {
        let _ = start(app);
        return Err(error);
    }
    if let Err(error) = start(app) {
        retry(100, || fs::rename(backup, app))?;
        start(app)?;
        return Err(error);
    }
    Ok(())
}

fn apply(helper: &Path) -> io::Result<()> {
    let name = helper
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| helper_name(s))
        .ok_or_else(|| io::Error::other("无效的更新助手"))?;
    let mut marker = Vec::new();
    io::stdin().lock().take(2).read_to_end(&mut marker)?;
    if marker != b"U" {
        return Err(io::Error::other("无效的更新请求"));
    }
    let staged = helper.with_extension("pending");
    let result = install(
        &helper.with_file_name(APP),
        &staged,
        &helper.with_extension("bak"),
        |app| Command::new(app).env(CLEANUP, name).spawn().map(|_| ()),
    );
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}

pub(super) fn run_if_helper() -> bool {
    let mut args = env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == FLAG) {
        if args.next().is_none()
            && let Err(error) = env::current_exe().and_then(|path| apply(&path))
        {
            eprintln!("更新失败：{error}");
        }
        return true;
    }
    // A running Windows executable cannot remove itself. Only accept a basename
    // matching our generator and resolve it next to the relaunched application.
    if let (Ok(app), Ok(name)) = (env::current_exe(), env::var(CLEANUP))
        && helper_name(&name)
        && app.file_name().is_some_and(|n| n.eq_ignore_ascii_case(APP))
    {
        let helper = app.with_file_name(name);
        let _ = retry(10, || fs::remove_file(&helper));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_and_preserves_previous_image() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let app = dir.path().join(APP);
        let staged = dir.path().join("next");
        let backup = dir.path().join("old");
        fs::write(&app, b"old")?;
        fs::write(&staged, b"new")?;
        install(&app, &staged, &backup, |path| {
            assert_eq!(fs::read(path)?, b"new");
            Ok(())
        })?;
        assert_eq!(fs::read(backup)?, b"old");
        assert!(!staged.exists());
        Ok(())
    }

    #[test]
    fn failed_start_restores_and_restarts_old_image() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let app = dir.path().join(APP);
        let staged = dir.path().join("next");
        let backup = dir.path().join("old");
        fs::write(&app, b"old")?;
        fs::write(&staged, b"new")?;
        let mut attempts = vec![];
        let result = install(&app, &staged, &backup, |path| {
            attempts.push(fs::read(path)?);
            if attempts.len() == 1 {
                return Err(io::Error::other("start failed"));
            }
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(attempts, [b"new", b"old"]);
        assert_eq!(fs::read(app)?, b"old");
        Ok(())
    }

    #[test]
    fn refuses_to_overwrite_existing_backup() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let app = dir.path().join(APP);
        let staged = dir.path().join("next");
        let backup = dir.path().join("old");
        fs::write(&app, b"old")?;
        fs::write(&staged, b"new")?;
        fs::write(&backup, b"unrelated")?;
        assert!(install(&app, &staged, &backup, |_| Ok(())).is_err());
        assert_eq!(fs::read(backup)?, b"unrelated");
        assert_eq!(fs::read(app)?, b"old");
        Ok(())
    }

    #[test]
    fn cleanup_accepts_only_helper_basenames() {
        assert!(helper_name(".rustcom-update-ABCDEF1234567890.exe"));
        assert!(!helper_name(".rustcom-update-ABCDEF12/../../a.exe"));
        assert!(!helper_name(APP));
    }
}
