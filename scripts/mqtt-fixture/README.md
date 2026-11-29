# Disposable MQTT interoperability fixture

Build from the repository root and publish every port only to host loopback:

```text
docker build -t mqtt-explorer-rust-fixture scripts/mqtt-fixture
docker run --rm --name mqtt-explorer-rust-fixture -p 127.0.0.1:18883:1883 -p 127.0.0.1:18884:8883 -p 127.0.0.1:18080:8080 -p 127.0.0.1:18081:8081 -p 127.0.0.1:18888:8888 mqtt-explorer-rust-fixture
```

Wait for broker startup in the container logs. The fixture creates a fresh one-day test CA and server/client key pairs on each start. Copy only the generated CA, client certificate and private key to a local ignored test directory with `docker cp mqtt-explorer-rust-fixture:/tmp/mqtt-fixture/certs/ca.crt <directory>`, and similarly for `client.crt` and `client.key`. They are disposable test credentials, never production secrets. Remove them when finished. Server identity covers localhost and 127.0.0.1.

TCP is on 18883, mutual TLS on 18884, WebSocket on 18080, mutual TLS WebSocket on 18081, and HTTP CONNECT on 18888. The proxy permits localhost targets at those host-side ports and the alternate host ports 28883, 28884, 28080 and 28081, maps them to broker ports inside the container, limits concurrent connections and enforces idle timeouts. TLS client certificate rejection and actual WebSocket support must be observed rather than assumed from configuration. HTTPS proxy remains untested. The fixture is intentionally anonymous and the broker runs as root in an isolated disposable container; never expose it beyond loopback or use it with sensitive data.

Stop the container after testing. Pin and record the resolved base image digest and Mosquitto version with results; the major-version image tag and package repository are mutable. A fixture result is not a platform-wide protocol or load validation.

## Observed local run

On 2026-11-16, the disposable fixture reported Mosquitto 2.0.22. The host ports used were TCP 28883, mutual TLS 28884, WebSocket 28080, mutual-TLS WebSocket 28081 and HTTP CONNECT 28888. Both MQTT 3.1.1 and 5 passed each of the four direct transports. Each probe exercised QoS 0, 1 and 2, retained-message resubscription and cleanup. HTTP CONNECT over TCP passed for both protocols; MQTT 5 mutual TLS through HTTP CONNECT also passed. A TLS connection without a client certificate failed with CertificateRequired for both protocols, and MQTT 5 with platform roots instead of the fixture CA failed with UnknownIssuer, as expected.

The initial HTTP proxy attempt failed with EOF because the fixture initially allowed only the first host port set, while this run used alternate ports due to a conflict. The proxy source was updated to allow both fixed sets; the running container was patched and its proxy restarted with the same generated certificates before the successful retry. This is controlled local evidence, not a performance result or a substitute for operating-system, proxy authentication or HTTPS proxy coverage.
