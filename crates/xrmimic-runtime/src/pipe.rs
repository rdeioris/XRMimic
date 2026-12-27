//! The channel between the runtime in an app and `xrmimic-server` on the same
//! machine, and the messages it carries: a named pipe on Windows, a Unix
//! domain socket on Linux (crate::pipe::unix).
//!
//! Windows: a pipe is the one channel that leaves Chrome's sandbox (its XR
//! process runs in an AppContainer, which cannot reach localhost over TCP):
//! the server's pipe admits its user's app containers and low-integrity
//! processes. The server also takes the app's shared texture and fence handles
//! out of the app's process (`DuplicateHandle`), so frames are never copied.
//! Linux: the file descriptors of the shared images and semaphore go along
//! with the frames that first name them (SCM_RIGHTS).
//!
//! Messages are bincode, each preceded by its length (u32, little-endian).

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{Read, Write};
use xrmimic_core::device::DeviceProfile;
use xrmimic_core::haptics::Vibration;
use xrmimic_core::sim::SimState;

/// The server's name: `XRMIMIC_SERVER_PIPE`, or `xrmimic`.
fn server_name() -> String {
    std::env::var("XRMIMIC_SERVER_PIPE").ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "xrmimic".into())
}

/// The server's pipe: `\\.\pipe\<name>`.
#[cfg(windows)]
pub fn pipe_path() -> String {
    format!(r"\\.\pipe\{}", server_name())
}

/// The server's socket: `$XDG_RUNTIME_DIR/xrmimic-<name>.sock`, else
/// `/tmp/xrmimic-<uid>-<name>.sock`.
#[cfg(unix)]
pub fn pipe_path() -> String {
    let name = server_name();
    match std::env::var("XDG_RUNTIME_DIR") {
        Ok(dir) if !dir.is_empty() => format!("{}/xrmimic-{name}.sock", dir.trim_end_matches('/')),
        _ => format!("/tmp/xrmimic-{}-{name}.sock", unsafe { libc::getuid() }),
    }
}

/// One end of a connection to the server.
#[cfg(windows)]
pub type Stream = std::fs::File;
#[cfg(unix)]
pub use unix::{connect, Stream};

#[cfg(unix)]
pub mod unix;

/// Bumped when a message changes shape.
pub const PROTOCOL: u32 = 7;

/// What a connection is for: requests and their replies, the server's pushes,
/// or a session's waits for a frame (requests too, but held ones hold up no other).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Requests,
    Pushes,
    Gate,
}

/// The first message on each connection.
#[derive(Serialize, Deserialize, Debug)]
pub struct Hello {
    pub protocol: u32,
    pub pid: u32,
    pub role: Role,
    /// Ties a process's connections together.
    pub client: u64,
}

/// A session's simulated user and headset state, as the server last saw it.
/// `seq` orders snapshots from the push thread and the replies.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct UserState {
    pub seq: u64,
    pub user: SimState,
    pub hands: bool,
    pub close_requested: bool,
    pub depth_flip: bool,
    /// The frame-stepped clock is on (a script turns it on and off).
    pub stepped: bool,
}

/// Requests from the runtime in an app to the server.
#[derive(Serialize, Deserialize, Debug)]
pub enum Request {
    /// The device the server simulates.
    Device,
    /// A new session: its headset starts on the server.
    StartSession {
        app_name: String,
        hands: bool,
        depth_flip: bool,
        depth_flip_auto: bool,
        /// The app's graphics adapter (LUID low, high), for the window.
        luid: (u32, i32),
        /// Linux: the app's GPU (its Vulkan device UUID), for the window.
        #[cfg(unix)]
        uuid: [u8; 16],
        /// The app's XRMIMIC_TEST_* variables: the window's test hooks.
        test_env: Vec<(String, String)>,
    },
    /// Waits while the server holds frames back (on the session's Gate connection).
    PassGate { session: u64 },
    /// The next frame's start, once it is let through.
    WaitFrame { session: u64, last_wake: i64, now: i64, on_grid: bool },
    /// A frame was copied into the shared textures (handle values in the
    /// app's process; Linux: the descriptors not sent before come with it).
    Frame { session: u64, slot: crate::gfx::Slot, frame: u64, shown: u64 },
    /// The session's state (for the control API).
    State { session: u64, state: String, running: bool },
    Profile { session: u64, profile: String, bound: Vec<(String, String)> },
    /// XR_EXT_dpad_binding: the dpads the app reads (hand, on a trackpad,
    /// active directions), sent when they change.
    Dpad { session: u64, dpads: Vec<(usize, bool, [bool; 5])> },
    Haptic { session: u64, hand: usize, vibration: Option<Vibration> },
    RequestClose { session: u64 },
    EndSession { session: u64 },
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Reply {
    Device { device: DeviceProfile },
    Started { session: u64, period_ns: i64 },
    /// When the frame starts, and the user as of then (on the frame-stepped
    /// clock the pushes alone could be a frame behind).
    Wake { wake: i64, user: UserState },
    Haptic { stopped: bool },
    Ok,
    Error { message: String },
}

/// The server's pushes to an app's runtime.
#[derive(Serialize, Deserialize, Debug)]
pub enum Push {
    /// A session's user and the headset's state, many times a second.
    User { session: u64, user: UserState },
    /// The device changed (the Device tab, the control API).
    Device { device: DeviceProfile },
}

/// A message as it goes on the wire: its length, then it.
pub fn frame<T: Serialize>(msg: &T) -> std::io::Result<Vec<u8>> {
    let body = bincode::serialize(msg).map_err(std::io::Error::other)?;
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

pub fn send<T: Serialize>(w: &mut impl Write, msg: &T) -> std::io::Result<()> {
    w.write_all(&frame(msg)?)?;
    w.flush()
}

pub fn recv<T: DeserializeOwned>(r: &mut impl Read) -> std::io::Result<T> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    if n > 64 << 20 {
        return Err(std::io::Error::other(format!("message of {n} bytes")));
    }
    let mut body = vec![0u8; n];
    r.read_exact(&mut body)?;
    bincode::deserialize(&body).map_err(std::io::Error::other)
}

/// Connect to the server's pipe (waits up to `timeout` for a free instance).
#[cfg(windows)]
pub fn connect(timeout: std::time::Duration) -> std::io::Result<std::fs::File> {
    let path = pipe_path();
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(&path) {
            Ok(f) => return Ok(f),
            // ERROR_PIPE_BUSY: every instance is taken; ERROR_FILE_NOT_FOUND:
            // the server is still starting. Try again shortly.
            Err(e) if matches!(e.raw_os_error(), Some(231 | 2)) && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(windows)]
pub mod server {
    //! The server's end: pipe instances that admit sandboxed apps, and
    //! handles taken out of a client's process.

    use std::cell::Cell;
    use std::os::windows::io::FromRawHandle;
    use windows::core::{HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_DUP_HANDLE};

    /// The server's pipe: each client gets an instance of its own.
    pub struct Listener {
        path: String,
        /// The first instance, made by `bind`: it holds the pipe's name.
        first: Cell<Option<HANDLE>>,
    }

    impl Listener {
        /// Take the pipe's name; an error when another server has it.
        pub fn bind(path: &str) -> std::io::Result<Listener> {
            let first = instance(path, FILE_FLAG_FIRST_PIPE_INSTANCE).map_err(|e| match e.raw_os_error() {
                // ERROR_ACCESS_DENIED: the name is taken, until every handle to it is closed.
                Some(5) => std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    "another xrmimic-server is listening there, or an app still holds a connection to one that ended (close the app)",
                ),
                _ => e,
            })?;
            Ok(Listener { path: path.to_string(), first: Cell::new(Some(first)) })
        }

        /// The next client, and its process id.
        pub fn accept(&self) -> std::io::Result<(std::fs::File, u32)> {
            let h = match self.first.take() {
                Some(h) => h,
                None => instance(&self.path, FILE_FLAGS_AND_ATTRIBUTES(0))?,
            };
            unsafe {
                // ERROR_PIPE_CONNECTED (535): the client was quicker than us; fine.
                // ERROR_NO_DATA (232): it has left already, as its first read says.
                if let Err(e) = ConnectNamedPipe(h, None) {
                    if !matches!(e.code().0 as u32, 0x8007_0217 | 0x8007_00e8) {
                        let _ = CloseHandle(h);
                        return Err(std::io::Error::other(e));
                    }
                }
                let mut pid = 0u32;
                let _ = GetNamedPipeClientProcessId(h, &mut pid);
                Ok((std::fs::File::from_raw_handle(h.0), pid))
            }
        }
    }

    /// Who may connect: this user, their app containers too (Chrome's
    /// sandboxed XR process), and low integrity may write.
    fn sddl() -> windows::core::Result<String> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
            // A TOKEN_USER and the SID it points at (16 and 68 bytes at most), aligned.
            let mut buf = [0u64; 16];
            let got = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr() as _), std::mem::size_of_val(&buf) as u32, &mut 0);
            let _ = CloseHandle(token);
            got?;
            let mut raw = PWSTR::null();
            ConvertSidToStringSidW((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid, &mut raw)?;
            let user = raw.to_string().unwrap_or_default();
            let _ = LocalFree(Some(HLOCAL(raw.0 as _)));
            Ok(format!("D:(A;;GA;;;{user})(A;;GA;;;AC)(A;;GA;;;S-1-15-2-2)S:(ML;;NW;;;LW)"))
        }
    }

    /// A new instance of the pipe (`flags`: besides duplex).
    fn instance(path: &str, flags: FILE_FLAGS_AND_ATTRIBUTES) -> std::io::Result<HANDLE> {
        unsafe {
            let sddl = sddl().map_err(std::io::Error::other)?;
            let mut sd = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(sddl), SDDL_REVISION_1, &mut sd, None)
                .map_err(std::io::Error::other)?;
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: false.into(),
            };
            let name = HSTRING::from(path);
            let h = CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX | flags,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                1 << 16,
                1 << 16,
                0,
                Some(&sa),
            );
            // (Read before LocalFree can change it.)
            let made = if h.is_invalid() { Err(std::io::Error::last_os_error()) } else { Ok(h) };
            let _ = LocalFree(Some(HLOCAL(sd.0)));
            made
        }
    }

    /// A process to take handles from.
    pub struct ClientProcess(HANDLE);

    unsafe impl Send for ClientProcess {}
    unsafe impl Sync for ClientProcess {}

    impl ClientProcess {
        pub fn open(pid: u32) -> std::io::Result<ClientProcess> {
            unsafe { OpenProcess(PROCESS_DUP_HANDLE, false, pid).map(ClientProcess).map_err(std::io::Error::other) }
        }

        /// The client's handle value `h` as a handle of this process.
        pub fn take(&self, h: usize) -> std::io::Result<usize> {
            unsafe {
                let mut out = HANDLE::default();
                DuplicateHandle(self.0, HANDLE(h as _), GetCurrentProcess(), &mut out, 0, false, DUPLICATE_SAME_ACCESS)
                    .map_err(std::io::Error::other)?;
                Ok(out.0 as usize)
            }
        }
    }

    impl Drop for ClientProcess {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    pub fn close(h: usize) {
        unsafe {
            let _ = CloseHandle(HANDLE(h as _));
        }
    }
}
