// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// A thin binding to the system libzmq (libzmq5, the same library pyzmq
// loads), so the wire and the socket monitor behave as they do for such
// peers. The `zmq` crate's zmq-sys 0.12 builds a vendored libzmq
// instead, hence a direct binding.
// Only what the broker uses is bound.

#![allow(non_camel_case_types, dead_code)]

use std::ffi::{c_char, c_int, c_long, c_short, c_void, CStr, CString};

pub const REQ: c_int = 3;
pub const REP: c_int = 4;
pub const ROUTER: c_int = 6;
pub const PAIR: c_int = 0;

pub const SNDMORE: c_int = 2;
pub const DONTWAIT: c_int = 1;
pub const POLLIN: c_short = 1;

pub const LINGER: c_int = 17;
pub const RCVTIMEO: c_int = 27;
pub const SNDTIMEO: c_int = 28;
pub const RCVMORE: c_int = 13;
pub const ROUTER_MANDATORY: c_int = 33;
pub const SNDHWM: c_int = 23;
pub const RCVHWM: c_int = 24;
pub const IMMEDIATE: c_int = 39;

pub const EVENT_CONNECTED: u16 = 0x0001;
pub const EVENT_ACCEPTED: u16 = 0x0020;
pub const EVENT_CLOSED: u16 = 0x0080;
pub const EVENT_DISCONNECTED: u16 = 0x0200;
pub const EVENT_ALL: c_int = 0xFFFF;

pub const EAGAIN: c_int = 11;
pub const EINTR: c_int = 4;
const ZMQ_HAUSNUMERO: c_int = 156384712;
pub const EHOSTUNREACH: c_int = 113;
pub const EFSM: c_int = ZMQ_HAUSNUMERO + 51;
pub const ETERM: c_int = ZMQ_HAUSNUMERO + 53;

#[repr(C)]
pub struct zmq_msg_t {
    _d: [u8; 64],
}

#[repr(C)]
pub struct zmq_pollitem_t {
    pub socket: *mut c_void,
    pub fd: c_int,
    pub events: c_short,
    pub revents: c_short,
}

#[link(name = "zmq")]
extern "C" {
    fn zmq_ctx_new() -> *mut c_void;
    fn zmq_ctx_term(ctx: *mut c_void) -> c_int;
    fn zmq_ctx_shutdown(ctx: *mut c_void) -> c_int;
    fn zmq_socket(ctx: *mut c_void, kind: c_int) -> *mut c_void;
    fn zmq_close(s: *mut c_void) -> c_int;
    fn zmq_setsockopt(s: *mut c_void, opt: c_int, val: *const c_void, len: usize) -> c_int;
    fn zmq_getsockopt(s: *mut c_void, opt: c_int, val: *mut c_void, len: *mut usize) -> c_int;
    fn zmq_bind(s: *mut c_void, addr: *const c_char) -> c_int;
    fn zmq_connect(s: *mut c_void, addr: *const c_char) -> c_int;
    fn zmq_send(s: *mut c_void, buf: *const c_void, len: usize, flags: c_int) -> c_int;
    fn zmq_msg_init(m: *mut zmq_msg_t) -> c_int;
    fn zmq_msg_init_size(m: *mut zmq_msg_t, size: usize) -> c_int;
    fn zmq_msg_send(m: *mut zmq_msg_t, s: *mut c_void, flags: c_int) -> c_int;
    fn zmq_msg_recv(m: *mut zmq_msg_t, s: *mut c_void, flags: c_int) -> c_int;
    fn zmq_msg_data(m: *mut zmq_msg_t) -> *mut c_void;
    fn zmq_msg_size(m: *const zmq_msg_t) -> usize;
    fn zmq_msg_close(m: *mut zmq_msg_t) -> c_int;
    fn zmq_poll(items: *mut zmq_pollitem_t, n: c_int, timeout: c_long) -> c_int;
    fn zmq_socket_monitor(s: *mut c_void, addr: *const c_char, events: c_int) -> c_int;
    fn zmq_errno() -> c_int;
    fn zmq_strerror(e: c_int) -> *const c_char;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub c_int);

impl Error {
    pub fn last() -> Self {
        Error(unsafe { zmq_errno() })
    }
    pub fn is_again(self) -> bool {
        self.0 == EAGAIN
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let s = unsafe { CStr::from_ptr(zmq_strerror(self.0)) };
        write!(f, "{}", s.to_string_lossy())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn check(rc: c_int) -> Result<c_int> {
    if rc < 0 {
        Err(Error::last())
    } else {
        Ok(rc)
    }
}

/// One context per leg thread, so each has its own I/O thread. Terminated
/// on drop.
pub struct Context(*mut c_void);
unsafe impl Send for Context {}
unsafe impl Sync for Context {}

impl Context {
    pub fn new() -> Self {
        Context(unsafe { zmq_ctx_new() })
    }
    pub fn socket(&self, kind: c_int) -> Result<Socket> {
        let p = unsafe { zmq_socket(self.0, kind) };
        if p.is_null() {
            Err(Error::last())
        } else {
            Ok(Socket(p))
        }
    }
    pub fn shutdown(&self) {
        unsafe { zmq_ctx_shutdown(self.0) };
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        unsafe { zmq_ctx_term(self.0) };
    }
}

/// A socket. Not shared between threads (libzmq sockets are not
/// thread-safe); Send so a thread can own one it did not create.
pub struct Socket(*mut c_void);
unsafe impl Send for Socket {}

impl Socket {
    pub fn set_int(&self, opt: c_int, v: c_int) -> Result<()> {
        check(unsafe { zmq_setsockopt(self.0, opt, &v as *const c_int as *const c_void, 4) })?;
        Ok(())
    }
    pub fn get_int(&self, opt: c_int) -> Result<c_int> {
        let mut v: c_int = 0;
        let mut len = 4usize;
        check(unsafe { zmq_getsockopt(self.0, opt, &mut v as *mut c_int as *mut c_void, &mut len) })?;
        Ok(v)
    }
    pub fn bind(&self, addr: &str) -> Result<()> {
        let c = CString::new(addr).unwrap();
        check(unsafe { zmq_bind(self.0, c.as_ptr()) })?;
        Ok(())
    }
    pub fn connect(&self, addr: &str) -> Result<()> {
        let c = CString::new(addr).unwrap();
        check(unsafe { zmq_connect(self.0, c.as_ptr()) })?;
        Ok(())
    }
    pub fn send(&self, buf: &[u8], flags: c_int) -> Result<()> {
        check(unsafe { zmq_send(self.0, buf.as_ptr() as *const c_void, buf.len(), flags) })?;
        Ok(())
    }
    /// Send `msg` (zero copy). On success libzmq owns the content and `msg`
    /// is left empty; on failure `msg` still holds it.
    pub fn send_msg(&self, msg: &mut Message, flags: c_int) -> Result<()> {
        check(unsafe { zmq_msg_send(&mut msg.0, self.0, flags) })?;
        Ok(())
    }
    /// Receive one frame into `msg` (zero copy: libzmq's buffer).
    pub fn recv(&self, msg: &mut Message, flags: c_int) -> Result<usize> {
        let rc = check(unsafe { zmq_msg_recv(&mut msg.0, self.0, flags) })?;
        Ok(rc as usize)
    }
    pub fn more(&self) -> bool {
        self.get_int(RCVMORE).unwrap_or(0) != 0
    }
    /// Publish socket events on an inproc PAIR at `addr` (zmq_socket_monitor).
    pub fn monitor(&self, addr: &str, events: c_int) -> Result<()> {
        let c = CString::new(addr).unwrap();
        check(unsafe { zmq_socket_monitor(self.0, c.as_ptr(), events) })?;
        Ok(())
    }
    pub fn raw(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        unsafe { zmq_close(self.0) };
    }
}

pub struct Message(zmq_msg_t);

impl Message {
    pub fn new() -> Self {
        let mut m = Message(zmq_msg_t { _d: [0; 64] });
        unsafe { zmq_msg_init(&mut m.0) };
        m
    }
    /// A message of `n` bytes to fill in place (a reply built straight in
    /// the buffer libzmq sends from).
    pub fn with_size(n: usize) -> Self {
        let mut m = Message(zmq_msg_t { _d: [0; 64] });
        let rc = unsafe { zmq_msg_init_size(&mut m.0, n) };
        assert!(rc == 0, "zmq_msg_init_size({n}) failed: out of memory");
        m
    }
    pub fn data_mut(&mut self) -> *mut u8 {
        unsafe { zmq_msg_data(&mut self.0) as *mut u8 }
    }
    pub fn data(&self) -> &[u8] {
        unsafe {
            let p = zmq_msg_data(&self.0 as *const zmq_msg_t as *mut zmq_msg_t) as *const u8;
            let n = zmq_msg_size(&self.0);
            if n == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(p, n)
            }
        }
    }
}

impl Drop for Message {
    fn drop(&mut self) {
        unsafe { zmq_msg_close(&mut self.0) };
    }
}

/// Wait up to `timeout_ms` (-1 = forever) for any of `socks` to be readable.
/// Returns which ones are.
pub fn poll_in(socks: &[&Socket], timeout_ms: i64) -> Result<Vec<bool>> {
    let mut items: Vec<zmq_pollitem_t> = socks
        .iter()
        .map(|s| zmq_pollitem_t { socket: s.0, fd: 0, events: POLLIN, revents: 0 })
        .collect();
    check(unsafe { zmq_poll(items.as_mut_ptr(), items.len() as c_int, timeout_ms as c_long) })?;
    Ok(items.iter().map(|i| i.revents & POLLIN != 0).collect())
}

/// Switch off the monitor of a socket (zmq_socket_monitor with no address).
pub fn monitor_off(s: *mut c_void) {
    unsafe { zmq_socket_monitor(s, std::ptr::null(), 0) };
}

/// Decode a monitor event frame: (event, value).
pub fn monitor_event(frame: &[u8]) -> Option<(u16, u32)> {
    if frame.len() < 6 {
        return None;
    }
    Some((u16::from_le_bytes([frame[0], frame[1]]),
          u32::from_le_bytes([frame[2], frame[3], frame[4], frame[5]])))
}
