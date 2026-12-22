package fr.isara.system

import java.io.Closeable
import java.io.DataInputStream
import java.io.IOException
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509TrustManager
import uniffi.system_noyau.Relais

/** Une connexion TLS 1.3 au relais. N'accepte que le certificat dont l'empreinte est connue. */
class ClientRelais private constructor(private val prise: SSLSocket) : Closeable {
    class BlocReleve(val boite: ByteArray, val numero: Long, val bloc: ByteArray)

    enum class Reponse { OK, REFUSE, INCONNUE, PLEIN }

    private val entree = DataInputStream(prise.inputStream.buffered())
    private val sortie = prise.outputStream

    fun creer(releve: ByteArray, depot: ByteArray) = demander(CREER, releve, depot).first

    fun deposer(depot: ByteArray, bloc: ByteArray) = demander(DEPOSER, depot, bloc).first

    fun acquitter(releve: ByteArray, numero: Long) {
        exigerOk(demander(ACQUITTER, releve, ByteBuffer.allocate(8).putLong(numero).array()).first)
    }

    fun supprimer(releve: ByteArray) = exigerOk(demander(SUPPRIMER, releve).first)

    /** Attend jusqu'à `secondes` qu'un bloc arrive. Rend une liste vide sinon. */
    fun relever(boites: List<ByteArray>, secondes: Int): List<BlocReleve> {
        prise.soTimeout = secondes * 1000 + DELAI
        val (reponse, corps) = demander(RELEVER, byteArrayOf(secondes.toByte()), *boites.toTypedArray())
        prise.soTimeout = DELAI
        exigerOk(reponse)
        if (corps.size % TAILLE_RELEVE != 0) throw IOException("réponse du relais invalide")
        val lecture = ByteBuffer.wrap(corps)
        return List(corps.size / TAILLE_RELEVE) {
            val rang = lecture.getShort().toInt() and 0xFFFF
            val numero = lecture.getLong()
            val bloc = ByteArray(BLOC).also(lecture::get)
            BlocReleve(boites.getOrNull(rang) ?: throw IOException("réponse du relais invalide"), numero, bloc)
        }
    }

    private fun demander(genre: Int, vararg parties: ByteArray): Pair<Reponse, ByteArray> {
        val taille = 1 + parties.sumOf { it.size }
        val trame = ByteBuffer.allocate(4 + taille).putInt(taille).put(genre.toByte())
        parties.forEach(trame::put)
        sortie.write(trame.array())
        sortie.flush()
        val n = entree.readInt()
        if (n !in 1..REPONSE_MAX) throw IOException("réponse du relais invalide")
        val code = Reponse.entries.getOrNull(entree.readUnsignedByte()) ?: throw IOException("réponse du relais invalide")
        return code to ByteArray(n - 1).also(entree::readFully)
    }

    private fun exigerOk(r: Reponse) {
        if (r != Reponse.OK) throw IOException("le relais a refusé la demande")
    }

    override fun close() = try {
        prise.close()
    } catch (_: IOException) {
    }

    /** N'accepte qu'un certificat : celui dont l'empreinte vient du QR code. */
    private class CertificatConnu(private val empreinte: ByteArray) : X509TrustManager {
        override fun checkServerTrusted(chaine: Array<out X509Certificate>?, type: String?) {
            val recu = chaine?.firstOrNull() ?: throw CertificateException("certificat absent")
            val calcul = MessageDigest.getInstance("SHA-256").digest(recu.encoded)
            if (!MessageDigest.isEqual(calcul, empreinte)) throw CertificateException("certificat inconnu")
        }

        override fun checkClientTrusted(chaine: Array<out X509Certificate>?, type: String?) =
            throw CertificateException("sans objet")

        override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
    }

    companion object {
        private const val BLOC = 4096
        private const val TAILLE_RELEVE = 2 + 8 + BLOC
        private const val REPONSE_MAX = 1 + 50 * TAILLE_RELEVE
        private const val DELAI = 15_000
        private const val DELAI_CONNEXION = 7_000
        private const val BONJOUR = 0
        private const val CREER = 1
        private const val DEPOSER = 2
        private const val RELEVER = 3
        private const val ACQUITTER = 4
        private const val SUPPRIMER = 5

        fun ouvrir(relais: Relais): ClientRelais {
            val nom = relais.adresse.substringBeforeLast(':').removeSurrounding("[", "]")
            val port = relais.adresse.substringAfterLast(':').toIntOrNull()
            if (nom.isEmpty() || port == null || port !in 1..65535) throw IOException("adresse du relais invalide")
            // IPv4 d'abord : la redirection de port de la box ne concerne qu'elle.
            val adresses = InetAddress.getAllByName(nom).sortedBy { it !is Inet4Address }
            var echec: IOException? = null
            for (a in adresses) {
                try {
                    return connecter(relais, a, nom, port)
                } catch (e: IOException) {
                    echec = e
                }
            }
            throw echec ?: IOException("adresse du relais introuvable")
        }

        private fun connecter(relais: Relais, adresse: InetAddress, nom: String, port: Int): ClientRelais {
            val brute = Socket()
            try {
                brute.connect(InetSocketAddress(adresse, port), DELAI_CONNEXION)
                brute.soTimeout = DELAI
                brute.tcpNoDelay = true
                val tls = SSLContext.getInstance("TLS")
                tls.init(null, arrayOf(CertificatConnu(relais.empreinteCertificat)), null)
                val prise = tls.socketFactory.createSocket(brute, nom, port, true) as SSLSocket
                prise.enabledProtocols = arrayOf("TLSv1.3")
                prise.startHandshake()
                val client = ClientRelais(prise)
                client.exigerOk(client.demander(BONJOUR, byteArrayOf(1), relais.jeton).first)
                return client
            } catch (e: Exception) {
                brute.close()
                throw if (e is IOException) e else IOException(e)
            }
        }
    }
}
