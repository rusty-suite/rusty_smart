# Changelog

Toutes les modifications notables de ce projet sont documentées ici.

Le format suit [Keep a Changelog](https://keepachangelog.com/fr/1.1.0/)
et le projet respecte le [Versionnage sémantique](https://semver.org/lang/fr/) :
`MAJEUR.MINEUR.CORRECTIF`, tags Git `vX.Y.Z` identiques à la version de `Cargo.toml`.

## [Non publié]

## [0.5.2] - 2026-12-14

### Corrigé
- Compilation Linux : le compilateur Rust 1.94 plantait (erreur interne) sur le code propre à Windows inutilisé sous Linux ; l'avertissement « code mort » est désactivé pour ce module hors Windows.

## [0.5.1] - 2026-12-14

### Corrigé
- Le programme ne lance plus PowerShell ni `net session`, lancements qui faisaient réagir les antivirus. Sous Windows, la santé des disques est lue par WMI (disques physiques, compteurs de fiabilité, prédiction de panne, pilote Intel RST) et par l'API du journal système. Le test et la demande des droits d'administration passent par le kit (`rusty_core::elevate`).

### Modifié
- Kit Rusty Suite mis à jour en v0.26.0 (il était en v0.14.0).


## [0.5.0] - 2026-12-07

### Ajouté
- Disques sans données SMART (cartes SD et CompactFlash, clés USB, boîtiers USB non reconnus) : au lieu de « Inconnu », vérification automatique de la mémoire par relecture de 64 zones réparties sur tout le support (lecture seule, quelques secondes, droits administrateur), avec un verdict bon / à surveiller / critique.

### Modifié
- Analyse des cartes mémoire : une zone lente n'est comptée que si elle reste lente à une seconde lecture (évite les fausses alertes dues à un ralentissement passager du système).

## [0.4.0] - 2026-12-06

### Ajouté
- Page « Cartes mémoire » : état des cartes CompactFlash, SD et clés USB qui ne transmettent pas de données SMART, vérifié par une relecture complète de la carte (sans aucune écriture) — secteurs illisibles situés au secteur près, zones anormalement lentes, verdict bonne / usée / défectueuse ; test arrêtable à tout moment.

## [0.3.9] - 2026-12-04

### Modifié
- Kit Rusty Suite v0.14.0 : la mise à jour automatique sous Linux installe le paquet .deb publié (le binaire brut n'est plus publié).

### Corrigé
- Linux : le logo du programme s'affiche dans le dock et la barre des tâches (identifiant d'application = lanceur du paquet .deb).

## [0.3.8] - 2026-12-01

### Corrigé
- Accents corrects dans les informations fournies par Windows (nom du disque…).

## [0.3.7] - 2026-12-01

### Ajouté
- Disques lus par Windows (pilote qui bloque smartctl, comme Intel RST VMD) : section « Informations de Windows » avec la température maximale atteinte, les erreurs de lecture et d'écriture (totales, corrigées, non corrigées), les latences maximales, la date de fabrication, les cycles de chargement, l'état de fonctionnement et la prédiction de panne du pilote.
- Erreurs de disque du journal système des 30 derniers jours (blocs défectueux, erreurs matérielles, réinitialisations, délais dépassés, système de fichiers endommagé), regroupées et datées ; elles entrent dans le bilan.

## [0.3.6] - 2026-12-01

### Corrigé
- SSD NVMe derrière le pilote Intel RST VMD (« code 2 ») : le pilote bloque les commandes SMART directes. Trois réponses :
  - autre chemin d'accès NVMe essayé (`/dev/nvmeN`, port SCSI du pilote), accepté par certains pilotes ;
  - sinon, données de santé fournies par Windows (état, température, usure, heures, erreurs non corrigées), affichées comme « Données limitées, fournies par Windows » ; auto-tests indisponibles, expliqué ;
  - sinon, message clair qui nomme le pilote Intel RST VMD, avec l'avertissement sur la désactivation de VMD dans le BIOS.

## [0.3.5] - 2026-12-01

### Corrigé
- Disques non lus même en administrateur : quand le type annoncé par smartctl ne donne aucune donnée (SSD NVMe annoncé « ata » ou « scsi » derrière Intel RST / VMD, disque USB…), tous les modes de lecture sont essayés (nvme, auto, sat, ata, scsi, ponts USB), et non plus seulement pour les disques USB.

## [0.3.4] - 2026-11-30

### Modifié
- Recherche des mises à jour à chaque démarrage (et non plus une fois par jour) : une nouvelle version est proposée dès le lancement suivant (kit rusty_kit v0.7.0).

## [0.3.3] - 2026-11-30

### Corrigé
- Disque vu comme « SCSI » par Windows (SSD NVMe derrière un pilote du fabricant ou un
  contrôleur Intel RST / VMD) affiché « ne peut pas être lu » même en administrateur :
  les modes `nvme` puis `auto` sont maintenant essayés avant les modes USB.
- Le message « ne peut pas être lu » donne toujours une cause (code de smartctl) et le
  journal garde le détail de chaque lecture refusée (sans numéro de série).

## [0.3.2] - 2026-11-30

### Modifié
- Mise à jour : animation de travail pendant le téléchargement et l'installation, fenêtre maintenue ouverte (kit rusty_kit v0.6.0).

## [0.3.1] - 2026-11-30

### Corrigé
- Kit rusty_kit v0.5.1 : un fichier de réglages illisible est sauvegardé avant d'être remplacé.

## [0.3.0] - 2026-11-29

### Ajouté
- Export du rapport en PDF multi-page dans la langue active (verdict et raisons, identité, secteurs sains, température, heures de fonctionnement, attributs SMART ou santé NVMe, auto-tests, date et version) : bouton dans la barre d'outils et sur la page Rapport, raccourcis Ctrl+E et Ctrl+P, Ctrl+Entrée sur la page Rapport.
- Option « Inclure le numéro de série » propre au PDF, activée par défaut.
- Police Inter intégrée pour le PDF.

### Modifié
- Kit rusty_kit v0.5.0 : vérification des mises à jour sans API GitHub, une fois par 24 h au plus, et bouton « Vérifier maintenant » dans les Paramètres.
- L'export PDF se fait en tâche de fond, avec un indicateur « en cours » dans la barre d'outils.
- Les écrans Détails et le rapport Markdown partagent les mêmes lignes d'identité (secteurs, format, interface dans le Markdown).

### Corrigé
- Le statut final (point vert ou rouge) des chargements courts (lancement d'auto-test, export PDF, vérification des mises à jour) reste visible 1 s.

## [0.2.0] - 2026-11-29

### Ajouté
- Fenêtre Paramètres (rouage) avec le réglage « Rechercher les mises à jour », enregistré et respecté au démarrage.

### Modifié
- Nouvelle icône de l'application (fenêtre, exécutable Windows, SVG source dans `assets/img/logo-app.svg`).
- Kit rusty_kit passé en v0.4.0.

### Corrigé
- Après une mise à jour, la nouvelle version se relance correctement (rusty_kit v0.4.0).

## [0.1.1] - 2026-11-28

### Ajouté
- Vue d'ensemble et détails : nombre de secteurs sains sur le total (disques ATA) et
  réserve disponible (SSD NVMe).

### Corrigé
- Disques USB sans données SMART en mode automatique (par exemple Toshiba MQ01UBD100) :
  les modes SAT et les ponts USB connus sont essayés, le premier qui répond est gardé.

## [0.1.0] - 2026-11-28

### Ajouté
- Première version : état SMART de tous les disques (SATA, NVMe, USB selon le boîtier)
  avec smartctl 7.5 intégré sous Windows et celui du système sous Linux.
- Vue d'ensemble avec verdict (bon, à surveiller, critique, inconnu) et raisons lisibles.
- Détails : identité, usage, santé NVMe, attributs ATA aux noms traduits.
- Auto-tests court et long, avancement relu automatiquement.
- Rapport Markdown ou JSON, copie ; numéro de série exclu par défaut.
- Relance avec les droits administrateur (Windows) ou root (Linux) quand ils manquent.
- Mode démonstration `--demo <dossier>` sur des sorties JSON enregistrées.
- Interface Rusty Suite (rusty_kit v0.3.1), 7 langues, mise à jour intégrée vérifiée
  (SHA-256) avec retour arrière, instance unique, programme portable.
