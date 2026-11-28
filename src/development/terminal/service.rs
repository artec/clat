use super::*;
impl Terminals {
    pub(in crate::development) fn request(
        &self,
        method: &str,
        value: &Value,
    ) -> Result<Value, String> {
        if self.closed.load(Ordering::SeqCst) {
            return Err("host_closed".into());
        }
        // Read-only listing deliberately stays off the input lane: the 3s
        // directory poll must never queue keystrokes behind its registry read
        // (store saves are atomic renames, so a concurrent save cannot tear
        // this read; a stale row self-corrects on the next poll).
        if method == "terminal.list" {
            return self.list();
        }
        let _lane = self.lane.lock().map_err(|_| "terminal_busy")?;
        if matches!(method, "terminal.remove" | "terminal.removeEnded") {
            return self.remove(method, value);
        }
        if method == "terminal.rename" {
            return self.rename(value);
        }
        if method == "terminal.shells" {
            return Ok(json!({"shells":shells::choices()}));
        }
        if method == "terminal.create" {
            return self.create(value);
        }
        let entry = self.entry(&identity(value, "id")?)?;
        match method {
            "terminal.claim" => self.claim(&entry, value),
            "terminal.input" => input(&entry, value),
            "terminal.resize" => resize(&entry, value),
            "terminal.close" => {
                entry.close()?;
                self.persist()?;
                Ok(json!({"ended":true}))
            }
            _ => Err("unknown_method".into()),
        }
    }
    pub(super) fn list(&self) -> Result<Value, String> {
        let registry: Registry = self.store.load_existing("terminals.json")?;
        let entries = self.entries.lock().map_err(|_| "terminal_busy")?;
        let mut visible = Vec::new();
        // The registry also deduplicates creates across restarts. A row on disk
        // alone has no process or output to show in the directory.
        for row in registry.terminals {
            let Some(entry) = entries.get(&row.id) else {
                continue;
            };
            let metadata = entry.metadata.lock().map_err(|_| "terminal_busy")?.clone();
            if metadata.phase != "ended" || entry.has_pending_or_retained_output()? {
                visible.push(metadata);
            }
        }
        Ok(json!({"terminals":visible}))
    }
    fn claim(&self, entry: &Entry, value: &Value) -> Result<Value, String> {
        let client = identity(value, "clientId")?;
        let mut control = entry.control.lock().map_err(|_| "terminal_busy")?;
        if control.client != client && value["takeover"] != true {
            return Ok(json!({"controlled":false,"lease":control.lease}));
        }
        if control.client != client {
            control.client = client;
            control.lease += 1;
            control.sequence = 0;
        }
        Ok(json!({"controlled":true,"lease":control.lease,"sequence":control.sequence}))
    }
    pub(in crate::development) fn open_drive(
        &self,
        id: &str,
        client: &str,
        lease: u64,
    ) -> Result<u64, String> {
        let entry = self.entry(id)?;
        let control = entry.control.lock().map_err(|_| "terminal_busy")?;
        if control.client != client || control.lease != lease {
            return Err("terminal_observer".into());
        }
        if entry.closed.load(Ordering::SeqCst) {
            return Err("terminal_ended".into());
        }
        drop(control);
        Ok(entry.drive_epoch.fetch_add(1, Ordering::AcqRel) + 1)
    }
    pub(in crate::development) fn write_drive(
        &self,
        id: &str,
        client: &str,
        lease: u64,
        epoch: u64,
        data: &[u8],
    ) -> Result<(), String> {
        if data.is_empty() {
            return Ok(());
        }
        if data.len() > 64 * 1024 {
            return Err("terminal_input_large".into());
        }
        let entry = self.entry(id)?;
        for _ in 0..8 {
            let queued = try_drive_send(&entry, client, lease, epoch, data)?;
            if queued {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Err("terminal_input_busy".into())
    }
    pub(in crate::development) fn drive_current(
        &self,
        id: &str,
        client: &str,
        lease: u64,
        epoch: u64,
    ) -> bool {
        let Ok(entry) = self.entry(id) else {
            return false;
        };
        let Ok(control) = entry.control.lock() else {
            return false;
        };
        control.client == client
            && control.lease == lease
            && entry.drive_epoch.load(Ordering::Acquire) == epoch
    }
}
fn try_drive_send(
    entry: &Entry,
    client: &str,
    lease: u64,
    epoch: u64,
    data: &[u8],
) -> Result<bool, String> {
    let mut control = entry.control.lock().map_err(|_| "terminal_busy")?;
    if control.client != client || control.lease != lease {
        return Err("terminal_observer".into());
    }
    if entry.drive_epoch.load(Ordering::Acquire) != epoch {
        return Err("terminal_drive_replaced".into());
    }
    if entry.closed.load(Ordering::SeqCst) {
        return Err("terminal_ended".into());
    }
    match entry.input.try_send(data.to_vec()) {
        Ok(()) => {
            control.sequence += 1;
            Ok(true)
        }
        Err(mpsc::TrySendError::Full(_)) => Ok(false),
        Err(mpsc::TrySendError::Disconnected(_)) => Err("terminal_ended".into()),
    }
}
fn input(entry: &Entry, value: &Value) -> Result<Value, String> {
    let mut control = entry.control.lock().map_err(|_| "terminal_busy")?;
    authorize(&control, value)?;
    let sequence = value["sequence"].as_u64().ok_or("invalid_sequence")?;
    if sequence < control.sequence {
        return Ok(json!({"sequence":control.sequence}));
    }
    if sequence != control.sequence {
        return Err("terminal_sequence".into());
    }
    let data = text(value, "data")?.as_bytes();
    if data.len() > 64 * 1024 {
        return Err("terminal_input_large".into());
    }
    if entry.closed.load(Ordering::SeqCst) {
        return Err("terminal_ended".into());
    }
    entry
        .input
        .try_send(data.to_vec())
        .map_err(|_| "terminal_input_busy")?;
    control.sequence += 1;
    Ok(json!({"sequence":control.sequence}))
}
fn authorize(control: &Control, value: &Value) -> Result<(), String> {
    if value["clientId"] != control.client || value["lease"].as_u64() != Some(control.lease) {
        return Err("terminal_observer".into());
    }
    Ok(())
}
fn resize(entry: &Entry, value: &Value) -> Result<Value, String> {
    let control = entry.control.lock().map_err(|_| "terminal_busy")?;
    authorize(&control, value)?;
    let rows = value["rows"]
        .as_u64()
        .filter(|r| *r > 0 && *r <= 500)
        .ok_or("invalid_size")? as u16;
    let cols = value["cols"]
        .as_u64()
        .filter(|r| *r > 0 && *r <= 1000)
        .ok_or("invalid_size")? as u16;
    entry
        .platform
        .lock()
        .map_err(|_| "terminal_busy")?
        .resize(rows, cols)?;
    let mut output = entry.output.lock().map_err(|_| "terminal_busy")?;
    output.screen.screen_mut().set_size(rows, cols);
    output.queries.apply_theme(value);
    Ok(json!({}))
}
pub(super) fn start_entry(
    metadata: Metadata,
    client: String,
    session: platform::Session,
    size: (u16, u16),
    lifetime: Arc<super::super::lifecycle::Lifecycle>,
) -> Result<Arc<Entry>, String> {
    let platform::Session {
        reader,
        writer,
        control,
    } = session;
    let (input, queue) = mpsc::sync_channel::<Vec<u8>>(64);
    let entry = Arc::new(Entry {
        metadata: Mutex::new(metadata),
        output: Mutex::new(Output {
            bytes: VecDeque::new(),
            offset: 0,
            end: 0,
            screen: vt100::Parser::new(size.0, size.1, 0),
            queries: super::queries::QueryScanner::default(),
        }),
        output_signal: std::sync::Condvar::new(),
        control: Mutex::new(Control {
            client,
            lease: 1,
            sequence: 0,
        }),
        input,
        platform: Mutex::new(control),
        closed: AtomicBool::new(false),
        output_done: AtomicBool::new(false),
        drive_epoch: AtomicU64::new(0),
        workers: Mutex::new(Vec::new()),
        lifetime,
    });
    if let Err(error) = super::workers::start_workers(&entry, reader, writer, queue) {
        let _ = entry.close();
        return Err(error);
    }
    Ok(entry)
}
