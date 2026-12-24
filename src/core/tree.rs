// Shared by the builder and by generated clients (embedded verbatim), so it only uses full paths.

/// Kill a child together with its descendants. Killing only the direct child leaves
/// wrappers such as `sh`, `npx` or `cmd.exe` running their real work after a timeout.
pub fn kill_tree(child: &mut std::process::Child) {
    let quiet = |cmd: &mut std::process::Command| {
        cmd.stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
    };
    let root = child.id().to_string();
    if cfg!(windows) {
        quiet(std::process::Command::new("taskkill").args(["/PID", &root, "/T", "/F"]));
    } else if let Some(out) =
        quiet(std::process::Command::new("ps").args(["-A", "-o", "pid=,ppid="]))
    {
        let table = String::from_utf8_lossy(&out.stdout).into_owned();
        let pairs: Vec<(&str, &str)> = table
            .lines()
            .filter_map(|line| {
                let mut words = line.split_whitespace();
                Some((words.next()?, words.next()?))
            })
            .collect();
        let mut family = vec![root.as_str()];
        let mut next = 0;
        while let Some(parent) = family.get(next).copied() {
            family.extend(
                pairs
                    .iter()
                    .filter(|(_, up)| *up == parent)
                    .map(|(pid, _)| *pid),
            );
            next += 1;
        }
        quiet(
            std::process::Command::new("sh")
                .args(["-c", "kill -KILL \"$@\"", "sh"])
                .args(&family),
        );
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Start a program that was just written. Another thread that forks at the same moment can hold
/// the file open for an instant, and the system then answers "text file busy".
#[allow(dead_code)]
pub fn spawn(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    for _ in 0..20 {
        match cmd.spawn() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other => return other,
        }
    }
    cmd.spawn()
}
