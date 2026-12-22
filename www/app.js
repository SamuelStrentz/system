'use strict';

const noyau = window.Capacitor.Plugins.System;
const ecran = document.getElementById('ecran');
const avis = document.getElementById('avis');

let etat = { nom: null, relais: null, enLigne: false, version: '' };
let vue = { nom: '', contact: null, rafraichir: null, quitter: null, parent: null };
const brouillons = new Map();

// Le lecteur de QR code est livré avec l'appli : rien n'est téléchargé.
ZXingWASM.prepareZXingModule({ overrides: { locateFile: () => new URL('tiers/zxing_reader.wasm', location.href).href } });

// --- Outils -----------------------------------------------------------------

/** Crée un élément. Les textes passent toujours par textContent, jamais par du HTML. */
function el(balise, attributs = {}, ...enfants) {
  const e = document.createElement(balise);
  for (const [cle, valeur] of Object.entries(attributs)) {
    if (cle.startsWith('on')) e.addEventListener(cle.slice(2), valeur);
    else if (cle === 'class') e.className = valeur;
    else if (typeof valeur === 'boolean') e[cle] = valeur;
    else e.setAttribute(cle, valeur);
  }
  e.append(...enfants.filter((x) => x !== null && x !== undefined));
  return e;
}

let minuterieAvis;
function prevenir(texte) {
  avis.textContent = texte.charAt(0).toUpperCase() + texte.slice(1);
  avis.hidden = false;
  clearTimeout(minuterieAvis);
  minuterieAvis = setTimeout(() => { avis.hidden = true; }, 6000);
}

const bouton = (texte, action, style = '') => el('button', {
  class: `action ${style}`,
  type: 'button',
  async onclick(ev) {
    const b = ev.currentTarget;
    b.disabled = true;
    try { await action(); } catch (e) { prevenir(e.message); } finally { b.disabled = false; }
  },
}, texte);

function afficher(nom, options, ...contenu) {
  vue.quitter?.();
  vue = { nom, contact: null, rafraichir: null, quitter: null, parent: null, ...options };
  avis.hidden = true;
  ecran.replaceChildren(...contenu);
}

function barre(titre, ...droite) {
  return el('header', { class: 'barre' },
    vue.parent ? el('button', { class: 'retour', type: 'button', 'aria-label': 'Retour', onclick: () => vue.parent() }, '‹') : null,
    el('h1', {}, titre), ...droite);
}

const heure = (d) => new Date(d).toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' });
function jour(d) {
  const date = new Date(d);
  const ecart = Math.round((new Date().setHours(0, 0, 0, 0) - new Date(d).setHours(0, 0, 0, 0)) / 864e5);
  if (ecart === 0) return 'Aujourd’hui';
  if (ecart === 1) return 'Hier';
  return date.toLocaleDateString('fr-FR', { day: 'numeric', month: 'long', year: 'numeric' });
}
const quand = (d) => (jour(d) === 'Aujourd’hui' ? heure(d) : new Date(d).toLocaleDateString('fr-FR', { day: '2-digit', month: '2-digit' }));

async function contact(id) {
  return (await noyau.contacts()).contacts.find((c) => c.id === id);
}

function qrCode(texte) {
  const qr = qrcode(0, 'L');
  qr.addData(texte, 'Byte');
  qr.make();
  const n = qr.getModuleCount();
  const echelle = 8;
  const marge = 4;
  const toile = el('canvas', { role: 'img', 'aria-label': 'QR code' });
  toile.width = toile.height = (n + 2 * marge) * echelle;
  const c = toile.getContext('2d');
  c.fillStyle = '#fff';
  c.fillRect(0, 0, toile.width, toile.height);
  c.fillStyle = '#000';
  for (let y = 0; y < n; y++) {
    for (let x = 0; x < n; x++) {
      if (qr.isDark(y, x)) c.fillRect((x + marge) * echelle, (y + marge) * echelle, echelle, echelle);
    }
  }
  return el('div', { class: 'qr' }, toile);
}

/**
 * Ouvre l'appareil photo et rend l'élément à afficher. `lu` est appelé avec chaque code
 * commençant par `prefixe` ; la lecture s'arrête quand il réussit.
 */
function viseur(prefixe, lu) {
  const video = el('video', { playsinline: '', muted: true });
  const cadre = el('div', { class: 'viseur' }, video);
  const toile = document.createElement('canvas');
  const c = toile.getContext('2d', { willReadFrequently: true });
  let flux = null;
  let actif = true;
  let refuse = '';
  const arreter = () => {
    actif = false;
    flux?.getTracks().forEach((p) => p.stop());
  };
  const lire = async () => {
    if (!actif) return;
    if (video.videoWidth) {
      const cote = Math.min(video.videoWidth, video.videoHeight);
      toile.width = toile.height = Math.min(cote, 800);
      c.drawImage(video, (video.videoWidth - cote) / 2, (video.videoHeight - cote) / 2, cote, cote, 0, 0, toile.width, toile.height);
      const image = c.getImageData(0, 0, toile.width, toile.height);
      const code = (await ZXingWASM.readBarcodes(image, { formats: ['QRCode'], maxNumberOfSymbols: 1 }))[0]?.text;
      if (!actif) return;
      if (code && code !== refuse) {
        if (!code.startsWith(prefixe)) {
          refuse = code;
          prevenir('Ce n’est pas le QR code attendu à cette étape.');
        } else {
          try {
            await lu(code);
            return arreter();
          } catch (e) {
            refuse = code;
            prevenir(e.message);
          }
        }
      }
    }
    setTimeout(lire, 120);
  };
  navigator.mediaDevices.getUserMedia({ video: { facingMode: 'environment', width: { ideal: 1280 }, height: { ideal: 1280 } } })
    .then((f) => {
      flux = f;
      if (!actif) return arreter();
      video.srcObject = f;
      return video.play().then(lire);
    })
    .catch(() => {
      if (actif) cadre.replaceWith(el('p', { class: 'alerte' }, 'Appareil photo indisponible. Autorise-le pour System dans les réglages du téléphone, puis reviens ici.'));
    });
  return { cadre, arreter };
}

// --- Écrans -----------------------------------------------------------------

function ecranBienvenue() {
  const nom = el('input', { maxlength: '40', autocomplete: 'off', autocapitalize: 'words' });
  afficher('bienvenue', {},
    el('div', { class: 'corps' },
      el('img', { class: 'logo', src: 'logo.svg', alt: '' }),
      el('h2', {}, 'System'),
      el('p', {}, 'Messagerie de la famille. Personne d’autre ne peut lire vos messages, pas même le relais.'),
      el('label', {}, 'Ton nom, tel que les autres le verront', nom),
      bouton('Continuer', async () => {
        await noyau.definirNom({ nom: nom.value });
        etat.nom = nom.value.trim();
        await ecranListe();
      })));
}

async function ecranListe() {
  const liaison = el('span', { class: 'liaison' });
  const liste = el('ul', { class: 'liste' });
  const vide = el('div', { class: 'corps', hidden: true },
    el('h2', {}, 'Aucune conversation'),
    el('p', {}, 'Pour discuter avec quelqu’un, retrouvez-vous face à face : chacun scanne le téléphone de l’autre.'));
  afficher('liste', {
    async rafraichir() {
      const { contacts } = await noyau.contacts();
      liaison.textContent = !etat.relais ? 'sans relais' : etat.enLigne ? 'en ligne' : 'hors ligne';
      liaison.classList.toggle('hors', !etat.enLigne);
      liste.hidden = !contacts.length;
      vide.hidden = !!contacts.length;
      liste.replaceChildren(...contacts.map((c) => {
        const extrait = c.etat === 'aScanner' ? 'À terminer : scanne son QR code'
          : c.etat === 'enAttente' ? 'À terminer : fais-lui scanner ton QR code'
            : c.dernier ? (c.dernier.envoye ? 'Moi : ' : '') + c.dernier.texte.slice(0, 120) : 'Contact vérifié';
        return el('li', {}, el('button', { type: 'button', onclick: () => ouvrirContact(c) },
          el('span', { class: 'nom' }, c.nom),
          el('span', { class: 'quand' }, c.dernier ? quand(c.dernier.date) : ''),
          el('span', { class: 'extrait' }, extrait),
          c.nonLus ? el('span', { class: 'nombre', 'aria-label': `${c.nonLus} non lus` }, String(c.nonLus)) : null));
      }));
    },
  },
  el('header', { class: 'barre' }, el('h1', {}, 'System'), liaison,
    el('button', { type: 'button', onclick: ecranReglages }, 'Réglages')),
  liste, vide,
  el('div', { class: 'pied' }, bouton('Ajouter quelqu’un', ecranAjout)));
  await vue.rafraichir();
}

function ouvrirContact(c) {
  if (c.etat === 'aScanner') return ecranConfirmer(c.id);
  if (c.etat === 'enAttente') return ecranAttente(c.id);
  return ecranFil(c.id);
}

function ecranAjout() {
  afficher('ajout', { parent: ecranListe });
  ecran.append(barre('Ajouter quelqu’un'), el('div', { class: 'corps' },
    el('p', {}, 'Il faut être face à face. L’un affiche son QR code, l’autre le scanne, puis on inverse.'),
    bouton('Scanner son QR code', ecranScanner),
    etat.relais
      ? bouton('Afficher mon QR code', ecranInviter, 'second')
      : bouton('Configurer le relais', ecranRelais, 'second'),
    etat.relais ? null : el('p', { class: 'discret' }, 'Le premier de la famille configure le relais. Les autres le reçoivent tout seuls en scannant son QR code.')));
}

async function ecranInviter() {
  const { qr } = await noyau.inviter();
  const reste = el('p', { class: 'discret' });
  const fin = Date.now() + 10 * 60e3;
  const decompte = () => {
    const s = Math.max(0, Math.round((fin - Date.now()) / 1000));
    reste.textContent = s ? `Valable encore ${Math.floor(s / 60)} min ${String(s % 60).padStart(2, '0')} s, une seule fois.` : 'QR code expiré.';
    if (!s) {
      clearInterval(minuterie);
      reste.after(bouton('Nouveau QR code', ecranInviter));
    }
  };
  const minuterie = setInterval(decompte, 1000);
  afficher('inviter', { parent: ecranAjout, quitter: () => clearInterval(minuterie) });
  ecran.append(barre('Étape 1 sur 2'), el('div', { class: 'corps' },
    el('p', {}, 'Fais scanner ce QR code depuis System sur l’autre téléphone. La suite s’affichera toute seule.'),
    qrCode(qr), reste));
  decompte();
}

function ecranScanner() {
  afficher('scanner', { parent: ecranAjout });
  const v = viseur('SYSTEM1:', async (code) => {
    const { contact: id } = await noyau.accepter({ qr: code });
    etat = await noyau.etat();
    await ecranAttente(id);
  });
  vue.quitter = v.arreter;
  ecran.append(barre('Étape 1 sur 2'), el('div', { class: 'corps' },
    el('p', {}, 'Vise le QR code affiché sur l’autre téléphone.'), v.cadre));
}

/** Côté invité : notre QR code de confirmation, jusqu'à ce que l'autre l'ait scanné. */
async function ecranAttente(id) {
  const [c, { qr }] = await Promise.all([contact(id), noyau.confirmation()]);
  if (!c) return ecranListe();
  if (c.etat === 'verifie') return ecranFil(id);
  afficher('attente', { parent: ecranListe, contact: id });
  ecran.append(barre('Étape 2 sur 2'), el('div', { class: 'corps' },
    el('p', {}, `Maintenant, fais scanner ce QR code par ${c.nom}. La conversation s’ouvrira toute seule.`),
    qrCode(qr), boutonAbandon(id)));
}

/** Côté invitant : scanner la confirmation de l'autre. */
async function ecranConfirmer(id) {
  const c = await contact(id);
  if (!c) return ecranListe();
  afficher('confirmer', { parent: ecranListe, contact: id });
  const v = viseur('SYSTEM1C:', async (code) => {
    try {
      await noyau.confirmer({ contact: id, qr: code });
    } catch (e) {
      if (e.code !== 'EmpreinteDifferente') throw e;
      v.arreter();
      return ecranAlerte(c.nom);
    }
    await ecranFil(id);
  });
  vue.quitter = v.arreter;
  ecran.append(barre('Étape 2 sur 2'), el('div', { class: 'corps' },
    el('p', {}, `${c.nom} vient de scanner ton QR code. Vise maintenant celui qui s’affiche sur son téléphone.`),
    v.cadre, boutonAbandon(id)));
}

const boutonAbandon = (id) => bouton('Abandonner l’ajout', async () => {
  await noyau.supprimer({ contact: id });
  await ecranListe();
}, 'danger');

function ecranAlerte(nom) {
  afficher('alerte', { parent: ecranListe });
  ecran.append(barre('Ajout refusé'), el('div', { class: 'corps' },
    el('h2', { class: 'alerte' }, 'Les clés ne correspondent pas'),
    el('p', {}, `Le téléphone que tu viens de scanner n’est pas celui qui avait répondu à ton QR code sous le nom « ${nom} ». Quelqu’un d’autre a pu le scanner avant.`),
    el('p', {}, 'Le contact a été supprimé et rien n’a été envoyé. Recommencez avec un nouveau QR code, à l’abri des regards.'),
    bouton('Recommencer', ecranInviter)));
}

async function ecranFil(id) {
  const c = await contact(id);
  if (!c) return ecranListe();
  const fil = el('div', { class: 'fil' });
  const saisie = el('textarea', { rows: '1', 'aria-label': 'Message', placeholder: 'Message', maxlength: '25000' });
  saisie.value = brouillons.get(id) ?? '';
  const ajuster = () => {
    brouillons.set(id, saisie.value);
    saisie.style.height = 'auto';
    saisie.style.height = `${saisie.scrollHeight + 2}px`;
    envoi.disabled = !saisie.value.trim();
  };
  saisie.addEventListener('input', ajuster);
  const envoi = bouton('Envoyer', async () => {
    const texte = saisie.value;
    await noyau.envoyer({ contact: id, texte });
    saisie.value = '';
    saisie.focus();
    await vue.rafraichir?.(true);
  });

  let anciens = [];
  let complet = false;
  const dessiner = (messages, illisibles) => {
    const lignes = [];
    if (!complet && messages.length) {
      lignes.push(bouton('Messages précédents', async () => {
        const { messages: plus } = await noyau.messages({ contact: id, avant: messages[0].seq });
        complet = plus.length < 50;
        anciens = [...plus, ...messages];
        const hauteur = fil.scrollHeight;
        dessiner(anciens, illisibles);
        fil.scrollTop = fil.scrollHeight - hauteur;
      }, 'second'));
    }
    let dernierJour = '';
    for (const m of messages) {
      const j = jour(m.date);
      if (j !== dernierJour) lignes.push(el('p', { class: 'jour' }, dernierJour = j));
      lignes.push(el('div', { class: `message ${m.envoye ? 'moi' : ''}` }, el('p', {}, m.texte),
        el('small', { class: m.statut === 'non remis' ? 'alerte' : '' }, m.envoye ? `${heure(m.date)} · ${m.statut}` : heure(m.date))));
    }
    if (!messages.length) lignes.push(el('p', { class: 'discret' }, `Tu peux écrire à ${c.nom}. Vos clés ont été vérifiées face à face.`));
    if (illisibles) lignes.push(el('p', { class: 'alerte discret' }, `${illisibles} bloc${illisibles > 1 ? 's' : ''} illisible${illisibles > 1 ? 's' : ''} reçu${illisibles > 1 ? 's' : ''} dans cette conversation.`));
    fil.replaceChildren(...lignes);
  };

  afficher('fil', {
    parent: ecranListe,
    contact: id,
    async rafraichir(versLeBas = false) {
      const [{ messages }, frais] = await Promise.all([noyau.messages({ contact: id }), contact(id)]);
      if (vue.contact !== id || vue.nom !== 'fil') return;
      const enBas = versLeBas || fil.scrollHeight - fil.scrollTop - fil.clientHeight < 80;
      if (!anciens.length) complet = messages.length < 50;
      const connus = messages.length ? anciens.filter((m) => m.seq < messages[0].seq) : [];
      anciens = [...connus, ...messages];
      dessiner(anciens, frais?.illisibles ?? 0);
      if (enBas) fil.scrollTop = fil.scrollHeight;
      if (frais?.nonLus && !document.hidden) await noyau.marquerLu({ contact: id });
    },
  });
  ecran.append(barre(c.nom, el('button', { type: 'button', onclick: () => ecranFiche(c) }, 'Infos')),
    fil, el('div', { class: 'saisie' }, saisie, envoi));
  ajuster();
  await vue.rafraichir(true);
}

function ecranFiche(c) {
  afficher('fiche', { parent: () => ecranFil(c.id), contact: c.id });
  ecran.append(barre(c.nom), el('div', { class: 'corps' },
    el('p', {}, 'Contact vérifié face à face. Vos messages sont chiffrés de téléphone à téléphone.'),
    el('p', { class: 'discret' }, 'Supprimer la conversation efface les messages de ce téléphone, pas du sien. Pour vous réécrire, il faudra vous scanner à nouveau, après une suppression des deux côtés.'),
    bouton('Supprimer la conversation', async () => {
      if (!window.confirm(`Supprimer ${c.nom} et tous vos messages de ce téléphone ?`)) return;
      await noyau.supprimer({ contact: c.id });
      brouillons.delete(c.id);
      await ecranListe();
    }, 'danger')));
}

function ecranRelais() {
  const retour = vue.nom === 'reglages' ? ecranReglages : ecranAjout;
  afficher('relais', { parent: retour });
  const enregistrer = async (code) => {
    await noyau.definirRelais({ code });
    etat = await noyau.etat();
    await retour();
    prevenir('Relais enregistré.');
  };
  const v = viseur('SYSTEM1R:', enregistrer);
  vue.quitter = v.arreter;
  const saisie = el('textarea', { rows: '3', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false' });
  ecran.append(barre('Relais'), el('div', { class: 'corps' },
    el('p', {}, 'Scanne le QR code affiché par le relais, ou colle son code.'),
    v.cadre,
    el('label', {}, 'Code du relais (SYSTEM1R:…)', saisie),
    bouton('Enregistrer', () => enregistrer(saisie.value))));
}

async function ecranReglages() {
  etat = await noyau.etat();
  const nom = el('input', { maxlength: '40', autocomplete: 'off', value: etat.nom });
  afficher('reglages', { parent: ecranListe });
  ecran.append(barre('Réglages'), el('div', { class: 'corps' },
    el('label', {}, 'Ton nom', nom),
    bouton('Enregistrer le nom', async () => {
      await noyau.definirNom({ nom: nom.value });
      prevenir('Nom enregistré. Tes contacts actuels gardent l’ancien.');
    }),
    el('h2', {}, 'Relais'),
    el('p', {}, etat.relais ? `${etat.relais} (${etat.enLigne ? 'en ligne' : 'hors ligne'})` : 'Aucun relais configuré.'),
    bouton(etat.relais ? 'Changer de relais' : 'Configurer le relais', ecranRelais, 'second'),
    el('p', { class: 'discret' }, `System ${etat.version}. Isara. Tous droits réservés à Samuel Strentz et Noémie Hudry.`)));
}

// --- Événements ---------------------------------------------------------------

/** Appelé par la touche retour d'Android. Rend false sur l'écran principal. */
window.retour = () => {
  if (!vue.parent) return false;
  Promise.resolve(vue.parent()).catch((e) => prevenir(e.message));
  return true;
};

let enAttente = false;
function rafraichir() {
  if (enAttente) return;
  enAttente = true;
  setTimeout(() => {
    enAttente = false;
    Promise.resolve(vue.rafraichir?.()).catch((e) => prevenir(e.message));
  }, 60);
}

noyau.addListener('changement', rafraichir);
noyau.addListener('liaison', ({ enLigne }) => {
  etat.enLigne = enLigne;
  rafraichir();
});
noyau.addListener('reception', (r) => {
  if (r.genre === 'aScanner' && vue.nom === 'inviter') return ecranConfirmer(r.contact);
  if (r.genre === 'verifie' && vue.nom === 'attente' && vue.contact === r.contact) return ecranFil(r.contact);
  if (r.genre === 'illisible' && !r.contact) prevenir('Une demande d’ajout a été refusée. Si cette personne est déjà dans tes contacts, supprimez-vous d’abord des deux côtés.');
  rafraichir();
});
document.addEventListener('visibilitychange', () => { if (!document.hidden) rafraichir(); });

(async () => {
  try {
    etat = await noyau.etat();
    if (etat.nom) await ecranListe(); else ecranBienvenue();
  } catch (e) {
    afficher('panne', {}, el('div', { class: 'corps' }, el('h2', {}, 'System ne peut pas démarrer'), el('p', {}, e.message)));
  }
})();
