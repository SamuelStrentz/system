# System : protocole

Messagerie familiale Android (version 10 ou plus récente), chiffrée de bout en bout, avec un relais qui ne sait ni lire les messages ni nommer les gens.

## 1. Contre qui on se protège

| Adversaire | Protégé ? | Comment |
|---|---|---|
| Opérateur, wifi public | Oui, sauf adresse IP et horaires | TLS 1.3 et blocs de taille fixe |
| Relais piraté ou saisi | Contenu : oui. Noms : oui. Adresses IP et horaires : non | Chiffrement de bout en bout, boîtes anonymes |
| Google | Oui | Aucun service Google utilisé |
| Téléphone volé, verrouillé | Oui | Base chiffrée, clé dans le Keystore Android |
| Téléphone infecté ou déverrouillé | **Non** | Aucune messagerie ne peut l'empêcher |
| Membre qui fait une capture d'écran | **Non** | Hors de portée |

## 2. Briques retenues

| Rôle | Choix | Raison |
|---|---|---|
| Chiffrement | vodozemac 0.12 (protocole Olm V1) | Clés renouvelées en continu, bibliothèque auditée en 2022 |
| Enveloppe | XChaCha20-Poly1305 | Cache les en-têtes Olm, ajoute une authentification de 128 bits |
| Appli | Capacitor ; crypto en Rust derrière un module Kotlin | Les clés privées ne passent jamais par la partie web |
| Base locale | SQLCipher | Base entièrement chiffrée |
| Relais | Python et SQLite | Court, relisible, facile à maintenir |

**Version minimale de vodozemac : 0.10.** Les versions antérieures acceptaient une clé nulle, qui rend la clé de session prévisible (signalement public de février 2026). System vérifie aussi ce refus dans ses tests.

## 3. Le relais

Le relais ne connaît que des **boîtes**. Une boîte sert à un seul sens d'une seule relation : Alice et Bob en utilisent deux.

- Chaque boîte a deux secrets aléatoires de 32 octets : un pour **déposer**, un pour **relever**. Le relais n'en garde que l'empreinte SHA-256.
- Un jeton d'accès, identique pour toute la famille, empêche des inconnus de créer des boîtes. Il n'identifie personne.
- Opérations : créer une boîte, déposer, relever, acquitter, supprimer la boîte. Le jeton est exigé dès l'ouverture de la connexion.
- Une relève attend jusqu'à 50 secondes : un message arrive donc aussitôt déposé.
- Un bloc est effacé dès son acquittement, sinon au bout de 30 jours. Aucun journal d'accès ; seul le jour du dépôt est noté, pour cette expiration.
- Les blocs d'une boîte sont rendus dans l'ordre de dépôt.
- Limites : 4 096 octets exactement par bloc, 5 000 blocs par boîte, 60 connexions par adresse IP, blocage temporaire après 20 jetons faux (compteurs en mémoire seulement).

Le certificat TLS est propre au relais. Son empreinte est dans le QR code et l'appli refuse tout autre certificat.

## 4. Ajouter un contact

Il faut être face à face, et **chacun scanne l'autre**.

1. Alice crée une boîte et affiche un QR code, valable 10 minutes et une seule fois : nom d'Alice, adresse et empreinte du relais, jeton d'accès, secret de dépôt, clé d'enveloppe, clés publiques d'identité, clé à usage unique.
2. Bob scanne (les clés d'Alice sont donc sûres), crée sa propre boîte et dépose son premier message chiffré : ses clés d'identité, son nom, l'accès à sa boîte.
3. Bob affiche à son tour un QR code avec l'empreinte de ses clés. Alice le scanne. Si elle correspond, le contact est **vérifié** ; sinon il est supprimé.

L'étape 3 bloque quelqu'un qui aurait photographié le premier QR code. Aucun message ne part ni n'est accepté avant elle.

Une seule invitation est active à la fois : en créer une nouvelle annule la précédente. Le relais étant dans le QR code, toute la famille utilise le même.

## 5. Format d'un message

Tout bloc fait **4 096 octets**, qu'il contienne « ok » ou un long texte.

| Partie | Octets |
|---|---|
| Nonce aléatoire | 24 |
| Contenu chiffré : type (1), longueur (2), message Olm, remplissage | 4 056 |
| Authentification | 16 |

Un message Olm porte au plus 3 800 octets utiles. Au-delà, l'appli découpe, jusqu'à 100 000 octets de texte. Mesuré avec vodozemac 0.12 : le premier message, le plus lourd, fait 3 962 octets et tient dans les 4 053 disponibles.

Contenu utile : identifiant aléatoire de 16 octets, date, type (texte, accusé, invitation, groupe), identifiant de conversation, corps.

**Règles qui ne se négocient pas**

- À l'envoi : chiffrer une fois, enregistrer le bloc, puis déposer. En cas d'échec, renvoyer **le même bloc**.
- À la réception : enregistrer le message et l'état de session dans **une seule transaction**, puis acquitter.
- L'empreinte de chaque bloc traité est gardée 40 jours : un bloc redonné par le relais est acquitté sans être traité deux fois.
- Un identifiant de message déjà vu est ignoré. Un bloc illisible est signalé à l'écran, jamais passé sous silence.
- Au plus 40 messages en retard restent lisibles par série : l'ordre des boîtes doit donc être respecté.

**Statuts** : « envoyé » quand le relais a accepté le bloc, « reçu » quand l'accusé chiffré revient. « Non remis » quand la boîte n'existe plus, par exemple après une suppression. Pas de statut « lu ».

## 6. Groupes

- Un message de groupe est envoyé séparément à chaque membre, dans sa boîte habituelle : 9 dépôts pour 10 personnes.
- Le créateur administre. Chaque changement (nom, ajout, retrait) est une liste de membres numérotée et signée par lui ; un numéro plus ancien est refusé.
- Deux membres qui ne se connaissent pas sont **présentés** par le créateur, qui transmet leurs clés par ses canaux chiffrés. Ils restent « non vérifiés » jusqu'à un scan mutuel.
- Après un retrait, plus personne n'envoie au membre retiré. Il garde les messages déjà reçus.

**Limite** : le relais n'a aucune notion de groupe, mais une salve de dépôts simultanés peut en trahir un. Les dépôts sont donc étalés au hasard sur 0 à 3 secondes, ce qui gêne l'analyse sans l'empêcher.

## 7. Sur le téléphone

- La clé de la base est chiffrée par une clé du Keystore, non exportable.
- Captures d'écran et sauvegarde automatique Android désactivées.
- En 1.0, l'appli ne relève les messages que lorsqu'elle est à l'écran. À partir du lot 4, une connexion permanente remplacera FCM.
- Une même connexion relève toutes les boîtes : le relais peut donc déduire qu'elles appartiennent au même téléphone.
- Une sauvegarde contiendra l'identité, les contacts et l'historique, **jamais les sessions** : réutiliser une ancienne session casserait le chiffrement. Elles seront recréées.

## 8. Reste à trancher

| Question | Avant le lot |
|---|---|
| Recréation des sessions après un changement de téléphone | 6 |
