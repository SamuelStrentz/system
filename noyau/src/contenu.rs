//! Contenu d'un message, une fois les deux couches de chiffrement retirées.

use crate::{octets::*, Erreur};

/// Octets utiles d'un message Olm : au-delà, le bloc de 4 096 octets déborderait.
pub const UTILE_MAX: usize = 3800;
const ENTETE: usize = 16 + 8 + 1 + 16 + 2 + 2;
pub const CORPS_MAX: usize = UTILE_MAX - ENTETE;
pub const FRAGMENTS_MAX: u16 = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Genre {
    Texte = 1,
    Accuse = 2,
    Presentation = 3,
    Bienvenue = 4,
}

pub struct Contenu {
    pub id: [u8; 16],
    pub date: u64,
    pub genre: Genre,
    /// Zéros pour une conversation à deux ; identifiant du groupe à partir du lot 5.
    pub conversation: [u8; 16],
    pub index: u16,
    pub total: u16,
    pub corps: Vec<u8>,
}

impl Contenu {
    pub fn simple(genre: Genre, date: u64, corps: Vec<u8>) -> Result<Self, Erreur> {
        Ok(Self { id: alea()?, date, genre, conversation: [0; 16], index: 0, total: 1, corps })
    }

    pub fn encoder(&self) -> Result<Vec<u8>, Erreur> {
        if self.corps.len() > CORPS_MAX {
            return Err(Erreur::ChampTropLong);
        }
        let mut s = Vec::with_capacity(ENTETE + self.corps.len());
        s.extend_from_slice(&self.id);
        s.extend_from_slice(&self.date.to_be_bytes());
        s.push(self.genre as u8);
        s.extend_from_slice(&self.conversation);
        s.extend_from_slice(&self.index.to_be_bytes());
        s.extend_from_slice(&self.total.to_be_bytes());
        s.extend_from_slice(&self.corps);
        Ok(s)
    }

    pub fn decoder(octets: &[u8]) -> Option<Self> {
        let mut l = Lecteur(octets);
        let c = Self {
            id: l.fixe()?,
            date: l.u64()?,
            genre: match l.prendre(1)?[0] {
                1 => Genre::Texte,
                2 => Genre::Accuse,
                3 => Genre::Presentation,
                4 => Genre::Bienvenue,
                _ => return None,
            },
            conversation: l.fixe()?,
            index: l.u16()?,
            total: l.u16()?,
            corps: l.0.to_vec(),
        };
        let coherent = c.total >= 1 && c.total <= FRAGMENTS_MAX && c.index < c.total;
        let decoupable = c.genre == Genre::Texte || c.total == 1;
        (coherent && decoupable).then_some(c)
    }
}
