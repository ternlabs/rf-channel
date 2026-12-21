#!/usr/bin/env python3
# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
"""dds.py: the demo's Fast DDS profile, its wall-time periods scaled by 1/K.

DDS keeps time on the wall clock (not the virtual one). A wall period D passes in
K x D virtual seconds, so each period here is set to D / K wall seconds:
the same D in virtual time at any K. Transport as in rust-ue's public demo: UDP
on the 5G session's address only (SELF), peers found by unicast (PEERS), so
every ROS 2 packet between the sides crosses the radio.

  dds.py SELF PEER[,PEER...] K > fastdds.xml

Periods in virtual seconds. Fast DDS defaults: lease announcement 3, initial
announcements 5 x 0.1, writer heartbeat 3. Not a default: participant lease 60
instead of 20, so that a loss of signal of several seconds on a loaded link
does not make the controller drop the robot.
"""
import sys


def dur(tag, s):
    sec = int(s)
    nsec = int(round((s - sec) * 1e9))
    return f"<{tag}><sec>{sec}</sec><nanosec>{nsec}</nanosec></{tag}>"


def main(self_ip, peers, k):
    k = float(k)
    loc = "".join(f"<locator><udpv4><address>{a}</address></udpv4></locator>"
                  for a in peers.split(",") + [self_ip] if a)
    print(f"""<?xml version="1.0" encoding="UTF-8"?>
<dds xmlns="http://www.eprosima.com">
  <profiles>
    <transport_descriptors>
      <transport_descriptor>
        <transport_id>session</transport_id>
        <type>UDPv4</type>
        <interfaceWhiteList><address>{self_ip}</address></interfaceWhiteList>
      </transport_descriptor>
    </transport_descriptors>
    <participant profile_name="over_5g" is_default_profile="true">
      <rtps>
        <userTransports><transport_id>session</transport_id></userTransports>
        <useBuiltinTransports>false</useBuiltinTransports>
        <builtin>
          <discovery_config>
            {dur("leaseDuration", 60 / k)}
            {dur("leaseAnnouncement", 3 / k)}
            <initialAnnouncements><count>5</count>{dur("period", 0.1 / k)}</initialAnnouncements>
          </discovery_config>
          <initialPeersList>{loc}</initialPeersList>
        </builtin>
      </rtps>
    </participant>
    <data_writer profile_name="writer" is_default_profile="true">
      <times>{dur("heartbeatPeriod", 3 / k)}</times>
    </data_writer>
  </profiles>
</dds>""")


if __name__ == "__main__":
    main(*sys.argv[1:4])
