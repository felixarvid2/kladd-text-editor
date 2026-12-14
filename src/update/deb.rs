//! Uppgradering av Kladds Debian-paket. Polkit sköter autentiseringen.
//! Installeraren får den verifierade filen via stdin, aldrig en användarsökväg.
use super::*;
use std::fs::File;
use std::io::Seek;
use std::process::Stdio;
use std::sync::mpsc::TryRecvError;

pub(super) const BINARY: &str = "/usr/bin/kladd";
const PKEXEC: &str = "/usr/bin/pkexec";
const HELPER: &str = "/usr/lib/kladd/install-update";
const MAX_PACKAGE_BYTES: u64 = 128 << 20;

/// cargo-deb bygger exempelvis kladd_2.27.0-1_amd64.deb.
pub(super) fn package_version<'a>(name: &'a str, release: &str, arch: &str) -> Option<&'a str> {
    let deb_arch = match arch {
        "x86_64" | "amd64" | "aarch64" | "arm64" => arch_names(arch).1,
        _ => return None,
    };
    let v = name.strip_prefix("kladd_")?.strip_suffix(&format!("_{deb_arch}.deb"))?;
    let (version, revision) = v.split_once('-')?;
    if version != release
        || revision.is_empty()
        || !revision.bytes().all(|b| b.is_ascii_digit())
        || version.split('.').any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(v)
}

pub(super) struct Package {
    file: File,
    deb_version: String,
    sha256: String,
}

impl Package {
    pub(super) fn download(asset: &Asset, version: &str, prog: &Progress) -> Result<Self, String> {
        let invalid = t("Uppdateringspaketet för Kladd är ogiltigt.");
        let deb_version = package_version(&asset.name, version, std::env::consts::ARCH).ok_or(invalid)?;
        let url =
            format!("https://github.com/felixarvid2/kladd-text-editor/releases/download/v{version}/{}", asset.name);
        if asset.browser_download_url != url || !(1..=MAX_PACKAGE_BYTES).contains(&asset.size) {
            return Err(invalid.into());
        }
        let file = download_to(asset, prog, || {
            tempfile::tempfile().map_err(|e| tf!("Kunde inte skapa en tillfällig fil för uppdateringen. {e}", e = e))
        })?;
        // download_to har redan verifierat hela digesten mot de hämtade byten.
        let digest = asset.digest.as_deref().and_then(|d| d.split_once(':')).ok_or(invalid)?.1;
        Ok(Self { file, deb_version: deb_version.into(), sha256: digest.to_ascii_lowercase() })
    }

    fn command(&self) -> std::io::Result<Command> {
        let mut file = self.file.try_clone()?;
        file.rewind()?;
        let mut cmd = Command::new(PKEXEC);
        cmd.args(["--disable-internal-agent", HELPER, &self.deb_version, &self.sha256])
            .stdin(file)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        Ok(cmd)
    }

    fn install(&self) -> Result<(), String> {
        Self::result(self.command().and_then(|mut cmd| cmd.output()))
    }

    fn result(result: std::io::Result<std::process::Output>) -> Result<(), String> {
        let output = result.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                t("Polkit (pkexec) saknas. Öppna utgåvan för att installera Kladd manuellt.").to_owned()
            } else {
                tf!("Installationen kunde inte starta. {e}", e = e)
            }
        })?;
        match output.status.code() {
            Some(0) => Ok(()),
            // pkexec skiljer på avbruten dialog och nekad/otillgänglig behörighet.
            Some(126) => Err(t("Du avbröt inloggningen. Uppdateringen har inte installerats.").into()),
            Some(127) => {
                Err(t("Kunde inte få administratörsbehörighet. Kontrollera att Polkit kan visa en lösenordsdialog.")
                    .into())
            }
            Some(10) => Err(t("Uppdateringspaketet för Kladd är ogiltigt.").into()),
            Some(11) => Err(t("Paketet kräver en äldre, installerad version av Kladd.").into()),
            _ => {
                let detail = String::from_utf8_lossy(&output.stderr);
                let last = detail.trim().lines().next_back().unwrap_or_default();
                Err(tf!("APT kunde inte installera uppdateringen. {e}", e = last.chars().take(400).collect::<String>()))
            }
        }
    }
}

enum Stage {
    Running(Receiver<Result<(), String>>),
    Failed(String),
}

pub(super) struct Install {
    version: String,
    package: Arc<Package>,
    stage: Stage,
}

impl Install {
    pub(super) fn start(ctx: &egui::Context, version: String, package: Package) -> Self {
        let package = Arc::new(package);
        let stage = Self::run(ctx.clone(), package.clone());
        Self { version, package, stage }
    }

    fn run(ctx: egui::Context, package: Arc<Package>) -> Stage {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(package.install());
            ctx.request_repaint();
        });
        Stage::Running(rx)
    }
}

impl State {
    pub fn installing(&self) -> bool {
        self.install.as_ref().is_some_and(|i| matches!(i.stage, Stage::Running(_)))
    }

    pub(super) fn poll_install(&mut self) {
        let Some(i) = &mut self.install else { return };
        let Stage::Running(rx) = &i.stage else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => (),
            Err(TryRecvError::Disconnected) => i.stage = Stage::Failed(t("Installationen avbröts.").into()),
            Ok(Err(message)) => i.stage = Stage::Failed(message),
            Ok(Ok(())) => {
                self.ready = Some(Ready { version: i.version.clone(), target: Target::Deb, path: BINARY.into() });
                self.install = None;
                self.available = None;
            }
        }
    }

    pub(super) fn install_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(i) = &mut self.install else { return };
        let mut later = false;
        let mut page = false;
        let dialog = modal(ctx, p, "kladd-update-install").show(ctx, |ui| {
            ui.set_width(440.0);
            let title = match &i.stage {
                Stage::Running(_) => tf!("Installerar Kladd {version}", version = i.version),
                Stage::Failed(_) => tf!("Kladd {version} kunde inte installeras", version = i.version),
            };
            ui.label(RichText::new(title).font(FontId::new(17.0, theme::semibold())).color(p.text));
            ui.add_space(10.0);
            match &i.stage {
                Stage::Running(_) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(t("Godkänn uppdateringen i systemets lösenordsdialog. Kladd slutför sedan installationen automatiskt."));
                    });
                }
                Stage::Failed(message) => {
                    ui.label(RichText::new(message).color(p.muted));
                    ui.add_space(18.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if ui.add(primary_button(t("Försök igen"), p)).clicked() {
                            i.stage = Install::run(ctx.clone(), i.package.clone());
                        }
                        page = ui.add(quiet_button(t("Visa utgåvan"), p)).clicked();
                        later = ui.add(quiet_button(t("Senare"), p)).clicked();
                    });
                }
            }
        });
        if matches!(i.stage, Stage::Failed(_)) && (later || page || dialog.should_close()) {
            self.install = None;
            self.hidden = true;
            if page && let Some(rel) = self.available.clone() {
                self.open_release_page(&rel);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ui_tests::Ui;

    fn package() -> Package {
        Package { file: tempfile::tempfile().unwrap(), deb_version: "2.28.0-1".into(), sha256: "1".repeat(64) }
    }

    #[test]
    fn only_kladd_for_matching_arch_and_release() {
        let name = "kladd_2.28.0-1_amd64.deb";
        assert_eq!(package_version(name, "2.28.0", "x86_64"), Some("2.28.0-1"));
        assert!(package_version(name, "2.27.0", "x86_64").is_none());
        assert!(package_version(name, "2.28.0", "aarch64").is_none());
        assert!(package_version(name, "2.28.0", "riscv64").is_none());
        for other in ["other_2.28.0-1_amd64.deb", "../kladd_2.28.0-1_amd64.deb", "kladd_2.28.0-a_amd64.deb"] {
            assert!(package_version(other, "2.28.0", "x86_64").is_none());
        }
        let mut asset = Asset {
            name: name.into(),
            size: 125,
            browser_download_url: "https://example.org/kladd.deb".into(),
            digest: None,
        };
        assert!(Package::download(&asset, "2.28.0", &Progress::default()).is_err());
        asset.browser_download_url =
            format!("https://github.com/felixarvid2/kladd-text-editor/releases/download/v2.28.0/{name}");
        asset.size = MAX_PACKAGE_BYTES + 1;
        assert!(Package::download(&asset, "2.28.0", &Progress::default()).is_err());
    }

    #[test]
    fn privileged_command_has_fixed_helper_and_rewinds_package_for_retry() {
        let mut p = package();
        p.file.write_all(b"kladd").unwrap();
        for _ in 0..2 {
            let cmd = p.command().unwrap();
            assert_eq!(cmd.get_program(), PKEXEC);
            assert_eq!(
                cmd.get_args().collect::<Vec<_>>(),
                ["--disable-internal-agent", HELPER, "2.28.0-1", p.sha256.as_str()]
            );
            let mut data = String::new();
            p.file.read_to_string(&mut data).unwrap();
            assert_eq!(data, "kladd");
        }
    }

    #[cfg(unix)]
    #[test]
    fn auth_and_apt_failures_are_not_success() {
        use std::os::unix::process::ExitStatusExt;
        let result = |code| {
            Package::result(Ok(std::process::Output {
                status: std::process::ExitStatus::from_raw(code << 8),
                stdout: vec![],
                stderr: b"apt-get: locked".to_vec(),
            }))
        };
        assert!(result(0).is_ok());
        for code in [10, 11, 12, 100, 126, 127] {
            assert!(result(code).is_err());
        }
        assert!(result(100).unwrap_err().contains("locked"));
        assert!(Package::result(Err(std::io::ErrorKind::NotFound.into())).unwrap_err().contains("pkexec"));
    }

    fn pending(ui: &mut Ui) -> std::sync::mpsc::Sender<Result<(), String>> {
        let (tx, rx) = channel();
        let state = &mut ui.app_mut().update;
        state.install =
            Some(Install { version: "2.28.0".into(), package: Arc::new(package()), stage: Stage::Running(rx) });
        tx
    }

    #[test]
    fn deb_install_success_offers_restart_or_later() {
        let mut ui = Ui::new();
        let tx = pending(&mut ui);
        ui.wait_for("Installerar Kladd 2.28.0");
        assert!(ui.app().update.installing());
        tx.send(Ok(())).unwrap();
        ui.wait_for("Kladd 2.28.0 är installerad");
        assert!(ui.has("Starta om"));
        assert!(!ui.has("Kopiera kommando"));
        assert_eq!(ui.app().update.ready.as_ref().unwrap().path, Path::new(BINARY));
        ui.click("Senare");
        assert!(!ui.app().update.installing());
        assert!(ui.app().update.launch_on_exit.is_none());
        assert!(ui.app().update.ready.is_none());
    }

    #[test]
    fn deb_install_error_offers_retry_without_restart() {
        let mut ui = Ui::new();
        pending(&mut ui).send(Err("avbruten".into())).unwrap();
        ui.wait_for("Försök igen");
        assert!(ui.has("Visa utgåvan"));
        assert!(!ui.has("Starta om"));
        assert!(!ui.app().update.installing());
        ui.click("Senare");
        assert!(ui.app().update.install.is_none());
        assert!(ui.app().update.launch_on_exit.is_none());
    }
}
