use dioxus::prelude::*;
use jiff::{Timestamp, civil};
use topos_api::Actor;

use crate::commands::Commands;
use crate::icons::{AgentIcon, Avatar};
use crate::platform;
use crate::session::Workspace;

#[component]
pub fn Who(actor: Actor) -> Element {
    let Workspace { replica, .. } = use_context();
    let Actor {
        user,
        agent,
        client,
    } = actor;
    let replica = replica.read();
    let person = user.map(|username| {
        let mut users = replica.names().users.iter();
        let known = users.find(|user| user.username == username);
        let name = known.map_or_else(|| username.clone(), |user| user.name.clone());
        (name, username)
    });
    rsx! {
        span { class: "who",
            match (person, agent) {
                (Some((person, _)), true) => rsx! {
                    AgentIcon {}
                    strong { "{client}" }
                    small { "agent of {person}" }
                },
                (Some((person, username)), false) => rsx! {
                    Avatar { name: person.clone(), username }
                    strong { "{person}" }
                    small { "via {client}" }
                },
                (None, true) => rsx! {
                    strong { "{client}" }
                },
                (None, false) => rsx! {
                    strong { "Topos" }
                },
            }
        }
    }
}

#[component]
pub fn When(at: Timestamp) -> Element {
    let Commands { now, .. } = use_context();
    let exact = platform::local(at).strftime("%-d %b %Y, %H:%M").to_string();
    rsx! {
        time { datetime: "{at}", title: "{exact}",
            {ago(now(), at).unwrap_or_else(|| date(platform::local_day(at)))}
        }
    }
}

fn ago(now: Timestamp, at: Timestamp) -> Option<String> {
    const HOUR: i64 = 60;
    const DAY: i64 = 24 * HOUR;
    // Clamp to 0 for client/server clock skew when `at` is ahead of `now`.
    let minutes = (now.as_second() - at.as_second()).max(0) / 60;
    match minutes {
        0 => Some("just now".to_owned()),
        1..HOUR => Some(format!("{minutes} min ago")),
        HOUR..DAY => Some(format!("{} h ago", minutes / HOUR)),
        DAY.. => {
            let days = minutes / DAY;
            (days < 14).then(|| format!("{days} d ago"))
        }
        ..0 => unreachable!("`max` keeps it positive"),
    }
}

pub fn date(day: civil::Date) -> String {
    let this_year = platform::local_day(Timestamp::now()).year() == day.year();
    let format = if this_year { "%-d %b" } else { "%-d %b %Y" };
    day.strftime(format).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_goes_by_in_the_largest_unit_that_fits() {
        let now: Timestamp = "2026-12-22T12:00:00Z".parse().unwrap();
        let cases = [
            ("2026-12-22T12:00:30Z", Some("just now")),
            ("2026-12-22T11:59:01Z", Some("just now")),
            ("2026-12-22T11:01:00Z", Some("59 min ago")),
            ("2026-12-21T12:01:00Z", Some("23 h ago")),
            ("2026-12-21T12:00:00Z", Some("1 d ago")),
            ("2026-12-01T12:00:00Z", None),
        ];
        for (at, expected) in cases {
            assert_eq!(ago(now, at.parse().unwrap()).as_deref(), expected, "{at}");
        }
    }
}
