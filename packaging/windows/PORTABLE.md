# MQTT Explorer Rust for Windows

Extract the archive to a directory you can write to and run `mqtt-explorer-rust.exe`. See `USER-GUIDE.md` for connection and usage instructions.

Application data is stored in the Windows application data directory by default, not beside the executable. To choose a different directory, start the executable with `mqtt-explorer-rust.exe --data-dir "PATH"`. The directory contains separate `config.sqlite` and `history.sqlite` databases and may also contain SQLite sidecar files. Removing the extracted application files does not remove these databases or credentials saved in the Windows credential store.

Message history and configuration are stored locally without encryption. Configuration includes profile information and any Last Will text. Exports are also unencrypted: readable JSONL payloads are written as text, and CSV payloads and binary JSONL payloads use Base64. Protect these files and exports as appropriate for their contents. Passwords are intended to be stored in the operating system credential service, but native credential-store behavior has not yet been validated. Changing the data directory does not select a separate credential store.

This is an experimental portable build, not an installer or a validated upgrade package. It does not register file associations or uninstall itself. The project and third-party license review remains open; this archive is for local evaluation and is not a redistribution-ready release.
