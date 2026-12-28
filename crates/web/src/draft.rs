use dioxus::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::platform;

/// Per-key draft persisted to `localStorage`. Each tab keeps its own copy in
/// memory; `beforeunload` warns if another tab overwrote the shared key.
#[derive(PartialEq)]
pub struct Draft<T: 'static> {
    name: Signal<String>,
    value: Signal<Option<T>>,
}

// Manual impls because `#[derive(Clone, Copy)]` would require `T: Copy`.
impl<T> Clone for Draft<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Draft<T> {}

pub fn use_draft<T: Serialize + DeserializeOwned + Clone + PartialEq + 'static>(
    name: impl FnOnce() -> String,
) -> Draft<T> {
    let name = use_signal(|| stored_name(&name()));
    let value = use_signal(|| stored(&name.peek()));
    let draft = Draft { name, value };
    use_kept(name, move || draft.is_some(), move || draft.peek());
    draft
}

pub fn stored_name(name: &str) -> String {
    format!("draft:{name}")
}

/// Holds what the person typed when the page goes away. `has` reads signals.
pub fn use_kept<T: Serialize + DeserializeOwned + PartialEq + 'static>(
    name: Signal<String>,
    has: impl Fn() -> bool + 'static,
    mine: impl Fn() -> Option<T> + Copy + 'static,
) {
    let warns = move |()| {
        let Some(mine) = mine() else {
            return false;
        };
        // Warn before unload if another tab overwrote this key in `localStorage`.
        let other = stored::<T>(&name.peek()).is_some_and(|stored| stored != mine);
        if !other {
            keep(&name.peek(), &mine);
        }
        other
    };
    platform::use_leave_warning(has, warns);
    // Persist on unmount (SPA navigation); another tab keeps its in-memory copy and warns on unload.
    use_drop(move || {
        if let Some(mine) = mine() {
            keep(&name.peek(), &mine);
        }
    });
}

pub fn stored<T: DeserializeOwned>(name: &str) -> Option<T> {
    // Discard drafts from incompatible schemas instead of failing.
    serde_json::from_str(&platform::stored(name)?).ok()
}

pub fn keep<T: Serialize>(name: &str, value: &T) {
    let text = serde_json::to_string(value).expect("a draft serializes to JSON");
    platform::store(name, &text);
}

/// Forgets the stored draft only if it is still `mine`, and not that of another tab.
pub fn forget<T: DeserializeOwned + PartialEq>(name: &str, mine: &T) {
    if stored::<T>(name).as_ref() == Some(mine) {
        platform::forget(name);
    }
}

impl<T: Serialize + DeserializeOwned + Clone + PartialEq + 'static> Draft<T> {
    pub fn get(self) -> Option<T> {
        self.value.read().clone()
    }

    pub fn peek(self) -> Option<T> {
        self.value.peek().clone()
    }

    pub fn is_some(self) -> bool {
        self.value.read().is_some()
    }

    pub fn set(mut self, value: T) {
        keep(&self.name.peek(), &value);
        self.value.set(Some(value));
    }

    pub fn clear(mut self) {
        if let Some(mine) = self.value.take() {
            forget(&self.name.peek(), &mine);
        }
    }
}
