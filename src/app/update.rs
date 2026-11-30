//! The update check and install, on worker threads.
//!
//! The window asks once, when the user picks Help > Check for Updates; nothing here runs
//! on its own. A check and a download each run on their own thread and report through a
//! channel, the way the repository listing does, so no frame ever waits for github.com.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cvsdesk::layout::{self, Install};
use cvsdesk::update::{self, Check, Release};

/// The version this window was built as. It is what a release is compared against.
pub(super) const CURRENT: &str = env!("CARGO_PKG_VERSION");

const USER_AGENT: &str = concat!("cvsdesk/", env!("CARGO_PKG_VERSION"));
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// How long one read of a reply may take before the transfer is called stalled.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// A release package is a few tens of megabytes. The cap only stops a wrong address
/// from filling memory.
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;
/// A checksum file is a few lines; the cap only stops a wrong address from being read.
const MAX_SUMS_BYTES: u64 = 1024 * 1024;
const CHUNK: usize = 64 * 1024;
const PROGRESS_EVERY: Duration = Duration::from_millis(200);

/// What the Software Update window is showing.
pub(super) enum State {
    Checking,
    /// This program is the latest release.
    Current,
    /// A newer release is there, waiting for the reader to take it.
    Available {
        release: Release,
    },
    Downloading {
        release: Release,
        done: u64,
        total: Option<u64>,
    },
    /// The two files are being put in place. The zip install is short and cannot be
    /// cancelled; an installed copy stops before this and hands the work to its setup.
    Installing,
    /// The release is ready: a portable copy has already replaced its programs, and an
    /// installed copy holds the downloaded setup until the reader lets it run.
    Installed {
        version: String,
    },
    Failed {
        reason: String,
    },
}

enum Msg {
    Checked(Result<Check, String>),
    Progress { done: u64, total: Option<u64> },
    Installing,
    Installed(Result<Prepared, String>),
}

/// What a finished download leaves for the reader to start.
struct Prepared {
    version: String,
    /// The setup waiting in the temporary folder, for an installed copy. A portable copy
    /// has already written its two programs and leaves nothing here.
    setup: Option<PathBuf>,
}

/// A downloaded installer, kept until the reader lets it run or closes the window.
struct Ready {
    version: String,
    setup: PathBuf,
}

/// One run of the update window: the state it shows and the worker, if one is running.
pub(super) struct Job {
    pub(super) state: State,
    /// Where the release page is. The reader's way out when the program cannot update.
    pub(super) page: String,
    /// The release the check found, kept so a retry does not ask GitHub again.
    release: Option<Release>,
    /// How this copy was installed, decided once when the window opens.
    scope: Install,
    /// The running image. Taken before a swap, which renames the file.
    exe: PathBuf,
    /// A setup that is downloaded and checked, waiting for the reader.
    ready: Option<Ready>,
    rx: Option<Receiver<Msg>>,
    cancel: Arc<AtomicBool>,
}

impl Job {
    pub(super) fn start() -> Job {
        let mut job = Job {
            state: State::Checking,
            page: update::RELEASE_PAGE.to_string(),
            release: None,
            scope: layout::install(),
            exe: std::env::current_exe().unwrap_or_default(),
            ready: None,
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        job.check_again();
        job
    }

    /// True while a worker is running, which is when the window must keep painting.
    pub(super) fn running(&self) -> bool {
        self.rx.is_some()
    }

    /// True for a copy that updates itself in place. An installed copy runs its setup
    /// instead, which may ask for administrator permission.
    pub(super) fn portable(&self) -> bool {
        self.scope.is_portable()
    }

    /// A release shaped like a real one, so `--show-update` can photograph the window
    /// without asking GitHub anything. Development builds only.
    #[cfg(debug_assertions)]
    pub(super) fn demo() -> Job {
        Job {
            state: State::Available {
                release: Release {
                    version: update::Version::parse("0.2.0").expect("a demo version"),
                    tag: "v0.2.0".to_string(),
                    page: update::RELEASE_PAGE.to_string(),
                    package: "cvsdesk-v0.2.0-windows-x64.zip".to_string(),
                    setup_name: "cvsdesk-v0.2.0-windows-x64-setup.exe".to_string(),
                    zip: String::new(),
                    setup: String::new(),
                    sums: String::new(),
                },
            },
            page: update::RELEASE_PAGE.to_string(),
            release: None,
            scope: layout::install(),
            exe: std::env::current_exe().unwrap_or_default(),
            ready: None,
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn exe(&self) -> &Path {
        &self.exe
    }

    /// Ask again, take the release the last check found, or put a downloaded installer
    /// back in front of the reader after a failed start.
    pub(super) fn retry(&mut self) {
        if let Some(ready) = &self.ready {
            let version = ready.version.clone();
            self.state = State::Installed { version };
            return;
        }
        match self.release.clone() {
            Some(release) => self.start_download(release),
            None => self.check_again(),
        }
    }

    fn check_again(&mut self) {
        let (tx, rx) = channel();
        self.state = State::Checking;
        self.rx = Some(rx);
        self.cancel = Arc::new(AtomicBool::new(false));
        log::info!(target: "cvsdesk::update", "phase=check start");
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Checked(check(CURRENT)));
        });
    }

    /// Download, verify and install the release. Only offered once a check named one.
    pub(super) fn download(&mut self) {
        if let Some(release) = self.release.clone() {
            self.start_download(release);
        }
    }

    fn start_download(&mut self, release: Release) {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.state = State::Downloading {
            release: release.clone(),
            done: 0,
            total: None,
        };
        self.rx = Some(rx);
        let exe = self.exe.clone();
        let scope = self.scope;
        log::info!(
            target: "cvsdesk::update",
            "phase=download start version={}",
            release.version
        );
        std::thread::spawn(move || {
            let result = prepare_update(&release, &exe, scope, &cancel, &tx);
            let _ = tx.send(Msg::Installed(result));
        });
    }

    /// Stop the download. The window only offers this while nothing is being replaced.
    pub(super) fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.rx = None;
        self.state = State::Failed {
            reason: "The update was cancelled.".to_string(),
        };
    }

    /// Report a failure the worker did not see, such as a restart that could not start.
    pub(super) fn failed(&mut self, reason: String) {
        self.state = State::Failed { reason };
    }

    /// Take whatever the worker has said so far. Returns true when this run is over.
    pub(super) fn poll(&mut self) -> bool {
        let Some(rx) = self.rx.as_ref() else {
            return false;
        };
        let mut msgs = Vec::new();
        let mut stopped = false;
        loop {
            match rx.try_recv() {
                Ok(msg) => msgs.push(msg),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    stopped = true;
                    break;
                }
            }
        }
        let mut settled = false;
        for msg in msgs {
            match msg {
                Msg::Checked(Ok(Check::Newer(release))) => {
                    log::info!(
                        target: "cvsdesk::update",
                        "phase=check result=newer version={}",
                        release.version
                    );
                    self.page = release.page.clone();
                    self.release = Some(release.clone());
                    self.state = State::Available { release };
                    settled = true;
                }
                Msg::Checked(Ok(Check::Current)) => {
                    log::info!(target: "cvsdesk::update", "phase=check result=current");
                    self.release = None;
                    self.state = State::Current;
                    settled = true;
                }
                Msg::Checked(Err(reason)) => {
                    log::warn!(
                        target: "cvsdesk::update",
                        "phase=check result=error {}",
                        cvsdesk::diag::scalar(&reason)
                    );
                    self.release = None;
                    self.state = State::Failed { reason };
                    settled = true;
                }
                Msg::Progress { done, total } => {
                    if let State::Downloading { release, .. } = &self.state {
                        self.state = State::Downloading {
                            release: release.clone(),
                            done,
                            total,
                        };
                    }
                }
                Msg::Installing => {
                    self.state = State::Installing;
                }
                Msg::Installed(Ok(prepared)) => {
                    log::info!(
                        target: "cvsdesk::update",
                        "phase=install result=ok version={} setup={}",
                        prepared.version,
                        prepared.setup.is_some()
                    );
                    self.release = None;
                    self.ready = prepared.setup.map(|setup| Ready {
                        version: prepared.version.clone(),
                        setup,
                    });
                    self.state = State::Installed {
                        version: prepared.version,
                    };
                    settled = true;
                }
                Msg::Installed(Err(reason)) => {
                    log::warn!(
                        target: "cvsdesk::update",
                        "phase=install result=error {}",
                        cvsdesk::diag::scalar(&reason)
                    );
                    self.state = State::Failed { reason };
                    settled = true;
                }
            }
        }
        if stopped && !settled {
            self.state = State::Failed {
                reason: "The update worker stopped without a result.".to_string(),
            };
            settled = true;
        }
        if settled {
            self.rx = None;
        }
        settled
    }
}

/// Closing the window drops the job, and a download that is still running must stop with
/// it instead of writing a package nobody asked for.
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// One GitHub request. The TLS check goes through the system's own certificate store, so
/// a company proxy that inspects traffic does not make every check fail.
fn agent(global: Option<Duration>, follow_redirects: bool) -> ureq::Agent {
    let mut builder = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(CHECK_TIMEOUT))
        .timeout_per_read(Some(READ_TIMEOUT))
        .timeout_global(global);
    if !follow_redirects {
        // The check wants the redirect itself: its location names the release.
        builder = builder.max_redirects(0);
    }
    builder
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .new_agent()
}

fn check(current: &str) -> Result<Check, String> {
    let agent = agent(Some(CHECK_TIMEOUT), false);
    let response = open(&agent, update::RELEASE_LATEST)?;
    let status = response.status().as_u16();
    let location = response
        .headers()
        .get("location")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    update::release_from_redirect(status, location.as_deref(), current)
}

/// Ask for `url`, trying again when the failure says nothing about the answer. A proxy
/// that drops a connection or a DNS answer that comes back empty is worth a second ask; a
/// 404 is not.
fn open(agent: &ureq::Agent, url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    let mut last = None;
    for attempt in 0..3 {
        match agent.get(url).header("User-Agent", USER_AGENT).call() {
            Ok(response) => return Ok(response),
            Err(error) => {
                let (message, retry) = transport(error);
                if !retry || attempt == 2 {
                    return Err(message);
                }
                log::info!(
                    target: "cvsdesk::update",
                    "phase=request attempt={} result=retry {}",
                    attempt + 1,
                    cvsdesk::diag::scalar(&message)
                );
                last = Some(message);
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    Err(last.unwrap_or_else(|| "the request did not finish".to_string()))
}

/// A transport failure, and whether it is the kind that a second attempt may get past.
fn transport(error: ureq::Error) -> (String, bool) {
    let retry = matches!(
        error,
        ureq::Error::Io(_)
            | ureq::Error::ConnectionFailed
            | ureq::Error::HostNotFound
            | ureq::Error::BodyStalled
    );
    (describe(error), retry)
}

/// Download what this copy needs and leave it ready to use. A portable copy replaces its
/// own programs. An installed copy only writes the setup into the temporary folder, so
/// nothing outside the user's profile changes until the reader lets it run.
fn prepare_update(
    release: &Release,
    exe: &Path,
    scope: Install,
    cancel: &AtomicBool,
    tx: &Sender<Msg>,
) -> Result<Prepared, String> {
    let agent = agent(None, true);
    let sums = fetch_text(&agent, &release.sums)?;
    let version = release.version.to_string();
    if scope.is_portable() {
        let package = download(&agent, &release.zip, cancel, tx)?;
        update::verify_sha256(&package, &sums, &release.package)?;
        let exes = update::exes_from_zip(&package)?;
        let dir = exe
            .parent()
            .ok_or_else(|| "cannot find the folder holding this program".to_string())?;

        // From here the two files are replaced. Nothing may interrupt the swap: a cancel
        // already stopped the download above, and the window stops offering Cancel.
        let _ = tx.send(Msg::Installing);
        update::install(dir, &exes)?;
        return Ok(Prepared {
            version,
            setup: None,
        });
    }

    let setup = download(&agent, &release.setup, cancel, tx)?;
    update::verify_sha256(&setup, &sums, &release.setup_name)?;
    let folder = std::env::temp_dir().join(layout::FOLDER);
    std::fs::create_dir_all(&folder)
        .map_err(|error| format!("cannot prepare {}: {error}", folder.display()))?;
    let path = folder.join(&release.setup_name);
    std::fs::write(&path, &setup)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(Prepared {
        version,
        setup: Some(path),
    })
}

/// Read the whole package into memory, reporting how much arrived as it goes. A release
/// package is a few tens of megabytes, so keeping it in memory is simpler than a folder
/// that must be cleaned up on every failure path.
fn download(
    agent: &ureq::Agent,
    url: &str,
    cancel: &AtomicBool,
    tx: &Sender<Msg>,
) -> Result<Vec<u8>, String> {
    let mut response = open(agent, url)?;
    let total = response.body().content_length();
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD)
        .reader();
    let mut package = Vec::with_capacity(total.unwrap_or(0).min(64 * 1024 * 1024) as usize);
    let mut buffer = vec![0u8; CHUNK];
    let mut last = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("The update was cancelled.".to_string());
        }
        let read = std::io::Read::read(&mut reader, &mut buffer)
            .map_err(|error| format!("the download stopped: {error}"))?;
        if read == 0 {
            break;
        }
        package.extend_from_slice(&buffer[..read]);
        if last.elapsed() >= PROGRESS_EVERY {
            let _ = tx.send(Msg::Progress {
                done: package.len() as u64,
                total,
            });
            last = Instant::now();
        }
    }
    let _ = tx.send(Msg::Progress {
        done: package.len() as u64,
        total,
    });
    // A cancel that arrives now must not leave a package half installed.
    if cancel.load(Ordering::Relaxed) {
        return Err("The update was cancelled.".to_string());
    }
    Ok(package)
}

fn fetch_text(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    let mut response = open(agent, url)?;
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_SUMS_BYTES)
        .read_to_vec()
        .map_err(describe)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// One sentence a reader can act on, not the transport's own wording.
fn describe(error: ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(403) => {
            "GitHub refused the request (403); the rate limit is probably used up".to_string()
        }
        ureq::Error::StatusCode(404) => "GitHub has no release at that address (404)".to_string(),
        ureq::Error::StatusCode(code) => format!("GitHub answered with status {code}"),
        ureq::Error::Timeout(_) => "GitHub did not answer in time".to_string(),
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => {
            "cannot reach github.com; check the network or the proxy".to_string()
        }
        ureq::Error::Tls(reason) => format!("the secure connection failed: {reason}"),
        other => format!("network: {other}"),
    }
}

impl crate::app::App {
    /// Put the window on the check that just started, or back on an update that is
    /// already installed and only waits for its restart.
    pub(super) fn open_update(&mut self) {
        if self.taking_shot() {
            return;
        }
        match self.update.as_ref().map(|job| &job.state) {
            Some(State::Installed { .. }) => {}
            _ => self.update = Some(Job::start()),
        }
        self.open_dialog(super::dialogs::Dialog::Update);
    }

    pub(super) fn poll_update(&mut self) {
        let mut status = None;
        if let Some(job) = self.update.as_mut() {
            if job.poll() {
                if let State::Installed { version } = &job.state {
                    status = Some(if job.portable() {
                        format!("Updated to {version} — restart to use it")
                    } else {
                        format!("Installer for {version} is ready")
                    });
                }
            }
        }
        if let Some(status) = status {
            self.status = status;
        }
    }

    /// Put the download to work. A portable copy starts its new image; an installed copy
    /// starts the setup, which may ask Windows for permission to write its folder.
    pub(super) fn restart_after_update(&mut self, ctx: &egui::Context) {
        // Closing the window with a command still running would interrupt a commit or an
        // update halfway. The release stays ready, so the reader can come back to it.
        if self.runner.running {
            if let Some(job) = self.update.as_mut() {
                job.failed(
                    "A cvs command is still running. Wait for it to finish, then try again."
                        .to_string(),
                );
            }
            return;
        }

        let installing = self.update.as_ref().and_then(|job| {
            job.ready.as_ref().map(|ready| {
                (
                    ready.setup.clone(),
                    job.exe.parent().map(Path::to_path_buf),
                    job.scope,
                )
            })
        });
        if let Some((setup, dir, scope)) = installing {
            let Some(dir) = dir else {
                if let Some(job) = self.update.as_mut() {
                    job.failed("Cannot find the folder holding this program.".to_string());
                }
                return;
            };
            match launch_setup(&setup, &dir, scope) {
                Ok(()) => {
                    log::info!(
                        target: "cvsdesk::update",
                        "phase=setup result=started scope={scope:?}"
                    );
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(LaunchError::Cancelled) => {
                    log::warn!(target: "cvsdesk::update", "phase=setup result=cancelled");
                    if let Some(job) = self.update.as_mut() {
                        job.failed(
                            "The update needs administrator approval, and it was not given. \
                             CVS Desk was not changed."
                                .to_string(),
                        );
                    }
                }
                Err(LaunchError::Failed(reason)) => {
                    log::warn!(
                        target: "cvsdesk::update",
                        "phase=setup result=error {}",
                        cvsdesk::diag::scalar(&reason)
                    );
                    if let Some(job) = self.update.as_mut() {
                        job.failed(reason);
                    }
                }
            }
            return;
        }

        // A portable copy swapped its own programs; the new image only has to start.
        let Some(exe) = self.update.as_ref().map(|job| job.exe().to_path_buf()) else {
            return;
        };
        let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        match std::process::Command::new(&exe).args(&args).spawn() {
            Ok(_) => {
                log::info!(target: "cvsdesk::update", "phase=restart result=spawned");
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(error) => {
                log::warn!(
                    target: "cvsdesk::update",
                    "phase=restart result=error {}",
                    cvsdesk::diag::io_error(&error)
                );
                if let Some(job) = self.update.as_mut() {
                    job.failed(format!("cannot restart {}: {error}", exe.display()));
                }
            }
        }
    }
}

/// Why starting an installer did not happen.
enum LaunchError {
    /// The reader dismissed the administrator prompt.
    Cancelled,
    /// Something else went wrong, with a sentence a reader can act on.
    Failed(String),
}

/// Start the setup for this install. A per-user copy runs it as the reader; a machine-wide
/// copy elevates it, which is where Windows shows the administrator prompt.
fn launch_setup(setup: &Path, dir: &Path, scope: Install) -> Result<(), LaunchError> {
    let args = installer_arguments(dir, scope);
    if scope.is_machine() {
        return elevate(setup, &args);
    }
    std::process::Command::new(setup)
        .args(&args)
        .spawn()
        .map(|_| ())
        .map_err(|error| LaunchError::Failed(format!("cannot start the installer: {error}")))
}

/// The switches the update passes to the setup. `/MERGETASKS` keeps the answer the reader
/// gave about the `cvs` command instead of trusting the installer's memory of it.
fn installer_arguments(dir: &Path, scope: Install) -> Vec<String> {
    let mut args: Vec<String> = [
        "/SILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/NOCANCEL",
        "/CLOSEAPPLICATIONS",
    ]
    .iter()
    .map(|arg| arg.to_string())
    .collect();
    args.push(format!("/DIR={}", dir.display()));
    args.push(if layout::path_has_dir(dir) {
        "/MERGETASKS=addtopath".to_string()
    } else {
        "/MERGETASKS=!addtopath".to_string()
    });
    args.push(if scope.is_machine() {
        "/ALLUSERS".to_string()
    } else {
        "/CURRENTUSER".to_string()
    });
    let log = std::env::temp_dir()
        .join(layout::FOLDER)
        .join("install.log");
    if let Some(parent) = log.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    args.push(format!("/LOG={}", log.display()));
    args
}

/// One command line for `ShellExecuteExW`, which takes a string rather than an array.
fn command_line(args: &[String]) -> String {
    args.iter()
        .map(|arg| {
            if arg.contains(' ') || arg.contains('\t') {
                format!("\"{arg}\"")
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(windows)]
fn elevate(setup: &Path, args: &[String]) -> Result<(), LaunchError> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED};
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };

    fn wide(text: &OsStr) -> Vec<u16> {
        text.encode_wide().chain(std::iter::once(0)).collect()
    }

    let verb = wide(OsStr::new("runas"));
    let file = wide(setup.as_os_str());
    let parameters = wide(OsStr::new(&command_line(args)));
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.nShow = 1; // SW_SHOWNORMAL
    let started = unsafe { ShellExecuteExW(&mut info) };
    if started == 0 {
        let code = unsafe { GetLastError() };
        return Err(if code == ERROR_CANCELLED {
            LaunchError::Cancelled
        } else {
            LaunchError::Failed(format!(
                "Windows could not start the installer (error {code})"
            ))
        });
    }
    if !info.hProcess.is_null() {
        unsafe {
            CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn elevate(_setup: &Path, _args: &[String]) -> Result<(), LaunchError> {
    Err(LaunchError::Failed(
        "a machine-wide update needs Windows".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> Release {
        Release {
            version: update::Version::parse("0.2.0").unwrap(),
            tag: "v0.2.0".to_string(),
            page: "https://example.test/tag/v0.2.0".to_string(),
            package: "cvsdesk-v0.2.0-windows-x64.zip".to_string(),
            setup_name: "cvsdesk-v0.2.0-windows-x64-setup.exe".to_string(),
            zip: "https://example.test/pkg.zip".to_string(),
            setup: "https://example.test/setup.exe".to_string(),
            sums: "https://example.test/SHA256SUMS.txt".to_string(),
        }
    }

    fn job_with(rx: Receiver<Msg>) -> Job {
        Job {
            state: State::Checking,
            page: update::RELEASE_PAGE.to_string(),
            release: None,
            scope: Install::Portable,
            exe: PathBuf::new(),
            ready: None,
            rx: Some(rx),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn a_newer_release_waits_for_the_reader_to_take_it() {
        let (tx, rx) = channel();
        let mut job = job_with(rx);
        tx.send(Msg::Checked(Ok(Check::Newer(release())))).unwrap();

        assert!(job.poll());
        assert!(matches!(job.state, State::Available { .. }));
        assert!(!job.running(), "a settled check stops asking for frames");
        assert_eq!(job.page, "https://example.test/tag/v0.2.0");
    }

    #[test]
    fn the_latest_release_is_reported_as_current() {
        let (tx, rx) = channel();
        let mut job = job_with(rx);
        tx.send(Msg::Checked(Ok(Check::Current))).unwrap();

        assert!(job.poll());
        assert!(matches!(job.state, State::Current));
        assert!(!job.running());
    }

    #[test]
    fn progress_keeps_the_release_it_belongs_to() {
        let (tx, rx) = channel();
        let mut job = job_with(rx);
        job.release = Some(release());
        job.state = State::Downloading {
            release: release(),
            done: 0,
            total: None,
        };

        tx.send(Msg::Progress {
            done: 10,
            total: Some(20),
        })
        .unwrap();
        assert!(!job.poll(), "a download in flight is not settled");

        match job.state {
            State::Downloading { done, total, .. } => {
                assert_eq!(done, 10);
                assert_eq!(total, Some(20));
            }
            _ => panic!("progress must stay on the download it belongs to"),
        }
        assert!(job.running());
    }

    #[test]
    fn a_worker_that_stops_leaves_a_failure_not_a_spinner() {
        let (tx, rx) = channel();
        let mut job = job_with(rx);
        drop(tx);

        assert!(job.poll());
        match &job.state {
            State::Failed { reason } => assert!(reason.contains("stopped"), "{reason}"),
            _ => panic!("a lost worker must be reported as a failure"),
        }
        assert!(!job.running());
    }

    #[test]
    fn cancelling_stops_the_worker_and_keeps_the_release_for_a_retry() {
        let (tx, rx) = channel();
        let mut job = job_with(rx);
        job.release = Some(release());
        job.state = State::Downloading {
            release: release(),
            done: 5,
            total: Some(20),
        };

        job.cancel();

        assert!(job.cancel.load(Ordering::Relaxed));
        assert!(!job.running());
        assert!(matches!(job.state, State::Failed { .. }));
        assert!(job.release.is_some(), "a retry must not ask GitHub again");
        drop(tx);
    }

    #[test]
    fn a_downloaded_installer_waits_after_a_failed_start() {
        let (tx, rx) = channel();
        let mut job = job_with(rx);
        job.state = State::Downloading {
            release: release(),
            done: 0,
            total: None,
        };
        tx.send(Msg::Installed(Ok(Prepared {
            version: "0.2.0".to_string(),
            setup: Some(PathBuf::from("C:\\work\\cvsdesk\\setup.exe")),
        })))
        .unwrap();

        assert!(job.poll());
        assert!(matches!(job.state, State::Installed { .. }));
        assert!(job.ready.is_some());

        job.failed("The administrator prompt was dismissed.".to_string());
        assert!(matches!(job.state, State::Failed { .. }));
        job.retry();
        assert!(
            matches!(job.state, State::Installed { .. }),
            "a failed start must offer the same download again, not check GitHub"
        );
        assert!(job.ready.is_some());
    }

    #[test]
    fn a_machine_update_names_its_scope_and_keeps_the_path_answer() {
        let dir = Path::new("C:\\work\\cvsdesk");
        let args = installer_arguments(dir, Install::Machine);
        assert!(args.iter().any(|arg| arg == "/ALLUSERS"));
        assert!(args.iter().any(|arg| arg == "/SILENT"));
        let expected = if layout::path_has_dir(dir) {
            "/MERGETASKS=addtopath"
        } else {
            "/MERGETASKS=!addtopath"
        };
        assert!(args.iter().any(|arg| arg == expected), "{args:?}");
        assert!(
            args.iter().any(|arg| arg.starts_with("/DIR=")),
            "an update must stay in the folder it was installed to"
        );
    }

    #[test]
    fn a_per_user_update_does_not_ask_for_elevation() {
        let dir = Path::new("C:\\Users\\ann\\AppData\\Local\\programs\\cvsdesk");
        let args = installer_arguments(dir, Install::User);
        assert!(args.iter().any(|arg| arg == "/CURRENTUSER"));
        assert!(!args.iter().any(|arg| arg == "/ALLUSERS"));
    }

    #[test]
    fn a_command_line_quotes_only_what_needs_it() {
        let args = vec![
            "/SILENT".to_string(),
            "/DIR=C:\\work\\my programs\\cvsdesk".to_string(),
            "/MERGETASKS=!addtopath".to_string(),
        ];
        assert_eq!(
            command_line(&args),
            "/SILENT \"/DIR=C:\\work\\my programs\\cvsdesk\" /MERGETASKS=!addtopath"
        );
    }

    #[test]
    fn a_dropped_connection_is_worth_one_more_ask() {
        let dropped = ureq::Error::Io(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "eof",
        ));
        assert!(transport(dropped).1, "a dropped connection may come back");
        assert!(
            !transport(ureq::Error::StatusCode(404)).1,
            "a 404 is the answer, not a transport failure"
        );
        assert!(!transport(ureq::Error::StatusCode(403)).1);
    }

    /// Optional: reads the real release list, so the network, the proxy and the system
    /// certificate store can be checked by hand:
    /// `cargo test --bin cvsdesk -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn the_release_check_reaches_github() {
        let result = check(CURRENT);
        println!("check({CURRENT}) = {result:?}");
        assert!(result.is_ok(), "{result:?}");
    }

    /// Optional: downloads the real package and checks it, without installing anything:
    /// `cargo test --bin cvsdesk -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn the_release_package_downloads_and_unpacks() {
        let Check::Newer(release) = check("0.1.0").expect("the check must reach GitHub") else {
            panic!("a newer release must be offered");
        };
        let agent = agent(None, true);
        let (tx, _rx) = channel();
        let cancel = AtomicBool::new(false);
        let package =
            download(&agent, &release.zip, &cancel, &tx).expect("the package must arrive");
        let sums = fetch_text(&agent, &release.sums).expect("the checksum file must arrive");
        update::verify_sha256(&package, &sums, &release.package)
            .expect("the package must match its checksum");
        let exes = update::exes_from_zip(&package).expect("the package must hold both programs");
        assert!(
            exes.desk.len() > 1_000_000,
            "a released program is not tiny: {} bytes",
            exes.desk.len()
        );
        println!(
            "package {} bytes, {} / {} bytes unpacked",
            package.len(),
            exes.desk.len(),
            exes.cvs.len()
        );

        // The last step, on a folder that holds copies instead of the running program.
        let dir = std::env::temp_dir().join(format!("cvsdesk-update-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(update::DESK_EXE), b"old").unwrap();
        std::fs::write(dir.join(update::CVS_EXE), b"old").unwrap();
        update::install(&dir, &exes).expect("the package must install");
        assert_eq!(
            std::fs::read(dir.join(update::DESK_EXE)).unwrap().len(),
            exes.desk.len()
        );
        assert!(dir.join("cvsdesk.exe.old").exists(), "the old image stays");
        assert_eq!(update::cleanup(&dir).unwrap(), 1);
        assert!(!dir.join("cvsdesk.exe.old").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
