use std::fmt;

use topos_api::{GroupBy, Layout, Names, View, ViewId};

use crate::Listing;

/// Query string of an issue list URL. When `listing` is `None`, `view`
/// supplies the listing; extra parameters override the view.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Address {
    pub view: Option<ViewId>,
    pub listing: Option<Listing>,
}

impl Address {
    pub fn of(listing: Listing) -> Self {
        Self {
            view: None,
            listing: Some(listing),
        }
    }

    pub fn filter(filter: &str) -> Self {
        Self::of(Listing {
            filter: filter.to_owned(),
            ..Listing::default()
        })
    }

    pub const fn saved(view: ViewId) -> Self {
        Self {
            view: Some(view),
            listing: None,
        }
    }

    pub fn view<'a>(&self, names: &'a Names) -> Option<&'a View> {
        let id = self.view?;
        names.views.iter().find(|view| view.id == id)
    }

    pub fn listing(&self, names: &Names) -> Listing {
        let saved = || self.view(names).map(Listing::from);
        self.listing.clone().or_else(saved).unwrap_or_default()
    }
}

// The router percent-decodes query strings once; `Display` double-encodes
// `%`, `&` and `#` in `filter` so they survive round-tripping.
impl From<&str> for Address {
    fn from(query: &str) -> Self {
        let mut address = Self::default();
        for pair in query.trim_start_matches('?').split('&') {
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            if name == "view" {
                address.view = value.parse().ok().map(ViewId);
                continue;
            }
            let mut listing = address.listing.take().unwrap_or_default();
            match name {
                "filter" => {
                    let value = value.replace("%26", "&").replace("%23", "#");
                    listing.filter = value.replace("%25", "%");
                }
                "sort" => listing.sort = named(value).unwrap_or(listing.sort),
                "group" => listing.group_by = named(value).unwrap_or(listing.group_by),
                "layout" => listing.layout = named(value).unwrap_or(listing.layout),
                _ => {}
            }
            address.listing = Some(listing);
        }
        address
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut pairs = Vec::new();
        if let Some(view) = self.view {
            pairs.push(format!("view={view}"));
        }
        if let Some(listing) = &self.listing {
            let usual = Listing::default();
            // Emit `filter=` even when empty so `From<&str>` sets `listing`
            // instead of falling back to `view`.
            if self.view.is_some() || !listing.filter.is_empty() {
                let filter = listing.filter.replace('%', "%2525");
                let filter = filter.replace('&', "%2526").replace('#', "%2523");
                pairs.push(format!("filter={filter}"));
            }
            if listing.group_by != GroupBy::default() {
                pairs.push(format!("group={}", name(&listing.group_by)));
            }
            if listing.sort != usual.sort {
                pairs.push(format!("sort={}", name(&listing.sort)));
            }
            if listing.layout != Layout::default() {
                pairs.push(format!("layout={}", name(&listing.layout)));
            }
        }
        f.write_str(&pairs.join("&"))
    }
}

fn named<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(name.into()).ok()
}

fn name(value: &impl serde::Serialize) -> String {
    let name = serde_json::to_value(value).unwrap_or_default();
    name.as_str().unwrap_or_default().to_owned()
}
