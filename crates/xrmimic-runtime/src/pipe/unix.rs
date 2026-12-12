//! The server's channel on Linux: a Unix domain stream socket (mode 0600, in
//! XDG_RUNTIME_DIR), and the file descriptors that go along with frames.
//!
//! A frame's slot names the hub's shared images and its timeline semaphore
//! by descriptor numbers of the app's process. The app sends each descriptor
//! once (SCM_RIGHTS, on the Frame message that first names it: when a ring
//! is made) and only numbers after that; the server keeps what it received
//! while the slot names it, and puts its own numbers in the slot. Both sides
//! walk the slot in the same order (`Slot::each_fd`), keyed by (ring
//! generation, the app's number), so the descriptors need no names of their own.

use crate::gfx::Slot;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};

/// The most descriptors one message may carry (the kernel's SCM_MAX_FD).
const MAX_FDS: usize = 253;

/// One end of a connection: the socket, and descriptors received on it
/// that the caller has not taken yet.
pub struct Stream {
    sock: UnixStream,
    received: Vec<OwnedFd>,
}

impl Stream {
    pub fn new(sock: UnixStream) -> Stream {
        Stream { sock, received: Vec::new() }
    }

    /// The descriptors that came with what was read since the last call.
    pub fn take_fds(&mut self) -> Vec<OwnedFd> {
        std::mem::take(&mut self.received)
    }

    /// Write `bytes`, the descriptors `fds` with the first of them.
    pub fn send_fds(&mut self, bytes: &[u8], fds: &[RawFd]) -> std::io::Result<()> {
        if fds.is_empty() {
            self.sock.write_all(bytes)?;
            return Ok(());
        }
        if fds.len() > MAX_FDS {
            return Err(std::io::Error::other(format!("{} descriptors in one message", fds.len())));
        }
        let space = unsafe { libc::CMSG_SPACE(std::mem::size_of_val(fds) as u32) } as usize;
        let mut control = vec![0u8; space];
        let mut iov = libc::iovec { iov_base: bytes.as_ptr() as *mut _, iov_len: bytes.len() };
        let sent = unsafe {
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = control.as_mut_ptr() as *mut _;
            msg.msg_controllen = space as _;
            let c = libc::CMSG_FIRSTHDR(&msg);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(std::mem::size_of_val(fds) as u32) as _;
            std::ptr::copy_nonoverlapping(fds.as_ptr(), libc::CMSG_DATA(c) as *mut RawFd, fds.len());
            loop {
                let n = libc::sendmsg(self.sock.as_raw_fd(), &msg, libc::MSG_NOSIGNAL);
                if n >= 0 {
                    break n as usize;
                }
                let e = std::io::Error::last_os_error();
                if e.kind() != std::io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        };
        // The descriptors went with the first byte; the rest is plain.
        self.sock.write_all(&bytes[sent..])
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let space = unsafe { libc::CMSG_SPACE((MAX_FDS * std::mem::size_of::<RawFd>()) as u32) } as usize;
        let mut control = vec![0u8; space];
        let mut iov = libc::iovec { iov_base: buf.as_mut_ptr() as *mut _, iov_len: buf.len() };
        unsafe {
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = control.as_mut_ptr() as *mut _;
            msg.msg_controllen = space as _;
            let n = libc::recvmsg(self.sock.as_raw_fd(), &mut msg, libc::MSG_CMSG_CLOEXEC);
            if n < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut c = libc::CMSG_FIRSTHDR(&msg);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let data = libc::CMSG_DATA(c) as *const RawFd;
                    let count = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / std::mem::size_of::<RawFd>();
                    for i in 0..count {
                        self.received.push(OwnedFd::from_raw_fd(std::ptr::read_unaligned(data.add(i))));
                    }
                }
                c = libc::CMSG_NXTHDR(&msg, c);
            }
            if msg.msg_flags & libc::MSG_CTRUNC != 0 {
                return Err(std::io::Error::other("descriptors cut off"));
            }
            Ok(n as usize)
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.sock.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Send a message with descriptors (none: as `crate::pipe::send`).
pub fn send_fds<T: serde::Serialize>(s: &mut Stream, msg: &T, fds: &[RawFd]) -> std::io::Result<()> {
    s.send_fds(&super::frame(msg)?, fds)
}

/// Connect to the server's socket (waits up to `timeout` while it starts).
pub fn connect(timeout: Duration) -> std::io::Result<Stream> {
    let path = super::pipe_path();
    let deadline = Instant::now() + timeout;
    loop {
        match UnixStream::connect(&path) {
            Ok(s) => return Ok(Stream::new(s)),
            Err(e)
                if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused)
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e),
        }
    }
}

/// The server's socket.
pub struct Listener {
    listener: UnixListener,
    path: String,
}

impl Listener {
    /// Listen on `path` (only this user may connect). A socket file left by
    /// a server that is gone is replaced; one that answers is not.
    pub fn bind(path: &str) -> std::io::Result<Listener> {
        let listener = match UnixListener::bind(path) {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                if UnixStream::connect(path).is_ok() {
                    return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "another xrmimic-server is listening there"));
                }
                std::fs::remove_file(path)?;
                UnixListener::bind(path)?
            }
            Err(e) => return Err(e),
        };
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Listener { listener, path: path.to_string() })
    }

    /// The next client, and its process id.
    pub fn accept(&self) -> std::io::Result<(Stream, u32)> {
        let (sock, _) = self.listener.accept()?;
        let pid = peer_pid(&sock).unwrap_or(0);
        Ok((Stream::new(sock), pid))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The process at the other end (SO_PEERCRED).
fn peer_pid(sock: &UnixStream) -> std::io::Result<u32> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let r = unsafe {
        libc::getsockopt(sock.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, &mut cred as *mut _ as *mut _, &mut len)
    };
    if r != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(cred.pid as u32)
}

/// The app's side: which of its descriptors the server holds.
#[derive(Default)]
pub struct FdSender {
    sent: HashSet<(u64, RawFd)>,
}

impl FdSender {
    /// The descriptors of `slot` to send with it (the ones not sent before),
    /// and what the server will hold once it has them.
    pub fn outgoing(&self, slot: &Slot) -> (Vec<RawFd>, HashSet<(u64, RawFd)>) {
        let mut slot = slot.clone();
        let (mut fds, mut now) = (Vec::new(), HashSet::new());
        slot.each_fd(|generation, fd| {
            if now.insert((generation, *fd)) && !self.sent.contains(&(generation, *fd)) {
                fds.push(*fd);
            }
        });
        (fds, now)
    }

    /// The server took the frame (`now`: from `outgoing`), or did not (None:
    /// it is sent everything again next time).
    pub fn done(&mut self, now: Option<HashSet<(u64, RawFd)>>) {
        self.sent = now.unwrap_or_default();
    }
}

/// The server's side, per session: the descriptors received, by (ring
/// generation, the app's number). Ones the slot no longer names are kept
/// `linger` more frames (the window may be opening them) and then closed.
pub struct FdStore {
    held: HashMap<(u64, RawFd), OwnedFd>,
    retired: Vec<(u64, OwnedFd)>,
    frames: u64,
    linger: u64,
}

impl FdStore {
    pub fn new(linger: u64) -> FdStore {
        FdStore { held: HashMap::new(), retired: Vec::new(), frames: 0, linger }
    }

    /// Put this process's descriptors in a frame's slot: the ones held, and
    /// `received` (what came with the frame) for the rest. An error if they
    /// do not add up; everything held is then let go, and the app sends it
    /// all again.
    pub fn take(&mut self, slot: &mut Slot, received: Vec<OwnedFd>) -> Result<(), String> {
        self.frames += 1;
        let mut received = received.into_iter();
        let mut now: HashMap<(u64, RawFd), OwnedFd> = HashMap::new();
        let mut missing = 0;
        slot.each_fd(|generation, fd| {
            let key = (generation, *fd);
            if !now.contains_key(&key) {
                match self.held.remove(&key).or_else(|| received.next()) {
                    Some(ours) => {
                        now.insert(key, ours);
                    }
                    None => missing += 1,
                }
            }
            *fd = now.get(&key).map_or(-1, |o| o.as_raw_fd());
        });
        let extra = received.count();
        let frames = self.frames;
        self.retired.extend(self.held.drain().map(|(_, fd)| (frames, fd)));
        self.held = now;
        let linger = self.linger;
        self.retired.retain(|(at, _)| frames - at <= linger);
        if missing > 0 || extra > 0 {
            self.retired.extend(self.held.drain().map(|(_, fd)| (frames, fd)));
            return Err(format!("frame descriptors: {missing} missing, {extra} extra"));
        }
        Ok(())
    }

    /// Descriptors open here (held and lingering).
    #[allow(dead_code)]
    pub fn open(&self) -> usize {
        self.held.len() + self.retired.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipe::{recv, Request};
    use crate::vk::{DepthSlot, Handle};

    /// The file's inode: the same file through a descriptor of another number.
    fn inode(fd: RawFd) -> u64 {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::fstat(fd, &mut st) }, 0, "fstat {fd}");
        st.st_ino as u64
    }

    fn file(dir: &std::path::Path, name: &str) -> OwnedFd {
        std::fs::File::create(dir.join(name)).unwrap().into()
    }

    fn handle(fd: &OwnedFd) -> Handle {
        Handle { fd: fd.as_raw_fd(), width: 4, height: 2, format: 37, size: 32, memory_type: 0 }
    }

    #[test]
    fn descriptors_go_once_per_ring_and_are_closed_after() {
        let dir = std::env::temp_dir().join(format!("xrmimic-fds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = UnixStream::pair().unwrap();
        let (mut app, mut server) = (Stream::new(a), Stream::new(b));
        // A ring of three images and a semaphore, then a depth ring.
        let ring: Vec<OwnedFd> = (0..3).map(|i| file(&dir, &format!("eye{i}"))).collect();
        let fence = file(&dir, "fence");
        let depth: Vec<OwnedFd> = (0..3).map(|i| file(&dir, &format!("depth{i}"))).collect();
        let mut slot = Slot { handles: ring.iter().map(handle).collect(), fence: fence.as_raw_fd(), generation: 1, ..Default::default() };
        slot.depth.push(DepthSlot {
            eye: 0,
            handles: depth.iter().map(handle).collect(),
            generation: 2,
            srv_format: 100,
            rect: [0, 0, 4, 2],
            info: crate::shared::DepthInfo { min: 0.0, max: 1.0, near: 0.1, far: 100.0 },
        });
        let mut sender = FdSender::default();
        let mut store = FdStore::new(2);
        let mut round = |slot: &Slot, sender: &mut FdSender, store: &mut FdStore| -> (usize, Slot) {
            let (fds, now) = sender.outgoing(slot);
            let req = Request::Frame { session: 1, slot: slot.clone(), frame: 1, shown: 1 };
            send_fds(&mut app, &req, &fds).unwrap();
            let Request::Frame { slot: mut got, .. } = recv(&mut server).unwrap() else { panic!("not a frame") };
            let received = server.take_fds();
            let n = received.len();
            store.take(&mut got, received).unwrap();
            sender.done(Some(now));
            (n, got)
        };
        // The first frame carries them all: 3 + the semaphore + 3.
        let (n, got) = round(&slot, &mut sender, &mut store);
        assert_eq!(n, 7);
        for (mine, theirs) in slot.handles.iter().zip(&got.handles) {
            assert_ne!(mine.fd, theirs.fd, "the server's own descriptor");
            assert_eq!(inode(mine.fd), inode(theirs.fd), "the same image");
        }
        assert_eq!(inode(got.fence), inode(slot.fence));
        assert_eq!(inode(got.depth[0].handles[2].fd), inode(slot.depth[0].handles[2].fd));
        assert_eq!(store.open(), 7);
        // The next frames: no descriptors, the same ones in the slot.
        for _ in 0..3 {
            let (n, again) = round(&slot, &mut sender, &mut store);
            assert_eq!(n, 0);
            assert_eq!(again.handles, got.handles);
            assert_eq!(again.fence, got.fence);
        }
        // A new eyes ring (generation 3): its images and the semaphore go
        // again; the depth ring stays. The old ones linger, then close.
        let ring2: Vec<OwnedFd> = (0..3).map(|i| file(&dir, &format!("eye{i}b"))).collect();
        slot.handles = ring2.iter().map(handle).collect();
        slot.generation = 3;
        let (n, got3) = round(&slot, &mut sender, &mut store);
        assert_eq!(n, 4);
        assert_eq!(inode(got3.handles[0].fd), inode(ring2[0].as_raw_fd()));
        assert_eq!(store.open(), 7 + 4);
        for _ in 0..3 {
            round(&slot, &mut sender, &mut store);
        }
        assert_eq!(store.open(), 7, "the old ring's descriptors closed");
        // Out of step (the server lost them): an error, and all is sent again.
        let (fds, now) = sender.outgoing(&slot);
        assert!(fds.is_empty());
        let mut lost = FdStore::new(0);
        let mut copy = slot.clone();
        assert!(lost.take(&mut copy, Vec::new()).is_err());
        sender.done(None);
        drop(now);
        let (fds, _) = sender.outgoing(&slot);
        assert_eq!(fds.len(), 7);
        drop(store);
        drop((ring, ring2, fence, depth));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_socket_is_replaced_and_a_live_one_is_not() {
        let path = std::env::temp_dir().join(format!("xrmimic-test-{}.sock", std::process::id()));
        let path = path.to_str().unwrap().to_string();
        let _ = std::fs::remove_file(&path);
        // Left behind by a server that is gone.
        drop(UnixListener::bind(&path).unwrap());
        let first = Listener::bind(&path).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(Listener::bind(&path).is_err(), "a live server keeps its socket");
        let client = std::thread::spawn({
            let path = path.clone();
            move || UnixStream::connect(path).unwrap()
        });
        let (_, pid) = first.accept().unwrap();
        assert_eq!(pid, std::process::id(), "the peer's pid");
        drop(client.join());
        drop(first);
        assert!(!std::path::Path::new(&path).exists(), "removed when the server goes");
    }
}
