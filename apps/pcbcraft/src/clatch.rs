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

/// What Clatch gave this launch.
pub struct Launched {
    /// The launcher's control pipe: present when Clatch started the app, absent in a development
    /// run (`CLATCH_STANDALONE=1`).
    pub link: Option<Link>,
    /// The folder for everything the app keeps: the launcher's own, or in a development run the
    /// absolute `CLATCH_DATA_DIR` when one is set (otherwise the app's ordinary folder).
    pub data_dir: Option<PathBuf>,
}

/// The one plain sentence for a launch Clatch could not take over.
fn needs_clatch(error: &str) -> String {
    format!("PCBCraft runs under Clatch, which could not be started ({error}): install Clatch and open PCBCraft from there.")
}

/// The profile folder a development run keeps its data in: `CLATCH_DATA_DIR`, when it is an
/// absolute path.
fn standalone_data_dir(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|dir| dir.is_absolute())
}

/// Start the window's side of Clatch, for every launch that opens a window. Started by Clatch it
/// connects to the launcher; with `CLATCH_STANDALONE=1` it goes on without one; started any other
/// way it has the launcher start the app and ends this process, and when the launcher cannot be
/// started that is an error, never an ordinary window. Call it before any other thread runs: the
/// token the launcher passed is taken out of the environment.
pub fn start() -> Result<Launched, String> {
    if clapp_pipe::clatch_init(APP_ID).map_err(|error| needs_clatch(&error.to_string()))? {
        std::process::exit(0);
    }
    let Some(identity) = clapp_pipe::Identity::from_env() else {
        let data_dir = standalone_data_dir(std::env::var_os("CLATCH_DATA_DIR"));
        if let Some(dir) = &data_dir {
            std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        }
        return Ok(Launched { link: None, data_dir });
    };
    let link = connect(identity)?;
    let data_dir = Some(link.data_dir().to_path_buf());
    Ok(Launched { link: Some(link), data_dir })
}

/// Connect to the launcher that started this app.
fn connect(identity: clapp_pipe::Identity) -> Result<Link, String> {
    let data_dir = standalone_data_dir(std::env::var_os("CLATCH_DATA_DIR"));
    let data_dir = data_dir.ok_or("Clatch gave no data folder (CLATCH_DATA_DIR)")?;
    std::fs::create_dir_all(&data_dir).map_err(|error| format!("{}: {error}", data_dir.display()))?;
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

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    fn manifest() -> Value {
        serde_json::from_str(include_str!("../../../clapp/clatch.json")).unwrap_or_default()
    }

    /// A signal the app sends must be declared with the same id and type, or the launcher drops it;
    /// one declared and never sent is a promise the agent waits on.
    #[test]
    fn the_signals_sent_are_the_signals_the_manifest_declares() {
        let mut declared = manifest()["connector"]["signals"].as_array().cloned().unwrap_or_default();
        let mut sent: Vec<Value> = super::signals().iter().map(|signal| json!(signal)).collect();
        declared.sort_by_key(|signal| signal["id"].to_string());
        sent.sort_by_key(|signal| signal["id"].to_string());
        assert_eq!(sent, declared);
    }

    /// The id the app registers under and the argument Clatch starts it with are the manifest's.
    #[test]
    fn the_app_registers_under_the_manifest_id() {
        let manifest = manifest();
        assert_eq!(manifest["id"], json!(super::APP_ID));
        assert_eq!(manifest["launch"]["args"], json!([super::APP_MODE]));
    }

    /// A development run keeps its data in `CLATCH_DATA_DIR` only when that is an absolute path.
    #[test]
    fn a_standalone_run_uses_only_an_absolute_data_folder() {
        let absolute = std::env::temp_dir();
        assert_eq!(super::standalone_data_dir(Some(absolute.clone().into_os_string())), Some(absolute));
        assert_eq!(super::standalone_data_dir(Some("relative/folder".into())), None);
        assert_eq!(super::standalone_data_dir(None), None);
    }

    /// A launch Clatch cannot take over ends with one plain sentence that names the way out.
    #[test]
    fn a_failed_handoff_is_one_plain_sentence() {
        let message = super::needs_clatch("not found");
        assert!(message.contains("runs under Clatch") && message.contains("not found") && !message.contains('\n'));
    }
}
