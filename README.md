# System

Messagerie familiale minimaliste pour Android (10 ou plus récent), chiffrée de bout en bout, avec un relais aveugle.

L'APK est dans `livrables/`. Pour tout mettre en place : [docs/DEPLOIEMENT.md](docs/DEPLOIEMENT.md).

- `docs/PROTOCOLE.md` : protocole, menaces visées et limites
- `noyau/` : chiffrement, sessions et base locale, en Rust
- `relais/` : serveur à héberger, en Python sans dépendance
- `android/` : appli Android, liaison avec le relais et Keystore
- `www/` : écrans
- `logo/` et `icon.png` : logo et icône
- `CHANGELOG.md` : versions ; le numéro de l'APK en est tiré automatiquement

Isara. Tous droits réservés à Samuel Strentz et Noémie Hudry.
