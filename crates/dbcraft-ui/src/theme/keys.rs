//! The names of the keys, which are not the same in every system.

use egui::os::OperatingSystem;
use egui::Context;

/// A shortcut, or a text of ours that names some, with the keys of this system. They are written as
/// on Windows: `Ctrl+Mayús+S`. Not for texts with names of the user, which could look like a key.
pub fn keys(ctx: &Context, text: &str) -> String {
    keys_on(ctx.os(), text)
}

pub fn keys_on(os: OperatingSystem, text: &str) -> String {
    /// These ones are with Ctrl everywhere: with Cmd macOS opens Spotlight and changes application.
    const WITH_CTRL: [&str; 3] = ["Ctrl+Espacio", "Ctrl+Tab", "Ctrl+Mayús+Tab"];
    if !matches!(os, OperatingSystem::Mac | OperatingSystem::IOS) {
        return text.to_string();
    }
    // There is no Insert on their keyboards.
    let with_cmd = |text: &str| {
        text.replace("Ctrl", "Cmd")
            .replace("Alt", "Opción")
            .replace("Insert", "Cmd+N")
    };
    WITH_CTRL.iter().fold(with_cmd(text), |text, keys| {
        text.replace(&with_cmd(keys), keys)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_system_has_its_own_keys() {
        let text =
            "Insert, Ctrl+Mayús+S, Ctrl+Alt+L, F5, Ctrl+Espacio, Ctrl+Tab, Ctrl+Mayús+Tab o Ctrl + rueda";
        for os in [
            OperatingSystem::Windows,
            OperatingSystem::Nix,
            OperatingSystem::Unknown,
        ] {
            assert_eq!(keys_on(os, text), text);
        }
        assert_eq!(
            keys_on(OperatingSystem::Mac, text),
            "Cmd+N, Cmd+Mayús+S, Cmd+Opción+L, F5, Ctrl+Espacio, Ctrl+Tab, Ctrl+Mayús+Tab o Cmd + rueda"
        );
    }
}
