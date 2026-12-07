//! Cartes mémoire et supports amovibles (CompactFlash, SD, clés USB…) : la plupart ne
//! transmettent aucune donnée SMART (surtout derrière un lecteur USB). Leur état se vérifie
//! donc **directement sur la mémoire** : toute la surface est relue, bloc par bloc.
//!
//! - [`list`] : supports amovibles du poste (taille, connexion, modèle).
//! - [`read_scan`] : test de lecture, **sans rien écrire** : chaque bloc est lu ; un bloc
//!   illisible est relu secteur par secteur pour situer les secteurs défectueux ; un bloc
//!   anormalement lent (bien plus lent que la vitesse habituelle de la carte) signale une
//!   zone usée ou fragile.
//!
//! La lecture directe d'un disque demande les droits d'administration (Windows) ou l'accès
//! au périphérique (Linux : `root` ou groupe `disk`).

use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Instant;

/// Taille d'un bloc de lecture (multiple de toutes les tailles de secteur courantes).
pub const BLOCK: u64 = 1024 * 1024;
/// Taille de secteur par défaut (si le support ne l'annonce pas).
pub const SECTOR: u64 = 512;
/// Secteurs défectueux gardés dans le rapport (au-delà : seulement comptés).
const MAX_BAD_KEPT: usize = 2000;
/// Un bloc est « lent » s'il est lu à moins de cette part de la vitesse médiane.
const SLOW_RATIO: f64 = 0.25;

/// Un support amovible.
#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    /// Chemin du périphérique (`\\.\PhysicalDrive3`, `/dev/sdb`).
    pub path: String,
    /// Fabricant et modèle annoncés.
    pub model: String,
    /// Taille en octets (0 : lecteur sans carte).
    pub size: u64,
    /// Connexion (`USB`, `SD`, `MMC`, `ATA`…).
    pub bus: String,
    /// Taille d'un secteur logique : les lectures directes doivent en être des multiples.
    pub sector: u64,
}

/// Avancement d'un test.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    pub bad_sectors: u64,
    pub slow_blocks: u64,
    /// Vitesse du dernier bloc (Mo/s).
    pub speed: f64,
}

/// Verdict du test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Tout a été lu, à vitesse régulière.
    Good,
    /// Tout a été lu, mais des zones sont anormalement lentes (usure).
    Degraded,
    /// Des secteurs sont illisibles : données en danger, carte à remplacer.
    Failing,
}

impl Verdict {
    pub fn key(self) -> &'static str {
        match self {
            Verdict::Good => "media.verdict_good",
            Verdict::Degraded => "media.verdict_degraded",
            Verdict::Failing => "media.verdict_failing",
        }
    }
}

/// Résultat d'un test de lecture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScanReport {
    pub size: u64,
    pub sector: u64,
    /// Octets parcourus (moins que `size` si le test a été arrêté).
    pub read: u64,
    pub bad_sectors: u64,
    /// Premiers secteurs illisibles (position en octets).
    pub bad_offsets: Vec<u64>,
    pub slow_blocks: u64,
    /// Vitesses de lecture (Mo/s).
    pub min_speed: f64,
    pub avg_speed: f64,
    pub max_speed: f64,
    pub seconds: f64,
    pub cancelled: bool,
}

impl ScanReport {
    pub fn verdict(&self) -> Verdict {
        if self.bad_sectors > 0 {
            Verdict::Failing
        } else if self.slow_blocks > 0 && self.slow_blocks * 100 >= self.blocks().max(1) {
            // Plus de 1 % des blocs lents : usure marquée.
            Verdict::Degraded
        } else {
            Verdict::Good
        }
    }

    fn blocks(&self) -> u64 {
        self.read.div_ceil(BLOCK)
    }
}

/// Lit `size` octets de `dev` (bloc par bloc), sans jamais écrire. Un bloc illisible est
/// relu par secteurs de `sector` octets. `cancel` arrête le test ; `progress` est appelé
/// après chaque bloc.
///
/// Sous Linux, une carte déjà lue peut être servie en partie par le cache du système : le
/// test est le plus parlant juste après l'insertion de la carte.
pub fn read_scan<D: Read + Seek>(dev: &mut D, size: u64, sector: u64, cancel: &AtomicBool, mut progress: impl FnMut(&Progress)) -> ScanReport {
    let start = Instant::now();
    let sector = if sector == 0 || !BLOCK.is_multiple_of(sector) { SECTOR } else { sector };
    let mut report = ScanReport { size, sector, ..Default::default() };
    let mut buf = vec![0u8; BLOCK as usize];
    let mut speeds: Vec<f64> = Vec::new();
    // Médiane des vitesses, recalculée tous les 64 blocs (trier à chaque bloc coûterait
    // trop cher sur une grande carte).
    let mut median = 0.0;
    let mut offset = 0u64;
    while offset < size {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let len = BLOCK.min(size - offset) as usize;
        let t = Instant::now();
        let ok = dev.seek(SeekFrom::Start(offset)).is_ok() && dev.read_exact(&mut buf[..len]).is_ok();
        let secs = t.elapsed().as_secs_f64().max(1e-6);
        if ok {
            let speed = len as f64 / secs / 1_000_000.0;
            // Lenteur jugée d'après la médiane des blocs déjà lus (après 32 blocs de mise en route).
            if speeds.len() >= 32 && speeds.len() % 64 == 32 {
                let mut sorted = speeds.clone();
                sorted.sort_by(|a, b| a.total_cmp(b));
                median = sorted[sorted.len() / 2];
            }
            if median > 0.0 && speed < median * SLOW_RATIO {
                report.slow_blocks += 1;
            }
            speeds.push(speed);
        } else {
            // Bloc illisible : relu secteur par secteur pour situer les secteurs défectueux.
            let mut one = vec![0u8; sector as usize];
            let mut pos = offset;
            while pos < offset + len as u64 && !cancel.load(Ordering::Relaxed) {
                let good = dev.seek(SeekFrom::Start(pos)).is_ok() && dev.read_exact(&mut one).is_ok();
                if !good {
                    report.bad_sectors += 1;
                    if report.bad_offsets.len() < MAX_BAD_KEPT {
                        report.bad_offsets.push(pos);
                    }
                }
                pos += sector;
            }
        }
        offset += len as u64;
        report.read = offset;
        progress(&Progress { done: offset, total: size, bad_sectors: report.bad_sectors, slow_blocks: report.slow_blocks, speed: speeds.last().copied().unwrap_or(0.0) });
    }
    if !speeds.is_empty() {
        report.min_speed = speeds.iter().copied().fold(f64::INFINITY, f64::min);
        report.max_speed = speeds.iter().copied().fold(0.0, f64::max);
        report.avg_speed = speeds.iter().sum::<f64>() / speeds.len() as f64;
    }
    report.seconds = start.elapsed().as_secs_f64();
    report
}

/// Ouvre un support en lecture seule (jamais en écriture).
pub fn open_read(path: &str) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new().read(true).open(path)
}

/// Message du test vers l'interface.
enum Event {
    Progress(Progress),
    Done(Result<ScanReport, ScanError>),
}

/// Échec avant le test (le support n'a pas pu être ouvert).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanError {
    /// Accès refusé : droits d'administration (Windows) ou root (Linux) nécessaires.
    NeedsAdmin,
    /// Autre erreur d'ouverture (carte retirée…), avec le détail du système.
    Open(String),
}

/// Test de lecture qui tourne en tâche de fond ; l'interface le relit à chaque image.
pub struct ScanJob {
    pub media: Media,
    pub progress: Progress,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Event>,
}

impl ScanJob {
    /// Ouvre le support **en lecture seule** et lance le test dans un fil séparé.
    pub fn start(media: Media) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (m, stop) = (media.clone(), cancel.clone());
        std::thread::spawn(move || {
            let result = match open_read(&m.path) {
                Ok(mut f) => {
                    // Avancement envoyé au plus 5 fois par seconde : l'interface n'en
                    // affiche pas davantage.
                    let mut last = Instant::now();
                    Ok(read_scan(&mut f, m.size, m.sector, &stop, |p| {
                        if last.elapsed().as_millis() >= 200 {
                            last = Instant::now();
                            let _ = tx.send(Event::Progress(p.clone()));
                        }
                    }))
                }
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Err(ScanError::NeedsAdmin),
                Err(e) => Err(ScanError::Open(e.to_string())),
            };
            let _ = tx.send(Event::Done(result));
        });
        let progress = Progress { total: media.size, ..Default::default() };
        ScanJob { media, progress, cancel, rx }
    }

    /// Demande l'arrêt (pris en compte au bloc suivant).
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn stopping(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Relit les messages du test ; renvoie le résultat une fois le test terminé.
    pub fn poll(&mut self) -> Option<Result<ScanReport, ScanError>> {
        loop {
            match self.rx.try_recv() {
                Ok(Event::Progress(p)) => self.progress = p,
                Ok(Event::Done(r)) => return Some(r),
                Err(TryRecvError::Empty) => return None,
                // Fil arrêté sans réponse (ne devrait pas arriver) : test interrompu.
                Err(TryRecvError::Disconnected) => return Some(Err(ScanError::Open(String::new()))),
            }
        }
    }
}

/// Supports amovibles du poste.
pub fn list() -> Vec<Media> {
    imp::list()
}

/// Zones lues par la vérification rapide d'un disque sans SMART.
pub const QUICK_ZONES: usize = 64;

/// Résultat d'une vérification de la mémoire, gardé avec le disque (bilan, rapport).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ReadCheck {
    /// Zones lues (vérification rapide) ; 0 : toute la surface.
    pub zones: usize,
    pub bytes_read: u64,
    pub bad_sectors: u64,
    pub slow_blocks: u64,
    /// Vitesse moyenne (Mo/s).
    pub avg_speed: f64,
}

impl ReadCheck {
    pub fn from_report(r: &ScanReport, zones: usize) -> Self {
        ReadCheck { zones, bytes_read: r.read, bad_sectors: r.bad_sectors, slow_blocks: r.slow_blocks, avg_speed: r.avg_speed }
    }

    pub fn verdict(&self) -> Verdict {
        ScanReport { read: self.bytes_read, bad_sectors: self.bad_sectors, slow_blocks: self.slow_blocks, ..Default::default() }.verdict()
    }
}

/// Positions des `zones` blocs lus par une vérification rapide : le début, la fin et des
/// zones régulièrement réparties entre les deux (multiples de `BLOCK`).
pub fn sample_offsets(size: u64, zones: usize) -> Vec<u64> {
    let blocks = size / BLOCK;
    if blocks == 0 {
        return vec![0];
    }
    let n = (zones as u64).min(blocks).max(1);
    let mut v: Vec<u64> = (0..n).map(|i| if n == 1 { 0 } else { i * (blocks - 1) / (n - 1) * BLOCK }).collect();
    v.dedup();
    v
}

/// Vérification rapide : seulement les blocs de `offsets` (voir [`sample_offsets`]), avec la
/// même recherche des secteurs illisibles que [`read_scan`]. Lecture seule.
pub fn sample_scan<D: Read + Seek>(dev: &mut D, size: u64, sector: u64, offsets: &[u64], cancel: &AtomicBool) -> ScanReport {
    let start = Instant::now();
    let sector = if sector == 0 || !BLOCK.is_multiple_of(sector) { SECTOR } else { sector };
    let mut report = ScanReport { size, sector, ..Default::default() };
    let mut buf = vec![0u8; BLOCK as usize];
    // (zone, longueur, vitesse) des zones lues sans erreur.
    let mut speeds: Vec<(u64, usize, f64)> = Vec::new();
    for &offset in offsets {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let len = BLOCK.min(size.saturating_sub(offset)) as usize;
        if len == 0 {
            continue;
        }
        let t = Instant::now();
        let ok = dev.seek(SeekFrom::Start(offset)).is_ok() && dev.read_exact(&mut buf[..len]).is_ok();
        if ok {
            speeds.push((offset, len, len as f64 / t.elapsed().as_secs_f64().max(1e-6) / 1_000_000.0));
        } else {
            let mut one = vec![0u8; sector as usize];
            let mut pos = offset;
            while pos < offset + len as u64 {
                if !(dev.seek(SeekFrom::Start(pos)).is_ok() && dev.read_exact(&mut one).is_ok()) {
                    report.bad_sectors += 1;
                    if report.bad_offsets.len() < MAX_BAD_KEPT {
                        report.bad_offsets.push(pos);
                    }
                }
                pos += sector;
            }
        }
        report.read += len as u64;
    }
    if !speeds.is_empty() {
        let speeds_only: Vec<f64> = speeds.iter().map(|z| z.2).collect();
        report.avg_speed = speeds_only.iter().sum::<f64>() / speeds_only.len() as f64;
        report.min_speed = speeds_only.iter().copied().fold(f64::INFINITY, f64::min);
        report.max_speed = speeds_only.iter().copied().fold(0.0, f64::max);
        // Zone lente : bien plus lente que la vitesse médiane des zones lues. Avec peu de
        // zones, un seul ralentissement passager (système occupé, mise en veille du lecteur)
        // pèserait plus de 1 % : chaque zone lente est relue une fois et n'est comptée que si
        // elle reste lente.
        let mut sorted = speeds_only;
        sorted.sort_by(|a, b| a.total_cmp(b));
        let limit = sorted[sorted.len() / 2] * SLOW_RATIO;
        report.slow_blocks = speeds
            .iter()
            .filter(|(_, _, s)| *s < limit)
            .filter(|&&(offset, len, _)| {
                let t = Instant::now();
                let ok = dev.seek(SeekFrom::Start(offset)).is_ok() && dev.read_exact(&mut buf[..len]).is_ok();
                !ok || (len as f64 / t.elapsed().as_secs_f64().max(1e-6) / 1_000_000.0) < limit
            })
            .count() as u64;
    }
    report.seconds = start.elapsed().as_secs_f64();
    report
}

/// Chemin de lecture directe d'un disque à partir du nom donné par smartctl :
/// `/dev/sdb` (Linux) ; sous Windows, smartctl nomme `PhysicalDriveN` `/dev/sd` + lettre
/// (`/dev/sda` = 0). `None` pour un nom non reconnu (NVMe, contrôleur RAID…).
pub fn raw_path(smart_name: &str) -> Option<String> {
    let letters = smart_name.strip_prefix("/dev/sd")?;
    if letters.is_empty() || !letters.chars().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    if cfg!(windows) {
        // a..z = 0..25, aa = 26… (même numérotation que smartctl).
        let n = letters.bytes().fold(0usize, |acc, b| acc * 26 + (b - b'a') as usize + 1) - 1;
        Some(format!("\\\\.\\PhysicalDrive{n}"))
    } else {
        Some(smart_name.to_string())
    }
}

/// Taille (octets) et taille de secteur d'un disque, lues sans droits particuliers.
pub fn geometry(path: &str) -> Option<(u64, u64)> {
    imp::geometry(path)
}

#[cfg(windows)]
mod imp {
    use super::Media;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceProperty, DISK_GEOMETRY_EX, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    /// Types de connexion (STORAGE_BUS_TYPE) retenus comme amovibles.
    const BUS_USB: i32 = 7;
    const BUS_SD: i32 = 12;
    const BUS_MMC: i32 = 13;

    fn bus_name(b: i32) -> &'static str {
        match b {
            1 => "SCSI",
            3 => "ATA",
            BUS_USB => "USB",
            8 => "SSA",
            11 => "SATA",
            BUS_SD => "SD",
            BUS_MMC => "MMC",
            17 => "NVMe",
            _ => "?",
        }
    }

    /// Chaîne ASCII à `offset` dans la réponse (0 : absente).
    fn ascii_at(buf: &[u8], offset: u32) -> String {
        let o = offset as usize;
        if o == 0 || o >= buf.len() {
            return String::new();
        }
        let end = buf[o..].iter().position(|&b| b == 0).map_or(buf.len(), |p| o + p);
        String::from_utf8_lossy(&buf[o..end]).trim().to_string()
    }

    /// Taille et taille de secteur d'un disque (accès 0 : propriétés seulement, sans droits).
    pub fn geometry(path: &str) -> Option<(u64, u64)> {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let h = unsafe { CreateFileW(wide.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut geo: DISK_GEOMETRY_EX = unsafe { std::mem::zeroed() };
        let mut got = 0u32;
        // SAFETY : tampon de la taille de la structure ; poignée fermée juste après.
        let ok = unsafe { DeviceIoControl(h, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, std::ptr::null(), 0, &mut geo as *mut _ as _, std::mem::size_of::<DISK_GEOMETRY_EX>() as u32, &mut got, std::ptr::null_mut()) };
        unsafe { CloseHandle(h) };
        if ok == 0 || geo.DiskSize <= 0 {
            return None;
        }
        let sector = if geo.Geometry.BytesPerSector > 0 { geo.Geometry.BytesPerSector as u64 } else { super::SECTOR };
        Some((geo.DiskSize as u64, sector))
    }

    pub fn list() -> Vec<Media> {
        let mut out = Vec::new();
        for n in 0..32 {
            let path = format!("\\\\.\\PhysicalDrive{n}");
            let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
            // Accès 0 : lecture des propriétés seulement (pas besoin des droits d'administration).
            let h = unsafe { CreateFileW(wide.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
            if h == INVALID_HANDLE_VALUE {
                continue;
            }
            let query = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceProperty, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
            let mut buf = vec![0u8; 1024];
            let mut got = 0u32;
            // SAFETY : tampons valides pendant l'appel ; poignée fermée ensuite.
            let ok = unsafe { DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, &query as *const _ as _, std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32, buf.as_mut_ptr() as _, buf.len() as u32, &mut got, std::ptr::null_mut()) };
            // Lecteur de cartes vide : la géométrie n'est pas disponible (taille 0).
            let (mut size, mut sector) = (0u64, super::SECTOR);
            let mut geo: DISK_GEOMETRY_EX = unsafe { std::mem::zeroed() };
            let geo_ok = unsafe { DeviceIoControl(h, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, std::ptr::null(), 0, &mut geo as *mut _ as _, std::mem::size_of::<DISK_GEOMETRY_EX>() as u32, &mut got, std::ptr::null_mut()) };
            if geo_ok != 0 {
                size = geo.DiskSize as u64;
                if geo.Geometry.BytesPerSector > 0 {
                    sector = geo.Geometry.BytesPerSector as u64;
                }
            }
            unsafe { CloseHandle(h) };
            if ok == 0 || buf.len() < std::mem::size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
                continue;
            }
            // SAFETY : la réponse commence par un STORAGE_DEVICE_DESCRIPTOR.
            let d: STORAGE_DEVICE_DESCRIPTOR = unsafe { std::ptr::read_unaligned(buf.as_ptr() as *const _) };
            let bus = d.BusType;
            if d.RemovableMedia == 0 && !matches!(bus, BUS_USB | BUS_SD | BUS_MMC) {
                continue;
            }
            let model = format!("{} {}", ascii_at(&buf, d.VendorIdOffset), ascii_at(&buf, d.ProductIdOffset)).trim().to_string();
            out.push(Media { path, model, size, bus: bus_name(bus).to_string(), sector });
        }
        out
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Media;
    use std::path::Path;

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default()
    }

    /// Taille et taille de secteur d'un disque (`/dev/sdb` → `/sys/block/sdb`).
    pub fn geometry(path: &str) -> Option<(u64, u64)> {
        let name = path.strip_prefix("/dev/")?;
        let sys = Path::new("/sys/block").join(name);
        let size = read(&sys.join("size")).parse::<u64>().ok()? * 512;
        let sector = read(&sys.join("queue/logical_block_size")).parse::<u64>().unwrap_or(super::SECTOR);
        (size > 0).then_some((size, sector))
    }

    pub fn list() -> Vec<Media> {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir("/sys/block") else { return out };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") || name.starts_with("dm-") {
                continue;
            }
            let sys = e.path();
            // Amovible, ou branché en USB / lecteur de cartes (mmc).
            let link = std::fs::canonicalize(&sys).map(|p| p.display().to_string()).unwrap_or_default();
            let bus = if link.contains("/usb") {
                "USB"
            } else if name.starts_with("mmcblk") {
                "MMC"
            } else {
                ""
            };
            if read(&sys.join("removable")) != "1" && bus.is_empty() {
                continue;
            }
            let size = read(&sys.join("size")).parse::<u64>().unwrap_or(0) * 512;
            let model = format!("{} {}", read(&sys.join("device/vendor")), read(&sys.join("device/model"))).trim().to_string();
            let sector = read(&sys.join("queue/logical_block_size")).parse::<u64>().unwrap_or(super::SECTOR);
            out.push(Media { path: format!("/dev/{name}"), model, size, bus: if bus.is_empty() { "?".into() } else { bus.into() }, sector });
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// Support simulé : certains secteurs renvoient une erreur de lecture.
    struct Faulty {
        data: Cursor<Vec<u8>>,
        bad: Vec<u64>,
    }

    impl Read for Faulty {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let pos = self.data.position();
            let end = pos + buf.len() as u64;
            if self.bad.iter().any(|b| *b >= pos && *b < end) {
                return Err(std::io::Error::other("secteur illisible"));
            }
            self.data.read(buf)
        }
    }

    impl Seek for Faulty {
        fn seek(&mut self, p: SeekFrom) -> std::io::Result<u64> {
            self.data.seek(p)
        }
    }

    #[test]
    fn healthy_card_is_good() {
        let size = 3 * BLOCK + 4096;
        let mut dev = Cursor::new(vec![0u8; size as usize]);
        let mut calls = 0;
        let r = read_scan(&mut dev, size, SECTOR, &AtomicBool::new(false), |_| calls += 1);
        assert_eq!((r.read, r.bad_sectors, r.cancelled), (size, 0, false));
        assert_eq!(calls, 4);
        assert_eq!(r.verdict(), Verdict::Good);
    }

    #[test]
    fn bad_sectors_are_located_exactly() {
        let size = 2 * BLOCK;
        let bad = vec![BLOCK + 3 * SECTOR, BLOCK + 10 * SECTOR];
        let mut dev = Faulty { data: Cursor::new(vec![0u8; size as usize]), bad: bad.clone() };
        let r = read_scan(&mut dev, size, SECTOR, &AtomicBool::new(false), |_| {});
        assert_eq!(r.bad_sectors, 2);
        assert_eq!(r.bad_offsets, bad);
        assert_eq!(r.verdict(), Verdict::Failing);
    }

    /// Matériel réel : affiche les supports amovibles du poste (`cargo test -- --ignored`).
    #[test]
    #[ignore]
    fn lists_real_media() {
        for m in list() {
            println!("{m:?}");
        }
    }

    /// Matériel réel : relit les 64 premiers Mo du premier support (lecture seule).
    #[test]
    #[ignore]
    fn scans_real_media_start() {
        let Some(m) = list().into_iter().find(|m| m.size > 0) else { return };
        match open_read(&m.path) {
            Ok(mut f) => println!("{:?}", read_scan(&mut f, m.size.min(64 * BLOCK), m.sector, &AtomicBool::new(false), |_| {})),
            Err(e) => println!("ouverture impossible : {e} ({:?})", e.kind()),
        }
    }

    #[test]
    fn samples_cover_start_middle_and_end() {
        let size = 100 * BLOCK;
        let v = sample_offsets(size, 5);
        assert_eq!(v, vec![0, 24 * BLOCK, 49 * BLOCK, 74 * BLOCK, 99 * BLOCK]);
        assert_eq!(sample_offsets(3 * BLOCK, 64).len(), 3);
        assert_eq!(sample_offsets(100, 64), vec![0]);
    }

    #[test]
    fn quick_check_finds_bad_sectors_in_sampled_zones() {
        let size = 10 * BLOCK;
        let offsets = sample_offsets(size, 10);
        let bad = vec![9 * BLOCK + 5 * SECTOR];
        let mut dev = Faulty { data: Cursor::new(vec![0u8; size as usize]), bad: bad.clone() };
        let r = sample_scan(&mut dev, size, SECTOR, &offsets, &AtomicBool::new(false));
        assert_eq!((r.bad_sectors, r.bad_offsets.clone(), r.read), (1, bad, size));
        assert_eq!(ReadCheck::from_report(&r, 10).verdict(), Verdict::Failing);
        let mut ok = Cursor::new(vec![0u8; size as usize]);
        assert_eq!(ReadCheck::from_report(&sample_scan(&mut ok, size, SECTOR, &offsets, &AtomicBool::new(false)), 10).verdict(), Verdict::Good);
    }

    #[test]
    fn smartctl_names_map_to_raw_devices() {
        let expect = |n: usize, linux: &str| if cfg!(windows) { format!("\\\\.\\PhysicalDrive{n}") } else { linux.to_string() };
        assert_eq!(raw_path("/dev/sda"), Some(expect(0, "/dev/sda")));
        assert_eq!(raw_path("/dev/sdc"), Some(expect(2, "/dev/sdc")));
        assert_eq!(raw_path("/dev/sdab"), Some(expect(27, "/dev/sdab")));
        assert_eq!(raw_path("/dev/nvme0"), None);
        assert_eq!(raw_path("/dev/sd1"), None);
    }

    #[test]
    fn scan_can_be_stopped() {
        let size = 10 * BLOCK;
        let mut dev = Cursor::new(vec![0u8; size as usize]);
        let cancel = AtomicBool::new(false);
        let r = read_scan(&mut dev, size, SECTOR, &cancel, |p| {
            if p.done >= 2 * BLOCK {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert!(r.cancelled && r.read < size);
    }
}
