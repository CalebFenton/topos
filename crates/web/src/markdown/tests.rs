use super::*;

fn html(text: &str) -> String {
    drawn(text, false)
}

fn drawn(text: &str, is_live: bool) -> String {
    #[component]
    fn Drawn(text: String, is_live: bool) -> Element {
        let page = Page {
            home: "https://topos.test".to_owned(),
            workspace: "acme".to_owned(),
            ontoggle: is_live.then(|| EventHandler::new(|_| {})),
            has_places: is_live,
        };
        rsx! {
            for part in draw(&text, &page) {
                {part}
            }
        }
    }
    let text = text.to_owned();
    let mut page = VirtualDom::new_with_props(Drawn, DrawnProps { text, is_live });
    page.rebuild_in_place();
    dioxus_ssr::render(&page)
}

#[test]
fn the_usual_parts_are_drawn() {
    let cases = [
        (
            "a **b** _c_ ~~d~~ `e<f>`",
            "<p>a <strong>b</strong> <em>c</em> <s>d</s> <code>e&#60;f&#62;</code></p>",
        ),
        ("- one\n- two", "<ul><li>one</li><li>two</li></ul>"),
        ("3. one", r#"<ol start="3"><li>one</li></ol>"#),
        ("one\ntwo", "<p>one<br/>two</p>"),
        ("> said", "<blockquote><p>said</p></blockquote>"),
    ];
    for (text, expected) in cases {
        assert_eq!(html(text), expected, "{text}");
    }
    let table = html("|a|b|\n|-|-:|\n|1|2|");
    assert!(
        table.contains(r#"<thead><tr><th class="">a</th><th class="right">b</th></tr></thead>"#),
        "{table}"
    );
    assert!(
        table.contains(r#"<tr><td class="">1</td><td class="right">2</td></tr>"#),
        "{table}"
    );
}

#[test]
fn a_live_text_says_where_its_blocks_begin_and_takes_ticks() {
    let text = "# ü\n\nWhy\n\n- [ ] one\n- two";
    let live = drawn(text, true);
    for (block, words) in [
        ("<h3 class", "# ü"),
        ("<p", "Why"),
        ("<ul", "- [ ]"),
        ("<li", "- two"),
    ] {
        let at = text.find(words).unwrap();
        let marked = live.match_indices(block).any(|(from, _)| {
            let tag = live[from..].split('>').next().unwrap();
            tag.contains(&format!("data-at={at}")) || tag.contains(&format!("data-at=\"{at}\""))
        });
        assert!(marked, "{block} at {at}: {live}");
    }
    assert!(!live.contains("disabled"), "{live}");
    assert!(html(text).contains("disabled"));
    assert!(!html(text).contains("data-at"));
}

#[test]
fn a_tick_changes_only_its_own_box() {
    let text = "- [ ] ü\n  1. [x] in\n\n`- [ ] code`\n\n    - [ ] code\n\n> * [X] said\n\n[ ] no";
    let ticked = |nth| toggled(text, nth);
    assert_eq!(ticked(0).unwrap(), text.replacen("[ ]", "[x]", 1));
    assert_eq!(ticked(1).unwrap(), text.replace("[x]", "[ ]"));
    assert_eq!(ticked(2).unwrap(), text.replace("[X]", "[ ]"));
    assert_eq!(ticked(3), None);
}

#[test]
fn html_in_the_text_is_shown_and_not_made() {
    for text in [
        "<script>alert(1)</script>",
        "a <img src=x onerror=alert(1)> b",
        "<!-- hidden -->",
        "<div style=\"position:fixed\">\n\nover the page</div>",
    ] {
        let html = html(text);
        for tag in ["<script", "<img", "<!-- h", "<div"] {
            assert!(!html.contains(tag), "{html}");
        }
        assert!(html.contains("&#60;"), "{html}");
    }
}

#[test]
fn only_three_schemes_make_a_live_link() {
    for url in [
        "javascript:alert(1)",
        "JaVaScRiPt:alert(1)",
        "java\u{1}script:alert(1)",
        "data:text/html,x",
        "//evil.test",
        "/logout",
        "vbscript:x",
    ] {
        let html = html(&format!("[words](<{url}>)"));
        assert_eq!(html, "<p>words</p>", "{url}");
    }
    assert_eq!(live(" ja\tva\nscript:x"), None);
    assert_eq!(
        live("\thttps://a.test/"),
        Some("https://a.test/".to_owned())
    );
    assert!(html("[w](mailto:a@b.test)").contains(r#"href="mailto:a@b.test""#));
}

#[test]
fn an_image_is_a_link_and_loads_nothing() {
    let html = html("![a chart](https://evil.test/pixel.png)");
    assert!(!html.contains("<img"), "{html}");
    assert!(
        html.contains(r#"href="https://evil.test/pixel.png""#),
        "{html}"
    );
    assert!(html.contains("Image: a chart</a>"), "{html}");
}

#[test]
fn a_file_of_topos_is_drawn_and_nothing_else_is() {
    let id = "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f10";
    let address = format!("/api/v1/files/{id}/content?workspace=acme");
    let picture = html(&format!("![the *crash* `x`](/files/{id})"));
    assert!(picture.contains(&format!(r#"<img src="{address}""#)));
    assert!(picture.contains(r#"alt="the crash x""#), "{picture}");
    let log = html(&format!("[run.log](/files/{id})"));
    assert!(log.contains(&format!(r#"href="{address}""#)), "{log}");
    for other in [
        format!("/files/{id}/../../account"),
        format!("//evil.test/files/{id}"),
        format!("https://evil.test/files/{id}"),
        "/files/x".to_owned(),
        "/api/v1/account".to_owned(),
    ] {
        let html = html(&format!("![x]({other})"));
        assert!(!html.contains("<img"), "{html}");
    }
    let linked = html(&format!("[![x](/files/{id})](https://b.test/)"));
    assert_eq!(linked.matches("<a ").count(), 1, "{linked}");
    assert!(linked.contains("<img"), "{linked}");
}

#[test]
fn an_image_in_a_link_makes_one_link() {
    let html = html("[![build](https://a.test/x.svg)](https://b.test/)");
    assert_eq!(html.matches("<a ").count(), 1, "{html}");
    assert!(html.contains(r#"href="https://b.test/""#), "{html}");
}

#[test]
fn text_nested_without_end_is_drawn_flat() {
    let rendered = html(&(">".repeat(50_000) + " deep"));
    assert_eq!(rendered.matches("<blockquote>").count(), DEEPEST);
    assert!(rendered.contains("deep"));
    html(&"[".repeat(50_000));
    html(&"*a_".repeat(20_000));
}
