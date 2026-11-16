"""Disposable loopback-published CONNECT proxy for the MQTT fixture only."""
import select
import socket
import threading

MAX_CLIENTS = threading.BoundedSemaphore(16)
# Accept only documented host aliases and map both sets to local listeners.
PORTS = {18883: 1883, 18884: 8883, 18080: 8080, 18081: 8081,
         28883: 1883, 28884: 8883, 28080: 8080, 28081: 8081}

def handle(client):
    upstream = None
    try:
        client.settimeout(5)
        request = bytearray()
        while b"\r\n\r\n" not in request and len(request) < 8192:
            part = client.recv(min(1024, 8192 - len(request)))
            if not part:
                return
            request.extend(part)
        header, sep, trailing = request.partition(b"\r\n\r\n")
        if not sep:
            return
        parts = header.split(b"\r\n", 1)[0].split()
        if len(parts) != 3 or parts[0] != b"CONNECT":
            client.sendall(b"HTTP/1.1 405 Method Not Allowed\r\nConnection: close\r\n\r\n")
            return
        host, delimiter, port = parts[1].rpartition(b":")
        if not delimiter or host.lower() not in (b"localhost", b"127.0.0.1"):
            raise ValueError("target not allowed")
        mapped = PORTS.get(int(port))
        if mapped is None:
            raise ValueError("port not allowed")
        upstream = socket.create_connection(("127.0.0.1", mapped), timeout=5)
        client.sendall(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        if trailing:
            upstream.sendall(trailing)
        client.settimeout(10)
        upstream.settimeout(10)
        while True:
            readable, _, _ = select.select([client, upstream], [], [], 10)
            if not readable:
                break
            for source in readable:
                data = source.recv(65536)
                if not data:
                    return
                (upstream if source is client else client).sendall(data)
    except (OSError, ValueError):
        pass
    finally:
        if upstream is not None:
            upstream.close()
        client.close()
        MAX_CLIENTS.release()

def main():
    with socket.socket() as server:
        server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        server.bind(("0.0.0.0", 8888))
        server.listen(16)
        while True:
            client, _ = server.accept()
            if not MAX_CLIENTS.acquire(blocking=False):
                client.close()
                continue
            threading.Thread(target=handle, args=(client,), daemon=True).start()

if __name__ == "__main__":
    main()
