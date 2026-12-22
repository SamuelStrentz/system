package fr.isara.system

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import java.io.File
import java.security.KeyStore
import java.util.UUID
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.system_noyau.Noyau
import uniffi.system_noyau.Reception
import uniffi.system_noyau.Relais

@RunWith(AndroidJUnit4::class)
class NoyauAndroidTest {
    private val contexte: Context = ApplicationProvider.getApplicationContext()
    private fun nom() = "essai-" + UUID.randomUUID()

    @Test
    fun laCleEstStableEtNEstPasEnClair() {
        val nom = nom()
        val cle = CoffreCle(contexte, nom).obtenir()
        assertEquals(32, cle.size)
        assertArrayEquals(cle, CoffreCle(contexte, nom).obtenir())
        val fichier = File(contexte.noBackupFilesDir, "$nom.cle").readBytes()
        assertFalse(String(fichier, Charsets.ISO_8859_1).contains(String(cle, Charsets.ISO_8859_1)))
    }

    @Test
    fun sansLeKeystoreLaCleEstIllisible() {
        val nom = nom()
        CoffreCle(contexte, nom).obtenir()
        KeyStore.getInstance("AndroidKeyStore").apply { load(null) }.deleteEntry("system.$nom")
        assertThrows(CoffreCle.CleIllisible::class.java) { CoffreCle(contexte, nom).obtenir() }
    }

    @Test
    fun conversationComplete() {
        val nomAlice = nom()
        val alice = ouvrirNoyau(contexte, nomAlice)
        val bob = ouvrirNoyau(contexte, nom())
        alice.definirNom("Alice")
        bob.definirNom("Bob")
        alice.definirRelais(Relais("relais.exemple:8443", ByteArray(32) { 1 }, ByteArray(32) { 2 }))

        val contactAlice = bob.accepterInvitation(alice.creerInvitation())
        val recu = porter(bob, alice).single() as Reception.ContactAScanner
        alice.confirmerContact(recu.contact, bob.qrConfirmation())
        porter(alice, bob)
        alice.envoyerTexte(recu.contact, "Bonjour 🍁")
        alice.close()

        // Réouverture avec la clé relue depuis le Keystore.
        porter(ouvrirNoyau(contexte, nomAlice), bob)
        assertEquals("Bonjour 🍁", bob.messages(contactAlice, null, 10u).single().texte)
    }

    private fun porter(de: Noyau, vers: Noyau): List<Reception> {
        val boite = vers.boitesARelever().single()
        return de.blocsADeposer().map { b -> vers.recevoir(boite, b.bloc).also { de.blocDepose(b.seq) } }
    }
}
