//! Noyau de System : identité, sessions chiffrées, file d'envoi et réception.
//!
//! Il ne parle jamais au réseau. L'appli dépose les blocs qu'il prépare et lui
//! remet ceux qu'elle relève. Règles d'emploi, dans cet ordre :
//! 1. créer les boîtes de `boites_a_creer` avant de déposer ou d'afficher un QR code ;
//! 2. déposer `blocs_a_deposer` dans l'ordre, puis appeler `bloc_depose` ;
//!    ou `bloc_refuse` si le relais ne connaît pas la boîte ;
//! 3. n'acquitter un bloc auprès du relais que si `recevoir` n'a pas rendu d'erreur.

mod base;
mod contenu;
mod enveloppe;
mod invitation;
mod octets;
#[cfg(test)]
mod tests;

use contenu::{Contenu, Genre, CORPS_MAX, FRAGMENTS_MAX};
use invitation::{Invitation, Presentation};
use octets::alea;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use sha2::{Digest, Sha256};
use std::sync::{Mutex, MutexGuard};
use subtle::ConstantTimeEq;
use vodozemac::{
    olm::{Account, OlmMessage, Session, SessionConfig},
    Curve25519PublicKey, Ed25519PublicKey,
};
use zeroize::Zeroizing;

uniffi::setup_scaffolding!();

const MINUTE: u64 = 60_000;
const JOUR: u64 = 24 * 60 * MINUTE;
const VALIDITE_INVITATION: u64 = 10 * MINUTE;
/// Délai laissé au premier message pour arriver après un scan de dernière minute.
const MARGE_INVITATION: u64 = 2 * MINUTE;
/// Le relais garde un bloc 30 jours : au-delà de 40, il ne peut plus revenir.
const MEMOIRE_BLOCS: u64 = 40 * JOUR;
const NOM_MAX: usize = 40;
pub const TEXTE_MAX: usize = 100_000;
const FRAGMENTS_EN_ATTENTE_MAX: i64 = 256;

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum Erreur {
    #[error("clé de base incorrecte ou base abîmée")]
    CleIncorrecte,
    #[error("base créée par une version plus récente de System")]
    VersionInconnue,
    #[error("profil incomplet : nom ou relais manquant")]
    ProfilIncomplet,
    #[error("nom vide ou trop long")]
    NomInvalide,
    #[error("réglages du relais invalides")]
    RelaisInvalide,
    #[error("ce QR code n'est pas valide")]
    QrInvalide,
    #[error("ce QR code a expiré")]
    QrExpire,
    #[error("ce QR code est le tien")]
    QrPersonnel,
    #[error("cette personne utilise un autre relais")]
    RelaisDifferent,
    #[error("ce contact existe déjà")]
    ContactExistant,
    #[error("contact inconnu")]
    ContactInconnu,
    #[error("contact pas encore vérifié")]
    NonVerifie,
    #[error("les clés ne correspondent pas : contact supprimé")]
    EmpreinteDifferente,
    #[error("message vide ou trop long")]
    TexteInvalide,
    #[error("champ trop long")]
    ChampTropLong,
    #[error("boîte inconnue")]
    BoiteInconnue,
    #[error("base locale : {0}")]
    Base(String),
    #[error("erreur interne : {0}")]
    Interne(String),
}

impl From<rusqlite::Error> for Erreur {
    fn from(e: rusqlite::Error) -> Self {
        Erreur::Base(e.to_string())
    }
}
impl From<serde_json::Error> for Erreur {
    fn from(_: serde_json::Error) -> Self {
        Erreur::Interne("état de chiffrement illisible".into())
    }
}

type Res<T> = Result<T, Erreur>;

#[derive(Clone, PartialEq, Eq, Debug, uniffi::Record)]
pub struct Relais {
    pub adresse: String,
    pub empreinte_certificat: Vec<u8>,
    pub jeton: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, uniffi::Enum)]
pub enum EtatContact {
    /// Il s'est présenté : il reste à scanner son QR code de confirmation.
    AScanner,
    /// Ses clés sont vérifiées : il doit encore scanner notre confirmation.
    EnAttente,
    Verifie,
}

#[derive(Clone, PartialEq, Eq, Debug, uniffi::Record)]
pub struct Contact {
    pub id: i64,
    pub nom: String,
    pub etat: EtatContact,
    pub blocs_illisibles: i64,
    pub non_lus: i64,
    pub dernier: Option<Message>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, uniffi::Enum)]
pub enum Statut {
    EnFile,
    Envoye,
    Recu,
    /// Le destinataire a supprimé la conversation, ou l'invitation avait expiré.
    NonRemis,
}

#[derive(Clone, PartialEq, Eq, Debug, uniffi::Record)]
pub struct Message {
    pub seq: i64,
    pub envoye: bool,
    pub date: u64,
    pub texte: String,
    pub statut: Statut,
}

#[derive(Clone, uniffi::Record)]
pub struct Boite {
    pub secret_releve: Vec<u8>,
    pub secret_depot: Vec<u8>,
}

#[derive(Clone, uniffi::Record)]
pub struct BlocADeposer {
    pub seq: i64,
    pub secret_depot: Vec<u8>,
    pub bloc: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq, Debug, uniffi::Enum)]
pub enum Reception {
    MessageRecu {
        contact: i64,
    },
    /// Morceau d'un long texte, encore incomplet.
    Partiel {
        contact: i64,
    },
    AccuseRecu {
        contact: i64,
    },
    /// La personne invitée s'est présentée : afficher l'étape du second scan.
    ContactAScanner {
        contact: i64,
    },
    ContactVerifie {
        contact: i64,
    },
    /// Bloc déjà traité : l'acquitter à nouveau suffit.
    DejaVu,
    /// À signaler à l'écran. `contact` est absent si le bloc visait une invitation.
    Illisible {
        contact: Option<i64>,
    },
}

#[derive(uniffi::Object)]
pub struct Noyau {
    base: Mutex<Connection>,
    #[cfg(test)]
    decalage: std::sync::atomic::AtomicU64,
}

/// Contact tel que stocké, avec ses secrets.
struct Fiche {
    etat: i64,
    session: Zeroizing<Vec<u8>>,
    secret_depot: Vec<u8>,
    enveloppe_depot: [u8; 32],
    enveloppe_releve: [u8; 32],
}

const A_SCANNER: i64 = 0;
const EN_ATTENTE: i64 = 1;
const VERIFIE: i64 = 2;

#[uniffi::export]
impl Noyau {
    /// Ouvre la base, ou la crée au premier lancement. `cle` : 32 octets venus du Keystore.
    #[uniffi::constructor]
    pub fn ouvrir(chemin: String, cle: Vec<u8>) -> Res<Self> {
        let cle = Zeroizing::new(cle);
        let cle: Zeroizing<[u8; 32]> = Zeroizing::new(cle.as_slice().try_into().map_err(|_| Erreur::CleIncorrecte)?);
        let mut base = base::ouvrir(&chemin, &cle)?;
        let t = base.transaction()?;
        if lire_meta(&t, "compte")?.is_none() {
            ecrire_compte(&t, &Account::new())?;
        }
        t.commit()?;
        Ok(Self {
            base: Mutex::new(base),
            #[cfg(test)]
            decalage: Default::default(),
        })
    }

    pub fn definir_nom(&self, nom: String) -> Res<()> {
        let nom = nom_valide(&nom).ok_or(Erreur::NomInvalide)?;
        ecrire_meta(&self.base(), "nom", nom.as_bytes())
    }

    pub fn nom(&self) -> Res<Option<String>> {
        lire_nom(&self.base())
    }

    pub fn definir_relais(&self, relais: Relais) -> Res<()> {
        verifier_relais(&relais).ok_or(Erreur::RelaisInvalide)?;
        ecrire_relais(&self.base(), &relais)
    }

    /// Lit un code « SYSTEM1R:… » sans l'enregistrer : l'appli teste d'abord la connexion.
    pub fn lire_code_relais(&self, code: String) -> Res<Relais> {
        let r = invitation::decoder_relais(code.trim()).ok_or(Erreur::RelaisInvalide)?;
        verifier_relais(&r).ok_or(Erreur::RelaisInvalide)?;
        Ok(r)
    }

    pub fn relais(&self) -> Res<Option<Relais>> {
        lire_relais(&self.base())
    }

    // --- Ajout d'un contact -------------------------------------------------

    /// Étape 1 : contenu du QR code d'invitation, valable 10 minutes et une seule fois.
    pub fn creer_invitation(&self) -> Res<String> {
        let maintenant = self.maintenant()?;
        let mut base = self.base();
        let t = base.transaction()?;
        let nom = lire_nom(&t)?.ok_or(Erreur::ProfilIncomplet)?;
        let relais = lire_relais(&t)?.ok_or(Erreur::ProfilIncomplet)?;
        // Une seule invitation à la fois : la précédente cesse aussitôt d'être valable.
        retirer_invitations(&t, u64::MAX)?;

        let mut compte = lire_compte(&t)?;
        let cle_unique = *compte
            .generate_one_time_keys(1)
            .created
            .first()
            .ok_or_else(|| Erreur::Interne("clé à usage unique".into()))?;
        compte.mark_keys_as_published();
        ecrire_compte(&t, &compte)?;

        let (secret_releve, secret_depot, enveloppe) = nouvelle_boite(&t)?;
        let expire = maintenant + VALIDITE_INVITATION;
        t.execute(
            "INSERT INTO invitation(secret_releve, enveloppe, cle_unique, expire) VALUES(?,?,?,?)",
            params![secret_releve, enveloppe, cle_unique.to_bytes(), expire as i64],
        )?;
        let qr = Invitation {
            expire,
            relais,
            nom,
            secret_depot,
            enveloppe,
            curve: compte.curve25519_key().to_bytes(),
            ed: *compte.ed25519_key().as_bytes(),
            cle_unique: cle_unique.to_bytes(),
        }
        .encoder()?;
        t.commit()?;
        Ok(qr)
    }

    /// Étape 2 : après avoir scanné l'invitation. Rend le contact, dont les clés sont sûres.
    pub fn accepter_invitation(&self, qr: String) -> Res<i64> {
        let maintenant = self.maintenant()?;
        let i = Invitation::decoder(qr.trim()).ok_or(Erreur::QrInvalide)?;
        let nom_contact = nom_valide(&i.nom).ok_or(Erreur::QrInvalide)?;
        verifier_relais(&i.relais).ok_or(Erreur::QrInvalide)?;
        Ed25519PublicKey::from_slice(&i.ed).map_err(|_| Erreur::QrInvalide)?;
        if maintenant > i.expire {
            return Err(Erreur::QrExpire);
        }
        let mut base = self.base();
        let t = base.transaction()?;
        let nom = lire_nom(&t)?.ok_or(Erreur::ProfilIncomplet)?;
        match lire_relais(&t)? {
            None => ecrire_relais(&t, &i.relais)?,
            Some(r) if r != i.relais => return Err(Erreur::RelaisDifferent),
            Some(_) => {}
        }
        let compte = lire_compte(&t)?;
        if compte.curve25519_key().to_bytes() == i.curve {
            return Err(Erreur::QrPersonnel);
        }
        if !place_libre(&t, &i.curve)? {
            return Err(Erreur::ContactExistant);
        }
        // vodozemac refuse ici les clés nulles ou dégénérées.
        let session = compte
            .create_outbound_session(
                SessionConfig::version_1(),
                Curve25519PublicKey::from_bytes(i.curve),
                Curve25519PublicKey::from_bytes(i.cle_unique),
            )
            .map_err(|_| Erreur::QrInvalide)?;
        let (secret_releve, secret_depot, enveloppe) = nouvelle_boite(&t)?;
        let id = inserer_contact(
            &t,
            &nom_contact,
            EN_ATTENTE,
            &i.curve,
            &i.ed,
            &session,
            (&secret_releve, &enveloppe),
            (&i.secret_depot, &i.enveloppe),
        )?;
        let corps = Presentation { ed: *compte.ed25519_key().as_bytes(), secret_depot, enveloppe, nom }.encoder()?;
        mettre_en_file(&t, id, &[Contenu::simple(Genre::Presentation, maintenant, corps)?], None)?;
        t.commit()?;
        Ok(id)
    }

    /// Étape 3, côté invité : contenu du QR code de confirmation.
    pub fn qr_confirmation(&self) -> Res<String> {
        let compte = lire_compte(&self.base())?;
        Ok(invitation::encoder_confirmation(&invitation::empreinte(
            &compte.curve25519_key().to_bytes(),
            compte.ed25519_key().as_bytes(),
        )))
    }

    /// Étape 3, côté invitant : après avoir scanné la confirmation.
    /// Si les clés diffèrent, quelqu'un s'est interposé : le contact est supprimé.
    pub fn confirmer_contact(&self, contact: i64, qr: String) -> Res<()> {
        let lue = invitation::decoder_confirmation(qr.trim()).ok_or(Erreur::QrInvalide)?;
        let maintenant = self.maintenant()?;
        let mut base = self.base();
        let t = base.transaction()?;
        let (curve, ed, etat): ([u8; 32], [u8; 32], i64) = t
            .query_row("SELECT curve, ed, etat FROM contact WHERE id=?", [contact], |l| {
                Ok((l.get(0)?, l.get(1)?, l.get(2)?))
            })
            .optional()?
            .ok_or(Erreur::ContactInconnu)?;
        if etat != A_SCANNER {
            return Ok(());
        }
        if !bool::from(invitation::empreinte(&curve, &ed).ct_eq(&lue)) {
            effacer_contact(&t, contact)?;
            t.commit()?;
            return Err(Erreur::EmpreinteDifferente);
        }
        t.execute("UPDATE contact SET etat=? WHERE id=?", [VERIFIE, contact])?;
        mettre_en_file(&t, contact, &[Contenu::simple(Genre::Bienvenue, maintenant, vec![])?], None)?;
        t.commit()?;
        Ok(())
    }

    pub fn supprimer_contact(&self, contact: i64) -> Res<()> {
        let mut base = self.base();
        let t = base.transaction()?;
        effacer_contact(&t, contact)?;
        t.commit()?;
        Ok(())
    }

    pub fn contacts(&self) -> Res<Vec<Contact>> {
        let base = self.base();
        let mut r = base.prepare(
            "SELECT c.id, c.nom, c.etat, c.illisibles,
               (SELECT count(*) FROM message n WHERE n.contact=c.id AND n.envoye=0 AND n.seq>c.lu),
               m.seq, m.envoye, m.date, m.texte, m.statut
             FROM contact c
             LEFT JOIN message m ON m.seq=(SELECT max(seq) FROM message WHERE contact=c.id)
             ORDER BY m.seq DESC NULLS FIRST, c.nom COLLATE NOCASE",
        )?;
        let v = r.query_map([], |l| {
            Ok(Contact {
                id: l.get(0)?,
                nom: l.get(1)?,
                etat: match l.get(2)? {
                    A_SCANNER => EtatContact::AScanner,
                    EN_ATTENTE => EtatContact::EnAttente,
                    _ => EtatContact::Verifie,
                },
                blocs_illisibles: l.get(3)?,
                non_lus: l.get(4)?,
                dernier: l.get::<_, Option<i64>>(5)?.map(|_| message(l, 5)).transpose()?,
            })
        })?;
        Ok(v.collect::<Result<_, _>>()?)
    }

    pub fn marquer_lu(&self, contact: i64) -> Res<()> {
        self.base().execute(
            "UPDATE contact SET lu=coalesce((SELECT max(seq) FROM message WHERE contact=?1),0) WHERE id=?1",
            [contact],
        )?;
        Ok(())
    }

    // --- Conversation -------------------------------------------------------

    /// Chiffre le texte et le met en file. Rend le numéro du message.
    pub fn envoyer_texte(&self, contact: i64, texte: String) -> Res<i64> {
        if texte.trim().is_empty() || texte.len() > TEXTE_MAX {
            return Err(Erreur::TexteInvalide);
        }
        let date = self.maintenant()?;
        let mut base = self.base();
        let t = base.transaction()?;
        if fiche(&t, contact)?.etat != VERIFIE {
            return Err(Erreur::NonVerifie);
        }
        let id = alea::<16>()?;
        let morceaux: Vec<_> = texte.as_bytes().chunks(CORPS_MAX).collect();
        let total = morceaux.len() as u16;
        debug_assert!(total <= FRAGMENTS_MAX);
        let contenus: Vec<_> = morceaux
            .into_iter()
            .enumerate()
            .map(|(i, m)| Contenu {
                id,
                date,
                genre: Genre::Texte,
                conversation: [0; 16],
                index: i as u16,
                total,
                corps: m.to_vec(),
            })
            .collect();
        t.execute(
            "INSERT INTO message(contact, envoye, id, date, texte, statut) VALUES(?,1,?,?,?,0)",
            params![contact, id, date as i64, texte],
        )?;
        let seq = t.last_insert_rowid();
        mettre_en_file(&t, contact, &contenus, Some(&id))?;
        t.commit()?;
        Ok(seq)
    }

    /// Les `limite` derniers messages avant `avant` (ou les plus récents), du plus ancien au plus récent.
    pub fn messages(&self, contact: i64, avant: Option<i64>, limite: u32) -> Res<Vec<Message>> {
        let base = self.base();
        let mut r = base.prepare(
            "SELECT seq, envoye, date, texte, statut FROM message
             WHERE contact=? AND seq<? ORDER BY seq DESC LIMIT ?",
        )?;
        let v = r.query_map(params![contact, avant.unwrap_or(i64::MAX), limite], |l| message(l, 0))?;
        let mut v: Vec<_> = v.collect::<Result<_, _>>()?;
        v.reverse();
        Ok(v)
    }

    // --- Échanges avec le relais --------------------------------------------

    pub fn boites_a_creer(&self) -> Res<Vec<Boite>> {
        let base = self.base();
        let mut r = base.prepare("SELECT secret_releve, secret_depot FROM boite_a_creer ORDER BY rowid")?;
        let v = r.query_map([], |l| Ok(Boite { secret_releve: l.get(0)?, secret_depot: l.get(1)? }))?;
        Ok(v.collect::<Result<_, _>>()?)
    }

    pub fn boite_creee(&self, secret_releve: Vec<u8>) -> Res<()> {
        self.base().execute("DELETE FROM boite_a_creer WHERE secret_releve=?", [secret_releve])?;
        Ok(())
    }

    pub fn boites_a_supprimer(&self) -> Res<Vec<Vec<u8>>> {
        liste_secrets(&self.base(), "SELECT secret_releve FROM boite_a_supprimer")
    }

    pub fn boite_supprimee(&self, secret_releve: Vec<u8>) -> Res<()> {
        self.base().execute("DELETE FROM boite_a_supprimer WHERE secret_releve=?", [secret_releve])?;
        Ok(())
    }

    pub fn boites_a_relever(&self) -> Res<Vec<Vec<u8>>> {
        liste_secrets(&self.base(), "SELECT secret_releve FROM contact UNION ALL SELECT secret_releve FROM invitation")
    }

    /// Un échec réseau se règle en redéposant le même bloc : il n'est jamais rechiffré.
    pub fn blocs_a_deposer(&self) -> Res<Vec<BlocADeposer>> {
        let base = self.base();
        let mut r = base.prepare("SELECT seq, secret_depot, bloc FROM a_deposer ORDER BY seq LIMIT 100")?;
        let v = r.query_map([], |l| Ok(BlocADeposer { seq: l.get(0)?, secret_depot: l.get(1)?, bloc: l.get(2)? }))?;
        Ok(v.collect::<Result<_, _>>()?)
    }

    /// Le relais a accepté le bloc. Le message passe à « envoyé » avec son dernier bloc.
    pub fn bloc_depose(&self, seq: i64) -> Res<()> {
        let mut base = self.base();
        let t = base.transaction()?;
        let trouve: Option<(i64, Option<Vec<u8>>)> = t
            .query_row("DELETE FROM a_deposer WHERE seq=? RETURNING contact, message", [seq], |l| {
                Ok((l.get(0)?, l.get(1)?))
            })
            .optional()?;
        if let Some((contact, Some(message))) = trouve {
            t.execute(
                "UPDATE message SET statut=1 WHERE contact=?1 AND envoye=1 AND id=?2 AND statut=0
                 AND NOT EXISTS(SELECT 1 FROM a_deposer WHERE contact=?1 AND message=?2)",
                params![contact, message],
            )?;
        }
        t.commit()?;
        Ok(())
    }

    /// Le relais ne connaît pas (ou plus) la boîte visée : inutile de réessayer.
    pub fn bloc_refuse(&self, seq: i64) -> Res<()> {
        let mut base = self.base();
        let t = base.transaction()?;
        t.execute(
            "UPDATE message SET statut=3 WHERE envoye=1 AND (contact, id) IN
             (SELECT contact, message FROM a_deposer WHERE seq=? AND message IS NOT NULL)",
            [seq],
        )?;
        t.execute("DELETE FROM a_deposer WHERE seq=?", [seq])?;
        t.commit()?;
        Ok(())
    }

    /// Traite un bloc relevé. Message, état de session et accusé sont écrits dans une
    /// seule transaction : en cas d'erreur rien n'a changé et le bloc peut être rejoué.
    pub fn recevoir(&self, secret_releve: Vec<u8>, bloc: Vec<u8>) -> Res<Reception> {
        let maintenant = self.maintenant()?;
        let mut base = self.base();
        let t = base.transaction()?;
        let contact: Option<i64> =
            t.query_row("SELECT id FROM contact WHERE secret_releve=?", [&secret_releve], |l| l.get(0)).optional()?;
        let vu = Sha256::new().chain_update(&secret_releve).chain_update(&bloc).finalize().to_vec();
        let neuf = t.execute("INSERT OR IGNORE INTO bloc_vu VALUES(?,?)", params![vu, maintenant as i64])? == 1;
        if !neuf {
            return Ok(Reception::DejaVu);
        }
        let resultat = match contact {
            Some(id) => recevoir_contact(&t, id, &bloc, maintenant)?,
            None => recevoir_invitation(&t, &secret_releve, &bloc, maintenant)?,
        };
        let reception = match resultat {
            Some(r) => r,
            None => {
                if let Some(id) = contact {
                    t.execute("UPDATE contact SET illisibles=illisibles+1 WHERE id=?", [id])?;
                }
                Reception::Illisible { contact }
            }
        };
        t.commit()?;
        Ok(reception)
    }

    /// Ménage à lancer à chaque démarrage : invitations expirées et vieilles traces.
    pub fn purger(&self) -> Res<()> {
        let maintenant = self.maintenant()?;
        let vieux = maintenant.saturating_sub(MEMOIRE_BLOCS) as i64;
        let mut base = self.base();
        let t = base.transaction()?;
        retirer_invitations(&t, maintenant.saturating_sub(MARGE_INVITATION))?;
        t.execute("DELETE FROM bloc_vu WHERE vu_le<?", [vieux])?;
        t.execute("DELETE FROM fragment WHERE recu_le<?", [vieux])?;
        t.commit()?;
        Ok(())
    }
}

impl Noyau {
    fn base(&self) -> MutexGuard<'_, Connection> {
        // Une transaction interrompue par une panique est annulée par SQLite.
        self.base.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn maintenant(&self) -> Res<u64> {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Erreur::Interne("horloge du téléphone".into()))?
            .as_millis() as u64;
        #[cfg(test)]
        let t = t + self.decalage.load(std::sync::atomic::Ordering::Relaxed);
        Ok(t)
    }
}

fn message(l: &rusqlite::Row, i: usize) -> rusqlite::Result<Message> {
    Ok(Message {
        seq: l.get(i)?,
        envoye: l.get(i + 1)?,
        date: l.get::<_, i64>(i + 2)? as u64,
        texte: l.get(i + 3)?,
        statut: match l.get::<_, i64>(i + 4)? {
            0 => Statut::EnFile,
            1 => Statut::Envoye,
            2 => Statut::Recu,
            _ => Statut::NonRemis,
        },
    })
}

// --- Réception ---------------------------------------------------------------

/// `None` : bloc illisible ou refusé. L'état de session n'est alors pas modifié.
fn recevoir_contact(t: &Transaction, id: i64, bloc: &[u8], maintenant: u64) -> Res<Option<Reception>> {
    let f = fiche(t, id)?;
    let Some(message) = enveloppe::ouvrir(&f.enveloppe_releve, bloc) else { return Ok(None) };
    let mut session = Session::from_pickle(serde_json::from_slice(&f.session)?);
    let Ok(clair) = session.decrypt(&message) else { return Ok(None) };
    let clair = Zeroizing::new(clair);
    // Tant que le second scan n'a pas eu lieu, rien n'est accepté de ce contact.
    if f.etat == A_SCANNER {
        return Ok(None);
    }
    let Some(c) = Contenu::decoder(&clair) else { return Ok(None) };
    if c.conversation != [0; 16] || c.genre == Genre::Presentation {
        return Ok(None);
    }
    ecrire_session(t, id, &session)?;
    // Seul un contact qui nous a confirmés peut nous écrire.
    let vient_de_confirmer = f.etat == EN_ATTENTE;
    if vient_de_confirmer {
        t.execute("UPDATE contact SET etat=? WHERE id=?", [VERIFIE, id])?;
    }
    match c.genre {
        Genre::Texte => recevoir_texte(t, id, c, maintenant),
        Genre::Accuse => {
            t.execute("UPDATE message SET statut=2 WHERE contact=? AND envoye=1 AND id=?", params![id, c.corps])?;
            Ok(Some(Reception::AccuseRecu { contact: id }))
        }
        Genre::Bienvenue => Ok(Some(Reception::ContactVerifie { contact: id })),
        Genre::Presentation => Ok(None),
    }
}

fn recevoir_texte(t: &Transaction, contact: i64, c: Contenu, maintenant: u64) -> Res<Option<Reception>> {
    let deja: bool = t.query_row(
        "SELECT EXISTS(SELECT 1 FROM message WHERE contact=? AND envoye=0 AND id=?)",
        params![contact, c.id],
        |l| l.get(0),
    )?;
    if deja {
        return Ok(Some(Reception::DejaVu));
    }
    let en_attente: i64 = t.query_row("SELECT count(*) FROM fragment WHERE contact=?", [contact], |l| l.get(0))?;
    let autre_total: bool = t.query_row(
        "SELECT EXISTS(SELECT 1 FROM fragment WHERE contact=? AND id=? AND total<>?)",
        params![contact, c.id, c.total],
        |l| l.get(0),
    )?;
    if autre_total || en_attente >= FRAGMENTS_EN_ATTENTE_MAX {
        return Ok(None);
    }
    t.execute(
        "INSERT OR IGNORE INTO fragment(contact, id, rang, total, corps, recu_le) VALUES(?,?,?,?,?,?)",
        params![contact, c.id, c.index, c.total, c.corps, maintenant as i64],
    )?;
    let mut r = t.prepare("SELECT corps FROM fragment WHERE contact=? AND id=? ORDER BY rang")?;
    let morceaux: Vec<Vec<u8>> = r.query_map(params![contact, c.id], |l| l.get(0))?.collect::<Result<_, _>>()?;
    if morceaux.len() < c.total as usize {
        return Ok(Some(Reception::Partiel { contact }));
    }
    t.execute("DELETE FROM fragment WHERE contact=? AND id=?", params![contact, c.id])?;
    let Ok(texte) = String::from_utf8(morceaux.concat()) else { return Ok(None) };
    // Une horloge en avance chez l'autre ne doit pas dater un message dans le futur.
    let date = c.date.min(maintenant) as i64;
    t.execute(
        "INSERT INTO message(contact, envoye, id, date, texte, statut) VALUES(?,0,?,?,?,2)",
        params![contact, c.id, date, texte],
    )?;
    mettre_en_file(t, contact, &[Contenu::simple(Genre::Accuse, maintenant, c.id.to_vec())?], None)?;
    Ok(Some(Reception::MessageRecu { contact }))
}

fn recevoir_invitation(t: &Transaction, secret: &[u8], bloc: &[u8], maintenant: u64) -> Res<Option<Reception>> {
    let (cle_env, cle_unique, expire): ([u8; 32], [u8; 32], i64) = t
        .query_row("SELECT enveloppe, cle_unique, expire FROM invitation WHERE secret_releve=?", [secret], |l| {
            Ok((l.get(0)?, l.get(1)?, l.get(2)?))
        })
        .optional()?
        .ok_or(Erreur::BoiteInconnue)?;
    if maintenant > expire as u64 + MARGE_INVITATION {
        return Ok(None);
    }
    let Some(OlmMessage::PreKey(premier)) = enveloppe::ouvrir(&cle_env, bloc) else { return Ok(None) };
    let curve = premier.identity_key();
    if premier.one_time_key().to_bytes() != cle_unique {
        return Ok(None);
    }
    let mut compte = lire_compte(t)?;
    if compte.curve25519_key() == curve {
        return Ok(None);
    }
    let Ok(entree) = compte.create_inbound_session(SessionConfig::version_1(), curve, &premier) else {
        return Ok(None);
    };
    let clair = Zeroizing::new(entree.plaintext);
    let Some(c) = Contenu::decoder(&clair).filter(|c| c.genre == Genre::Presentation) else { return Ok(None) };
    let Some(p) = Presentation::decoder(&c.corps) else { return Ok(None) };
    let Some(nom) = nom_valide(&p.nom) else { return Ok(None) };
    if Ed25519PublicKey::from_slice(&p.ed).is_err() {
        return Ok(None);
    }
    if !place_libre(t, curve.as_bytes())? {
        return Ok(None);
    }
    // La clé à usage unique est consommée et la boîte devient celle du contact.
    ecrire_compte(t, &compte)?;
    t.execute("DELETE FROM invitation WHERE secret_releve=?", [secret])?;
    let secret: [u8; 32] = secret.try_into().map_err(|_| Erreur::BoiteInconnue)?;
    let id = inserer_contact(
        t,
        &nom,
        A_SCANNER,
        curve.as_bytes(),
        &p.ed,
        &entree.session,
        (&secret, &cle_env),
        (&p.secret_depot, &p.enveloppe),
    )?;
    Ok(Some(Reception::ContactAScanner { contact: id }))
}

// --- Envoi -------------------------------------------------------------------

fn mettre_en_file(t: &Transaction, contact: i64, contenus: &[Contenu], message: Option<&[u8; 16]>) -> Res<()> {
    let f = fiche(t, contact)?;
    let mut session = Session::from_pickle(serde_json::from_slice(&f.session)?);
    for c in contenus {
        let clair = Zeroizing::new(c.encoder()?);
        let olm = session.encrypt(&*clair).map_err(|e| Erreur::Interne(e.to_string()))?;
        let bloc = enveloppe::sceller(&f.enveloppe_depot, olm)?;
        t.execute(
            "INSERT INTO a_deposer(contact, secret_depot, bloc, message) VALUES(?,?,?,?)",
            params![contact, f.secret_depot, bloc, message],
        )?;
    }
    ecrire_session(t, contact, &session)
}

// --- Accès à la base -----------------------------------------------------------

fn fiche(c: &Connection, id: i64) -> Res<Fiche> {
    c.query_row(
        "SELECT etat, session, secret_depot, enveloppe_depot, enveloppe_releve FROM contact WHERE id=?",
        [id],
        |l| {
            Ok(Fiche {
                etat: l.get(0)?,
                session: Zeroizing::new(l.get(1)?),
                secret_depot: l.get(2)?,
                enveloppe_depot: l.get(3)?,
                enveloppe_releve: l.get(4)?,
            })
        },
    )
    .optional()?
    .ok_or(Erreur::ContactInconnu)
}

#[allow(clippy::too_many_arguments)]
fn inserer_contact(
    t: &Transaction,
    nom: &str,
    etat: i64,
    curve: &[u8; 32],
    ed: &[u8; 32],
    session: &Session,
    releve: (&[u8; 32], &[u8; 32]),
    depot: (&[u8; 32], &[u8; 32]),
) -> Res<i64> {
    let session = Zeroizing::new(serde_json::to_vec(&session.pickle())?);
    t.execute(
        "INSERT INTO contact(nom, etat, curve, ed, session, secret_releve, enveloppe_releve, secret_depot, enveloppe_depot)
         VALUES(?,?,?,?,?,?,?,?,?)",
        params![nom, etat, curve, ed, *session, releve.0, releve.1, depot.0, depot.1],
    )?;
    Ok(t.last_insert_rowid())
}

fn effacer_contact(t: &Transaction, id: i64) -> Res<()> {
    oublier_boite(t, "SELECT secret_releve FROM contact WHERE id=?", id)?;
    t.execute("DELETE FROM contact WHERE id=?", [id])?;
    Ok(())
}

/// Annule les invitations dont l'expiration est antérieure à `limite`, avec leur clé.
fn retirer_invitations(t: &Transaction, limite: u64) -> Res<()> {
    let limite = i64::try_from(limite).unwrap_or(i64::MAX);
    let cles: Vec<[u8; 32]> = {
        let mut r = t.prepare("SELECT cle_unique FROM invitation WHERE expire<?")?;
        let v = r.query_map([limite], |l| l.get(0))?.collect::<Result<_, _>>()?;
        v
    };
    if cles.is_empty() {
        return Ok(());
    }
    let mut compte = lire_compte(t)?;
    for c in cles {
        compte.remove_one_time_key(Curve25519PublicKey::from_bytes(c));
    }
    ecrire_compte(t, &compte)?;
    oublier_boite(t, "SELECT secret_releve FROM invitation WHERE expire<?", limite)?;
    t.execute("DELETE FROM invitation WHERE expire<?", [limite])?;
    Ok(())
}

/// Une boîte jamais créée est simplement oubliée ; les autres sont à supprimer du relais.
fn oublier_boite(t: &Transaction, selection: &str, parametre: i64) -> Res<()> {
    t.execute(
        &format!(
            "INSERT OR IGNORE INTO boite_a_supprimer SELECT secret_releve FROM ({selection})
             WHERE secret_releve NOT IN (SELECT secret_releve FROM boite_a_creer)"
        ),
        [parametre],
    )?;
    t.execute(&format!("DELETE FROM boite_a_creer WHERE secret_releve IN ({selection})"), [parametre])?;
    Ok(())
}

fn nouvelle_boite(t: &Transaction) -> Res<([u8; 32], [u8; 32], [u8; 32])> {
    let (releve, depot, enveloppe) = (alea::<32>()?, alea::<32>()?, alea::<32>()?);
    t.execute("INSERT INTO boite_a_creer VALUES(?,?)", params![releve, depot])?;
    Ok((releve, depot, enveloppe))
}

/// Un ajout resté inachevé est remplacé ; un contact vérifié ne l'est jamais.
fn place_libre(t: &Transaction, curve: &[u8; 32]) -> Res<bool> {
    let ancien: Option<(i64, i64)> = t
        .query_row("SELECT id, etat FROM contact WHERE curve=?", [curve], |l| Ok((l.get(0)?, l.get(1)?)))
        .optional()?;
    match ancien {
        Some((_, VERIFIE)) => Ok(false),
        Some((id, _)) => effacer_contact(t, id).map(|_| true),
        None => Ok(true),
    }
}

fn ecrire_session(t: &Transaction, id: i64, session: &Session) -> Res<()> {
    let s = Zeroizing::new(serde_json::to_vec(&session.pickle())?);
    t.execute("UPDATE contact SET session=? WHERE id=?", params![*s, id])?;
    Ok(())
}

fn liste_secrets(c: &Connection, requete: &str) -> Res<Vec<Vec<u8>>> {
    let mut r = c.prepare(requete)?;
    let v = r.query_map([], |l| l.get(0))?.collect::<Result<_, _>>()?;
    Ok(v)
}

fn lire_meta(c: &Connection, cle: &str) -> Res<Option<Vec<u8>>> {
    Ok(c.query_row("SELECT valeur FROM meta WHERE cle=?", [cle], |l| l.get(0)).optional()?)
}

fn ecrire_meta(c: &Connection, cle: &str, valeur: &[u8]) -> Res<()> {
    c.execute("INSERT OR REPLACE INTO meta VALUES(?,?)", params![cle, valeur])?;
    Ok(())
}

fn lire_compte(c: &Connection) -> Res<Account> {
    let o = Zeroizing::new(lire_meta(c, "compte")?.ok_or_else(|| Erreur::Interne("identité absente".into()))?);
    Ok(Account::from_pickle(serde_json::from_slice(&o)?))
}

fn ecrire_compte(c: &Connection, compte: &Account) -> Res<()> {
    ecrire_meta(c, "compte", &Zeroizing::new(serde_json::to_vec(&compte.pickle())?))
}

fn lire_nom(c: &Connection) -> Res<Option<String>> {
    Ok(lire_meta(c, "nom")?.and_then(|o| String::from_utf8(o).ok()))
}

fn lire_relais(c: &Connection) -> Res<Option<Relais>> {
    let Some(a) = lire_meta(c, "relais_adresse")? else { return Ok(None) };
    Ok(Some(Relais {
        adresse: String::from_utf8(a).map_err(|_| Erreur::RelaisInvalide)?,
        empreinte_certificat: lire_meta(c, "relais_empreinte")?.unwrap_or_default(),
        jeton: lire_meta(c, "relais_jeton")?.unwrap_or_default(),
    }))
}

fn ecrire_relais(c: &Connection, r: &Relais) -> Res<()> {
    ecrire_meta(c, "relais_empreinte", &r.empreinte_certificat)?;
    ecrire_meta(c, "relais_jeton", &r.jeton)?;
    ecrire_meta(c, "relais_adresse", r.adresse.as_bytes())
}

fn verifier_relais(r: &Relais) -> Option<()> {
    let adresse = !r.adresse.is_empty() && r.adresse.len() <= 255 && r.adresse.bytes().all(|o| o.is_ascii_graphic());
    (adresse && r.empreinte_certificat.len() == 32 && r.jeton.len() == 32).then_some(())
}

/// Refuse les noms vides, trop longs, ou contenant des caractères de contrôle ou d'inversion du texte.
fn nom_valide(nom: &str) -> Option<String> {
    let nom = nom.trim();
    let interdit = |c: char| {
        c.is_control() || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}')
    };
    (!nom.is_empty() && nom.chars().count() <= NOM_MAX && !nom.chars().any(interdit)).then(|| nom.to_string())
}
