//! Vérification rapide de la mémoire des disques **sans données SMART** (cartes SD et
//! CompactFlash, clés USB, boîtiers USB que smartctl ne sait pas interroger).
//!
//! Plutôt qu'un verdict « inconnu », le programme relit [`media::QUICK_ZONES`] zones
//! réparties sur toute la mémoire (lecture seule, quelques secondes) et en tire un verdict :
//! bon, à surveiller (zones anormalement lentes) ou critique (secteurs illisibles). Un disque
//! à la fois, en arrière-plan. La lecture directe demande les droits administrateur / root ;
//! sans eux, l'interface propose de relancer le programme.
//!
//! Le test complet (toute la surface) reste dans la page « Cartes mémoire ».

use crate::app::Entry;
use crate::health::{assess, Level};
use crate::media::{self, ReadCheck, ScanError};
use crate::smartctl::Error;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{channel, Receiver};

/// État de la vérification d'un disque.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Running,
    Done(ReadCheck),
    Failed(ScanError),
}

/// Vérifications des disques, par nom smartctl (`/dev/sdb`).
#[derive(Default)]
pub struct QuickChecks {
    by_dev: HashMap<String, State>,
    rx: Option<(String, Receiver<Result<ReadCheck, ScanError>>)>,
}

impl QuickChecks {
    pub fn state(&self, dev: &str) -> Option<&State> {
        self.by_dev.get(dev)
    }

    /// Nouvelle lecture des disques (F5, carte changée) : tout est revérifié.
    pub fn clear(&mut self) {
        self.by_dev.clear();
        self.rx = None;
    }

    pub fn running(&self) -> bool {
        self.rx.is_some()
    }

    /// Relève le résultat en cours, l'ajoute aux disques, puis lance la vérification du
    /// disque suivant qui en a besoin (seulement avec les droits nécessaires).
    pub fn poll(&mut self, entries: &mut [Entry], elevated: bool, ctx: &egui::Context) {
        if let Some((dev, rx)) = &self.rx {
            if let Ok(r) = rx.try_recv() {
                let state = match r {
                    Ok(rc) => State::Done(rc),
                    Err(e) => State::Failed(e),
                };
                self.by_dev.insert(dev.clone(), state);
                self.rx = None;
            }
        }
        for e in entries.iter_mut() {
            if let (Ok(d), Some(State::Done(rc))) = (&mut e.result, self.by_dev.get(&e.dev.name)) {
                d.read_check = Some(rc.clone());
            }
        }
        if self.rx.is_some() || !elevated {
            return;
        }
        let Some((dev, path)) = entries.iter().filter(|e| needs_check(e) && !self.by_dev.contains_key(&e.dev.name)).find_map(|e| media::raw_path(&e.dev.name).map(|p| (e.dev.name.clone(), p))) else {
            return;
        };
        let known_size = entries.iter().find(|e| e.dev.name == dev).and_then(|e| e.result.as_ref().ok()).and_then(|d| d.capacity_bytes);
        let (tx, rx) = channel();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(check(&path, known_size));
            ctx2.request_repaint();
        });
        self.by_dev.insert(dev.clone(), State::Running);
        self.rx = Some((dev, rx));
    }
}

/// Le disque n'a rien dit de sa santé : pas de données SMART (verdict « inconnu »), ou
/// smartctl n'a pas pu l'interroger (pont USB inconnu, lecteur de cartes…). Les disques
/// refusés faute de droits sont exclus : ils seront relus avec les droits.
pub fn needs_check(e: &Entry) -> bool {
    match &e.result {
        Ok(d) => d.nvme.is_none() && assess(&crate::model::Disk { read_check: None, ..d.clone() }).level == Level::Unknown,
        Err(Error::NeedsAdmin) => false,
        Err(_) => true,
    }
}

/// Disque sans autre information que le résultat de la lecture : bilan des disques que
/// smartctl n'a pas pu interroger du tout (l'entrée est en erreur).
pub fn as_disk(rc: &ReadCheck) -> crate::model::Disk {
    crate::model::Disk { smart_available: Some(false), read_check: Some(rc.clone()), ..Default::default() }
}

/// Lit les zones de vérification du disque `path` (lecture seule).
fn check(path: &str, known_size: Option<u64>) -> Result<ReadCheck, ScanError> {
    let (size, sector) = match (media::geometry(path), known_size) {
        (Some(g), _) => g,
        (None, Some(s)) => (s, media::SECTOR),
        (None, None) => return Err(ScanError::Open(String::new())),
    };
    let mut f = match media::open_read(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Err(ScanError::NeedsAdmin),
        Err(e) => return Err(ScanError::Open(e.to_string())),
    };
    let offsets = media::sample_offsets(size, media::QUICK_ZONES);
    let r = media::sample_scan(&mut f, size, sector, &offsets, &AtomicBool::new(false));
    if r.read == 0 && r.bad_sectors == 0 {
        return Err(ScanError::Open(String::new()));
    }
    Ok(ReadCheck::from_report(&r, offsets.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DeviceRef, Disk};

    fn entry(result: Result<Disk, Error>) -> Entry {
        Entry { dev: DeviceRef { name: "/dev/sdb".into(), dev_type: "sat".into(), protocol: "ATA".into(), open_error: None }, result }
    }

    #[test]
    fn only_disks_without_health_data_are_checked() {
        assert!(needs_check(&entry(Ok(Disk { smart_available: Some(false), ..Default::default() }))));
        assert!(!needs_check(&entry(Ok(Disk { smart_passed: Some(true), ..Default::default() }))));
        assert!(!needs_check(&entry(Err(Error::NeedsAdmin))));
        assert!(needs_check(&entry(Err(Error::NotFound))));
    }
}
