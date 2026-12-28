use std::time::Duration;

use dioxus::html::geometry::ClientPoint;
use dioxus::html::input_data::MouseButton;
use dioxus::prelude::*;
use topos_api::{IssueId, Layout, Sort};

use crate::board::COLUMNS;
use crate::issue_list::Screen;
use crate::platform;
use crate::rows::{rows_id, scroller_id};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drag {
    issue: IssueId,
    from: ClientPoint,
    at: ClientPoint,
    /// True once pointer movement exceeds `CLICK`.
    moves: bool,
    pane: usize,
    row: Option<usize>,
}

/// Minimum pointer travel in px before a press becomes a drag.
pub const CLICK: f64 = 5.0;

impl Screen {
    fn by_hand(self) -> bool {
        self.cursor.peek().list().listing.sort == Sort::Rank
    }

    pub fn grab(mut self, issue: IssueId, event: &PointerEvent) {
        let button = event.trigger_button() == Some(MouseButton::Primary);
        let board = self.cursor.peek().list().listing.layout == Layout::Board;
        // Leave touch drags to native scrolling.
        if !button || event.pointer_type() == "touch" || !(board || self.by_hand()) {
            return;
        }
        let at = event.client_coordinates();
        let cursor = self.cursor.peek();
        if cursor.hit(issue).is_none()
            && let Some(pane) = cursor.pane_of(issue)
        {
            self.drag.set(Some(Drag {
                issue,
                from: at,
                at,
                moves: false,
                pane,
                row: None,
            }));
        }
    }

    pub fn pointed(mut self, event: &PointerEvent) {
        let Some(now) = *self.drag.peek() else { return };
        // Cancel drag if the mouse button was released outside the window.
        if event.held_buttons().is_empty() {
            return self.drag.set(None);
        }
        let at = event.client_coordinates();
        let moves = now.moves || (at - now.from).length() > CLICK;
        self.drag.set(Some(Drag { at, moves, ..now }));
    }

    pub fn entered(mut self, pane: usize) {
        let drag = *self.drag.peek();
        if let Some(drag) = drag {
            self.drag.set(Some(Drag { pane, ..drag }));
        }
    }

    pub fn carries(self) -> bool {
        self.drag.read().is_some_and(|drag| drag.moves)
    }

    pub fn carries_to(self, pane: usize) -> bool {
        let drag = self.drag.read();
        drag.is_some_and(|drag| drag.moves && drag.pane == pane)
    }

    pub fn line(self, pane: usize) -> Option<usize> {
        let drag = self.drag.read().filter(|drag| drag.moves)?;
        (drag.pane == pane).then_some(drag.row)?
    }

    fn row_under(self, drag: Drag) -> Option<usize> {
        let top = platform::top(&rows_id(drag.pane)).filter(|_| self.by_hand())?;
        self.cursor.peek().row_at(drag.pane, drag.at.y - top)
    }

    pub fn drop_here(mut self) {
        let Some(drag) = self.drag.take().filter(|drag| drag.moves) else {
            return;
        };
        let row = self.row_under(drag);
        let issues = self.held(drag.issue);
        let (group, place) = {
            let cursor = self.cursor.peek();
            let (group, place) = match row {
                Some(row) => cursor.slot(drag.pane, row, &issues),
                None => (Some(drag.pane), None),
            };
            let group = group.and_then(|group| cursor.list().groups.get(group));
            (group.cloned(), place)
        };
        self.put(&issues, drag.issue, group.as_ref(), place);
    }

    fn held(self, issue: IssueId) -> Vec<IssueId> {
        let cursor = self.cursor.peek();
        if cursor.selected().contains(&issue) {
            cursor.targets()
        } else {
            vec![issue]
        }
    }
}

impl Screen {
    /// Scrolls at the edges and finds the row under the pointer while a drag moves.
    pub fn use_drag(self) {
        let mut drag = self.drag;
        let moves = use_memo(move || self.carries());
        // `use_resource` cancels the loop when `moves` changes.
        use_resource(move || {
            let moves = moves();
            async move {
                if !moves {
                    return;
                }
                loop {
                    platform::pause(Duration::from_millis(16)).await;
                    let Some(now) = *drag.peek() else { return };
                    platform::scroll_at_edge(COLUMNS, Some(now.at.x), None);
                    platform::scroll_at_edge(&scroller_id(now.pane), None, Some(now.at.y));
                    let row = self.row_under(now);
                    if row != now.row {
                        drag.set(Some(Drag { row, ..now }));
                    }
                }
            }
        });
    }
}

#[component]
pub fn Held(screen: Screen) -> Element {
    let Some(Drag { issue, at, .. }) = (screen.drag)().filter(|drag| drag.moves) else {
        return rsx! {};
    };
    let replica = screen.workspace.replica.read();
    let count = screen.held(issue).len();
    let title = replica.issue(issue).map_or("", |row| &row.title);
    rsx! {
        div {
            class: "held",
            style: "transform: translate({at.x}px, {at.y}px)",
            if count > 1 {
                "{count} issues"
            } else {
                "{title}"
            }
        }
    }
}
