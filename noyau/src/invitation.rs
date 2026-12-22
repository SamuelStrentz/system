//! Les deux QR codes échangés face à face, et le premier message.

use crate::{octets::*, Erreur, Relais};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use sha2::{Digest, Sha256};

const PREFIXE_INVITATION: &str = "SYSTEM1:";
const PREFIXE_RELAIS: &str = "SYSTEM1R:";
const PREFIXE_CONFIRMATION: &str = "SYSTEM1C:";

/// Premier QR code, affiché par la personne qui invite.
pub struct Invitation {
    pub expire: u64,
    pub relais: Relais,
    pub nom: String,
    pub secret_depot: [u8; 32],
    pub enveloppe: [u8; 32],
    pub curve: [u8; 32],
    pub ed: [u8; 32],
    pub cle_unique: [u8; 32],
}

impl Invitation {
    pub fn encoder(&self) -> Result<String, Erreur> {
        let mut s = self.expire.to_be_bytes().to_vec();
        ecrire_court(&mut s, self.relais.adresse.as_bytes())?;
        s.extend_from_slice(&self.relais.empreinte_certificat);
        s.extend_from_slice(&self.relais.jeton);
        ecrire_court(&mut s, self.nom.as_bytes())?;
        for c in [&self.secret_depot, &self.enveloppe, &self.curve, &self.ed, &self.cle_unique] {
            s.extend_from_slice(c);
        }
        Ok(format!("{PREFIXE_INVITATION}{}", B64.encode(s)))
    }

    pub fn decoder(texte: &str) -> Option<Self> {
        let octets = B64.decode(texte.strip_prefix(PREFIXE_INVITATION)?).ok()?;
        let mut l = Lecteur(&octets);
        let i = Self {
            expire: l.u64()?,
            relais: Relais {
                adresse: l.texte_court()?,
                empreinte_certificat: l.prendre(32)?.to_vec(),
                jeton: l.prendre(32)?.to_vec(),
            },
            nom: l.texte_court()?,
            secret_depot: l.fixe()?,
            enveloppe: l.fixe()?,
            curve: l.fixe()?,
            ed: l.fixe()?,
            cle_unique: l.fixe()?,
        };
        l.fini()?;
        Some(i)
    }
}

/// Code affiché par `relais.py` : adresse, empreinte du certificat et jeton d'accès.
pub fn decoder_relais(texte: &str) -> Option<Relais> {
    let octets = B64.decode(texte.strip_prefix(PREFIXE_RELAIS)?).ok()?;
    let mut l = Lecteur(&octets);
    let r = Relais {
        adresse: l.texte_court()?,
        empreinte_certificat: l.prendre(32)?.to_vec(),
        jeton: l.prendre(32)?.to_vec(),
    };
    l.fini()?;
    Some(r)
}

/// Corps du premier message, envoyé par la personne invitée.
pub struct Presentation {
    pub ed: [u8; 32],
    pub secret_depot: [u8; 32],
    pub enveloppe: [u8; 32],
    pub nom: String,
}

impl Presentation {
    pub fn encoder(&self) -> Result<Vec<u8>, Erreur> {
        let mut s = [self.ed, self.secret_depot, self.enveloppe].concat();
        ecrire_court(&mut s, self.nom.as_bytes())?;
        Ok(s)
    }
    pub fn decoder(octets: &[u8]) -> Option<Self> {
        let mut l = Lecteur(octets);
        let p = Self { ed: l.fixe()?, secret_depot: l.fixe()?, enveloppe: l.fixe()?, nom: l.texte_court()? };
        l.fini()?;
        Some(p)
    }
}

/// Empreinte des deux clés d'identité, comparée lors du second scan.
pub fn empreinte(curve: &[u8; 32], ed: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"System/identite/1");
    h.update(curve);
    h.update(ed);
    h.finalize().into()
}

pub fn encoder_confirmation(empreinte: &[u8; 32]) -> String {
    format!("{PREFIXE_CONFIRMATION}{}", B64.encode(empreinte))
}

pub fn decoder_confirmation(texte: &str) -> Option<[u8; 32]> {
    B64.decode(texte.strip_prefix(PREFIXE_CONFIRMATION)?).ok()?.try_into().ok()
}
