#!/bin/sh
set -eu
umask 077
mkdir -p /tmp/mqtt-fixture/certs
cd /tmp/mqtt-fixture/certs
# Ephemeral test identity only. Every container start generates a fresh CA.
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=MQTT fixture CA' -keyout ca.key -out ca.crt >/dev/null 2>&1
openssl req -newkey rsa:2048 -nodes -subj '/CN=localhost' -keyout server.key -out server.csr >/dev/null 2>&1
printf '%s\n' 'subjectAltName=DNS:localhost,IP:127.0.0.1' 'extendedKeyUsage=serverAuth' > server.ext
openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 1 -extfile server.ext -out server.crt >/dev/null 2>&1
openssl req -newkey rsa:2048 -nodes -subj '/CN=fixture client' -keyout client.key -out client.csr >/dev/null 2>&1
printf '%s\n' 'extendedKeyUsage=clientAuth' > client.ext
openssl x509 -req -in client.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 1 -extfile client.ext -out client.crt >/dev/null 2>&1
# The broker runs as root in this disposable container to keep keys inaccessible
# outside it. Bind published ports to host loopback when starting the container.
cat > /tmp/mqtt-fixture/mosquitto.conf <<'CONFIG'
user root
per_listener_settings true
listener 1883
allow_anonymous true
protocol mqtt
listener 8883
allow_anonymous true
protocol mqtt
cafile /tmp/mqtt-fixture/certs/ca.crt
certfile /tmp/mqtt-fixture/certs/server.crt
keyfile /tmp/mqtt-fixture/certs/server.key
require_certificate true
listener 8080
allow_anonymous true
protocol websockets
listener 8081
allow_anonymous true
protocol websockets
cafile /tmp/mqtt-fixture/certs/ca.crt
certfile /tmp/mqtt-fixture/certs/server.crt
keyfile /tmp/mqtt-fixture/certs/server.key
require_certificate true
CONFIG
python3 /fixture/proxy.py &
proxy_pid=$!
trap 'kill "$proxy_pid" 2>/dev/null || true' EXIT HUP INT TERM
mosquitto -c /tmp/mqtt-fixture/mosquitto.conf
