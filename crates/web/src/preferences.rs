//! How the app looks and feels in this browser, whatever the workspace.

use dioxus::prelude::*;

use crate::display_menu::RadioChoice;
use crate::platform;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    FollowIssue,
    TallRows,
    PointerMoves,
    CommentsOnly,
    NewestFirst,
    OpenCreated,
}

struct Words {
    name: &'static str,
    title: &'static str,
    off: &'static str,
    on: &'static str,
}

impl Switch {
    const ALL: [Self; 6] = [
        Self::FollowIssue,
        Self::TallRows,
        Self::PointerMoves,
        Self::CommentsOnly,
        Self::NewestFirst,
        Self::OpenCreated,
    ];

    const fn words(self) -> Words {
        match self {
            Self::FollowIssue => Words {
                name: "follow-issue",
                title: "When edited issue leaves filter",
                off: "Advance to next",
                on: "Follow issue",
            },
            Self::TallRows => Words {
                name: "tall-rows",
                title: "Row height",
                off: "Compact",
                on: "Tall",
            },
            Self::PointerMoves => Words {
                name: "pointer-moves",
                title: "Select row on hover",
                off: "Off",
                on: "On",
            },
            Self::CommentsOnly => Words {
                name: "comments-only",
                title: "Issue activity",
                off: "Comments and changes",
                on: "Comments only",
            },
            Self::NewestFirst => Words {
                name: "newest-first",
                title: "Comment order",
                off: "Oldest first",
                on: "Newest first",
            },
            Self::OpenCreated => Words {
                name: "open-created",
                title: "After creating issue",
                off: "Stay on current view",
                on: "Open new issue",
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

const THEME: &str = "theme";

impl Theme {
    const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    const fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    fn stored() -> Self {
        let stored = platform::stored(THEME);
        let mut all = Self::ALL.into_iter();
        all.find(|theme| stored.as_deref() == Some(theme.name()))
            .unwrap_or_default()
    }

    fn apply(self) {
        platform::set_color_scheme(match self {
            Self::System => "light dark",
            Self::Light => "light",
            Self::Dark => "dark",
        });
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preferences {
    on: Vec<Switch>,
    theme: Theme,
}

impl Preferences {
    /// Reads what this browser keeps and puts its theme on the page.
    pub fn stored() -> Self {
        let on = |switch: &Switch| platform::stored(switch.words().name).as_deref() == Some("on");
        let theme = Theme::stored();
        theme.apply();
        Self {
            on: Switch::ALL.into_iter().filter(on).collect(),
            theme,
        }
    }

    pub fn is_on(&self, switch: Switch) -> bool {
        self.on.contains(&switch)
    }

    pub fn set(&mut self, switch: Switch, on: bool) {
        self.on.retain(|other| *other != switch);
        if on {
            self.on.push(switch);
        }
        platform::store(switch.words().name, if on { "on" } else { "off" });
    }

    fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        theme.apply();
        platform::store(THEME, theme.name());
    }
}

/// What this browser keeps for its person, whatever the workspace.
#[component]
pub fn PreferencesPage() -> Element {
    let mut preferences = use_context::<Signal<Preferences>>();
    rsx! {
        section {
            h2 { "Preferences" }
            p { class: "soft", "Saved locally in this browser." }
            fieldset {
                legend { "Theme" }
                for theme in Theme::ALL {
                    RadioChoice {
                        group: THEME,
                        name: theme.name(),
                        chosen: preferences.read().theme == theme,
                        onchoose: move |()| preferences.write().set_theme(theme),
                    }
                }
            }
            for (switch , words) in Switch::ALL.map(|switch| (switch, switch.words())) {
                fieldset {
                    legend { "{words.title}" }
                    for (on , name) in [(false, words.off), (true, words.on)] {
                        RadioChoice {
                            group: words.name,
                            name,
                            chosen: preferences.read().is_on(switch) == on,
                            onchoose: move |()| preferences.write().set(switch, on),
                        }
                    }
                }
            }
        }
    }
}
