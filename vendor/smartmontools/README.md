# smartmontools (smartctl) intégré

Rusty Smart lit l'état SMART des disques avec `smartctl`, de l'équipe smartmontools.

- Version : 7.5 (2025-04-30), binaire Windows 64 bits sans fenêtre console (`smartctl-nc.exe`).
- Provenance : `smartmontools-7.5.win32-setup.exe`, release officielle
  https://github.com/smartmontools/smartmontools/releases/tag/RELEASE_7_5
- SHA-256 de `smartctl-nc.exe` :
  `3912249c3b329249aa512ce796fd1b64d7cbd8378b68ad2756b39163d9c30b47`
  (identique à `doc/checksums64.txt` du paquet officiel).
- Licence : GNU GPL v2 ou ultérieure (`COPYING.txt`). Code source :
  https://github.com/smartmontools/smartmontools (tag `RELEASE_7_5`).

Sous Windows, ce binaire est intégré à l'exécutable et extrait dans le dossier de
données au premier besoin (somme SHA-256 contrôlée à chaque extraction). Sous Linux,
Rusty Smart utilise le `smartctl` du système (paquet `smartmontools`).
