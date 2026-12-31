//! One task per controller. It owns the connection; the window only sees `View`.
use crate::{joycon::*, radio::Radio, store::*};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Phase {
    #[default]
    Off,
    Waiting,
    Ready,
    Backup,
    Write,
}

#[derive(Clone, Default, Debug)]
pub struct View {
    pub phase: Phase,
    pub transport: Transport,
    pub serial: String,
    pub colors: Option<Colors>,
    /// The colors can't be changed.
    pub fixed: bool,
    pub backups: Vec<Backup>,
    pub progress: f32,
    pub left: Option<Duration>,
    pub message: Option<String>,
    /// A write went wrong, so no more are allowed.
    pub stuck: bool,
}

pub enum Cmd {
    Connect(Transport),
    /// Cancels a search or a backup.
    Stop,
    Disconnect,
    Backup,
    Write(Colors),
    Quit,
}

pub struct Worker {
    pub view: Arc<Mutex<View>>,
    pub tx: UnboundedSender<Cmd>,
    pub task: tokio::task::JoinHandle<()>,
}

struct Task {
    kind: Kind,
    view: Arc<Mutex<View>>,
    radio: Arc<Radio>,
    store: Arc<Store>,
    changed: Box<dyn Fn() + Send + Sync>,
}

pub fn spawn(
    rt: &tokio::runtime::Handle,
    kind: Kind,
    radio: Arc<Radio>,
    store: Arc<Store>,
    changed: impl Fn() + Send + Sync + 'static,
) -> Worker {
    let (tx, rx) = unbounded_channel();
    let view = Arc::new(Mutex::new(View::default()));
    let s = Task { kind, view: view.clone(), radio, store, changed: Box::new(changed) };
    Worker { view, tx, task: rt.spawn(s.run(rx)) }
}

impl Task {
    fn set(&self, f: impl FnOnce(&mut View)) {
        f(&mut self.view.lock().unwrap());
        (self.changed)();
    }

    async fn run(self, mut rx: UnboundedReceiver<Cmd>) {
        while let Some(c) = rx.recv().await {
            let transport = match c {
                Cmd::Quit => return,
                Cmd::Connect(t) => t,
                _ => continue,
            };
            self.set(|v| *v = View { phase: Phase::Waiting, transport, ..View::default() });
            let end = tokio::select! {
                r = self.connect(transport) => r,
                quit = async { loop { match rx.recv().await {
                    Some(Cmd::Stop) => break false,
                    None | Some(Cmd::Quit) => break true,
                    _ => {}
                }}} => { if quit { return } Ok(None) }
            };
            let end = match end {
                Ok(Some((link, id))) => {
                    let r = self.connected(link, id, transport, &mut rx).await;
                    if r == Ok(true) {
                        return;
                    }
                    r.map(|_| ())
                }
                Ok(None) => Ok(()),
                Err(e) => Err(e),
            };
            self.set(|v| {
                let phase = std::mem::take(&mut v.phase);
                v.message = end.err().map(|e| match (e, phase) {
                    (Fail::Problem(t), _) => t.into(),
                    (_, Phase::Backup) => "The controller disconnected. Connect it again to resume the backup.".into(),
                    (_, Phase::Write) => {
                        "The controller disconnected during the change. Connect it again to check its colors.".into()
                    }
                    _ => "The controller disconnected.".into(),
                });
            });
        }
    }

    async fn connect(&self, transport: Transport) -> Res<Option<(Link, Id)>> {
        let start = Instant::now();
        let mut errors = 0;
        while start.elapsed() < Duration::from_secs(180) {
            let found = async {
                let Some(wire) = self.radio.open(self.kind, transport).await? else { return Ok(None) };
                let mut link = Link::new(wire);
                let id = identify(&link.read(AREA).await?)?;
                Ok(Some((link, id)))
            };
            match found.await {
                Ok(None) => {
                    errors = 0;
                    if transport == Transport::Usb {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                }
                Ok(Some((_, id))) if id.kind != self.kind => {
                    return Err(Fail::Problem("This controller reports the wrong type."));
                }
                Ok(found) => return Ok(found),
                Err(Fail::Lost(e)) => {
                    eprintln!("connect: {e}");
                    errors += 1;
                    if errors == 4 {
                        return Err(Fail::Problem(match transport {
                            Transport::Usb => {
                                "USB isn't working. Replug the controller, close Steam or browser tools, and try again."
                            }
                            Transport::Ble => "Bluetooth isn't working. Check that it's turned on, then try again.",
                        }));
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Err(e) => return Err(e),
            }
        }
        Err(Fail::Problem("No controller found."))
    }

    /// Returns Ok(true) to quit and Ok(false) to disconnect.
    async fn connected(
        &self,
        mut link: Link,
        id: Id,
        transport: Transport,
        rx: &mut UnboundedReceiver<Cmd>,
    ) -> Res<bool> {
        let list = || self.store.list(&id.serial).into_iter().map(|b| b.0).collect();
        self.set(|v| {
            *v = View {
                phase: Phase::Ready,
                transport,
                serial: id.serial.clone(),
                colors: Some(id.colors.clone()),
                fixed: id.fixed,
                backups: list(),
                ..View::default()
            }
        });
        loop {
            let c = tokio::select! { c = rx.recv() => c, e = link.idle() => return Err(e) };
            let mut quit = false;
            let r = match c {
                None | Some(Cmd::Quit) => return Ok(true),
                Some(Cmd::Disconnect) => return Ok(false),
                Some(Cmd::Connect(_) | Cmd::Stop) => continue,
                Some(Cmd::Backup) => {
                    self.set(|v| (v.phase, v.message, v.progress, v.left) = (Phase::Backup, None, 0.0, None));
                    let mut shown: Option<Instant> = None;
                    let mut tick = |p, left| {
                        match rx.try_recv() {
                            Ok(Cmd::Quit) => quit = true,
                            Ok(Cmd::Stop) => return false,
                            _ => {}
                        }
                        if shown.is_none_or(|t| t.elapsed() > Duration::from_millis(250)) {
                            shown = Some(Instant::now());
                            self.set(|v| (v.progress, v.left) = (p, left));
                        }
                        !quit
                    };
                    back_up(&mut link, &self.store, &id.serial, &mut tick).await.map(|_| ())
                }
                Some(Cmd::Write(colors)) => {
                    if self.view.lock().unwrap().stuck {
                        continue;
                    }
                    self.set(|v| (v.phase, v.message) = (Phase::Write, None));
                    let r = self.write(&mut link, &id.serial, &colors).await;
                    if r.is_ok() {
                        self.set(|v| v.colors = Some(colors.clone()));
                    }
                    r
                }
            };
            if quit {
                return Ok(true);
            }
            let message = match r {
                Ok(()) => None,
                Err(e @ Fail::Lost(_)) => return Err(e),
                Err(Fail::Problem(t)) => Some(t.to_string()),
                Err(Fail::Damaged) => {
                    self.set(|v| v.stuck = true);
                    Some(
                        "The controller's memory doesn't read back as expected. Writing is off. Keep its backup."
                            .into(),
                    )
                }
            };
            self.set(|v| (v.phase, v.message, v.backups) = (Phase::Ready, message, list()));
        }
    }

    async fn write(&self, link: &mut Link, serial: &str, colors: &Colors) -> Res<()> {
        let mut now = link.area().await?;
        let current = identify(&now)?;
        let r = current.kind.look_range();
        let saved = self.store.list(serial);
        let Some((_, first)) = saved.first() else {
            return Err(Fail::Problem("Back up this controller first."));
        };
        if current.serial != serial || !saved.iter().any(|b| same_except_look(&b.1[AREA..AREA_END], &now, current.kind))
        {
            return Err(Fail::Problem("This controller's memory doesn't match its backup. Nothing was written."));
        }
        let look = new_look(current.kind, &now[r.clone()], &first[AREA..AREA_END][r.clone()], colors)?;
        // The first write to a controller repeats what it already has.
        let tried = self.store.folder(serial)?.join("write-tested");
        if !tried.exists() {
            let same = now[r].to_vec();
            now = link.write_look(&now, current.kind, &same).await?;
            let _ = std::fs::write(tried, "");
        }
        link.write_look(&now, current.kind, &look).await.map(|_| ())
    }
}
