use crate::files::{Entry, SortOrder};
use std::collections::VecDeque;

const FOLDERS: usize = 24;
const ROWS: usize = 80_000;

struct Listing {
    uri: String,
    order: SortOrder,
    entries: Vec<Entry>,
}

#[derive(Default)]
pub(super) struct FolderCache(VecDeque<Listing>);

impl FolderCache {
    pub(super) fn get(&mut self, uri: &str, order: SortOrder) -> Option<Vec<Entry>> {
        let index = self
            .0
            .iter()
            .position(|item| item.uri == uri && item.order == order)?;
        let item = self.0.remove(index)?;
        let entries = item.entries.clone();
        self.0.push_front(item);
        Some(entries)
    }

    pub(super) fn remove(&mut self, uri: &str) {
        self.0.retain(|item| item.uri != uri);
    }

    pub(super) fn put(&mut self, uri: String, order: SortOrder, entries: &[Entry]) {
        self.remove(&uri);
        if entries.len() > ROWS {
            return;
        }
        self.0.push_front(Listing {
            uri,
            order,
            entries: entries.to_vec(),
        });
        let mut total = 0;
        let keep = self
            .0
            .iter()
            .take(FOLDERS)
            .take_while(|item| {
                total += item.entries.len();
                total <= ROWS
            })
            .count();
        self.0.truncate(keep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_keeps_recent_listings_and_respects_sort_order() {
        let mut cache = FolderCache::default();
        let order = SortOrder::default();
        for i in 0..FOLDERS {
            cache.put(format!("file:///{i}"), order, &[]);
        }
        assert!(cache.get("file:///0", order).is_some());
        assert!(
            cache
                .get(
                    "file:///0",
                    SortOrder {
                        descending: true,
                        ..order
                    }
                )
                .is_none()
        );
        cache.put("file:///latest".into(), order, &[]);
        assert!(cache.get("file:///0", order).is_some());
        assert!(cache.get("file:///1", order).is_none());
    }
}
