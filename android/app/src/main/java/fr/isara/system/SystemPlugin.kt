package fr.isara.system

import com.getcapacitor.JSArray
import com.getcapacitor.JSObject
import com.getcapacitor.Plugin
import com.getcapacitor.PluginCall
import com.getcapacitor.PluginMethod
import com.getcapacitor.annotation.CapacitorPlugin
import java.io.IOException
import java.util.concurrent.Executors
import uniffi.system_noyau.Contact
import uniffi.system_noyau.Erreur
import uniffi.system_noyau.EtatContact
import uniffi.system_noyau.Message
import uniffi.system_noyau.Noyau
import uniffi.system_noyau.Reception
import uniffi.system_noyau.Statut

/** Seul passage entre les écrans et le noyau. Aucune clé privée ne le traverse. */
@CapacitorPlugin(name = "System")
class SystemPlugin : Plugin(), Facteur.Ecouteur {
    private class Moteur(val noyau: Noyau, val facteur: Facteur)

    /** Tout passe par ce fil : ni la base ni le réseau ne touchent au fil de l'écran. */
    private val fil = Executors.newSingleThreadExecutor()
    private var moteur: Moteur? = null
    private var visible = false

    private fun moteur(): Moteur = moteur ?: ouvrirNoyau(context.applicationContext).let { n ->
        n.purger()
        Moteur(n, Facteur(n, this)).also {
            moteur = it
            if (visible) it.facteur.demarrer()
        }
    }

    override fun handleOnResume() {
        fil.execute {
            visible = true
            moteur?.facteur?.demarrer()
        }
    }

    override fun handleOnPause() {
        fil.execute {
            visible = false
            moteur?.facteur?.arreter()
        }
    }

    override fun handleOnDestroy() {
        fil.execute {
            moteur?.facteur?.arreter()
            moteur?.noyau?.close()
            moteur = null
        }
        fil.shutdown()
    }

    private fun agir(appel: PluginCall, action: Moteur.() -> JSObject?) = fil.execute {
        try {
            appel.resolve(moteur().action() ?: JSObject())
        } catch (e: IOException) {
            appel.reject("Relais injoignable. Vérifie ta connexion, puis que le relais est allumé.", "RELAIS")
        } catch (e: Erreur) {
            appel.reject(e.message, e.javaClass.simpleName)
        } catch (e: CoffreCle.CleIllisible) {
            appel.reject("La clé de ce téléphone est illisible : l'historique ne peut pas être ouvert.", "CLE")
        } catch (e: Exception) {
            appel.reject("Erreur inattendue (${e.javaClass.simpleName}).", "INTERNE")
        }
    }

    private fun PluginCall.texte(nom: String): String = data.optString(nom)
    private fun PluginCall.contact(): Long = data.optLong("contact")
    private fun objet(vararg champs: Pair<String, Any?>) = JSObject().apply {
        champs.forEach { (cle, valeur) -> put(cle, valeur) }
    }

    @PluginMethod
    fun etat(appel: PluginCall) = agir(appel) {
        objet(
            "nom" to noyau.nom(), "relais" to noyau.relais()?.adresse,
            "enLigne" to facteur.enLigne, "version" to BuildConfig.VERSION_NAME,
        )
    }

    @PluginMethod
    fun definirNom(appel: PluginCall) = agir(appel) {
        noyau.definirNom(appel.texte("nom"))
        null
    }

    /** N'enregistre le relais qu'après une connexion réussie. */
    @PluginMethod
    fun definirRelais(appel: PluginCall) = agir(appel) {
        val relais = noyau.lireCodeRelais(appel.texte("code"))
        ClientRelais.ouvrir(relais).close()
        noyau.definirRelais(relais)
        facteur.arreter()
        if (visible) facteur.demarrer()
        null
    }

    @PluginMethod
    fun contacts(appel: PluginCall) = agir(appel) {
        objet("contacts" to JSArray(noyau.contacts().map(::enJson)))
    }

    @PluginMethod
    fun messages(appel: PluginCall) = agir(appel) {
        val avant = appel.data.optLong("avant").takeIf { it > 0 }
        objet("messages" to JSArray(noyau.messages(appel.contact(), avant, 50u).map(::enJson)))
    }

    @PluginMethod
    fun envoyer(appel: PluginCall) = agir(appel) {
        noyau.envoyerTexte(appel.contact(), appel.texte("texte"))
        facteur.reveiller()
        null
    }

    @PluginMethod
    fun marquerLu(appel: PluginCall) = agir(appel) {
        noyau.marquerLu(appel.contact())
        null
    }

    @PluginMethod
    fun supprimer(appel: PluginCall) = agir(appel) {
        noyau.supprimerContact(appel.contact())
        facteur.reveiller()
        null
    }

    /** Le QR code n'est rendu que lorsque la boîte existe sur le relais. */
    @PluginMethod
    fun inviter(appel: PluginCall) = agir(appel) {
        val qr = noyau.creerInvitation()
        facteur.creerBoites()
        objet("qr" to qr)
    }

    @PluginMethod
    fun accepter(appel: PluginCall) = agir(appel) {
        val contact = noyau.accepterInvitation(appel.texte("qr"))
        if (visible) facteur.demarrer()
        facteur.reveiller()
        objet("contact" to contact)
    }

    @PluginMethod
    fun confirmation(appel: PluginCall) = agir(appel) { objet("qr" to noyau.qrConfirmation()) }

    @PluginMethod
    fun confirmer(appel: PluginCall) = agir(appel) {
        try {
            noyau.confirmerContact(appel.contact(), appel.texte("qr"))
        } finally {
            facteur.reveiller()
        }
        null
    }

    private fun enJson(c: Contact) = objet(
        "id" to c.id, "nom" to c.nom, "nonLus" to c.nonLus, "illisibles" to c.blocsIllisibles,
        "etat" to when (c.etat) {
            EtatContact.A_SCANNER -> "aScanner"
            EtatContact.EN_ATTENTE -> "enAttente"
            EtatContact.VERIFIE -> "verifie"
        },
        "dernier" to c.dernier?.let(::enJson),
    )

    private fun enJson(m: Message) = objet(
        "seq" to m.seq, "envoye" to m.envoye, "date" to m.date.toLong(), "texte" to m.texte,
        "statut" to when (m.statut) {
            Statut.EN_FILE -> "en file"
            Statut.ENVOYE -> "envoyé"
            Statut.RECU -> "reçu"
            Statut.NON_REMIS -> "non remis"
        },
    )

    override fun changement() = notifyListeners("changement", JSObject())

    override fun liaison(enLigne: Boolean) = notifyListeners("liaison", objet("enLigne" to enLigne))

    override fun reception(reception: Reception) {
        val evenement = when (reception) {
            is Reception.ContactAScanner -> objet("genre" to "aScanner", "contact" to reception.contact)
            is Reception.ContactVerifie -> objet("genre" to "verifie", "contact" to reception.contact)
            is Reception.Illisible -> objet("genre" to "illisible", "contact" to reception.contact)
            else -> return changement()
        }
        notifyListeners("reception", evenement)
    }
}
