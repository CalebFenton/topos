use dioxus::prelude::*;
use topos_api::{Category, Color, Priority};

#[component]
pub fn StatusIcon(category: Category, color: Color) -> Element {
    rsx! {
        svg {
            class: "icon",
            view_box: "0 0 16 16",
            color: "{color.0}",
            "aria-hidden": true,
            match category {
                Category::Backlog => rsx! {
                    circle {
                        class: "line",
                        cx: 8,
                        cy: 8,
                        r: 6,
                        stroke_dasharray: "2.2 1.57",
                    }
                },
                Category::Unstarted => rsx! {
                    circle {
                        class: "line",
                        cx: 8,
                        cy: 8,
                        r: 6,
                    }
                },
                Category::Started => rsx! {
                    circle {
                        class: "line",
                        cx: 8,
                        cy: 8,
                        r: 6,
                    }
                    path { class: "fill", d: "M8 4.5a3.5 3.5 0 0 1 0 7z" }
                },
                Category::Completed => rsx! {
                    circle {
                        class: "fill",
                        cx: 8,
                        cy: 8,
                        r: 6.75,
                    }
                    path { class: "cut", d: "M5 8.2 7.2 10.3 11 6" }
                },
                Category::Canceled => rsx! {
                    circle {
                        class: "fill",
                        cx: 8,
                        cy: 8,
                        r: 6.75,
                    }
                    path { class: "cut", d: "M5.8 5.8 10.2 10.2M10.2 5.8 5.8 10.2" }
                },
            }
        }
    }
}

pub const fn priority_name(priority: Priority) -> &'static str {
    match priority {
        Priority::Urgent => "Urgent",
        Priority::High => "High",
        Priority::Medium => "Medium",
        Priority::Low => "Low",
        Priority::None => "No priority",
    }
}

#[component]
pub fn PriorityIcon(priority: Priority) -> Element {
    let bars = match priority {
        Priority::Urgent | Priority::None => 0,
        Priority::High => 3,
        Priority::Medium => 2,
        Priority::Low => 1,
    };
    rsx! {
        svg {
            class: if priority == Priority::None { "icon priority none" } else { "icon priority" },
            view_box: "0 0 16 16",
            "aria-hidden": true,
            match priority {
                Priority::Urgent => rsx! {
                    rect {
                        class: "fill urgent",
                        x: 1.5,
                        y: 1.5,
                        width: 13,
                        height: 13,
                        rx: 3,
                    }
                    path { class: "cut", d: "M8 4.5v4M8 11.2v.1" }
                },
                Priority::None => rsx! {
                    path { class: "line", d: "M3 8h2M7 8h2M11 8h2" }
                },
                Priority::High | Priority::Medium | Priority::Low => rsx! {
                    for (bar, x, height) in [(1, 2.0, 5.0), (2, 6.5, 8.0), (3, 11.0, 11.0)] {
                        rect {
                            class: if bar <= bars { "fill" } else { "fill faint" },
                            x,
                            y: 13.5 - height,
                            width: 3,
                            height,
                            rx: 1,
                        }
                    }
                },
            }
        }
    }
}

#[component]
pub fn Star(on: bool) -> Element {
    rsx! {
        svg { class: "icon", view_box: "0 0 16 16", "aria-hidden": true,
            path {
                class: if on { "line fill" } else { "line" },
                stroke_linejoin: "round",
                d: "M8 2.2l1.75 3.6 3.95.55-2.87 2.77.7 3.93L8 11.17l-3.53 1.88.7-3.93L2.3 6.35l3.95-.55z",
            }
        }
    }
}

/// Icons of one stroke, without a color of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Agent,
    Back,
    Board,
    Check,
    Close,
    Create,
    Down,
    Find,
    Inbox,
    Issues,
    List,
    Menu,
    Mine,
    Project,
    Settings,
    Team,
    Trash,
    Up,
}

impl Glyph {
    const fn path(self) -> &'static str {
        match self {
            Self::Agent => {
                "M8 2.2v2.3M1.8 8.6v2M14.2 8.6v2M6.4 8.4v1.2M9.6 8.4v1.2\
                 M6 4.75h4a2.25 2.25 0 0 1 2.25 2.25v4a2.25 2.25 0 0 1-2.25 2.25H6\
                 A2.25 2.25 0 0 1 3.75 11V7A2.25 2.25 0 0 1 6 4.75z"
            }
            Self::Back => "M9.75 3.75 5.5 8l4.25 4.25",
            Self::Board => "M3.5 3v10M8 3v6M12.5 3v8",
            Self::Check => "M3.5 8.5 6.5 11.5 12.5 5",
            Self::Close => "M4.25 4.25l7.5 7.5M11.75 4.25l-7.5 7.5",
            Self::Create => "M8 3.25v9.5M3.25 8h9.5",
            Self::Down => "M4.75 6.5 8 9.75l3.25-3.25",
            Self::Find => "M7 11.5a4.5 4.5 0 1 0 0-9 4.5 4.5 0 0 0 0 9zM10.25 10.25l3.25 3.25",
            Self::Inbox => {
                "M2.25 9 4.1 3.9a1 1 0 0 1 .95-.65h5.9a1 1 0 0 1 .95.65L13.75 9v2.75\
                 a1.5 1.5 0 0 1-1.5 1.5h-8.5a1.5 1.5 0 0 1-1.5-1.5zM2.5 9h3\
                 a2.5 2.5 0 0 0 5 0h3"
            }
            Self::Issues => {
                "M8 2.25 13.75 5.5 8 8.75 2.25 5.5zM2.75 8.5 8 11.5l5.25-3M2.75 11 8 14l5.25-3"
            }
            Self::List => "M3 4.5h10M3 8h10M3 11.5h10",
            Self::Menu => "M2.5 4.5h11M2.5 8h11M2.5 11.5h7",
            Self::Mine => {
                "M8 8a2.75 2.75 0 1 0 0-5.5A2.75 2.75 0 0 0 8 8zM2.75 13.5a5.25 3.75 0 0 1 10.5 0"
            }
            Self::Project => "M8 1.9 13.25 4.9v6.2L8 14.1l-5.25-3V4.9zM2.9 5 8 7.95 13.1 5M8 8v6",
            Self::Settings => {
                "M2.25 5h5.5M11.75 5h2M2.25 11h2M8.25 11h5.5\
                 M9.75 7a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM6.25 13a2 2 0 1 0 0-4 2 2 0 0 0 0 4z"
            }
            Self::Team => {
                "M6 7.75a2.4 2.4 0 1 0 0-4.8 2.4 2.4 0 0 0 0 4.8zM1.75 13a4.25 3.1 0 0 1 8.5 0\
                 M10.5 3.2a2.3 2.3 0 0 1 0 4.4M12 10.2A4 3 0 0 1 14.25 13"
            }
            Self::Trash => {
                "M2.75 4.25h10.5M6 4.25V3a.75.75 0 0 1 .75-.75h2.5A.75.75 0 0 1 10 3v1.25\
                 M4 4.25l.6 8.1a1.25 1.25 0 0 0 1.25 1.15h4.3a1.25 1.25 0 0 0 1.25-1.15l.6-8.1\
                 M6.75 7v3.75M9.25 7v3.75"
            }
            Self::Up => "M4.75 9.5 8 6.25l3.25 3.25",
        }
    }
}

/// Without a `label`, the words beside the icon say what it means.
#[component]
pub fn Icon(glyph: Glyph, label: Option<&'static str>) -> Element {
    rsx! {
        svg {
            class: if glyph == Glyph::Agent { "icon agent" } else { "icon" },
            view_box: "0 0 16 16",
            role: label.map(|_| "img"),
            "aria-label": label,
            "aria-hidden": label.is_none().then_some(true),
            path { class: "line", stroke_linejoin: "round", d: glyph.path() }
        }
    }
}

/// A person as a circle with the initials, in a color that the username always gets again.
#[component]
pub fn Avatar(name: String, username: String) -> Element {
    // Drawn by the style sheet, so that a copied line has the name and not the letters too.
    rsx! {
        span {
            class: "avatar",
            style: "--hue: {hue(&username)}",
            "data-initials": initials(&name),
            "aria-hidden": true,
        }
    }
}

/// Stands where an avatar would, while nobody is there.
#[component]
pub fn Nobody() -> Element {
    rsx! {
        span { class: "avatar nobody", "aria-hidden": true }
    }
}

fn initials(name: &str) -> String {
    let mut words = name.split_whitespace();
    let first = words.next().and_then(|word| word.chars().next());
    let last = words.next_back().and_then(|word| word.chars().next());
    let letters = first.into_iter().chain(last);
    letters.flat_map(char::to_uppercase).collect()
}

/// One of 15 hues, far enough from each other to be told apart.
fn hue(username: &str) -> u32 {
    let hash = username.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    // The low bits of this hash hardly differ between two short names.
    (hash >> 16) % 15 * 24
}

#[component]
pub fn Dot(color: Color) -> Element {
    rsx! {
        i { class: "dot", style: "background: {color.0}" }
    }
}

#[component]
pub fn AgentIcon() -> Element {
    rsx! {
        Icon { glyph: Glyph::Agent, label: "Agent" }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_avatar_has_at_most_two_letters() {
        for (name, expected) in [
            ("Ann Okafor", "AO"),
            ("ann", "A"),
            ("  Ludwig van  Beethoven ", "LB"),
            ("Émile Žižek", "ÉŽ"),
            ("", ""),
        ] {
            assert_eq!(initials(name), expected, "{name}");
        }
    }
}
