#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""wait_addr.py ADDR [TIMEOUT_S]: wait until a local interface carries the
IPv4 ADDR and is up and running, then print its name.

Fast DDS whitelists by address and drops an interface that is not running
when the participant starts, leaving it with no transport. A bind test is not
enough, nor is "up": the core gives its tun the address, then sets the link
up, and the tun only runs (has carrier) once the UPF process opens it.
"""
import fcntl
import socket
import struct
import sys
import time

SIOCGIFFLAGS, SIOCGIFADDR = 0x8913, 0x8915
IFF_UP, IFF_RUNNING = 0x1, 0x40


def iface_running_with(addr: str):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        for _, name in socket.if_nameindex():
            req = struct.pack("256s", name.encode()[:15])
            try:
                a = socket.inet_ntoa(fcntl.ioctl(s, SIOCGIFADDR, req)[20:24])
                flags = struct.unpack("H", fcntl.ioctl(s, SIOCGIFFLAGS, req)[16:18])[0]
            except OSError:
                continue
            if a == addr and (flags & (IFF_UP | IFF_RUNNING)) == (IFF_UP | IFF_RUNNING):
                return name
    finally:
        s.close()
    return None


def main():
    addr = sys.argv[1]
    deadline = time.monotonic() + float(sys.argv[2]) if len(sys.argv) > 2 else None
    while (name := iface_running_with(addr)) is None:
        if deadline is not None and time.monotonic() > deadline:
            print(f"wait_addr: {addr} not up and running", file=sys.stderr)
            return 1
        time.sleep(0.2)
    print(name)
    return 0


if __name__ == "__main__":
    sys.exit(main())
