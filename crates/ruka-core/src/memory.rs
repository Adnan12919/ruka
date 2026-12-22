//! Single canonical owner for host RAM budget detection and zero-alloc LRU eviction math.

use std::sync::OnceLock;

/// Minimum decoded-page memory budget (128 MiB — safe on low-RAM mobile/tablet devices).
pub const MIN_CACHE_BUDGET_BYTES: u64 = 128 * 1024 * 1024;
/// Default fallback decoded-page memory budget (1.0 GiB).
pub const DEFAULT_CACHE_BUDGET_BYTES: u64 = 1024 * 1024 * 1024;
/// Maximum decoded-page memory budget (3.0 GiB).
pub const MAX_CACHE_BUDGET_BYTES: u64 = 3 * 1024 * 1024 * 1024;

/// Parse `MemTotal:` from Linux `/proc/meminfo` text (in KiB) into bytes.
pub fn parse_meminfo_total_bytes(meminfo: &str) -> Option<u64> {
    for line in meminfo.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kib_str = rest.split_whitespace().next()?;
            let kib: u64 = kib_str.parse().ok()?;
            return kib.checked_mul(1024);
        }
    }
    None
}

/// Compute an adaptive decoded-page cache budget (25% of host RAM, clamped 128 MiB–3.0 GiB).
pub fn budget_from_host_ram(host_ram_bytes: Option<u64>) -> u64 {
    let Some(total) = host_ram_bytes else {
        return DEFAULT_CACHE_BUDGET_BYTES;
    };
    (total / 4).clamp(MIN_CACHE_BUDGET_BYTES, MAX_CACHE_BUDGET_BYTES)
}

/// Cached host memory budget (queried at most once per process; zero I/O on render/scroll).
pub fn system_memory_budget() -> u64 {
    static BUDGET: OnceLock<u64> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        #[cfg(target_os = "linux")]
        let host = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|s| parse_meminfo_total_bytes(&s));
        #[cfg(not(target_os = "linux"))]
        let host: Option<u64> = None;
        budget_from_host_ram(host)
    })
}

/// Split a total decoded-page budget into `(resident, volatile)` GPU cache tiers.
pub const fn gpu_budget_tiers(total_budget: u64) -> (u64, u64) {
    let resident = total_budget / 2;
    let volatile = total_budget / 4;
    (resident, volatile)
}

/// Plan which cached page indices to evict so total bytes stay within `budget`,
/// never evicting pages inside the inclusive `[keep_lo, keep_hi]` window.
/// Allocates nothing when `total_bytes <= budget` (steady state).
pub fn plan_eviction_with_keep(
    entries: &[(usize, u64)],
    center: usize,
    keep_lo: usize,
    keep_hi: usize,
    budget: u64,
) -> Vec<usize> {
    let total: u64 = entries.iter().map(|&(_, b)| b).sum();
    if total <= budget {
        return Vec::new();
    }

    let mut candidates: Vec<(usize, u64)> = entries
        .iter()
        .copied()
        .filter(|&(idx, _)| idx < keep_lo || idx > keep_hi)
        .collect();
    // Evict farthest pages from `center` first.
    candidates.sort_by_key(|&(idx, _)| std::cmp::Reverse(idx.abs_diff(center)));

    let mut remaining = total;
    let mut evict = Vec::new();
    for (idx, bytes) in candidates {
        if remaining <= budget {
            break;
        }
        evict.push(idx);
        remaining = remaining.saturating_sub(bytes);
    }
    evict
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_meminfo_and_clamps_budget() {
        let sample = "MemTotal:       16384000 kB\nMemFree:         4000000 kB\n";
        let bytes = parse_meminfo_total_bytes(sample);
        assert_eq!(bytes, Some(16_384_000 * 1024));
        assert_eq!(budget_from_host_ram(None), DEFAULT_CACHE_BUDGET_BYTES);
        assert_eq!(budget_from_host_ram(Some(100)), MIN_CACHE_BUDGET_BYTES);
        assert_eq!(
            budget_from_host_ram(Some(64 * 1024 * 1024 * 1024)),
            MAX_CACHE_BUDGET_BYTES
        );
    }

    #[test]
    fn scalar_eviction_allocates_nothing_under_budget_and_protects_keep_window() {
        let pages = vec![(0, 100), (1, 100), (2, 100), (3, 100), (4, 100)];
        assert!(plan_eviction_with_keep(&pages, 2, 1, 3, 500).is_empty());

        let evict = plan_eviction_with_keep(&pages, 2, 1, 3, 300);
        assert_eq!(evict.len(), 2);
        assert!(evict.contains(&0));
        assert!(evict.contains(&4));
        assert!(!evict.contains(&1));
        assert!(!evict.contains(&2));
        assert!(!evict.contains(&3));
    }
}
