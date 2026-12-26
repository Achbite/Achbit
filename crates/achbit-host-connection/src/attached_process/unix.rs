use achbit_kernel_abi::HostProcessIdentity;
use std::{
    io,
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(not(target_os = "macos"))]
#[path = "linux.rs"]
mod platform;

use platform::Process;

pub(super) struct PinnedProcess(Process);

impl PinnedProcess {
    pub(super) fn open(identity: &HostProcessIdentity) -> io::Result<Self> {
        Ok(Self(Process::open(identity.pid as i32)?))
    }

    pub(super) fn terminate_tree(&self, deadline: Instant) -> io::Result<()> {
        terminate(&self.0, deadline)
    }
}

#[derive(PartialEq)]
enum State {
    Running,
    Stopped,
    Exited,
}

fn pause(deadline: Instant) -> io::Result<()> {
    std::thread::sleep(Duration::from_millis(10).min(crate::startup::remaining(deadline)?));
    Ok(())
}

// Freeze each parent before reading its children. Session, tools and plugins
// may have private process groups of their own. Resume any surviving parent on
// failure so that a failed force attempt cannot strand a stopped process.
fn terminate(process: &Process, deadline: Instant) -> io::Result<()> {
    crate::startup::remaining(deadline)?;
    if process.state()? == State::Exited {
        process.reap();
        return Ok(());
    }
    let descendants = (|| {
        process.signal(libc::SIGSTOP)?;
        while process.state()? == State::Running {
            pause(deadline)?;
        }
        if process.state()? == State::Stopped {
            let children = process.children(deadline)?;
            if process.state()? == State::Stopped {
                let mut errors = Vec::new();
                for child in children {
                    if let Err(error) = terminate(&child, deadline) {
                        errors.push(error.to_string());
                    }
                }
                if !errors.is_empty() {
                    return Err(io::Error::other(errors.join(", ")));
                }
            }
        }
        Ok(())
    })();
    // A descendant may have exited during inspection or may be owned by a
    // different OS user. Still terminate the pinned parent, including if the
    // traversal exhausted its time budget.
    if let Err(error) = process.signal(libc::SIGKILL) {
        let _ = process.signal(libc::SIGCONT);
        return Err(error);
    }
    while process.state()? != State::Exited {
        pause(deadline)?;
    }
    process.reap();
    descendants
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};

    struct Fixture(Child);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn force_quit_follows_each_generation_of_a_live_process_tree() {
        struct Descendant(Process);
        impl Drop for Descendant {
            fn drop(&mut self) {
                let _ = self.0.signal(libc::SIGKILL);
            }
        }

        let mut host = Fixture(
            Command::new("sh")
                .args(["-c", "sh -c 'sleep 60 & echo $$ $!; wait' & wait"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut line = String::new();
        BufReader::new(host.0.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let descendants: Vec<_> = line
            .split_ascii_whitespace()
            .map(|pid| Descendant(Process::open(pid.parse().unwrap()).unwrap()))
            .collect();
        assert_eq!(descendants.len(), 2);
        assert!(descendants
            .iter()
            .all(|p| p.0.state().unwrap() != State::Exited));
        let target = PinnedProcess(Process::open(host.0.id() as i32).unwrap());
        target
            .terminate_tree(Instant::now() + Duration::from_secs(5))
            .unwrap();
        assert!(target.0.state().unwrap() == State::Exited);
        assert!(descendants
            .iter()
            .all(|p| p.0.state().unwrap() == State::Exited));
    }

    #[test]
    fn force_quit_reaps_a_suspended_host_and_its_child_but_preserves_a_sibling() {
        let mut host = Fixture(
            Command::new("sh")
                .args(["-c", "sleep 60 & echo $!; wait"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut sibling = Fixture(Command::new("sleep").arg("60").spawn().unwrap());
        let mut child_id = String::new();
        BufReader::new(host.0.stdout.take().unwrap())
            .read_line(&mut child_id)
            .unwrap();
        let child = Process::open(child_id.trim().parse().unwrap()).unwrap();
        let target = PinnedProcess(Process::open(host.0.id() as i32).unwrap());
        target.0.signal(libc::SIGSTOP).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        target.terminate_tree(deadline).unwrap();
        assert!(target.0.state().unwrap() == State::Exited);
        assert!(child.state().unwrap() == State::Exited);
        target.terminate_tree(deadline).unwrap();
        assert!(sibling.0.try_wait().unwrap().is_none());
    }
}
