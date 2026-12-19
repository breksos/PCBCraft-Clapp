//! What the person does in the window, told to whoever hosts the app beside an agent
//! ([`PcbApp::listen_to_person`]), and the host's request to close it.
//!
//! Two reports: [`VIEW`], what the person is looking at and has selected, once it settles after
//! their own click or key; and [`EDITED`], the edits they made, once they pause. What an agent
//! does through the live connection or the in-app chat is never reported back.

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use pcbcraft_engine::selection::Selection;
use serde_json::{Value, json};

use crate::{
    PcbApp,
    editor_view::{DocumentTarget, Workspace},
};

/// The report of what the person looks at and has selected.
pub const VIEW: &str = "view";
/// The report of the person's own edits.
pub const EDITED: &str = "edited";

/// How long a view or selection must stay the same before it is reported.
const VIEW_SETTLES: Duration = Duration::from_millis(700);
/// How long the person must pause before their edits are reported together.
const EDITS_SETTLE: Duration = Duration::from_millis(1500);
/// How long after a click or key a change of view still counts as the person's.
const INPUT_LASTS: Duration = Duration::from_secs(2);
/// The most selected references, and edit names, one report lists.
const LISTED: usize = 30;

/// Takes a report: its name ([`VIEW`] or [`EDITED`]) and what it says.
pub type Report = Box<dyn Fn(&'static str, Value) + Send>;

/// The listener and what it has already been told.
pub(crate) struct Person {
    report: Report,
    quit: Arc<AtomicBool>,
    commits_seen: u64,
    edits: Vec<String>,
    edited_at: Instant,
    view: Value,
    view_pending: Option<(Value, Instant)>,
    input_at: Option<Instant>,
}

impl std::fmt::Debug for Person {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Person").field("edits", &self.edits).field("view", &self.view).finish_non_exhaustive()
    }
}

impl PcbApp {
    /// Report the person's selection and edits to `report`, and close the window as Quit does,
    /// asking about unsaved work, once `quit` is set (wake the window with a repaint).
    pub fn listen_to_person(&mut self, report: Report, quit: Arc<AtomicBool>) {
        let view = self.looking_at();
        self.person = Some(Person {
            report,
            quit,
            commits_seen: self.session.last_commit().0,
            edits: Vec::new(),
            edited_at: Instant::now(),
            view,
            view_pending: None,
            input_at: None,
        });
    }

    /// End the app when the launcher asked for it (or is gone). Unsaved work that the recovery
    /// entry holds is kept there, never over the person's own file, and the app exits without a
    /// question, because nobody is at the window to answer it. Anything recovery does not hold
    /// (a library editor's edits, a running file job, a recorder fault) keeps the normal Quit
    /// question.
    pub(crate) fn person_quit(&mut self, ctx: &egui::Context) {
        if !self.person.as_ref().is_some_and(|person| person.quit.swap(false, Ordering::AcqRel)) {
            return;
        }
        let covered = self.files.dirty(&self.session)
            && !self.files.busy()
            && !self.library_editors.unsaved()
            && !self.library_editors.busy()
            && self.recovery_holds_unsaved_work();
        if covered {
            self.close_keeps_recovery = true;
            self.close_allowed = true;
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        } else {
            self.request_project_close(ctx);
        }
    }

    /// Run what an agent asked for, so that neither its edits nor the views it changes are
    /// reported as the person's.
    pub(crate) fn as_agent(&mut self, act: impl FnOnce(&mut Self)) {
        self.person_note_edits();
        let view = self.person.is_some().then(|| self.looking_at());
        act(self);
        let commits = self.session.last_commit().0;
        let after = view.as_ref().map(|_| self.looking_at());
        if let Some(person) = &mut self.person {
            person.commits_seen = commits;
            // Only a change the request made is absorbed; an unreported one of the person's stays.
            if let Some(after) = after
                && view.as_ref() != Some(&after)
            {
                person.view = after;
                person.view_pending = None;
            }
        }
    }

    /// Remember an edit committed since the last look: everything an agent does is absorbed by
    /// [`Self::as_agent`], so it is the person's.
    fn person_note_edits(&mut self) {
        let Some(person) = &mut self.person else { return };
        let (commits, command) = self.session.last_commit();
        if commits == person.commits_seen {
            return;
        }
        person.commits_seen = commits;
        let name = pcbcraft_engine::command(&command).map_or(command.clone(), |found| found.title.to_owned());
        if person.edits.len() < LISTED && person.edits.last() != Some(&name) {
            person.edits.push(name);
        }
        person.edited_at = Instant::now();
    }

    /// At the end of a painted frame: note what the person did and send what has settled.
    pub(crate) fn person_frame(&mut self, ctx: &egui::Context) {
        if self.person.is_none() {
            return;
        }
        self.person_note_edits();
        let view = self.looking_at();
        let automated = self.automation.busy();
        let revision = self.session.revision();
        let Some(person) = &mut self.person else { return };
        let now = Instant::now();
        let input = ctx.input(|input| {
            input.events.iter().any(|event| {
                matches!(event, egui::Event::PointerButton { .. } | egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Touch { .. })
            })
        });
        if input && !automated {
            person.input_at = Some(now);
        }
        if view != person.view {
            if person.input_at.is_some_and(|at| now.duration_since(at) < INPUT_LASTS) && !automated {
                if person.view_pending.as_ref().is_none_or(|(pending, _)| *pending != view) {
                    person.view_pending = Some((view, now));
                }
            } else {
                // Nothing the person pressed changed it.
                person.view = view;
                person.view_pending = None;
            }
        } else {
            person.view_pending = None;
        }
        if let Some((pending, since)) = &person.view_pending {
            let waited = now.duration_since(*since);
            if waited >= VIEW_SETTLES {
                person.view = pending.clone();
                (person.report)(VIEW, person.view.clone());
                person.view_pending = None;
            } else {
                ctx.request_repaint_after(VIEW_SETTLES.saturating_sub(waited));
            }
        }
        if !person.edits.is_empty() {
            let waited = now.duration_since(person.edited_at);
            if waited >= EDITS_SETTLE {
                let edits = std::mem::take(&mut person.edits);
                (person.report)(EDITED, json!({"the_person_edited": edits, "revision": revision}));
            } else {
                ctx.request_repaint_after(EDITS_SETTLE.saturating_sub(waited));
            }
        }
    }

    /// What the person has in front of them: the kind of view, the sheet and the selected
    /// references.
    fn looking_at(&self) -> Value {
        let project = self.session.project();
        if self.home || project.is_none() {
            return json!({"view": "home"});
        }
        let view = &self.views.active;
        let kind = if view.is_simulation() {
            "simulation"
        } else if view.render.is_some() {
            "3d"
        } else if view.manufacturing.is_some() {
            "manufacturing"
        } else if view.library.is_some() || view.definition.is_some() {
            "library"
        } else if view.workspace == Workspace::Board {
            "board"
        } else {
            "schematic"
        };
        let mut selected = BTreeSet::new();
        let mut other = 0;
        match (kind, project) {
            ("board", Some(project)) => {
                let ids = view.board.probe_footprints();
                if let Some(board) = view.board.target.and_then(|target| project.board_view(target)) {
                    selected.extend(board.footprints_for_ids(&ids).map(|footprint| footprint.reference.into_owned()));
                }
                other = view.board.selection.len().saturating_sub(selected.len());
            }
            ("schematic", Some(project)) => {
                let Selection { symbols, wires, .. } = &view.schematic.selection;
                if let Some(DocumentTarget::Sheet(target)) = view.target()
                    && let Some(sheet) = project.for_sheet(target)
                {
                    selected.extend(
                        symbols
                            .iter()
                            .filter_map(|id| sheet.symbol(id))
                            .filter_map(|symbol| sheet.component(symbol))
                            .map(|part| part.reference().to_owned()),
                    );
                }
                other = wires.len();
            }
            _ => {}
        }
        let mut shown = json!({
            "view": kind,
            "project": project.map(|project| project.name.clone()),
            "selected": selected.into_iter().take(LISTED).collect::<Vec<_>>(),
        });
        if kind == "schematic" {
            shown["sheet"] = json!(view.sheet_path(&self.session));
        }
        if other > 0 {
            shown["other_selected_items"] = json!(other);
        }
        shown
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// What the agent changes is never reported; what the person changes is, once they pause.
    #[test]
    fn only_the_persons_own_edits_are_reported() {
        let mut app = PcbApp::default();
        app.run("project.new", &json!({"name": "Blinker", "create_board": false}));
        let (sent, reports) = mpsc::channel();
        let report: Report = Box::new(move |name, data| {
            let _ = sent.send((name, data));
        });
        app.listen_to_person(report, Arc::default());
        let ctx = egui::Context::default();
        // Stand in for the pause after the last edit.
        let pause = |app: &mut PcbApp| {
            if let Some(person) = &mut app.person {
                person.edited_at = Instant::now().checked_sub(EDITS_SETTLE).unwrap_or_else(Instant::now);
            }
        };

        app.as_agent(|app| {
            app.run("project.rename", &json!({"name": "By the agent"}));
        });
        app.person_frame(&ctx);
        pause(&mut app);
        app.person_frame(&ctx);
        assert_eq!(reports.try_iter().count(), 0);

        app.run("edit.undo", &json!({}));
        app.as_agent(|app| {
            app.run("edit.redo", &json!({}));
        });
        pause(&mut app);
        app.person_frame(&ctx);
        let told: Vec<_> = reports.try_iter().collect();
        let undo = pcbcraft_engine::command("edit.undo").map(|command| command.title);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].0, EDITED);
        assert_eq!(told[0].1["the_person_edited"], json!([undo]));
    }
}
