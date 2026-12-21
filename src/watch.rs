// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// Leave detection: libzmq's own count of one leg's TCP
// peers, from a socket monitor. A UE process that exits has its connections
// closed by the kernel and libzmq reports that at once; UE_FAIL_MS of
// silence is the only other signal. When a leg's last peer disconnects, the
// UE has left (LegStats::leave), and both of its legs go down on their own
// threads. A restarted UE then always finds both legs down.
//
// This file only detects the leave; the splice of a rejoining UE is in
// legs.rs.

use crate::zmq::{self, Context, Message, Socket};
use std::sync::atomic::{AtomicU64, Ordering};

pub struct PeerWatch {
    mon: Socket,
    up_event: u16,
    peers: u32,
    off: *mut std::ffi::c_void, // the watched socket, to switch the monitor off
}

impl PeerWatch {
    /// Watch `s`; `up_event` is how a peer arrives on it (EVENT_CONNECTED
    /// for a connecting REQ, EVENT_ACCEPTED for a bound ROUTER). The watch
    /// must be closed before `s`.
    pub fn new(ctx: &Context, s: &Socket, up_event: u16) -> zmq::Result<Self> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let addr = format!("inproc://peerwatch-{}", SEQ.fetch_add(1, Ordering::Relaxed));
        s.monitor(&addr, (up_event | zmq::EVENT_DISCONNECTED) as i32)?;
        let mon = ctx.socket(zmq::PAIR)?;
        mon.set_int(zmq::LINGER, 0)?;
        mon.connect(&addr)?;
        Ok(PeerWatch { mon, up_event, peers: 0, off: s.raw() })
    }

    /// Read the pending events; true when the last peer just disconnected.
    pub fn poll(&mut self) -> bool {
        let mut left = false;
        let mut m = Message::new();
        while self.mon.recv(&mut m, zmq::DONTWAIT).is_ok() {
            let ev = zmq::monitor_event(m.data());
            while self.mon.more() {
                let _ = self.mon.recv(&mut m, 0); // the endpoint frame
            }
            match ev {
                Some((e, _)) if e == self.up_event => self.peers += 1,
                Some((e, _)) if e == zmq::EVENT_DISCONNECTED && self.peers > 0 => {
                    self.peers -= 1;
                    left |= self.peers == 0;
                }
                _ => {}
            }
        }
        left
    }
}

impl Drop for PeerWatch {
    fn drop(&mut self) {
        // monitor first: the socket's own close then has nobody to tell
        zmq::monitor_off(self.off);
    }
}
