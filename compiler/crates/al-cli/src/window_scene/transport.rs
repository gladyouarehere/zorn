use std::io;
use std::mem::{self, size_of};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

use super::{Bounds, EVIDENCE_MAX, Evidence, FRAME_DIM_MAX, FrameId, Presented};

const SCENE_OPEN: u32 = 7;
const SCENE_FRAME: u32 = 8;
const PRESENT_WORDS: usize = 13;
const PRESENT_BYTES: usize = PRESENT_WORDS * size_of::<u32>();

pub(super) fn open(
    path: &Path,
    [w, h]: [u32; 2],
    capture: bool,
) -> io::Result<(OwnedFd, Option<OwnedFd>)> {
    let path_bytes = path.as_os_str().as_bytes();
    let mut addr: libc::sockaddr_un = unsafe { mem::zeroed() };
    if !path.is_absolute() || path_bytes.contains(&0) || path_bytes.len() >= addr.sun_path.len() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    addr.sun_family = libc::AF_UNIX as _;
    for (dst, src) in addr.sun_path.iter_mut().zip(path_bytes) {
        *dst = *src as libc::c_char;
    }

    // The returned descriptors are transferred to OwnedFd exactly once.
    let app = unsafe {
        let fd = libc::socket(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        );
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let app = OwnedFd::from_raw_fd(fd);
        let len = mem::offset_of!(libc::sockaddr_un, sun_path) + path_bytes.len() + 1;
        if libc::connect(fd, ptr::from_ref(&addr).cast(), len as _) < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut peer: libc::ucred = mem::zeroed();
        let mut len = size_of::<libc::ucred>() as libc::socklen_t;
        if libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            ptr::from_mut(&mut peer).cast(),
            &mut len,
        ) < 0
        {
            return Err(io::Error::last_os_error());
        }
        if len as usize != size_of::<libc::ucred>() || peer.uid != libc::geteuid() {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        app
    };
    let header = [SCENE_OPEN, w, h];
    let mut vectors = [iov(header.as_slice().as_ptr(), size_of_val(&header))];
    if !capture {
        send(&app, &mut vectors, None)?;
        return Ok((app, None));
    }

    let (view, provider) = unsafe {
        let mut pair = [-1; 2];
        if libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
            0,
            pair.as_mut_ptr(),
        ) < 0
        {
            return Err(io::Error::last_os_error());
        }
        (OwnedFd::from_raw_fd(pair[0]), OwnedFd::from_raw_fd(pair[1]))
    };
    let timeout = libc::timeval {
        tv_sec: 1,
        tv_usec: 0,
    };
    for option in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
        // The socket owns a copy of the timeout after setsockopt returns.
        if unsafe {
            libc::setsockopt(
                view.as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                ptr::from_ref(&timeout).cast(),
                size_of_val(&timeout) as _,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    send(&app, &mut vectors, Some(&provider))?;
    Ok((app, Some(view)))
}

fn iov<T>(data: *const T, bytes: usize) -> libc::iovec {
    libc::iovec {
        iov_base: data.cast_mut().cast(),
        iov_len: bytes,
    }
}

fn send(fd: &OwnedFd, vectors: &mut [libc::iovec], pass: Option<&OwnedFd>) -> io::Result<()> {
    // Allocate an aligned ancillary buffer for at most one int.
    const CONTROL_BYTES: usize =
        unsafe { libc::CMSG_SPACE(size_of::<libc::c_int>() as u32) } as usize;
    let mut control = [0usize; CONTROL_BYTES.div_ceil(size_of::<usize>())];
    let mut message: libc::msghdr = unsafe { mem::zeroed() };
    message.msg_iov = vectors.as_mut_ptr();
    message.msg_iovlen = vectors.len();
    let bytes = vectors.iter().map(|vector| vector.iov_len).sum::<usize>();
    let n = unsafe {
        if let Some(pass) = pass {
            message.msg_control = control.as_mut_ptr().cast();
            message.msg_controllen = CONTROL_BYTES;
            let cmsg = libc::CMSG_FIRSTHDR(&message);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(size_of::<libc::c_int>() as u32) as _;
            libc::CMSG_DATA(cmsg)
                .cast::<libc::c_int>()
                .write_unaligned(pass.as_raw_fd());
        }
        libc::sendmsg(fd.as_raw_fd(), &message, libc::MSG_NOSIGNAL)
    };
    if n < 0 {
        Err(io::Error::last_os_error())
    } else if n as usize != bytes {
        Err(io::Error::from(io::ErrorKind::WriteZero))
    } else {
        Ok(())
    }
}

pub(super) fn present(
    fd: &OwnedFd,
    [w, h]: [u32; 2],
    pixels: &[u8],
    evidence: &[u8],
) -> io::Result<()> {
    let header = [SCENE_FRAME, w, h];
    send(
        fd,
        &mut [
            iov(header.as_ptr(), size_of_val(&header)),
            iov(pixels.as_ptr(), pixels.len()),
            iov(evidence.as_ptr(), evidence.len()),
        ],
        None,
    )
}

pub(super) fn next_event(fd: &OwnedFd) -> io::Result<Option<[u32; 3]>> {
    let mut words = [0u32; 3];
    let n = unsafe {
        libc::recv(
            fd.as_raw_fd(),
            words.as_mut_ptr().cast(),
            size_of_val(&words),
            libc::MSG_DONTWAIT | libc::MSG_TRUNC,
        )
    };
    if n < 0 {
        let err = io::Error::last_os_error();
        return if err.kind() == io::ErrorKind::WouldBlock {
            Ok(None)
        } else {
            Err(err)
        };
    }
    if n == 0 {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
    }
    if n as usize != size_of_val(&words) || !(1..=5).contains(&words[0]) {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Ok(Some(words))
}

pub(super) fn record(
    fd: &OwnedFd,
    window: &str,
    present: u64,
) -> io::Result<Option<(Presented, Option<Evidence>)>> {
    let request = [present as u32, (present >> 32) as u32];
    send(
        fd,
        &mut [iov(request.as_ptr(), size_of_val(&request))],
        None,
    )?;
    let mut bytes = [0u8; PRESENT_BYTES + EVIDENCE_MAX];
    // MSG_TRUNC lets us reject a response larger than the fixed protocol budget.
    let n = unsafe {
        libc::recv(
            fd.as_raw_fd(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            libc::MSG_TRUNC,
        )
    };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    if !(PRESENT_BYTES..=bytes.len()).contains(&(n as usize)) {
        return Err(invalid());
    }
    let mut header = [0; PRESENT_WORDS];
    for (word, octets) in header
        .iter_mut()
        .zip(bytes[..PRESENT_BYTES].chunks_exact(4))
    {
        *word = u32::from_ne_bytes(octets.try_into().expect("four bytes"));
    }
    if header == [0; PRESENT_WORDS] && n as usize == PRESENT_BYTES {
        return Ok(None);
    }
    let [lo, hi, fw, fh, ww, wh, ow, oh, x, y, w, h, count] = header;
    let observed = u64::from(hi) << 32 | u64::from(lo);
    let valid_source = [fw, fh]
        .into_iter()
        .all(|d| (1..=FRAME_DIM_MAX).contains(&d));
    let valid_sizes = [ww, wh, ow, oh].into_iter().all(|d| d <= i32::MAX as u32);
    if observed == 0
        || (present != 0 && present != observed)
        || !valid_source
        || !valid_sizes
        || w == 0
        || h == 0
        || w > ow
        || h > oh
        || x > ow - w
        || y > oh - h
        || count as usize != n as usize - PRESENT_BYTES
    {
        return Err(invalid());
    }
    let presented = Presented {
        frame: FrameId {
            window: window.to_owned(),
            present: observed,
        },
        framebuffer: [fw, fh],
        window_size: [ww, wh],
        output_size: [ow, oh],
        viewport: Bounds {
            x,
            y,
            width: w,
            height: h,
        },
    };
    let evidence = if count == 0 {
        None
    } else {
        Some(serde_json::from_slice(&bytes[PRESENT_BYTES..n as usize]).map_err(|_| invalid())?)
    };
    Ok(Some((presented, evidence)))
}
