//! The open PCBCraft window, found by the connection file it keeps in its data folder.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use pcbcraft_mcp::{Backend, Failure, live::Remote};
use serde_json::{Value, json};

/// The app's name in `clatch.json`, which names its data folder.
const APP_ID: &str = "com.breksos.pcbcraft";
/// The window's connection file in that folder.
const CONNECTION_FILE: &str = "connection.json";
const NOT_RUNNING: &str = "PCBCraft is not running: start it with `clatch run com.breksos.pcbcraft`, or ask the person to open it in Clatch";
/// How long a reply may take: the window's design checks and copper edits run in the background.
const WAIT_SECONDS: u64 = 630;
/// How long a save or open may take before the command gives up on watching it.
const FILE_WAIT: Duration = Duration::from_secs(60);
/// How long a request that needs a drawn frame waits for the window to draw one.
const PAINT_WAIT: Duration = Duration::from_secs(5);

/// The live connection to the open window.
pub struct Window(Remote);

impl Window {
    /// Read the running window's connection file and check that it answers.
    pub fn connect() -> Result<Self, String> {
        let dir = data_dir().ok_or("no home folder to look for PCBCraft's data in")?;
        let file = dir.join(CONNECTION_FILE);
        if !file.is_file() {
            return Err(NOT_RUNNING.into());
        }
        let mut window = Self(Remote::from_connection_file(&file)?.with_wait(WAIT_SECONDS));
        // A file a crashed window left: nothing listens there now.
        match window.0.call("editor.inspect", json!({})) {
            Err(failure) if failure.code() == "connection_failed" => Err(NOT_RUNNING.into()),
            _ => Ok(window),
        }
    }

    /// The window's views, selection and file state.
    pub fn editor(&mut self) -> Result<Value, String> {
        self.0.call("editor.inspect", json!({})).map_err(|failure| explain(&failure))
    }

    /// The open project, or null without one.
    pub fn project(&mut self) -> Result<Value, String> {
        self.0.call("project.inspect", json!({})).map_err(|failure| explain(&failure))
    }

    /// The revision an edit must name, so it never applies over a change it has not seen.
    pub fn revision(&mut self) -> Result<Value, String> {
        Ok(self.editor()?["revision"].take())
    }

    /// Run a command on the window and give its own result.
    pub fn run(&mut self, command: &str, params: Value) -> Result<Value, String> {
        let request = json!({"command": command, "params": params, "inspect": false});
        self.0.execute(request).map(|(result, _)| result).map_err(|failure| explain(&failure))
    }

    /// Run a command that needs the window to have drawn a frame: a view only knows its canvas
    /// after its first paint, so it is retried for a few seconds. A window that never draws is
    /// minimized, hidden or too small, and the refusal then says to bring it forward.
    pub fn run_painted(&mut self, command: &str, params: Value) -> Result<Value, String> {
        let started = Instant::now();
        loop {
            match self.run(command, params.clone()) {
                Err(error) if needs_paint(&error) => {
                    if started.elapsed() > PAINT_WAIT {
                        return Err(format!("{error}: the window may be minimized, hidden or too small to draw; show it and retry"));
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
                other => return other,
            }
        }
    }

    /// Every command the window offers, described.
    pub fn commands(&mut self) -> Result<Vec<Value>, String> {
        let (commands, _) = self.0.command_catalog().map_err(|failure| explain(&failure))?;
        Ok(commands.as_array().cloned().unwrap_or_default())
    }

    /// Run a command that opens or saves in the background, and wait for how it ended.
    pub fn file_job(&mut self, command: &str, params: Value) -> Result<Value, String> {
        let before = self.editor()?;
        self.run(command, params)?;
        let started = Instant::now();
        loop {
            let editor = self.editor()?;
            if editor["file_operation"] != true {
                return Ok(json!({"editor": editor, "before": before}));
            }
            if started.elapsed() > FILE_WAIT {
                return Err("the window is still working on the file: check `pcbcraft status`".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Whether a refusal only means the window has not drawn yet (a window the person hid says so in
/// its own words and is not retried).
fn needs_paint(error: &str) -> bool {
    !error.contains("window_not_visible") && (error.contains("geometry is not ready") || error.contains("Select something in this view first"))
}

/// A refusal in the window's words, with its code and what holds the editor.
fn explain(failure: &Failure) -> String {
    let mut text = format!("{} ({})", failure.message(), failure.code());
    if failure.details().as_object().is_some_and(|details| !details.is_empty()) {
        text.push_str(&format!(" {}", failure.details()));
    }
    text
}

/// The folder the launcher gives the app. An agent's shell has no variable for it, and looks
/// where the launcher keeps it.
fn data_dir() -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    set("CLATCH_DATA_DIR").or_else(|| {
        let home = if cfg!(windows) { set("USERPROFILE") } else { set("HOME") };
        home.map(|home| home.join(".clatch").join("appdata").join(APP_ID))
    })
}

#[cfg(test)]
mod tests {
    use super::needs_paint;

    #[test]
    fn only_an_undrawn_window_is_waited_for() {
        assert!(needs_paint("UI geometry is not ready; wait for a paint and retry (unavailable)"));
        assert!(needs_paint("Select something in this view first (unavailable)"));
        assert!(!needs_paint("No editor window is visible (unavailable) {\"blocker\":\"window_not_visible\"}"));
        assert!(!needs_paint("a stale revision (conflict)"));
    }
}
