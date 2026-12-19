//! `pcbcraft` in an agent's shell: the electronics project the person has open in the PCBCraft
//! window, for the agent beside them.
//!
//! Every command acts on the open window through its live connection, so there is no project
//! without one. Edits show on the person's canvas at once and go into the undo history they
//! share. The commands are the ones `clatch.json` declares, so a launcher can allow each on its
//! own.

mod args;
mod board;
mod window;

use std::io::Write as _;
use std::path::Path;

use args::Args;
use serde_json::{Map, Value, json};
use window::Window;

/// The whole manual: the only thing the agent reads before using a command.
const HELP: &str = "\
pcbcraft: work on the electronics project open in the PCBCraft window, beside the person

Edits appear in the window at once and share its Undo history. Nothing reaches disk until `save`.
Positions and widths are millimetres, x right and y down. Parts are named by reference (R1),
pads by reference.pad (R1.2).

usage: pcbcraft <command> [arguments]

  status                          the project, whether it is saved, what the person looks at and
                                  has selected, and how many parts, nets and footprints there are
  open <project>                  open a project folder or .pc file, or an example: sensor-node,
                                  dual-led. Refused while there are unsaved changes
  open --new [name] [--board]     start an empty project, with a board when asked
  parts [REF]                     the parts, where each symbol and footprint is; with a REF, its
                                  pads and the nets on them
  nets [NAME]                     the nets and the pads each one joins
  layers                          the board's layers
  show <schematic|board> [REF]... switch the window to a view and select and zoom to parts
  look [--out file.png]           a picture of the window; prints the PNG's path
  check [erc|drc]                 run the electrical and design rules checks (both by default)
  add <symbol> <x> <y> [--value TEXT] [--sheet NAME]
                                  place a new symbol from the library on the schematic
  place <REF> <x> <y> [--rotate DEG] [--side front|back]
                                  put an unplaced part's assigned footprint on the board
  move <REF> <x> <y> [--rotate DEG] [--side front|back]
                                  move, turn or flip a footprint on the board
  move <REF> <x> <y> --schematic [--rotate DEG]
                                  move a symbol on the schematic
  route <REF.PAD> <REF.PAD> [--layer F.Cu] [--width MM]
                                  lay a track between two pads of one net
  unroute <REF.PAD> <REF.PAD>     remove the copper between two pads
  export <fab|bom|assembly|netlist> <folder>
                                  write manufacturing files into a folder
  save [path]                     save the project, or save it to a new folder or .pc file
  undo                            take back the last change, yours or the person's
  redo                            make the undone change again
  tools [word]                    every other command of the editor, or the ones about a word
  do <command> [key=value]...     run one of them; `do <command> --help` describes it. Here
                                  lengths are in nanometres, keys ending in _nm
";

fn main() {
    let code = match run(std::env::args().skip(1)) {
        Ok(text) => {
            // A reader that stopped early (`| head`) is no failure.
            let _ = writeln!(std::io::stdout().lock(), "{}", text.trim_end());
            0
        }
        Err(why) => {
            let _ = writeln!(std::io::stderr().lock(), "pcbcraft: {why}");
            1
        }
    };
    std::process::exit(code);
}

/// Run one command line and give what to print.
fn run(mut argv: impl Iterator<Item = String>) -> Result<String, String> {
    let command = argv.next().unwrap_or_default();
    if matches!(command.as_str(), "" | "-h" | "--help" | "help") {
        return Ok(HELP.into());
    }
    let mut args = Args::parse(argv)?;
    if args.help && command != "do" {
        return Ok(HELP.into());
    }
    match command.as_str() {
        "status" => {
            args.finish()?;
            board::status(&mut Window::connect()?)
        }
        "open" => open(args),
        "parts" => {
            let reference = args.next_if_any();
            args.finish()?;
            board::parts(&mut Window::connect()?, reference.as_deref())
        }
        "nets" => {
            let name = args.next_if_any();
            args.finish()?;
            board::nets(&mut Window::connect()?, name.as_deref())
        }
        "layers" => {
            args.finish()?;
            board::layers(&mut Window::connect()?)
        }
        "show" => board::show(args),
        "look" => board::look(args),
        "check" => {
            let which = args.next_if_any();
            args.finish()?;
            board::check(&mut Window::connect()?, which.as_deref())
        }
        "add" => board::add(args),
        "place" => board::place(args),
        "move" => board::move_part(args),
        "route" => board::route(args),
        "unroute" => board::unroute(args),
        "export" => board::export(args),
        "save" => save(args),
        "undo" | "redo" => {
            args.finish()?;
            let mut window = Window::connect()?;
            window.run(if command == "undo" { "edit.undo" } else { "edit.redo" }, json!({}))?;
            let done = if command == "undo" { "undone" } else { "redone" };
            Ok(format!("{done}; revision {}", window.revision()?))
        }
        "tools" => {
            let word = args.next_if_any().map(|word| word.to_lowercase());
            args.finish()?;
            tools(&mut Window::connect()?, word.as_deref())
        }
        "do" => run_command(args),
        _ => Err(format!("unknown command {command:?}: see `pcbcraft --help`")),
    }
}

/// Open a project or an example in the window, or start a new one.
fn open(mut args: Args) -> Result<String, String> {
    if args.flag("new") {
        let mut params = Map::new();
        if let Some(name) = args.next_if_any() {
            params.insert("name".into(), json!(name));
        }
        if args.flag("board") {
            params.insert("create_board".into(), json!(true));
        }
        args.finish()?;
        let mut window = Window::connect()?;
        window.run("project.new", Value::Object(params))?;
        // Home stays in front of a project started while it shows.
        window.run("app.set_home", json!({"shown": false}))?;
        return board::status(&mut window);
    }
    let what = args.next("a project folder, .pc file or example name")?;
    args.finish()?;
    let mut window = Window::connect()?;
    let example = matches!(what.as_str(), "sensor-node" | "dual-led") && !Path::new(&what).exists();
    let done = if example {
        window.file_job("file.open_example", json!({"example": what}))?
    } else {
        window.file_job("file.open", json!({"path": absolute(&what)?}))?
    };
    board::file_outcome(&done)?;
    board::status(&mut window)
}

/// Save to the project's own place, or to a new folder or archive.
fn save(mut args: Args) -> Result<String, String> {
    let archive = args.flag("archive");
    let path = args.next_if_any().map(|path| absolute(&path)).transpose()?;
    args.finish()?;
    let mut window = Window::connect()?;
    let done = match path {
        None => window.file_job("file.save", json!({}))?,
        Some(path) => {
            let format = if archive || path.to_lowercase().ends_with(".pc") { "archive" } else { "folder" };
            window.file_job("file.save_as", json!({"path": path, "format": format}))?
        }
    };
    board::file_outcome(&done)?;
    let editor = &done["editor"];
    Ok(pretty(&json!({"saved": editor["file"]["location"], "unsaved_changes": editor["unsaved"], "message": editor["message"]})))
}

/// The window's commands whose id or description has `word` in it.
fn tools(window: &mut Window, word: Option<&str>) -> Result<String, String> {
    let mut text = String::new();
    for command in window.commands()? {
        let field = |key: &str| command[key].as_str().unwrap_or_default();
        let (id, title) = (field("id"), field("title"));
        if word.is_some_and(|word| !id.contains(word) && !format!("{title} {}", field("summary")).to_lowercase().contains(word)) {
            continue;
        }
        text.push_str(&format!("{id}  {title}\n"));
    }
    if text.is_empty() {
        return Err("no command is about that: `pcbcraft tools` lists them all".into());
    }
    text.push_str("\n`pcbcraft do <command> --help` says what a command does and takes.");
    Ok(text)
}

/// Run any command of the window, with `key=value` or JSON arguments.
fn run_command(mut args: Args) -> Result<String, String> {
    let name = args.next("a command: see `pcbcraft tools`")?;
    let mut window = Window::connect()?;
    let found = window.commands()?.into_iter().find(|command| command["id"] == name.as_str());
    let command = found.ok_or_else(|| format!("no command is called {name}: see `pcbcraft tools`"))?;
    let schema = &command["params"];
    if args.help {
        return Ok(format!(
            "{name}: {}\n\n{}\n\narguments: {}",
            command["title"].as_str().unwrap_or_default(),
            command["summary"].as_str().unwrap_or_default(),
            pretty(schema)
        ));
    }
    let mut values = Map::new();
    while let Some(given) = args.next_if_any() {
        match given.split_once('=') {
            Some((key, value)) if !given.starts_with('{') => {
                let property = schema["properties"].get(key).ok_or_else(|| format!("{name} takes no {key}: see `pcbcraft do {name} --help`"))?;
                values.insert(key.into(), args::typed(property, value));
            }
            _ => match serde_json::from_str(&given) {
                Ok(Value::Object(object)) => values.extend(object),
                _ => return Err(format!("{given:?} is neither key=value nor a JSON object")),
            },
        }
    }
    // Words that are also options here, such as `side`, are given as key=value.
    args.finish()?;
    absolute_paths(&mut values)?;
    if schema["properties"].get("expected_revision").is_some() && !values.contains_key("expected_revision") {
        values.insert("expected_revision".into(), window.revision()?);
    }
    let mut result = window.run(&name, Value::Object(values))?;
    if let Some(png) = result.get_mut("png_base64").map(Value::take) {
        result["png"] = json!(board::write_picture(&png, None)?);
    }
    Ok(pretty(&result))
}

/// The window has a working folder of its own, so a path it gets has to be whole.
fn absolute(path: &str) -> Result<String, String> {
    std::path::absolute(Path::new(path)).map(|path| path.to_string_lossy().into_owned()).map_err(|error| format!("{path:?}: {error}"))
}

/// Make the files and folders among a command's arguments whole.
fn absolute_paths(values: &mut Map<String, Value>) -> Result<(), String> {
    for (key, value) in values {
        if matches!(key.as_str(), "path" | "folder" | "destination")
            && let Value::String(path) = value
        {
            *path = absolute(path)?;
        }
    }
    Ok(())
}

/// JSON as text for reading.
fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The verbs the manual lists are exactly the ones `clatch.json` declares.
    #[test]
    fn help_lists_the_declared_commands() {
        let manifest: Value = serde_json::from_str(include_str!("../../../clapp/clatch.json")).unwrap_or_default();
        let declared: std::collections::BTreeSet<&str> =
            manifest["connector"]["commands"].as_array().into_iter().flatten().filter_map(|command| command["name"].as_str()).collect();
        let listed: std::collections::BTreeSet<&str> = HELP
            .lines()
            .skip_while(|line| !line.starts_with("usage:"))
            .filter_map(|line| line.strip_prefix("  ").filter(|rest| !rest.starts_with(' ')))
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        assert_eq!(listed, declared);
    }

    /// Every declared verb has an arm in the command runner, so a granted verb is never "unknown command".
    /// (Running the verbs would act on any PCBCraft window open on the machine, so the test reads the dispatch.)
    #[test]
    fn every_declared_verb_is_dispatched() {
        let manifest: Value = serde_json::from_str(include_str!("../../../clapp/clatch.json")).unwrap_or_default();
        let source = include_str!("main.rs");
        let dispatch = &source[source.find("match command.as_str()").unwrap_or_default()..];
        for command in manifest["connector"]["commands"].as_array().into_iter().flatten().filter_map(|command| command["name"].as_str()) {
            let arm = [format!("\"{command}\" =>"), format!("\"{command}\" |"), format!("| \"{command}\"")];
            assert!(arm.iter().any(|arm| dispatch.contains(arm.as_str())), "`{command}` is declared in clatch.json but not dispatched");
        }
    }

    #[test]
    fn relative_paths_are_made_whole_and_other_arguments_kept() {
        let mut values = json!({"path": "a.pc", "name": "a.pc"}).as_object().cloned().unwrap_or_default();
        assert_eq!(absolute_paths(&mut values), Ok(()));
        assert!(Path::new(values["path"].as_str().unwrap_or_default()).is_absolute());
        assert_eq!(values["name"], "a.pc");
    }
}
