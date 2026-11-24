# Retained clear feedback and local clear notice

The retained clear integration test inspects the wire packet for MQTT 3.1.1 and 5.0. It verifies an empty payload, the exact topic, `RETAIN=1`, and QoS 1. The receipt remains pending until the fixture sends PUBACK. MQTT 3.1.1 acknowledgement and MQTT 5 refusal (`0x87`, Not authorized) reach the caller as distinct results.

On Docker Linux with Xvfb/Openbox and a disposable Mosquitto broker, a fresh subscription replayed the fixture value before the clear. After the desktop [showed the broker acknowledgement](../../dist/windows-retained-clear-feedback/retained-ack.png), a second fresh subscription to the exact topic received no replay during its two-second observation window. The two local history records remained in the app. This checks the test broker's behavior, not the state of any public topic.

With a second SQLite connection holding the disposable archive's write lock for four seconds, the desktop [showed the local clear notice and disabled button](../../dist/windows-retained-clear-feedback/history-clearing.png). After the lock was released, the clear completed and the button was re-enabled. A newly received topic branch [expanded normally](../../dist/windows-retained-clear-feedback/tree-expanded.png). This checks wait feedback and recovery; it is not a large-archive performance measurement.

Windows and Docker Linux passed formatting, the locked workspace check, all 153 workspace tests, strict all-target Clippy, and native startup checks. The [Windows release executable](../../dist/windows-retained-clear-feedback/MQTT-Explorer-Next.exe) passed startup with a disposable data directory. Native Windows input was not exercised. The release SHA-256 is `F3FC8A16230CA5D43F83DF048620542E6486025F645B8972C3DB57B9234A90A7`.
