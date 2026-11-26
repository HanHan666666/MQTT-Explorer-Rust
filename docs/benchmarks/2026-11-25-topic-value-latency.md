# Topic selection to Value display

Topic selection now asks the application worker for the two newest messages immediately: one to display and one for the default comparison. The regular snapshot still fills History. Previously, selection cleared the panel and waited for the next global snapshot before loading any payload. The polling interval is 500 ms. The new request uses the same history ordering and payload decoder as before. The window cancels an outstanding selection request when the user changes topics, and the worker skips cancelled requests still in its queue.

Measurements used two debug builds of the desktop on Docker Linux with Xvfb, Openbox, and software OpenGL. Each used a fresh copy of the same offline SQLite fixture: 24 top-level topics × 240 short, uncompressed UTF-8 messages. The window was 1200 × 780 with the default comparison view. After warm-up, the test alternated between the first two topics with a seeded 70–490 ms interval before each click. It timed from submitting the click via XTest to the first X11 capture matching the selected topic's completed Value diff, sampling a 310 × 20 region about every 3 ms. A separate rapid sequence alternated five times at 15 ms intervals and checked the final Value.

| Build | Samples | Median | P95 | Maximum |
| --- | ---: | ---: | ---: | ---: |
| Before | 36 | 274.3 ms | 565.3 ms | 573.8 ms |
| After | 36 | 79.9 ms | 128.6 ms | 136.3 ms |

The final Value matched the final selection in both runs. See the [before samples](../../dist/windows-topic-value-latency/before-results.log) and [after samples](../../dist/windows-topic-value-latency/after-results.log). These are offscreen X11 observations for small archived text messages; they do not measure physical display latency, heavily loaded brokers or large compressed payloads.

Windows and Docker Linux passed formatting, locked workspace checks, 158 workspace tests and strict all-target Clippy. Both passed desktop startup with a disposable data directory. The [Windows release build](../../dist/windows-topic-value-latency/MQTT-Explorer-Next.exe) also passed startup and shutdown. Native Windows pointer timing was not available in the test session. Release SHA-256: `01ADA5FAE501A62900DB43B0AB4AF8B7993910B8420FF8957ED5B2B1DD41B18D`.
