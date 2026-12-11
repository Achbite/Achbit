//! Adapt owned Windows anonymous pipes to the async vendor Wire. The child
//! remains owned by the LPAC Job; no asynchronous wrapper can cancel a Win32
//! blocking pipe syscall on its own.
use super::runner::Child;
use std::{
    io::{Read, Write},
    thread,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    runtime::Handle,
    sync::watch,
};

pub(super) type WireStream = tokio::io::Join<DuplexStream, DuplexStream>;

const CAPACITY: usize = 32 * 1024;
const CHUNK: usize = 8 * 1024;

pub(super) struct Bridge {
    stop: watch::Sender<bool>,
    writer: thread::JoinHandle<std::io::Result<()>>,
    reader: thread::JoinHandle<std::io::Result<()>>,
    stderr: thread::JoinHandle<std::io::Result<Vec<u8>>>,
}

impl Bridge {
    pub(super) fn open(child: &mut Child, runtime: &Handle) -> (WireStream, Self) {
        Self::open_with_stderr(child, runtime, 0)
    }

    pub(super) fn open_with_stderr(
        child: &mut Child,
        runtime: &Handle,
        limit: usize,
    ) -> (WireStream, Self) {
        // Independent peer lifetimes: stdout EOF must be visible even if
        // stdin is still open, and stdin broken-pipe must not wait for stdout.
        let (wire_writes, mut from_wire) = tokio::io::duplex(CAPACITY);
        let (wire_reads, mut to_wire) = tokio::io::duplex(CAPACITY);
        let wire = tokio::io::join(wire_reads, wire_writes);
        let mut input = child.stdin.take().expect("LPAC stdin");
        let mut output = child.stdout.take().expect("LPAC stdout");
        let mut error = child.stderr.take().expect("LPAC stderr");
        let (stop, mut write_stop) = watch::channel(false);
        let mut read_stop = stop.subscribe();
        let writer_runtime = runtime.clone();
        let writer = thread::spawn(move || {
            let mut bytes = [0; CHUNK];
            loop {
                let n = writer_runtime.block_on(async {
                    tokio::select! {
                        biased;
                        _ = write_stop.wait_for(|stop| *stop) => Ok(0),
                        n = from_wire.read(&mut bytes) => n,
                    }
                })?;
                if n == 0 {
                    return Ok(());
                }
                input.write_all(&bytes[..n])?;
            }
        });
        let reader_runtime = runtime.clone();
        let reader = thread::spawn(move || {
            let mut bytes = [0; CHUNK];
            loop {
                let n = output.read(&mut bytes)?;
                if n == 0 {
                    return Ok(());
                }
                let forward = reader_runtime.block_on(async {
                    tokio::select! {
                        biased;
                        _ = read_stop.wait_for(|stop| *stop) => false,
                        result = to_wire.write_all(&bytes[..n]) => result.is_ok(),
                    }
                });
                if !forward {
                    return Ok(());
                }
            }
        });
        let stderr = thread::spawn(move || {
            let mut prefix = Vec::new();
            (&mut error)
                .take(limit.min(8192) as u64)
                .read_to_end(&mut prefix)?;
            std::io::copy(&mut error, &mut std::io::sink())?;
            Ok(prefix)
        });
        (
            wire,
            Self {
                stop,
                writer,
                reader,
                stderr,
            },
        )
    }

    /// Wake pumps blocked on the async buffer, then stop the Job to wake
    /// pumps blocked in Win32. When the Job failed to stop, never block forever
    /// joining readers and never report a confirmed release.
    pub(super) fn close(self, child: &mut Child) -> Result<(), String> {
        self.close_with_diagnostics(child).map(|_| ())
    }

    pub(super) fn close_with_diagnostics(self, child: &mut Child) -> Result<Vec<u8>, String> {
        self.stop.send_replace(true);
        child.stop()?;
        let writer = self.writer.join();
        let reader = self.reader.join();
        let stderr = self.stderr.join();
        // Cancellation commonly closes a pipe mid-I/O; only a panicked pump
        // is unexpected during shutdown. The Wire sees closure through its
        // own I/O before shutdown and owns protocol success/failure.
        if writer.is_err() || reader.is_err() || stderr.is_err() {
            return Err("external_agent_stdio_pump_panicked".into());
        }
        Ok(stderr.expect("joined stderr").unwrap_or_default())
    }
}
