use topos_api::replica::Listing;
use topos_api::{Category, Color, MatchedIn, Place};

use super::*;

fn list(text: &str) -> List {
    let mut list = List::default();
    for name in text.split_whitespace() {
        if name == "|" {
            list.rows.push(Row::Heading(list.groups.len()));
            list.groups.push(Group {
                name: String::new(),
                category: Category::Backlog,
                color: Color(String::new()),
                count: 0,
                start: list.rows.len() - 1,
            });
        } else {
            list.rows.push(Row::Issue(issue(name)));
            if let Some(group) = list.groups.last_mut() {
                group.count += 1;
            }
        }
    }
    list
}

fn board(text: &str) -> List {
    let mut board = List {
        listing: Listing {
            layout: Layout::Board,
            ..Listing::default()
        },
        ..List::default()
    };
    for (number, column) in text.split('|').enumerate() {
        let start = board.rows.len();
        let names = column.split_whitespace();
        board.rows.extend(names.map(|name| Row::Issue(issue(name))));
        board.groups.push(Group {
            name: number.to_string(),
            category: Category::Backlog,
            color: Color(String::new()),
            count: board.rows.len() - start,
            start,
        });
    }
    board
}

fn issue(name: &str) -> IssueId {
    let number = name.bytes().fold(0, |n, byte| n * 256 + u128::from(byte));
    IssueId(uuid::Uuid::from_u128(number))
}

fn browse(text: &str, current: &str) -> Browse {
    on(list(text), current)
}

fn on(list: List, current: &str) -> Browse {
    let mut browse = Browse::default();
    browse.set_row_height(10.0);
    browse.resized(50.0);
    browse.show(list, false);
    browse.go_to(issue(current));
    browse
}

fn assert_current(browse: &Browse, name: &str) {
    assert_eq!(browse.current(), Some(issue(name)), "expected {name}");
}

#[test]
fn steps_pass_over_headings_and_stop_at_the_ends() {
    let mut browse = browse("| a b | c", "b");
    browse.step(1);
    assert_current(&browse, "c");
    browse.step(1);
    assert_current(&browse, "c");
    browse.step(-1);
    assert_current(&browse, "b");
    browse.step(-5);
    assert_current(&browse, "a");
    browse.jump(true);
    assert_current(&browse, "c");
    browse.jump(false);
    assert_current(&browse, "a");
}

#[test]
fn the_first_key_press_takes_the_first_issue() {
    let mut browse = Browse::default();
    browse.set_row_height(10.0);
    browse.step(1);
    assert_eq!(browse.current(), None);
    browse.show(list("| a b"), false);
    browse.step(1);
    assert_current(&browse, "a");
}

#[test]
fn a_change_by_someone_else_never_makes_another_issue_current() {
    let mut browse = browse("| a b c | d", "b");
    browse.show(list("| c a | b d"), false);
    assert_current(&browse, "b");
    browse.show(list("| c a | d"), false);
    assert_eq!(browse.current(), None);
    browse.step(1);
    assert_current(&browse, "d");
}

#[test]
fn after_an_issue_left_both_directions_go_on_from_its_place() {
    for (by, next) in [(1, "c"), (-1, "a")] {
        let mut browse = browse("a b c d", "b");
        browse.show(list("a c d"), false);
        browse.step(by);
        assert_current(&browse, next);
    }
}

#[test]
fn an_own_change_goes_on_with_the_next_issue_or_follows() {
    let mut stays = browse("| a b c | d", "b");
    let mut follows = stays.clone();
    for browse in [&mut stays, &mut follows] {
        browse.changed(&[issue("b")]);
    }
    stays.show(list("| a c | b d"), false);
    assert_current(&stays, "c");
    follows.show(list("| a c | b d"), true);
    assert_current(&follows, "b");
}

#[test]
fn an_own_change_that_moves_nothing_keeps_the_issue() {
    let mut browse = browse("| a b c", "b");
    browse.changed(&[issue("b")]);
    browse.show(list("| a b c"), false);
    assert_current(&browse, "b");
}

#[test]
fn an_own_change_of_the_last_issue_goes_to_the_one_before() {
    let mut browse = browse("a b", "b");
    browse.changed(&[issue("b")]);
    browse.show(list("b a"), false);
    assert_current(&browse, "a");
}

#[test]
fn rows_that_arrive_above_do_not_move_what_is_on_the_screen() {
    let mut browse = browse("a b c d e f g h i j k l", "d");
    browse.scrolled(0, 20.0);
    browse.show(list("x y a b c d e f g h i j k l"), false);
    assert_eq!(browse.take_scroll(0), Some(40.0));
    // First visible row (`c`) jumps away; median of the rest keeps the viewport anchored.
    browse.show(list("x y a b d e f g h i j k l c"), false);
    assert_eq!(browse.take_scroll(0), Some(30.0));
}

#[test]
fn at_the_top_of_the_list_a_new_first_issue_is_seen() {
    let mut browse = browse("a b c d e f g h", "a");
    browse.show(list("x a b c d e f g h"), false);
    assert_eq!(browse.take_scroll(0), None);
    assert_current(&browse, "a");
}

#[test]
fn the_current_row_stays_on_the_screen_with_one_more_beside_it() {
    let mut browse = browse("| a b c d e f g h i j", "a");
    browse.step(3);
    assert_eq!(browse.take_scroll(0), Some(10.0));
    browse.step(-3);
    assert_eq!(browse.take_scroll(0), Some(0.0));
}

#[test]
fn only_the_rows_near_the_screen_are_drawn() {
    let names: Vec<_> = (0..1000).map(|n| format!("i{n}")).collect();
    let browse = browse(&names.join(" "), "i0");
    browse.scrolled(0, 5000.0);
    assert_eq!(browse.window(0), 500 - BEYOND..506 + BEYOND);
    browse.scrolled(0, 9950.0);
    assert_eq!(browse.window(0).end, 1000);
}

#[test]
fn a_scroll_draws_again_only_when_a_row_or_the_heading_changes() {
    let names: Vec<_> = (0..1000).map(|n| format!("i{n}")).collect();
    let long = browse(&names.join(" "), "i0");
    assert!(long.scrolled(0, 5000.0));
    assert!(!long.scrolled(0, 5009.0));
    assert!(long.scrolled(0, 5010.0));
    assert!(!long.scrolled(1, 5000.0), "there is no such column");
    // Every row of a short list is drawn, and still the heading above changes.
    let short = browse("| a b c | d e f", "a");
    assert!(short.scrolled(0, 25.0));
    assert!(!short.scrolled(0, 29.0));
    assert!(short.scrolled(0, 40.0));
}

#[test]
fn the_heading_of_the_group_on_screen_stays_in_view() {
    let browse = browse("| a b c | d e f", "a");
    assert_eq!(browse.group_above(), None);
    browse.scrolled(0, 25.0);
    assert_eq!(browse.group_above().map(|group| group.start), Some(0));
    browse.scrolled(0, 40.0);
    assert_eq!(browse.group_above(), None);
    browse.scrolled(0, 55.0);
    assert_eq!(browse.group_above().map(|group| group.start), Some(4));
}

#[test]
fn a_column_keeps_a_key_inside_and_another_key_goes_across() {
    let mut browse = on(board("a b c | | d e"), "b");
    browse.step(5);
    assert_current(&browse, "c");
    browse.step_across(true);
    assert_current(&browse, "e");
    browse.step_across(true);
    assert_current(&browse, "e");
    browse.jump(false);
    assert_current(&browse, "d");
    browse.step_across(false);
    assert_current(&browse, "a");
}

#[test]
fn each_column_scrolls_alone_and_goes_across_at_one_height() {
    let mut browse = on(board("a b c d e f g h i j | k l m n"), "a");
    browse.step(7);
    assert_eq!(browse.take_scroll(0), Some(40.0));
    assert_eq!(browse.take_scroll(1), Some(0.0));
    browse.step_across(true);
    assert_current(&browse, "n");
    browse.show(board("x a b c d e f g h i j | k l m n"), false);
    assert_eq!(browse.take_scroll(0), Some(50.0));
    assert_eq!(browse.take_scroll(1), None);
    assert_current(&browse, "n");
    assert_eq!(browse.window(1), 11..15);
}

#[test]
fn a_card_that_the_person_moved_is_followed_to_its_column() {
    let mut browse = on(board("a b c | d"), "b");
    browse.moved(&[issue("b")], issue("b"));
    browse.show(board("a c | b d"), false);
    assert_current(&browse, "b");
    assert_eq!(browse.pane(), 1);
    browse.changed(&[issue("b")]);
    browse.show(board("a b c | d"), false);
    assert_current(&browse, "d");
}

#[test]
fn a_column_that_goes_away_takes_no_other_ones_place() {
    let mut browse = on(board("a | b | c d"), "d");
    let mut fewer = board("| | c d");
    fewer.groups.remove(0);
    browse.show(fewer, false);
    assert_current(&browse, "d");
    assert_eq!(browse.pane(), 1);
}

#[test]
fn keys_act_on_the_selection_or_else_on_the_current_issue() {
    let mut browse = browse("| a b c | d", "b");
    assert_eq!(browse.targets(), [issue("b")]);
    browse.extend(1);
    browse.extend(1);
    assert_eq!(browse.targets(), ["b", "c", "d"].map(issue));
    browse.extend(-1);
    assert_eq!(browse.targets(), ["b", "c"].map(issue));
    browse.toggle(issue("a"));
    assert_eq!(browse.targets(), ["a", "b", "c"].map(issue));
    browse.show(list("| a c | d"), false);
    assert_eq!(browse.targets(), ["a", "c"].map(issue));
    browse.select_all();
    assert_eq!(browse.targets().len(), 3);
    assert!(browse.select_none());
    assert_eq!(browse.targets(), [issue("c")]);
}

#[test]
fn after_a_change_of_many_the_next_untouched_issue_is_current() {
    let mut browse = browse("| a b c d | e", "a");
    browse.changed(&["a", "b", "c"].map(issue));
    browse.show(list("| d | a b c e"), false);
    assert_current(&browse, "d");
}

#[test]
fn another_list_starts_on_top_or_at_the_current_issue() {
    let mut browse = browse("a b c d e f g h i j", "i");
    browse.scrolled(0, 50.0);
    browse.toggle(issue("a"));
    let other = |text| List {
        listing: Listing {
            filter: "other".to_owned(),
            ..Listing::default()
        },
        ..list(text)
    };
    let mut without = browse.clone();
    browse.show(other("b c d e f g h i j"), false);
    assert_current(&browse, "i");
    assert_eq!(browse.take_scroll(0), Some(40.0));
    assert!(browse.selected().is_empty());
    without.show(other("b c d e f g h"), false);
    assert_eq!(without.current(), None);
    assert_eq!(without.take_scroll(0), Some(0.0));
    without.step(1);
    assert_current(&without, "b");
}

#[test]
fn a_dropped_issue_goes_beside_a_neighbor_in_the_group_above_the_line() {
    let list = browse("| a b | c", "a");
    let at = |height: f64, moving: &str| {
        let row = list.row_at(0, height).unwrap();
        list.slot(0, row, &[issue(moving)])
    };
    let after = |name: &str| Some(Place::After(Some(issue(name))));
    let before = |name: &str| Some(Place::Before(Some(issue(name))));
    assert_eq!(at(0.0, "c"), (Some(0), before("a")));
    assert_eq!(at(18.0, "c"), (Some(0), after("a")));
    assert_eq!(at(31.0, "c"), (Some(0), after("b")));
    assert_eq!(at(39.0, "a"), (Some(1), before("c")));
    assert_eq!(at(900.0, "a"), (Some(1), after("c")));
    assert_eq!(at(18.0, "a"), (Some(0), before("b")));
    assert_eq!(at(900.0, "c"), (Some(1), None));
}

#[test]
fn a_card_goes_into_an_empty_column_beside_nothing() {
    let board = on(board("a b | "), "a");
    assert_eq!(board.row_at(1, 50.0), Some(2));
    assert_eq!(board.slot(1, 2, &[issue("a")]), (Some(1), None));
    let last = board.row_at(0, 900.0).unwrap();
    let after = Place::After(Some(issue("b")));
    assert_eq!(board.slot(0, last, &[issue("a")]), (Some(0), Some(after)));
}

#[test]
fn a_step_in_the_manual_order_stays_in_the_group() {
    let mut list = browse("| a b c d | e", "b");
    assert_eq!(list.nudge(false), Some(Place::Before(Some(issue("a")))));
    assert_eq!(list.nudge(true), Some(Place::After(Some(issue("c")))));
    list.extend(1);
    assert_eq!(list.nudge(true), Some(Place::After(Some(issue("d")))));
    assert_eq!(list.nudge(false), Some(Place::Before(Some(issue("a")))));
    list.select_none();
    list.go_to(issue("d"));
    assert_eq!(list.nudge(true), None);
}

fn found(name: &str) -> SearchResult {
    SearchResult {
        id: issue(name),
        key: String::new(),
        title: String::new(),
        status: String::new(),
        category: Category::Backlog,
        matched_in: MatchedIn::Semantic,
        comment: None,
        similarity: None,
        snippet: None,
    }
}

#[test]
fn the_keys_reach_what_a_search_added_but_a_change_of_all_does_not() {
    for (own, last) in [("a b", "b"), ("| a b", "b"), ("| a | b", "b")] {
        let mut list = list(own);
        let added = ["x", "y"].map(found);
        text_matches::add(&mut list, &added);
        let mut browse = on(list, last);
        browse.found = added.to_vec();
        assert_eq!(browse.count(), 2, "{own}");
        assert_eq!(browse.nudge(true), None, "{own}");
        let end = browse.row_at(0, 900.0).unwrap();
        let after = Place::After(Some(issue("b")));
        assert_eq!(browse.slot(0, end, &[issue("a")]).1, Some(after), "{own}");
        browse.step(1);
        assert_current(&browse, "x");
        assert_eq!(browse.nudge(true), None, "{own}");
        browse.select_all();
        assert_eq!(browse.targets(), ["a", "b"].map(issue), "{own}");
    }
}
