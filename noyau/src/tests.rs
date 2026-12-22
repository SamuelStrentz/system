use super::*;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use tempfile::TempDir;

/// Faux relais : il ne connaît que des secrets et des blocs opaques.
#[derive(Default)]
struct FauxRelais {
    depots: HashMap<Vec<u8>, Vec<u8>>,
    boites: HashMap<Vec<u8>, Vec<Vec<u8>>>,
}

struct Tel {
    n: Noyau,
    chemin: String,
    _dossier: TempDir,
}

const CLE: [u8; 32] = [42; 32];

impl std::ops::Deref for Tel {
    type Target = Noyau;
    fn deref(&self) -> &Noyau {
        &self.n
    }
}

fn tel(nom: &str) -> Tel {
    let d = tempfile::tempdir().unwrap();
    let chemin = d.path().join("system.db").to_str().unwrap().to_string();
    let n = Noyau::ouvrir(chemin.clone(), CLE.to_vec()).unwrap();
    n.definir_nom(nom.into()).unwrap();
    Tel { n, chemin, _dossier: d }
}

fn relais() -> Relais {
    Relais { adresse: "relais.exemple:8443".into(), empreinte_certificat: vec![1; 32], jeton: vec![2; 32] }
}

impl Tel {
    fn redemarrer(self) -> Tel {
        let Tel { n, chemin, _dossier } = self;
        drop(n);
        Tel { n: Noyau::ouvrir(chemin.clone(), CLE.to_vec()).unwrap(), chemin, _dossier }
    }
    fn avancer(&self, ms: u64) {
        self.decalage.fetch_add(ms, Ordering::Relaxed);
    }
    fn pousser(&self, r: &mut FauxRelais) {
        for b in self.boites_a_creer().unwrap() {
            r.depots.insert(b.secret_depot, b.secret_releve.clone());
            r.boites.insert(b.secret_releve.clone(), vec![]);
            self.boite_creee(b.secret_releve).unwrap();
        }
        for b in self.blocs_a_deposer().unwrap() {
            assert_eq!(b.bloc.len(), 4096);
            let boite = r.depots[&b.secret_depot].clone();
            r.boites.get_mut(&boite).unwrap().push(b.bloc);
            self.bloc_depose(b.seq).unwrap();
        }
    }
    fn prendre(&self, r: &mut FauxRelais) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut v = vec![];
        for s in self.boites_a_relever().unwrap() {
            v.extend(r.boites.get_mut(&s).into_iter().flat_map(std::mem::take).map(|b| (s.clone(), b)));
        }
        v
    }
    fn tirer(&self, r: &mut FauxRelais) -> Vec<Reception> {
        self.prendre(r).into_iter().map(|(s, b)| self.recevoir(s, b).unwrap()).collect()
    }
    fn textes(&self, c: i64) -> Vec<String> {
        self.messages(c, None, 1000).unwrap().into_iter().map(|m| m.texte).collect()
    }
}

fn synchroniser(a: &Tel, b: &Tel, r: &mut FauxRelais) {
    for _ in 0..3 {
        a.pousser(r);
        b.tirer(r);
        b.pousser(r);
        a.tirer(r);
    }
}

/// Alice et Bob, contacts vérifiés après le double scan.
fn duo() -> (Tel, Tel, i64, i64, FauxRelais) {
    let (a, b, mut r) = (tel("Alice"), tel("Bob"), FauxRelais::default());
    a.definir_relais(relais()).unwrap();
    let qr = a.creer_invitation().unwrap();
    a.pousser(&mut r);
    let alice = b.accepter_invitation(qr).unwrap();
    b.pousser(&mut r);
    let recu = a.tirer(&mut r);
    let [Reception::ContactAScanner { contact: bob }] = recu[..] else { panic!("{recu:?}") };
    a.confirmer_contact(bob, b.qr_confirmation().unwrap()).unwrap();
    a.pousser(&mut r);
    assert_eq!(b.tirer(&mut r), [Reception::ContactVerifie { contact: alice }]);
    (a, b, bob, alice, r)
}

#[test]
fn double_scan_puis_conversation() {
    let (a, b, bob, alice, mut r) = duo();
    assert_eq!(a.contacts().unwrap()[0].nom, "Bob");
    assert_eq!(b.contacts().unwrap()[0].nom, "Alice");
    assert_eq!(b.relais().unwrap(), Some(relais()));

    a.envoyer_texte(bob, "Salut Bob, ça va ? 🍁".into()).unwrap();
    assert_eq!(a.messages(bob, None, 10).unwrap()[0].statut, Statut::EnFile);
    a.pousser(&mut r);
    assert_eq!(a.messages(bob, None, 10).unwrap()[0].statut, Statut::Envoye);
    b.tirer(&mut r);
    assert_eq!(b.textes(alice), ["Salut Bob, ça va ? 🍁"]);
    b.pousser(&mut r);
    a.tirer(&mut r);
    assert_eq!(a.messages(bob, None, 10).unwrap()[0].statut, Statut::Recu);
}

#[test]
fn rien_ne_part_ni_n_arrive_avant_le_second_scan() {
    let (a, b, mut r) = (tel("Alice"), tel("Bob"), FauxRelais::default());
    a.definir_relais(relais()).unwrap();
    let qr = a.creer_invitation().unwrap();
    a.pousser(&mut r);
    let alice = b.accepter_invitation(qr).unwrap();
    b.pousser(&mut r);
    a.tirer(&mut r);
    let bob = a.contacts().unwrap()[0].id;
    assert!(matches!(a.envoyer_texte(bob, "x".into()), Err(Erreur::NonVerifie)));
    assert!(matches!(b.envoyer_texte(alice, "x".into()), Err(Erreur::NonVerifie)));

    // Même si Bob contourne sa propre appli, Alice n'affiche rien.
    b.base().execute("UPDATE contact SET etat=2", []).unwrap();
    b.envoyer_texte(alice, "forcé".into()).unwrap();
    b.pousser(&mut r);
    assert_eq!(a.tirer(&mut r), [Reception::Illisible { contact: Some(bob) }]);
    assert!(a.textes(bob).is_empty());
}

#[test]
fn qr_photographie_par_un_intrus() {
    let (a, b, eve, mut r) = (tel("Alice"), tel("Bob"), tel("Bob"), FauxRelais::default());
    a.definir_relais(relais()).unwrap();
    let qr = a.creer_invitation().unwrap();
    a.pousser(&mut r);
    // Eve est plus rapide que Bob et se fait passer pour lui.
    eve.accepter_invitation(qr.clone()).unwrap();
    eve.pousser(&mut r);
    b.accepter_invitation(qr).unwrap();
    b.pousser(&mut r);
    let recu = a.tirer(&mut r);
    let Reception::ContactAScanner { contact } = recu[0] else { panic!() };
    assert_eq!(recu[1], Reception::Illisible { contact: Some(contact) });
    // Alice scanne le téléphone du vrai Bob : les clés diffèrent.
    let e = a.confirmer_contact(contact, b.qr_confirmation().unwrap());
    assert!(matches!(e, Err(Erreur::EmpreinteDifferente)));
    assert!(a.contacts().unwrap().is_empty());
    assert_eq!(a.boites_a_supprimer().unwrap().len(), 1);
}

#[test]
fn invitation_expiree_reutilisee_ou_remplacee() {
    let (a, b, c, mut r) = (tel("Alice"), tel("Bob"), tel("Chloé"), FauxRelais::default());
    a.definir_relais(relais()).unwrap();
    let ancien = a.creer_invitation().unwrap();
    a.pousser(&mut r);
    let qr = a.creer_invitation().unwrap();
    a.pousser(&mut r);
    // Une nouvelle invitation annule la précédente.
    b.accepter_invitation(ancien).unwrap();
    b.pousser(&mut r);
    assert!(a.tirer(&mut r).is_empty());

    c.avancer(VALIDITE_INVITATION + 1000);
    assert!(matches!(c.accepter_invitation(qr.clone()), Err(Erreur::QrExpire)));
    assert!(matches!(a.accepter_invitation(qr.clone()), Err(Erreur::QrPersonnel)));

    // Scan à temps, mais message arrivé bien après l'expiration.
    let d = tel("David");
    d.accepter_invitation(qr).unwrap();
    d.pousser(&mut r);
    a.avancer(VALIDITE_INVITATION + MARGE_INVITATION + 1000);
    assert_eq!(a.tirer(&mut r), [Reception::Illisible { contact: None }]);
    a.purger().unwrap();
    assert!(a.boites_a_relever().unwrap().is_empty());
    assert_eq!(lire_compte(&a.base()).unwrap().stored_one_time_key_count(), 0);
}

#[test]
fn cles_nulles_refusees() {
    let (a, b) = (tel("Alice"), tel("Bob"));
    a.definir_relais(relais()).unwrap();
    let qr = a.creer_invitation().unwrap();
    for champ in 0..2 {
        let mut i = Invitation::decoder(&qr).unwrap();
        if champ == 0 {
            i.curve = [0; 32]
        } else {
            i.cle_unique = [0; 32]
        }
        assert!(matches!(b.accepter_invitation(i.encoder().unwrap()), Err(Erreur::QrInvalide)), "champ {champ}");
    }
    assert!(b.contacts().unwrap().is_empty());
    assert!(b.blocs_a_deposer().unwrap().is_empty());
}

#[test]
fn qr_abimes() {
    let (a, b) = (tel("Alice"), tel("Bob"));
    a.definir_relais(relais()).unwrap();
    let qr = a.creer_invitation().unwrap();
    for n in 0..qr.len() {
        assert!(b.accepter_invitation(qr[..n].into()).is_err(), "coupé à {n}");
    }
    assert!(b.accepter_invitation(format!("{qr}AAAA")).is_err());
    assert!(b.accepter_invitation("https://exemple.fr".into()).is_err());
}

#[test]
fn bloc_rejoue() {
    let (a, b, bob, alice, mut r) = duo();
    a.envoyer_texte(bob, "une seule fois".into()).unwrap();
    a.pousser(&mut r);
    let (s, bloc) = b.prendre(&mut r).remove(0);
    assert_eq!(b.recevoir(s.clone(), bloc.clone()).unwrap(), Reception::MessageRecu { contact: alice });
    // Acquittement perdu : le relais redonne le même bloc.
    assert_eq!(b.recevoir(s.clone(), bloc.clone()).unwrap(), Reception::DejaVu);
    let b = b.redemarrer();
    assert_eq!(b.recevoir(s.clone(), bloc.clone()).unwrap(), Reception::DejaVu);
    // Même après l'oubli des empreintes, Olm refuse le rejeu.
    b.base().execute("DELETE FROM bloc_vu", []).unwrap();
    assert_eq!(b.recevoir(s, bloc).unwrap(), Reception::Illisible { contact: Some(alice) });
    assert_eq!(b.textes(alice).len(), 1);
}

#[test]
fn messages_perdus_et_en_desordre() {
    let (a, b, bob, alice, mut r) = duo();
    for i in 0..30 {
        a.envoyer_texte(bob, format!("m{i}")).unwrap();
    }
    a.pousser(&mut r);
    let mut blocs = b.prendre(&mut r);
    blocs.remove(7); // perdu pour de bon
    blocs.reverse();
    for (s, x) in blocs {
        assert_eq!(b.recevoir(s, x).unwrap(), Reception::MessageRecu { contact: alice });
    }
    assert_eq!(b.textes(alice).len(), 29);
    assert!(!b.textes(alice).contains(&"m7".to_string()));
    // La conversation continue dans les deux sens.
    b.envoyer_texte(alice, "réponse".into()).unwrap();
    synchroniser(&a, &b, &mut r);
    a.envoyer_texte(bob, "suite".into()).unwrap();
    synchroniser(&a, &b, &mut r);
    assert_eq!(b.textes(alice).last().unwrap(), "suite");
    assert!(a.textes(bob).contains(&"réponse".to_string()));
    let recus = a.messages(bob, None, 100).unwrap().iter().filter(|m| m.envoye && m.statut == Statut::Recu).count();
    assert_eq!(recus, 30);
}

#[test]
fn bloc_falsifie_n_abime_pas_la_session() {
    let (a, b, bob, alice, mut r) = duo();
    a.envoyer_texte(bob, "intact".into()).unwrap();
    a.pousser(&mut r);
    let (s, bloc) = b.prendre(&mut r).remove(0);
    for i in [0, 23, 24, 25, 27, 500, 4079, 4080, 4095] {
        let mut faux = bloc.clone();
        faux[i] ^= 1;
        assert_eq!(b.recevoir(s.clone(), faux).unwrap(), Reception::Illisible { contact: Some(alice) }, "octet {i}");
    }
    for n in [0, 1, 24, 4095, 4097] {
        assert_eq!(b.recevoir(s.clone(), vec![9; n]).unwrap(), Reception::Illisible { contact: Some(alice) });
    }
    assert_eq!(b.recevoir(s, bloc).unwrap(), Reception::MessageRecu { contact: alice });
    assert_eq!(b.contacts().unwrap()[0].blocs_illisibles, 14);
    assert!(matches!(b.recevoir(vec![0; 32], vec![0; 4096]), Err(Erreur::BoiteInconnue)));
}

#[test]
fn coupure_en_pleine_reception() {
    let (a, b, bob, alice, mut r) = duo();
    a.envoyer_texte(bob, "à ne pas perdre".into()).unwrap();
    a.pousser(&mut r);
    let (s, bloc) = b.prendre(&mut r).remove(0);
    // L'écriture échoue tout à la fin, au moment de mettre l'accusé en file.
    b.base()
        .execute_batch("CREATE TRIGGER panne BEFORE INSERT ON a_deposer BEGIN SELECT RAISE(ABORT,'panne'); END")
        .unwrap();
    assert!(b.recevoir(s.clone(), bloc.clone()).is_err());
    assert!(b.textes(alice).is_empty());
    b.base().execute_batch("DROP TRIGGER panne").unwrap();
    let b = b.redemarrer();
    assert_eq!(b.recevoir(s, bloc).unwrap(), Reception::MessageRecu { contact: alice });
    assert_eq!(b.textes(alice), ["à ne pas perdre"]);
}

#[test]
fn coupure_avant_depot() {
    let (a, b, bob, alice, mut r) = duo();
    a.envoyer_texte(bob, "en attente de réseau".into()).unwrap();
    let avant = a.blocs_a_deposer().unwrap()[0].bloc.clone();
    let a = a.redemarrer();
    assert_eq!(a.blocs_a_deposer().unwrap()[0].bloc, avant, "le bloc ne doit jamais être rechiffré");
    synchroniser(&a, &b, &mut r);
    assert_eq!(b.textes(alice), ["en attente de réseau"]);
}

#[test]
fn long_texte_decoupe() {
    let (a, b, bob, alice, mut r) = duo();
    let long = "é🍁".repeat(TEXTE_MAX / 6);
    a.envoyer_texte(bob, long.clone()).unwrap();
    let n = a.blocs_a_deposer().unwrap().len();
    assert_eq!(n, long.len().div_ceil(CORPS_MAX));
    a.bloc_depose(i64::MAX).unwrap();
    a.pousser(&mut r);
    let mut blocs = b.prendre(&mut r);
    blocs.reverse();
    let recu: Vec<_> = blocs.into_iter().map(|(s, x)| b.recevoir(s, x).unwrap()).collect();
    assert!(recu[..n - 1].iter().all(|x| *x == Reception::Partiel { contact: alice }));
    assert_eq!(recu[n - 1], Reception::MessageRecu { contact: alice });
    assert_eq!(b.textes(alice), [long]);
    assert!(matches!(a.envoyer_texte(bob, "x".repeat(TEXTE_MAX + 1)), Err(Erreur::TexteInvalide)));
    assert!(matches!(a.envoyer_texte(bob, "  \n".into()), Err(Erreur::TexteInvalide)));
}

#[test]
fn echanges_au_hasard_avec_redemarrages() {
    let (mut a, mut b, bob, alice, mut r) = duo();
    let (mut de_a, mut de_b) = (0, 0);
    for tour in 0..150 {
        let d = alea::<4>().unwrap();
        for _ in 0..d[0] % 4 {
            a.envoyer_texte(bob, format!("a{de_a}")).unwrap();
            de_a += 1;
        }
        for _ in 0..d[1] % 4 {
            b.envoyer_texte(alice, format!("b{de_b}")).unwrap();
            de_b += 1;
        }
        if d[2] & 1 == 0 {
            a.pousser(&mut r)
        }
        if d[2] & 2 == 0 {
            b.pousser(&mut r)
        }
        if d[2] & 4 == 0 {
            a.tirer(&mut r);
        }
        if d[2] & 8 == 0 {
            b.tirer(&mut r);
        }
        if tour % 40 == 39 {
            a = a.redemarrer();
            b = b.redemarrer();
        }
    }
    synchroniser(&a, &b, &mut r);
    for (t, c, envoyes, attendus, p) in [(&b, alice, de_b, de_a, 'a'), (&a, bob, de_a, de_b, 'b')] {
        let m = t.messages(c, None, 10_000).unwrap();
        let recus: Vec<_> = m.iter().filter(|m| !m.envoye).map(|m| m.texte.clone()).collect();
        assert_eq!(recus, (0..attendus).map(|i| format!("{p}{i}")).collect::<Vec<_>>());
        assert_eq!(m.iter().filter(|m| m.envoye && m.statut == Statut::Recu).count(), envoyes);
        assert_eq!(t.contacts().unwrap()[0].blocs_illisibles, 0);
    }
}

#[test]
fn base_chiffree_sur_le_disque() {
    let (a, _b, bob, _, _) = duo();
    a.envoyer_texte(bob, "SECRETVISIBLE".into()).unwrap();
    let Tel { n, chemin, _dossier } = a;
    drop(n);
    for f in std::fs::read_dir(_dossier.path()).unwrap() {
        let o = std::fs::read(f.unwrap().path()).unwrap();
        for motif in [&b"SECRETVISIBLE"[..], b"SQLite format 3", b"relais.exemple", b"Bob"] {
            assert!(!o.windows(motif.len()).any(|w| w == motif));
        }
    }
    assert!(matches!(Noyau::ouvrir(chemin.clone(), vec![0; 32]), Err(Erreur::CleIncorrecte)));
    assert!(matches!(Noyau::ouvrir(chemin.clone(), vec![0; 5]), Err(Erreur::CleIncorrecte)));
    Noyau::ouvrir(chemin, CLE.to_vec()).unwrap();
}

#[test]
fn blocs_indiscernables() {
    let (a, _b, bob, _, _) = duo();
    for t in ["ok", "ok", &"x".repeat(3000)] {
        a.envoyer_texte(bob, t.into()).unwrap();
    }
    let blocs = a.blocs_a_deposer().unwrap();
    assert!(blocs.iter().all(|b| b.bloc.len() == 4096));
    // Même texte, blocs sans rapport : environ 1 octet sur 256 identique par hasard.
    let egaux = blocs[0].bloc.iter().zip(&blocs[1].bloc).filter(|(x, y)| x == y).count();
    assert!(egaux < 60, "{egaux} octets identiques");
}

#[test]
fn suppression_d_un_contact() {
    let (a, b, bob, _, mut r) = duo();
    a.envoyer_texte(bob, "adieu".into()).unwrap();
    a.supprimer_contact(bob).unwrap();
    assert!(a.contacts().unwrap().is_empty() && a.blocs_a_deposer().unwrap().is_empty());
    let boites = a.boites_a_supprimer().unwrap();
    assert_eq!(boites.len(), 1);
    a.boite_supprimee(boites[0].clone()).unwrap();
    assert!(a.boites_a_supprimer().unwrap().is_empty());
    // On peut se réajouter après suppression des deux côtés.
    b.supprimer_contact(b.contacts().unwrap()[0].id).unwrap();
    let qr = a.creer_invitation().unwrap();
    a.pousser(&mut r);
    b.accepter_invitation(qr).unwrap();
}

#[test]
fn noms_pieges() {
    let a = tel("Alice");
    for n in ["", "   ", "a\nb", "Bob\u{202E}", &"x".repeat(41)] {
        assert!(matches!(a.definir_nom(n.into()), Err(Erreur::NomInvalide)));
    }
    a.definir_nom("  Mamie Jo 🍁 ".into()).unwrap();
    assert_eq!(a.nom().unwrap().unwrap(), "Mamie Jo 🍁");
}

#[test]
fn boite_disparue_et_ajout_inacheve() {
    let (a, b, bob, alice, mut r) = duo();
    a.envoyer_texte(bob, "trop tard".into()).unwrap();
    a.bloc_refuse(a.blocs_a_deposer().unwrap()[0].seq).unwrap();
    assert!(a.blocs_a_deposer().unwrap().is_empty());
    assert_eq!(a.messages(bob, None, 1).unwrap()[0].statut, Statut::NonRemis);
    // Un contact vérifié ne peut pas être remplacé par un nouveau scan.
    let qr = a.creer_invitation().unwrap();
    assert!(matches!(b.accepter_invitation(qr), Err(Erreur::ContactExistant)));
    // Bob supprime, rescanne, n'aboutit pas, puis recommence.
    a.supprimer_contact(bob).unwrap();
    b.supprimer_contact(alice).unwrap();
    for _ in 0..2 {
        let qr = a.creer_invitation().unwrap();
        a.pousser(&mut r);
        b.accepter_invitation(qr).unwrap();
        b.pousser(&mut r);
        assert!(matches!(a.tirer(&mut r)[..], [Reception::ContactAScanner { .. }]));
        assert_eq!((a.contacts().unwrap().len(), b.contacts().unwrap().len()), (1, 1));
    }
}

#[test]
fn non_lus_et_dernier_message() {
    let (a, b, bob, alice, mut r) = duo();
    assert_eq!(b.contacts().unwrap()[0].dernier, None);
    a.envoyer_texte(bob, "un".into()).unwrap();
    a.envoyer_texte(bob, "deux".into()).unwrap();
    synchroniser(&a, &b, &mut r);
    let c = &b.contacts().unwrap()[0];
    assert_eq!((c.non_lus, c.dernier.as_ref().unwrap().texte.as_str()), (2, "deux"));
    b.marquer_lu(alice).unwrap();
    assert_eq!(b.contacts().unwrap()[0].non_lus, 0);
    assert_eq!(a.contacts().unwrap()[0].non_lus, 0);
}
