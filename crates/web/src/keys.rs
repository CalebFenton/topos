mod bindings;
#[cfg(test)]
mod tests;

use dioxus::prelude::{Code, Key, Modifiers};

use crate::issue_fields::Field;
use crate::platform;
pub use bindings::{BINDINGS, EVERYWHERE, ISSUE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Down,
    Up,
    ScreenDown,
    ScreenUp,
    First,
    Last,
    Left,
    Right,
    PushLeft,
    PushRight,
    NudgeUp,
    NudgeDown,
    Select,
    ExtendDown,
    ExtendUp,
    SelectAll,
    Open,
    Inbox,
    MyIssues,
    FromAgents,
    AllTeams,
    Active,
    Backlog,
    AllIssues,
    Projects,
    Project,
    TrashPage,
    Settings,
    /// Inbox notification read/unread.
    ToggleRead,
    ReadAll,
    /// Issue title/description read receipt.
    MarkRead,
    Follow,
    Leave,
    Rename,
    EditDescription,
    SetStatus,
    SetPriority,
    SetAssignee,
    AssignToMe,
    Trash,
    Undo,
    Filter,
    SwitchLayout,
    Favorite,
    SetDueDate,
    SetEstimate,
    SetProject,
    SetMilestone,
    SetCycle,
    SetTeam,
    Merge,
    SetLabels,
    Comment,
    SetParent,
    AddBlocker,
    AddBlocked,
    AddRelated,
    MarkDuplicate,
    AddLink,
    OpenFile,
    NewIssue,
    NewSubIssue,
    CopyKey,
    CopyLink,
    CopyBranch,
    Palette,
    Keys,
    SignOut,
    Dismiss,
}

impl Command {
    /// Whether it only looks elsewhere on the page.
    pub const fn is_movement(self) -> bool {
        use Command::{Down, First, Last, Left, Right, ScreenDown, ScreenUp, Up};
        matches!(
            self,
            Down | Up | ScreenDown | ScreenUp | First | Last | Left | Right
        )
    }

    pub const fn field(self) -> Option<Field> {
        Some(match self {
            Self::SetStatus => Field::Status,
            Self::SetPriority => Field::Priority,
            Self::SetAssignee => Field::Assignee,
            Self::SetLabels => Field::Labels,
            Self::SetProject => Field::Project,
            Self::SetMilestone => Field::Milestone,
            Self::SetCycle => Field::Cycle,
            Self::SetTeam => Field::Team,
            Self::SetEstimate => Field::Estimate,
            Self::SetDueDate => Field::DueDate,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    List,
    Inbox,
    Issue,
    Project,
    Other,
}

/// What a command acts on, in the order the palette lists them before a word is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// The current issue, or the selected ones. Hidden when there is none.
    Issue,
    Create,
    Navigate,
    List,
    View,
    Account,
}

pub struct Binding {
    pub command: Command,
    pub group: Group,
    /// Key strings from `name()`, or a space-separated chord (`"g i"`). First
    /// entry is displayed; empty means palette-only.
    pub keys: &'static [&'static str],
    pub title: &'static str,
    /// Title of a command that switches something, while that is on.
    pub title_on: Option<&'static str>,
    /// Other words that people type for the command.
    pub aliases: &'static [&'static str],
    pub repeats: bool,
    pub places: &'static [Place],
}

impl Binding {
    /// What a query is matched against, the title first.
    pub fn phrases(&self) -> impl Iterator<Item = &'static str> {
        let titles = [self.title].into_iter().chain(self.title_on);
        titles.chain(self.aliases.iter().copied())
    }

    const fn or(self, title_on: &'static str) -> Self {
        Self {
            title_on: Some(title_on),
            ..self
        }
    }

    const fn aka(self, aliases: &'static [&'static str]) -> Self {
        Self { aliases, ..self }
    }
}

/// The key as the keyboard of this computer names it: `⌘⇧O` or `Ctrl Shift O`.
pub fn shown(key: &str) -> String {
    shown_on(platform::is_apple(), key)
}

fn shown_on(apple: bool, key: &str) -> String {
    if let Some((first, second)) = key.split_once(' ') {
        let (first, second) = (shown_on(apple, first), shown_on(apple, second));
        return format!("{first} then {second}");
    }
    let part = |part: &str| match part {
        "Mod" if apple => "⌘".to_owned(),
        "Shift" if apple => "⇧".to_owned(),
        "Alt" if apple => "⌥".to_owned(),
        "Backspace" if apple => "⌫".to_owned(),
        "Enter" if apple => "↵".to_owned(),
        "Mod" => "Ctrl".to_owned(),
        "Escape" => "Esc".to_owned(),
        part if part.len() == 1 => part.to_uppercase(),
        part => part.trim_start_matches("Arrow").to_owned(),
    };
    let parts: Vec<_> = key.split('+').map(part).collect();
    parts.join(if apple { "" } else { " " })
}

#[derive(Clone, Debug)]
pub struct Press {
    pub key: Key,
    pub code: Code,
    pub modifiers: Modifiers,
    pub repeat: bool,
    /// True when focus is in a text control or dialog.
    pub typing: bool,
}

pub fn is_first(press: &Press) -> bool {
    !press.typing && name(press).as_deref() == Some("g")
}

pub fn command(press: &Press, place: Place, after_first: bool) -> Option<Command> {
    let mut name = name(press)?;
    if after_first && !name.starts_with("Mod+") {
        name.insert_str(0, "g ");
    }
    BINDINGS
        .iter()
        .filter(|binding| binding.places.contains(&place))
        .find(|binding| binding.keys.contains(&name.as_str()))
        .filter(|binding| binding.repeats || !press.repeat)
        .map(|binding| binding.command)
        // The palette opens from anywhere, but `/` is also a letter.
        .filter(|command| {
            let system = Modifiers::CONTROL | Modifiers::META;
            let palette = *command == Command::Palette && press.modifiers.intersects(system);
            !press.typing || palette
        })
}

/// Formats a press into a binding key string; ignores Alt (reserved for browser/OS shortcuts).
fn name(press: &Press) -> Option<String> {
    if press.modifiers.contains(Modifiers::ALT) {
        return None;
    }
    let key = match &press.key {
        // On a Cyrillic or Greek layout the letter is the one printed in its
        // place on a Latin keyboard: `KeyS`.
        Key::Character(text) if !text.is_ascii() => {
            press.code.to_string().strip_prefix("Key")?.to_lowercase()
        }
        Key::Character(text) => text.to_lowercase(),
        other => other.to_string(),
    };
    let shift = press.modifiers.contains(Modifiers::SHIFT);
    let system = press
        .modifiers
        .intersects(Modifiers::CONTROL | Modifiers::META);
    // Which sign needs Shift differs between keyboards, so `?` is just `?`.
    let is_sign = key.len() == 1 && !key.starts_with(|c: char| c.is_ascii_alphanumeric());
    if is_sign && system && shift {
        // Shift turns a comma into `<` or `;`, so here its place on the keyboard counts.
        match press.code {
            Code::Comma => return Some("Mod+Shift+,".to_owned()),
            Code::Period => return Some("Mod+Shift+.".to_owned()),
            _ => {}
        }
    }
    let shift = shift && !is_sign;
    let system = if system { "Mod+" } else { "" };
    let shift = if shift { "Shift+" } else { "" };
    Some(format!("{system}{shift}{key}"))
}
