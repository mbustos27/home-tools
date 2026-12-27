//! A small least-recently-used cache of decompressed clusters.

use std::collections::VecDeque;
use std::sync::Arc;

/// Counters for the cluster cache, for tests and diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStats {
    /// Reads served from the cache.
    pub hits: u64,
    /// Reads that had to decompress a cluster.
    pub misses: u64,
    /// Clusters dropped to stay within the limits.
    pub evictions: u64,
    /// Clusters held now.
    pub clusters: usize,
    /// Decompressed bytes held now.
    pub bytes: usize,
}

#[derive(Debug)]
pub(crate) struct ClusterCache {
    /// Most recent first.
    items: VecDeque<(u32, Arc<Vec<u8>>)>,
    max_clusters: usize,
    max_bytes: usize,
    stats: CacheStats,
}

impl ClusterCache {
    pub(crate) fn new(max_clusters: usize, max_bytes: usize) -> Self {
        ClusterCache { items: VecDeque::new(), max_clusters, max_bytes, stats: CacheStats::default() }
    }

    pub(crate) fn get(&mut self, cluster: u32) -> Option<Arc<Vec<u8>>> {
        match self.items.iter().position(|(c, _)| *c == cluster) {
            Some(i) => {
                self.stats.hits += 1;
                let item = self.items.remove(i)?;
                let data = Arc::clone(&item.1);
                self.items.push_front(item);
                Some(data)
            }
            None => {
                self.stats.misses += 1;
                None
            }
        }
    }

    /// Keep a successfully decompressed cluster. One that alone exceeds the
    /// byte limit is not kept.
    pub(crate) fn insert(&mut self, cluster: u32, data: Arc<Vec<u8>>) {
        if self.max_clusters == 0 || data.len() > self.max_bytes {
            return;
        }
        if self.items.iter().any(|(c, _)| *c == cluster) {
            return; // another thread got here first
        }
        while self.items.len() >= self.max_clusters || self.stats.bytes + data.len() > self.max_bytes {
            match self.items.pop_back() {
                Some((_, old)) => {
                    self.stats.bytes -= old.len();
                    self.stats.evictions += 1;
                }
                None => break,
            }
        }
        self.stats.bytes += data.len();
        self.items.push_front((cluster, data));
    }

    pub(crate) fn stats(&self) -> CacheStats {
        CacheStats { clusters: self.items.len(), ..self.stats }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_by_count_and_bytes() {
        let mut c = ClusterCache::new(2, 100);
        c.insert(1, Arc::new(vec![0; 10]));
        c.insert(2, Arc::new(vec![0; 10]));
        assert!(c.get(1).is_some()); // 1 is now most recent
        c.insert(3, Arc::new(vec![0; 10])); // evicts 2
        assert!(c.get(2).is_none());
        assert!(c.get(1).is_some());
        c.insert(4, Arc::new(vec![0; 95])); // bytes: evicts both
        let s = c.stats();
        assert_eq!((s.clusters, s.bytes, s.evictions), (1, 95, 3));
        c.insert(5, Arc::new(vec![0; 101])); // too big alone: not kept
        let s2 = c.stats();
        assert_eq!((s2.clusters, s2.bytes, s2.evictions), (1, 95, 3), "nothing evicted for it either");
        assert!(c.get(4).is_some() && c.get(5).is_none());
        assert_eq!((s.hits, s.misses), (2, 1));
    }
}
