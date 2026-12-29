//! The names of the keys, which are not the same in every system.

use egui::os::OperatingSystem;
use egui::Context;

/// A shortcut, or a text of ours that names some, with the keys of this system. They are written as
/// on Windows: `Ctrl+Mayús+S`. Not for texts with names of the user, which could look like a key.
pub fn keys(ctx: &Context, text: &str) -> String {
    keys_on(ctx.os(), text)
}

pub fn keys_on(os: OperatingSystem, text: &str) -> String {
    /// macOS keeps this one with Cmd for Spotlight.
    const SUGGEST: &str = "Ctrl+Espacio";
    if !matches!(os, OperatingSystem::Mac | OperatingSystem::IOS) {
        return text.to_string();
    }
    let with_cmd = |part: &str| part.replace("Ctrl", "Cmd").replace("Alt", "Opción");
    let parts: Vec<String> = text.split(SUGGEST).map(with_cmd).collect();
    parts.join(SUGGEST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_system_has_its_own_keys() {
        let text = "Ctrl+Mayús+S, Ctrl+Alt+L, F5, Ctrl+Espacio o Ctrl + rueda";
        for os in [
            OperatingSystem::Windows,
            OperatingSystem::Nix,
            OperatingSystem::Unknown,
        ] {
            assert_eq!(keys_on(os, text), text);
        }
        assert_eq!(
            keys_on(OperatingSystem::Mac, text),
            "Cmd+Mayús+S, Cmd+Opción+L, F5, Ctrl+Espacio o Cmd + rueda"
        );
    }
}
