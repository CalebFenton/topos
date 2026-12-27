use dioxus::prelude::*;

/// `children` say what the deletion does, and mount when it is asked.
#[component]
pub fn Delete(what: String, ondelete: EventHandler, children: Element) -> Element {
    let mut asked = use_signal(|| false);
    rsx! {
        if asked() {
            span { class: "ask", role: "group", "aria-label": "Delete {what}",
                {children}
                button {
                    r#type: "button",
                    onclick: move |_| {
                        asked.set(false);
                        ondelete.call(());
                    },
                    "Delete"
                }
                button {
                    r#type: "button",
                    class: "quiet",
                    onmounted: move |event| async move {
                        _ = event.set_focus(true).await;
                    },
                    onclick: move |_| asked.set(false),
                    "Cancel"
                }
            }
        } else {
            button {
                r#type: "button",
                class: "quiet",
                "aria-label": "Delete {what}",
                onclick: move |_| asked.set(true),
                "Delete"
            }
        }
    }
}
