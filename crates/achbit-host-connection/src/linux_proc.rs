use std::{fs, io, path::Path};

pub(crate) struct Stat {
    pub state: u8,
    pub parent: i32,
    pub group: i32,
    pub threads: usize,
}

impl Stat {
    pub(crate) fn read(pid: i32) -> io::Result<Self> {
        Self::parse(&fs::read(format!("/proc/{pid}/stat"))?)
    }

    fn parse(bytes: &[u8]) -> io::Result<Self> {
        // comm may contain spaces, ')' or non-UTF8 bytes. Only the remaining
        // fields after its final ')' have a fixed, ASCII representation.
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid proc stat");
        let mut fields = bytes
            .iter()
            .rposition(|b| *b == b')')
            .and_then(|end| std::str::from_utf8(&bytes[end + 1..]).ok())
            .ok_or_else(invalid)?
            .split_ascii_whitespace();
        let [state] = fields.next().ok_or_else(invalid)?.as_bytes() else {
            return Err(invalid());
        };
        Ok(Self {
            state: *state,
            parent: fields
                .next()
                .and_then(|v| v.parse().ok())
                .ok_or_else(invalid)?,
            group: fields
                .next()
                .and_then(|v| v.parse().ok())
                .ok_or_else(invalid)?,
            // num_threads is field 20, following pgrp (field 5).
            threads: fields
                .nth(14)
                .and_then(|v| v.parse().ok())
                .ok_or_else(invalid)?,
        })
    }

    pub(crate) fn exited(&self) -> bool {
        // A group leader can call pthread_exit while another thread continues.
        matches!(self.state, b'Z' | b'X') && self.threads == 1
    }
}

pub(crate) fn lists_all_processes() -> io::Result<bool> {
    let pid = std::process::id().to_string();
    Ok(fs::read_link("/proc/self")? == Path::new(&pid)
        && unrestricted_mount(&fs::read_to_string("/proc/self/mounts")?))
}

fn unrestricted_mount(mounts: &str) -> bool {
    let mut found = false;
    for line in mounts.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(path) = fields.nth(1) else {
            return false;
        };
        if path == "/proc" {
            if found || fields.next() != Some("proc") {
                return false;
            }
            let Some(options) = fields.next() else {
                return false;
            };
            if options.split(',').any(|v| {
                v.split('=').next() == Some("hidepid") && !matches!(v, "hidepid=0" | "hidepid=off")
            }) {
                return false;
            }
            found = true;
        } else if path
            .strip_prefix("/proc/")
            .is_some_and(|p| p.starts_with(|c: char| c.is_ascii_digit()))
        {
            // A mount over a numeric directory can hide a process or its stat.
            return false;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unrestricted_procfs_can_confirm_the_list_is_complete() {
        for opts in ["rw", "rw,hidepid=off", "hidepid=0,relatime"] {
            assert!(unrestricted_mount(&format!("proc /proc proc {opts} 0 0")));
        }
        for opts in [
            "hidepid=1",
            "hidepid=2",
            "hidepid=4",
            "hidepid=noaccess",
            "hidepid=invisible",
            "hidepid=ptraceable",
            "hidepid",
            "hidepid=unknown",
        ] {
            assert!(!unrestricted_mount(&format!(
                "proc /proc proc rw,{opts} 0 0"
            )));
        }
        for mounts in [
            "",
            "proc /other proc rw",
            "none /proc tmpfs rw",
            "proc /proc proc",
            "proc /proc proc rw\nproc /proc proc rw,hidepid=2",
            "proc /proc proc rw\nnone /proc/27/stat tmpfs rw",
        ] {
            assert!(!unrestricted_mount(mounts));
        }
    }

    #[test]
    fn stat_uses_the_last_parenthesis_and_rejects_partial_data() {
        let bytes = b"18 (a ) \xff) Z 12 7 6 7 8 9 10 11 12 13 14 15 16 17 18 19 2 21";
        let stat = Stat::parse(bytes).unwrap();
        assert_eq!(
            (stat.state, stat.parent, stat.group, stat.threads),
            (b'Z', 12, 7, 2)
        );
        assert!(!stat.exited());
        for bad in [
            "18 (a",
            "18 (a) S 12",
            "18 (a) S ? 7 6 7 8 9 10 11 12 13 14 15 16 17 18 19 1",
        ] {
            assert!(Stat::parse(bad.as_bytes()).is_err());
        }
    }
}
