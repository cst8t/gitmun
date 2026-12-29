use std::process::Child;

/// Git downloads in child processes, which outlive it and keep its output open.
pub(super) fn stop_process_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let mut command = std::process::Command::new("taskkill");
        crate::configure_command(&mut command);
        command.args(["/T", "/F", "/PID", &child.id().to_string()]);
        drop(command.output());
    }
    #[cfg(unix)]
    {
        let descendants = descendants(&child.id().to_string());
        if !descendants.is_empty() {
            drop(
                std::process::Command::new("kill")
                    .arg("-KILL")
                    .args(descendants)
                    .output(),
            );
        }
    }
    drop(child.kill());
    drop(child.wait());
}

#[cfg(unix)]
fn descendants(parent: &str) -> Vec<String> {
    let Ok(output) = std::process::Command::new("pgrep")
        .args(["-P", parent])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .flat_map(|child| std::iter::once(child.to_owned()).chain(descendants(child)))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::Duration,
    };

    use super::super::run_git_clone_with_progress;

    fn packet(contents: &str) -> String {
        format!("{:04x}{contents}", contents.len() + 4)
    }

    /// Answers one clone, then leaves the pack unfinished like a slow server.
    fn stall_during_download(mut client: TcpStream) -> TcpStream {
        let commit = "1".repeat(40);
        client
            .write_all(
                format!(
                    "{}{}0000",
                    packet(&format!("{commit} HEAD\0symref=HEAD:refs/heads/main\n")),
                    packet(&format!("{commit} refs/heads/main\n")),
                )
                .as_bytes(),
            )
            .expect("advertise references");
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        while !request.ends_with(b"0009done\n") {
            let read = client.read(&mut buffer).expect("read request");
            assert_ne!(read, 0, "git stopped before requesting a pack");
            request.extend_from_slice(&buffer[..read]);
        }
        client
            .write_all(b"0008NAK\nPACK\0\0\0\x02\0\0\0\x01")
            .expect("start pack");
        client
    }

    #[test]
    fn cancelling_a_clone_stops_the_download() {
        let server = TcpListener::bind("127.0.0.1:0").expect("listen");
        let url = format!("git://{}/repository", server.local_addr().expect("address"));
        let parent = tempfile::tempdir().expect("clone parent");
        let destination = parent.path().join("repository");
        let cancel = Arc::new(AtomicBool::new(false));
        let (finished, result) = mpsc::channel();
        let clone_cancel = cancel.clone();
        let clone = std::thread::spawn(move || {
            let outcome = tauri::async_runtime::block_on(run_git_clone_with_progress(
                &url,
                destination.to_str().expect("UTF-8 path"),
                None,
                tauri::ipc::Channel::new(|_| Ok(())),
                clone_cancel,
            ));
            drop(finished.send(outcome));
        });

        let (client, _) = server.accept().expect("accept clone");
        let connection = stall_during_download(client);
        // Lets git start the process that receives the pack.
        std::thread::sleep(Duration::from_secs(1));
        cancel.store(true, Ordering::Relaxed);
        let outcome = result.recv_timeout(Duration::from_secs(10));
        drop(connection);
        clone.join().expect("clone thread");
        assert_eq!(
            outcome.expect("the clone was still running after it was cancelled"),
            Err("Clone cancelled.".to_string())
        );
        parent.close().expect("no process still uses the clone");
    }
}
