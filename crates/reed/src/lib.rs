//! # Reed — the mesh coordinator
//!
//! Reed keeps one deterministic truth about the machines in a person's or factory's mesh:
//! 1. **Capability cards ([`CapabilityCard`]):** OS/arch, cores, RAM, discrete GPU memory, battery
//!    state (`LOW_BATTERY_PCT = 5%`), toolchains, and `heavy_compute` eligibility.
//! 2. **Machine inventory & leader election ([`NodeState`], [`elect_leader`]):** every machine
//!    seeing the same live set names the exact same leader with zero extra consensus round-trips
//!    (stationary non-battery nodes first, then non-low-battery, then cores and RAM, breaking ties
//!    lexicographically by device name).
//! 3. **Fenced job leases ([`FenceToken`], [`FencedLease`], [`LeaseTable`]):** monotonically
//!    increasing fencing epochs so a stale or partitioned leader/worker can never overwrite active
//!    work. Ticket and build decisions stay in Dyson; Reed holds the map and the fenced lease.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// At or below this battery percentage, a machine on battery stops accepting background work.
pub const LOW_BATTERY_PCT: u8 = 5;

/// Whether a machine running on battery is at or below [`LOW_BATTERY_PCT`].
/// An unknown charge (`None`) is treated as non-critical so desktop/unmetered nodes are not blocked.
pub fn battery_low(on_battery: bool, pct: Option<u8>) -> bool {
    on_battery && pct.is_some_and(|p| p <= LOW_BATTERY_PCT)
}

/// Heavy compute eligibility: stationary non-macOS machine with no battery and discrete GPU VRAM.
pub fn heavy_compute(os: &str, has_battery: bool, gpu_mem_gb: Option<f64>) -> bool {
    os != "macos" && !has_battery && gpu_mem_gb.is_some_and(|g| g > 0.0)
}

/// Hardware, power, and toolchain capabilities advertised by one enrolled machine.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CapabilityCard {
    pub os: String,
    pub arch: String,
    #[serde(default)]
    pub distro: Option<String>,
    pub cores: u32,
    pub ram_mb: u64,
    #[serde(default)]
    pub xcode: Option<String>,
    #[serde(default)]
    pub ios_sdks: Vec<String>,
    #[serde(default)]
    pub rust_targets: Vec<String>,
    #[serde(default)]
    pub on_battery: bool,
    #[serde(default)]
    pub battery_pct: Option<u8>,
    #[serde(default)]
    pub has_battery: bool,
    #[serde(default)]
    pub gpu_mem_gb: Option<f64>,
    #[serde(default)]
    pub heavy_compute: bool,
}

impl CapabilityCard {
    /// Minimal capability card from core count, memory, and battery presence (used by LAN beacons).
    pub fn minimal(cores: u32, ram_mb: u64, has_battery: bool) -> Self {
        Self {
            cores,
            ram_mb,
            has_battery,
            on_battery: has_battery,
            ..Self::default()
        }
    }

    /// True when on battery at or below [`LOW_BATTERY_PCT`].
    pub fn battery_low(&self) -> bool {
        battery_low(self.on_battery, self.battery_pct)
    }

    /// True when the machine has sufficient power to accept delegated jobs.
    pub fn can_accept_work(&self) -> bool {
        !self.battery_low()
    }

    /// Deterministic hardware ordering tuple for leader election:
    /// stationary (no battery) > plugged-in > not battery-low > discrete GPU VRAM (MiB) > CPU cores > RAM.
    /// When `gpu_mem_gb` is `None` (`0 MiB`), this reduces identically to `(!battery, cores, ram_mb)`.
    pub fn leader_rank(&self) -> (bool, bool, bool, u64, u32, u64) {
        let vram_mb = self
            .gpu_mem_gb
            .filter(|g| g.is_finite() && *g > 0.0)
            .map(|g| (g * 1024.0).round() as u64)
            .unwrap_or(0);
        (
            !self.has_battery,
            !self.on_battery,
            !self.battery_low(),
            vram_mb,
            self.cores,
            self.ram_mb,
        )
    }
}

/// Live state of one machine in a Reed mesh.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NodeState {
    /// Unique machine name/id inside the mesh.
    pub device: String,
    /// Direct peer port (0 when relay-only).
    #[serde(default)]
    pub port: u16,
    /// Compact state/history digest so peers with identical marks skip redundant syncs.
    #[serde(default)]
    pub state_mark: String,
    /// Running software version (for lockstep drift checks).
    #[serde(default)]
    pub version: String,
    /// Currently executing a heavy job.
    #[serde(default)]
    pub busy: bool,
    /// Last heartbeat timestamp in Unix milliseconds.
    #[serde(default)]
    pub last_seen_ms: u64,
    /// Hardware and toolchain capability card.
    #[serde(default)]
    pub can: CapabilityCard,
}

impl NodeState {
    /// True if `last_seen_ms` is within `ttl_ms` of `now_ms` (or `ttl_ms == 0`).
    pub fn alive_at(&self, now_ms: u64, ttl_ms: u64) -> bool {
        ttl_ms == 0 || now_ms.saturating_sub(self.last_seen_ms) <= ttl_ms
    }

    /// True when `expected` is non-empty and this node reports a different non-empty version.
    pub fn version_drifted(&self, expected: &str) -> bool {
        !expected.is_empty() && !self.version.is_empty() && self.version != expected
    }
}

/// Deterministic leader election across any slice or iterator of [`NodeState`]s.
///
/// Stationary machines (`!has_battery`) beat laptops, plugged-in beats on-battery, higher `(cores,
/// ram_mb)` wins next, and ties break lexicographically by `device` name (`"alpha"` beats `"beta"`).
pub fn elect_leader<'a>(machines: impl IntoIterator<Item = &'a NodeState>) -> Option<&'a str> {
    machines
        .into_iter()
        .max_by(|a, b| {
            a.can
                .leader_rank()
                .cmp(&b.can.leader_rank())
                .then_with(|| b.device.cmp(&a.device))
        })
        .map(|n| n.device.as_str())
}

/// Filter live, non-drifted, power-eligible workers from `machines`, ordered best-first.
pub fn eligible_workers<'a>(
    machines: impl IntoIterator<Item = &'a NodeState>,
    now_ms: u64,
    ttl_ms: u64,
    expected_version: &str,
) -> Vec<&'a NodeState> {
    let mut list: Vec<&'a NodeState> = machines
        .into_iter()
        .filter(|n| n.alive_at(now_ms, ttl_ms) && !n.version_drifted(expected_version) && n.can.can_accept_work())
        .collect();
    list.sort_by(|a, b| {
        (!a.busy)
            .cmp(&(!b.busy))
            .then_with(|| b.can.leader_rank().cmp(&a.can.leader_rank()))
            .then_with(|| a.device.cmp(&b.device))
    });
    list
}

/// Monotonically increasing fencing token issued on every lease acquisition.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FenceToken(pub u64);

/// A fenced lease over a named resource or job (`key`, e.g. `"repo:Dyson"` or `"mesh:leader"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FencedLease {
    pub key: String,
    pub holder: String,
    pub token: FenceToken,
    pub acquired_ms: u64,
    pub expires_ms: u64,
}

impl FencedLease {
    pub fn expired_at(&self, now_ms: u64) -> bool {
        now_ms >= self.expires_ms
    }
}

/// Why a fenced write or renewal was rejected by Reed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FenceError {
    /// No active lease exists for `key`.
    NoLease,
    /// Lease has expired at `now_ms`.
    Expired { expires_ms: u64 },
    /// Lease is currently held by another node/session.
    HeldByOther { holder: String, current_token: FenceToken },
    /// Writer presented a stale fencing epoch (`presented < current`).
    StaleToken { presented: FenceToken, current: FenceToken },
}

/// In-memory / serializable table of fenced leases with a strictly monotonic epoch counter.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LeaseTable {
    epoch: u64,
    leases: BTreeMap<String, FencedLease>,
    /// Highest token ever issued per key (kept even after release so a delayed message after
    /// release + re-acquire still cannot pass with an older token).
    high_water: BTreeMap<String, FenceToken>,
}

impl LeaseTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Current global fencing epoch.
    pub fn current_epoch(&self) -> FenceToken {
        FenceToken(self.epoch)
    }

    /// Acquire (or re-acquire for the same `holder`) a fenced lease on `key` for `ttl_ms`.
    /// Every fresh grant or takeover advances the monotonic `FenceToken`.
    pub fn acquire(
        &mut self,
        key: impl Into<String>,
        holder: impl Into<String>,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<FencedLease, FencedLease> {
        let key = key.into();
        let holder = holder.into();
        let duration = ttl_ms.max(1);
        if let Some(existing) = self.leases.get(&key) {
            if !existing.expired_at(now_ms) && existing.holder != holder {
                return Err(existing.clone());
            }
            if !existing.expired_at(now_ms) && existing.holder == holder {
                let mut renewed = existing.clone();
                renewed.expires_ms = now_ms.saturating_add(duration);
                self.leases.insert(key, renewed.clone());
                return Ok(renewed);
            }
        }
        self.epoch = self.epoch.saturating_add(1);
        let token = FenceToken(self.epoch);
        let lease = FencedLease {
            key: key.clone(),
            holder,
            token,
            acquired_ms: now_ms,
            expires_ms: now_ms.saturating_add(duration),
        };
        self.high_water.insert(key.clone(), token);
        self.leases.insert(key, lease.clone());
        Ok(lease)
    }

    /// Validate that a write to `key` by `holder` carries the current, unexpired [`FenceToken`].
    pub fn validate_write(
        &self,
        key: &str,
        holder: &str,
        token: FenceToken,
        now_ms: u64,
    ) -> Result<(), FenceError> {
        if let Some(&hw) = self.high_water.get(key) {
            if token < hw {
                return Err(FenceError::StaleToken {
                    presented: token,
                    current: hw,
                });
            }
        }
        let Some(lease) = self.leases.get(key) else {
            return Err(FenceError::NoLease);
        };
        if token != lease.token {
            return Err(FenceError::StaleToken {
                presented: token,
                current: lease.token,
            });
        }
        if lease.holder != holder {
            return Err(FenceError::HeldByOther {
                holder: lease.holder.clone(),
                current_token: lease.token,
            });
        }
        if lease.expired_at(now_ms) {
            return Err(FenceError::Expired {
                expires_ms: lease.expires_ms,
            });
        }
        Ok(())
    }

    /// Release `key` if held by `holder` with `token`.
    pub fn release(&mut self, key: &str, holder: &str, token: FenceToken) -> bool {
        match self.leases.get(key) {
            Some(l) if l.holder == holder && l.token == token => {
                self.leases.remove(key);
                true
            }
            _ => false,
        }
    }

    /// Inspect active (unexpired) lease on `key`.
    pub fn active(&self, key: &str, now_ms: u64) -> Option<&FencedLease> {
        self.leases.get(key).filter(|l| !l.expired_at(now_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, cores: u32, ram_mb: u64, has_battery: bool, on_battery: bool, pct: Option<u8>) -> NodeState {
        NodeState {
            device: name.into(),
            port: 9000,
            version: "0.54.0".into(),
            last_seen_ms: 1_000,
            can: CapabilityCard {
                os: if has_battery { "macos".into() } else { "linux".into() },
                arch: if has_battery { "aarch64".into() } else { "x86_64".into() },
                cores,
                ram_mb,
                has_battery,
                on_battery,
                battery_pct: pct,
                gpu_mem_gb: (!has_battery).then_some(24.0),
                heavy_compute: heavy_compute(if has_battery { "macos" } else { "linux" }, has_battery, (!has_battery).then_some(24.0)),
                ..CapabilityCard::default()
            },
            ..NodeState::default()
        }
    }

    #[test]
    fn stationary_desktop_leads_over_bigger_laptop_and_ties_break_by_name() {
        let m5 = node("m5", 16, 65_536, true, false, Some(90));
        let mini = node("mac-mini", 10, 16_384, false, false, None);
        let crucible = node("crucible", 32, 65_536, false, false, None);
        assert_eq!(elect_leader(&[m5.clone(), mini.clone()]), Some("mac-mini"));
        assert_eq!(elect_leader(&[m5.clone(), mini, crucible]), Some("crucible"));

        let a = node("alpha", 8, 16_384, false, false, None);
        let b = node("beta", 8, 16_384, false, false, None);
        assert_eq!(elect_leader(&[b, a]), Some("alpha"));
    }

    #[test]
    fn low_battery_and_version_drift_filter_workers_cleanly() {
        let crucible = node("crucible", 32, 65_536, false, false, None);
        let m5_ok = node("m5-ok", 14, 36_864, true, true, Some(42));
        let m5_low = node("m5-low", 14, 36_864, true, true, Some(5));
        let mut stale_ver = node("old-box", 16, 32_768, false, false, None);
        stale_ver.version = "0.53.0".into();

        let all = [m5_low, stale_ver, m5_ok, crucible];
        let workers = eligible_workers(&all, 1_500, 5_000, "0.54.0");
        let names: Vec<&str> = workers.iter().map(|n| n.device.as_str()).collect();
        assert_eq!(names, vec!["crucible", "m5-ok"]);
    }

    #[test]
    fn fenced_leases_reject_stale_leaders_after_expiry_takeover() {
        let mut table = LeaseTable::new();
        let l1 = table.acquire("job:build-1", "leader-a", 1_000, 500).unwrap();
        assert_eq!(l1.token, FenceToken(1));
        assert!(table.validate_write("job:build-1", "leader-a", l1.token, 1_200).is_ok());

        // Rival cannot steal while unexpired.
        assert!(table.acquire("job:build-1", "leader-b", 1_200, 500).is_err());

        // After expiry at t=1600, leader-b takes over and receives FenceToken(2).
        let l2 = table.acquire("job:build-1", "leader-b", 1_600, 500).unwrap();
        assert_eq!(l2.token, FenceToken(2));

        // Delayed write from leader-a carrying FenceToken(1) is deterministically fenced out.
        assert_eq!(
            table.validate_write("job:build-1", "leader-a", l1.token, 1_650),
            Err(FenceError::StaleToken {
                presented: FenceToken(1),
                current: FenceToken(2),
            })
        );
        assert!(table.validate_write("job:build-1", "leader-b", l2.token, 1_650).is_ok());
    }
}
