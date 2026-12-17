//! Native ConPTY capture. The pipe reader never performs transcript I/O.
use anyhow::{Context, Result, ensure};
use crate::history::{History, Recording, Session};
use std::{
    collections::VecDeque,
    fs::File, io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null,
    sync::{Arc, Condvar, Mutex, atomic::{AtomicUsize, Ordering}},
    thread::{self, JoinHandle}, time::Duration,
};
use tokio::sync::watch;
use windows_sys::Win32::{
    Foundation::HANDLE,
    System::{Console::{ClosePseudoConsole, CreatePseudoConsole, COORD, HPCON}, Pipes::CreatePipe, IO::CancelSynchronousIo, Threading::WaitForSingleObject},
};
pub const COLS: i16 = 120;
pub const ROWS: i16 = 30;
const WINDOW_BYTES: usize = 1024 * 1024;
const MAX_WINDOWS: usize = 16;
static WINDOWS: AtomicUsize = AtomicUsize::new(0);

struct Permit;
impl Permit {
    fn acquire() -> Option<Self> {
        WINDOWS.try_update(Ordering::AcqRel, Ordering::Acquire,
            |n| (n < MAX_WINDOWS).then_some(n + 1)).ok().map(|_| Self)
    }
}
impl Drop for Permit {
    fn drop(&mut self) { WINDOWS.fetch_sub(1, Ordering::AcqRel); }
}

#[derive(Default)]
struct Window {
    chunks: VecDeque<(u64, Arc<[u8]>)>,
    bytes: usize,
    next: u64,
    ended: bool,
}
pub enum ReadWindow {
    Data(Arc<[u8]>, usize),
    Gap(u64),
    Pending,
    End,
}
pub struct Capture {
    window: Mutex<Window>,
    changed: Condvar,
    capacity: usize,
    permit: Mutex<Option<Permit>>,
}
impl Capture {
    fn new() -> Self {
        let permit = Permit::acquire();
        Self { window: Mutex::new(Window::default()), changed: Condvar::new(),
            capacity: if permit.is_some() { WINDOW_BYTES } else { 0 }, permit: Mutex::new(permit) }
    }
    fn push(&self, bytes: &[u8]) {
        let mut w = self.window.lock().unwrap();
        let start = w.next;
        w.next += bytes.len() as u64;
        if bytes.len() <= self.capacity {
            while w.bytes + bytes.len() > self.capacity {
                if let Some((_, old)) = w.chunks.pop_front() { w.bytes -= old.len(); }
            }
            w.bytes += bytes.len();
            w.chunks.push_back((start, Arc::from(bytes)));
        } else {
            w.chunks.clear();
            w.bytes = 0;
        }
        self.changed.notify_all();
    }
    fn finish(&self) {
        self.window.lock().unwrap().ended = true;
        self.changed.notify_all();
    }
    fn at(w: &Window, offset: u64) -> ReadWindow {
        if offset < w.next - w.bytes as u64 { return ReadWindow::Gap(w.next - w.bytes as u64); }
        for (start, bytes) in &w.chunks {
            if offset >= *start && offset - *start < bytes.len() as u64 {
                return ReadWindow::Data(bytes.clone(), (offset - *start) as usize);
            }
        }
        if w.ended { ReadWindow::End } else { ReadWindow::Pending }
    }
    #[cfg(test)]
    pub(crate) fn fixture(capacity: usize) -> Arc<Self> {
        Arc::new(Self { window: Mutex::new(Window::default()), changed: Condvar::new(),
            capacity, permit: Mutex::new(None) })
    }
    #[cfg(test)]
    pub(crate) fn fixture_push(&self, bytes: &[u8]) { self.push(bytes); }
    #[cfg(test)]
    pub(crate) fn fixture_finish(&self) { self.finish(); }
    pub fn read(&self, offset: u64) -> ReadWindow {
        Self::at(&self.window.lock().unwrap(), offset)
    }
    fn retire(&self) {
        let mut w = self.window.lock().unwrap();
        w.chunks.clear();
        w.bytes = 0;
        self.permit.lock().unwrap().take();
    }
    fn wait(&self, offset: u64) -> ReadWindow {
        let mut w = self.window.lock().unwrap();
        loop {
            let item = Self::at(&w, offset);
            if !matches!(item, ReadWindow::Pending) { return item; }
            w = self.changed.wait(w).unwrap();
        }
    }
}

#[derive(Clone, Default)]
pub struct OutputState {
    pub generation: u64,
    pub session_id: Option<String>,
    pub capture: Option<Arc<Capture>>,
    pub committed: u64,
    pub error: Option<String>,
    pub recording_error: Option<String>,
    pub ended: bool,
    pub finalized: bool,
}
pub type Output = watch::Sender<OutputState>;
pub fn output() -> Output { watch::channel(OutputState::default()).0 }

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut read: HANDLE = std::ptr::null_mut();
    let mut write: HANDLE = std::ptr::null_mut();
    if unsafe { CreatePipe(&mut read, &mut write, null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { (OwnedHandle::from_raw_handle(read), OwnedHandle::from_raw_handle(write)) })
}

fn record(history: &History, session: Session, capture: &Capture, updates: &Output) -> Result<()> {
    let id = session.id.clone();
    #[cfg(test)] let app = session.app_id.clone();
    let (mut file, limit) = history.begin(session)?;
    #[cfg(test)] history.apply_test_recorder_stall(&app);
    let mut offset = 0;
    let mut checkpoint = 0;
    let result = (|| -> Result<Recording> {
        loop {
            match capture.wait(offset) {
                ReadWindow::Data(bytes, skip) => {
                    let available = &bytes[skip..];
                    let count = available.len().min((limit - offset) as usize);
                    file.write_all(&available[..count])?;
                    offset += count as u64;
                    updates.send_modify(|s| s.committed = offset);
                    if offset - checkpoint >= 256 * 1024 {
                        file.sync_all()?;
                        history.checkpoint(&id, offset)?;
                        checkpoint = offset;
                    }
                    if count != available.len() { return Ok(Recording::Limited); }
                }
                ReadWindow::Gap(_) => return Ok(Recording::Incomplete),
                ReadWindow::End => return Ok(if updates.borrow().error.is_some() { Recording::Incomplete } else { Recording::Complete }),
                ReadWindow::Pending => unreachable!(),
            }
        }
    })();
    let sync = file.sync_all();
    let physical = file.metadata().ok().map(|m| m.len());
    drop(file);
    let durable = if sync.is_ok() { offset } else { checkpoint };
    let state = match (&result, &sync) {
        (Ok(state), Ok(())) => *state,
        _ => Recording::Incomplete,
    };
    updates.send_modify(|s| s.committed = durable);
    history.finish(&id, durable, physical, state)?;
    result?;
    sync?;
    ensure!(state == Recording::Complete, "terminal recording is {state:?}");
    Ok(())
}

pub struct Terminal {
    pub handle: HPCON,
    // Input stays open for this read-only session; no web keyboard path.
    _input: OwnedHandle,
    endpoints: Option<(OwnedHandle, OwnedHandle)>,
    reader: Option<JoinHandle<()>>,
    recorder: Option<JoinHandle<()>>,
    capture: Option<Arc<Capture>>,
    history: Arc<History>,
    session_id: String,
    updates: Output,
}
impl Terminal {
    /// `action` (ID, name) tags an action run's own session; `app_*` always
    /// name the managed (parent) application.
    pub fn new(history: &Arc<History>, app_id: &str, app_name: &str, action: Option<(&str, &str)>, updates: Output) -> Result<Self> {
        let mut session = Session::new(crate::config::random_token()?, app_id, app_name);
        if let Some((id, name)) = action { session = session.for_action(id, name); }
        let (input_read, input_write) = pipe().context("create terminal input pipe")?;
        let (output_read, output_write) = pipe().context("create terminal output pipe")?;
        let mut handle = 0;
        let result = unsafe { CreatePseudoConsole(COORD { X: COLS, Y: ROWS },
            input_read.as_raw_handle(), output_write.as_raw_handle(), 0, &mut handle) };
        ensure!(result >= 0, "CreatePseudoConsole failed (HRESULT 0x{:08x})", result as u32);
        let mut terminal = Self { handle, _input: input_write,
            endpoints: Some((input_read, output_write)), reader: None, recorder: None, capture: None,
            history: history.clone(), session_id: session.id.clone(), updates: updates.clone() };
        let capture = Arc::new(Capture::new());
        terminal.capture = Some(capture.clone());
        updates.send_modify(|s| {
            s.session_id = Some(session.id.clone());
            s.generation = s.generation.wrapping_add(1);
            s.capture = Some(capture.clone());
            s.committed = 0;
            s.error = None;
            s.recording_error = None;
            s.ended = false;
            s.finalized = false;
        });
        let reader_capture = capture.clone();
        let reader_updates = updates.clone();
        let reader = thread::Builder::new().name("conpty-output".into()).spawn(move || {
            let mut input = File::from(output_read);
            let mut buf = [0u8; 16384];
            loop {
                match input.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        reader_capture.push(&buf[..n]);
                        reader_updates.send_modify(|_| {});
                    }
                    Err(e) if matches!(e.raw_os_error(), Some(109 | 232 | 233)) => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        tracing::error!(error = %e, "terminal output read failed");
                        reader_updates.send_modify(|s| s.error = Some("Terminal output read failed".into()));
                        break;
                    }
                }
            }
            reader_capture.finish();
            reader_updates.send_modify(|s| s.ended = true);
        }).context("start terminal output reader")?;
        terminal.reader = Some(reader);
        if capture.capacity == 0 {
            updates.send_modify(|s| s.recording_error = Some("Terminal capture capacity exhausted; output is drained but not retained".into()));
        } else {
            let recorder_updates = updates.clone();
            let history = history.clone();
            match thread::Builder::new().name("conpty-recorder".into()).spawn(move || {
                if let Err(e) = record(&history, session, &capture, &recorder_updates) {
                    tracing::warn!(error = %e, "terminal recording incomplete; native capture continues");
                    recorder_updates.send_modify(|s| s.recording_error = Some("Terminal recording incomplete".into()));
                }
            }) {
                Ok(recorder) => terminal.recorder = Some(recorder),
                Err(e) => {
                    tracing::error!(error = %e, "cannot start terminal recorder");
                    updates.send_modify(|s| s.recording_error = Some("Terminal recording unavailable".into()));
                }
            }
        }
        Ok(terminal)
    }
    pub fn release_endpoints(&mut self) { self.endpoints.take(); }
}
// Native wait is event-driven on the normal path. Only an observed stalled
// worker enters the cancellation path. Cancellation is a request, never proof:
// ownership stays here until the actual thread exits and is joined.
fn join_io(worker: JoinHandle<()>, stage: &str, updates: &Output, recording: bool) {
    let raw = worker.as_raw_handle();
    if unsafe { WaitForSingleObject(raw, 2000) } != 0 {
        tracing::warn!(stage, "terminal I/O did not complete; requesting cancellation");
        updates.send_modify(|s| {
            let message = Some(format!("Terminal {stage} stalled; cancellation requested"));
            if recording { s.recording_error = message; } else { s.error = message; }
        });
        while !worker.is_finished() {
            if unsafe { CancelSynchronousIo(raw) } == 0 {
                let error = io::Error::last_os_error();
                // ERROR_NOT_FOUND can race the next I/O or actual completion.
                if error.raw_os_error() != Some(1168) {
                    tracing::debug!(stage, error=%error, "terminal cancellation request did not complete");
                }
            }
            match unsafe { WaitForSingleObject(raw, 250) } {
                0 => break,
                258 => {}
                _ => thread::sleep(Duration::from_millis(250)),
            }
        }
    }
    if worker.join().is_err() {
        tracing::error!(stage, "terminal I/O worker panicked");
        updates.send_modify(|s| {
            let message = Some(format!("Terminal {stage} worker failed"));
            if recording { s.recording_error = message; } else { s.error = message; }
        });
    }
}
// The same ordering is exercised with a synchronous-close fixture: the
// close operation may wait for output consumption, so joining comes after it.
fn drain_and_join(close: impl FnOnce(), reader: Option<JoinHandle<()>>,
    recorder: Option<JoinHandle<()>>, capture: Option<&Capture>, updates: &Output) {
    close();
    if let Some(reader) = reader { join_io(reader, "reader", updates, false); }
    if let Some(capture) = capture { capture.finish(); }
    if let Some(recorder) = recorder { join_io(recorder, "recorder", updates, true); }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        self.release_endpoints();
        let handle = self.handle;
        drain_and_join(|| unsafe { ClosePseudoConsole(handle) }, self.reader.take(),
            self.recorder.take(), self.capture.as_deref(), &self.updates);
        if let Some(capture) = self.capture.take() { capture.retire(); }
        self.history.deactivate(&self.session_id);
        self.updates.send_modify(|s| { s.ended = true; s.finalized = true; });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_consumer_does_not_block_capture_or_splice_evicted_bytes() {
        let c = Capture { window: Mutex::new(Window::default()), changed: Condvar::new(),
            capacity: 8, permit: Mutex::new(None) };
        c.push(b"abcd");
        c.push(b"efgh");
        c.push(b"ijkl");
        assert!(matches!(c.read(0), ReadWindow::Gap(_)));
        match c.read(6) {
            ReadWindow::Data(bytes, skip) => assert_eq!(&bytes[skip..], b"gh"),
            _ => panic!("missing retained bytes"),
        }
        c.finish();
        assert!(matches!(c.read(12), ReadWindow::End));
    }
    #[test]
    fn native_synchronous_pipe_read_cancellation_completes() {
        let (reader, writer) = pipe().unwrap();
        let (entered, waiting) = std::sync::mpsc::channel();
        let task = thread::spawn(move || {
            let mut file = File::from(reader);
            entered.send(()).unwrap();
            file.read(&mut [0u8; 1])
        });
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        let raw = task.as_raw_handle();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !task.is_finished() && std::time::Instant::now() < deadline {
            unsafe { CancelSynchronousIo(raw); }
            unsafe { WaitForSingleObject(raw, 25); }
        }
        // Close only after verifying cancellation completion, or to unblock
        // a failed fixture before reporting the failure.
        let completed = task.is_finished();
        drop(writer);
        let result = task.join().unwrap();
        assert!(completed, "native cancellation did not complete");
        assert_eq!(result.unwrap_err().raw_os_error(), Some(995));
    }
    #[test]
    fn synchronous_close_can_wait_for_final_output_before_reader_join() {
        let (reader, writer) = pipe().unwrap();
        let capture = Arc::new(Capture::new());
        let target = capture.clone();
        let (done, consumed) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let mut reader = File::from(reader);
            let mut bytes = [0; 5];
            reader.read_exact(&mut bytes).unwrap();
            target.push(&bytes);
            done.send(()).unwrap();
        });
        drain_and_join(move || {
            let mut writer = File::from(writer);
            writer.write_all(b"final").unwrap();
            consumed.recv_timeout(Duration::from_secs(2)).unwrap();
        }, Some(worker), None, Some(&capture), &output());
        match capture.read(0) {
            ReadWindow::Data(bytes, skip) => assert_eq!(&bytes[skip..], b"final"),
            _ => panic!("missing final output"),
        }
        assert!(matches!(capture.read(5), ReadWindow::End));
    }
    #[test]
    fn quota_limit_preserves_exact_prefix_and_remaining_live_bytes() {
        let root = std::env::temp_dir().join(format!("pm-limit-{}", crate::config::random_token().unwrap()));
        let history = History::open_limits(root.clone(), 32, 2);
        let session = Session::new("e".repeat(64), "quota", "Quota fixture");
        let capture = Capture { window: Mutex::new(Window::default()), changed: Condvar::new(),
            capacity: 64, permit: Mutex::new(None) };
        let payload = [b'x'; 40];
        capture.push(&payload);
        capture.finish();
        let updates = output();
        assert!(record(&history, session.clone(), &capture, &updates).is_err());
        assert_eq!(updates.borrow().committed, 32);
        assert_eq!(history.sessions()[0].recording, Recording::Limited);
        assert_eq!(std::fs::read(history.path(&session.id)).unwrap(), payload[..32]);
        match capture.read(32) {
            ReadWindow::Data(bytes, skip) => assert_eq!(&bytes[skip..], &payload[32..]),
            _ => panic!("quota must not truncate live bytes"),
        }
        history.deactivate(&session.id);
        drop(history);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn zero_capacity_still_advances_and_finishes() {
        let c = Capture { window: Mutex::new(Window::default()), changed: Condvar::new(),
            capacity: 0, permit: Mutex::new(None) };
        c.push(b"discarded");
        assert!(matches!(c.read(0), ReadWindow::Gap(_)));
        c.finish();
        assert!(matches!(c.read(9), ReadWindow::End));
    }
}
