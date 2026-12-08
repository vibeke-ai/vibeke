//! Launch short-lived OS helpers without blocking the caller until they exit.

use std::ffi::OsStr;
use std::io;
use std::process::{Command, Stdio};
use std::sync::mpsc;

/// Return the launch result promptly. A dedicated waiter owns the child until it exits.
/// Start the waiter first, so failing to create it cannot leave an unreaped child.
pub(crate) fn spawn_quiet(
    program: impl AsRef<OsStr>,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> io::Result<()> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let (started, launch_result) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("vibeke-helper".into())
        .spawn(move || match cmd.spawn() {
            Ok(mut child) => {
                let _ = started.send(Ok(()));
                let _ = child.wait();
            }
            Err(error) => {
                let _ = started.send(Err(error));
            }
        })?;
    launch_result
        .recv()
        .map_err(|_| io::Error::other("helper launcher stopped before reporting startup"))?
}
