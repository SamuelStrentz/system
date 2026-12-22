#!/usr/bin/env python3
"""Relais aveugle de System.

Il garde des blocs chiffrés de 4 096 octets dans des boîtes anonymes, puis les efface
dès qu'ils sont relevés. Il n'enregistre ni nom, ni adresse IP, ni heure précise.

  python relais.py preparer --adresse 192.168.1.20:8443   crée ou met à jour les réglages
  python relais.py code                                    affiche le code pour l'appli
  python relais.py servir                                  démarre le relais

Trames : longueur (4 octets) + code (1 octet) + corps, sur TLS 1.3.
"""

import argparse
import asyncio
import base64
import hashlib
import hmac
import json
import os
import re
import secrets
import shutil
import signal
import sqlite3
import ssl
import struct
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

BLOC = 4096
SECRET = 32
CONSERVATION_JOURS = 30
BLOCS_PAR_BOITE = 5_000
BLOCS_TOTAL = 100_000
BOITES_TOTAL = 10_000
BOITES_PAR_RELEVE = 500
BLOCS_PAR_RELEVE = 50
ATTENTE_MAX = 55
REQUETE_MAX = 1 + 3 + SECRET * BOITES_PAR_RELEVE
INACTIVITE = 90
CONNEXIONS_MAX = 300
CONNEXIONS_PAR_IP = 60
ECHECS_MAX = 20
OUBLI_ECHECS = 600

BONJOUR, CREER, DEPOSER, RELEVER, ACQUITTER, SUPPRIMER = range(6)
OK, REFUSE, INCONNUE, PLEIN = range(4)


def empreinte(secret: bytes) -> bytes:
    return hashlib.sha256(secret).digest()


class Stock:
    """Base du relais : empreintes de secrets et blocs opaques, rien d'autre."""

    def __init__(self, chemin):
        self.base = sqlite3.connect(chemin, isolation_level=None)
        self.base.executescript("""
            PRAGMA secure_delete = ON;
            PRAGMA foreign_keys = ON;
            PRAGMA synchronous = FULL;
            CREATE TABLE IF NOT EXISTS boite(
              id INTEGER PRIMARY KEY, releve BLOB NOT NULL UNIQUE, depot BLOB NOT NULL UNIQUE);
            CREATE TABLE IF NOT EXISTS bloc(
              id INTEGER PRIMARY KEY AUTOINCREMENT,
              boite INTEGER NOT NULL REFERENCES boite(id) ON DELETE CASCADE,
              jour INTEGER NOT NULL, contenu BLOB NOT NULL);
            CREATE INDEX IF NOT EXISTS bloc_boite ON bloc(boite, id);
        """)

    def _nombre(self, requete, *valeurs):
        return self.base.execute(requete, valeurs).fetchone()[0]

    def creer(self, releve, depot):
        releve, depot = empreinte(releve), empreinte(depot)
        deja = self.base.execute("SELECT depot FROM boite WHERE releve=?", (releve,)).fetchone()
        if deja:
            return OK if deja[0] == depot else REFUSE
        if self._nombre("SELECT count(*) FROM boite") >= BOITES_TOTAL:
            return PLEIN
        try:
            self.base.execute("INSERT INTO boite(releve, depot) VALUES(?,?)", (releve, depot))
        except sqlite3.IntegrityError:
            return REFUSE
        return OK

    def deposer(self, depot, contenu):
        """Rend le code de réponse et l'empreinte de relève à réveiller."""
        ligne = self.base.execute("SELECT id, releve FROM boite WHERE depot=?", (empreinte(depot),)).fetchone()
        if not ligne:
            return INCONNUE, None
        if (self._nombre("SELECT count(*) FROM bloc WHERE boite=?", ligne[0]) >= BLOCS_PAR_BOITE
                or self._nombre("SELECT count(*) FROM bloc") >= BLOCS_TOTAL):
            return PLEIN, None
        self.base.execute("INSERT INTO bloc(boite, jour, contenu) VALUES(?,?,?)",
                          (ligne[0], int(time.time() // 86400), contenu))
        return OK, ligne[1]

    def relever(self, releves):
        """Au plus BLOCS_PAR_RELEVE blocs, dans l'ordre de dépôt de chaque boîte."""
        trouves = []
        for rang, releve in enumerate(releves):
            trouves += [(rang, i, c) for i, c in self.base.execute(
                "SELECT bloc.id, contenu FROM bloc JOIN boite ON boite.id=bloc.boite "
                "WHERE releve=? ORDER BY bloc.id LIMIT ?", (releve, BLOCS_PAR_RELEVE - len(trouves)))]
            if len(trouves) == BLOCS_PAR_RELEVE:
                break
        return trouves

    def acquitter(self, releve, bloc):
        self.base.execute("DELETE FROM bloc WHERE id=? AND boite=(SELECT id FROM boite WHERE releve=?)",
                          (bloc, empreinte(releve)))
        return OK

    def supprimer(self, releve):
        self.base.execute("DELETE FROM boite WHERE releve=?", (empreinte(releve),))
        return OK

    def purger(self):
        self.base.execute("DELETE FROM bloc WHERE jour<?", (int(time.time() // 86400) - CONSERVATION_JOURS,))


class Relais:
    def __init__(self, stock, jeton):
        self.stock, self.jeton = stock, jeton
        self.attentes = {}
        self.connexions = Counter()
        # Adresses IP gardées en mémoire seulement, le temps de freiner les tentatives.
        self.echecs = Counter()

    async def accueillir(self, lecteur, ecrivain):
        ip = (ecrivain.get_extra_info("peername") or ("?",))[0]
        if (self.connexions.total() >= CONNEXIONS_MAX or self.connexions[ip] >= CONNEXIONS_PAR_IP
                or self.echecs[ip] >= ECHECS_MAX):
            ecrivain.transport.abort()
            return
        self.connexions[ip] += 1
        try:
            await self._dialoguer(lecteur, ecrivain, ip)
        except (asyncio.IncompleteReadError, asyncio.TimeoutError, OSError, ssl.SSLError):
            pass
        finally:
            self.connexions[ip] -= 1
            if not self.connexions[ip]:
                del self.connexions[ip]
            ecrivain.transport.abort()

    async def _dialoguer(self, lecteur, ecrivain, ip):
        async def lire(delai):
            async with asyncio.timeout(delai):
                n = struct.unpack(">I", await lecteur.readexactly(4))[0]
                if not 1 <= n <= REQUETE_MAX:
                    raise OSError("trame invalide")
                trame = await lecteur.readexactly(n)
            return trame[0], trame[1:]

        async def repondre(code, corps=b""):
            ecrivain.write(struct.pack(">IB", 1 + len(corps), code) + corps)
            async with asyncio.timeout(INACTIVITE):
                await ecrivain.drain()

        genre, corps = await lire(10)
        if genre != BONJOUR or not hmac.compare_digest(corps, b"\x01" + self.jeton):
            self.echecs[ip] += 1
            await asyncio.sleep(1)
            await repondre(REFUSE)
            return
        await repondre(OK)
        while True:
            genre, corps = await lire(INACTIVITE)
            reponse = await self._traiter(genre, corps)
            if reponse is None:
                return
            await repondre(*reponse)

    async def _traiter(self, genre, corps):
        s = self.stock
        if genre == CREER and len(corps) == 2 * SECRET:
            return (s.creer(corps[:SECRET], corps[SECRET:]),)
        if genre == DEPOSER and len(corps) == SECRET + BLOC:
            code, reveil = s.deposer(corps[:SECRET], corps[SECRET:])
            for e in self.attentes.get(reveil, ()):
                e.set()
            return (code,)
        if genre == ACQUITTER and len(corps) == SECRET + 8:
            return (s.acquitter(corps[:SECRET], struct.unpack(">Q", corps[SECRET:])[0] & (2**63 - 1)),)
        if genre == SUPPRIMER and len(corps) == SECRET:
            return (s.supprimer(corps),)
        if genre == RELEVER and len(corps) >= 1 and (len(corps) - 1) % SECRET == 0:
            releves = [empreinte(corps[i:i + SECRET]) for i in range(1, len(corps), SECRET)]
            if len(releves) > BOITES_PAR_RELEVE:
                return None
            blocs = await self._attendre(releves, min(corps[0], ATTENTE_MAX))
            return OK, b"".join(struct.pack(">HQ", r, i) + c for r, i, c in blocs)
        return None

    async def _attendre(self, releves, delai):
        blocs = self.stock.relever(releves)
        if blocs or not delai:
            return blocs
        evenement = asyncio.Event()
        for r in releves:
            self.attentes.setdefault(r, set()).add(evenement)
        try:
            await asyncio.wait_for(evenement.wait(), delai)
        except asyncio.TimeoutError:
            return []
        finally:
            for r in releves:
                self.attentes[r].discard(evenement)
                if not self.attentes[r]:
                    del self.attentes[r]
        return self.stock.relever(releves)

    async def entretenir(self):
        while True:
            self.stock.purger()
            for _ in range(3600 // OUBLI_ECHECS):
                await asyncio.sleep(OUBLI_ECHECS)
                self.echecs.clear()


# --- Réglages -----------------------------------------------------------------

def ecrire_prive(chemin, contenu: bytes):
    temporaire = chemin.with_suffix(".tmp")
    temporaire.unlink(missing_ok=True)
    with os.fdopen(os.open(temporaire, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as f:
        f.write(contenu)
    temporaire.replace(chemin)


def trouver_openssl():
    candidats = [shutil.which("openssl")]
    for racine in ("ProgramFiles", "LOCALAPPDATA"):
        if os.environ.get(racine):
            git = Path(os.environ[racine]) / ("Git" if racine == "ProgramFiles" else "Programs/Git")
            candidats += [git / "usr/bin/openssl.exe", git / "mingw64/bin/openssl.exe"]
    for c in candidats:
        if c and Path(c).exists():
            return str(c)
    sys.exit("openssl est introuvable. Sous Windows, il est fourni avec Git : https://git-scm.com")


def preparer(dossier, adresse, port_local):
    trouve = re.fullmatch(r"(\[[0-9A-Fa-f:.]+\]|[A-Za-z0-9.-]+):(\d{1,5})", adresse)
    if not trouve or not 1 <= int(trouve[2]) <= 65535 or len(adresse) > 255:
        sys.exit("Adresse attendue sous la forme nom:port, par exemple 192.168.1.20:8443")
    dossier.mkdir(mode=0o700, parents=True, exist_ok=True)
    cle, certificat, reglages = dossier / "cle.pem", dossier / "certificat.pem", dossier / "reglages.json"
    # Clé, certificat et jeton ne sont créés qu'une fois : les changer couperait tous les téléphones.
    if not (cle.exists() and certificat.exists()):
        subprocess.run(
            [trouver_openssl(), "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
             "-nodes", "-days", "36500", "-subj", "/CN=system", "-keyout", str(cle), "-out", str(certificat)],
            check=True, capture_output=True, env={**os.environ, "MSYS_NO_PATHCONV": "1"})
        cle.chmod(0o600)
    r = json.loads(reglages.read_text()) if reglages.exists() else {"jeton": secrets.token_hex(SECRET)}
    r["adresse"] = adresse
    r["port_local"] = port_local or r.get("port_local") or 8443
    ecrire_prive(reglages, json.dumps(r, indent=2).encode())


def lire_reglages(dossier):
    try:
        return json.loads((dossier / "reglages.json").read_text())
    except FileNotFoundError:
        sys.exit("Relais pas encore préparé : lance d'abord « relais.py preparer --adresse … »")


def code_relais(dossier):
    r = lire_reglages(dossier)
    der = ssl.PEM_cert_to_DER_cert((dossier / "certificat.pem").read_text())
    adresse = r["adresse"].encode()
    octets = bytes([len(adresse)]) + adresse + hashlib.sha256(der).digest() + bytes.fromhex(r["jeton"])
    return "SYSTEM1R:" + base64.urlsafe_b64encode(octets).rstrip(b"=").decode()


def afficher_code(dossier):
    code = code_relais(dossier)
    try:
        import segno
        segno.make(code, error="l").terminal(compact=True)
    except ImportError:
        print("(QR code indisponible : installe segno avec « pip install segno »)")
    except UnicodeEncodeError:
        print("(ce terminal ne sait pas dessiner le QR code)")
    print(f"\nCode du relais, à ne donner qu'à ta famille :\n\n{code}\n")


async def servir(dossier):
    r = lire_reglages(dossier)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.minimum_version = ssl.TLSVersion.TLSv1_3
    tls.load_cert_chain(dossier / "certificat.pem", dossier / "cle.pem")
    relais = Relais(Stock(dossier / "relais.db"), bytes.fromhex(r["jeton"]))
    serveur = await asyncio.start_server(
        relais.accueillir, None, r["port_local"], ssl=tls, ssl_handshake_timeout=10, limit=2 * REQUETE_MAX)
    entretien = asyncio.create_task(relais.entretenir())
    arret = asyncio.Event()
    try:
        asyncio.get_running_loop().add_signal_handler(signal.SIGTERM, arret.set)
    except NotImplementedError:
        pass  # Windows : arrêt par Ctrl+C.
    print(f"Relais démarré sur le port {r['port_local']}.", flush=True)
    await arret.wait()
    entretien.cancel()
    serveur.close()


def main():
    p = argparse.ArgumentParser(description="Relais aveugle de System")
    p.add_argument("--dossier", type=Path, default=Path(__file__).resolve().parent / "donnees")
    actions = p.add_subparsers(dest="action", required=True)
    pr = actions.add_parser("preparer")
    pr.add_argument("--adresse", required=True, help="adresse vue par les téléphones, nom:port")
    pr.add_argument("--port-local", type=int, help="port d'écoute, 8443 par défaut")
    actions.add_parser("code")
    actions.add_parser("servir")
    a = p.parse_args()
    if a.action == "preparer":
        preparer(a.dossier, a.adresse, a.port_local)
        afficher_code(a.dossier)
    elif a.action == "code":
        afficher_code(a.dossier)
    else:
        try:
            asyncio.run(servir(a.dossier))
        except KeyboardInterrupt:
            print("Relais arrêté.")


if __name__ == "__main__":
    main()
