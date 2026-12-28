use jiff::Timestamp;
use jiff::civil::Date;
use serde_json::json;
use strum::VariantArray as _;
use topos_api::filter::{Clock, Scope, Term, Test};
use topos_api::{
    Call, Category, Field, Filter, IssuePatch, Label, Name, Names, Problem, Ref, StatusId, TeamId,
    Times,
};

#[test]
fn times_change_only_with_the_category() {
    use Category::{Backlog, Canceled, Completed, Started, Unstarted};
    let earlier = [1, 2, 3].map(|second| Some(Timestamp::from_second(second).unwrap()));
    let [started_at, completed_at, canceled_at] = earlier;
    let now = Timestamp::from_second(100).unwrap();
    // Set all three timestamps simultaneously (impossible in production) to verify each keep/set/clear transition.
    let before = Times {
        started_at,
        completed_at,
        canceled_at,
    };
    let empty = Times::default();
    for &from in Category::VARIANTS {
        for &to in Category::VARIANTS {
            let from_full = before.moved(from, to, now);
            let from_empty = empty.moved(from, to, now);
            let (full, fresh) = match to {
                _ if from == to => (before, empty),
                Backlog | Unstarted => (empty, empty),
                Started => (
                    Times {
                        started_at,
                        ..empty
                    },
                    Times {
                        started_at: Some(now),
                        ..empty
                    },
                ),
                Completed => (
                    Times {
                        started_at,
                        completed_at: Some(now),
                        canceled_at: None,
                    },
                    Times {
                        completed_at: Some(now),
                        ..empty
                    },
                ),
                Canceled => (
                    Times {
                        started_at,
                        completed_at: None,
                        canceled_at: Some(now),
                    },
                    Times {
                        canceled_at: Some(now),
                        ..empty
                    },
                ),
            };
            assert_eq!((from_full, from_empty), (full, fresh), "{from:?} to {to:?}");
        }
    }
}

#[test]
fn a_null_is_a_value_or_an_error_and_never_dropped() {
    let patch: IssuePatch = serde_json::from_value(json!({ "assignee": null })).unwrap();
    assert_eq!(patch.assignee, Field(Some(None)));
    assert_eq!(patch.due_date, Field(None));
    assert_eq!(
        serde_json::to_value(&patch).unwrap(),
        json!({ "assignee": null })
    );
    assert!(serde_json::from_value::<IssuePatch>(json!({ "title": null })).is_err());
}

#[test]
fn a_path_holds_one_segment_for_each_name() {
    let call = Label::delete(&"a/b?c 100%".into());
    assert_eq!(call.path, "/labels/a%2Fb%3Fc%20100%25");
    let call =
        Call::<()>::get(["x"]).query(&json!({ "filter": "a&b=c", "limit": 5, "cursor": null }));
    assert_eq!(call.path, "/x?filter=a%26b%3Dc&limit=5");
}

#[test]
fn an_old_client_reads_new_words_and_new_fields() {
    let problem: Problem = serde_json::from_value(json!({
        "type": "/problems/teapot", "title": "t", "status": 418, "code": "teapot",
        "reason": "too_hot", "detail": "d", "handle": "left",
        "request_id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f10", "errors": [
            { "field": "x", "code": "too_steep", "message": "m", "angle": 90 }
        ]
    }))
    .unwrap();
    assert_eq!(problem.code, topos_api::Code::Unknown);
    assert_eq!(problem.reason, Some(topos_api::Reason::Unknown));
    assert_eq!(problem.more["handle"], "left");
}

#[test]
fn a_reference_that_reads_as_an_id_can_be_no_name() {
    for id in [
        "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
        "0193a1b2c3d47e5f8a6b7c8d9e0f1a2b",
    ] {
        assert!(Ref::from(id).id().is_some(), "{id}");
        assert!(Name::try_from(id).is_err(), "{id}");
    }
    assert_eq!(Ref::from("deadbeef").id(), None);
    assert!(Name::try_from("deadbeef").is_ok());
}

#[test]
fn an_issue_key_is_letters_and_ascii_digits() {
    let key = |text: &str| Ref::from(text).issue_key();
    assert_eq!(key("eng-12"), Some(("ENG".to_owned(), 12)));
    for wrong in [
        "ENG",
        "ENG-",
        "ENG-+5",
        "ENG-²",
        "ENG-٣",
        "ENG-1x",
        "ENG-99999999999",
    ] {
        assert_eq!(key(wrong), None, "{wrong}");
    }
}

fn parse(text: &str) -> Filter {
    let names = Names::default();
    let start = |day: Date| day.to_zoned(jiff::tz::TimeZone::UTC).unwrap().timestamp();
    let scope = Scope {
        names: &names,
        issue: &|_| None,
        clock: Clock {
            today: "2026-12-08".parse().unwrap(),
            day_start: &start,
        },
    };
    Filter::parse(text, &scope).unwrap()
}

#[test]
fn a_day_in_a_filter_is_the_whole_day() {
    let span = |text: &str| match &parse(text).terms[0].test {
        Test::Created(spans) => {
            let text = |at: Option<Timestamp>| at.map_or("-".to_owned(), |at| at.to_string());
            format!("{} {}", text(spans[0].from), text(spans[0].until))
        }
        other => panic!("{other:?}"),
    };
    let (start, end) = ("2026-12-08T00:00:00Z", "2026-12-09T00:00:00Z");
    assert_eq!(span("created:today"), format!("{start} {end}"));
    assert_eq!(span("created:>2026-12-08"), format!("{end} -"));
    assert_eq!(span("created:>=2026-12-08"), format!("{start} -"));
    assert_eq!(span("created:<2026-12-08"), format!("- {start}"));
    assert_eq!(span("created:<=2026-12-08"), format!("- {end}"));
    assert_eq!(
        span("created:-7d"),
        "2026-12-01T00:00:00Z 2026-12-02T00:00:00Z"
    );
    assert_eq!(
        span("created:>\"2026-12-08T15:04:05Z\""),
        "2026-12-08T15:04:05.000001Z -"
    );
}

#[test]
fn quotes_protect_what_has_a_meaning() {
    let words: Vec<_> = parse(r#"a "b c" -"x:y" "say \"hi\"" B"#)
        .terms
        .into_iter()
        .filter_map(|term| match term.test {
            Test::Title(text) => Some((term.negated, text)),
            Test::Trashed(which) if which == [false] => None,
            other => panic!("{other:?}"),
        })
        .collect();
    let plain = |text: &str| (false, text.to_owned());
    let expected = [
        plain("a"),
        plain("b c"),
        (true, "x:y".to_owned()),
        plain("say \"hi\""),
        plain("b"),
    ];
    assert_eq!(words, expected);
}

#[test]
fn or_binds_looser_than_a_space() {
    fn shape(filter: &Filter) -> String {
        let written = |term: &&Term| !matches!(term.test, Test::Trashed(_));
        let terms = filter.terms.iter().filter(written).map(|term| {
            let sign = if term.negated { "-" } else { "" };
            match &term.test {
                Test::Title(text) => format!("{sign}{text}"),
                Test::Any(any) => {
                    let any: Vec<_> = any.iter().map(shape).collect();
                    format!("{sign}[{}]", any.join(" | "))
                }
                other => panic!("{other:?}"),
            }
        });
        terms.collect::<Vec<_>>().join(" ")
    }
    for (text, expected) in [
        ("a b", "a b"),
        ("a or b c", "[a | b c]"),
        ("a (b OR c) d", "a [b | c] d"),
        ("-(a or -b)", "-[a | -b]"),
        ("((a) or b)", "[[a] | b]"),
        ("a and b", "a b"),
        ("a \"or\" \"and\" b", "a or and b"),
        ("order android f(x", "order android f(x"),
        ("\"main()\"", "main()"),
        ("(\")\")", "[)]"),
    ] {
        assert_eq!(shape(&parse(text)), expected, "{text}");
    }
}

#[test]
fn a_filter_goes_on_with_fields_and_then_with_their_values() {
    let statuses = ["Todo", "In Review", "In Progress"].map(|name| {
        json!({ "id": StatusId::new(), "name": name, "category": "started", "position": 0,
                "color": "#000000", "review": false })
    });
    let team = json!({ "id": TeamId::new(), "key": "ENG", "name": "Eng", "default_status": "Todo",
                       "statuses": statuses });
    let names: Names = serde_json::from_value(json!({ "teams": [team] })).unwrap();
    let texts = |text: &str| {
        let found = Filter::complete(text, &names).into_iter();
        found.map(|found| found.text).collect::<Vec<_>>()
    };
    assert_eq!(texts("sta"), ["status:"]);
    assert_eq!(texts("team:ENG -st")[0], "team:ENG -status:");
    assert_eq!(
        texts("status:in"),
        ["status:\"In Review\"", "status:\"In Progress\""]
    );
    let more = texts("login (status:Todo,\"In r");
    assert_eq!(more, ["login (status:Todo,\"In Review\""]);
    assert_eq!(texts("status:todo"), [""; 0]);
    assert_eq!(texts("xyzzy"), [""; 0]);
    assert!(texts("status:todo ").contains(&"status:todo team:".to_owned()));
}
