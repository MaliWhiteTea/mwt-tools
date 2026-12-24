#!/usr/bin/env bash
# Installs the relay that helps paired devices meet across networks, on an
# Ubuntu server that already runs nginx, certbot and ufw. It only adds its own
# files; other sites and services are left alone. Run as root on the server:
#
#     ./install.sh relay.example.com
#
# The domain must already point to the server. Running it again updates it.
set -euo pipefail

DOMAIN="${1:?Usage: ./install.sh <domain>}"
VERSION=1.7.0
SHA256=5bae9cb4a5cc08a727d2dc8cb1572908daf1311db60daff863b60cb021f53704
DIR=/etc/mwt-relay
SITE=/etc/nginx/sites-available/mwt-relay
# nginx sends unknown names to the first site it reads. The "zz" keeps this one
# last, so that the sites that were here before keep that role.
ENABLED=/etc/nginx/sites-enabled/zz-mwt-relay
WEBROOT=/var/www/mwt-relay
UPDATES=/var/www/mwt-updates

fail() { echo "$*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || fail "Run this as root."
[ "$(uname -m)" = x86_64 ] || fail "Only x86_64 servers are supported."
[[ "$DOMAIN" =~ ^[a-z0-9-]+(\.[a-z0-9-]+)+$ ]] || fail "This is not a domain name: $DOMAIN"
address=$(getent ahostsv4 "$DOMAIN" | awk 'NR==1 { print $1 }') || true
ip -4 -o addr show | grep -qF " ${address:-none}/" || fail "$DOMAIN does not point to this server yet."
nginx -t 2>/dev/null || fail "nginx already has a configuration error. Nothing was changed."

# ---------------------------------------------------------------- program
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl -fsSL -o "$work/relay.tar.gz" \
  "https://github.com/n0-computer/iroh/releases/download/v$VERSION/iroh-relay-v$VERSION-x86_64-unknown-linux-musl.tar.gz"
echo "$SHA256  $work/relay.tar.gz" | sha256sum -c --quiet
tar -xzf "$work/relay.tar.gz" -C "$work"
install -m 755 "$(find "$work" -name iroh-relay -type f)" /usr/local/bin/mwt-relay

id mwt-relay >/dev/null 2>&1 || useradd --system --no-create-home --shell /usr/sbin/nologin mwt-relay
install -d -m 750 -g mwt-relay "$DIR"

# ------------------------------------------------------------ certificate
reload_nginx() {
  if nginx -t 2>"$work/nginx.log"; then
    systemctl reload nginx
  else
    cat "$work/nginx.log" >&2
    # Never leave the other sites with a configuration that cannot load.
    rm -f "$ENABLED"
    fail "nginx did not accept the new site, so it was switched off again."
  fi
}
http_site() {
  cat <<NGINX
server {
    listen 80;
    server_name $DOMAIN;
    location /.well-known/acme-challenge/ { root $WEBROOT; }
    location / { return 301 https://\$host\$request_uri; }
}
NGINX
}
mkdir -p "$WEBROOT" "$UPDATES"
live=/etc/letsencrypt/live/$DOMAIN
if [ ! -e "$live/fullchain.pem" ]; then
  http_site > "$SITE"
  ln -sf "$SITE" "$ENABLED"
  reload_nginx
  certbot certonly --webroot -w "$WEBROOT" -d "$DOMAIN" --non-interactive
fi

# The relay may not read certbot's folder, so it gets a copy after each renewal.
hook=/etc/letsencrypt/renewal-hooks/deploy/mwt-relay
cat > "$hook" <<HOOK
#!/bin/sh
[ -z "\$RENEWED_LINEAGE" ] || [ "\$RENEWED_LINEAGE" = "$live" ] || exit 0
install -m 640 -g mwt-relay "$live/fullchain.pem" $DIR/cert.pem
install -m 640 -g mwt-relay "$live/privkey.pem" $DIR/key.pem
# On the first run the service does not exist yet.
systemctl try-restart mwt-relay 2>/dev/null || true
HOOK
chmod 755 "$hook"
"$hook"

# ---------------------------------------------------------------- service
[ -s "$DIR/token" ] || (umask 077; openssl rand -hex 16 > "$DIR/token")
cat > "$work/config.toml" <<CONFIG
# Only nginx talks to these two.
http_bind_addr = "127.0.0.1:3340"
relay_urls = ["https://$DOMAIN/"]
enable_metrics = false
# Tells devices their public address, so that they can connect directly.
enable_quic_addr_discovery = true
# Without the token, strangers cannot use this server.
access.shared_token = ["$(cat "$DIR/token")"]

[tls]
https_bind_addr = "127.0.0.1:3341"
quic_bind_addr = "0.0.0.0:7842"
hostname = "$DOMAIN"
cert_mode = "Reloading"
manual_cert_path = "$DIR/cert.pem"
manual_key_path = "$DIR/key.pem"
CONFIG
install -m 640 -g mwt-relay "$work/config.toml" "$DIR/config.toml"

cat > /etc/systemd/system/mwt-relay.service <<UNIT
[Unit]
Description=MWT Tools relay
After=network-online.target
Wants=network-online.target

[Service]
User=mwt-relay
ExecStart=/usr/local/bin/mwt-relay --config-path $DIR/config.toml
Environment=RUST_LOG=warn
Restart=always
RestartSec=5
# The other services on this server come first.
MemoryMax=256M
CPUWeight=50
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable mwt-relay
systemctl restart mwt-relay

# ------------------------------------------------------------------ nginx
{
  http_site
  cat <<NGINX
server {
    listen 443 ssl;
    server_name $DOMAIN;
    ssl_certificate $live/fullchain.pem;
    ssl_certificate_key $live/privkey.pem;
    access_log off;
    # New versions of the apps, put there by scripts/publish.py.
    location /updates/ { alias $UPDATES/; }
    location / {
        proxy_pass https://127.0.0.1:3341;
        proxy_http_version 1.1;
        proxy_set_header Host \$host;
        proxy_set_header Upgrade \$http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_buffering off;
        # Phones answer slowly while they sleep.
        proxy_read_timeout 10m;
        proxy_send_timeout 10m;
    }
}
NGINX
} > "$SITE"
ln -sf "$SITE" "$ENABLED"
reload_nginx
ufw allow 7842/udp comment "MWT Tools relay" >/dev/null

sleep 2
systemctl is-active --quiet mwt-relay || fail "The relay did not start: journalctl -u mwt-relay"
echo "The relay runs at https://$DOMAIN. Its access token is in $DIR/token."
