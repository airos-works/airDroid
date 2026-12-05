//! The engine thread: first-run setup, the VM and its session, Android's
//! windows (composed from guest memory), input, apps and launchers.

use crate::host::{self, action, kind, Event};
use crate::keys;
use crate::paths::{Paths, Resources};
use crate::present::{self, Present};
use crate::settings::Settings;
use airdroid_core::compose::{buffer_changes, content_bounds, frame_changes, opaque_bounds, Buffer, Canvas};
use airdroid_core::proto::Rect;
use airdroid_core::guestmem::GuestMem;
use airdroid_core::images;
use airdroid_core::proto::{AppInfo, BootStage, ToGuest, ToHost, TouchKind};
use airdroid_core::control;
use airdroid_core::session::Session;
use std::os::unix::net::{UnixListener, UnixStream};
use airdroid_core::vm::{Accel, RamBackend, VmConfig};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub enum Msg {
    Host(Event),
    /// A request from the `airdroid` command and the connection to answer on.
    Control(control::Request, UnixStream),
    Guest(ToHost),
    GuestGone,
    /// The stop thread saw QEMU exit (or killed it).
    QemuExited,
    SetupProgress(String, f32),
    SetupDone(String, Result<(), String>),
    /// `airdroid upgrade` finished: (message, images changed)
    UpgradeDone(Result<bool, String>, Option<UnixStream>),
}

/// Where Android is; the main window shows it (AD_PHASE_* in
/// native/protocol.h: the discriminants).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    NotInstalled = 0,
    Downloading = 1,
    Stopped = 2,
    Starting = 3,
    Booted = 4,
    Stopping = 5,
}

/// Things asked for before Android was up.
enum Pending {
    Launch(String),
    Install(PathBuf),
    FullUi,
}

/// What a window's last composed frames were, to paint only what changed.
/// Its two bitmaps take turns: the one a frame is painted into holds the
/// frame before the last, so it needs what the last two frames changed.
#[derive(Default)]
struct Painted {
    /// the last frame's layers, the part of the window shown and its size
    layers: Vec<airdroid_core::proto::Layer>,
    area: Option<Rect>,
    size: (u32, u32),
    /// what the last frame changed against the one before; None: all of it
    changed: Option<Rect>,
    /// frames in a row composed like this (2 is enough to know)
    frames: u8,
    /// GPU buffers whose pixels are in guest memory (QEMU copied them, and
    /// a surface has shown them since)
    backed: std::collections::HashSet<u32>,
    /// for the debug log: frames, of them painted whole, pixels painted,
    /// buffers compared, ns comparing, ns reading and composing
    stats: [u64; 6],
}

struct Win {
    painted: Painted,
    canvas: Canvas,
    /// opaque bounds, recomputed when the layer geometry changes
    crop: Option<(Vec<(Rect, Rect)>, Option<Rect>)>,
    title: String,
    /// The part of the Android window shown (multi-window: the app's task
    /// inside a display-sized surface); None until something is visible,
    /// and the BWindow opens then.
    shown: Option<Rect>,
    /// bounds seen before the window opened (it opens once they hold for
    /// two frames: an app's first frame can sit at the display's corner)
    candidate: Option<Rect>,
    buttons: i32,
    touching: bool,
    /// the app's package (multi-window; empty otherwise)
    package: String,
    /// the frame this engine last gave the BWindow (shown can differ while
    /// the window's geometry is the user's, see hold)
    placed: Option<Rect>,
    hold: Hold,
    /// since when Android has shown the task fullscreen, which its
    /// caption's maximize button does: the window zooms instead
    fullscreen_since: Option<Instant>,
    /// the caption height the BWindow was told about
    caption: f32,
    /// zoomed (maximized): the frame to go back to
    unzoomed: Option<Rect>,
    /// where the task has been since when, and where it last stayed a
    /// while (Android animates a task going fullscreen: the frame to go
    /// back to from a zoom is the one before that)
    latest: Option<(Rect, Instant)>,
    rested: Option<Rect>,
}

/// Who decides where a multi-window window is and how big.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hold {
    /// Android: the window follows its task
    None,
    /// the user is moving or resizing the window (since then)
    Dragging(Instant),
    /// the user moved, resized or zoomed it to this frame; the window stays
    /// there until Android's task is there too (or a while has passed)
    Settling(Rect, Instant),
}

/// Android's freeform caption bar (framework decor_caption.xml: 32 dp
/// buttons with 5 dp margins) and the corners of a task that Android keeps
/// for resizing (SystemUI's freeform_resize_corner, 44 dp, half of it inside
/// the task). Clicks and touches there go nowhere, though the caption's
/// back and close buttons reach into them.
const CAPTION_DP: f32 = 42.0;
const RESIZE_CORNER_DP: f32 = 22.0;
/// Linux KEY_F11: Waydroid's Android toggles the focused task between
/// freeform and fullscreen with it.
const KEY_F11: u32 = 87;

impl Win {
    fn new(title: String, package: String) -> Win {
        Win {
            painted: Painted::default(),
            canvas: Canvas::new(),
            crop: None,
            title,
            shown: None,
            candidate: None,
            buttons: 0,
            touching: false,
            package,
            placed: None,
            hold: Hold::None,
            fullscreen_since: None,
            caption: 0.0,
            unzoomed: None,
            latest: None,
            rested: None,
        }
    }

    /// Host window coordinates to Android's, where a click on the caption
    /// bar reaches its button: in the task's top corners (`corner` pixels
    /// square) Android takes clicks for resizing, so a point there moves
    /// sideways out of the corner, onto the same 32 dp button.
    fn to_android_caption(&self, x: f32, y: f32, corner: f32) -> (f32, f32) {
        let (x, y) = self.to_android(x, y);
        let Some(a) = self.shown else { return (x, y) };
        let (l, t, r) = (a.x as f32, a.y as f32, (a.x + a.w) as f32);
        if self.caption <= 0.0 || y < t || y >= t + corner.min(self.caption) {
            return (x, y);
        }
        if x >= l && x < l + corner {
            (l + corner, y)
        } else if x >= r - corner && x < r {
            (r - corner - 1.0, y)
        } else {
            (x, y)
        }
    }

    /// Host window coordinates to Android window coordinates.
    fn to_android(&self, x: f32, y: f32) -> (f32, f32) {
        let (ox, oy) = self.shown.map_or((0, 0), |r| (r.x, r.y));
        (x + ox as f32, y + oy as f32)
    }
}

pub struct Engine {
    paths: Paths,
    settings: Settings,
    tx: Sender<Msg>,
    phase: Phase,
    vm: Option<VmConfig>,
    child: Option<Child>,
    session: Option<Session>,
    mem: Option<Arc<GuestMem>>,
    buffers: HashMap<u32, Buffer>,
    /// QEMU reads GPU frames for us (gpu=virgl on air/OS)
    present: Option<Present>,
    windows: HashMap<u32, Win>,
    pending: Vec<Pending>,
    /// frames to answer on the next tick: window, serial, and how long
    /// before that tick each was ready (ns; negative: too late for it)
    frames_done: Vec<(u32, u32, i64)>,
    next_vsync: Instant,
    modifiers: u32,
    apps: Vec<AppInfo>,
    /// Android's display density (dpi)
    dpi: u32,
    /// windows left minimized when Android hid their app's task: their
    /// (former) ids and the apps' packages
    hidden: HashMap<u32, String>,
    installs: HashMap<u32, String>,
    /// An install finished: the next app list's new apps get a notification.
    announce_new_apps: bool,
    /// The packages there were when the installs began (the list can
    /// show a new app before its install answers).
    install_baseline: Option<Vec<String>>,
    app_path: String,
    quitting: bool,
    /// The guest has started Android's init: `airdroid shell` and `logcat`
    /// can look at a start that does not finish.
    android_started: bool,
    /// QEMU runs (its handle may be with the stop thread): quitting waits
    /// for it, so the app never leaves a VM behind.
    qemu_alive: bool,
    epoch: Instant,
    cancel_setup: Arc<AtomicBool>,
    /// open audio streams (the host plays them; credits go back)
    audio: Vec<u32>,
    mics: HashMap<u32, Mic>,
    /// `airdroid` commands waiting for a guest answer, by request id
    waiters: HashMap<u32, UnixStream>,
    upgrading: bool,
    restart_after_stop: bool,
}

const FRAME: Duration = Duration::from_micros(16_667);

impl Engine {
    pub fn new(tx: Sender<Msg>) -> Engine {
        let paths = Paths::new();
        let settings = Settings::load(&paths.settings);
        Engine {
            app_path: host::app_path().unwrap_or_else(|| "/boot/system/apps/airDroid".into()),
            paths,
            settings,
            tx,
            phase: Phase::Stopped,
            vm: None,
            child: None,
            session: None,
            mem: None,
            buffers: HashMap::new(),
            present: None,
            windows: HashMap::new(),
            pending: Vec::new(),
            frames_done: Vec::new(),
            next_vsync: Instant::now(),
            modifiers: 0,
            apps: Vec::new(),
            dpi: 160,
            hidden: HashMap::new(),
            installs: HashMap::new(),
            announce_new_apps: false,
            install_baseline: None,
            quitting: false,
            android_started: false,
            qemu_alive: false,
            epoch: Instant::now(),
            cancel_setup: Arc::new(AtomicBool::new(false)),
            audio: Vec::new(),
            mics: HashMap::new(),
            waiters: HashMap::new(),
            upgrading: false,
            restart_after_stop: false,
        }
    }

    fn set_phase(&mut self, phase: Phase) {
        self.phase = phase;
        host::main_set_phase(phase as i32);
    }

    fn status(&self, text: &str) {
        host::main_set_status(text, -1.0);
    }

    // ---- lifecycle -----------------------------------------------------

    pub fn run(mut self, rx: Receiver<Msg>, args: Vec<String>) {
        host::main_set_multiwindow(self.settings.multi_windows);
        self.start_control();
        self.handle_args(&args);
        self.start_vm();
        loop {
            let timeout = self.next_vsync.saturating_duration_since(Instant::now());
            // audio credits need a short tick while streams are open
            let idle = if self.audio.is_empty() && self.mics.is_empty() { Duration::from_millis(250) } else { Duration::from_millis(10) };
            let msg = if self.frames_done.is_empty() { rx.recv_timeout(idle) } else { rx.recv_timeout(timeout.min(idle)) };
            match msg {
                Ok(Msg::Host(ev)) => self.host_event(ev),
                Ok(Msg::Control(req, conn)) => self.control(req, conn),
                Ok(Msg::Guest(m)) => self.guest_message(m),
                Ok(Msg::GuestGone) => self.vm_gone(),
                Ok(Msg::QemuExited) => {
                    self.qemu_alive = false;
                    self.vm_gone();
                }
                Ok(Msg::SetupProgress(text, p)) => host::main_set_status(&text, p),
                Ok(Msg::SetupDone(flavour, r)) => self.setup_done(&flavour, r),
                Ok(Msg::UpgradeDone(r, conn)) => self.upgrade_done(r, conn),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.vsync();
            self.audio_credits();
            self.microphones();
            // quit once Android is down (the stop thread reports QEMU gone,
            // killing it after 15 s)
            if self.quitting && self.child.is_none() && !self.qemu_alive {
                break;
            }
        }
        host::quit();
    }

    /// The control socket for the `airdroid` command.
    fn start_control(&self) {
        let _ = std::fs::create_dir_all(&self.paths.state);
        let path = control::socket_path(&self.paths.state);
        let _ = std::fs::remove_file(&path);
        let listener = match UnixListener::bind(&path) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("airDroid: control socket {}: {e}", path.display());
                return;
            }
        };
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .name("airDroid control".into())
            .spawn(move || {
                for conn in listener.incoming().flatten() {
                    let mut line = Vec::new();
                    let mut byte = [0u8; 1];
                    let mut c = conn;
                    use std::io::Read;
                    while c.read_exact(&mut byte).is_ok() && byte[0] != b'\n' && line.len() < 1 << 20 {
                        line.push(byte[0]);
                    }
                    match serde_json::from_slice::<control::Request>(&line) {
                        Ok(req) => {
                            if tx.send(Msg::Control(req, c)).is_err() {
                                return;
                            }
                        }
                        Err(e) => {
                            let _ = control::write_frame(&mut c, control::ERR, format!("airDroid: bad request: {e}\n").as_bytes());
                            let _ = control::write_frame(&mut c, control::EXIT, &2i32.to_le_bytes());
                        }
                    }
                }
            })
            .ok();
    }

    fn control(&mut self, req: control::Request, mut conn: UnixStream) {
        use control::Request as R;
        let finish = |conn: &mut UnixStream, text: &str, code: i32| {
            let kind = if code == 0 { control::OUT } else { control::ERR };
            if !text.is_empty() {
                let _ = control::write_frame(conn, kind, format!("{}\n", text.trim_end()).as_bytes());
            }
            let _ = control::write_frame(conn, control::EXIT, &code.to_le_bytes());
        };
// a shell is there before Android is: the way to see why a start hangs
        let early = matches!(req, R::Shell { .. }) && self.phase == Phase::Starting && self.android_started;
                match req {
            R::Status => {
                let text = match self.phase {
                    Phase::NotInstalled => "Android is not installed".to_string(),
                    Phase::Downloading => "Downloading Android".to_string(),
                    Phase::Stopped => "Android is stopped".to_string(),
                    Phase::Starting => "Android is starting".to_string(),
                    Phase::Booted => format!("Android is running ({} apps, {} windows)", self.apps.len(), self.windows.len()),
                    Phase::Stopping => "Android is stopping".to_string(),
                };
                finish(&mut conn, &text, 0);
            }
            R::List => {
                let mut out = String::new();
                for a in &self.apps {
                    out.push_str(&format!("{}\t{}\n", a.package, display_name(a)));
                }
                finish(&mut conn, &out, 0);
            }
            R::Stop => {
                self.stop_vm();
                finish(&mut conn, "", 0);
            }
            R::Upgrade => {
                if self.upgrading {
                    return finish(&mut conn, "An Android update is already in progress", 1);
                }
                let dir = self.paths.images(&self.settings.flavour);
                if self.phase == Phase::Downloading || images::installed(&dir).is_none() {
                    return finish(&mut conn, "Android is not installed yet", 1);
                }
                let _ = control::write_frame(&mut conn, control::OUT, b"Checking for newer Android images...\n");
                self.upgrading = true;
                let tx = self.tx.clone();
                let flavour = self.settings.flavour.clone();
                let cancel = self.cancel_setup.clone();
                std::thread::spawn(move || {
                    let mut last = Instant::now();
                    let tx2 = tx.clone();
                    let mut progress = |what: &str, done: u64, total: u64| {
                        if last.elapsed() > Duration::from_millis(500) {
                            last = Instant::now();
                            let p = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                            let _ = tx2.send(Msg::SetupProgress(format!("Updating Android: {what}"), p));
                        }
                    };
                    let r = images::upgrade(&dir, images::Arch::host(), &flavour, &mut progress, &cancel)
                        .map(|n| n.is_some())
                        .map_err(|e| e.to_string());
                    let _ = tx.send(Msg::UpgradeDone(r, Some(conn)));
                });
            }
            R::Launch { package } if self.phase != Phase::Booted => {
                self.request(Pending::Launch(package));
                finish(&mut conn, "Android is starting; the app opens when it is up.", 0);
            }
            R::Install { path } if self.phase != Phase::Booted => {
                self.request(Pending::Install(PathBuf::from(path)));
                finish(&mut conn, "Android is starting; the app is installed when it is up.", 0);
            }
            _ if self.phase != Phase::Booted && !early => finish(&mut conn, "Android is not running", 1),
            R::Install { path } => {
                if let Some(req) = self.request(Pending::Install(PathBuf::from(path))) {
                    self.waiters.insert(req, conn);
                }
            }
            req => {
                let Some(s) = self.session.clone() else { return finish(&mut conn, "Android is not running", 1) };
                let id = s.next_req();
                let msg = match req {
                    R::Shell { argv, uid, vm } => {
                        let argv = if argv.is_empty() { vec!["/system/bin/sh".into(), "-c".into(), "echo use: airdroid shell COMMAND".into()] } else { argv };
                        ToGuest::Exec { req: id, argv, android: !vm, uid, stdin: Vec::new() }
                    }
                    R::Remove { package } => ToGuest::RemoveApp { req: id, package },
                    R::Launch { package } => ToGuest::LaunchApp { req: id, package },
                    R::Intent { action, uri } => ToGuest::LaunchIntent { req: id, action, uri },
                    R::ShowFullUi => ToGuest::ShowFullUi { req: id },
                    R::SetProp { key, value } => ToGuest::SetProp { req: id, key, value },
                    _ => return,
                };
                if s.send(&msg).is_ok() {
                    self.waiters.insert(id, conn);
                } else {
                    finish(&mut conn, "the VM went away", 1);
                }
            }
        }
    }

    fn start_setup(&mut self) {
        if self.phase == Phase::Downloading {
            return;
        }
        self.set_phase(Phase::Downloading);
        host::main_set_status(if self.settings.flavour == "GAPPS" {
            "Downloading Android with Google Play Store…"
        } else {
            "Downloading Android (LineageOS 20, about 1 GB)…"
        }, 0.0);
        let tx = self.tx.clone();
        let dir = self.paths.images(&self.settings.flavour);
        let flavour = self.settings.flavour.clone();
        let cancel = self.cancel_setup.clone();
        std::thread::spawn(move || {
            let mut last = Instant::now() - Duration::from_secs(1);
            let mut progress = |what: &str, done: u64, total: u64| {
                if last.elapsed() < Duration::from_millis(200) && done < total {
                    return;
                }
                last = Instant::now();
                let p = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                let mb = |b: u64| b as f64 / 1_048_576.0;
                let _ = tx.send(Msg::SetupProgress(format!("{what}: {:.0} of {:.0} MB", mb(done), mb(total)), p));
            };
            let r = images::setup(&dir, images::Arch::host(), &flavour, &mut progress, &cancel).map(|_| ()).map_err(|e| e.to_string());
            let _ = tx.send(Msg::SetupDone(flavour, r));
        });
    }

    fn setup_done(&mut self, flavour: &str, r: Result<(), String>) {
        if self.quitting {
            return;
        }
        // The settings can change while a download is in flight.
        if self.settings.flavour != flavour {
            self.set_phase(Phase::Stopped);
            self.start_vm();
            return;
        }
        match r {
            Ok(()) => {
                self.set_phase(Phase::Stopped);
                self.start_vm();
            }
            Err(e) => {
                self.set_phase(Phase::NotInstalled);
                host::main_set_status(&format!("Could not download Android: {e}"), -1.0);
            }
        }
    }

    fn upgrade_done(&mut self, r: Result<bool, String>, conn: Option<UnixStream>) {
        self.upgrading = false;
        let (text, code) = match r {
            Ok(true) => ("Android was updated; it restarts now.".to_string(), 0),
            Ok(false) => ("Android is up to date.".to_string(), 0),
            Err(e) => (format!("Updating Android failed: {e}"), 1),
        };
        host::main_set_status(&text, -1.0);
        if let Some(mut c) = conn {
            let _ = control::write_frame(&mut c, if code == 0 { control::OUT } else { control::ERR }, format!("{text}\n").as_bytes());
            let _ = control::write_frame(&mut c, control::EXIT, &(code as i32).to_le_bytes());
        }
        if text.starts_with("Android was updated") && self.session.is_some() {
            // restart on the new images once the old VM is gone
            self.restart_after_stop = true;
            self.stop_vm();
        }
    }

    /// The folder Android sees as /sdcard/airOS, created when missing.
    fn shared_folder(&self) -> Option<PathBuf> {
        let s = self.settings.shared_folder.trim();
        if s.is_empty() {
            return None;
        }
        let dir = match s.strip_prefix("~/") {
            Some(rest) => PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/boot/home".into())).join(rest),
            None => PathBuf::from(s),
        };
        std::fs::create_dir_all(&dir).ok()?;
        Some(dir)
    }

    fn start_vm(&mut self) {
        if matches!(self.phase, Phase::Starting | Phase::Booted | Phase::Downloading) {
            return;
        }
        let images = self.paths.images(&self.settings.flavour);
        if images::installed(&images).is_none() {
            self.start_setup();
            return;
        }
        let res = match Resources::find(Some(std::path::Path::new(&self.app_path))) {
            Ok(r) => r,
            Err(e) => {
                self.status(&format!("airDroid is incomplete: {e}"));
                return;
            }
        };
        if !res.qemu_shares_ram {
            self.status("Warning: using linuxvm's QEMU; Android's screen cannot be shown.");
        }
        let _ = std::fs::create_dir_all(&self.paths.state);
        let _ = std::fs::create_dir_all(&self.paths.data);
        let userdata = self.paths.userdata();
        if !userdata.exists() {
            if let Err(e) = airdroid_core::qcow2::create(&userdata, 64 << 30) {
                self.status(&format!("Cannot create Android's data disk: {e}"));
                return;
            }
        }
        let (sw, sh) = host::screen_size();
        let (width, height) = if self.settings.multi_windows {
            // Android's display is the whole screen; each app a window in it
            (sw, sh)
        } else {
            (self.settings.width.min(sw), self.settings.height.min(sh))
        };
        // GPU: virgl when QEMU has it and a Mesa with EGL can drive a GPU
        let qemu_gl = res.qemu.parent().map(|d| d.join("lib/libvirglrenderer.so.1").exists()).unwrap_or(false);
        let gl = if qemu_gl { crate::paths::gl_environment() } else { None };
        // Venus (Vulkan) needs virglrenderer's render server next to QEMU,
        // and a Vulkan driver that can carry Android's window buffers
        let venus = self.settings.gpu == "venus"
            && gl.is_some()
            && res.qemu.parent().map(|d| d.join("virgl_render_server")).is_some_and(|server| {
                server.exists()
                    && match airdroid_core::vm::venus_check(&server) {
                        Ok(()) => true,
                        Err(why) => {
                            eprintln!("airDroid: Vulkan on the GPU is off, Android apps get lavapipe ({why})");
                            false
                        }
                    }
            });
        let (gpu, env) = match (self.settings.gpu.as_str(), gl) {
            ("none", _) | (_, None) => ("none".to_string(), Vec::new()),
            ("virgl", Some((env, _))) => ("virgl".to_string(), env),
            // experimental: Vulkan through Venus as well
            // without it, what "auto" would do
            ("venus", Some((env, _))) if venus => ("venus".to_string(), env),
            (_, Some((env, true))) => ("virgl".to_string(), env),
            (_, Some(_)) => ("none".to_string(), Vec::new()), // llvmpipe only: SwiftShader is faster
        };
        let share = self.shared_folder();
        let cfg = VmConfig {
            qemu: res.qemu,
            firmware: res.firmware,
            kernel: res.kernel,
            initrd: res.initrd,
            system_img: images.join("system.img"),
            vendor_img: images.join("vendor.img"),
            userdata,
            state_dir: self.paths.state.clone(),
            ram: RamBackend::for_platform(&self.paths.state),
            ram_mb: self.settings.ram_mb,
            cpus: self.settings.cpus,
            accel: Accel::detect(),
            width,
            height,
            dpi: self.settings.dpi,
            multi_windows: self.settings.multi_windows,
            google_play: Some(self.settings.flavour == "GAPPS"),
            gpu,
            env,
            share,
            host_present: true,
            timezone: host::timezone(),
            locale: host::locale(),
        };
        if cfg.accel == Accel::Tcg {
            self.status("Starting Android (no hardware virtualization: this will be slow)…");
        } else {
            self.status("Starting Android…");
        }
        let child = match cfg.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.status(&format!("Cannot start the Android VM: {e}"));
                return;
            }
        };
        let mut child = child;
        let (session, rx) = match Session::connect(&cfg.socket(), Duration::from_secs(30)) {
            Ok(v) => v,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                self.status(&format!("The Android VM did not come up: {e} (see {})", cfg.qemu_log().display()));
                return;
            }
        };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for m in rx {
                if tx.send(Msg::Guest(m)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Msg::GuestGone);
        });
        self.child = Some(child);
        self.qemu_alive = true;
        self.session = Some(session);
        self.present = cfg.present_socket().map(Present::new);
        self.vm = Some(cfg);
        self.set_phase(Phase::Starting);
        self.android_started = false;
        self.epoch = Instant::now();
    }

    fn stop_vm(&mut self) {
        if let Some(s) = &self.session {
            // (set_phase() would borrow all of self)
            self.phase = Phase::Stopping;
            host::main_set_phase(Phase::Stopping as i32);
            self.status("Stopping Android…");
            let _ = s.send(&ToGuest::Shutdown);
            // QEMU exits when the guest powers off; don't wait forever
            let child = self.child.take();
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                if let Some(mut c) = child {
                    for _ in 0..150 {
                        if let Ok(Some(_)) = c.try_wait() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    let _ = c.kill();
                    let _ = c.wait();
                }
                let _ = tx.send(Msg::QemuExited);
            });
        } else if let Some(mut c) = self.child.take() {
            // QEMU is still starting (no guest to ask yet): dropping the
            // handle would leave it running, so end it
            self.status("Stopping Android…");
            let _ = c.kill();
            let _ = c.wait();
            self.qemu_alive = false;
            self.vm_gone();
        }
    }

    fn vm_gone(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
            self.qemu_alive = false;
        }
        self.session = None;
        self.mem = None;
        self.buffers.clear();
        for id in self.windows.keys().chain(self.hidden.keys()).copied().collect::<Vec<_>>() {
            host::window_close(id);
        }
        self.windows.clear();
        self.hidden.clear();
        self.frames_done.clear();
        for (stream, m) in self.mics.drain() {
            if m.native {
                host::mic_close(stream);
            }
        }
        for stream in self.audio.drain(..) {
            host::audio_close(stream);
        }
        if self.phase != Phase::NotInstalled {
            self.set_phase(Phase::Stopped);
        }
        self.status("Android is stopped.");
        if std::mem::take(&mut self.restart_after_stop) && !self.quitting {
            self.start_vm();
        }
    }

    // ---- requests --------------------------------------------------------

    fn handle_args(&mut self, args: &[String]) {
        let mut it = args.iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--launch" | "-l" => {
                    if let Some(p) = it.next() {
                        self.request(Pending::Launch(p.clone()));
                    }
                }
                "--full-ui" => {
                    self.request(Pending::FullUi);
                }
                "--install" | "-i" => {
                    if let Some(p) = it.next() {
                        self.request(Pending::Install(PathBuf::from(p)));
                    }
                }
                "--stop" => {
                    self.stop_vm();
                }
                p if installable(p) => {
                    self.request(Pending::Install(PathBuf::from(p)));
                }
                _ => {}
            }
        }
    }

    /// Sends a request now, or queues it until Android is up; the id of an
    /// install (its Reply comes when it is done).
    fn request(&mut self, p: Pending) -> Option<u32> {
        if self.phase != Phase::Booted {
            self.pending.push(p);
            if self.phase == Phase::Stopped {
                self.start_vm();
            }
            return None;
        }
        let Some(s) = self.session.clone() else { return None };
        match p {
            Pending::Launch(package) => {
                let _ = s.send(&ToGuest::LaunchApp { req: s.next_req(), package });
                None
            }
            Pending::FullUi => {
                let _ = s.send(&ToGuest::ShowFullUi { req: s.next_req() });
                None
            }
            Pending::Install(path) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "app.apk".into());
                let guest = format!("/data/waydroid_tmp/{}", name.replace(' ', "_"));
                self.status(&format!("Installing {name}…"));
                if self.install_baseline.is_none() && !self.apps.is_empty() {
                    self.install_baseline = Some(self.apps.iter().map(|a| a.package.clone()).collect());
                }
                // the copy runs on its own thread: APKs can be large
                let tx = self.tx.clone();
                let req = s.next_req();
                self.installs.insert(req, name.clone());
                std::thread::spawn(move || match s.put_file(&path, &guest) {
                    Ok(_) => {
                        let _ = s.send(&ToGuest::InstallApk { req, path: guest });
                    }
                    Err(e) => {
                        let _ = tx.send(Msg::Guest(ToHost::Reply { req, ok: false, message: e.to_string() }));
                    }
                });
                Some(req)
            }
        }
    }

    // ---- guest -------------------------------------------------------------

    fn guest_message(&mut self, m: ToHost) {
        match m {
            ToHost::Hello { .. } => {
                if let Some(cfg) = &self.vm {
                    match cfg.open_guest_mem() {
                        Ok(mem) => self.mem = Some(Arc::new(mem)),
                        Err(e) => {
                            eprintln!("airDroid: guest memory: {e}");
                            self.status(&format!("Cannot see Android's memory: {e}"))
                        }
                    }
                }
            }
            ToHost::Log { text } if debug() => eprintln!("airDroid: guest: {text}"),
            ToHost::Status { stage, detail } => match stage {
                BootStage::Init => self.status("Starting Android…"),
                BootStage::StartingAndroid => {
                    self.android_started = true;
                    self.status("Starting Android…");
                }
                BootStage::FormattingData => self.status("Preparing Android's storage (first start)…"),
                BootStage::Booted => {
                    self.set_phase(Phase::Booted);
                    self.status(&format!("Android is running ({:.0} s to start).", self.epoch.elapsed().as_secs_f32()));
                    for p in std::mem::take(&mut self.pending) {
                        self.request(p);
                    }
                }
                BootStage::Stopped => self.status("Android stopped."),
                BootStage::Failed => self.status(&format!("Android failed to start: {detail}")),
                BootStage::Stuck => self.status(&format!(
                    "Android is not coming up ({detail}). Stop it, then try Start With New Data in the Android menu."
                )),
            },
            ToHost::Log { .. } => {}
            ToHost::BufferNew { id, width, height, stride, format, ranges } => {
                if let Some(mem) = &self.mem {
                    let b = Buffer::new(mem, width, height, stride, format, &ranges);
                    if debug() && id % 50 == 0 {
                        eprintln!("airDroid: buffer {id} {width}x{height} stride {stride} format {format:#x} in {} ranges", ranges.len());
                    }
                    if !b.valid && debug() {
                        eprintln!("airDroid: buffer {id} {width}x{height} not in guest RAM: {:?}", &ranges[..ranges.len().min(4)]);
                    }
                    self.buffers.insert(id, b);
                } else if debug() {
                    eprintln!("airDroid: buffer {id} before guest RAM was mapped");
                }
            }
            ToHost::BufferGpu { id, resource } => {
                if let Some(b) = self.buffers.get_mut(&id) {
                    b.resource = resource;
                }
            }
            ToHost::BufferDestroy { id } => {
                self.buffers.remove(&id);
            }
            ToHost::WindowNew { id, title, app_id, .. } if debug() && { eprintln!("airDroid: window {id} new '{title}' ({app_id})"); false } => {}
            ToHost::WindowDestroy { id } if debug() && { eprintln!("airDroid: window {id} destroyed"); false } => {}
            ToHost::WindowNew { id, title, app_id, .. } => {
                let title = window_title(&title, &app_id, &self.apps);
                let package = app_id.strip_prefix("waydroid.").unwrap_or("").to_string();
                // the app is back: the window left minimized when Android
                // hid its task makes room for this one
                if !package.is_empty() {
                    let back: Vec<u32> = self.hidden.iter().filter(|(_, p)| **p == package).map(|(id, _)| *id).collect();
                    for old in back {
                        self.hidden.remove(&old);
                        host::window_close(old);
                    }
                }
                self.windows.insert(id, Win::new(title, package));
            }
            ToHost::WindowUpdate { id, title, app_id, .. } => {
                let t = window_title(&title, &app_id, &self.apps);
                if let Some(w) = self.windows.get_mut(&id) {
                    if w.title != t {
                        host::window_set_title(id, &t);
                        w.title = t;
                    }
                }
            }
            ToHost::WindowDestroy { id } => {
                host::window_close(id);
                self.windows.remove(&id);
            }
            ToHost::WindowMinimize { id } => host::window_minimize(id),
            ToHost::WindowHidden { id } => {
                // Android hid the task: the window stays, minimized, and
                // brings the app back when it is restored
                match self.windows.remove(&id) {
                    Some(w) if !w.package.is_empty() && w.placed.is_some() => {
                        host::window_minimize(id);
                        self.hidden.insert(id, w.package);
                    }
                    _ => host::window_close(id),
                }
            }
            ToHost::Density { dpi } => {
                self.dpi = dpi.max(1);
                for w in self.windows.values_mut() {
                    w.caption = -1.0; // set again with the next frame
                }
            }
            ToHost::BufferDirty { id } => {
                for w in self.windows.values_mut() {
                    w.painted.backed.remove(&id);
                }
            }
            ToHost::Frame { window, serial, width, height, layers, damage } => {
                if debug() {
                    eprintln!(
                        "airDroid: frame {window}/{serial} {width}x{height} {:?}",
                        layers.iter().map(|l| (l.buffer, l.dst, self.buffers.get(&l.buffer).map(|b| b.valid))).collect::<Vec<_>>()
                    );
                }
                let multi = self.settings.multi_windows;
                let (caption_px, _) = self.chrome_px();
                if let Some(w) = self.windows.get_mut(&window) {
                    let full = Rect::new(0, 0, width as i32, height as i32);
                    // multi-window: just the app's task, where Android put it
                    // (its display is the screen, so that is screen coordinates)
                    let area = if multi {
                        // the task without its shadow (no per-pixel alpha
                        // windows here); recomputed when the layers move
                        let geometry: Vec<(Rect, Rect)> = layers.iter().map(|l| (l.src, l.dst)).collect();
                        let bounds = match &w.crop {
                            Some((g, b)) if *g == geometry => *b,
                            // the task only moved (the user dragged it): the
                            // same crop, moved (a GPU buffer's pixels may not
                            // be at hand to find it again right then)
                            Some((g, Some(b))) if let Some((dx, dy)) = translation(g, &geometry, full) => {
                                let b = Some(Rect::new(b.x + dx, b.y + dy, b.w, b.h));
                                w.crop = Some((geometry, b));
                                b
                            }
                            _ => {
                                // the shadows' extent is in the pixels: a GPU
                                // buffer's must be in guest memory for that
                                // (when QEMU reads frames straight into the
                                // window they are not)
                                if let Some(p) = self.present.as_mut() {
                                    for l in &layers {
                                        if let Some(b) = self.buffers.get(&l.buffer).filter(|b| b.resource != 0) {
                                            if let Err(e) = p.read_whole(b) {
                                                if debug() {
                                                    eprintln!("airDroid: {e}");
                                                }
                                            }
                                        }
                                    }
                                }
                                let b = opaque_bounds(&layers, &self.buffers).or_else(|| content_bounds(&layers));
                                w.crop = Some((geometry, b));
                                b
                            }
                        };
                        bounds.map(|b| b.intersect(&full))
                    } else {
                        Some(full)
                    };
                    let settled = match (w.shown, area) {
                        (None, Some(a)) if multi => {
                            let ok = w.candidate == Some(a);
                            w.candidate = Some(a);
                            ok
                        }
                        _ => true,
                    };
                    // Android made the task fullscreen (its caption's
                    // maximize button): the window zooms as air/OS windows
                    // do instead, and the task gets that frame (ZOOM event);
                    // the fullscreen frames are not shown meanwhile
                    let fullscreen = multi && area == Some(full);
                    if let Some(a) = area.filter(|_| settled) {
                        match w.latest {
                            Some((l, since)) if l == a => {
                                if since.elapsed() >= Duration::from_millis(250) && a != full {
                                    w.rested = Some(a);
                                }
                            }
                            _ => w.latest = Some((a, Instant::now())),
                        }
                    }
                    if !fullscreen {
                        w.fullscreen_since = None;
                    } else if w.fullscreen_since.is_none() && w.hold == Hold::None && w.placed.is_some_and(|p| p != full) {
                        if debug() {
                            eprintln!("airDroid: window {window} went fullscreen (was {:?}): zooming", w.rested);
                        }
                        w.fullscreen_since = Some(Instant::now());
                        host::window_zoom(window);
                    }
                    let zooming = fullscreen && w.fullscreen_since.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
                    if let Some(area) = area.filter(|a| !a.is_empty() && settled && !zooming) {
                        if debug() && w.shown != Some(area) {
                            eprintln!("airDroid: window {window} shows {area:?}");
                        }
                        // the user's frame holds until the task has it too
                        let hold = match w.hold {
                            Hold::None => false,
                            Hold::Dragging(since) => since.elapsed() < Duration::from_secs(120),
                            Hold::Settling(target, since) => !settled_at(area, target) && since.elapsed() < Duration::from_secs(3),
                        };
                        if !hold {
                            w.hold = Hold::None;
                        }
                        match w.placed {
                            None => host::window_open(window, &w.title, multi.then_some((area.x, area.y)), area.w as u32, area.h as u32, multi),
                            Some(old) if !hold => {
                                if (old.w, old.h) != (area.w, area.h) {
                                    host::window_resize(window, area.w as u32, area.h as u32);
                                }
                                if multi && (old.x, old.y) != (area.x, area.y) {
                                    host::window_move(window, area.x, area.y);
                                }
                            }
                            Some(_) => {}
                        }
                        if w.placed.is_none() || !hold {
                            w.placed = Some(area);
                        }
                        // a fullscreen task has no caption bar
                        let caption = if multi && area != full { caption_px } else { 0.0 };
                        if caption != w.caption {
                            w.caption = caption;
                            host::window_set_caption(window, caption);
                        }
                        w.shown = Some(area);
                        // straight into the window's bitmap; through the canvas
                        // only if there is none
                        let (aw, ah) = (area.w as u32, area.h as u32);
                        let canvas = &mut w.canvas;
                        let painted = &mut w.painted;
                        let buffers = &self.buffers;
                        let mut gpu = self.present.as_mut();
                        let direct = gpu.as_ref().and_then(|_| present::direct(&layers, buffers, area));
                        // Several layers: only what the last two frames
                        // changed is painted (the bitmap holds the frame
                        // before the last), and only buffers that came new
                        // are copied out of the GPU.
                        let same = painted.size == (aw, ah) && painted.area == Some(area);
                        // what the guest says its clients damaged, where
                        // the layers are where they were; without that,
                        // the layers that got another buffer
                        // (a solid layer's colour is in its src)
                        let in_place = painted.layers.len() == layers.len()
                            && painted.layers.iter().zip(&layers).all(|(a, b)| {
                                (a.src, a.dst, a.opaque) == (b.src, b.dst, b.opaque) && (a.buffer == u32::MAX) == (b.buffer == u32::MAX)
                            });
                        // whole copies of what the last frame showed: what
                        // this frame's buffers can be compared with
                        let before = painted.backed.clone();
                        painted.backed.retain(|id| layers.iter().any(|l| l.buffer == *id));
                        let changed = if !(same && painted.frames >= 1) {
                            None
                        } else if damage.len() != layers.len() {
                            frame_changes(&painted.layers, &layers)
                        } else if in_place {
                            let mut all = Rect::new(0, 0, 0, 0);
                            for ((l, was), d) in layers.iter().zip(&painted.layers).zip(&damage) {
                                let mut d = *d;
                                // "All of it", in another buffer than the
                                // last frame's: is it? (SurfaceFlinger's
                                // own composition target comes like that,
                                // every frame, with the same picture.)
                                let plain = l.src.w == l.dst.w && l.src.h == l.dst.h;
                                if !d.is_empty() && d == l.dst && plain && l.buffer != was.buffer && before.contains(&was.buffer) {
                                    if let (Some(new), Some(old)) = (buffers.get(&l.buffer), buffers.get(&was.buffer)) {
                                        let have = new.resource == 0
                                            || painted.backed.contains(&l.buffer)
                                            || gpu.as_deref_mut().is_some_and(|p| p.read_whole(new).is_ok());
                                        if have {
                                            if new.resource != 0 {
                                                painted.backed.insert(l.buffer);
                                            }
                                            let t0 = std::time::Instant::now();
                                            let c = buffer_changes(new, old, &l.src);
                                            painted.stats[3] += 1;
                                            painted.stats[4] += t0.elapsed().as_nanos() as u64;
                                            if let Some(c) = c {
                                                d = if c.is_empty() { c } else { Rect::new(l.dst.x + c.x - l.src.x, l.dst.y + c.y - l.src.y, c.w, c.h) };
                                            }
                                        }
                                    }
                                }
                                all = all.union(&d);
                            }
                            Some(all)
                        } else {
                            None
                        };
                        let repaint = match (same && painted.frames >= 2, changed, painted.changed) {
                            (true, Some(now), Some(before)) => Some(now.union(&before).intersect(&area)),
                            _ => None,
                        };
                        let mut composed = false;
                        let shown = host::window_frame(window, aw, ah, |out, frame_area| {
                            // one GPU layer: QEMU reads it into the bitmap
                            if let (Some(p), Some(d)) = (gpu.as_deref_mut(), direct) {
                                if frame_area >= 0 {
                                    match p.read_direct(d, frame_area, aw, ah) {
                                        Ok(()) => return,
                                        Err(e) if debug() => eprintln!("airDroid: {e}"),
                                        Err(_) => {}
                                    }
                                }
                            }
                            composed = true;
                            let region = repaint.unwrap_or(area);
                            painted.stats[0] += 1;
                            painted.stats[1] += repaint.is_none() as u64;
                            painted.stats[2] += region.w.max(0) as u64 * region.h.max(0) as u64;
                            if region.is_empty() {
                                return;
                            }
                            let t0 = std::time::Instant::now();
                            if let Some(p) = gpu.as_deref_mut() {
                                p.read_backings_for(&layers, buffers, region, &mut painted.backed);
                            }
                            let clip = repaint.map(|r| Rect::new(r.x - area.x, r.y - area.y, r.w, r.h));
                            canvas.compose_region(out, aw, ah, &layers, buffers, area.x, area.y, clip);
                            painted.stats[5] += t0.elapsed().as_nanos() as u64;
                        });
                        if debug() && painted.stats[0] >= 300 {
                            let st = std::mem::take(&mut painted.stats);
                            eprintln!(
                                "airDroid: composed {} frames: {} whole, {} px on average, {:.2} ms reading and composing; {} buffers compared, {:.2} ms each",
                                st[0],
                                st[1],
                                st[2] / st[0],
                                st[5] as f64 / st[0] as f64 / 1e6,
                                st[3],
                                if st[3] > 0 { st[4] as f64 / st[3] as f64 / 1e6 } else { 0.0 }
                            );
                        }
                        if composed {
                            painted.frames = if same { (painted.frames + 1).min(2) } else { 1 };
                            painted.changed = changed.map(|c| c.intersect(&area));
                            painted.layers.clone_from(&layers);
                            painted.area = Some(area);
                            painted.size = (aw, ah);
                        } else {
                            // read straight into the bitmap, or no bitmap
                            painted.frames = 0;
                            painted.backed.clear();
                        }
                        if !shown {
                            if let Some(p) = self.present.as_mut() {
                                p.read_backings(&layers, &self.buffers, area);
                            }
                            w.canvas.resize(aw, ah);
                            w.canvas.compose_at(&layers, &self.buffers, area.x, area.y);
                            host::window_present(window, &w.canvas.pixels, aw, ah);
                        }
                    }
                }
                // ready this long before the tick that was due when it came
                let now = Instant::now();
                let slack = match self.next_vsync.checked_duration_since(now) {
                    Some(early) => early.as_nanos() as i64,
                    None => -(now.duration_since(self.next_vsync).as_nanos() as i64),
                };
                self.frames_done.push((window, serial, slack));
            }
            ToHost::Cursor { window, buffer, .. } => host::window_hide_cursor(window, buffer.is_some()),
            ToHost::Apps { apps } => self.set_apps(apps),
            ToHost::Clipboard { text } => host::clipboard_set(&text),
            ToHost::Notify { id, app_name, package, title, body, image } => {
                let icon = self.apps.iter().find(|a| a.package == package).and_then(|a| a.icon_png.clone());
                host::notify(id, &app_name, &package, &title, &body, image.as_ref(), icon.as_deref());
            }
            ToHost::NotifyClose { .. } => {} // air/OS notifications expire by themselves
            ToHost::Reply { req, ok, message } if self.waiters.contains_key(&req) => {
                let mut conn = self.waiters.remove(&req).unwrap();
                if let Some(name) = self.installs.remove(&req) {
                    self.status(&format!("{name} {}.", if ok { "is installed" } else { "could not be installed" }));
                    if ok {
                        self.announce_installed();
                    }
                }
                let kind = if ok { control::OUT } else { control::ERR };
                if !message.trim().is_empty() {
                    let _ = control::write_frame(&mut conn, kind, format!("{}\n", message.trim_end()).as_bytes());
                }
                let _ = control::write_frame(&mut conn, control::EXIT, &(if ok { 0i32 } else { 1 }).to_le_bytes());
            }
            ToHost::Reply { req, ok, message } => {
                if let Some(name) = self.installs.remove(&req) {
                    if ok {
                        self.status(&format!("{name} is installed."));
                        self.announce_installed();
                    } else {
                        self.status(&format!("Installing {name} failed."));
                        host::alert("airDroid", &format!("Installing {name} failed:\n\n{}", message.trim()));
                    }
                } else if !ok {
                    self.status(message.trim());
                }
            }
            ToHost::ExecOutput { req, stderr, data } => {
                if let Some(conn) = self.waiters.get_mut(&req) {
                    if control::write_frame(conn, if stderr { control::ERR } else { control::OUT }, &data).is_err() {
                        self.waiters.remove(&req);
                    }
                }
            }
            ToHost::ExecDone { req, code } => {
                if let Some(mut conn) = self.waiters.remove(&req) {
                    let _ = control::write_frame(&mut conn, control::EXIT, &code.to_le_bytes());
                }
            }
            ToHost::AudioOpen { stream, rate, channels } => {
                host::audio_open(stream, rate, channels);
                self.audio.push(stream);
            }
            ToHost::AudioData { stream, data } => host::audio_write(stream, &data),
            ToHost::AudioClose { stream } => {
                host::audio_close(stream);
                self.audio.retain(|s| *s != stream);
            }
            ToHost::AudioInOpen { stream, rate, channels } => {
                let native = host::mic_open(stream, rate, channels);
                debug_log(&format!("microphone {stream}: {rate} Hz x{channels}, {}", if native { "audio input" } else { "no input: silence" }));
                self.mics.insert(stream, Mic { rate, channels, native, opened: Instant::now(), sent_frames: 0, got_data: false, last_data: Instant::now(), kicked: Instant::now(), level: Level::default() });
            }
            ToHost::AudioInClose { stream } => {
                if let Some(m) = self.mics.remove(&stream) {
                    if m.native {
                        host::mic_close(stream);
                    }
                }
            }
        }
    }

    /// Answers frames at the display's pace, so Android renders no faster.
    fn vsync(&mut self) {
        let now = Instant::now();
        if now < self.next_vsync {
            return;
        }
        self.next_vsync += FRAME;
        if self.next_vsync < now {
            self.next_vsync = now + FRAME;
        }
        if self.frames_done.is_empty() {
            return;
        }
        if let Some(s) = &self.session {
            for (window, serial, slack_ns) in self.frames_done.drain(..) {
                let _ = s.send(&ToGuest::FrameDone { window, serial, slack_ns });
            }
        } else {
            self.frames_done.clear();
        }
    }

    /// Captured audio to Android's record streams: the audio input's, or
    /// silence in real time when there is none (or it stays quiet: an
    /// input node that delivers nothing), so recording apps keep running.
    fn microphones(&mut self) {
        let Some(s) = &self.session else { return };
        for (&stream, m) in self.mics.iter_mut() {
            let due = m.opened.elapsed().as_micros() as u64 * m.rate as u64 / 1_000_000;
            let data = if m.native {
                let data = host::mic_take(stream);
                if !data.is_empty() {
                    m.got_data = true;
                    m.last_data = Instant::now();
                } else if m.last_data.elapsed() > MIC_GIVE_UP {
                    // nothing at all, or no more: the app recording must not
                    // be left without data (its file would come out empty)
                    debug_log(&format!(
                        "microphone {stream}: the audio input sends {} ({} frames so far); silence instead",
                        if m.got_data { "no more" } else { "nothing" },
                        m.sent_frames
                    ));
                    host::mic_close(stream);
                    m.native = false;
                    // silence from here on, in real time; not all at once
                    // for the time the input left out
                    m.sent_frames = due;
                } else if m.last_data.elapsed() > MIC_QUIET && m.kicked.elapsed() > MIC_QUIET {
                    // the system mixer stops the sound card when nothing
                    // plays any more, and the card is the microphone too
                    m.kicked = Instant::now();
                    let started = host::mic_restart();
                    debug_log(&format!(
                        "microphone {stream}: the audio input went quiet after {} frames; started again{}",
                        m.sent_frames,
                        if started { "" } else { " (that failed)" }
                    ));
                }
                data
            } else if due >= m.sent_frames + m.rate as u64 / 100 {
                vec![0u8; ((due - m.sent_frames) * m.channels as u64 * 2) as usize]
            } else {
                Vec::new()
            };
            if !data.is_empty() {
                let before = m.sent_frames / (m.rate as u64 * 2);
                m.sent_frames += data.len() as u64 / (m.channels as u64 * 2);
                if debug() {
                    m.level.add(&data);
                    if m.sent_frames / (m.rate as u64 * 2) != before {
                        let from = if m.native { "the audio input" } else { "silence" };
                        debug_log(&format!("microphone {stream}: two seconds of {from}: {}", m.level.take()));
                    }
                }
                let _ = s.send(&ToGuest::AudioIn { stream, data });
            }
        }
    }

    fn audio_credits(&mut self) {
        let Some(s) = &self.session else { return };
        for &stream in &self.audio {
            let bytes = host::audio_take_consumed(stream);
            if bytes > 0 {
                let _ = s.send(&ToGuest::AudioCredit { stream, bytes });
            }
        }
    }

    fn set_apps(&mut self, apps: Vec<AppInfo>) {
        // Android's own plumbing apps stay out of the list (as Waydroid hides them)
        const HIDDEN: [&str; 2] = ["com.android.inputmethod.latin", "com.android.documentsui"];
        let shown: Vec<AppInfo> = apps.into_iter().filter(|a| !HIDDEN.contains(&a.package.as_str())).collect();
        let list: Vec<(String, String, Option<Vec<u8>>)> =
            shown.iter().map(|a| (a.package.clone(), display_name(a), a.icon_png.clone())).collect();
        host::main_set_apps(&list);
        self.sync_launchers(&shown);
        self.apps = shown;
        if self.announce_new_apps {
            // the list after the install's answer settles it (a reinstall
            // adds no app)
            self.announce_installed();
            self.announce_new_apps = false;
            self.install_baseline = None;
        }
    }

    /// An install succeeded: a desktop notification per app that was not
    /// there when the installs began (a click opens it). The app list may
    /// come before or after the install's answer: without a new app yet,
    /// the next list is checked.
    fn announce_installed(&mut self) {
        let Some(before) = &self.install_baseline else { return };
        let new: Vec<&AppInfo> = self.apps.iter().filter(|a| !before.contains(&a.package)).collect();
        if new.is_empty() {
            self.announce_new_apps = true;
            return;
        }
        for (n, a) in new.iter().enumerate() {
            let name = display_name(a);
            host::notify(INSTALL_NOTIFY_ID + n as u32, "airDroid", &a.package, &format!("{name} is installed"), "Click to open it. It is in Deskbar's Android apps menu too.", None, a.icon_png.as_deref());
        }
        self.announce_new_apps = false;
        self.install_baseline = None;
    }

    /// One Deskbar entry per launchable app (Waydroid writes .desktop files).
    fn sync_launchers(&self, apps: &[AppInfo]) {
        let dir = &self.paths.launchers;
        let _ = std::fs::create_dir_all(dir);
        let mut keep = Vec::new();
        for a in apps {
            let file = dir.join(sanitize(&display_name(a)));
            host::make_launcher(&file, &self.app_path, &a.package, a.icon_png.as_deref());
            keep.push(file);
        }
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                if !keep.contains(&e.path()) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    // ---- host events --------------------------------------------------------

    /// Android's caption height and the size of the task corners that take
    /// no mouse clicks, in pixels (Android's display is the screen).
    fn chrome_px(&self) -> (f32, f32) {
        let scale = self.dpi as f32 / 160.0;
        ((CAPTION_DP * scale).round(), (RESIZE_CORNER_DP * scale).ceil() + 1.0)
    }

    fn send(&self, m: ToGuest) {
        if let Some(s) = &self.session {
            let _ = s.send(&m);
        }
    }

    fn host_event(&mut self, e: Event) {
        let ev = e.ev;
        let win = ev.window;
        match ev.kind {
            kind::MOUSE_MOVED => {
                let touch = self.settings.mouse_as_touch;
                let (_, corner) = self.chrome_px();
                if let Some(w) = self.windows.get(&win) {
                    let (x, y) = w.to_android_caption(ev.x, ev.y, corner);
                    if touch {
                        if w.touching {
                            self.send(ToGuest::Touch { window: win, id: 0, kind: TouchKind::Motion, x, y });
                        }
                    } else {
                        self.send(ToGuest::PointerMotion { window: win, x, y });
                    }
                }
            }
            kind::MOUSE_DOWN | kind::MOUSE_UP => {
                let touch = self.settings.mouse_as_touch;
                let (_, corner) = self.chrome_px();
                let Some(w) = self.windows.get_mut(&win) else { return };
                let old = w.buttons;
                let new = ev.buttons;
                w.buttons = new;
                let (x, y) = w.to_android_caption(ev.x, ev.y, corner);
                if touch {
                    let down = new & 1 != 0;
                    if down != w.touching {
                        w.touching = down;
                        let k = if down { TouchKind::Down } else { TouchKind::Up };
                        self.send(ToGuest::Touch { window: win, id: 0, kind: k, x, y });
                    }
                    return;
                }
                self.send(ToGuest::PointerMotion { window: win, x, y });
                // B_PRIMARY/SECONDARY/TERTIARY_MOUSE_BUTTON -> BTN_LEFT/RIGHT/MIDDLE
                for (bit, btn) in [(1, 0x110), (2, 0x111), (4, 0x112)] {
                    if (old ^ new) & bit != 0 {
                        self.send(ToGuest::PointerButton { window: win, button: btn, pressed: new & bit != 0 });
                    }
                }
            }
            kind::MOUSE_EXITED => self.send(ToGuest::PointerLeave { window: win }),
            kind::WHEEL => {
                // wl_pointer axis units: about 10 per wheel click, like Weston
                self.send(ToGuest::PointerAxis {
                    window: win,
                    dx: ev.dx * 10.0,
                    dy: ev.dy * 10.0,
                    discrete_x: ev.dx.round() as i32,
                    discrete_y: ev.dy.round() as i32,
                });
            }
            kind::KEY_DOWN | kind::KEY_UP if debug() && { eprintln!("airDroid: key {} raw {:#x} -> {:?} (window {win})", if ev.kind == kind::KEY_DOWN { "down" } else { "up" }, ev.key, keys::linux_key(ev.key)); false } => {}
            kind::KEY_DOWN | kind::KEY_UP => {
                if let Some(code) = keys::linux_key(ev.key) {
                    // Android repeats keys itself
                    if ev.kind == kind::KEY_DOWN && ev.repeat > 1 {
                        return;
                    }
                    self.send(ToGuest::Key { window: win, code, pressed: ev.kind == kind::KEY_DOWN });
                }
            }
            kind::MODIFIERS => {
                for (code, pressed) in keys::modifier_changes(ev.key as u32, ev.modifiers) {
                    self.send(ToGuest::Key { window: win, code, pressed });
                }
                self.modifiers = ev.modifiers;
            }
            kind::WINDOW_CLOSE if self.hidden.contains_key(&win) => {
                self.hidden.remove(&win);
                host::window_close(win);
            }
            kind::WINDOW_CLOSE => self.send(ToGuest::WindowClose { id: win }),
            kind::WINDOW_RESIZED => {
                let (w, h) = (ev.x as u32, ev.y as u32);
                if let Some(win_state) = self.windows.get(&win) {
                    let shown = win_state.shown.map(|r| (r.w as u32, r.h as u32));
                    if shown.is_some() && shown != Some((w, h)) && !self.settings.multi_windows {
                        self.send(ToGuest::WindowResize { id: win, width: w, height: h });
                    }
                }
            }
            kind::DRAG_BEGIN => {
                if let Some(w) = self.windows.get_mut(&win) {
                    w.hold = Hold::Dragging(Instant::now());
                    w.unzoomed = None;
                }
            }
            kind::TASK_BOUNDS | kind::ZOOM => {
                // the user moved or resized the window, or Android's caption
                // asked to maximize it: ZOOM has the frame air/OS gives a
                // zoomed window; zoomed already, it goes back instead
                let mut frame = Rect::new(ev.x as i32, ev.y as i32, ev.dx as i32, ev.dy as i32);
                let Some(w) = self.windows.get_mut(&win) else { return };
                if ev.kind == kind::ZOOM {
                    match w.unzoomed.take() {
                        Some(before) => frame = before,
                        None => w.unzoomed = w.rested.or(w.placed),
                    }
                    if debug() {
                        eprintln!("airDroid: window {win} zooms to {frame:?} (back to {:?})", w.unzoomed);
                    }
                    host::window_move(win, frame.x, frame.y);
                    host::window_resize(win, frame.w as u32, frame.h as u32);
                }
                w.hold = Hold::Settling(frame, Instant::now());
                if debug() {
                    eprintln!("airDroid: window {win} gets {frame:?} (fullscreen: {})", w.fullscreen_since.is_some());
                }
                if ev.kind == kind::ZOOM && w.fullscreen_since.is_some() {
                    // Android made the task fullscreen: freeform again
                    // (Waydroid's F11), then the zoomed bounds
                    for pressed in [true, false] {
                        self.send(ToGuest::Key { window: win, code: KEY_F11, pressed });
                    }
                }
                self.send(ToGuest::TaskBounds { id: win, x: frame.x, y: frame.y, width: frame.w as u32, height: frame.h as u32 })
            }
            kind::WINDOW_ACTIVATED if self.hidden.contains_key(&win) => {
                // restored from the Deskbar: Android shows the app again
                // (its new window replaces this one)
                let package = self.hidden[&win].clone();
                self.request(Pending::Launch(package));
            }
            kind::WINDOW_ACTIVATED => self.send(ToGuest::Focus { window: Some(win) }),
            kind::WINDOW_DEACTIVATED => {}
            kind::REFS => {
                if installable(&e.text) {
                    self.request(Pending::Install(PathBuf::from(&e.text)));
                } else {
                    host::alert(
                        "airDroid",
                        &format!("{} is not an Android app (an .apk file, or an .apkm, .xapk or .apks bundle).", e.text),
                    );
                }
            }
            kind::ARGV => {
                let args: Vec<String> = e.text.split('\0').filter(|s| !s.is_empty()).map(str::to_string).collect();
                self.handle_args(&args);
            }
            kind::APP_CLICKED => {
                self.request(Pending::Launch(e.text.clone()));
            }
            kind::CLIPBOARD => self.send(ToGuest::Clipboard { text: e.text.clone() }),
            kind::ACTION => match ev.key {
                action::SHOW_FULL_UI => {
                    self.request(Pending::FullUi);
                }
                action::INSTALL_APK => host::open_file_panel(),
                action::STOP => self.stop_vm(),
                action::START => {
                    if self.phase == Phase::Stopped {
                        self.start_vm()
                    }
                }
                action::SETUP => {
                    if self.upgrading {
                        self.status("An Android update is already in progress.");
                    } else if self.session.is_none() {
                        self.start_setup();
                    } else {
                        host::alert("airDroid", "Stop Android before downloading it again.");
                    }
                }
                action::NEW_DATA => {
                    if self.session.is_some() {
                        host::alert("airDroid", "Stop Android before starting it with new data.");
                    } else {
                        match set_data_aside(&self.paths.userdata()) {
                            Ok(Some(kept)) => {
                                self.status(&format!("Android's data so far is kept as {kept}. Starting with new data…"));
                                self.start_vm();
                            }
                            Ok(None) => self.start_vm(),
                            Err(e) => host::alert("airDroid", &format!("Android's data could not be set aside: {e}")),
                        }
                    }
                }
                action::TOGGLE_MULTIWINDOW => {
                    self.settings.multi_windows = !self.settings.multi_windows;
                    self.settings.save(&self.paths.settings);
                    host::main_set_multiwindow(self.settings.multi_windows);
                    host::alert("airDroid", "The change takes effect when Android starts next time.");
                }
                action::SETTINGS => host::settings_show(&self.settings),
                action::SAVE_SETTINGS => {
                    let before = self.settings.clone();
                    self.settings.apply_text(&e.text);
                    self.settings.save(&self.paths.settings);
                    if self.phase == Phase::NotInstalled && self.settings.flavour != before.flavour {
                        self.start_vm();
                    } else if self.session.is_some() && self.settings != before {
                        host::main_set_status("Settings saved: they apply the next time Android starts.", -1.0);
                    }
                }
                action::REMOVE_APP => {
                    if let Some(s) = &self.session {
                        let _ = s.send(&ToGuest::RemoveApp { req: s.next_req(), package: e.text.clone() });
                    }
                }
                _ => {}
            },
            kind::QUIT => {
                self.quitting = true;
                self.cancel_setup.store(true, std::sync::atomic::Ordering::Relaxed);
                // stop_vm also ends a QEMU that is still starting
                self.stop_vm();
            }
            _ => {}
        }
    }
}

/// Notification ids of install announcements (Android's count up from 1).
const INSTALL_NOTIFY_ID: u32 = 0x4000_0000;

fn debug_log(text: &str) {
    if debug() {
        eprintln!("airDroid: {text}");
    }
}

/// Whether a file is something to install by its name: an APK, or an app as
/// a bundle of split APKs (the guest looks at the contents).
fn installable(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".apk", ".apkm", ".xapk", ".apks"].iter().any(|ext| lower.ends_with(ext))
}

/// The audio input is started again when it has delivered nothing for this
/// long, and given up on (silence instead) after this long.
const MIC_QUIET: Duration = Duration::from_millis(250);
const MIC_GIVE_UP: Duration = Duration::from_secs(3);

/// An Android record stream being fed (see Engine::microphones).
struct Mic {
    rate: u32,
    channels: u32,
    /// the system's audio input (else silence)
    native: bool,
    opened: Instant,
    sent_frames: u64,
    got_data: bool,
    /// when the audio input last delivered something (or the stream opened)
    last_data: Instant,
    /// when the audio input was last started again
    kicked: Instant,
    /// what went to Android since the level was last logged (debug)
    level: Level,
}

/// Peak and energy of 16 bit samples, for the debug log.
#[derive(Default)]
struct Level {
    samples: u64,
    squares: f64,
    peak: u32,
}

impl Level {
    fn add(&mut self, data: &[u8]) {
        for pair in data.chunks_exact(2) {
            let v = i16::from_le_bytes([pair[0], pair[1]]) as i32;
            self.samples += 1;
            self.squares += (v * v) as f64;
            self.peak = self.peak.max(v.unsigned_abs());
        }
    }

    /// "peak 1234, -42.1 dBFS" and a fresh start.
    fn take(&mut self) -> String {
        let rms = if self.samples > 0 { (self.squares / self.samples as f64).sqrt() } else { 0.0 };
        let text = if rms > 0.0 {
            format!("peak {}, {:.1} dBFS", self.peak, 20.0 * (rms / 32768.0).log10())
        } else {
            "digital silence".to_string()
        };
        *self = Level::default();
        text
    }
}

pub(crate) fn debug() -> bool {
    static D: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *D.get_or_init(|| std::env::var("AIRDROID_DEBUG").is_ok())
}

fn display_name(a: &AppInfo) -> String {
    if a.name != a.package && !a.name.is_empty() {
        return a.name.clone();
    }
    // com.android.settings -> Settings
    let last = a.package.rsplit('.').next().unwrap_or(&a.package);
    let mut c = last.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => a.package.clone(),
    }
}

/// Whether Android's task (`area`) has the frame the user gave the window
/// (`target`): that one, or with its top lower down, as Android keeps
/// tasks below its status bar's place (the guest then keeps the bottom).
fn settled_at(area: Rect, target: Rect) -> bool {
    area == target
        || (area.x, area.w, area.y + area.h) == (target.x, target.w, target.y + target.h) && area.y > target.y && area.y < target.y + 64
}

/// The offset by which the layers (sources, destinations) of `b` sit from
/// where they were in `a`, if that is all that changed: same sources and
/// sizes, one offset. Layers covering the whole display (`full`, the
/// multi-window background) stay where they are.
fn translation(a: &[(Rect, Rect)], b: &[(Rect, Rect)], full: Rect) -> Option<(i32, i32)> {
    if a.len() != b.len() {
        return None;
    }
    let mut offset = None;
    for ((sa, da), (sb, db)) in a.iter().zip(b) {
        if sa != sb || (da.w, da.h) != (db.w, db.h) {
            return None;
        }
        if *da == full && *db == full {
            continue;
        }
        let d = (db.x - da.x, db.y - da.y);
        if *offset.get_or_insert(d) != d {
            return None;
        }
    }
    offset
}

fn window_title(title: &str, app_id: &str, apps: &[AppInfo]) -> String {
    if !title.is_empty() && title != "Waydroid" {
        return title.to_string();
    }
    if app_id == "Waydroid" || app_id.is_empty() {
        return "Android".into();
    }
    apps.iter().find(|a| a.package == app_id).map(display_name).unwrap_or_else(|| app_id.to_string())
}

fn sanitize(name: &str) -> String {
    name.chars().map(|c| if c == '/' || c == ':' { '-' } else { c }).collect()
}

/// Year, month, day, hour, minute, second (UTC) of seconds since 1970.
fn utc(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86400) as i64;
    let rem = (secs % 86400) as u32;
    // civil from days (Howard Hinnant's algorithm)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d, rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Renames Android's data disk so that the next start makes a new one:
/// "userdata.qcow2" becomes "userdata-20261122-081500.qcow2" beside it.
/// Nothing is deleted; renaming it back (with Android stopped) brings the
/// old data back. Returns the new name, or None if there was no disk.
fn set_data_aside(userdata: &std::path::Path) -> std::io::Result<Option<String>> {
    if !userdata.exists() {
        return Ok(None);
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (y, mo, d, h, mi, s) = utc(now);
    let stem = userdata.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "userdata".into());
    let mut name = format!("{stem}-{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}.qcow2");
    let mut n = 1;
    while userdata.with_file_name(&name).exists() {
        n += 1;
        name = format!("{stem}-{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}-{n}.qcow2");
    }
    std::fs::rename(userdata, userdata.with_file_name(&name))?;
    Ok(Some(name))
}

#[cfg(test)]
mod data_aside_tests {
    use super::*;

    #[test]
    fn dates_from_seconds() {
        assert_eq!(utc(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(utc(951782400), (2000, 2, 29, 0, 0, 0));
        assert_eq!(utc(1795335300), (2026, 11, 22, 8, 15, 0));
    }

    #[test]
    fn data_is_renamed_not_deleted() {
        let dir = std::env::temp_dir().join(format!("airdroid-aside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let disk = dir.join("userdata.qcow2");
        assert_eq!(set_data_aside(&disk).unwrap(), None);
        std::fs::write(&disk, b"old").unwrap();
        let kept = set_data_aside(&disk).unwrap().unwrap();
        assert!(kept.starts_with("userdata-2") && kept.ends_with(".qcow2"));
        assert!(!disk.exists());
        assert_eq!(std::fs::read(dir.join(&kept)).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod caption_tests {
    use super::*;

    #[test]
    fn clicks_in_the_caption_corners_reach_the_buttons() {
        // a task at 100,50 of 900x600; 47 px caption, 26 px corners (180 dpi)
        let mut w = Win::new("Settings".into(), "com.android.settings".into());
        w.shown = Some(Rect::new(100, 50, 900, 600));
        w.caption = 47.0;
        // window coordinates in, Android's out
        assert_eq!(w.to_android_caption(875.0, 20.0, 26.0), (973.0, 70.0)); // close: moved left
        assert_eq!(w.to_android_caption(880.0, 30.0, 26.0), (980.0, 80.0)); // below the corner
        assert_eq!(w.to_android_caption(20.0, 20.0, 26.0), (126.0, 70.0)); // back: moved right
        assert_eq!(w.to_android_caption(450.0, 10.0, 26.0), (550.0, 60.0)); // the middle
        assert_eq!(w.to_android_caption(890.0, 590.0, 26.0), (990.0, 640.0)); // bottom corner: as is
        w.caption = 0.0; // fullscreen: no caption
        assert_eq!(w.to_android_caption(875.0, 20.0, 26.0), (975.0, 70.0));
    }

    #[test]
    fn settling() {
        let r = Rect::new;
        let zoom = r(0, 0, 1784, 1080);
        assert!(settled_at(zoom, zoom));
        assert!(settled_at(r(0, 32, 1784, 1048), zoom)); // below Android's status bar
        assert!(!settled_at(r(0, 32, 1784, 1080), zoom)); // moved down whole
        assert!(!settled_at(r(428, 117, 464, 803), zoom)); // not yet
    }

    #[test]
    fn moved_layers() {
        let r = Rect::new;
        let a = vec![(r(0, 0, 1920, 1080), r(0, 0, 1920, 1080)), (r(0, 0, 488, 848), r(716, 100, 488, 848))];
        let full = r(0, 0, 1920, 1080);
        let mut b = a.clone();
        assert_eq!(translation(&a, &b, full), Some((0, 0)));
        b[1].1 = r(316, 265, 488, 848); // the background stays
        assert_eq!(translation(&a, &b, full), Some((-400, 165)));
        let mut c = b.clone();
        c.push((r(0, 0, 10, 10), r(0, 0, 10, 10)));
        assert_eq!(translation(&a, &c, full), None); // another layer
        b[1].1.w = 500;
        assert_eq!(translation(&a, &b, full), None); // resized
        let two = vec![a[1], (r(0, 0, 50, 50), r(800, 100, 50, 50))];
        let moved = vec![(a[1].0, r(720, 100, 488, 848)), (two[1].0, r(800, 100, 50, 50))];
        assert_eq!(translation(&two, &moved, full), None); // not all of it
    }
}
