//! Native read-only ConPTY; drain independently of browser viewers.
use anyhow::{Context, Result, ensure};
use std::{
    fs::{File, OpenOptions}, io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path, ptr::null, thread::{self, JoinHandle},
};
use tokio::sync::watch;
use windows_sys::Win32::{
    Foundation::HANDLE,
    System::{Console::{ClosePseudoConsole, CreatePseudoConsole, COORD, HPCON}, Pipes::CreatePipe},
};
pub const COLS: i16 = 120;
pub const ROWS: i16 = 30;

#[derive(Clone, Debug, Default)]
pub struct OutputState {
    pub start: u64,
    pub generation: u64,
    pub error: Option<String>,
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

pub struct Terminal {
    pub handle: HPCON,
    // Input stays open for this read-only session; no web keyboard path.
    _input: OwnedHandle,
    endpoints: Option<(OwnedHandle, OwnedHandle)>,
    reader: Option<JoinHandle<()>>,
}
impl Terminal {
    pub fn new(log: &Path, updates: Output) -> Result<Self> {
        let mut file = OpenOptions::new().create(true).append(true).open(log)
            .context("open process terminal transcript")?;
        let start = file.metadata()?.len();
        let (input_read, input_write) = pipe().context("create terminal input pipe")?;
        let (output_read, output_write) = pipe().context("create terminal output pipe")?;
        // Reset display at generation boundaries; retain previous transcripts.
        file.write_all(b"\x1bc").context("write terminal session boundary")?;
        let mut handle = 0;
        let result = unsafe { CreatePseudoConsole(COORD { X: COLS, Y: ROWS },
            input_read.as_raw_handle(), output_write.as_raw_handle(), 0, &mut handle) };
        ensure!(result >= 0, "CreatePseudoConsole failed (HRESULT 0x{:08x})", result as u32);
        let mut terminal = Self { handle, _input: input_write,
            endpoints: Some((input_read, output_write)), reader: None };
        updates.send_modify(|s| {
            s.start = start;
            s.generation = s.generation.wrapping_add(1);
            s.error = None;
        });
        let reader = thread::Builder::new().name("conpty-output".into()).spawn(move || {
            let mut input = File::from(output_read);
            let mut buf = [0u8; 16384];
            let mut lost = false;
            loop {
                match input.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if !lost {
                            match file.write_all(&buf[..n]) {
                                Ok(()) => updates.send_modify(|_| {}),
                                Err(e) => {
                                    lost = true;
                                    tracing::error!(error = %e, "terminal transcript write failed; draining output");
                                    updates.send_modify(|s| s.error = Some("Terminal transcript write failed".into()));
                                }
                            }
                        }
                    }
                    Err(e) if matches!(e.raw_os_error(), Some(109 | 232 | 233)) => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        tracing::error!(error = %e, "terminal output read failed");
                        updates.send_modify(|s| s.error = Some("Terminal output read failed".into()));
                        break;
                    }
                }
            }
        }).context("start terminal output reader")?;
        terminal.reader = Some(reader);
        Ok(terminal)
    }
    pub fn release_endpoints(&mut self) { self.endpoints.take(); }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        self.release_endpoints();
        // Keep the independent reader alive through synchronous close on older Windows.
        unsafe { ClosePseudoConsole(self.handle); }
        if let Some(reader) = self.reader.take() {
            if reader.join().is_err() { tracing::error!("terminal output reader panicked"); }
        }
    }
}
