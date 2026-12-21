// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// The demo's three subscribers: invented test values, MSIN 0000000042 to
// 0000000044 in PLMN 001/01, the key and OP of rust-ue's defaults. Each has
// a fixed session address (10.45.0.11 to .13), so each robot's ROS side
// knows its own address before the phone attaches. Never put a real SIM's
// keys here. Run once by the mongo image when its database is first created.
//
// BEARERS=3 (the default) gives each subscriber two flows beside the default
// one (5QI 9), each on a data bearer of its own, so bulk traffic cannot crowd
// them out: robot commands (UDP 5300 down, the bridge's control port) on
// 5QI 5, and ROS 2 discovery on 5QI 6. DDS puts discovery on UDP 7410 + 2n
// for the n-th participant at an address (domain 0); six ports are listed,
// one more than the demo's busiest side uses with three phones. The phone
// must handle three data bearers (rust-ue v0.3.0 and later do; v0.2.1 does not).
// BEARERS=2 puts commands and discovery on one 5QI 5 bearer; BEARERS=1
// gives the default flow only.
const discoveryPorts = [7410, 7412, 7414, 7416, 7418, 7420];
const arp = (level) => ({ priority_level: NumberInt(level), pre_emption_capability: NumberInt(1),
                          pre_emption_vulnerability: NumberInt(1) });
// Direction 1 is down (to the phone's port), 2 is up (to the core side's port).
const commandFlows = [{ direction: NumberInt(1), description: "permit out udp from any to assigned 5300" }];
const discoveryFlows = discoveryPorts.flatMap((p) => [
  { direction: NumberInt(1), description: `permit out udp from any to assigned ${p}` },
  { direction: NumberInt(2), description: `permit out udp from any ${p} to assigned` },
]);
const bearers = process.env.BEARERS || "3";
const pccRules = {
  "1": [],
  "2": [{ qos: { index: NumberInt(5), arp: arp(2) }, flow: [...commandFlows, ...discoveryFlows] }],
  "3": [{ qos: { index: NumberInt(5), arp: arp(2) }, flow: commandFlows },
        { qos: { index: NumberInt(6), arp: arp(3) }, flow: discoveryFlows }],
}[bearers];
if (!pccRules) throw new Error(`BEARERS must be 1, 2 or 3, not ${bearers}`);
const gbps = { value: NumberInt(1000000000), unit: NumberInt(0) };
for (let i = 0; i < 3; i++) {
  db.getSiblingDB("open5gs").subscribers.insertOne({
    schema_version: NumberInt(1),
    imsi: "00101000000004" + (2 + i),
    msisdn: [], imeisv: [], mme_host: [], mm_realm: [], purge_flag: [],
    security: {
      k: "000102030405060708090a0b0c0d0e0f",
      op: "f0e0d0c0b0a090807060504030201000",
      opc: null,
      amf: "8000",
    },
    ambr: { downlink: gbps, uplink: gbps },
    slice: [{
      sst: NumberInt(1),
      default_indicator: true,
      session: [{
        name: "internet",
        type: NumberInt(3), // IPv4v6, as rust-ue asks
        ue: { ipv4: "10.45.0." + (11 + i) },
        qos: {
          index: NumberInt(9),
          arp: { priority_level: NumberInt(8), pre_emption_capability: NumberInt(1),
                 pre_emption_vulnerability: NumberInt(2) },
        },
        ambr: { downlink: gbps, uplink: gbps },
        pcc_rule: pccRules,
      }],
    }],
    access_restriction_data: 32,
    network_access_mode: 0,
    subscriber_status: 0,
    operator_determined_barring: 0,
    subscribed_rau_tau_timer: 12,
    __v: 0,
  });
}
