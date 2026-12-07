//! The cards the user has hidden, until new activity brings them back.

use serde::{Deserialize, Serialize};

use crate::{SourceKind, TaskItem};

pub const HIDDEN_FILE: &str = "hidden-cards.json";

/// The card an address belongs to: the merge request or issue, without the anchor.
pub(crate) fn card_url(url: &str) -> &str {
    url.split_once('#').map_or(url, |(page, _)| page)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HiddenCard {
    pub source: SourceKind,
    pub url: String,
    pub hidden_at: u64,
}

impl HiddenCard {
    pub fn has(&self, item: &TaskItem) -> bool {
        item.source == self.source && card_url(&item.url) == self.url
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Hidden {
    pub cards: Vec<HiddenCard>,
}

impl Hidden {
    pub fn contains(&self, source: SourceKind, url: &str) -> bool {
        self.cards
            .iter()
            .any(|card| card.source == source && card.url == url)
    }

    /// Hiding again moves the time.
    pub fn hide(&mut self, source: SourceKind, url: &str, now: u64) {
        self.unhide(source, url);
        self.cards.push(HiddenCard {
            source,
            url: url.to_owned(),
            hidden_at: now,
        });
    }

    pub fn unhide(&mut self, source: SourceKind, url: &str) {
        self.cards
            .retain(|card| card.source != source || card.url != url);
    }
}
