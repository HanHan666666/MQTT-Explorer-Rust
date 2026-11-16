# MQTT client Phase 0 spike

The workspace pins `rumqttc-v4-next` and `rumqttc-next` to **0.34.0** under distinct Cargo aliases. The former targets MQTT 3.1.1, the latter is an MQTT 5 facade over `rumqttc-v5-next`. Both library targets are named `rumqttc`; dependency aliases prevent collisions. The default TLS backend is rustls with aws-lc and platform roots. The workspace enables `websocket` and `proxy` for both.

The spike exposes protocol-neutral `Options`, `Client`, `Driver`, `Event`, and opaque acknowledgement types; client types stay inside the adapter. It configures TCP, TLS with roots or custom PEM CA/client identity, WS, WSS and HTTP/HTTPS CONNECT proxy. It builds both clients via `AsyncClient::builder(...).capacity(...).try_build()` and drives `poll()` separately from async request and acknowledgement calls. This is an exploratory boundary, not the production session actor. MQTT 5 properties, subscriptions after reconnect, Will, durable session state and cancellation remain future work.

On Windows, all nine local adapter tests passed. Wire mocks cover CONNECT, SUBSCRIBE, outgoing and incoming QoS 1 PUBLISH, delayed manual PUBACK, delayed QoS 2 PUBREC followed by PUBREL/PUBCOMP, session-bound ACK rejection, a paused full request queue resuming after polling, an 11,000-byte binary incoming payload, and packet-limit rejection for both protocols. Scheme-constructor checks reject a mismatched WS/WSS URL; construction alone does not test a TLS handshake. The tests do not validate sustained overload, session recovery, or operating-system compatibility. No throughput or memory results are implied.

On 2026-11-16, a controlled Docker fixture using Eclipse Mosquitto 2.0.22 (`eclipse-mosquitto:2.0`, image digest prefix `81a6193`) passed both protocols over TCP, mutual TLS with a custom CA and client certificate, WS, and mutual-TLS WSS. Every run exercised QoS 0/1/2, retained delivery after resubscription, and tracked cleanup. HTTP CONNECT tunnelling passed for both protocols over TCP and for MQTT 5 over mutual TLS. Negative checks correctly failed when both protocol clients omitted a required client certificate (`CertificateRequired`) and when MQTT 5 used platform roots instead of the fixture CA (`UnknownIssuer`). HTTPS proxy tunnelling, proxy credentials and custom trust for the proxy hop were not tested. Host port 18080 was occupied, so the fixture used 28883, 28884, 28080 and 28081; an initial proxy EOF was fixed in the fixture's port mapping before the passing runs.

The local-only `large_payload_probe` additionally passed a byte-for-byte 16 MiB binary QoS 1 publish and receive round trip over TCP for both protocols using the same fixture. It uses a non-retained unique topic and accepts loopback IPs only. The 16 MiB storage round trip is a separate test. These small, bounded checks do not establish sustained throughput, byte-bounded ingestion under load, or long-run memory behavior.

```text
cargo run -p mqtt-adapter --example large_payload_probe -- 311 127.0.0.1 28883
cargo run -p mqtt-adapter --example large_payload_probe -- 5 127.0.0.1 28883
```

An explicitly opt-in low-volume public probe uses `test.mosquitto.org`, its [documented endpoints](https://test.mosquitto.org/), a UUID topic and fixed nonsensitive sample payloads. It waits for SUBACK and checks one round trip each at QoS 0, 1 and 2, manually acknowledges incoming QoS 1/2, unsubscribes and resubscribes to check the retained QoS 2 message, then sends an empty retained publish and waits for its broker PUBACK and echo. Run either protocol and transport combination as follows:

```text
cargo run -p mqtt-adapter --example public_probe -- --public 311 tcp
cargo run -p mqtt-adapter --example public_probe -- --public 5 tls
cargo run -p mqtt-adapter --example public_probe -- --public 311 ws
cargo run -p mqtt-adapter --example public_probe -- --public 5 wss
```

`311` or `5` can be paired with `tcp`, `tls`, `ws`, or `wss`. The probe targets the unauthenticated TCP 1883, TLS 8886, WS 8080 and WSS 8081 listeners. TLS uses system roots as documented for 8886/8081. Cleanup is attempted even on timeout; if not confirmed, the program prints the topic for a later cleanup. The tracked QoS 1 PUBACK confirms broker acceptance of the deletion publish; the probe does not independently resubscribe again to verify retained absence. The disconnect event is awaited for up to two seconds, but timeout is not treated as a failed probe. This probe is optional and sends only a handful of messages; do not use the public service for load or performance testing. Individual outcomes do not substitute for a local controlled broker matrix.

On 2026-11-16, on the Windows development machine, the initial public probe produced these observed results. Each pass received QoS 0, 1 and 2 sample payloads and confirmed a cleanup echo.

| Protocol | TCP 1883 | TLS 8886 | WS 8080 | WSS 8081 |
| --- | --- | --- | --- | --- |
| MQTT 3.1.1 | Pass | Pass on retry | Pass | Pass |
| MQTT 5 | Pass | Pass | Pass | Pass |

The first 3.1.1 TLS attempt timed out before connection, and a subsequent retry passed; the cause of the first timeout was not established. After extending the probe, both protocols passed again over TCP, including retained QoS 2 delivery after unsubscribe/resubscribe and tracked deletion PUBACK. The other six public combinations were not rerun with that extension; the controlled fixture results above cover it for both protocols and all four transports. The shared build compiled both pinned client packages. Retained absence after deletion, HTTPS proxy, MQTT 5 properties, slow-consumer backpressure and other platforms remain unverified.

The request queue is bounded, but that does not bound all protocol buffers or payload bytes. Polling must not await a request or ACK when the request queue might be full, because polling drains the queue. Application ingestion must be bounded by count and bytes; a full queue requires an explicit loss/backpressure policy. Manual mode requires every incoming QoS 1/2 message to be acknowledged eventually. Tokens are bound to the originating adapter build and cannot be sent through a different session. The token is consumed even if submission fails or is cancelled; callers must treat this as an unacknowledged message and plan recovery, rather than retry the same token. The test has one bounded handoff and is not proof of a production ingestion strategy. Pausing polling can also delay keepalives and acknowledgements; test slow consumers and broker behavior before selecting a production policy.

Published 0.34.0 has the `proxy` feature and HTTP/HTTPS proxy variants. The current upstream `main` recipes describe additional SOCKS5 functionality and different feature names that are **not** present in the published 0.34.0 manifest; do not rely on those future APIs. Rustls provider features `use-rustls-ring` and `use-rustls-aws-lc` conflict if both are enabled. Explicit TLS configuration matters, including for WSS. The adapter requires an explicit `max_packet_bytes`, configures the incoming client limit and checks outgoing publishes; the examples choose 17 MiB to leave room for a 16 MiB payload and protocol overhead. This is a packet bound, not a payload bound: headers, topic, packet ID and MQTT 5 properties consume space. The production application still needs a separate 16 MiB payload policy, visible error handling and byte-bounded queues. MQTT 5 broker-negotiated packet limits can be smaller than this local configuration.

Sources:

- [Published v4 API and examples](https://docs.rs/rumqttc-v4-next/0.34.0/rumqttc/)
- [Published v5 API and examples](https://docs.rs/rumqttc-v5-next/0.34.0/rumqttc/)
- [Published v4 manifest](https://docs.rs/crate/rumqttc-v4-next/0.34.0/source/Cargo.toml.orig) and [v5 manifest](https://docs.rs/crate/rumqttc-v5-next/0.34.0/source/Cargo.toml.orig)
- [Published proxy variants](https://docs.rs/rumqttc-v4-next/0.34.0/rumqttc/enum.ProxyType.html)
- [Maintainer migration guide](https://github.com/thehouseisonfire/rumqtt/blob/main/MIGRATION.md) and [backpressure guide](https://github.com/thehouseisonfire/rumqtt/blob/main/docs/recipes/backpressure.md) describe `main`, which can differ from the pinned release.
