//! Enveloppe extérieure : tout bloc fait exactement 4 096 octets.
//! nonce (24) + chiffré [type (1) + longueur (2) + message Olm + zéros] (4 056) + authentification (16)

use crate::{octets::alea, Erreur};
use chacha20poly1305::{
    aead::{Aead, Payload},
    KeyInit, XChaCha20Poly1305, XNonce,
};
use vodozemac::olm::OlmMessage;
use zeroize::Zeroizing;

pub const TAILLE_BLOC: usize = 4096;
const NONCE: usize = 24;
const INTERIEUR: usize = TAILLE_BLOC - NONCE - 16;
const OLM_MAX: usize = INTERIEUR - 3;
const DOMAINE: &[u8] = b"System/enveloppe/1";

pub fn sceller(cle: &[u8; 32], message: OlmMessage) -> Result<Vec<u8>, Erreur> {
    let (genre, olm) = message.to_parts();
    if olm.len() > OLM_MAX {
        return Err(Erreur::ChampTropLong);
    }
    let mut clair = Zeroizing::new(Vec::with_capacity(INTERIEUR));
    clair.push(genre as u8);
    clair.extend_from_slice(&(olm.len() as u16).to_be_bytes());
    clair.extend_from_slice(&olm);
    clair.resize(INTERIEUR, 0);

    let nonce = alea::<NONCE>()?;
    let chiffre = XChaCha20Poly1305::new(cle.into())
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: &clair, aad: DOMAINE })
        .map_err(|_| Erreur::Interne("chiffrement de l'enveloppe".into()))?;
    let mut bloc = nonce.to_vec();
    bloc.extend_from_slice(&chiffre);
    debug_assert_eq!(bloc.len(), TAILLE_BLOC);
    Ok(bloc)
}

/// Rend `None` pour tout bloc falsifié, tronqué ou chiffré avec une autre clé.
pub fn ouvrir(cle: &[u8; 32], bloc: &[u8]) -> Option<OlmMessage> {
    if bloc.len() != TAILLE_BLOC {
        return None;
    }
    let (nonce, chiffre) = bloc.split_at(NONCE);
    let clair = Zeroizing::new(
        XChaCha20Poly1305::new(cle.into())
            .decrypt(XNonce::from_slice(nonce), Payload { msg: chiffre, aad: DOMAINE })
            .ok()?,
    );
    let n = u16::from_be_bytes([clair[1], clair[2]]) as usize;
    OlmMessage::from_parts(clair[0] as usize, clair.get(3..3 + n)?).ok()
}
