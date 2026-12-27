use std::rc::Rc;

use dioxus::html::FileData;
use dioxus::prelude::*;
use topos_api::{ClientError, File, FileName};

use crate::call::Calls;
use crate::platform;

/// Shares `calls` with its `TextBox` so `calls.busy()` blocks saving during uploads.
#[derive(Clone, Copy, PartialEq)]
pub struct Attaching {
    calls: Calls,
    field: Signal<Option<Rc<MountedData>>>,
    busy: Signal<bool>,
}

pub fn use_attaching(calls: Calls) -> Attaching {
    Attaching {
        calls,
        field: use_signal(|| None),
        busy: use_signal(|| false),
    }
}

impl Attaching {
    pub fn write_to(mut self, field: Rc<MountedData>) {
        self.field.set(Some(field));
    }

    pub fn is_busy(self) -> bool {
        *self.busy.read()
    }

    pub fn take(mut self, files: Vec<FileData>) {
        spawn(async move {
            self.busy.set(true);
            for file in files {
                match upload(&file, self.calls).await {
                    Ok(uploaded) => {
                        if let Some(field) = &*self.field.peek() {
                            platform::type_into(field, &format!("{}\n", uploaded.markdown));
                        }
                    }
                    Err(why) => {
                        let why = format!("Could not attach {}: {why}", file.name());
                        self.calls.fail(why);
                        break;
                    }
                }
            }
            self.busy.set(false);
        });
    }
}

async fn upload(file: &FileData, calls: Calls) -> Result<File, String> {
    if file.size() > File::MOST {
        return Err(format!(
            "File exceeds the {} MB limit.",
            File::MOST / 1_000_000
        ));
    }
    let name = FileName::try_from(file.name())?;
    // Dropped directories appear as unreadable files here.
    let bytes = file.read_bytes().await.map_err(|error| error.to_string())?;
    let uploaded = calls.ask(File::upload(name, bytes)).await;
    uploaded.map_err(|error: ClientError| error.to_string())
}

#[component]
pub fn AttachButton(attaching: Attaching) -> Element {
    let mut chooser = use_signal(|| None::<Rc<MountedData>>);
    rsx! {
        input {
            r#type: "file",
            multiple: true,
            hidden: true,
            "aria-label": "Attach files",
            onmounted: move |event| chooser.set(Some(event.data())),
            onchange: move |event| attaching.take(event.files()),
        }
        button {
            r#type: "button",
            class: "quiet",
            title: "Paste an image or drop files here",
            disabled: attaching.is_busy(),
            onclick: move |_| {
                if let Some(chooser) = &*chooser.peek() {
                    platform::click(chooser);
                }
            },
            if attaching.is_busy() {
                "Attaching…"
            } else {
                "Attach"
            }
        }
    }
}
