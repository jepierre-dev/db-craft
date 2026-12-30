use semver::Version;

/// Systems that have a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    WindowsX64,
    LinuxX64,
    MacosArm64,
}

impl Platform {
    pub fn current() -> Option<Self> {
        if cfg!(all(windows, target_arch = "x86_64")) {
            Some(Self::WindowsX64)
        } else if cfg!(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_env = "gnu"
        )) {
            Some(Self::LinuxX64)
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some(Self::MacosArm64)
        } else {
            None
        }
    }

    /// Names given by `release.yml`.
    pub(crate) fn package(self, version: &Version) -> String {
        let extension = if self.is_zip() { "zip" } else { "tar.gz" };
        format!("{}.{extension}", self.stem(version))
    }

    pub(crate) fn is_zip(self) -> bool {
        self == Self::WindowsX64
    }

    /// Folder that holds everything inside the package. The one of Windows has none.
    pub(crate) fn root(self, version: &Version) -> String {
        if self.is_zip() {
            String::new()
        } else {
            format!("{}/", self.stem(version))
        }
    }

    fn stem(self, version: &Version) -> String {
        let system = match self {
            Self::WindowsX64 => "windows-x86_64",
            Self::LinuxX64 => "linux-x86_64",
            Self::MacosArm64 => "macos-aarch64",
        };
        format!("dbcraft-v{version}-{system}")
    }
}
