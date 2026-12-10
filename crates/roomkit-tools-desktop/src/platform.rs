//! The system and desktop the host runs on, and the tools it serves there.
//!
//! Found from the build target and the environment only, so a host can ask
//! which tools to offer without starting a process.

use roomkit_tools_core::ToolError;

use crate::DESKTOP_TOOLS;
use crate::local::Session;

/// Tools that need no graphical session: the cameras are the system's video
/// devices, the sound goes through the user's audio server and the media keys
/// through its session bus. In the order of `DESKTOP_TOOLS`.
const WITHOUT_DISPLAY: [&str; 4] = [
    "camera_list",
    "camera_capture",
    "audio_volume",
    "media_control",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    MacOs,
    X11,
    /// A Wayland compositor with the wlroots protocols the helpers use (Sway,
    /// Hyprland, ...).
    Wayland,
    /// GNOME or KDE Plasma under Wayland, named: their compositors let
    /// applications press keys and copy the screen only through the desktop
    /// portals, which ask the person.
    PortalWayland(&'static str),
    /// Linux or another Unix without a graphical session (SSH, a service).
    NoDisplay,
    /// Windows, driven through Win32.
    Windows,
    /// A system the local desktop does not drive, named.
    Other(&'static str),
}

impl Platform {
    /// The host's platform.
    pub(crate) fn current() -> Self {
        let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
        Self::from_parts(
            std::env::consts::OS,
            set("WAYLAND_DISPLAY"),
            set("DISPLAY"),
            desktop.as_deref(),
        )
    }

    /// The platform of a system (`std::env::consts::OS`), its display
    /// variables and its `XDG_CURRENT_DESKTOP`.
    pub(crate) fn from_parts(
        os: &str,
        wayland: bool,
        x11: bool,
        current_desktop: Option<&str>,
    ) -> Self {
        match os {
            "macos" => return Self::MacOs,
            "windows" => return Self::Windows,
            "linux" | "freebsd" | "openbsd" | "netbsd" | "dragonfly" => {}
            _ => return Self::Other("this system"),
        }
        if wayland {
            // A colon-separated list, as in "ubuntu:GNOME".
            let desktops = current_desktop.unwrap_or_default().split(':');
            for desktop in desktops {
                let desktop = desktop.to_ascii_lowercase();
                if desktop == "gnome" || desktop.starts_with("gnome-") {
                    return Self::PortalWayland("GNOME");
                }
                if desktop == "kde" {
                    return Self::PortalWayland("KDE Plasma");
                }
            }
            Self::Wayland
        } else if x11 {
            Self::X11
        } else {
            Self::NoDisplay
        }
    }

    /// The graphical session the helper programs drive.
    pub(crate) fn session(self) -> Result<Session, ToolError> {
        match self {
            Self::MacOs => Ok(Session::MacOs),
            Self::X11 => Ok(Session::X11),
            Self::Wayland | Self::PortalWayland(_) => Ok(Session::Wayland),
            #[cfg(windows)]
            Self::Windows => Ok(Session::Windows),
            #[cfg(not(windows))]
            Self::Windows => Err(ToolError::UnsupportedResource(
                "Windows is driven only by a build for Windows.".into(),
            )),
            Self::NoDisplay | Self::Other(_) => Err(ToolError::UnsupportedResource(
                "No graphical session is available.".into(),
            )),
        }
    }

    /// Whether any desktop tool works here.
    pub(crate) fn serves_anything(self) -> bool {
        DESKTOP_TOOLS.iter().any(|tool| self.check(tool).is_ok())
    }

    /// Serve `tool` here, or say why it cannot be: the system, the missing
    /// session or what the desktop lacks.
    pub(crate) fn check(self, tool: &str) -> Result<(), ToolError> {
        let refuse = |reason: String| Err(ToolError::UnsupportedResource(reason));
        if !DESKTOP_TOOLS.contains(&tool) {
            return refuse(format!("{tool} is not a desktop tool."));
        }
        match (self, tool) {
            (Self::Other(system), _) => refuse(format!(
                "{tool} is not supported on {system} yet: the local desktop drives macOS, Linux and Windows."
            )),
            (Self::NoDisplay, _) if WITHOUT_DISPLAY.contains(&tool) => Ok(()),
            (Self::NoDisplay, _) => refuse(format!(
                "{tool} needs a graphical session, and there is none: neither WAYLAND_DISPLAY nor DISPLAY is set."
            )),
            (Self::Wayland | Self::PortalWayland(_), "active_window") => refuse(
                "active_window is not supported under Wayland: it lets no application see the other windows."
                    .into(),
            ),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn served(platform: Platform) -> Vec<&'static str> {
        DESKTOP_TOOLS
            .into_iter()
            .filter(|tool| platform.check(tool).is_ok())
            .collect()
    }

    #[test]
    fn the_system_and_its_session_are_found_from_the_environment() {
        let at = |os, wayland, x11, desktop| Platform::from_parts(os, wayland, x11, desktop);
        assert_eq!(at("macos", false, false, None), Platform::MacOs);
        assert_eq!(at("windows", false, false, None), Platform::Windows);
        assert_eq!(at("linux", false, true, Some("XFCE")), Platform::X11);
        assert_eq!(at("linux", true, true, Some("sway")), Platform::Wayland);
        assert_eq!(
            at("linux", true, true, Some("ubuntu:GNOME")),
            Platform::PortalWayland("GNOME")
        );
        assert_eq!(
            at("linux", true, false, Some("KDE")),
            Platform::PortalWayland("KDE Plasma")
        );
        // GNOME under X11 drives its windows through X11 as any desktop does.
        assert_eq!(at("linux", false, true, Some("GNOME")), Platform::X11);
        assert_eq!(at("linux", false, false, None), Platform::NoDisplay);
    }

    #[test]
    fn each_platform_serves_what_it_can_and_names_itself_otherwise() {
        assert_eq!(served(Platform::MacOs), DESKTOP_TOOLS);
        assert_eq!(served(Platform::X11), DESKTOP_TOOLS);
        assert!(!served(Platform::Wayland).contains(&"active_window"));
        assert!(served(Platform::Wayland).contains(&"clipboard_paste"));
        let gnome = served(Platform::PortalWayland("GNOME"));
        assert!(gnome.contains(&"clipboard_write") && gnome.contains(&"selected_text"));
        // Through the portals, which ask the person.
        assert!(gnome.contains(&"clipboard_paste") && gnome.contains(&"screen_capture"));
        assert!(!gnome.contains(&"active_window"));
        // The cameras are video devices, read without the compositor.
        assert!(gnome.contains(&"camera_capture") && gnome.contains(&"camera_list"));
        assert_eq!(served(Platform::NoDisplay), WITHOUT_DISPLAY);
        assert!(Platform::NoDisplay.serves_anything());
        assert_eq!(served(Platform::Windows), DESKTOP_TOOLS);
        assert!(!Platform::Other("this system").serves_anything());

        let Err(ToolError::UnsupportedResource(other)) =
            Platform::Other("this system").check("clipboard_paste")
        else {
            panic!("an unknown system is not served");
        };
        assert!(other.contains("this system"), "{other}");
        let Err(ToolError::UnsupportedResource(gnome)) =
            Platform::PortalWayland("GNOME").check("active_window")
        else {
            panic!("GNOME Wayland shows no other window");
        };
        assert!(gnome.contains("Wayland"), "{gnome}");
        assert!(Platform::MacOs.check("no_such_tool").is_err());
    }
}
