//! Droits administrateur : la lecture SMART d'un disque demande un accès direct à
//! l'appareil, réservé à l'administrateur (Windows) ou à root (Linux).
//!
//! Le programme démarre sans droits élevés et propose de se relancer avec, plutôt que
//! d'exiger l'élévation à chaque ouverture (charte : pas de privilèges inutiles).

//! Le test et la relance passent par le kit (`rusty_core::elevate`, API de Windows) :
//! ni PowerShell ni `net session`, lancements que les antivirus signalent.

/// Argument ajouté à la relance avec droits élevés (voir `main`).
pub const ELEVATED_ARG: &str = "--elevated";

/// `true` si le programme a déjà les droits nécessaires.
pub fn is_elevated() -> bool {
    rusty_core::elevate::is_elevated()
}

/// Relance le programme avec les droits élevés. `Ok` signifie que la nouvelle instance
/// est lancée : l'instance actuelle peut se fermer. Refus de la demande : erreur, la
/// fenêtre actuelle reste ouverte.
pub fn relaunch_elevated() -> Result<(), String> {
    rusty_core::elevate::relaunch_elevated(&[ELEVATED_ARG.to_string()])
}
