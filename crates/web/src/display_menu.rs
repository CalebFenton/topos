use dioxus::prelude::*;
use topos_api::replica::Listing;
use topos_api::{GroupBy, Layout, Sort, View};

use crate::issue_list::Screen;
use crate::views::ViewActions;

const LAYOUTS: [(Layout, &str); 2] = [(Layout::List, "List"), (Layout::Board, "Board")];
const GROUPINGS: [(GroupBy, &str); 3] = [
    (GroupBy::Status, "Status"),
    (GroupBy::Workflow, "Workflow order"),
    (GroupBy::None, "No grouping"),
];
const SORTS: [(Sort, &str); 14] = [
    (Sort::Priority, "Priority"),
    (Sort::PriorityDown, "Priority, lowest first"),
    (Sort::Rank, "Manual"),
    (Sort::RankDown, "Manual, reversed"),
    (Sort::CreatedDown, "Newest"),
    (Sort::Created, "Oldest"),
    (Sort::UpdatedDown, "Recently updated"),
    (Sort::Updated, "Least recently updated"),
    (Sort::Due, "Due date"),
    (Sort::DueDown, "Due date, latest first"),
    (Sort::EstimateDown, "Estimate, largest first"),
    (Sort::Estimate, "Estimate, smallest first"),
    (Sort::CompletedDown, "Recently completed"),
    (Sort::Completed, "Least recently completed"),
];

#[component]
pub fn DisplayMenu(screen: Screen, view: Option<View>, listing: Listing) -> Element {
    let show = move |change: &dyn Fn(&mut Listing)| {
        let mut listing = screen.listing();
        change(&mut listing);
        screen.show(listing);
    };
    rsx! {
        button { popovertarget: "options", title: "Layout, grouping and order", "Display" }
        div { id: "options", class: "popover", popover: "auto",
            fieldset {
                legend { "Layout" }
                for (layout, name) in LAYOUTS {
                    RadioChoice {
                        group: "layout",
                        name,
                        chosen: listing.layout == layout,
                        onchoose: move |()| show(&|to| to.layout = layout),
                    }
                }
            }
            if listing.layout == Layout::List {
                fieldset {
                    legend { "Grouping" }
                    for (group_by, name) in GROUPINGS {
                        RadioChoice {
                            group: "group",
                            name,
                            chosen: listing.group_by == group_by,
                            onchoose: move |()| show(&|to| to.group_by = group_by),
                        }
                    }
                }
            }
            fieldset {
                legend { "Sort" }
                for (sort , name) in SORTS {
                    RadioChoice {
                        group: "sort",
                        name,
                        chosen: listing.sort == sort,
                        onchoose: move |()| show(&|to| to.sort = sort),
                    }
                }
            }
            ViewActions { screen, view }
        }
    }
}

#[component]
pub fn RadioChoice(
    group: &'static str,
    name: &'static str,
    chosen: bool,
    onchoose: EventHandler,
) -> Element {
    rsx! {
        label {
            input {
                r#type: "radio",
                name: group,
                checked: chosen,
                onchange: move |_| onchoose.call(()),
            }
            "{name}"
        }
    }
}
