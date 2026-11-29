# Toolbar and startup connection editor validation

The inspected upstream `TitleBar.tsx` puts search and pause beside the title and the disconnect action beside the connection health icon. In `ConnectionSetup.tsx`, the modal is visible while disconnected. `actions/ConnectionManager.ts` selects the first loaded profile or provides a new form if the profile list is empty. The GPUI implementation follows this startup flow and reopens the editor after explicit disconnect. Escape still allows offline browsing.

## Desktop checks

The Linux desktop checks used Xvfb/Openbox, software OpenGL, disposable settings and archive files, and a loopback Mosquitto 2.0.22 instance. No public broker or user profile was used.

| Interaction | Observation |
| --- | --- |
| Fresh startup | The new connection form opened without input and focused the Name field. Escape dismissed it; later snapshots did not reopen it. Ctrl+O reopened the form. |
| Confirmed connection | The fixture accepted an MQTT 5 connection. The editor closed and the toolbar showed Disconnect and a green connection icon. |
| Disconnect and restart | Disconnect stopped the session, cleared the search, and reopened the selected profile. A subsequent cold start preselected that saved profile and did not connect automatically. Escape exposed the local topic tree offline. |
| Failed attempt | A closed loopback port left the editor open with a retry notice. Cancel stopped the attempt and left the form available for corrections. |
| Search and width | Typing `needle` without Enter returned the matching topic. Clear restored the unfiltered tree and Enter applied `other`. At 780 pixels with Settings open, the condensed toolbar kept Search, Pause and Connections visible. |

Captures: [fresh startup](https://github.com/HanHan666666/MQTT-Explorer-Rust/blob/f271993a4863dfe421554edb420a92ff8732341b/docs/design/images/connection-on-startup.png) and [connected toolbar](https://github.com/HanHan666666/MQTT-Explorer-Rust/blob/f271993a4863dfe421554edb420a92ff8732341b/docs/design/images/connected-toolbar.png).

## Builds and checks

The working tree passed `cargo fmt --all -- --check`, locked offline workspace check and tests, and strict all-target Clippy on Windows and Linux. Both ran 120 tests and passed a desktop startup and shutdown smoke check with fresh data. Windows interactive input and screen-reader behavior were not tested in this pass.

The Windows debug preview is 21,861,198 bytes (SHA-256 `7AA03086CD6D26325CE7D32B6389BA7842061B7570526E322DC0CA019C005109`). The three ZIP entries match the debug desktop executable and the English documentation. The extracted executable passed the Windows smoke check. The release build was blocked before linking the app because Windows denied access to the `num-traits` build script. Changing build-script debug settings and serializing the build did not resolve it. The previous release archive was not replaced.
