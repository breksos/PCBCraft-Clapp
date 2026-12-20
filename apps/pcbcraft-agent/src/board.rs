//! The task-shaped commands: reading the project and changing its parts and copper.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde_json::{Map, Value, json};

use crate::args::Args;
use crate::window::Window;
use crate::{absolute, pretty};

/// Nanometres in a millimetre.
const NM_PER_MM: f64 = 1_000_000.0;
/// The most findings of one check that are printed in full.
const FINDINGS_SHOWN: usize = 40;

/// The items of a JSON array, or none.
fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// A JSON string, or empty.
fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// A millimetre argument as the nanometres the editor takes.
fn nanometres(what: &str, value: &str) -> Result<i64, String> {
    let mm: f64 = value.parse().map_err(|_| format!("{what}: {value:?} is not a number of millimetres"))?;
    if !mm.is_finite() || mm.abs() > 10_000.0 {
        return Err(format!("{what}: {value} mm is out of range"));
    }
    // The range above keeps the rounded value well inside i64.
    #[allow(clippy::cast_possible_truncation)]
    Ok((mm * NM_PER_MM).round() as i64)
}

/// A nanometre coordinate as millimetres.
fn mm(value: &Value) -> f64 {
    value.as_f64().unwrap_or_default() / NM_PER_MM
}

/// The open project's inspection, with its parts indexed.
struct Project {
    all: Value,
    /// Component ID to component.
    parts: BTreeMap<String, Value>,
}

impl Project {
    /// Read the open project, which has to be there.
    fn read(window: &mut Window) -> Result<Self, String> {
        let all = window.project()?;
        if all["project"].is_null() {
            return Err("no project is open: `pcbcraft open` one first".into());
        }
        let parts = list(&all["project"]["components"]).map(|part| (text(&part["id"]).to_owned(), part.clone())).collect();
        Ok(Self { all, parts })
    }

    /// The revision an edit of what was just read must name.
    fn revision(&self) -> Value {
        self.all["revision"].clone()
    }

    /// The placed footprints.
    fn footprints(&self) -> impl Iterator<Item = &Value> {
        list(&self.all["project"]["board"]["footprints"])
    }

    /// Every placed symbol, with its sheet.
    fn symbols(&self) -> impl Iterator<Item = (&Value, &Value)> {
        list(&self.all["project"]["sheets"]).flat_map(|sheet| list(&sheet["schematic"]["symbols"]).map(move |symbol| (sheet, symbol)))
    }

    /// A component's reference, or its ID when it has none.
    fn reference<'a>(&'a self, component: &'a str) -> &'a str {
        self.parts.get(component).map_or(component, |part| text(&part["reference"]))
    }

    /// The component a reference names, whatever its case.
    fn component(&self, reference: &str) -> Result<&str, String> {
        self.parts
            .iter()
            .find(|(_, part)| text(&part["reference"]).eq_ignore_ascii_case(reference))
            .map(|(id, _)| id.as_str())
            .ok_or_else(|| format!("no part is called {reference}: see `pcbcraft parts`"))
    }

    /// The footprint of a component, when it is on the board.
    fn footprint(&self, component: &str) -> Option<&Value> {
        self.footprints().find(|footprint| footprint["component"] == component)
    }

    /// The footprint a reference names, on the board or board-only.
    fn placed(&self, reference: &str) -> Result<&Value, String> {
        let component = self.component(reference)?;
        self.footprint(component).ok_or_else(|| format!("{reference} has no footprint on the board yet: see `pcbcraft place`"))
    }

    /// The pad `REF.PAD` names: its footprint and number, and where it is.
    fn pad(&self, name: &str) -> Result<(Value, Value), String> {
        let (reference, number) = name.rsplit_once('.').ok_or_else(|| format!("{name:?} is not a pad such as R1.2"))?;
        let footprint = self.placed(reference)?;
        let pin = list(&footprint["pins"])
            .find(|pin| pin["pad"]["pad"] == number)
            .ok_or_else(|| format!("{reference} has no pad {number}: see `pcbcraft parts {reference}`"))?;
        Ok((json!({"footprint": pin["pad"]["footprint"], "pad": pin["pad"]["pad"]}), json!({"x_nm": pin["x_nm"], "y_nm": pin["y_nm"]})))
    }

    /// The nets, each with its name and the pins it joins as `REF.PIN`. The netlist names placed
    /// symbols, so each is looked up for the part it belongs to.
    fn nets(&self) -> Vec<(String, Vec<String>)> {
        let owners: BTreeMap<&str, &str> = self.symbols().map(|(_, symbol)| (text(&symbol["id"]), text(&symbol["component_id"]))).collect();
        list(&self.all["project"]["netlist"]["nets"])
            .enumerate()
            .map(|(index, net)| {
                let name = net["name"].as_str().map_or_else(|| format!("net {}", index + 1), str::to_owned);
                let pins = list(&net["terminals"])
                    .map(|pin| {
                        // The window names a pin's part directly; older replies named its symbol.
                        let numbered = pin["component"].as_u64().map(|number| format!("component-{number}"));
                        let part = match (text(&pin["part"]), &numbered) {
                            ("", Some(numbered)) => numbered.as_str(),
                            ("", None) => {
                                let symbol = text(&pin["symbol"]);
                                owners.get(symbol).copied().unwrap_or(symbol)
                            }
                            (part, _) => part,
                        };
                        format!("{}.{}", self.reference(part), text(&pin["terminal"]))
                    })
                    .collect();
                (name, pins)
            })
            .collect()
    }

    /// The board's layers.
    fn layers(&self) -> impl Iterator<Item = &Value> {
        list(&self.all["project"]["boards"][0]["layers"])
    }
}

/// The view the person has in front.
fn focused(editor: &Value) -> &Value {
    list(&editor["views"]).find(|view| view["focused"] == true).unwrap_or(&Value::Null)
}

/// What the person has selected, as references.
fn selected(project: &Project, view: &Value) -> Vec<String> {
    let symbols = list(&view["selection"]["symbols"]).filter_map(|id| {
        project
            .symbols()
            .filter(|(sheet, _)| view["sheet_id"].is_null() || sheet["id"] == view["sheet_id"])
            .find(|(_, symbol)| symbol["id"] == *id)
            .map(|(_, symbol)| text(&symbol["component_id"]))
    });
    let footprints = list(&view["board"]["selection"])
        .filter_map(|id| project.footprints().find(|footprint| footprint["id"] == *id).map(|footprint| text(&footprint["component"])));
    let mut references: Vec<String> = match view["workspace"].as_str() {
        Some("board") => footprints.map(|component| project.reference(component).to_owned()).collect(),
        _ => symbols.map(|component| project.reference(component).to_owned()).collect(),
    };
    references.sort();
    references.dedup();
    references
}

/// The project, whether it is saved and what the person looks at.
pub fn status(window: &mut Window) -> Result<String, String> {
    let editor = window.editor()?;
    let mut status = json!({"revision": editor["revision"], "unsaved_changes": editor["unsaved"]});
    if editor["dialog_open"] == true {
        status["a_dialog_is_open"] = json!(true);
    }
    if !editor["message"].is_null() {
        status["window_message"] = editor["message"].clone();
    }
    let Ok(project) = Project::read(window) else {
        status["project"] = Value::Null;
        return Ok(pretty(&status));
    };
    let view = focused(&editor);
    status["project"] = project.all["project"]["name"].clone();
    status["file"] = editor["file"]["location"].clone();
    status["on_the_home_page"] = editor["home"].clone();
    status["looking_at"] = json!({"view": view["workspace"], "sheet": view["sheet"], "selected": selected(&project, view)});
    let footprints = project.footprints().count();
    status["counts"] = json!({
        "sheets": list(&project.all["project"]["sheets"]).count(),
        "parts": project.parts.len(),
        "nets": project.nets().len(),
        "footprints_on_board": footprints,
        "tracks": list(&project.all["project"]["boards"][0]["tracks"]).count(),
        "vias": list(&project.all["project"]["boards"][0]["vias"]).count(),
    });
    Ok(pretty(&status))
}

/// Every part and where it is, or one part's pads.
pub fn parts(window: &mut Window, reference: Option<&str>) -> Result<String, String> {
    let project = Project::read(window)?;
    let wanted = reference.map(|reference| project.component(reference).map(str::to_owned)).transpose()?;
    let mut lines = String::new();
    let mut parts: Vec<(&String, &Value)> = project.parts.iter().filter(|(id, _)| wanted.as_ref().is_none_or(|wanted| wanted == *id)).collect();
    parts.sort_by_key(|(_, part)| natural(text(&part["reference"])));
    for (id, part) in parts {
        lines.push_str(&format!("{}  {}  {}", text(&part["reference"]), text(&part["display_value"]), text(&part["definition"])));
        for (sheet, symbol) in project.symbols().filter(|(_, symbol)| symbol["component_id"] == id.as_str()) {
            lines.push_str(&format!("  | schematic {} ({:.2}, {:.2})", text(&sheet["name"]), mm(&symbol["x_nm"]), mm(&symbol["y_nm"])));
        }
        match project.footprint(id) {
            Some(footprint) => lines.push_str(&format!(
                "  | board ({:.3}, {:.3}) {}° {}{}",
                mm(&footprint["x_nm"]),
                mm(&footprint["y_nm"]),
                footprint["rotation"],
                text(&footprint["side"]),
                if footprint["locked"] == true { " locked" } else { "" },
            )),
            None => lines.push_str("  | not on the board"),
        }
        lines.push('\n');
    }
    if let Some(component) = wanted {
        let nets = project.nets();
        let reference = project.reference(&component);
        if let Some(footprint) = project.footprint(&component) {
            for pin in list(&footprint["pins"]) {
                let pad = text(&pin["pad"]["pad"]);
                let terminal = pin["terminal"]["terminal"].as_str().unwrap_or(pad);
                let joined = format!("{reference}.{terminal}");
                let net = nets.iter().find(|(_, pins)| pins.contains(&joined)).map_or("-", |(name, _)| name.as_str());
                lines.push_str(&format!("  pad {reference}.{pad}  ({:.3}, {:.3})  net {net}\n", mm(&pin["x_nm"]), mm(&pin["y_nm"])));
            }
        } else {
            for (name, pins) in &nets {
                for pin in pins.iter().filter(|pin| pin.strip_prefix(reference).is_some_and(|rest| rest.starts_with('.'))) {
                    lines.push_str(&format!("  pin {pin}  net {name}\n"));
                }
            }
        }
    }
    if lines.is_empty() {
        return Ok("the project has no parts yet".into());
    }
    Ok(lines)
}

/// Order R2 before R10.
fn natural(reference: &str) -> (String, u64) {
    let letters = reference.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = reference.strip_prefix(letters).and_then(|digits| digits.parse().ok()).unwrap_or(0);
    (letters.to_owned(), number)
}

/// The nets and the pins each joins.
pub fn nets(window: &mut Window, wanted: Option<&str>) -> Result<String, String> {
    let project = Project::read(window)?;
    let lines: String = project
        .nets()
        .iter()
        .filter(|(name, _)| wanted.is_none_or(|wanted| name.eq_ignore_ascii_case(wanted)))
        .map(|(name, pins)| format!("{name}: {}\n", pins.join(" ")))
        .collect();
    match (lines.is_empty(), wanted) {
        (false, _) => Ok(lines),
        (true, Some(wanted)) => Err(format!("no net is called {wanted}: see `pcbcraft nets`")),
        (true, None) => Ok("the project has no nets yet".into()),
    }
}

/// The board's layers, front to back.
pub fn layers(window: &mut Window) -> Result<String, String> {
    let project = Project::read(window)?;
    let lines: String = project
        .layers()
        .map(|layer| format!("{}  {} {}\n", text(&layer["name"]), text(&layer["purpose"]), layer["side"].as_str().unwrap_or("")))
        .collect();
    if lines.is_empty() {
        return Err("this project has no board layers yet".into());
    }
    Ok(lines)
}

/// Switch the window to a view and select parts in it.
pub fn show(mut args: Args) -> Result<String, String> {
    let workspace = args.next("schematic or board")?;
    if !matches!(workspace.as_str(), "schematic" | "board") {
        return Err(format!("{workspace:?} is neither schematic nor board"));
    }
    let references: Vec<String> = std::iter::from_fn(|| args.next_if_any()).collect();
    args.finish()?;
    let mut window = Window::connect()?;
    let project = Project::read(&mut window)?;
    let editor = window.editor()?;
    if editor["home"] == true {
        window.run("app.set_home", json!({"shown": false}))?;
    }
    let view = focused(&editor)["id"].clone();
    window.run("view.set_workspace", json!({"view": view, "workspace": workspace}))?;
    let editor = window.editor()?;
    let view = focused(&editor)["id"].clone();
    if references.is_empty() {
        window.run("view.fit", json!({"view": view}))?;
        return Ok(format!("showing the {workspace}"));
    }
    let components = references.iter().map(|reference| project.component(reference)).collect::<Result<Vec<_>, _>>()?;
    if workspace == "board" {
        let footprints =
            references.iter().map(|reference| project.placed(reference).map(|footprint| footprint["id"].clone())).collect::<Result<Vec<_>, _>>()?;
        window.run("view.select_footprints", json!({"view": view, "footprints": footprints}))?;
    } else {
        let wanted: Vec<(&Value, &Value)> =
            project.symbols().filter(|(_, symbol)| components.iter().any(|id| symbol["component_id"] == *id)).collect();
        let sheet = wanted.first().map(|(sheet, _)| *sheet).ok_or("none of those parts has a symbol")?;
        if list(&project.all["project"]["sheets"]).count() > 1 {
            window.run("view.open_sheet", json!({"view": view, "sheet": sheet["id"]}))?;
        }
        let symbols: Vec<Value> = wanted.iter().filter(|(other, _)| other["id"] == sheet["id"]).map(|(_, symbol)| symbol["id"].clone()).collect();
        window.run("view.select", json!({"view": view, "items": {"symbols": symbols, "wires": []}}))?;
    }
    window.run_painted("view.zoom_to_selection", json!({"view": view}))?;
    Ok(format!("showing {} on the {workspace}", references.join(", ")))
}

/// A picture of the window.
pub fn look(mut args: Args) -> Result<String, String> {
    let out = args.option("out").map(|out| absolute(&out)).transpose()?;
    args.finish()?;
    let mut window = Window::connect()?;
    let editor = window.editor()?;
    let main = list(&editor["windows"]).find(|window| window["main"] == true).map_or_else(|| json!(0), |window| window["id"].clone());
    let mut result = window.run_painted("ui.screenshot", json!({"window": main, "max_side": 1600}))?;
    write_picture(&result["png_base64"].take(), out.as_deref())
}

/// Write a picture the window sent to `out`, or to a free name in the temporary folder, and give
/// its path. A file that is there is never written over.
pub fn write_picture(png: &Value, out: Option<&str>) -> Result<String, String> {
    let png = base64::engine::general_purpose::STANDARD.decode(text(png)).map_err(|error| format!("the picture can't be read: {error}"))?;
    let path = match out {
        Some(out) => PathBuf::from(out),
        None => {
            let dir = std::env::temp_dir().join("pcbcraft-pictures");
            std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_millis());
            dir.join(format!("window-{now}-{}.png", std::process::id()))
        }
    };
    write_new(&path, &png)?;
    Ok(path.display().to_string())
}

/// Write a file that must not exist yet.
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::File::create_new(path).and_then(|mut file| file.write_all(bytes)).map_err(|error| format!("{}: {error}", path.display()))
}

/// Run the electrical and design rules checks.
pub fn check(window: &mut Window, which: Option<&str>) -> Result<String, String> {
    let (erc, drc) = match which {
        None => (true, true),
        Some("erc") => (true, false),
        Some("drc") => (false, true),
        Some(other) => return Err(format!("{other:?} is neither erc nor drc")),
    };
    let project = Project::read(window)?;
    let mut out = Map::new();
    if erc {
        window.run("schematic.run_erc", json!({}))?;
        let report = window.run("schematic.erc_report", json!({}))?;
        out.insert("erc".into(), shortened(report));
    }
    if drc {
        if project.layers().next().is_none() {
            out.insert("drc".into(), json!("the project has no board yet"));
        } else {
            let mut report = window.run("pcb.check_design", json!({}))?;
            out.insert("drc".into(), shortened(report["design_check"].take()));
        }
    }
    Ok(pretty(&Value::Object(out)))
}

/// A report with each of its long lists cut to what can be read, saying how many there were.
fn shortened(mut report: Value) -> Value {
    match &mut report {
        Value::Array(items) if items.len() > FINDINGS_SHOWN => {
            let total = items.len();
            items.truncate(FINDINGS_SHOWN);
            items.push(json!(format!("... {total} in all")));
        }
        Value::Array(items) => {
            for item in items {
                *item = shortened(item.take());
            }
        }
        Value::Object(fields) => {
            for field in fields.values_mut() {
                *field = shortened(field.take());
            }
        }
        _ => {}
    }
    report
}

/// Place a new library symbol on the schematic.
pub fn add(mut args: Args) -> Result<String, String> {
    let query = args.next("a symbol to search the library for")?;
    let x = nanometres("x", &args.next("x in millimetres")?)?;
    let y = nanometres("y", &args.next("y in millimetres")?)?;
    let value = args.option("value");
    let sheet = args.option("sheet");
    args.finish()?;
    let mut window = Window::connect()?;
    let project = Project::read(&mut window)?;
    let found = window.run("library.search", json!({"kind": "symbol", "query": query}))?;
    let items: Vec<&Value> = list(found.get("results").or_else(|| found.get("items")).unwrap_or(&found)).collect();
    let named = |item: &&&Value| [&item["key"]["id"], &item["name"]].iter().any(|name| text(name).eq_ignore_ascii_case(&query));
    let exact: Vec<&&Value> = items.iter().filter(named).collect();
    let item: &Value = match (exact.as_slice(), items.as_slice()) {
        ([one, ..], _) => one,
        ([], [one]) => one,
        ([], []) => return Err(format!("the library has no symbol like {query:?}")),
        ([], several) => {
            let ids: Vec<&str> = several.iter().take(20).map(|item| text(&item["key"]["id"])).collect();
            return Err(format!("{query:?} fits several symbols; name one: {}", ids.join(", ")));
        }
    };
    let mut params = json!({
        "definition": item["key"]["id"], "library": item["key"]["library"],
        "definition_revision": item["key"]["revision"], "definition_digest": item["digest"],
        "x_nm": x, "y_nm": y, "expected_revision": project.revision(),
    });
    if let Some(value) = value {
        params["value"] = json!(value);
    }
    if let Some(sheet) = sheet {
        let found = list(&project.all["project"]["sheets"]).find(|other| text(&other["name"]).eq_ignore_ascii_case(&sheet));
        params["sheet"] = found.ok_or_else(|| format!("no sheet is called {sheet}"))?["id"].clone();
    } else if list(&project.all["project"]["sheets"]).count() > 1 {
        return Err("the project has several sheets: name one with --sheet".into());
    }
    window.run("schematic.place_symbol", params)?;
    let after = Project::read(&mut window)?;
    let added: Vec<&str> = after.parts.iter().filter(|(id, _)| !project.parts.contains_key(*id)).map(|(_, part)| text(&part["reference"])).collect();
    Ok(format!("placed {} on the schematic as {}; revision {}", text(&item["key"]["id"]), added.join(", "), after.revision()))
}

/// `--rotate`, in whole degrees.
fn rotation(args: &mut Args) -> Result<Option<u16>, String> {
    args.option("rotate").map(|r| r.parse::<u16>().ok().filter(|r| *r < 360).ok_or(format!("--rotate {r:?} is not 0 to 359"))).transpose()
}

/// Put an unplaced part's assigned footprint on the board, optionally turned and on a chosen side.
/// The app refuses a placement that would short different nets, and the refusal is shown as it is.
pub fn place(mut args: Args) -> Result<String, String> {
    let reference = args.next("a part such as R1")?;
    let x = nanometres("x", &args.next("x in millimetres")?)?;
    let y = nanometres("y", &args.next("y in millimetres")?)?;
    let rotation = rotation(&mut args)?;
    let side = args.option("side");
    args.finish()?;
    let mut window = Window::connect()?;
    let project = Project::read(&mut window)?;
    let component = project.component(&reference)?;
    if project.footprint(component).is_some() {
        return Err(format!("{reference} is on the board already: `pcbcraft move` it"));
    }
    let mut params = json!({"component": component, "x_nm": x, "y_nm": y, "expected_revision": project.revision()});
    if let Some(rotation) = rotation {
        params["rotation"] = json!(rotation);
    }
    if let Some(side) = side {
        params["side"] = json!(side);
    }
    window.run("pcb.place_assigned_footprint", params)?;
    Ok(format!("placed {reference} on the board; revision {}", window.revision()?))
}

/// Move, turn or flip a footprint, or move a symbol.
pub fn move_part(mut args: Args) -> Result<String, String> {
    let reference = args.next("a part such as R1")?;
    let x = nanometres("x", &args.next("x in millimetres")?)?;
    let y = nanometres("y", &args.next("y in millimetres")?)?;
    let rotation = rotation(&mut args)?;
    let side = args.option("side");
    let schematic = args.flag("schematic");
    args.finish()?;
    let mut window = Window::connect()?;
    let project = Project::read(&mut window)?;
    if schematic {
        if side.is_some() {
            return Err("--side is for the board".into());
        }
        let component = project.component(&reference)?;
        let symbols: Vec<(&Value, &Value)> = project.symbols().filter(|(_, symbol)| symbol["component_id"] == component).collect();
        let [(sheet, symbol)] = symbols.as_slice() else {
            return Err(format!("{reference} has {} symbols: use `pcbcraft do schematic.move_symbol`", symbols.len()));
        };
        let mut params = json!({"symbol": symbol["id"], "sheet": sheet["id"], "x_nm": x, "y_nm": y, "expected_revision": project.revision()});
        if let Some(rotation) = rotation {
            params["rotation"] = json!(rotation);
        }
        window.run("schematic.move_symbol", params)?;
        return Ok(format!("moved {reference} on the schematic; revision {}", window.revision()?));
    }
    let footprint = project.placed(&reference)?;
    let mut params = json!({
        "footprint": footprint["id"], "x_nm": x, "y_nm": y,
        "rotation": rotation.map_or_else(|| footprint["rotation"].clone(), |rotation| json!(rotation)),
        "expected_revision": project.revision(),
    });
    if let Some(side) = side {
        params["side"] = json!(side);
    }
    window.run("pcb.set_footprint_transform", params)?;
    Ok(format!("moved {reference} on the board; revision {}", window.revision()?))
}

/// The two pads a command joins or parts, `REF.PAD REF.PAD`.
fn two_pads(args: &mut Args) -> Result<(String, String), String> {
    Ok((args.next("a pad such as R1.2")?, args.next("a second pad such as D1.1")?))
}

/// Lay a track between two pads.
pub fn route(mut args: Args) -> Result<String, String> {
    let (from, to) = two_pads(&mut args)?;
    let layer = args.option("layer");
    let width = args.option("width").map(|width| nanometres("--width", &width)).transpose()?;
    args.finish()?;
    let mut window = Window::connect()?;
    let project = Project::read(&mut window)?;
    let (_, start) = project.pad(&from)?;
    let (_, end) = project.pad(&to)?;
    let copper: Vec<&Value> = project.layers().filter(|layer| layer["purpose"] == "copper").collect();
    let layer = match &layer {
        Some(name) => copper.iter().find(|layer| text(&layer["name"]).eq_ignore_ascii_case(name)),
        None => copper.iter().find(|layer| layer["side"] == "front").or_else(|| copper.first()),
    }
    .ok_or("the board has no such copper layer: see `pcbcraft layers`")?;
    let mut params = json!({"from": start, "to": end, "layer": layer["id"], "expected_revision": project.revision()});
    if let Some(width) = width {
        params["width_nm"] = json!(width);
    }
    let planned = window.run("pcb.plan_route", params)?;
    let plan = &planned["route_plan"];
    let points = plan["points"].clone();
    let reaches = list(&points).last().is_some_and(|last| *last == end);
    if !reaches || !plan["blocker"].is_null() {
        return Err(format!(
            "no clear route from {from} to {to} on {}: {} {}. Move a part, try another layer, or use `pcbcraft do pcb.add_tracks`",
            text(&layer["name"]),
            plan["outcome"],
            plan["blocker"]
        ));
    }
    let mut params = json!({"points": points, "layer": layer["id"], "width_nm": plan["width_nm"], "expected_revision": project.revision()});
    for key in ["replacements", "via_moves"] {
        if list(&plan[key]).next().is_some() {
            params[key] = plan[key].clone();
        }
    }
    window.run("pcb.add_tracks", params)?;
    Ok(format!("routed {from} to {to} on {}, {:.3} mm wide; revision {}", text(&layer["name"]), mm(&plan["width_nm"]), window.revision()?))
}

/// Remove the copper between two pads.
pub fn unroute(mut args: Args) -> Result<String, String> {
    let (from, to) = two_pads(&mut args)?;
    args.finish()?;
    let mut window = Window::connect()?;
    let project = Project::read(&mut window)?;
    let (start, _) = project.pad(&from)?;
    let (end, _) = project.pad(&to)?;
    let board = project.all["project"]["boards"][0]["id"].clone();
    window.run("pcb.unroute_connection", json!({"board": board, "from": start, "to": end, "expected_revision": project.revision()}))?;
    Ok(format!("removed the copper between {from} and {to}; revision {}", window.revision()?))
}

/// Every `{name, contents}` file in a reply.
fn files<'a>(value: &'a Value, found: &mut Vec<&'a Value>) {
    match value {
        Value::Object(fields) => match (value["name"].as_str(), value["contents"].as_str()) {
            (Some(_), Some(_)) => found.push(value),
            _ => fields.values().for_each(|field| files(field, found)),
        },
        Value::Array(items) => items.iter().for_each(|item| files(item, found)),
        _ => {}
    }
}

/// Write one kind of manufacturing output into a folder.
pub fn export(mut args: Args) -> Result<String, String> {
    let kind = args.next("fab, bom, assembly or netlist")?;
    let command = match kind.as_str() {
        "fab" => "pcb.export_fabrication",
        "bom" => "project.export_bom",
        "assembly" => "pcb.export_assembly",
        "netlist" => "project.export_netlist",
        _ => return Err(format!("{kind:?} is not fab, bom, assembly or netlist")),
    };
    let folder = PathBuf::from(absolute(&args.next("a folder")?)?);
    args.finish()?;
    let mut window = Window::connect()?;
    let params = if kind == "bom" { json!({"format": "csv"}) } else { json!({}) };
    let reply = window.run(command, params)?;
    let mut found = Vec::new();
    files(&reply, &mut found);
    if found.is_empty() {
        return Err(format!("the window returned no files: {}", pretty(&shortened(reply.clone()))));
    }
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let mut written = String::new();
    for file in found {
        let (name, contents) = (text(&file["name"]), text(&file["contents"]));
        // A name is a file in the folder, never a path out of it.
        let name = Path::new(name).file_name().ok_or_else(|| format!("{name:?} is not a file name"))?;
        let path = folder.join(name);
        // Spreadsheets arrive as base64; everything else is the text itself.
        let bytes = if file["encoding"] == "base64" {
            base64::engine::general_purpose::STANDARD.decode(contents).map_err(|error| format!("{}: {error}", path.display()))?
        } else {
            contents.as_bytes().to_vec()
        };
        write_new(&path, &bytes)?;
        written.push_str(&format!("{}\n", path.display()));
    }
    Ok(written)
}

/// Say why an open or save failed, when the window says so.
pub fn file_outcome(done: &Value) -> Result<(), String> {
    let (before, after) = (&done["before"]["file"]["last"], &done["editor"]["file"]["last"]);
    if after["id"] != before["id"] && after["status"].as_str().is_some_and(|status| status != "succeeded") {
        return Err(format!("the file operation ended {}: {}", text(&after["status"]), after["error"]));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project as `project.inspect` answers, with one part on the board.
    fn project() -> Project {
        let all = json!({"revision": 3, "project": {
            "components": [{"id": "component-1", "reference": "R1"}],
            "sheets": [{"schematic": {"symbols": [{"id": "symbol-7", "component_id": "component-1"}]}}],
            "netlist": {"nets": [{"name": "VCC", "terminals": [{"component": 1, "terminal": "2"}]}, {"name": "OLD", "terminals": [{"symbol": "symbol-7", "terminal": "1"}]}]},
            "board": {"footprints": [{"id": "footprint-4", "component": "component-1", "pins": [
                {"pad": {"footprint": "footprint-4", "pad": "2"}, "x_nm": 1_000_000, "y_nm": 2_000_000}]}]},
        }});
        let parts = list(&all["project"]["components"]).map(|part| (text(&part["id"]).to_owned(), part.clone())).collect();
        Project { all, parts }
    }

    #[test]
    fn parts_pads_and_nets_are_named_by_reference() {
        let project = project();
        assert_eq!(project.component("r1"), Ok("component-1"));
        assert!(project.component("R2").is_err());
        let (address, at) = project.pad("R1.2").unwrap_or_default();
        assert_eq!(address, json!({"footprint": "footprint-4", "pad": "2"}));
        assert_eq!(at, json!({"x_nm": 1_000_000, "y_nm": 2_000_000}));
        assert!(project.pad("R1.9").is_err());
        assert!(project.pad("R1").is_err());
        assert_eq!(project.nets(), vec![("VCC".to_owned(), vec!["R1.2".to_owned()]), ("OLD".to_owned(), vec!["R1.1".to_owned()])]);
    }

    #[test]
    fn millimetres_become_nanometres() {
        assert_eq!(nanometres("x", "-2.54"), Ok(-2_540_000));
        assert!(nanometres("x", "1e9").is_err());
        assert!(nanometres("x", "nan").is_err());
        assert!(nanometres("x", "one").is_err());
        assert!(natural("R2") < natural("R10"));
    }

    #[test]
    fn only_named_files_are_taken_from_a_reply() {
        let reply = json!({"files": [{"name": "a.gbr", "contents": "x"}], "findings": [{"name": "note"}]});
        let mut found = Vec::new();
        files(&reply, &mut found);
        assert_eq!(found, vec![&reply["files"][0]]);
    }
}
