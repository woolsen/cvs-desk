//! The update check and install, on worker threads.
//!
//! The window asks once, when the user picks Help > Check for Updates; nothing here runs
//! on its own. A check and a download each run on their own thread and report through a
//! channel, the way the repository listing does, so no frame ever waits for github.com.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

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
    /// The two files are being put in place. This step is short and cannot be cancelled.
    Installing,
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
    Installed(Result<String, String>),
}

/// One run of the update window: the state it shows and the worker, if one is running.
pub(super) struct Job {
    pub(super) state: State,
    /// Where the release page is. The reader's way out when the program cannot update.
    pub(super) page: String,
    /// The release the check found, kept so a retry does not ask GitHub again.
    release: Option<Release>,
    /// The running image. Taken before a swap, which renames the file.
    exe: std::path::PathBuf,
    rx: Option<Receiver<Msg>>,
    cancel: Arc<AtomicBool>,
}

impl Job {
    pub(super) fn start() -> Job {
        let mut job = Job {
            state: State::Checking,
            page: update::RELEASE_PAGE.to_string(),
            release: None,
            exe: std::env::current_exe().unwrap_or_default(),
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
                    zip: String::new(),
                    sums: String::new(),
                },
            },
            page: update::RELEASE_PAGE.to_string(),
            release: None,
            exe: std::env::current_exe().unwrap_or_default(),
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn exe(&self) -> &Path {
        &self.exe
    }

    /// Ask again, or take the release the last check found.
    pub(super) fn retry(&mut self) {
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
        log::info!(
            target: "cvsdesk::update",
            "phase=download start version={}",
            release.version
        );
        std::thread::spawn(move || {
            let version = release.version.to_string();
            let result = download_and_install(&release, &exe, &cancel, &tx).map(|()| version);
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
                Msg::Installed(Ok(version)) => {
                    log::info!(
                        target: "cvsdesk::update",
                        "phase=install result=ok version={version}"
                    );
                    self.release = None;
                    self.state = State::Installed { version };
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

fn download_and_install(
    release: &Release,
    exe: &Path,
    cancel: &AtomicBool,
    tx: &Sender<Msg>,
) -> Result<(), String> {
    let agent = agent(None, true);
    let package = download_package(&agent, release, cancel, tx)?;
    let sums = fetch_text(&agent, &release.sums)?;
    update::verify_sha256(&package, &sums, &release.package)?;
    let exes = update::exes_from_zip(&package)?;
    let dir = exe
        .parent()
        .ok_or_else(|| "cannot find the folder holding this program".to_string())?;

    // From here the two files are replaced. Nothing may interrupt the swap: a cancel
    // already stopped the download above, and the window stops offering Cancel.
    let _ = tx.send(Msg::Installing);
    update::install(dir, &exes)?;
    Ok(())
}

/// Read the whole package into memory, reporting how much arrived as it goes. A release
/// package is a few tens of megabytes, so keeping it in memory is simpler than a folder
/// that must be cleaned up on every failure path.
fn download_package(
    agent: &ureq::Agent,
    release: &Release,
    cancel: &AtomicBool,
    tx: &Sender<Msg>,
) -> Result<Vec<u8>, String> {
    let mut response = open(agent, &release.zip)?;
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
                    status = Some(format!("Updated to {version} — restart to use it"));
                }
            }
        }
        if let Some(status) = status {
            self.status = status;
        }
    }

    /// Start the new program and let this one go. The path was remembered before the
    /// swap renamed the running image, so it names the new file.
    pub(super) fn restart_after_update(&mut self, ctx: &egui::Context) {
        let Some(job) = self.update.as_ref() else {
            return;
        };
        let exe = job.exe().to_path_buf();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> Release {
        Release {
            version: update::Version::parse("0.2.0").unwrap(),
            tag: "v0.2.0".to_string(),
            page: "https://example.test/tag/v0.2.0".to_string(),
            package: "cvsdesk-v0.2.0-windows-x64.zip".to_string(),
            zip: "https://example.test/pkg.zip".to_string(),
            sums: "https://example.test/SHA256SUMS.txt".to_string(),
        }
    }

    fn job_with(rx: Receiver<Msg>) -> Job {
        Job {
            state: State::Checking,
            page: update::RELEASE_PAGE.to_string(),
            release: None,
            exe: std::path::PathBuf::new(),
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
            download_package(&agent, &release, &cancel, &tx).expect("the package must arrive");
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
