use dioxus::prelude::*;

use crate::platform;

/// A modal dialog, open as long as it is mounted. The browser keeps the focus in it, and gives the
/// focus back to what had it before.
#[component]
pub fn Dialog(
    class: &'static str,
    #[props(default)] style: String,
    label: String,
    /// A click beside it closes it, for a dialog that holds nothing to lose.
    #[props(default)]
    closes_outside: bool,
    onclose: EventHandler,
    children: Element,
) -> Element {
    let mut open = use_signal(|| None::<platform::OpenDialog>);
    use_drop(move || {
        if let Some(open) = open.take() {
            open.close();
        }
    });
    rsx! {
        dialog {
            class,
            style,
            "aria-label": label,
            onmounted: move |event| open.set(platform::OpenDialog::show(&event.data())),
            // One dialog can stand in another, and each event is of the inner one alone.
            oncancel: move |event| {
                event.stop_propagation();
                event.prevent_default();
                onclose.call(());
            },
            onclick: move |event| {
                event.stop_propagation();
                if closes_outside {
                    onclose.call(());
                }
            },
            if closes_outside {
                div { onclick: move |event| event.stop_propagation(), {children} }
            } else {
                {children}
            }
        }
    }
}
