//! Lecture et écriture de champs binaires, sans jamais dépasser les bornes.

use crate::Erreur;

pub fn alea<const N: usize>() -> Result<[u8; N], Erreur> {
    let mut t = [0u8; N];
    getrandom::fill(&mut t).map_err(|_| Erreur::Interne("générateur aléatoire indisponible".into()))?;
    Ok(t)
}

pub struct Lecteur<'a>(pub &'a [u8]);

impl<'a> Lecteur<'a> {
    pub fn prendre(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (debut, reste) = self.0.split_at(n);
        self.0 = reste;
        Some(debut)
    }
    pub fn fixe<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.prendre(N)?.try_into().ok()
    }
    pub fn u16(&mut self) -> Option<u16> {
        self.fixe().map(u16::from_be_bytes)
    }
    pub fn u64(&mut self) -> Option<u64> {
        self.fixe().map(u64::from_be_bytes)
    }
    pub fn court(&mut self) -> Option<&'a [u8]> {
        let n = self.prendre(1)?[0] as usize;
        self.prendre(n)
    }
    pub fn texte_court(&mut self) -> Option<String> {
        String::from_utf8(self.court()?.to_vec()).ok()
    }
    pub fn fini(&self) -> Option<()> {
        self.0.is_empty().then_some(())
    }
}

/// Champ précédé de sa longueur sur un octet (255 octets au plus).
pub fn ecrire_court(sortie: &mut Vec<u8>, champ: &[u8]) -> Result<(), Erreur> {
    let n = u8::try_from(champ.len()).map_err(|_| Erreur::ChampTropLong)?;
    sortie.push(n);
    sortie.extend_from_slice(champ);
    Ok(())
}
