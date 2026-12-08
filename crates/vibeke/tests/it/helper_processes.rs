//! OS helpers must not block server calls or leave zombies when they finish.

use crate::support::{Session, alive};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

fn helper_session(program: &str) -> Session {
    let mut session = Session::builder()
        .allow_only(&[])
        .config(
            "[agents]\nshims = false\n\
             [notifications]\nchannels = ['toast', 'native']\n\
             [preview]\nlocal_browser = 'default'\nproxy_port = 0\n",
        )
        .build();
    let root = session.path("");
    let stub = root.join(program);
    fs::write(
        &stub,
        r#"#!/bin/sh
set -eu
printf '%s\n' "$$" > "$PROBE_DIR/pid.tmp"
mv "$PROBE_DIR/pid.tmp" "$PROBE_DIR/pid"
while [ -d "$PROBE_DIR" ] && [ ! -e "$PROBE_DIR/release" ]; do sleep 0.02; done
"#,
    )
    .unwrap();
    fs::set_permissions(stub, fs::Permissions::from_mode(0o755)).unwrap();
    session.env.extend([
        ("PATH".into(), format!("{}:/usr/bin:/bin", root.display())),
        ("HOME".into(), root.display().to_string()),
        ("PROBE_DIR".into(), root.display().to_string()),
        ("VIBEKE_NOTIFIER".into(), "auto".into()),
    ]);
    session
}

fn wait_for<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(result) = probe() {
            return result;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn assert_helper_reaped(session: &Session) {
    let file = session.path("pid");
    let release = session.path("release");
    let pid = wait_for("helper startup", || fs::read_to_string(&file).ok());
    let pid: i64 = pid.trim().parse().unwrap();
    assert!(
        alive(pid),
        "RPC should answer while the helper is still running"
    );
    fs::write(&release, "").unwrap();
    // Signal 0 finds zombies, too. The PID must disappear while the same server is still alive.
    wait_for("helper to be reaped", || (!alive(pid)).then_some(()));
    assert!(alive(i64::from(session.server_pid())));
    fs::remove_file(file).unwrap();
    fs::remove_file(release).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn macos_notifier_is_reaped() {
    let session = helper_session("terminal-notifier");
    let result = session.json(&["--timeout", "5000", "notify", "Test notification"]);
    assert_eq!(result["notification"]["channels"][1], "native");
    assert_helper_reaped(&session);
}

#[test]
fn window_and_proxy_browser_openers_are_reaped() {
    let session = helper_session(if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    });
    let window = session.json(&[
        "--timeout",
        "5000",
        "api",
        "call",
        "preview.open",
        r#"{"url":"http://127.0.0.1/", "mode":"window"}"#,
    ]);
    assert_eq!(window["opened_in"], "default_browser");
    assert_helper_reaped(&session);

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let declared = session.json(&["preview", "declare", "--port", &port.to_string()]);
    let handle = declared["preview"]["handle"].as_str().unwrap();
    let proxy = session.json(&["--timeout", "5000", "preview", "open", handle, "--proxy"]);
    assert_eq!(proxy["opened_in"], "proxy");
    assert_eq!(proxy["opened"], true);
    assert_helper_reaped(&session);
}
