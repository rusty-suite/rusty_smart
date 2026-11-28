//! Droits administrateur : la lecture SMART d'un disque demande un accès direct à
//! l'appareil, réservé à l'administrateur (Windows) ou à root (Linux).
//!
//! Le programme démarre sans droits élevés et propose de se relancer avec, plutôt que
//! d'exiger l'élévation à chaque ouverture (charte : pas de privilèges inutiles).

use std::process::Command;

/// Argument ajouté à la relance avec droits élevés (voir `main`).
pub const ELEVATED_ARG: &str = "--elevated";

/// `true` si le programme a déjà les droits nécessaires.
pub fn is_elevated() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // `net session` n'aboutit qu'avec les droits administrateur : test simple,
        // sans dépendance à l'API Windows.
        Command::new("net")
            .arg("session")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).map(str::to_owned))
            .and_then(|l| l.split_whitespace().nth(2).map(|euid| euid == "0"))
            .unwrap_or(false)
    }
}

/// Relance le programme avec les droits élevés. `Ok` signifie que la demande a été
/// faite (fenêtre UAC ou mot de passe) : l'instance actuelle peut se fermer.
pub fn relaunch_elevated() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Apostrophes doublées : chemin sûr dans une chaîne PowerShell entre apostrophes.
        let path = exe.display().to_string().replace('\'', "''");
        let status = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!("Start-Process -FilePath '{path}' -ArgumentList '{ELEVATED_ARG}' -Verb RunAs"),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| e.to_string())?;
        // Refus de l'UAC : PowerShell sort en erreur, la fenêtre actuelle reste ouverte.
        if status.success() { Ok(()) } else { Err("UAC".into()) }
    }
    #[cfg(not(windows))]
    {
        // pkexec ne transmet pas l'environnement graphique : on passe l'affichage.
        let mut cmd = Command::new("pkexec");
        cmd.arg("env");
        for var in ["DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR"] {
            if let Ok(v) = std::env::var(var) {
                cmd.arg(format!("{var}={v}"));
            }
        }
        cmd.arg(exe).arg(ELEVATED_ARG).spawn().map(|_| ()).map_err(|e| e.to_string())
    }
}
