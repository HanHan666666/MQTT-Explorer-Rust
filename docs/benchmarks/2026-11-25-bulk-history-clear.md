# Bulk history clear

The previous global clear deleted the archive's profile rows and let SQLite cascade through topics and messages. Each deleted message could update the topic's count and latest-message pointer, even though all topics were about to be deleted. The new path clears the archive tables and indexes in one transaction, deleting children before parents, and restores the aggregation trigger before commit. Only the short-lived clear connection disables foreign key processing; the normal writer keeps its settings. Disk pages become reusable without a `VACUUM` on the clear path.

Docker Linux ran two debug desktop builds under Xvfb and Openbox with software OpenGL. Each trial started from a new copy of the same checkpointed SQLite fixture: 500,000 messages with 128-byte payloads, 628 topics, two offline profiles, and a 262,963,200-byte archive file. The runs used the order before, after, after, before. A mouse click confirmed **Settings → Clear all history**, and a separate read-only SQLite connection checked for an empty message table approximately every 10 ms. The times include input dispatch and observing the committed result, but do not measure disk space reclamation or live broker load.

| Build | Confirmation to observed commit |
| --- | ---: |
| Before | 5.764 s / 5.926 s |
| After | 0.167 s / 0.175 s |

Each run verified that the archive's messages, topics, profile references, and tombstones were empty, and that the two saved connection profiles were still present. The [Linux desktop capture](../../dist/windows-fast-history-clear/linux-cleared.png) shows the restored button and the success status. A separate test injected a write refusal after earlier statements in the same transaction and verified that both profiles' payloads, the tombstone, and the aggregate trigger survived a reopen. A repository test also verified append and retention after a successful clear.

Windows and Docker Linux each passed formatting, the locked workspace check, all 159 workspace tests, strict all-target Clippy, and desktop startup with disposable data. The [Windows release executable](../../dist/windows-fast-history-clear/MQTT-Explorer-Next.exe) passed startup and shutdown. Native Windows pointer timing was not available. SHA-256: `1EC92AAFFBCA47A64B7105F3C46C2EBB29499F17CADF0A584A6D50553D26E1AB`.
