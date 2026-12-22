package fr.isara.system

import android.content.Context
import java.io.File
import uniffi.system_noyau.Noyau

/** Ouvre le noyau de System avec la clé du Keystore. `nom` ne sert qu'aux tests. */
fun ouvrirNoyau(contexte: Context, nom: String = "base"): Noyau {
    val cle = CoffreCle(contexte, nom).obtenir()
    try {
        return Noyau.ouvrir(File(contexte.noBackupFilesDir, "$nom.db").path, cle)
    } finally {
        cle.fill(0)
    }
}
