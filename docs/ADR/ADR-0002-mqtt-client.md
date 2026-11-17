# ADR-0002: MQTT clients

Status: **Proposed**

## Context

MQTT 3.1.1 and 5.0 require compatible protocol, transport, QoS and backpressure behavior without leaking client APIs into the domain.

## Options

A single client supporting both protocols, other client libraries, or a custom protocol implementation.

## Proposed decision

Use rumqttc-v4-next and rumqttc-next behind separate adapters and dependency aliases, with unified domain types. The spike pins both published packages at 0.34.0; the decision remains proposed pending the remaining validation.

## Validation

Phase 0: compile both in one workspace; test API, QoS 0/1/2, manual ACK and timing, event-loop pause/backpressure, TLS, WebSocket and proxy. Record versions and change choice if unsupported.

On 2026-11-16, the shared Windows workspace compiled both clients. Local TCP wire mocks verified CONNECT, subscribe, QoS 1 exchange and delayed manual acknowledgement for both versions. A low-volume public Mosquitto probe passed both MQTT 3.1.1 and MQTT 5 over TCP, TLS, WS and WSS; each pass exercised QoS 0/1/2 and a retained-publish cleanup echo. The first MQTT 3.1.1 TLS attempt timed out before connection; a retry passed, and the cause of the first timeout was not established. See the [spike record](../spikes/mqtt.md) for commands, exact results and limitations.

An extended TCP probe then verified retained QoS 2 delivery on resubscription and deletion PUBACK for both protocols. A controlled Mosquitto 2.0.22 fixture passed both protocols over TCP, custom-CA mutual TLS, WS and mutual-TLS WSS; HTTP CONNECT passed for both protocols over TCP and MQTT 5 over mutual TLS. Missing-client-certificate and untrusted-CA checks failed as expected. Both protocols also passed a byte-exact 16 MiB QoS 1 TCP round trip on that fixture. Nine local adapter tests passed, including delayed manual QoS 2 PUBREC and subsequent handshake. The adapter requires an explicit packet bound and ties manual ACK tokens to the originating session; see the spike record for their exact scope. HTTPS proxy tunnelling, retained absence after deletion, reconnect, sustained slow-consumer backpressure, other desktop platforms, and full broker compatibility remain open. The public probe is not a performance test. Keep this decision proposed until the Phase 0 gate is satisfied; update this ADR and [SPEC](../SPEC.md) together when evidence changes the architecture.

Subsequent core work adds a bounded per-profile session actor and MQTT 5 PUBLISH property mapping. Local mock tests exercise reconnect and resubscription, delayed manual acknowledgement, oversized rejection, and property delivery through the actor. The actor keeps client polling independent from command handling; its overload rebuild and persistent-session limitations are described in [session documentation](../core/sessions.md). These tests do not complete the Phase 3 gate or prove restart-safe session recovery.

Basic Last Will settings are mapped into CONNECT for both protocols; local wire tests check the flag, QoS, retain bit, topic and payload. A loopback Mosquitto 2.0.22 probe verified delivery after abrupt transport closure and observed no Will for one second after graceful DISCONNECT, for both protocols. MQTT 5 Will properties remain unsupported.
