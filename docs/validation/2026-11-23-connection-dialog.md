# Connection dialog comparison

The classic Electron `ConnectionSetup`, `ConnectionSettings`, `ProfileList`, `AdvancedConnectionSettings`, `Subscriptions` and `Certificates` components were used as the reference for control placement and interaction. The Rust implementation uses native GPUI controls. The layout keeps the centered two-column editor, basic action row, 196-pixel subscription table, and the three certificate selectors followed by **Back**. The project does not include the classic dialog's source or assets.

## Interactive checks

The test environment was Docker Linux with Xvfb/Openbox, software OpenGL, the GTK desktop portal in an isolated D-Bus session, disposable application data, and a loopback Mosquitto 2.0.22 broker. No user profiles or public brokers were used.

| Interaction | Observation |
| --- | --- |
| Basic form | [Validation could be turned off while TLS was off](../../dist/windows-connection-dialog-verified/screenshots/validation-off.png). Both switch labels were clickable. The protocol dropdown showed standard MQTT and WebSocket; switching to WebSocket added Basepath with `ws` and [updated the URI preview](../../dist/windows-connection-dialog-verified/screenshots/websocket.png). |
| Profiles | Up and Down changed the selected saved profile. Double-clicking a saved profile connected to the fixture. Enter from a basic field submitted the form; Escape dismissed the dialog. |
| Advanced | The Topic/QoS controls added a QoS 1 filter and removed a default filter. [Client ID, Certificates and Back](../../dist/windows-connection-dialog-verified/screenshots/advanced.png) were visible without scrolling at the default window size. |
| Certificates | The native picker accepted a CA, client certificate and client key. [The three filenames returned on reopening the profile with TLS off](../../dist/windows-connection-dialog-verified/screenshots/restored-with-tls-off.png). Clearing the CA left the client identity intact. Restoring it and enabling TLS [connected to a broker requiring mutual TLS](../../dist/windows-connection-dialog-verified/screenshots/mtls-connected.png). After moving Back directly below the selectors, [the final layout](../../dist/windows-connection-dialog-verified/screenshots/certificates-final.png) was checked again, including picker cancellation and returning to Advanced. |
| Workspace | [Saving a new profile](../../dist/windows-connection-dialog-verified/screenshots/saved-active.png) kept the original broker in view. A closed loopback port produced a retry state, and [Cancel](../../dist/windows-connection-dialog-verified/screenshots/cancel-active.png) left the original broker connected. [A successful WebSocket connection](../../dist/windows-connection-dialog-verified/screenshots/ws-connected.png) closed the dialog and switched the workspace. |

## Transport and build checks

For MQTT 3.1.1 and 5.0 over both TLS and WSS, the loopback `transport_probe` completed with a trusted private CA and client identity. With platform roots it rejected the fixture CA as an unknown issuer. With validation explicitly disabled it connected using the client identity, and without that identity the same broker rejected the connection. The opt-out leaves the broker identity unverified and does not disable TLS or broker-side client authentication.

Windows and Docker Linux passed formatting, the locked workspace check, all 149 workspace tests, strict all-target Clippy, and the desktop startup/shutdown smoke test. The [Windows GUI release](../../dist/windows-connection-dialog-verified/MQTT-Explorer-Next.exe) is 35,991,040 bytes with SHA-256 `EC8CCD36757AD47F78D061EEB0201AFD5FAD404164337785AC4ADB3134D60A77`. It uses the Windows GUI subsystem and exited with code 0 after startup with fresh data. Windows denied cursor access, so native Windows file picker and pointer interaction were not verified. macOS, physical Linux, Wayland, screen readers and pixel-by-pixel comparison were not checked.

Next retains its separate **Session / Will** options and shared-session behavior. Certificate files are referenced by local path, and credentials use the OS credential store. These are intentional differences from the classic app.
