package fr.isara.system

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.util.AtomicFile
import java.io.File
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Garde la clé de la base locale, chiffrée par une clé du Keystore Android qui ne peut
 * pas en être extraite. Le fichier copié sur un autre téléphone est donc inutilisable.
 */
class CoffreCle(contexte: Context, nom: String = "base") {
    class CleIllisible(cause: Throwable?) : Exception("clé de la base illisible sur ce téléphone", cause)

    private val alias = "system.$nom"
    private val fichier = AtomicFile(File(contexte.noBackupFilesDir, "$nom.cle"))

    /** Rend la clé de 32 octets, créée au premier appel. À effacer après usage. */
    @Synchronized
    fun obtenir(): ByteArray = if (fichier.baseFile.exists()) lire() else creer()

    private fun lire(): ByteArray {
        // Jamais de nouvelle clé en silence : elle rendrait l'historique définitivement illisible.
        try {
            val contenu = fichier.readFully()
            val cle = magasin().getKey(alias, null) as? SecretKey ?: throw CleIllisible(null)
            val chiffreur = Cipher.getInstance(ALGORITHME)
            chiffreur.init(Cipher.DECRYPT_MODE, cle, GCMParameterSpec(128, contenu, 0, IV))
            return chiffreur.doFinal(contenu, IV, contenu.size - IV)
        } catch (e: CleIllisible) {
            throw e
        } catch (e: Exception) {
            throw CleIllisible(e)
        }
    }

    private fun creer(): ByteArray {
        val chiffreur = Cipher.getInstance(ALGORITHME)
        chiffreur.init(Cipher.ENCRYPT_MODE, creerCleKeystore())
        check(chiffreur.iv.size == IV)
        val cle = ByteArray(32).also { SecureRandom().nextBytes(it) }
        val contenu = chiffreur.iv + chiffreur.doFinal(cle)
        val flux = fichier.startWrite()
        try {
            flux.write(contenu)
            fichier.finishWrite(flux)
        } catch (e: Exception) {
            fichier.failWrite(flux)
            throw e
        }
        return cle
    }

    private fun creerCleKeystore(): SecretKey = try {
        generer(puceDediee = true)
    } catch (_: StrongBoxUnavailableException) {
        // Pas de puce dédiée : on garde la zone sécurisée du processeur.
        generer(puceDediee = false)
    }

    private fun generer(puceDediee: Boolean): SecretKey {
        val reglages = KeyGenParameterSpec.Builder(
            alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setIsStrongBoxBacked(puceDediee)
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, MAGASIN)
            .apply { init(reglages.build()) }
            .generateKey()
    }

    private fun magasin() = KeyStore.getInstance(MAGASIN).apply { load(null) }

    private companion object {
        const val MAGASIN = "AndroidKeyStore"
        const val ALGORITHME = "AES/GCM/NoPadding"
        const val IV = 12
    }
}
