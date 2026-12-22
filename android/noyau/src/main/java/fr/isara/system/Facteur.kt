package fr.isara.system

import java.io.IOException
import uniffi.system_noyau.Erreur
import uniffi.system_noyau.Noyau
import uniffi.system_noyau.Reception

/**
 * Porte les blocs entre le noyau et le relais : un fil d'exécution dépose, l'autre relève.
 * Un bloc n'est acquitté qu'une fois enregistré, et retiré de la file qu'une fois accepté.
 */
class Facteur(private val noyau: Noyau, private val ecouteur: Ecouteur) {
    interface Ecouteur {
        /** Un statut ou une liste a changé. */
        fun changement()
        fun reception(reception: Reception)
        fun liaison(enLigne: Boolean)
    }

    private val verrou = Object()
    private val depot = Any()
    private var tournee: Tournee? = null

    @Volatile
    var enLigne = false
        private set

    fun demarrer() = synchronized(verrou) {
        if (tournee == null) tournee = Tournee().also { it.lancer() }
    }

    fun arreter() = synchronized(verrou) {
        tournee?.arreter()
        tournee = null
        signalerLiaison(false)
    }

    /** À appeler après toute action qui met un bloc en file ou change les boîtes à relever. */
    fun reveiller() = synchronized(verrou) { tournee?.reveiller() ?: Unit }

    /** Crée tout de suite les boîtes en attente, avant d'afficher un QR code. */
    fun creerBoites() {
        deposerTout()
        reveiller()
    }

    private fun signalerLiaison(etat: Boolean) {
        if (enLigne != etat) {
            enLigne = etat
            ecouteur.liaison(etat)
        }
    }

    private fun deposerTout() = synchronized(depot) {
        val relais = noyau.relais() ?: return
        fun reste() = noyau.boitesACreer().isNotEmpty() || noyau.blocsADeposer().isNotEmpty() ||
            noyau.boitesASupprimer().isNotEmpty()
        if (!reste()) return
        ClientRelais.ouvrir(relais).use { client ->
            while (reste()) {
                for (b in noyau.boitesACreer()) {
                    if (client.creer(b.secretReleve, b.secretDepot) != ClientRelais.Reponse.OK) {
                        throw IOException("le relais n'a plus de place")
                    }
                    noyau.boiteCreee(b.secretReleve)
                }
                for (b in noyau.blocsADeposer()) {
                    when (client.deposer(b.secretDepot, b.bloc)) {
                        ClientRelais.Reponse.OK -> noyau.blocDepose(b.seq)
                        ClientRelais.Reponse.INCONNUE -> noyau.blocRefuse(b.seq)
                        else -> throw IOException("la boîte du destinataire est pleine")
                    }
                    ecouteur.changement()
                }
                for (s in noyau.boitesASupprimer()) {
                    client.supprimer(s)
                    noyau.boiteSupprimee(s)
                }
            }
        }
    }

    private inner class Tournee {
        @Volatile private var actif = true
        @Volatile private var ecoute: ClientRelais? = null
        /** `null` quand aucune relève n'est en cours. */
        @Volatile private var boitesEcoutees: Set<String>? = null
        private val attente = Object()
        private var signaux = 0

        fun lancer() {
            Thread(::boucleDepot, "system-depot").apply { isDaemon = true }.start()
            Thread(::boucleReleve, "system-releve").apply { isDaemon = true }.start()
        }

        fun arreter() {
            actif = false
            reveiller()
            ecoute?.close()
        }

        fun reveiller() {
            synchronized(attente) {
                signaux++
                attente.notifyAll()
            }
            // Une nouvelle boîte n'est pas encore écoutée : la relève en cours doit repartir.
            val ecoutees = boitesEcoutees ?: return
            if (boites().keys != ecoutees) ecoute?.close()
        }

        private fun compteur() = synchronized(attente) { signaux }

        private fun patienter(depuis: Int, secondes: Long) = synchronized(attente) {
            val fin = System.nanoTime() + secondes * 1_000_000_000
            while (actif && signaux == depuis) {
                val reste = (fin - System.nanoTime()) / 1_000_000
                if (reste <= 0) break
                attente.wait(reste)
            }
        }

        private fun boites() = noyau.boitesARelever().associateBy { b -> b.joinToString("") { "%02x".format(it) } }

        private fun boucleDepot() {
            var delai = 1L
            while (actif) {
                val depuis = compteur()
                delai = try {
                    deposerTout()
                    patienter(depuis, 60)
                    1
                } catch (_: IOException) {
                    patienter(depuis, delai)
                    (delai * 2).coerceAtMost(30)
                } catch (_: Erreur) {
                    patienter(depuis, 30)
                    1
                }
            }
        }

        private fun boucleReleve() {
            var delai = 1L
            while (actif) {
                val depuis = compteur()
                try {
                    val relais = noyau.relais()
                    if (relais == null) {
                        patienter(depuis, 60)
                        continue
                    }
                    ClientRelais.ouvrir(relais).use { client ->
                        ecoute = client
                        boitesEcoutees = emptySet()
                        delai = 1
                        signalerSiActif(true)
                        while (actif) {
                            val boites = boites()
                            boitesEcoutees = boites.keys
                            val blocs = client.relever(boites.values.take(BOITES_MAX), ATTENTE)
                            if (!actif) return
                            for (b in blocs) traiter(client, b)
                        }
                    }
                } catch (_: IOException) {
                    // Fermeture voulue, pour écouter une nouvelle boîte : on repart aussitôt.
                    if (compteur() != depuis && enLigne) continue
                    signalerSiActif(false)
                    patienter(depuis, delai)
                    delai = (delai * 2).coerceAtMost(30)
                } catch (_: Erreur) {
                    // Base occupée ou pleine : rien n'a été acquitté, tout sera redonné.
                    patienter(depuis, 30)
                } finally {
                    ecoute = null
                    boitesEcoutees = null
                }
            }
        }

        private fun signalerSiActif(etat: Boolean) = synchronized(verrou) {
            if (actif) signalerLiaison(etat)
        }

        private fun traiter(client: ClientRelais, b: ClientRelais.BlocReleve) {
            val reception = try {
                noyau.recevoir(b.boite, b.bloc)
            } catch (_: Erreur.BoiteInconnue) {
                null // Contact supprimé entre-temps.
            }
            client.acquitter(b.boite, b.numero)
            if (reception != null) ecouteur.reception(reception)
            // Un accusé de réception vient peut-être d'être mis en file.
            reveiller()
        }
    }

    private companion object {
        const val ATTENTE = 50
        const val BOITES_MAX = 500
    }
}
