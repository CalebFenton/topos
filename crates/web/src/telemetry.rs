//! What people do in the page, for those who improve it. The events wait in a plain list and in no
//! signal, so that none of them draws anything again. A batch that does not arrive is dropped: it
//! must not disturb the person.

use std::cell::RefCell;
use std::panic::{self, PanicHookInfo};
use std::time::Duration;

use dioxus::prelude::*;
use jiff::{SignedDuration, Timestamp};
use topos_api::replica::{Api, Link, Listing, Replica};
use topos_api::{ClientEvent, ClientEventKind, LinkTelemetry, TelemetryBatch};

use crate::platform;
use crate::route::Route;

/// How often the page sends what it has.
const EVERY: Duration = Duration::from_secs(5);

/// Visits of one screen this close together are one: the address follows each letter of a filter.
const ONE_VISIT: SignedDuration = SignedDuration::from_secs(2);

/// Events that a page keeps while it cannot send them.
const MOST: usize = 10 * TelemetryBatch::MAX_EVENTS;

/// Characters of a text that a person typed or that a fault says.
const LONGEST: usize = 500;

/// Where the browser keeps the fault that ended the last page.
const FAULT: &str = "fault";

thread_local! {
    static EVENTS: RefCell<Vec<ClientEvent>> = const { RefCell::new(Vec::new()) };
}

pub fn record(kind: ClientEventKind) {
    let occurred_at = Timestamp::now();
    EVENTS.with_borrow_mut(|events| add(events, ClientEvent { occurred_at, kind }));
}

fn add(events: &mut Vec<ClientEvent>, event: ClientEvent) {
    if let Some(last) = events.last_mut()
        && is_one_visit(last, &event)
    {
        *last = event;
    } else if events.len() < MOST {
        events.push(event);
    }
}

fn is_one_visit(last: &ClientEvent, next: &ClientEvent) -> bool {
    let screens = match (&last.kind, &next.kind) {
        (ClientEventKind::Page { screen, .. }, ClientEventKind::Page { screen: next, .. }) => {
            (screen, next)
        }
        _ => return false,
    };
    screens.0 == screens.1 && next.occurred_at.duration_since(last.occurred_at) < ONE_VISIT
}

pub fn short(text: &str) -> String {
    text.chars().take(LONGEST).collect()
}

pub fn milliseconds_since(start: Timestamp) -> u64 {
    let time = Timestamp::now().duration_since(start).as_millis();
    u64::try_from(time).unwrap_or_default()
}

/// Sends the events from time to time, and when the tab goes out of sight.
pub fn use_sender(api: Api, replica: Signal<Replica>) {
    let send = use_callback(move |()| {
        let api = api.clone();
        spawn(async move {
            let mut events = EVENTS.take().into_iter();
            while events.len() > 0 {
                let next = events.by_ref().take(TelemetryBatch::MAX_EVENTS);
                let events = next.collect();
                _ = api.send(&TelemetryBatch { events }.record()).await;
            }
        });
    });
    use_future(move || async move {
        loop {
            platform::pause(EVERY).await;
            // What happens without a network is told after it.
            if *replica.peek().link() != Link::Lost {
                send.call(());
            }
        }
    });
    platform::use_hidden(move |()| send.call(()));
}

/// Takes in the fault that ended the last page, and keeps the one that ends this page: nothing of
/// the program runs after a panic.
pub fn keep_faults() {
    if let Some(event) = platform::stored(FAULT) {
        platform::forget(FAULT);
        if let Ok(event) = serde_json::from_str(&event) {
            EVENTS.with_borrow_mut(|events| add(events, event));
        }
    }
    let before = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if let Ok(event) = serde_json::to_string(&fault(info)) {
            platform::store(FAULT, &event);
        }
        before(info);
    }));
}

fn fault(info: &PanicHookInfo<'_>) -> ClientEvent {
    ClientEvent {
        occurred_at: Timestamp::now(),
        kind: ClientEventKind::Fault {
            message: short(info.payload_as_str().unwrap_or("a panic without a text")),
            location: info.location().map(ToString::to_string),
        },
    }
}

/// Draws nothing. A component of its own, so that a new address draws only this one again.
#[component]
pub fn PageVisits() -> Element {
    let route = use_route::<Route>();
    use_effect(use_reactive!(|route| {
        if let Some(page) = visit(&route) {
            record(page);
        }
    }));
    rsx! {}
}

fn visit(route: &Route) -> Option<ClientEventKind> {
    let screen = match route {
        Route::Inbox { .. } => "inbox",
        Route::Issues { .. } => "issues",
        Route::IssuePage { .. } => "issue",
        Route::Projects { .. } => "projects",
        Route::ProjectPage { .. } => "project",
        Route::Trash { .. } => "trash",
        Route::Teams { .. } => "settings",
        Route::People { .. } => "people",
        Route::Tokens { .. } => "tokens",
        Route::Integrations { .. } => "integrations",
        // They lead elsewhere, or are of no workspace.
        Route::Home {} | Route::Start { .. } | Route::NotFound { .. } => return None,
    };
    let address = route.address();
    // A saved view alone says how it lists, and its id is enough here.
    let listing = address.and_then(|address| {
        let usual = || address.view.is_none().then(Listing::default);
        address.listing.clone().or_else(usual)
    });
    Some(ClientEventKind::Page {
        screen: screen.to_owned(),
        view: address.and_then(|address| Some(address.view?.to_string())),
        layout: listing.as_ref().map(|listing| listing.layout),
        sort: listing.as_ref().map(|listing| listing.sort),
        group_by: listing.as_ref().map(|listing| listing.group_by),
        filter: listing
            .map(|listing| short(&listing.filter))
            .filter(|filter| !filter.is_empty()),
    })
}

/// Follows the link of a page to the server through its changes.
pub struct LinkWatch {
    began: Timestamp,
    is_loaded: bool,
    lost_at: Option<Timestamp>,
    is_outdated: bool,
}

impl LinkWatch {
    pub const fn new(began: Timestamp) -> Self {
        Self {
            began,
            is_loaded: false,
            lost_at: None,
            is_outdated: false,
        }
    }

    /// `loaded` is how many issues have come, when they all have.
    pub fn note(
        &mut self,
        now: Timestamp,
        link: &Link,
        loaded: Option<usize>,
    ) -> Option<ClientEventKind> {
        let since = |start| u64::try_from(now.duration_since(start).as_millis()).ok();
        if loaded.is_some() && !self.is_loaded {
            self.is_loaded = true;
            return Some(ClientEventKind::Link {
                state: LinkTelemetry::Loaded,
                duration_ms: since(self.began),
                issues: loaded,
            });
        }
        let (state, duration_ms) = match link {
            Link::Lost if self.lost_at.is_none() => {
                self.lost_at = Some(now);
                (LinkTelemetry::Offline, None)
            }
            Link::Live => (LinkTelemetry::Recovered, since(self.lost_at.take()?)),
            Link::Outdated if !self.is_outdated => {
                self.is_outdated = true;
                (LinkTelemetry::Outdated, None)
            }
            _ => return None,
        };
        Some(ClientEventKind::Link {
            state,
            duration_ms,
            issues: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use topos_api::CommandTrigger;
    use topos_api::replica::Address;

    use super::*;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    fn page(second: i64, filter: &str) -> ClientEvent {
        let route = Route::issues("acme".to_owned(), filter);
        ClientEvent {
            occurred_at: at(second),
            kind: visit(&route).unwrap(),
        }
    }

    /// Of the visits among `events`.
    fn filters<'a>(events: &'a [ClientEvent]) -> Vec<Option<&'a str>> {
        let filter = |event: &'a ClientEvent| match &event.kind {
            ClientEventKind::Page { filter, .. } => Some(filter.as_deref()),
            _ => None,
        };
        events.iter().filter_map(filter).collect()
    }

    #[test]
    fn a_filter_that_is_typed_is_one_visit() {
        let mut events = Vec::new();
        for (second, filter) in [(0, ""), (1, "l"), (2, "lo"), (9, "lo"), (10, "log")] {
            add(&mut events, page(second, filter));
        }
        assert_eq!(filters(&events), [Some("lo"), Some("log")]);

        let command = ClientEventKind::Command {
            command: "Undo".to_owned(),
            trigger: CommandTrigger::Key,
            acted: true,
        };
        let command = ClientEvent {
            occurred_at: at(10),
            kind: command,
        };
        add(&mut events, command.clone());
        add(&mut events, page(11, ""));
        assert_eq!(filters(&events), [Some("lo"), Some("log"), None]);
        add(&mut events, command.clone());
        add(&mut events, command);
        assert_eq!(events.len(), 6, "only visits are made one");
    }

    #[test]
    fn a_page_that_cannot_send_keeps_no_more_than_it_may() {
        let mut events = Vec::new();
        for second in 0..2_000 {
            add(&mut events, page(second * 10, "x"));
        }
        assert_eq!(events.len(), MOST);
    }

    #[test]
    fn a_saved_view_is_told_by_its_id() {
        let view = topos_api::ViewId::new();
        let route = Route::Issues {
            workspace: "acme".to_owned(),
            address: Address::saved(view),
        };
        let told = visit(&route).unwrap().properties();
        let expected = serde_json::json!({ "screen": "issues", "view": view });
        assert_eq!(told, expected);
        let home = visit(&Route::Home {});
        assert_eq!(home, None);
    }

    #[test]
    fn the_link_is_told_when_it_changes() {
        let mut watch = LinkWatch::new(at(0));
        let mut note = |second, link: &Link, loaded| {
            let event = watch.note(at(second), link, loaded)?;
            let told = event.properties();
            Some((
                told["state"].as_str().unwrap().to_owned(),
                told["durationMs"].as_u64(),
                told["issues"].as_u64(),
            ))
        };
        let told = |state: &str, ms, issues| Some((state.to_owned(), ms, issues));
        assert_eq!(note(1, &Link::Loading(500), None), None);
        let loaded = note(2, &Link::Loading(500), Some(900));
        assert_eq!(loaded, told("loaded", Some(2_000), Some(900)));
        assert_eq!(note(3, &Link::Live, None), None);
        assert_eq!(note(10, &Link::Lost, None), told("offline", None, None));
        assert_eq!(note(12, &Link::Lost, None), None);
        // A backup was restored meanwhile.
        assert_eq!(note(13, &Link::Lost, Some(900)), None);
        let back = note(15, &Link::Live, None);
        assert_eq!(back, told("recovered", Some(5_000), None));
        assert_eq!(note(16, &Link::Live, None), None);
        let old = note(20, &Link::Outdated, None);
        assert_eq!(old, told("outdated", None, None));
        assert_eq!(note(21, &Link::Outdated, None), None);
    }
}
