# Rusty Smart

Check the health of every disk in a few seconds: SATA and NVMe SSDs, hard disk drives,
and USB disks whose enclosure passes SMART data through. Part of the **Rusty Suite**.

*Français plus bas.*

## Features

- **Overview**: one card per disk with a clear verdict (Good, Keep an eye on it,
  Critical, Unknown) and the reasons behind it, in plain words.
- **Details**: identity, usage (power-on time, power cycles, temperature), NVMe health
  (wear, spare, data written, media errors) or the full table of ATA attributes with
  translated names.
- **Self-tests**: start a short or long test; the disk runs it by itself and the
  progress is refreshed automatically.
- **Report**: Markdown or JSON export, or copy to the clipboard. Serial numbers are left
  out unless you ask for them.
- 7 languages (EN, FR, DE, IT, CH-fr, CH-de, CH-it), Rusty Suite interface, built-in
  update with SHA-256 check and automatic rollback.
- **Portable**: a single executable; data in `rusty_smart-data` next to it.

## How the verdict is built

| Sign | Verdict |
|---|---|
| The disk reports itself as failing, attribute below its threshold now | Critical |
| Pending or offline uncorrectable sectors | Critical |
| NVMe critical warning, spare below threshold, wear at 100 % or more | Critical |
| Last self-test failed | Critical |
| Reallocated sectors, reported uncorrectable errors, CRC errors (cable) | Keep an eye on it |
| Wear at 90 % or more, NVMe media errors | Keep an eye on it |
| Temperature at or above 55 °C (hard disk) / 70 °C (SSD) | Keep an eye on it |

## Requirements

- Reading SMART data needs **administrator rights** (Windows) or **root** (Linux). The
  program starts without them and offers to restart with them.
- **Windows**: nothing to install. `smartctl` 7.5 (smartmontools) is built in.
- **Linux**: install `smartmontools` (`sudo apt install smartmontools`).

`rusty_smart --demo <folder>` shows saved `smartctl -x --json` outputs instead of the
real disks (screenshots, analysing a report sent by someone else).

## Licence

GNU GPL v3 or later. The built-in `smartctl` comes from
[smartmontools](https://github.com/smartmontools/smartmontools) (GPL v2 or later);
see [vendor/smartmontools](vendor/smartmontools/README.md) for its version, origin and
checksum.

---

# Rusty Smart (français)

Vérifiez la santé de tous vos disques en quelques secondes : SSD SATA et NVMe, disques
durs, et disques USB dont le boîtier transmet les données SMART.

- **Vue d'ensemble** : une carte par disque avec un verdict clair et ses raisons.
- **Détails** : identité, usage, santé NVMe ou tableau complet des attributs ATA traduits.
- **Auto-tests** : test court ou long, avancement relu automatiquement.
- **Rapport** : export Markdown ou JSON, copie ; numéro de série exclu par défaut.
- 7 langues, interface Rusty Suite, mise à jour intégrée vérifiée, **portable**.

La lecture SMART demande les droits administrateur (Windows) ou root (Linux) : le
programme propose de se relancer avec. Sous Windows, `smartctl` est intégré ; sous Linux,
installez `smartmontools`.
