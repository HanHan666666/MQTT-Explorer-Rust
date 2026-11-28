# MQTT Explorer Next packaging preview

This build is for packaging and installation tests. It is not a signed release or a validated upgrade path. See `USER-GUIDE.md` for usage. Do not assume that the build has cleared the project's distribution and third-party notice review.

Use a disposable data directory for tests: `mqtt-explorer-next --smoke-test --data-dir PATH`. A normal launch uses the platform's application data directory. Sandboxed builds may have a separate default profile and history; they do not migrate data from a native installation. Never point a packaging test at an existing MQTT Explorer Next profile or broker.
