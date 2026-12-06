#![cfg(unix)]
#![allow(dead_code)]

use std::cell::Cell;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};
#[path = "tui_screen.rs"]
pub mod screen;

pub const BOOT_WAIT: Duration = Duration::from_secs(30);
pub const RENDER_WAIT: Duration = Duration::from_secs(8);
pub const EXIT_WAIT: Duration = Duration::from_secs(5);
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

pub struct Fixture {
    root: PathBuf,
    pub home: PathBuf,
    pub project: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        let root = std::env::temp_dir().join(format!("clat-tui-pty-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).expect("isolated fixture");
        let fixture = Self {
            home: root.join("home"),
            project: root.join("project"),
            root,
        };
        fs::create_dir(&fixture.home).expect("home");
        fs::create_dir(&fixture.project).expect("project");
        let config = if cfg!(target_os = "macos") {
            fixture.home.join("Library/Application Support")
        } else {
            fixture.home.join(".config")
        };
        let preferences = config.join("com.artec.clat.desktop");
        fs::create_dir_all(&preferences).expect("preferences");
        fs::write(
            preferences.join("preferences.json"),
            r#"{"autoCheck":false}"#,
        )
        .expect("disable background network release discovery");
        fixture
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub struct PtySession {
    master: File,
    child: Child,
    output: Arc<Mutex<Vec<u8>>>,
    stop_reader: Arc<AtomicBool>,
    reader: Option<thread::JoinHandle<()>>,
    dimensions: Cell<(u16, u16)>,
}

impl PtySession {
    pub fn resize(&self, cols: u16, rows: u16) {
        let size = window_size(cols, rows);
        let result =
            unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &raw const size) };
        assert_eq!(result, 0, "TIOCSWINSZ: {}", io::Error::last_os_error());
        self.dimensions.set((cols, rows));
    }

    pub fn send_bytes(&self, bytes: &[u8]) {
        (&self.master).write_all(bytes).expect("write PTY input");
    }

    pub fn output_bytes(&self) -> Vec<u8> {
        self.output.lock().expect("PTY output").clone()
    }

    pub fn wait_for_screen(
        &self,
        timeout: Duration,
        stage: &str,
        predicate: impl Fn(&screen::Screen) -> bool,
    ) {
        let (cols, rows) = self.dimensions.get();
        self.wait_for_output(
            |bytes| predicate(&screen::Screen::read(bytes, cols, rows)).then_some(()),
            timeout,
            stage,
        );
    }

    pub fn wait_for_output<T>(
        &self,
        mut predicate: impl FnMut(&[u8]) -> Option<T>,
        timeout: Duration,
        stage: &str,
    ) -> T {
        let deadline = Instant::now() + timeout;
        loop {
            let buffer = self.output_bytes();
            if let Some(result) = predicate(&buffer) {
                return result;
            }
            assert!(
                Instant::now() < deadline,
                "timed out at {stage:?}; PTY tail: {:?}",
                String::from_utf8_lossy(&buffer[buffer.len().saturating_sub(3500)..]),
            );
            thread::sleep(Duration::from_millis(25));
        }
    }

    pub fn wait_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait().expect("wait for clat") {
                Some(status) => return Some(status),
                None if Instant::now() >= deadline => return None,
                None => thread::sleep(Duration::from_millis(10)),
            }
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            let pid = self.child.id() as libc::pid_t;
            // The child is the session and process group leader established in pre_exec.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
            let _ = self.child.kill();
            let _ = self.wait_exit(EXIT_WAIT);
        }
        self.stop_reader.store(true, Ordering::Relaxed);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

pub fn spawn_clat_on_pty_sized(home: &Path, project: &Path, cols: u16, rows: u16) -> PtySession {
    spawn_clat_with_pty_input(home, project, cols, rows).0
}

pub fn spawn_clat_with_pty_input(
    home: &Path,
    project: &Path,
    cols: u16,
    rows: u16,
) -> (PtySession, File) {
    spawn_pty(
        Command::new(env!("CARGO_BIN_EXE_clat")).arg("standalone"),
        home,
        project,
        cols,
        rows,
        None,
    )
}

pub type OutputChunk = (Instant, Vec<u8>);

pub fn spawn_pty(
    command: &mut Command,
    home: &Path,
    project: &Path,
    cols: u16,
    rows: u16,
    observe: Option<mpsc::Sender<OutputChunk>>,
) -> (PtySession, File) {
    let lock = SPAWN_LOCK.lock().expect("PTY spawn lock");
    let (master, slave) = open_pty(cols, rows);
    command
        .current_dir(project)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("CI", "1")
        .env("CLAT_LANG", "en")
        .env("TERM", "xterm-256color")
        .stdin(Stdio::from(slave.try_clone().expect("PTY stdin")))
        .stdout(Stdio::from(slave.try_clone().expect("PTY stdout")))
        .stderr(Stdio::from(slave.try_clone().expect("PTY stderr")));
    // A controlling terminal delivers real SIGWINCH on TIOCSWINSZ. OpenPTY
    // alone only gives the child three terminal file descriptors.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn().expect("spawn clat standalone");
    // Close the command's copies even when the caller reuses the Command.
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    drop(lock);
    let mut session = PtySession {
        master,
        child,
        output: Arc::default(),
        stop_reader: Arc::default(),
        reader: None,
        dimensions: Cell::new((cols, rows)),
    };
    let mut reader = session.master.try_clone().expect("PTY reader descriptor");
    let output = Arc::clone(&session.output);
    let stop = Arc::clone(&session.stop_reader);
    session.reader = Some(
        thread::Builder::new()
            .name("clat-pty-reader".into())
            .spawn(move || read_pty(&mut reader, &output, &stop, observe))
            .expect("PTY reader"),
    );
    (session, slave)
}

fn window_size(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

fn open_pty(cols: u16, rows: u16) -> (File, File) {
    let (mut master, mut slave) = (-1, -1);
    let mut size = window_size(cols, rows);
    let result = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut size,
        )
    };
    assert_eq!(result, 0, "openpty: {}", io::Error::last_os_error());
    let files = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
    for fd in [master, slave] {
        let result = unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        assert_eq!(result, 0, "mark PTY descriptors close-on-exec");
    }
    files
}

fn read_pty(
    reader: &mut File,
    output: &Mutex<Vec<u8>>,
    stop: &AtomicBool,
    observe: Option<mpsc::Sender<OutputChunk>>,
) {
    let mut poll = libc::pollfd {
        fd: reader.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let mut buffer = [0; 8192];
    while !stop.load(Ordering::Relaxed) {
        let ready = unsafe { libc::poll(&mut poll, 1, 50) };
        if ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
        if ready <= 0 {
            continue;
        }
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                if let Some(sender) = &observe {
                    let _ = sender.send((Instant::now(), buffer[..n].to_vec()));
                } else {
                    output
                        .lock()
                        .expect("PTY output")
                        .extend_from_slice(&buffer[..n]);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

pub fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

pub fn trust(session: &PtySession) {
    session.wait_for_screen(BOOT_WAIT, "trust prompt", |screen| {
        screen.find("Trust this project?").is_some()
    });
    session.send_bytes(b"y");
    session.wait_for_screen(BOOT_WAIT, "composer ready", |screen| {
        screen.find("Project Write").is_some()
    });
}
