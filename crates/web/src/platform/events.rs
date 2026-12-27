use std::pin::pin;
use std::rc::Rc;
use std::time::Duration;

use dioxus::prelude::*;
use futures_channel::oneshot;
use futures_util::future::select;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::closure::Closure;
use web_sys::{BeforeUnloadEvent, Element, EventTarget, KeyboardEvent};

use super::{HELD, pause, window};
use crate::keys::Press;

fn is_menu_open() -> bool {
    let page = window().document();
    page.is_some_and(|page| {
        let open = page.query_selector(":popover-open:not([popover=manual])");
        open.is_ok_and(|open| open.is_some())
    })
}

pub fn use_keys(handler: impl FnMut(Press) -> bool + 'static) {
    let handler = use_callback(handler);
    let listen = move |event: KeyboardEvent| {
        let target = event.target();
        let target = target.as_ref().and_then(|t| t.dyn_ref::<Element>());
        let within = |of: &str| {
            target.is_some_and(|target| target.closest(of).is_ok_and(|found| found.is_some()))
        };
        // Let focused interactive controls handle Enter/Space natively;
        // `tabindex="-1"` row buttons yield to list shortcuts.
        let presses = matches!(event.key().as_str(), "Enter" | " ")
            && within("a[href]:not([tabindex='-1']), button:not([tabindex='-1'])");
        // The browser closes an open menu with Escape; the page below keeps its place.
        let closes_menu = event.key() == "Escape" && is_menu_open();
        if presses || closes_menu || event.is_composing() || event.default_prevented() {
            return;
        }
        let mut modifiers = Modifiers::empty();
        modifiers.set(Modifiers::ALT, event.alt_key());
        modifiers.set(Modifiers::CONTROL, event.ctrl_key());
        modifiers.set(Modifiers::META, event.meta_key());
        modifiers.set(Modifiers::SHIFT, event.shift_key());
        let press = Press {
            key: event.key().parse().unwrap_or(Key::Unidentified),
            code: event.code().parse().unwrap_or(Code::Unidentified),
            modifiers,
            repeat: event.repeat(),
            typing: within(
                "input:not([type=checkbox]), textarea, select, dialog, [contenteditable]",
            ),
        };
        if handler.call(press) {
            event.prevent_default();
        }
    };
    use_hook(|| Rc::new(Listener::new("keydown", listen)));
}

/// Listens only while `has_work`, which reads signals, is true. `warns` then
/// decides at the moment of leaving.
pub fn use_leave_warning(
    has_work: impl FnMut() -> bool + 'static,
    warns: impl FnMut(()) -> bool + 'static,
) {
    let has_work = use_memo(has_work);
    let warns = use_callback(warns);
    let mut listener = use_signal(|| None);
    use_effect(move || {
        listener.set(has_work().then(|| {
            let listener = Listener::new("beforeunload", move |event: BeforeUnloadEvent| {
                if warns.call(()) {
                    event.prevent_default();
                }
            });
            (listener, Held::new())
        }));
    });
}

struct Held;

impl Held {
    fn new() -> Self {
        HELD.set(HELD.get() + 1);
        Self
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        HELD.set(HELD.get() - 1);
    }
}

/// Calls `handler` when the tab goes out of sight, the last moment before a phone may end it.
pub fn use_hidden(handler: impl FnMut(()) + 'static) {
    let handler = use_callback(handler);
    let listen = move |_: web_sys::Event| {
        if window().document().is_some_and(|page| page.hidden()) {
            handler.call(());
        }
    };
    use_hook(|| Rc::new(Listener::new("visibilitychange", listen)));
}

/// Calls `handler` when the browser loses the network.
pub fn use_offline(handler: impl FnMut(()) + 'static) {
    let handler = use_callback(handler);
    let listen = move |_: web_sys::Event| handler.call(());
    use_hook(|| Rc::new(Listener::new("offline", listen)));
}

/// Ends when the browser has the network again.
pub async fn online() {
    let (tell, told) = oneshot::channel();
    let mut tell = Some(tell);
    let _listener = Listener::new("online", move |_: web_sys::Event| {
        if let Some(tell) = tell.take() {
            _ = tell.send(());
        }
    });
    _ = told.await;
}

/// Pauses for `time`, or until the browser has the network again.
pub async fn pause_offline(time: Duration) {
    select(pin!(pause(time)), pin!(online())).await;
}

struct Listener {
    name: &'static str,
    closure: Closure<dyn FnMut(web_sys::Event)>,
}

impl Listener {
    fn new<E: wasm_bindgen::JsCast>(
        name: &'static str,
        mut handle: impl FnMut(E) + 'static,
    ) -> Self {
        let closure = Closure::new(move |event: web_sys::Event| handle(event.unchecked_into()));
        let target: EventTarget = window().into();
        target
            .add_event_listener_with_callback(name, closure.as_ref().unchecked_ref())
            .expect("a window takes listeners");
        Self { name, closure }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let target: EventTarget = window().into();
        let closure = self.closure.as_ref().unchecked_ref();
        _ = target.remove_event_listener_with_callback(self.name, closure);
    }
}
