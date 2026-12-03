use super::*;
use std::fs::File;
use std::io::Read;

pub(super) struct Runner<'a> {
    pub stage: &'a Path,
    pub quarantine: &'a Path,
    pub check: &'a dyn Fn() -> Res<()>,
    pub deadline: Instant,
}

impl Runner<'_> {
    pub(super) fn git(&self, args: &[&str], input: Option<File>) -> Res<()> {
        self.git_to(args, input, "git-out")
    }

    pub(super) fn git_to(&self, args: &[&str], input: Option<File>, output: &str) -> Res<()> {
        let data = achbit_kernel_runtime::workspace_sandbox::windows::debug_git::verify(
            self.quarantine,
            args,
            input,
            self.check,
            self.deadline,
        )?;
        std::fs::write(self.stage.join(output), data).map_err(|_| "git_fetch_stage_failed")
    }

    pub(super) fn text(&self, name: &str, limit: usize) -> Res<String> {
        let mut text = String::new();
        File::open(self.stage.join(name))
            .and_then(|f| f.take(limit as u64 + 1).read_to_string(&mut text))
            .map_err(|_| "git_fetch_verify_failed")?;
        if text.len() > limit {
            return Err("git_fetch_verify_failed");
        }
        Ok(text)
    }
}
