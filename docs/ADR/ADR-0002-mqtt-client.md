# ADR-0002: MQTT clients

Status: **Proposed**

## Context

MQTT 3.1.1 and 5.0 require compatible protocol, transport, QoS and backpressure behavior without leaking client APIs into the domain.

## Options

A single client supporting both protocols, other client libraries, or a custom protocol implementation.

## Proposed decision

Use rumqttc-v4-next and rumqttc-next behind separate adapters and dependency aliases, with unified domain types. The source illustrates 0.34.0, subject to verification.

## Validation

Phase 0: compile both in one workspace; test API, QoS 0/1/2, manual ACK and timing, event-loop pause/backpressure, TLS, WebSocket and proxy. Record versions and change choice if unsupported.

No validation result is claimed by this record. Update this ADR and [SPEC](../SPEC.md) together when evidence changes the decision.
