#!/usr/bin/env python3
"""Run the Rust archive probe with numbered MQTT 3.1.1 messages on loopback."""
import argparse
import json
import os
from pathlib import Path
import socket
import sqlite3
import struct
import subprocess
import sys
import threading
import time


BURSTS_PER_SECOND = 500
TOPIC_COUNT = 128


def packet(header, body):
    size = len(body)
    encoded = bytearray([header])
    while size >= 128:
        encoded.append(size % 128 + 128)
        size //= 128
    encoded.append(size)
    return encoded + body


def mqtt_string(value):
    return struct.pack("!H", len(value)) + value


def topic(seq):
    return f"archive-qa/topic-{seq % TOPIC_COUNT:03d}"


def publish(port, seconds, payload_bytes, qos, rate):
    padding = b"x" * (payload_bytes - 8)
    with socket.create_connection(("127.0.0.1", port), timeout=5) as peer:
        peer.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        peer.sendall(packet(0x10, b"\x00\x04MQTT\x04\x02\x00\x1e" + mqtt_string(b"archive-qa-publisher")))
        with peer.makefile("rb") as reader:
            if reader.read(4) != b"\x20\x02\x00\x00":
                raise ValueError("publisher did not receive successful CONNACK")
            return paced_send(peer, reader, seconds, padding, qos, rate)


def paced_send(peer, reader, seconds, padding, qos, rate):
    count = rate * seconds
    # Read PUBACKs concurrently. Waiting once per 2 ms burst can turn ACK
    # coalescing or TCP delayed ACKs into a publisher-side rate limit.
    condition = threading.Condition()
    acked = 0
    error = None

    def drain():
        nonlocal acked, error
        try:
            for seq in range(count):
                frame = reader.read(4)
                if frame != struct.pack("!BBH", 0x40, 2, seq % 65535 + 1):
                    raise ValueError(f"unexpected publisher PUBACK at sequence {seq}")
                with condition:
                    acked += 1
                    condition.notify()
        except (OSError, ValueError) as exc:
            with condition:
                error = exc
                condition.notify()

    worker = threading.Thread(target=drain, name="publisher-pubacks") if qos else None
    if worker:
        worker.start()
    try:
        # Prebuild the stable topic prefixes outside the timed loop.
        topics = [mqtt_string(topic(i).encode()) for i in range(TOPIC_COUNT)]
        burst_size = rate // BURSTS_PER_SECOND
        start = time.monotonic()
        max_late = 0.0
        for batch in range(seconds * BURSTS_PER_SECOND):
            target = start + batch / BURSTS_PER_SECOND
            time.sleep(max(0, target - time.monotonic()))
            if qos:
                # Never let an underperforming benchmark run for many times
                # its requested duration or reuse an outstanding packet ID.
                with condition:
                    ready = condition.wait_for(lambda: error or (batch + 1) * burst_size - acked <= 4096, 3)
                    if error or not ready:
                        raise RuntimeError("broker PUBACKs could not keep up") from error
            max_late = max(max_late, time.monotonic() - target)
            if max_late >= 2:
                raise RuntimeError("publisher fell over two seconds behind its pacing schedule")
            frames = bytearray()
            for seq in range(batch * burst_size, (batch + 1) * burst_size):
                packet_id = struct.pack("!H", seq % 65535 + 1) if qos else b""
                frames += packet(0x32 if qos else 0x30,
                                 topics[seq % TOPIC_COUNT] + packet_id + struct.pack("!Q", seq) + padding)
            peer.sendall(frames)
        time.sleep(max(0, start + seconds - time.monotonic()))
        elapsed = time.monotonic() - start
        if worker:
            worker.join(timeout=5)
            if error or acked != count:
                raise RuntimeError(f"broker acknowledged {acked}/{count} publishes") from error
        peer.sendall(b"\xe0\x00")
    finally:
        if worker and worker.is_alive():
            peer.shutdown(socket.SHUT_RDWR)
            worker.join()
    return {"sent": count, "send_seconds": elapsed, "rate": count / elapsed,
            "peak_pacing_delay_ms": max_late * 1000, "publisher_pubacks": acked}


def verify(path, count, payload_bytes, qos):
    seen = bytearray(count)
    rows = repeats = invalid = 0
    padding = b"x" * (payload_bytes - 8)
    with sqlite3.connect(path.as_uri() + "?mode=ro", uri=True) as db:
        db.execute("PRAGMA query_only=ON")
        for name, payload, stored_qos in db.execute(
                "SELECT t.topic, m.payload, m.qos FROM archived_messages AS m JOIN topics AS t ON m.topic_id=t.id"):
            rows += 1
            if len(payload) != payload_bytes or payload[8:] != padding or stored_qos != qos:
                invalid += 1
                continue
            seq = struct.unpack_from("!Q", payload)[0]
            if seq >= count or name != topic(seq):
                invalid += 1
            elif seen[seq]:
                repeats += 1
            else:
                seen[seq] = 1
    return {"rows": rows, "missing": count - sum(seen), "duplicates": repeats, "invalid": invalid}


def samples(path):
    # The active writer may not have finished its most recent line.
    lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
    return [json.loads(line) for line in lines if line.endswith("\n")]


def run(args):
    directory = args.output.resolve()
    directory.mkdir()  # Exclusive. Never run against an existing data directory.
    path = directory / "data"
    log = directory / "core.jsonl"
    with log.open("w", encoding="utf-8") as stdout, (directory / "core.stderr").open("w", encoding="utf-8") as stderr:
        command = [str(args.probe.resolve()), str(path), str(args.port), str(args.seconds),
                   str(args.archive_mib), str(args.hot_mib), str(args.qos)]
        with subprocess.Popen(command, stdout=stdout, stderr=stderr) as core:
            try:
                deadline = time.monotonic() + 15
                while not (path / "ready").exists():
                    if core.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError("subscriber did not connect")
                    time.sleep(0.05)
                # Give the subscriber time to install its saved subscriptions.
                # Sequence verification catches any missed startup publishes.
                time.sleep(1)
                traffic = publish(args.port, args.seconds, args.payload_bytes, args.qos, args.rate)
                before_drain = samples(log)[-1]
                deadline = time.monotonic() + 8
                while time.monotonic() < deadline and samples(log)[-1]["received"] < traffic["sent"]:
                    time.sleep(0.1)
                (path / "stop").touch(exist_ok=False)
                code = core.wait(timeout=300)
            finally:
                if core.poll() is None:
                    core.terminate()
                    core.wait(timeout=10)
    history = samples(log)
    final = next(sample for sample in reversed(history) if "received" in sample)
    files = verify(path / "history.sqlite", traffic["sent"], args.payload_bytes, args.qos)
    # Bound lag while the publisher is active; a successful post-run flush
    # alone only proves that the core can clear its backlog eventually.
    peak_pending = max(sample["received"] - sample["archived"] for sample in history if "received" in sample)
    result = {"probe_exit": code, "publisher": traffic, "payload_bytes": args.payload_bytes, "qos": args.qos,
              "hot_mib": args.hot_mib, "archive_mib": args.archive_mib, "last_during_send": before_drain,
              "before_explicit_flush": final, "after_flush": history[-1], "peak_pending": peak_pending,
              "reopened_archive": files, "archive_file_bytes": os.path.getsize(path / "history.sqlite")}
    if sys.platform.startswith("linux"):
        # In this standalone harness the Rust receiver is the only child process.
        import resource
        result["receiver_peak_rss_kib"] = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    (directory / "result.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(result, indent=2), flush=True)
    if code or traffic["rate"] < args.rate * 0.999 or peak_pending > 2 * args.rate or files["missing"] or files["duplicates"] or files["invalid"] or final["evicted"] or any(
            final[key] for key in ("dropped", "rejected", "reconnects", "invalid", "oversized", "archive_failures")):
        raise SystemExit(1)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("probe", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--port", type=int, default=18884)
    parser.add_argument("--rate", type=int, default=8000, choices=range(500, 8001, 500), metavar="500..8000 (steps of 500)")
    parser.add_argument("--seconds", type=int, default=180, choices=range(1, 901), metavar="1..900")
    parser.add_argument("--payload-bytes", type=int, default=64, choices=range(8, 513), metavar="8..512")
    parser.add_argument("--archive-mib", type=int, default=4096)
    parser.add_argument("--hot-mib", type=int, default=1)
    parser.add_argument("--qos", type=int, default=0, choices=(0, 1))
    run(parser.parse_args())
