# Déployer System

Trois parties : fabriquer l'APK sur GitHub, démarrer un relais, puis relier les téléphones. Rien à compiler sur ton PC.

## 1. GitHub

### 1.1 Créer la clé de signature (une seule fois)

Android n'accepte une mise à jour que si elle est signée avec la même clé. **Si tu la perds, il faudra désinstaller System partout, donc perdre les conversations.**

Ouvre **Git Bash** dans un dossier privé, **hors du dépôt**, et lance :

```bash
export MSYS_NO_PATHCONV=1
openssl req -x509 -newkey rsa:4096 -sha256 -nodes -days 36500 -subj "/CN=System" -keyout cle.pem -out certificat.pem
openssl pkcs12 -export -name system -inkey cle.pem -in certificat.pem -out system-signature.p12
base64 -w0 system-signature.p12 > system-signature.txt
rm cle.pem certificat.pem
```

La deuxième commande `openssl` demande un mot de passe : choisis-en un long. Garde `system-signature.p12` et ce mot de passe dans ton gestionnaire de mots de passe.

### 1.2 Créer le dépôt et ses secrets

1. Sur GitHub, crée un dépôt vide nommé `system`, sans README. Il peut être public : il ne contient aucun secret.
2. Dans **Settings > Secrets and variables > Actions**, bouton **New repository secret**, ajoute :

| Nom | Valeur |
|---|---|
| `SYSTEM_CLE_BASE64` | tout le contenu de `system-signature.txt` |
| `SYSTEM_MOT_DE_PASSE` | le mot de passe choisi |

3. Supprime `system-signature.txt`.

### 1.3 Envoyer le code

Dans le dossier `system` décompressé :

```bash
git init -b main
git add .
git commit -m "System 1.0.0"
git remote add origin https://github.com/SamuelStrentz/system.git
git push -u origin main
```

### 1.4 Récupérer l'APK

L'onglet **Actions** montre trois travaux :

- **Tests du chiffrement et du relais** : obligatoires pour obtenir l'APK
- **Tests sur un Android émulé** : vérifient le Keystore. S'ils sont rouges, n'installe pas l'APK.
- **APK** : compile, signe, puis dépose `livrables/System-1.0.0.apk` dans le dépôt

Le dépôt dans `livrables/` est automatique, et seule la dernière version est gardée. Fais un `git pull` ensuite. Sur le téléphone, ouvre le fichier depuis GitHub et autorise l'installation depuis cette source.

**Nouvelle version** : elle part toute seule dès qu'une nouvelle section `## x.y.z` arrive en haut du `CHANGELOG.md`. Sans nouveau numéro, les tests tournent mais aucun APK n'est publié. Pour refaire le même numéro : **Actions > System > Run workflow**.

## 2. Le relais

### 2.1 Tester tout de suite, sur ton PC

Pour des téléphones connectés au **même wifi** que le PC. Il faut Python 3.11 ou plus récent, et Git (qui fournit openssl).

```bash
cd relais
pip install segno
ipconfig                       # repère l'adresse IPv4 du PC, par exemple 192.168.1.20
python relais.py preparer --adresse 192.168.1.20:8443
python relais.py servir
```

`preparer` affiche un QR code et un code `SYSTEM1R:…` à entrer dans l'appli. Si Windows demande une autorisation réseau, accepte pour les **réseaux privés**. Laisse la fenêtre ouverte. `python relais.py code` réaffiche le code.

Le dossier `relais/donnees` contient la clé privée du relais. Il est exclu de Git : ne le publie pas.

### 2.2 L'installer sur la Freebox Ultra

**Vérifie d'abord que ta box le permet.** Ouvre Freebox OS (`http://mafreebox.freebox.fr`) et cherche l'icône **VMs**.

- **Icône absente** : les Freebox Ultra livrées récemment n'ont plus les machines virtuelles, et un SSD n'y change rien. Free propose un échange par le SAV, selon les stocks. Sinon, va au 2.3.
- **Icône présente** : il faut un SSD NVMe dans la box (format 2280, M-key, sans dissipateur). Free ne le fournit pas.

Ensuite :

1. **Créer la machine** : dans **VMs**, ajoute une Debian 12 ou plus récente, 1 processeur, 512 Mo de mémoire, 8 Go de disque, démarrage automatique. Note son utilisateur et son mot de passe.
2. **Fixer son adresse** : dans **Paramètres de la Freebox > DHCP > Baux statiques**, attribue-lui une adresse fixe, par exemple 192.168.1.50.
3. **Regarder tes ports** : dans **État de la Freebox > État Internet**, regarde si une plage de ports suit ton adresse IPv4. Si oui, ton adresse est partagée avec d'autres abonnés : choisis un port dans cette plage, par exemple 20443. Tu peux aussi demander gratuitement une « adresse IP V4 fixe full-stack » dans ton Espace Abonné, mais ton adresse changera et l'opération est présentée comme définitive.
4. **Ouvrir le port** : dans **Paramètres de la Freebox > Gestion des ports**, redirige ce port, en TCP, vers le port **8443** de la machine.
5. **Facultatif, donner un nom à la box** : dans **Paramètres de la Freebox > Nom de domaine**, réserve un nom en `.freeboxos.fr`. Il évite de changer l'adresse du relais si ton IP change. L'accès à distance à Freebox OS n'est pas nécessaire : laisse-le désactivé.
6. **Installer le relais**, connecté à la machine en SSH :

```bash
sudo apt-get update && sudo apt-get install -y git
git clone https://github.com/SamuelStrentz/system.git
sudo sh system/relais/installer.sh ton-nom.freeboxos.fr:20443
```

Mets ton adresse et ton port **extérieurs**. Si le dépôt est privé, copie simplement le dossier `relais/` sur la machine.

7. **Tester depuis la 4G**, wifi coupé : dans l'appli, l'état doit passer à « en ligne ». Teste aussi en wifi à la maison.

### 2.3 Sans machine virtuelle

`installer.sh` marche sur n'importe quelle Debian ou Ubuntu : Raspberry Pi, vieux PC portable, ou serveur loué. Chez toi, refais les étapes 2 à 7. Sur un serveur loué, l'hébergeur voit les adresses IP et les horaires, jamais les messages.

### 2.4 Passer du PC à la machine définitive

Pour garder les contacts créés pendant tes essais, arrête les deux relais, puis copie le contenu de `relais/donnees` dans `/var/lib/system-relais` avant de relancer l'installateur :

```bash
sudo systemctl stop system-relais
sudo cp donnees/* /var/lib/system-relais/
sudo chown -R system-relais:system-relais /var/lib/system-relais
sudo sh system/relais/installer.sh ton-nom.freeboxos.fr:20443
```

Chaque téléphone doit ensuite entrer le nouveau code dans **Réglages > Changer de relais**. Avec peu de contacts, il est plus simple de repartir de zéro.

### 2.5 Entretien

| Besoin | Commande |
|---|---|
| Réafficher le code | `sudo -u system-relais python3 /opt/system-relais/relais.py --dossier /var/lib/system-relais code` |
| Voir l'état | `systemctl status system-relais` |
| Mettre à jour | `git -C system pull`, puis relancer `installer.sh` avec la même adresse |
| Sauvegarder | copier `/var/lib/system-relais` en lieu sûr |

Sans sauvegarde, perdre cette machine oblige toute la famille à se scanner à nouveau. Les messages déjà reçus restent sur les téléphones.

## 3. Premiers pas dans l'appli

1. **Premier téléphone** : entre ton nom, puis **Ajouter quelqu'un > Configurer le relais** et scanne le code du relais.
2. **Ajouter quelqu'un > Afficher mon QR code**. L'autre personne installe System, entre son nom, puis **Ajouter quelqu'un > Scanner son QR code**.
3. Les écrans s'inversent : à toi de scanner le sien. La conversation s'ouvre des deux côtés.

Les autres n'ont pas à configurer le relais : ils le reçoivent dans le QR code.

**Limite de la 1.0** : les messages n'arrivent que lorsque l'appli est ouverte à l'écran. Ils attendent sur le relais entre-temps, 30 jours au plus. L'arrière-plan arrive avec la 1.1.
