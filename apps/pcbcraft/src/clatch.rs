//! PCBCraft as a clapp: started by the Clatch launcher (`pcbcraft app`), beside the person's agent.
//!
//! The launcher's control pipe tells the app when to end, and carries to the agent what the person
//! does in the window ([`pcbcraft_app::person`]). The agent works on the open project through
//! `pcbcraft-agent`, which finds this window's live connection by the connection file in the data
//! folder the launcher gives every app. That folder is also the app's whole profile, so an
//! installed PCBCraft is left alone.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use clapp_pipe::{Client, SignalDecl, SignalType};
use eframe::egui;
use pcbcraft_app::PcbApp;
use pcbcraft_app::person::{EDITED, VIEW};
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// The app's name in `clatch.json`.
const APP_ID: &str = "com.breksos.pcbcraft";
/// The argument `clatch.json` starts the app with.
pub const APP_MODE: &str = "app";
/// The live connection's file in the data folder, which `pcbcraft-agent` reads.
const CONNECTION_FILE: &str = "connection.json";
/// How long the launcher may take to answer before the window opens.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// The link to the launcher, while the app runs.
#[derive(Clone)]
pub struct Link {
    data_dir: PathBuf,
    reports: UnboundedSender<(&'static str, Value)>,
    /// The launcher asked the app to end, or is gone.
    quit: Arc<AtomicBool>,
    /// Wakes the window, once there is one.
    window: Arc<OnceLock<egui::Context>>,
}

/// Connect to the launcher for an app started with [`APP_MODE`]. Started that way by anyone else,
/// it has the launcher start the app and ends this process. Call it before any other thread runs:
/// the token the launcher passed is taken out of the environment.
pub fn connect() -> Result<Link, String> {
    if clapp_pipe::clatch_init(APP_ID).map_err(|error| error.to_string())? {
        std::process::exit(0);
    }
    let data_dir = std::env::var_os("CLATCH_DATA_DIR").map(PathBuf::from).filter(|dir| dir.is_absolute());
    let data_dir = data_dir.ok_or("Clatch gave no data folder (CLATCH_DATA_DIR)")?;
    std::fs::create_dir_all(&data_dir).map_err(|error| format!("{}: {error}", data_dir.display()))?;
    let identity = clapp_pipe::Identity::from_env().ok_or("Clatch gave no address to connect to")?;
    let (reports, outgoing) = unbounded_channel();
    let link = Link { data_dir, reports, quit: Arc::default(), window: Arc::default() };
    let (connected, handshake) = sync_channel(1);
    let pipe = link.clone();
    std::thread::Builder::new()
        .name("clatch".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(error) => return drop(connected.send(Err(error.to_string()))),
            };
            runtime.block_on(async {
                match Client::connect(identity, &signals()).await {
                    Ok(client) => {
                        let _ = connected.send(Ok(()));
                        serve(client, outgoing).await;
                        pipe.ask_to_quit();
                    }
                    Err(error) => drop(connected.send(Err(error.to_string()))),
                }
            });
        })
        .map_err(|error| error.to_string())?;
    handshake.recv_timeout(HANDSHAKE).map_err(|_| "Clatch didn't answer".to_string())??;
    Ok(link)
}

/// The signals `clatch.json` declares.
fn signals() -> [SignalDecl; 2] {
    let signal = |id: &str, signal_type| SignalDecl { id: id.into(), signal_type };
    [signal(VIEW, SignalType::Buffered), signal(EDITED, SignalType::Context)]
}

/// Answer the launcher and pass the reports on, until the launcher ends the app or is gone.
async fn serve(mut client: Client, mut outgoing: UnboundedReceiver<(&'static str, Value)>) {
    loop {
        tokio::select! {
            ended = client.serve() => {
                if let Err(error) = ended {
                    eprintln!("Clatch: {error}");
                }
                return;
            }
            Some((signal, report)) = outgoing.recv() => {
                if let Err(error) = client.signal(signal, report).await {
                    eprintln!("Clatch: the {signal} signal wasn't sent: {error}");
                }
            }
        }
    }
}

impl Link {
    /// The folder for everything the app keeps.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The live connection's file, with one a crashed window left removed: the window never
    /// overwrites a file that is there.
    pub fn connection_file(&self) -> PathBuf {
        let file = self.data_dir.join(CONNECTION_FILE);
        if let Err(error) = std::fs::remove_file(&file)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("{}: {error}", file.display());
        }
        file
    }

    /// Join the window to the launcher: the person's actions are reported, and the launcher's
    /// request to end closes it as Quit does.
    pub fn attach(&self, ctx: &egui::Context, app: &mut PcbApp) {
        let _ = self.window.set(ctx.clone());
        let reports = self.reports.clone();
        app.listen_to_person(
            Box::new(move |signal, report| {
                // The pipe's end is gone only once the app has been asked to end.
                let _ = reports.send((signal, report));
            }),
            Arc::clone(&self.quit),
        );
    }

    /// The window has closed: agents find no window any more.
    pub fn detach(&self) {
        let _ = std::fs::remove_file(self.data_dir.join(CONNECTION_FILE));
    }

    /// Ask the window to close as the person would: it asks about unsaved work first.
    fn ask_to_quit(&self) {
        self.quit.store(true, Ordering::Release);
        if let Some(ctx) = self.window.get() {
            ctx.request_repaint();
        }
    }
}
