#!/bin/sh
# Installe ou met à jour le relais sur Debian ou Ubuntu.
#   sudo sh installer.sh adresse:port [port_local]
# « adresse:port » est ce que les téléphones voient depuis l'extérieur.
set -eu

[ "$(id -u)" = 0 ] || { echo "À lancer avec sudo."; exit 1; }
[ $# -ge 1 ] || { echo "Usage : sudo sh installer.sh adresse:port [port_local]"; exit 1; }
ICI=$(cd "$(dirname "$0")" && pwd)
DONNEES=/var/lib/system-relais

apt-get update
apt-get install -y python3 python3-segno openssl unattended-upgrades
python3 -c 'import sys; sys.exit(sys.version_info < (3, 11))' || { echo "Python 3.11 minimum : prends Debian 12 ou plus récent."; exit 1; }

id system-relais >/dev/null 2>&1 || useradd --system --home-dir "$DONNEES" --shell /usr/sbin/nologin system-relais
install -d -m 755 /opt/system-relais
install -m 644 "$ICI/relais.py" /opt/system-relais/relais.py
install -d -m 700 -o system-relais -g system-relais "$DONNEES"
install -m 644 "$ICI/system-relais.service" /etc/systemd/system/system-relais.service

runuser -u system-relais -- python3 /opt/system-relais/relais.py --dossier "$DONNEES" \
  preparer --adresse "$1" ${2:+--port-local "$2"}

systemctl daemon-reload
systemctl enable system-relais
systemctl restart system-relais
sleep 1
systemctl is-active --quiet system-relais || { journalctl -u system-relais -n 20 --no-pager; exit 1; }
echo "Relais en marche. Il redémarre tout seul avec la machine."
