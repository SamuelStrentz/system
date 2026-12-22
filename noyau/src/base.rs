//! Base locale, entièrement chiffrée par SQLCipher.

use crate::Erreur;
use rusqlite::Connection;
use std::fmt::Write;
use zeroize::Zeroizing;

const SCHEMA: &str = "
CREATE TABLE meta(cle TEXT PRIMARY KEY, valeur BLOB NOT NULL) STRICT;
CREATE TABLE contact(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  nom TEXT NOT NULL,
  etat INTEGER NOT NULL,
  curve BLOB NOT NULL UNIQUE,
  ed BLOB NOT NULL,
  session BLOB NOT NULL,
  secret_releve BLOB NOT NULL UNIQUE,
  enveloppe_releve BLOB NOT NULL,
  secret_depot BLOB NOT NULL,
  enveloppe_depot BLOB NOT NULL,
  illisibles INTEGER NOT NULL DEFAULT 0,
  lu INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE TABLE invitation(
  secret_releve BLOB PRIMARY KEY,
  enveloppe BLOB NOT NULL,
  cle_unique BLOB NOT NULL,
  expire INTEGER NOT NULL
) STRICT;
CREATE TABLE message(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  contact INTEGER NOT NULL REFERENCES contact(id) ON DELETE CASCADE,
  envoye INTEGER NOT NULL,
  id BLOB NOT NULL,
  date INTEGER NOT NULL,
  texte TEXT NOT NULL,
  statut INTEGER NOT NULL,
  UNIQUE(contact, envoye, id)
) STRICT;
CREATE TABLE fragment(
  contact INTEGER NOT NULL REFERENCES contact(id) ON DELETE CASCADE,
  id BLOB NOT NULL,
  rang INTEGER NOT NULL,
  total INTEGER NOT NULL,
  corps BLOB NOT NULL,
  recu_le INTEGER NOT NULL,
  PRIMARY KEY(contact, id, rang)
) STRICT;
CREATE TABLE a_deposer(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  contact INTEGER NOT NULL REFERENCES contact(id) ON DELETE CASCADE,
  secret_depot BLOB NOT NULL,
  bloc BLOB NOT NULL,
  message BLOB
) STRICT;
CREATE TABLE bloc_vu(empreinte BLOB PRIMARY KEY, vu_le INTEGER NOT NULL) STRICT;
CREATE TABLE boite_a_creer(secret_releve BLOB PRIMARY KEY, secret_depot BLOB NOT NULL) STRICT;
CREATE TABLE boite_a_supprimer(secret_releve BLOB PRIMARY KEY) STRICT;
PRAGMA user_version = 1;
";

pub fn ouvrir(chemin: &str, cle: &[u8; 32]) -> Result<Connection, Erreur> {
    let mut base = Connection::open(chemin)?;
    let mut hexa = Zeroizing::new(String::with_capacity(80));
    hexa.push_str("PRAGMA key = \"x'");
    for o in cle {
        let _ = write!(hexa, "{o:02x}");
    }
    hexa.push_str("'\";");
    base.execute_batch(&hexa)?;

    // Sans SQLCipher, « PRAGMA key » serait ignoré en silence et la base resterait en clair.
    let chiffreur: Option<String> = base.query_row("PRAGMA cipher_version", [], |l| l.get(0)).ok();
    if chiffreur.is_none_or(|v| v.is_empty()) {
        return Err(Erreur::Interne("SQLCipher absent".into()));
    }
    let version: i64 = base.query_row("PRAGMA user_version", [], |l| l.get(0)).map_err(|_| Erreur::CleIncorrecte)?;
    base.execute_batch(
        "PRAGMA cipher_memory_security = ON; PRAGMA secure_delete = ON;
         PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL;",
    )?;
    match version {
        0 => {
            let t = base.transaction()?;
            t.execute_batch(SCHEMA)?;
            t.commit()?;
        }
        1 => {}
        _ => return Err(Erreur::VersionInconnue),
    }
    Ok(base)
}
