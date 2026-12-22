"""Tests du relais : python -m unittest, sans dépendance."""

import asyncio
import os
import ssl
import struct
import tempfile
import time
import unittest
from pathlib import Path

import relais as r

BLOC = os.urandom(r.BLOC)


class Client:
    @classmethod
    async def ouvrir(cls, port, jeton, tls):
        c = cls()
        c.lecteur, c.ecrivain = await asyncio.open_connection("127.0.0.1", port, ssl=tls, limit=2**20)
        c.accueil = await c.demander(r.BONJOUR, b"\x01" + jeton)
        return c

    async def demander(self, genre, corps=b""):
        self.ecrivain.write(struct.pack(">IB", 1 + len(corps), genre) + corps)
        n = struct.unpack(">I", await self.lecteur.readexactly(4))[0]
        t = await self.lecteur.readexactly(n)
        return t[0], t[1:]

    async def relever(self, *secrets, attente=0):
        code, corps = await self.demander(r.RELEVER, bytes([attente]) + b"".join(secrets))
        assert code == r.OK
        t = 10 + r.BLOC
        return [(*struct.unpack(">HQ", corps[i:i + 10]), corps[i + 10:i + t]) for i in range(0, len(corps), t)]


class TestRelais(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.dossier = tempfile.TemporaryDirectory()
        d = Path(self.dossier.name)
        r.preparer(d, "127.0.0.1:1", None)
        self.jeton = bytes.fromhex(r.lire_reglages(d)["jeton"])
        serveur_tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        serveur_tls.load_cert_chain(d / "certificat.pem", d / "cle.pem")
        self.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        self.tls.check_hostname = False
        self.tls.load_verify_locations(d / "certificat.pem")
        self.stock = r.Stock(d / "relais.db")
        self.relais = r.Relais(self.stock, self.jeton)
        self.serveur = await asyncio.start_server(self.relais.accueillir, "127.0.0.1", 0, ssl=serveur_tls)
        self.port = self.serveur.sockets[0].getsockname()[1]

    async def asyncTearDown(self):
        self.serveur.close()
        self.stock.base.close()
        self.dossier.cleanup()

    async def client(self):
        c = await Client.ouvrir(self.port, self.jeton, self.tls)
        self.addCleanup(c.ecrivain.close)
        return c

    async def boite(self, c):
        releve, depot = os.urandom(32), os.urandom(32)
        self.assertEqual(await c.demander(r.CREER, releve + depot), (r.OK, b""))
        return releve, depot

    async def test_parcours_complet(self):
        c = await self.client()
        releve, depot = await self.boite(c)
        self.assertEqual((await c.demander(r.CREER, releve + depot))[0], r.OK)
        self.assertEqual((await c.demander(r.CREER, releve + os.urandom(32)))[0], r.REFUSE)
        for i in range(3):
            self.assertEqual((await c.demander(r.DEPOSER, depot + bytes([i]) * r.BLOC))[0], r.OK)
        recus = await c.relever(os.urandom(32), releve)
        self.assertEqual([(rang, b[0]) for rang, _, b in recus], [(1, 0), (1, 1), (1, 2)])
        # Tant que rien n'est acquitté, tout est redonné.
        self.assertEqual(await c.relever(releve), [(0, i, b) for _, i, b in recus])
        await c.demander(r.ACQUITTER, releve + struct.pack(">Q", recus[0][1]))
        self.assertEqual([b[0] for _, _, b in await c.relever(releve)], [1, 2])
        await c.demander(r.SUPPRIMER, releve)
        self.assertEqual((await c.demander(r.DEPOSER, depot + BLOC))[0], r.INCONNUE)
        self.assertEqual(self.stock._nombre("SELECT count(*) FROM bloc"), 0)

    async def test_chaque_secret_a_un_seul_usage(self):
        c = await self.client()
        releve, depot = await self.boite(c)
        self.assertEqual((await c.demander(r.DEPOSER, releve + BLOC))[0], r.INCONNUE)
        await c.demander(r.DEPOSER, depot + BLOC)
        self.assertEqual(await c.relever(depot), [])
        [(_, i, _)] = await c.relever(releve)
        await c.demander(r.ACQUITTER, depot + struct.pack(">Q", i))
        await c.demander(r.SUPPRIMER, depot)
        autre, _ = await self.boite(c)
        await c.demander(r.ACQUITTER, autre + struct.pack(">Q", i))
        self.assertEqual(len(await c.relever(releve)), 1)

    async def test_reveil_immediat(self):
        a, b = await self.client(), await self.client()
        releve, depot = await self.boite(a)
        attente = asyncio.create_task(a.relever(releve, attente=20))
        await asyncio.sleep(0.2)
        self.assertFalse(attente.done())
        debut = time.monotonic()
        await b.demander(r.DEPOSER, depot + BLOC)
        self.assertEqual((await attente)[0][2], BLOC)
        self.assertLess(time.monotonic() - debut, 1)
        self.assertEqual(self.relais.attentes, {})
        self.assertEqual(await a.relever(os.urandom(32), attente=1), [])

    async def test_mauvais_jeton_puis_blocage(self):
        self.relais.echecs["127.0.0.1"] = r.ECHECS_MAX - 1
        c = await Client.ouvrir(self.port, os.urandom(32), self.tls)
        self.assertEqual(c.accueil[0], r.REFUSE)
        c.ecrivain.close()
        with self.assertRaises((OSError, asyncio.IncompleteReadError)):
            await Client.ouvrir(self.port, self.jeton, self.tls)

    async def test_trames_invalides(self):
        for genre, corps in [(9, b""), (r.DEPOSER, b"court"), (r.CREER, b"x" * 63), (r.RELEVER, b""),
                             (r.RELEVER, b"\0" + b"x" * 33), (r.DEPOSER, b"x" * (32 + r.BLOC + 1))]:
            c = await self.client()
            with self.assertRaises((asyncio.IncompleteReadError, OSError)):
                await c.demander(genre, corps)
        c = await self.client()
        c.ecrivain.write(b"\xff" * 64)
        self.assertEqual(await c.lecteur.read(), b"")
        self.assertEqual((await self.client()).accueil[0], r.OK)

    async def test_limites_et_expiration(self):
        c = await self.client()
        releve, depot = await self.boite(c)
        for _ in range(r.BLOCS_PAR_RELEVE + 5):
            await c.demander(r.DEPOSER, depot + BLOC)
        self.assertEqual(len(await c.relever(releve)), r.BLOCS_PAR_RELEVE)
        ancien, r.BLOCS_PAR_BOITE = r.BLOCS_PAR_BOITE, r.BLOCS_PAR_RELEVE + 5
        try:
            self.assertEqual((await c.demander(r.DEPOSER, depot + BLOC))[0], r.PLEIN)
        finally:
            r.BLOCS_PAR_BOITE = ancien
        self.stock.purger()
        self.assertTrue(await c.relever(releve))
        self.stock.base.execute("UPDATE bloc SET jour=jour-?", (r.CONSERVATION_JOURS + 1,))
        self.stock.purger()
        self.assertEqual(await c.relever(releve), [])

    async def test_rien_de_lisible_sur_le_disque(self):
        c = await self.client()
        releve, depot = await self.boite(c)
        await c.demander(r.DEPOSER, depot + BLOC)
        base = Path(self.dossier.name) / "relais.db"
        for motif in (releve, depot, b"127.0.0.1"):
            self.assertNotIn(motif, base.read_bytes())
        [(_, i, _)] = await c.relever(releve)
        await c.demander(r.ACQUITTER, releve + struct.pack(">Q", i))
        self.assertNotIn(BLOC[:64], base.read_bytes())

    async def test_reglages_stables(self):
        d = Path(self.dossier.name)
        avant = r.code_relais(d)
        certificat = (d / "certificat.pem").read_bytes()
        r.preparer(d, "exemple.freeboxos.fr:20000", 9000)
        self.assertEqual((d / "certificat.pem").read_bytes(), certificat)
        self.assertEqual(bytes.fromhex(r.lire_reglages(d)["jeton"]), self.jeton)
        self.assertNotEqual(r.code_relais(d), avant)
        for mauvaise in ("sansport", "a:0", "a:99999", "a b:1", "https://a:1"):
            with self.assertRaises(SystemExit):
                r.preparer(d, mauvaise, None)


if __name__ == "__main__":
    unittest.main()
