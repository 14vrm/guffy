//! Constrain only the cache of unused mip levels. Active handles and pending
//! submissions retain ownership even when the host runs out of headroom.
use std::sync::OnceLock;

fn mib(name: &str) -> Option<u64> {
    std::env::var(name)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?
        .checked_mul(1 << 20)
}

pub(super) fn retention(cap: u64, kept: u64) -> u64 {
    static LIMITS: OnceLock<(u64, Option<u64>)> = OnceLock::new();
    let (reserve, textures) = *LIMITS.get_or_init(|| {
        (
            mib("VICTORY_COMMIT_RESERVE_MB").unwrap_or(0).min(32 << 30),
            mib("VICTORY_TEXTURE_BUDGET_MB"),
        )
    });
    let free = if reserve > 0 {
        crate::host::available_physical_ram()
            .into_iter()
            .chain(crate::host::available_commit_headroom())
            .min()
    } else {
        None
    };
    let pool = textures.and_then(|limit| crate::texheap::bytes().map(|[_, taken]| (limit, taken)));
    bounded(cap, kept, reserve, free, pool)
}

fn bounded(cap: u64, kept: u64, reserve: u64, free: Option<u64>, pool: Option<(u64, u64)>) -> u64 {
    let cap = free.map_or(cap, |bytes| cap.min(bytes.saturating_sub(reserve)));
    match pool {
        Some((limit, taken)) => cap.min(limit.saturating_sub(taken.saturating_sub(kept))),
        None => cap,
    }
}

#[cfg(test)]
mod tests {
    use super::bounded;

    #[test]
    fn preserves_driver_limit_and_charges_active_textures_once() {
        assert_eq!(bounded(80, 40, 0, None, None), 80);
        assert_eq!(bounded(80, 40, 0, None, Some((150, 120))), 70);
        assert_eq!(bounded(80, 40, 0, None, Some((60, 120))), 0);
        assert_eq!(bounded(80, 40, 0, None, Some((200, 10))), 80);
    }

    #[test]
    fn pressure_releases_only_unused_cache_and_recovers() {
        assert_eq!(bounded(80, 40, 100, Some(90), None), 0);
        assert_eq!(bounded(80, 40, 100, Some(128), None), 28);
        assert_eq!(bounded(80, 40, 100, Some(300), None), 80);
    }
}
