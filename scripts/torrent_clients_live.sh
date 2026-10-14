#!/bin/sh
# Runs the live torrent client checks (crates/torrent/tests/clients_live.rs, #6) against
# throwaway qbittorrent-nox and transmission-daemon instances on loopback (Linux/macOS).
# Everything lives in a temp folder that is removed afterwards; DHT/PeX/LSD are off and the
# test torrents have no peers, so nothing is downloaded.
#
#   sudo apt-get install -y qbittorrent-nox transmission-daemon
#   scripts/torrent_clients_live.sh
#
# Ports: QBT_PORT (default 18080) and TR_PORT (default 19091).
set -eu

QBT_PORT=${QBT_PORT:-18080}
TR_PORT=${TR_PORT:-19091}
PASS=seiton-live
ROOT=$(mktemp -d "${TMPDIR:-/tmp}/seiton-clients-XXXXXX")
QBT_PID=
cleanup() {
    [ -n "$QBT_PID" ] && kill "$QBT_PID" 2>/dev/null || true
    [ -f "$ROOT/tr.pid" ] && kill "$(cat "$ROOT/tr.pid")" 2>/dev/null || true
    sleep 1
    rm -rf "$ROOT"
}
trap cleanup EXIT INT TERM

# qBittorrent stores the Web UI password as PBKDF2-HMAC-SHA512 (100000 rounds).
HASH=$(python3 -I -c '
import base64, hashlib, os, sys
salt = os.urandom(16)
key = hashlib.pbkdf2_hmac("sha512", sys.argv[1].encode(), salt, 100000, 64)
print("@ByteArray(%s:%s)" % (base64.b64encode(salt).decode(), base64.b64encode(key).decode()))
' "$PASS")
mkdir -p "$ROOT/qbt/qBittorrent/config" "$ROOT/tr" "$ROOT/save"
cat > "$ROOT/qbt/qBittorrent/config/qBittorrent.conf" <<EOF
[LegalNotice]
Accepted=true

[BitTorrent]
Session\\DHTEnabled=false
Session\\PeXEnabled=false
Session\\LSDEnabled=false
Session\\DefaultSavePath=$ROOT/save

[Preferences]
WebUI\\Address=127.0.0.1
WebUI\\Port=$QBT_PORT
WebUI\\Username=admin
WebUI\\Password_PBKDF2="$HASH"
WebUI\\LocalHostAuth=true
Connection\\UPnP=false
EOF
qbittorrent-nox --profile="$ROOT/qbt" > "$ROOT/qbt.log" 2>&1 &
QBT_PID=$!

cat > "$ROOT/tr/settings.json" <<EOF
{
  "rpc-bind-address": "127.0.0.1",
  "rpc-port": $TR_PORT,
  "rpc-authentication-required": true,
  "rpc-username": "admin",
  "rpc-password": "$PASS",
  "rpc-whitelist-enabled": false,
  "download-dir": "$ROOT/save",
  "dht-enabled": false,
  "pex-enabled": false,
  "lpd-enabled": false,
  "port-forwarding-enabled": false
}
EOF
transmission-daemon -g "$ROOT/tr" -x "$ROOT/tr.pid" --logfile "$ROOT/tr.log"
sleep 3

SEITON_LIVE_QBITTORRENT=127.0.0.1:$QBT_PORT \
SEITON_LIVE_QBITTORRENT_USER=admin \
SEITON_LIVE_QBITTORRENT_PASS=$PASS \
SEITON_LIVE_TRANSMISSION=127.0.0.1:$TR_PORT \
SEITON_LIVE_TRANSMISSION_USER=admin \
SEITON_LIVE_TRANSMISSION_PASS=$PASS \
SEITON_LIVE_SAVE_DIR=$ROOT/save \
    cargo test -p seiton-torrent --test clients_live -- --ignored --nocapture --test-threads 1
