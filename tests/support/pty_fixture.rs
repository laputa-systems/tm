#![cfg(unix)]

//! Small deterministic child used by `tests/attached_client_pty.rs`.
//!
//! The fixture speaks a line-oriented protocol over its PTY. Its output is
//! deliberately terminal-shaped, so the integration test can parse the
//! complete outer client stream with `vt100` instead of matching a byte
//! transcript.

use std::io::{self, Write};
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicBool, Ordering};

static RESIZED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_sigwinch(_: libc::c_int) {
    RESIZED.store(true, Ordering::Release);
}

fn main() -> io::Result<()> {
    install_sigwinch_handler()?;

    // Clear the pane and put the marker at a stable cursor position. This is
    // the barrier that tells the outer test that the complete daemon/PTY/
    // attach/render path is live.
    emit(b"\x1b[2J\x1b[HVT_FIXTURE_READY\r\n")?;

    let mut input = Vec::new();
    loop {
        input.clear();
        if !read_line_with_resize(&mut input)? {
            return Ok(());
        }
        while input
            .last()
            .is_some_and(|byte| matches!(byte, b'\n' | b'\r'))
        {
            input.pop();
        }
        match input.as_slice() {
            b"input" => emit(b"INPUT_ACK\r\n")?,
            b"stream-query" => stream_query()?,
            b"stream-flood" => {
                let mut line = [b'x'; 80];
                line[78..].copy_from_slice(b"\r\n");
                let block = line.repeat(256);
                for _ in 0..128 {
                    emit(&block)?;
                }
                emit(b"STREAM_FLOOD_DONE\r\n")?;
            }
            b"begin-resize" => {
                RESIZED.store(false, Ordering::Release);
                emit(b"RESIZE_WAIT\r\n")?;
                // The daemon's resize operation delivers SIGWINCH to the
                // pane's process group. Polling stdin keeps this loop bounded
                // and signal-aware without a readiness sleep.
                while !RESIZED.load(Ordering::Acquire) {
                    wait_for_input(50)?;
                }
                emit(b"RESIZE_SIGNAL\r\n")?;
            }
            b"measure" => {
                let (rows, cols) = winsize(0)?;
                let message = format!("RESIZE_ACK:{rows}x{cols}\r\n");
                emit(message.as_bytes())?;
            }
            b"color" => emit(b"\x1b[1;31;42mCOLOR_FIXTURE\x1b[0m\r\n")?,
            b"scroll" => {
                for index in 0..24 {
                    let line = format!("SCROLL_{index:02}\r\n");
                    emit(line.as_bytes())?;
                }
            }
            b"app-paste" => {
                enable_raw_input()?;
                emit(b"\x1b[?2004hPASTE_READY\r\n")?;
                let bytes = read_until_paste_end()?;
                let message = format!("PASTE_ACK:{}\r\n", bytes.len());
                emit(message.as_bytes())?;
                emit(b"\x1b[?2004l")?;
            }
            b"app-mouse" => {
                enable_application_mouse()?;
                let event = read_sgr_mouse()?;
                expect_mouse_event(&event, b"\x1b[<64;5;2M")?;
                emit_mouse_ack(&event)?;
            }
            b"corpus" => {
                emit(concat!(
                    "\x1b[2J\x1b[H",
                    "\x1b[31mred\x1b[0m \x1b[1;32mbold\x1b[0m\r\n",
                    "wide 界 e\u{301}\tTAB\r\n",
                    "1234567890\rAB\r\n",
                    "\x1b[2;1H\x1b[Kclear-end\r\n",
                    "\x1b[3;1Hinsert\x1b[2@XX\r\n",
                    "\x1b[4;1Hdelete\x1b[2P\r\n",
                    "\x1b[1;1H\x1b[sSAVE\x1b[uRESTORE\r\n",
                    "\x1b[6;1HX\x1b[3b\r\n",
                    "CORPUS_DONE\r\n",
                )
                .as_bytes())?;
            }
            b"da1" => {
                enable_raw_input()?;
                emit(b"\x1b[c")?;
                let bytes = read_exact_bytes(7)?;
                emit(&format!("DA1_ACK:{}\r\n", hex(&bytes)).into_bytes())?;
            }
            b"da2" => {
                enable_raw_input()?;
                emit(b"\x1b[>c")?;
                let bytes = read_exact_bytes(10)?;
                emit(&format!("DA2_ACK:{}\r\n", hex(&bytes)).into_bytes())?;
            }
            b"decrqss" => {
                enable_raw_input()?;
                emit(b"\x1bP$qm\x1b\\")?;
                let bytes = read_exact_bytes(7)?;
                emit(&format!("DECRQSS_ACK:{}\r\n", hex(&bytes)).into_bytes())?;
            }
            b"extkeys" => {
                enable_raw_input()?;
                emit(b"\x1b[>4;2mEXTKEYS_READY\r\n")?;
                let bytes = read_until_nul()?;
                emit(&format!("EXTKEYS_ACK:{}\r\n", hex(&bytes)).into_bytes())?;
            }
            b"legacy-keys" => {
                enable_raw_input()?;
                emit(b"LEGACY_READY\r\n")?;
                let bytes = read_until_nul()?;
                emit(&format!("LEGACY_ACK:{}\r\n", hex(&bytes)).into_bytes())?;
            }
            b"focus" => {
                enable_raw_input()?;
                emit(b"\x1b[?1004hFOCUS_READY\r\n")?;
                let bytes = read_until_nul()?;
                emit(&format!("FOCUS_ACK:{}\r\n", hex(&bytes)).into_bytes())?;
            }
            b"app-cursor" => {
                enable_raw_input()?;
                emit(b"\x1b[?1h\x1b=APP_CURSOR_READY\r\n")?;
                let bytes = read_until_nul()?;
                emit(&format!("CURSOR_ACK:{}\r\n", hex(&bytes)).into_bytes())?;
            }
            b"app-drag" => {
                enable_application_mouse()?;
                let press = read_sgr_mouse()?;
                let motion = read_sgr_mouse()?;
                let release = read_sgr_mouse()?;
                expect_mouse_event(&press, b"\x1b[<0;3;2M")?;
                expect_mouse_event(&motion, b"\x1b[<32;8;2M")?;
                expect_mouse_event(&release, b"\x1b[<0;8;2m")?;
                let mut events = press;
                events.extend(motion);
                events.extend(release);
                emit_mouse_ack(&events)?;
            }
            b"quit" => {
                emit(b"FIXTURE_DONE\r\n")?;
                // Keep the PTY alive until the client sends its explicit
                // detach sequence. This makes FIXTURE_DONE an observable
                // output barrier rather than racing the daemon's EOF cleanup
                // against the outer VT parser.
            }
            _ => emit(b"FIXTURE_UNKNOWN\r\n")?,
        }
    }
}

fn emit(bytes: &[u8]) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(bytes)?;
    stdout.flush()
}

fn stream_query() -> io::Result<()> {
    enable_raw_input()?;
    emit(b"\x07\x1b]52;c;YQ==\x07\x1b[c")?;
    let mut replies = Vec::new();
    loop {
        let mut fd = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        let timeout = if replies.ends_with(b"c") { 200 } else { 2_000 };
        // SAFETY: fd refers to the fixture's PTY and fd is a live pollfd.
        let available = unsafe { libc::poll(&mut fd, 1, timeout) };
        if available < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(io::Error::last_os_error());
        }
        if available == 0 {
            break;
        }
        let mut buf = [0; 64];
        // SAFETY: buf has room for the number of bytes requested on fd 0.
        let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            return Err(io::Error::last_os_error());
        }
        replies.extend_from_slice(&buf[..n as usize]);
        if replies.len() > 64 {
            break;
        }
    }
    let count = replies.as_chunks::<7>().0.iter().filter(|&reply| reply == b"\x1b[?1;2c").count();
    emit(format!("STREAM_REPLY:{count}:{}\r\n", replies.len()).as_bytes())
}

/// Match the sequence used by terminal applications such as `e`: the
/// alternate screen plus button-motion and SGR mouse reporting. The attached
/// tm client must forward these reports to this PTY rather than treating them
/// as copy-mode input.
fn enable_application_mouse() -> io::Result<()> {
    enable_raw_input()?;
    emit(b"\x1b[?1049h\x1b[?1000h\x1b[?1002h\x1b[?1006hMOUSE_READY\r\n")
}

fn enable_raw_input() -> io::Result<()> {
    // `e` enters raw mode before it receives mouse reports. A terminal in
    // canonical mode waits for a newline and echoes the report, which would
    // test the PTY line discipline rather than tm's forwarding boundary.
    unsafe {
        let mut termios: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(0, &mut termios) == -1 {
            return Err(io::Error::last_os_error());
        }
        libc::cfmakeraw(&mut termios);
        if libc::tcsetattr(0, libc::TCSANOW, &termios) == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn read_exact_bytes(count: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(count);
    while bytes.len() < count {
        wait_for_input(50)?;
        let mut byte = [0_u8; 1];
        // SAFETY: fd 0 is the fixture's PTY slave inherited from the test.
        let read = unsafe { libc::read(0, byte.as_mut_ptr().cast(), 1) };
        if read == 1 {
            bytes.push(byte[0]);
            continue;
        }
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "reply ended before its expected length",
            ));
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted || error.kind() == io::ErrorKind::WouldBlock {
            continue;
        }
        if error.raw_os_error() == Some(libc::EIO) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "reply ended before its expected length",
            ));
        }
        return Err(error);
    }
    Ok(bytes)
}

fn read_until_nul() -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    loop {
        wait_for_input(50)?;
        let mut byte = [0_u8; 1];
        // SAFETY: fd 0 is the fixture's PTY slave inherited from the test.
        let read = unsafe { libc::read(0, byte.as_mut_ptr().cast(), 1) };
        if read == 1 {
            if byte[0] == 0 {
                return Ok(bytes);
            }
            bytes.push(byte[0]);
            continue;
        }
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "input ended before the terminator",
            ));
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted || error.kind() == io::ErrorKind::WouldBlock {
            continue;
        }
        if error.raw_os_error() == Some(libc::EIO) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "input ended before the terminator",
            ));
        }
        return Err(error);
    }
}

fn read_until_paste_end() -> io::Result<Vec<u8>> {
    const END: &[u8] = b"\x1b[201~";
    let mut bytes = Vec::new();
    loop {
        wait_for_input(50)?;
        let mut byte = [0_u8; 1];
        // SAFETY: fd 0 is the fixture's PTY slave inherited from the test.
        let read = unsafe { libc::read(0, byte.as_mut_ptr().cast(), 1) };
        if read == 1 {
            bytes.push(byte[0]);
            if bytes.ends_with(END) {
                return Ok(bytes);
            }
            continue;
        }
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "paste ended before the closing marker",
            ));
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted || error.kind() == io::ErrorKind::WouldBlock {
            continue;
        }
        if error.raw_os_error() == Some(libc::EIO) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "paste ended before the closing marker",
            ));
        }
        return Err(error);
    }
}

fn read_sgr_mouse() -> io::Result<Vec<u8>> {
    let mut event = Vec::new();
    loop {
        wait_for_input(50)?;
        let mut byte = [0_u8; 1];
        // SAFETY: fd 0 is the fixture's PTY slave inherited from the test.
        let read = unsafe { libc::read(0, byte.as_mut_ptr().cast(), 1) };
        if read == 1 {
            event.push(byte[0]);
            if event.len() > 3 && matches!(byte[0], b'M' | b'm') {
                return Ok(event);
            }
            continue;
        }
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "mouse report ended before its final byte",
            ));
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted || error.kind() == io::ErrorKind::WouldBlock {
            continue;
        }
        return Err(error);
    }
}

fn expect_mouse_event(actual: &[u8], expected: &[u8]) -> io::Result<()> {
    if actual == expected {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!("unexpected SGR mouse report: {actual:?}"),
    ))
}

fn emit_mouse_ack(event: &[u8]) -> io::Result<()> {
    let message = format!("MOUSE_ACK:{}\r\n", event.len());
    emit(message.as_bytes())
}

fn install_sigwinch_handler() -> io::Result<()> {
    // SAFETY: `sigaction` is initialized with a function pointer to the
    // process-local async-signal-safe handler and an empty signal mask.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_sigwinch as *const () as usize;
        libc::sigemptyset(&mut action.sa_mask);
        action.sa_flags = 0;
        if libc::sigaction(libc::SIGWINCH, &action, std::ptr::null_mut()) == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn read_line_with_resize(buffer: &mut Vec<u8>) -> io::Result<bool> {
    loop {
        wait_for_input(50)?;
        let mut byte = [0_u8; 1];
        // SAFETY: fd 0 is the fixture's PTY slave inherited from the test.
        let read = unsafe { libc::read(0, byte.as_mut_ptr().cast(), 1) };
        if read == 1 {
            buffer.push(byte[0]);
            if matches!(byte[0], b'\n' | b'\r') {
                return Ok(true);
            }
            continue;
        }
        if read == 0 {
            return Ok(false);
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted || error.kind() == io::ErrorKind::WouldBlock {
            continue;
        }
        // macOS reports a PTY peer disappearing as EIO rather than EOF.
        if error.raw_os_error() == Some(libc::EIO) {
            return Ok(false);
        }
        return Err(error);
    }
}

fn wait_for_input(timeout_ms: i32) -> io::Result<()> {
    let mut pollfd = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `pollfd` points to one valid descriptor owned by this process.
    let result = unsafe { libc::poll(&mut pollfd, 1, timeout_ms) };
    if result == -1 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted {
            return Ok(());
        }
        return Err(error);
    }
    Ok(())
}

fn winsize(fd: RawFd) -> io::Result<(u16, u16)> {
    let mut size = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: `size` is valid writable storage for TIOCGWINSZ.
    let result = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut size) };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok((size.ws_row, size.ws_col))
}
