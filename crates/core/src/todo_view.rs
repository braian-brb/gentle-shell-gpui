//! How an agent tab shows the agent's task list (the `todo` tool), the
//! person's choice in Configuration › Appearance, saved in the app's
//! `settings.json`: where the list lives ([`TodoStyle`], [`STYLE_KEY`]),
//! which corner the corner widget sits in ([`Corner`], [`CORNER_KEY`]), and
//! two extras: progress on the agent's tab ([`TAB_PROGRESS_KEY`]) and a
//! notice when a task finishes or blocks ([`TOASTS_KEY`]).

use serde_json::Value;

use crate::tools::TodoTask;

pub const STYLE_KEY: &str = "todoStyle";
pub const CORNER_KEY: &str = "todoCorner";
pub const TAB_PROGRESS_KEY: &str = "todoTabProgress";
pub const TOASTS_KEY: &str = "todoToasts";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TodoStyle {
    /// A pill floating over the top of the conversation that unfolds down.
    #[default]
    Island,
    /// A chip beside the model and effort that opens the list above it.
    Chip,
    /// A progress line along the conversation's top edge with the current
    /// task under it; the list unfolds below.
    Line,
    /// A column beside the conversation, always open, with the helpers and
    /// background jobs under the list.
    Panel,
    /// A card at the end of the conversation, above the composer.
    Card,
    /// A small widget in a corner of the conversation, moved by dragging.
    Corner,
    /// A ring over the composer; the list rises from behind it.
    Drawer,
}

impl TodoStyle {
    pub const ALL: [TodoStyle; 7] = [
        TodoStyle::Island,
        TodoStyle::Chip,
        TodoStyle::Line,
        TodoStyle::Panel,
        TodoStyle::Card,
        TodoStyle::Corner,
        TodoStyle::Drawer,
    ];

    /// What the settings file calls it.
    pub fn id(self) -> &'static str {
        match self {
            TodoStyle::Island => "island",
            TodoStyle::Chip => "chip",
            TodoStyle::Line => "line",
            TodoStyle::Panel => "panel",
            TodoStyle::Card => "card",
            TodoStyle::Corner => "corner",
            TodoStyle::Drawer => "drawer",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TodoStyle::Island => "Island",
            TodoStyle::Chip => "Chip",
            TodoStyle::Line => "Line",
            TodoStyle::Panel => "Panel",
            TodoStyle::Card => "Card",
            TodoStyle::Corner => "Corner",
            TodoStyle::Drawer => "Drawer",
        }
    }

    /// One line for Configuration, under the choice.
    pub fn summary(self) -> &'static str {
        match self {
            TodoStyle::Island => {
                "A pill over the top of the conversation that unfolds into the list."
            }
            TodoStyle::Chip => "A chip beside the model and effort; the list opens above it.",
            TodoStyle::Line => {
                "A progress line along the top with the current task; unfolds below."
            }
            TodoStyle::Panel => {
                "A column beside the conversation with tasks, agents and jobs (an island when narrow)."
            }
            TodoStyle::Card => "A card at the end of the conversation, above the composer.",
            TodoStyle::Corner => "A small widget in a corner; drag it to another one.",
            TodoStyle::Drawer => "A ring over the composer; the list rises from behind it.",
        }
    }

    /// The saved value; anything unreadable (or from a newer build) is the
    /// default.
    pub fn from_json(value: Option<&Value>) -> TodoStyle {
        let text = value.and_then(Value::as_str).unwrap_or_default();
        Self::ALL
            .into_iter()
            .find(|style| style.id() == text)
            .unwrap_or_default()
    }

    pub fn to_json(self) -> Value {
        Value::String(self.id().into())
    }
}

/// Where the corner widget sits in the conversation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [
        Corner::TopLeft,
        Corner::TopRight,
        Corner::BottomLeft,
        Corner::BottomRight,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Corner::TopLeft => "top-left",
            Corner::TopRight => "top-right",
            Corner::BottomLeft => "bottom-left",
            Corner::BottomRight => "bottom-right",
        }
    }

    pub fn top(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::TopRight)
    }

    pub fn left(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::BottomLeft)
    }

    /// The corner of a `width` × `height` area nearest to (`x`, `y`), both
    /// measured from its top-left.
    pub fn nearest(x: f32, y: f32, width: f32, height: f32) -> Corner {
        match (y < height / 2., x < width / 2.) {
            (true, true) => Corner::TopLeft,
            (true, false) => Corner::TopRight,
            (false, true) => Corner::BottomLeft,
            (false, false) => Corner::BottomRight,
        }
    }

    pub fn from_json(value: Option<&Value>) -> Corner {
        let text = value.and_then(Value::as_str).unwrap_or_default();
        Self::ALL
            .into_iter()
            .find(|corner| corner.id() == text)
            .unwrap_or_default()
    }

    pub fn to_json(self) -> Value {
        Value::String(self.id().into())
    }
}

/// A saved switch: only a JSON `true` turns it on.
pub fn flag_from_json(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool).unwrap_or(false)
}

/// How far along a list is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub blocked: usize,
}

impl Progress {
    /// Dropped tasks count as settled: they will not be done, on purpose.
    pub fn of(tasks: &[TodoTask]) -> Progress {
        Progress {
            done: tasks
                .iter()
                .filter(|t| t.status == "done" || t.status == "dropped")
                .count(),
            total: tasks.len(),
            blocked: tasks.iter().filter(|t| t.status == "blocked").count(),
        }
    }

    /// 0 to 1; an empty list is 0.
    pub fn fraction(self) -> f32 {
        if self.total == 0 {
            0.
        } else {
            self.done as f32 / self.total as f32
        }
    }

    pub fn finished(self) -> bool {
        self.total > 0 && self.done == self.total
    }

    /// "2/5".
    pub fn label(self) -> String {
        format!("{}/{}", self.done, self.total)
    }
}

/// The task a compact view names: the one in progress, else the first
/// blocked one, else the next pending one.
pub fn current(tasks: &[TodoTask]) -> Option<&TodoTask> {
    let first = |status: &str| tasks.iter().find(|t| t.status == status);
    first("in_progress")
        .or_else(|| first("blocked"))
        .or_else(|| first("pending"))
}

/// What a short view of a long list shows: settled tasks (done or
/// dropped) folded into one count, then the open ones in order, up to
/// `limit` rows in all.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Window {
    /// Settled tasks folded into a "N done" row (0: no such row).
    pub settled: usize,
    /// Indices of the tasks shown, in order.
    pub shown: Vec<usize>,
    /// Open tasks left out after them.
    pub more: usize,
}

/// A list that fits in `limit` rows shows whole; a longer one folds what is
/// settled and cuts the open tasks to the rows left.
pub fn window(tasks: &[TodoTask], limit: usize) -> Window {
    if tasks.len() <= limit {
        return Window {
            shown: (0..tasks.len()).collect(),
            ..Window::default()
        };
    }
    let settled = |t: &TodoTask| t.status == "done" || t.status == "dropped";
    let folded = tasks.iter().filter(|t| settled(t)).count();
    let open: Vec<usize> = (0..tasks.len()).filter(|&i| !settled(&tasks[i])).collect();
    let room = limit.saturating_sub(usize::from(folded > 0)).max(1);
    Window {
        settled: folded,
        more: open.len().saturating_sub(room),
        shown: open.into_iter().take(room).collect(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// A task the new list marks done that the old one didn't.
    Done(String),
    /// A task that became blocked, with what it waits for.
    Blocked(String, Option<String>),
}

/// What became done or blocked between two snapshots of the list. Tasks
/// match by title; a task new in `after` counts too, so a list rewritten
/// with a finished step still reports it. A first list (`before` empty)
/// reports nothing: it is the plan, not progress.
pub fn changes(before: &[TodoTask], after: &[TodoTask]) -> Vec<Change> {
    if before.is_empty() {
        return Vec::new();
    }
    after
        .iter()
        .filter(|task| {
            before
                .iter()
                .find(|old| old.title == task.title)
                .is_none_or(|old| old.status != task.status)
        })
        .filter_map(|task| match task.status.as_str() {
            "done" => Some(Change::Done(task.title.clone())),
            "blocked" => Some(Change::Blocked(
                task.title.clone(),
                task.note.clone().filter(|n| !n.trim().is_empty()),
            )),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(title: &str, status: &str) -> TodoTask {
        TodoTask {
            title: title.into(),
            status: status.into(),
            note: None,
        }
    }

    #[test]
    fn styles_and_corners_round_trip_and_unknown_values_keep_the_default() {
        for style in TodoStyle::ALL {
            assert_eq!(TodoStyle::from_json(Some(&style.to_json())), style);
        }
        assert_eq!(TodoStyle::from_json(None), TodoStyle::Island);
        assert_eq!(
            TodoStyle::from_json(Some(&json!("sidebar"))),
            TodoStyle::Island
        );
        assert_eq!(TodoStyle::from_json(Some(&json!(3))), TodoStyle::Island);
        for corner in Corner::ALL {
            assert_eq!(Corner::from_json(Some(&corner.to_json())), corner);
        }
        assert_eq!(
            Corner::from_json(Some(&json!("middle"))),
            Corner::BottomRight
        );
        assert!(!flag_from_json(None));
        assert!(!flag_from_json(Some(&json!("true"))));
        assert!(flag_from_json(Some(&json!(true))));
    }

    #[test]
    fn a_drop_lands_in_the_nearest_corner() {
        assert_eq!(Corner::nearest(10., 10., 800., 600.), Corner::TopLeft);
        assert_eq!(Corner::nearest(790., 10., 800., 600.), Corner::TopRight);
        assert_eq!(Corner::nearest(10., 590., 800., 600.), Corner::BottomLeft);
        assert_eq!(Corner::nearest(500., 400., 800., 600.), Corner::BottomRight);
    }

    #[test]
    fn progress_counts_dropped_as_settled_and_names_the_current_task() {
        let tasks = [
            task("a", "done"),
            task("b", "dropped"),
            task("c", "pending"),
            task("d", "blocked"),
            task("e", "in_progress"),
        ];
        let progress = Progress::of(&tasks);
        assert_eq!((progress.done, progress.total, progress.blocked), (2, 5, 1));
        assert_eq!(progress.label(), "2/5");
        assert!(!progress.finished());
        assert_eq!(current(&tasks).map(|t| t.title.as_str()), Some("e"));
        assert_eq!(current(&tasks[..4]).map(|t| t.title.as_str()), Some("d"));
        assert_eq!(current(&tasks[..3]).map(|t| t.title.as_str()), Some("c"));
        assert_eq!(current(&tasks[..2]), None);
        assert!(Progress::of(&tasks[..2]).finished());
        assert_eq!(Progress::of(&[]).fraction(), 0.);
    }

    #[test]
    fn a_long_list_folds_what_is_settled_and_cuts_the_rest() {
        let short = [task("a", "done"), task("b", "pending")];
        assert_eq!(window(&short, 6).shown, vec![0, 1]);
        assert_eq!(window(&short, 6).settled, 0);
        let long: Vec<TodoTask> = (0..10)
            .map(|i| task(&i.to_string(), if i < 4 { "done" } else { "pending" }))
            .collect();
        let w = window(&long, 6);
        // One row says "4 done", then 5 of the 6 open tasks.
        assert_eq!(w.settled, 4);
        assert_eq!(w.shown, vec![4, 5, 6, 7, 8]);
        assert_eq!(w.more, 1);
        // Nothing settled: every row goes to open tasks.
        let open: Vec<TodoTask> = (0..8).map(|i| task(&i.to_string(), "pending")).collect();
        let w = window(&open, 6);
        assert_eq!((w.settled, w.shown.len(), w.more), (0, 6, 2));
    }

    #[test]
    fn changes_report_what_finished_or_blocked_since_the_last_list() {
        let before = [
            task("a", "in_progress"),
            task("b", "pending"),
            task("c", "done"),
        ];
        let mut blocked = task("b", "blocked");
        blocked.note = Some("waiting for an admin".into());
        let after = [
            task("a", "done"),
            blocked,
            task("c", "done"),
            task("d", "done"),
        ];
        assert_eq!(
            changes(&before, &after),
            vec![
                Change::Done("a".into()),
                Change::Blocked("b".into(), Some("waiting for an admin".into())),
                Change::Done("d".into()),
            ]
        );
        // The first list is the plan: nothing to announce.
        assert!(changes(&[], &after).is_empty());
        // The same list again announces nothing.
        assert!(changes(&after, &after).is_empty());
    }
}
