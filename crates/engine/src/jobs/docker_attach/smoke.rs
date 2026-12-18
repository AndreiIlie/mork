//! Harmless POSIX `/bin/sh` fixture smoke runner exercising the reusable Docker attach transport end to end.

use std::collections::BTreeMap;
use std::time::Duration;

use super::AttachError;
use super::client::{ContainerCreateConfig, ContainerInspect, DockerClient};
use super::frame::StreamKind;
use super::session::{AttachEnd, AttachEvent, AttachOptions, AttachReader, AttachSession, AttachWriter, GapReason};
use crate::clock;

/// Default local preloaded image used by `mork container smoke` (matching `docs/docker-image-demo.sh`).
pub const DEFAULT_SMOKE_IMAGE: &str = "node:24-bookworm-slim";

const STEP_TIMEOUT: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const BURST_COUNT: usize = 64;

const FIXTURE_SCRIPT: &str = "\
printf 'READY:stdout\\n'
printf 'READY:stderr\\n' >&2
while IFS= read -r line; do
  case \"$line\" in
    PING:*)
      tok=\"${line#PING:}\"
      printf 'OUT:%s\\n' \"$tok\"
      printf 'ERR:%s\\n' \"$tok\" >&2
      ;;
    BURST:*)
      n=\"${line#BURST:}\"
      i=1
      while [ \"$i\" -le \"$n\" ]; do
        printf 'BURST_OUT:%s\\n' \"$i\"
        printf 'BURST_ERR:%s\\n' \"$i\" >&2
        i=$((i + 1))
      done
      ;;
    DELAY_GAP:*)
      tok=\"${line#DELAY_GAP:}\"
      printf 'GAP_ARMED:%s\\n' \"$tok\"
      sleep 1
      printf 'GAP_OUT:%s\\n' \"$tok\"
      printf 'GAP_ERR:%s\\n' \"$tok\" >&2
      printf 'GAP_DONE:%s\\n' \"$tok\"
      ;;
    EXIT:*)
      code=\"${line#EXIT:}\"
      printf 'FINAL_OUT:%s\\n' \"$code\"
      printf 'FINAL_ERR:%s\\n' \"$code\" >&2
      exit \"$code\"
      ;;
  esac
done
";

/// Verified outcome of one `mork container smoke` run, including the exact container ID removed on cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmokeReport {
    pub container_id: String,
    pub image: String,
    pub api_prefix: String,
    pub exit_code: i64,
    pub retained_gap_recovered: bool,
}

/// RAII guard that force-removes the single fixture container it owns on drop if not already removed.
pub struct ScopedContainer<'a> {
    client: &'a DockerClient,
    id: String,
    removed: bool,
}

impl<'a> ScopedContainer<'a> {
    /// Creates an isolated non-TTY fixture container wrapped in a scoped removal guard.
    pub fn create(client: &'a DockerClient, image: &str) -> Result<Self, AttachError> {
        let mut labels = BTreeMap::new();
        labels.insert("mork.fixture".into(), "docker-attach-smoke".into());
        let cfg = ContainerCreateConfig {
            image: image.to_owned(),
            cmd: vec!["/bin/sh".into(), "-c".into(), FIXTURE_SCRIPT.into()],
            labels,
        };
        let id = client.create_container(&cfg)?;
        Ok(Self { client, id, removed: false })
    }

    /// Returns the created container ID.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Explicitly force-removes the container and surfaces any daemon cleanup error.
    pub fn remove(mut self) -> Result<(), AttachError> {
        self.client.remove_container(&self.id, true)?;
        self.removed = true;
        Ok(())
    }
}

impl Drop for ScopedContainer<'_> {
    fn drop(&mut self) {
        if !self.removed {
            let _ = self.client.remove_container(&self.id, true);
            self.removed = true;
        }
    }
}

/// Runs the full local Docker attach fixture round trip and removes the scoped fixture container before returning.
pub fn run_smoke(client: &DockerClient, image: &str) -> Result<SmokeReport, AttachError> {
    if !client.image_exists(image)? {
        return Err(AttachError::Smoke(format!(
            "local image `{image}` was not found; Mork never pulls images (preload it or pass --image <local-image>)"
        )));
    }
    let scoped = ScopedContainer::create(client, image)?;
    let container_id = scoped.id().to_owned();
    let baseline = phase_startup_and_initial_io(client, &container_id)?;
    let logs_readable = wait_for_gap_output(client, &container_id)?;
    verify_still_running_unrestarted(client, &container_id, &baseline)?;
    phase_live_only_reconnect(client, &container_id)?;
    let (exit_code, retained_gap_recovered) = phase_retained_reconnect_and_exit(client, &container_id, logs_readable)?;
    scoped.remove()?;
    Ok(SmokeReport {
        container_id,
        image: image.to_owned(),
        api_prefix: client.api_prefix().to_owned(),
        exit_code,
        retained_gap_recovered,
    })
}

fn phase_startup_and_initial_io(client: &DockerClient, id: &str) -> Result<ContainerInspect, AttachError> {
    let session = AttachSession::open(client, id, &AttachOptions { fetch_retained: false, since: None })?;
    let (mut writer, mut reader) = session.split();
    client.start_container(id)?;

    let mut live = LineCollector::default();
    wait_live_lines(&mut reader, &mut live, "startup output", |c| {
        c.has_stdout("READY:stdout") && c.has_stderr("READY:stderr")
    })?;
    if !live.gaps.is_empty() {
        return Err(AttachError::Smoke("attach-before-start on a created container emitted an unexpected gap".into()));
    }

    verify_ping(&mut writer, &mut reader, &mut live, "init")?;
    verify_ping(&mut writer, &mut reader, &mut live, "followup")?;
    verify_fragmented_write(&mut writer, &mut reader, &mut live)?;
    verify_concurrent_burst(&mut writer, &mut reader, &mut live)?;

    let baseline = client.inspect_container(id)?;
    if !baseline.state.running || baseline.restart_count != 0 {
        return Err(AttachError::Smoke("fixture container was not running cleanly before disconnect".into()));
    }
    writer.write_stdin(b"DELAY_GAP:g1\n")?;
    writer.flush()?;
    wait_live_lines(&mut reader, &mut live, "gap arm acknowledgement", |c| c.has_stdout("GAP_ARMED:g1"))?;
    writer.detach();
    drain_expect_detached(&mut reader)?;
    Ok(baseline)
}

fn verify_ping(
    writer: &mut AttachWriter,
    reader: &mut AttachReader,
    live: &mut LineCollector,
    token: &str,
) -> Result<(), AttachError> {
    writer.write_stdin(format!("PING:{token}\n").as_bytes())?;
    writer.flush()?;
    let want_out = format!("OUT:{token}");
    let want_err = format!("ERR:{token}");
    wait_live_lines(reader, live, token, |c| c.has_stdout(&want_out) && c.has_stderr(&want_err))?;
    if live.has_stdout(&want_err) || live.has_stderr(&want_out) {
        return Err(AttachError::Smoke(format!("stdout/stderr separation broken on `{token}`")));
    }
    Ok(())
}

fn verify_fragmented_write(
    writer: &mut AttachWriter,
    reader: &mut AttachReader,
    live: &mut LineCollector,
) -> Result<(), AttachError> {
    for piece in [b"P".as_slice(), b"ING:", b"frag", b"-bound", b"ary\n"] {
        writer.write_stdin(piece)?;
        writer.flush()?;
    }
    wait_live_lines(reader, live, "fragmented write", |c| {
        c.has_stdout("OUT:frag-boundary") && c.has_stderr("ERR:frag-boundary")
    })
}

fn verify_concurrent_burst(
    writer: &mut AttachWriter,
    reader: &mut AttachReader,
    live: &mut LineCollector,
) -> Result<(), AttachError> {
    let mut bg_writer = writer.try_clone()?;
    let handle = std::thread::spawn(move || -> Result<(), AttachError> {
        bg_writer.write_stdin(format!("BURST:{BURST_COUNT}\n").as_bytes())?;
        for idx in 1..=8 {
            bg_writer.write_stdin(format!("PING:conc-{idx}\n").as_bytes())?;
        }
        bg_writer.flush()
    });
    let last_out = format!("BURST_OUT:{BURST_COUNT}");
    let last_err = format!("BURST_ERR:{BURST_COUNT}");
    let wait_res = wait_live_lines(reader, live, "concurrent burst", |c| {
        c.has_stdout(&last_out) && c.has_stderr(&last_err) && c.has_stdout("OUT:conc-8") && c.has_stderr("ERR:conc-8")
    });
    let write_res = handle.join().map_err(|_| AttachError::Smoke("concurrent writer thread panicked".into()))?;
    write_res?;
    wait_res?;
    if live.stdout.iter().any(|l| l.starts_with("BURST_ERR:"))
        || live.stderr.iter().any(|l| l.starts_with("BURST_OUT:"))
    {
        return Err(AttachError::Smoke("concurrent burst mixed stdout and stderr frames".into()));
    }
    Ok(())
}

fn wait_for_gap_output(client: &DockerClient, id: &str) -> Result<bool, AttachError> {
    let start = clock::instant();
    loop {
        match client.container_logs(id, None) {
            Ok(frames) => {
                let mut logs = LineCollector::default();
                for frame in frames {
                    logs.push(frame.stream, &frame.payload);
                }
                if logs.has_stdout("GAP_DONE:g1") {
                    return Ok(true);
                }
            }
            Err(AttachError::Http { status: 501, .. }) => {
                clock::sleep(Duration::from_millis(1500));
                return Ok(false);
            }
            Err(err) => return Err(err),
        }
        if clock::elapsed(start) >= STEP_TIMEOUT {
            return Err(AttachError::Smoke("timed out waiting for disconnected container to emit gap output".into()));
        }
        clock::sleep(POLL_INTERVAL);
    }
}

fn verify_still_running_unrestarted(
    client: &DockerClient,
    id: &str,
    baseline: &ContainerInspect,
) -> Result<(), AttachError> {
    let current = client.inspect_container(id)?;
    if !current.state.running {
        return Err(AttachError::Smoke("container stopped after client detach".into()));
    }
    if current.state.pid != baseline.state.pid
        || current.state.started_at != baseline.state.started_at
        || current.restart_count != 0
    {
        return Err(AttachError::Smoke("container restarted across client detach/reconnect".into()));
    }
    Ok(())
}

fn phase_live_only_reconnect(client: &DockerClient, id: &str) -> Result<(), AttachError> {
    let session = AttachSession::open(client, id, &AttachOptions { fetch_retained: false, since: None })?;
    let (mut writer, mut reader) = session.split();
    let mut live = LineCollector::default();
    match reader.next_event()? {
        Some(AttachEvent::Gap { reason: GapReason::LiveOnly, .. }) => {}
        other => {
            return Err(AttachError::Smoke(format!("expected live_only gap notice on reconnect, got {other:?}")));
        }
    }
    verify_ping(&mut writer, &mut reader, &mut live, "after-live-reconnect")?;
    if live.has_stdout("GAP_OUT:g1") || live.has_stderr("GAP_ERR:g1") {
        return Err(AttachError::Smoke("live-only reconnect unexpectedly delivered disconnected gap output".into()));
    }
    if live.has_stdout("OUT:init") || live.has_stdout("OUT:followup") {
        return Err(AttachError::Smoke("live-only reconnect unexpectedly replayed earlier input".into()));
    }
    writer.detach();
    drain_expect_detached(&mut reader)
}

fn phase_retained_reconnect_and_exit(
    client: &DockerClient,
    id: &str,
    logs_readable: bool,
) -> Result<(i64, bool), AttachError> {
    let session = AttachSession::open(client, id, &AttachOptions { fetch_retained: true, since: None })?;
    let (mut writer, mut reader) = session.split();
    let mut retained = LineCollector::default();
    let gap_reason = read_retained_until_gap(&mut reader, &mut retained)?;
    let recovered = verify_retained_gap(gap_reason, &retained, logs_readable)?;

    let mut live = LineCollector::default();
    verify_ping(&mut writer, &mut reader, &mut live, "after-retained-reconnect")?;
    writer.write_stdin(b"EXIT:0\n")?;
    writer.flush()?;
    drain_live_to_eof(&mut reader, &mut live)?;
    if !live.has_stdout("FINAL_OUT:0") || !live.has_stderr("FINAL_ERR:0") {
        return Err(AttachError::Smoke("final live stdout/stderr frames were not drained before stream EOF".into()));
    }
    let exit = client.wait_exit(id)?;
    if exit.status_code != 0 || exit.oom_killed {
        return Err(AttachError::Smoke(format!(
            "expected clean exit status 0, got code={} oom_killed={} error={:?}",
            exit.status_code, exit.oom_killed, exit.error
        )));
    }
    Ok((exit.status_code, recovered))
}

fn read_retained_until_gap(reader: &mut AttachReader, retained: &mut LineCollector) -> Result<GapReason, AttachError> {
    loop {
        match reader.next_event()? {
            Some(AttachEvent::Retained { stream, data }) => retained.push(stream, &data),
            Some(AttachEvent::Gap { reason, .. }) => return Ok(reason),
            Some(AttachEvent::Live { .. }) => {
                return Err(AttachError::Smoke("received live event before retained gap boundary".into()));
            }
            None => return Err(AttachError::Smoke("attach stream ended before retained gap boundary".into())),
        }
    }
}

fn verify_retained_gap(reason: GapReason, retained: &LineCollector, logs_readable: bool) -> Result<bool, AttachError> {
    if logs_readable {
        if reason != GapReason::RetainedCatchUp {
            return Err(AttachError::Smoke(format!("expected retained_catch_up gap, got {reason:?}")));
        }
        if !retained.has_stdout("GAP_OUT:g1") || !retained.has_stderr("GAP_ERR:g1") {
            return Err(AttachError::Smoke(
                "retained catch-up logs missed disconnected stdout/stderr gap output".into(),
            ));
        }
        Ok(true)
    } else if reason == GapReason::RetainedUnavailable {
        Ok(false)
    } else {
        Err(AttachError::Smoke(format!("expected retained_unavailable gap, got {reason:?}")))
    }
}

fn drain_expect_detached(reader: &mut AttachReader) -> Result<(), AttachError> {
    let start = clock::instant();
    while reader.next_event_polling(POLL_INTERVAL, || clock::elapsed(start) >= STEP_TIMEOUT)?.is_some() {}
    if reader.end() != AttachEnd::Detached {
        return Err(AttachError::Smoke("expected clean Detached end after writer.detach()".into()));
    }
    Ok(())
}

fn drain_live_to_eof(reader: &mut AttachReader, live: &mut LineCollector) -> Result<(), AttachError> {
    let start = clock::instant();
    while let Some(ev) = reader.next_event_polling(POLL_INTERVAL, || clock::elapsed(start) >= STEP_TIMEOUT)? {
        record_live_event(live, ev)?;
    }
    if reader.end() != AttachEnd::StreamEof {
        return Err(AttachError::Smoke("timed out waiting for container attach stream EOF after EXIT:0".into()));
    }
    Ok(())
}

fn wait_live_lines(
    reader: &mut AttachReader,
    live: &mut LineCollector,
    label: &str,
    done: impl Fn(&LineCollector) -> bool,
) -> Result<(), AttachError> {
    let start = clock::instant();
    while !done(live) {
        if clock::elapsed(start) >= STEP_TIMEOUT {
            return Err(AttachError::Smoke(format!("timed out waiting for {label}")));
        }
        let Some(ev) = reader.next_event_polling(POLL_INTERVAL, || clock::elapsed(start) >= STEP_TIMEOUT)? else {
            if clock::elapsed(start) >= STEP_TIMEOUT {
                return Err(AttachError::Smoke(format!("timed out waiting for {label}")));
            }
            return Err(AttachError::Smoke(format!("attach stream ended before {label}")));
        };
        record_live_event(live, ev)?;
    }
    Ok(())
}

fn record_live_event(live: &mut LineCollector, ev: AttachEvent) -> Result<(), AttachError> {
    match ev {
        AttachEvent::Live { stream, data } => live.push(stream, &data),
        AttachEvent::Gap { reason, .. } => live.gaps.push(reason),
        AttachEvent::Retained { .. } => {
            return Err(AttachError::Smoke("unexpected retained event during live streaming".into()));
        }
    }
    Ok(())
}

#[derive(Default)]
struct LineCollector {
    out_buf: Vec<u8>,
    err_buf: Vec<u8>,
    stdout: Vec<String>,
    stderr: Vec<String>,
    gaps: Vec<GapReason>,
}

impl LineCollector {
    fn push(&mut self, stream: StreamKind, data: &[u8]) {
        let (buf, lines) = match stream {
            StreamKind::Stdout => (&mut self.out_buf, &mut self.stdout),
            StreamKind::Stderr => (&mut self.err_buf, &mut self.stderr),
        };
        buf.extend_from_slice(data);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line[..line.len() - 1]).trim_end_matches('\r').to_owned();
            lines.push(text);
        }
    }

    fn has_stdout(&self, want: &str) -> bool {
        self.stdout.iter().any(|l| l == want)
    }

    fn has_stderr(&self, want: &str) -> bool {
        self.stderr.iter().any(|l| l == want)
    }
}
