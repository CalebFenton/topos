use super::{Binding, Command, Group, Place};

const LIST: &[Place] = &[Place::List];
const INBOX: &[Place] = &[Place::Inbox];
const ROWS: &[Place] = &[Place::List, Place::Inbox];
const PAGE: &[Place] = &[Place::Issue];
const PROJECT: &[Place] = &[Place::Project];
const BEYOND: &[Place] = &[Place::Issue, Place::Project, Place::Other];
const LINES: &[Place] = &[Place::Project, Place::Other];
pub const ISSUE: &[Place] = &[Place::List, Place::Inbox, Place::Issue];
pub const EVERYWHERE: &[Place] = &[
    Place::List,
    Place::Inbox,
    Place::Issue,
    Place::Project,
    Place::Other,
];

/// Shared by the key handler, palette, and help sheet; commands with
/// place-specific titles have multiple entries.
pub const BINDINGS: &[Binding] = &[
    held(Command::Down, &["j", "ArrowDown"], "Next issue", ROWS),
    held(Command::Up, &["k", "ArrowUp"], "Previous issue", ROWS),
    held(Command::Down, &["j"], "Next issue in list", PAGE),
    held(Command::Up, &["k"], "Previous issue in list", PAGE),
    held(Command::Down, &["j"], "Next row", LINES),
    held(Command::Up, &["k"], "Previous row", LINES),
    held(Command::ScreenDown, &["PageDown"], "Page down", LIST),
    held(Command::ScreenUp, &["PageUp"], "Page up", LIST),
    bind(Group::List, Command::First, &["Home"], "First issue", LIST),
    bind(Group::List, Command::Last, &["End"], "Last issue", LIST),
    held(Command::Left, &["ArrowLeft"], "Previous column", LIST),
    held(Command::Right, &["ArrowRight"], "Next column", LIST),
    held(
        Command::NudgeUp,
        &["Mod+Shift+ArrowUp"],
        "Move up in manual order",
        LIST,
    ),
    held(
        Command::NudgeDown,
        &["Mod+Shift+ArrowDown"],
        "Move down in manual order",
        LIST,
    ),
    held(
        Command::ExtendDown,
        &["Shift+j", "Shift+ArrowDown"],
        "Select down",
        LIST,
    ),
    held(
        Command::ExtendUp,
        &["Shift+k", "Shift+ArrowUp"],
        "Select up",
        LIST,
    ),
    bind(
        Group::Issue,
        Command::Open,
        &["Enter", "o"],
        "Open issue",
        ROWS,
    )
    .aka(&["view issue", "show issue"]),
    bind(
        Group::Issue,
        Command::ToggleRead,
        &["u"],
        "Mark as read",
        INBOX,
    )
    .or("Mark as unread")
    .aka(&["unread", "read", "done", "seen"]),
    bind(
        Group::Issue,
        Command::SetStatus,
        &["s"],
        "Change status",
        ISSUE,
    )
    .aka(&[
        "set status",
        "move state",
        "workflow",
        "close issue",
        "reopen",
    ]),
    bind(
        Group::Issue,
        Command::SetPriority,
        &["p"],
        "Change priority",
        ISSUE,
    )
    .aka(&["set priority", "urgency", "importance"]),
    bind(
        Group::Issue,
        Command::SetAssignee,
        &["a"],
        "Change assignee",
        ISSUE,
    )
    .aka(&["assign to", "set assignee", "unassign", "owner"]),
    bind(
        Group::Issue,
        Command::AssignToMe,
        &["i"],
        "Assign to me",
        ISSUE,
    )
    .aka(&["take", "mine", "claim", "self-assign"]),
    bind(
        Group::Issue,
        Command::SetLabels,
        &["l"],
        "Change labels",
        ISSUE,
    )
    .aka(&["add label", "remove label", "set labels", "tag"]),
    bind(
        Group::Issue,
        Command::SetProject,
        &["Shift+p"],
        "Change project",
        ISSUE,
    )
    .aka(&["set project", "add to project", "move to project"]),
    bind(
        Group::Issue,
        Command::SetMilestone,
        &["Shift+m"],
        "Change milestone",
        ISSUE,
    )
    .aka(&["set milestone"]),
    bind(
        Group::Issue,
        Command::SetCycle,
        &["Shift+c"],
        "Change cycle",
        ISSUE,
    )
    .aka(&["set cycle", "add to cycle", "sprint", "iteration"]),
    bind(
        Group::Issue,
        Command::SetDueDate,
        &["Shift+d"],
        "Set due date",
        PAGE,
    )
    .aka(&["change due date", "deadline"]),
    bind(
        Group::Issue,
        Command::SetEstimate,
        &["Shift+e"],
        "Set estimate",
        PAGE,
    )
    .aka(&["change estimate", "points", "size"]),
    bind(Group::Issue, Command::Rename, &["r"], "Rename issue", PAGE)
        .aka(&["edit title", "change title"]),
    bind(
        Group::Issue,
        Command::EditDescription,
        &["e"],
        "Edit description",
        PAGE,
    )
    .aka(&["edit text", "change description", "write description"]),
    bind(
        Group::View,
        Command::EditDescription,
        &["e"],
        "Edit description",
        PROJECT,
    )
    .aka(&["edit text", "change description", "write description"]),
    bind(Group::Issue, Command::Comment, &["m"], "Add comment", PAGE).aka(&[
        "write a comment",
        "reply",
        "discuss",
    ]),
    bind(
        Group::Issue,
        Command::Follow,
        &["Shift+s"],
        "Subscribe",
        PAGE,
    )
    .or("Unsubscribe")
    .aka(&["follow", "watch", "leave", "notifications", "mute"]),
    bind(Group::Issue, Command::MarkRead, &["v"], "Mark read", PAGE)
        .or("Mark unread")
        .aka(&[
            "read receipt",
            "reviewed",
            "acknowledge",
            "mark version read",
        ]),
    bind(
        Group::Issue,
        Command::Favorite,
        &["Shift+f"],
        "Add to favorites",
        ISSUE,
    )
    .or("Remove from favorites")
    .aka(&["star", "unstar", "pin", "bookmark"]),
    bind(
        Group::View,
        Command::Favorite,
        &["Shift+f"],
        "Add to favorites",
        PROJECT,
    )
    .or("Remove from favorites")
    .aka(&["star", "unstar", "pin", "bookmark"]),
    bind(
        Group::Issue,
        Command::CopyKey,
        &["Mod+."],
        "Copy issue ID",
        ISSUE,
    )
    .aka(&["copy key", "identifier", "number"]),
    bind(
        Group::Issue,
        Command::CopyLink,
        &["Mod+Shift+,"],
        "Copy issue link",
        ISSUE,
    )
    .aka(&["copy url", "share", "permalink"]),
    bind(
        Group::Issue,
        Command::CopyBranch,
        &["Mod+Shift+."],
        "Copy git branch",
        ISSUE,
    )
    .aka(&["branch name", "checkout", "git"]),
    bind(
        Group::Issue,
        Command::SetParent,
        &[],
        "Set parent issue",
        PAGE,
    )
    .aka(&["make sub-issue of", "change parent"]),
    bind(
        Group::Issue,
        Command::AddBlocker,
        &[],
        "Mark as blocked by",
        PAGE,
    )
    .aka(&["add blocker", "depends on"]),
    bind(
        Group::Issue,
        Command::AddBlocked,
        &[],
        "Mark as blocking",
        PAGE,
    )
    .aka(&["blocks"]),
    bind(
        Group::Issue,
        Command::AddRelated,
        &[],
        "Add related issue",
        PAGE,
    )
    .aka(&["relate to", "relation"]),
    bind(
        Group::Issue,
        Command::MarkDuplicate,
        &[],
        "Mark as duplicate",
        PAGE,
    )
    .aka(&["duplicate of"]),
    bind(
        Group::Issue,
        Command::Merge,
        &[],
        "Merge into another issue",
        PAGE,
    )
    .aka(&["combine"]),
    bind(Group::Issue, Command::AddLink, &[], "Add link", PAGE)
        .aka(&["attach url", "pull request"]),
    bind(Group::Issue, Command::OpenFile, &["o"], "Open file", PAGE).aka(&["attachment"]),
    bind(
        Group::Issue,
        Command::SetTeam,
        &[],
        "Move to another team",
        ISSUE,
    )
    .aka(&["change team", "transfer"]),
    bind(
        Group::Issue,
        Command::PushLeft,
        &["Shift+ArrowLeft"],
        "Move to left column",
        LIST,
    )
    .aka(&["previous column"]),
    bind(
        Group::Issue,
        Command::PushRight,
        &["Shift+ArrowRight"],
        "Move to right column",
        LIST,
    )
    .aka(&["next column"]),
    bind(
        Group::Issue,
        Command::Trash,
        &["Mod+Backspace"],
        "Move to trash",
        ISSUE,
    )
    .aka(&["delete", "remove", "archive", "trash"]),
    bind(
        Group::Create,
        Command::NewIssue,
        &["c"],
        "Create issue",
        EVERYWHERE,
    )
    .aka(&[
        "new issue",
        "add issue",
        "create ticket",
        "new task",
        "file bug",
        "report bug",
    ]),
    bind(
        Group::Create,
        Command::NewSubIssue,
        &["Mod+Shift+o"],
        "Create sub-issue",
        PAGE,
    )
    .aka(&["new sub-issue", "add child", "subtask"]),
    bind(
        Group::Navigate,
        Command::Leave,
        &["Escape"],
        "Back to list",
        BEYOND,
    )
    .aka(&["go back", "close"]),
    bind(
        Group::Navigate,
        Command::Inbox,
        &["g i", "Shift+i"],
        "Go to Inbox",
        EVERYWHERE,
    )
    .aka(&["inbox", "open inbox"]),
    bind(
        Group::Navigate,
        Command::MyIssues,
        &["g m"],
        "Go to My issues",
        EVERYWHERE,
    )
    .aka(&["my issues", "assigned to me"]),
    bind(
        Group::Navigate,
        Command::FromAgents,
        &["g r"],
        "Go to Agent activity",
        EVERYWHERE,
    )
    .aka(&["unread from agents", "agents", "review"]),
    bind(
        Group::Navigate,
        Command::AllTeams,
        &["g t"],
        "Go to All issues",
        EVERYWHERE,
    )
    .aka(&["all issues", "all teams", "everyone"]),
    bind(
        Group::Navigate,
        Command::Active,
        &["g a"],
        "Go to Active issues",
        EVERYWHERE,
    )
    .aka(&["active issues", "open issues", "current work"]),
    bind(
        Group::Navigate,
        Command::Backlog,
        &["g b"],
        "Go to Backlog",
        EVERYWHERE,
    )
    .aka(&["backlog", "later"]),
    bind(
        Group::Navigate,
        Command::AllIssues,
        &["g e"],
        "Show all issues",
        EVERYWHERE,
    )
    .aka(&[
        "all stages",
        "closed issues",
        "completed issues",
        "open and closed",
    ]),
    bind(
        Group::Navigate,
        Command::Projects,
        &["g p"],
        "Go to Projects",
        EVERYWHERE,
    )
    .aka(&["projects", "roadmap"]),
    bind(
        Group::Navigate,
        Command::Project,
        &["g o"],
        "Go to project",
        LIST,
    )
    .aka(&["open project"]),
    bind(
        Group::Navigate,
        Command::Project,
        &["g o"],
        "Go to project",
        PAGE,
    )
    .aka(&["open project"]),
    bind(
        Group::Navigate,
        Command::TrashPage,
        &["g x"],
        "Go to Trash",
        EVERYWHERE,
    )
    .aka(&["deleted issues", "restore issue"]),
    bind(
        Group::Navigate,
        Command::Settings,
        &["g s"],
        "Go to Settings",
        EVERYWHERE,
    )
    .aka(&["settings", "preferences", "configuration"]),
    bind(
        Group::List,
        Command::Filter,
        &["f", "Mod+f"],
        "Filter issues",
        LIST,
    )
    .aka(&["search list", "narrow"]),
    bind(Group::List, Command::Select, &["x"], "Select issue", LIST).aka(&["check", "deselect"]),
    bind(
        Group::List,
        Command::SelectAll,
        &["Mod+a"],
        "Select all issues",
        LIST,
    )
    .aka(&["check all"]),
    bind(
        Group::List,
        Command::ReadAll,
        &["Shift+u"],
        "Mark all as read",
        INBOX,
    )
    .aka(&["clear inbox", "read all"]),
    bind(
        Group::View,
        Command::SwitchLayout,
        &["Mod+b"],
        "Switch to board",
        LIST,
    )
    .or("Switch to list")
    .aka(&["kanban", "columns", "layout", "board view", "list view"]),
    bind(Group::View, Command::Undo, &["Mod+z"], "Undo", EVERYWHERE).aka(&["take back", "revert"]),
    bind(
        Group::View,
        Command::Palette,
        &["Mod+k", "/"],
        "Search or run a command",
        EVERYWHERE,
    )
    .aka(&["find", "command palette", "search"]),
    bind(
        Group::View,
        Command::Keys,
        &["?"],
        "Keyboard shortcuts",
        EVERYWHERE,
    )
    .aka(&["show keys", "help", "hotkeys", "bindings"]),
    bind(
        Group::View,
        Command::Dismiss,
        &["Escape"],
        "Clear selection and messages",
        ROWS,
    ),
    bind(
        Group::Account,
        Command::SignOut,
        &[],
        "Sign out",
        EVERYWHERE,
    )
    .aka(&["log out", "logout", "sign off"]),
];

const fn bind(
    group: Group,
    command: Command,
    keys: &'static [&'static str],
    title: &'static str,
    places: &'static [Place],
) -> Binding {
    Binding {
        command,
        group,
        keys,
        title,
        title_on: None,
        aliases: &[],
        repeats: false,
        places,
    }
}

/// Repeats while the key is held; the palette leaves these out.
const fn held(
    command: Command,
    keys: &'static [&'static str],
    title: &'static str,
    places: &'static [Place],
) -> Binding {
    Binding {
        repeats: true,
        ..bind(Group::List, command, keys, title, places)
    }
}
