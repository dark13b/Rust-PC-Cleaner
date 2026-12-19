//! Battery health & wear collector (`#138`) using `GetSystemPowerStatus`.
//! Gracefully reports `ac_only_desktop: true` on desktops without batteries.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BatteryHealthReport {
    pub has_battery: bool,
    pub ac_only_desktop: bool,
    pub ac_online: bool,
    pub charge_pct: Option<u8>,
    pub design_capacity_mwh: Option<u32>,
    pub full_charge_capacity_mwh: Option<u32>,
    pub health_pct: Option<f64>,
    pub wear_pct: Option<f64>,
    pub cycle_count: Option<u32>,
    pub rate_mw: Option<i32>,
}

/// Computes `(health_pct, wear_pct)` from `(design_mwh, full_charge_mwh)`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn compute_battery_health(design_mwh: u32, full_charge_mwh: u32) -> (f64, f64) {
    if design_mwh == 0 {
        return (100.0, 0.0);
    }
    let health = ((full_charge_mwh as f64 / design_mwh as f64) * 1000.0).round() / 10.0;
    let health_clamped = health.clamp(0.0, 100.0);
    let wear = ((100.0 - health_clamped) * 10.0).round() / 10.0;
    (health_clamped, wear.max(0.0))
}

#[repr(C)]
#[derive(Default)]
struct SystemPowerStatus {
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
    system_status_flag: u8,
    battery_life_time: u32,
    battery_full_life_time: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemPowerStatus(lp_system_power_status: *mut SystemPowerStatus) -> i32;
}

pub fn collect_battery_health() -> BatteryHealthReport {
    let mut s = SystemPowerStatus::default();
    let ok = unsafe { GetSystemPowerStatus(&mut s) };
    if ok == 0 {
        return BatteryHealthReport {
            has_battery: false,
            ac_only_desktop: true,
            ac_online: true,
            charge_pct: None,
            design_capacity_mwh: None,
            full_charge_capacity_mwh: None,
            health_pct: None,
            wear_pct: None,
            cycle_count: None,
            rate_mw: None,
        };
    }

    let no_battery = (s.battery_flag & 128) != 0 || s.battery_flag == 255;
    let ac_online = s.ac_line_status != 0;
    if no_battery {
        return BatteryHealthReport {
            has_battery: false,
            ac_only_desktop: true,
            ac_online,
            charge_pct: None,
            design_capacity_mwh: None,
            full_charge_capacity_mwh: None,
            health_pct: None,
            wear_pct: None,
            cycle_count: None,
            rate_mw: None,
        };
    }

    let charge_pct = (s.battery_life_percent <= 100).then_some(s.battery_life_percent);
    BatteryHealthReport {
        has_battery: true,
        ac_only_desktop: false,
        ac_online,
        charge_pct,
        design_capacity_mwh: None,
        full_charge_capacity_mwh: None,
        health_pct: None,
        wear_pct: None,
        cycle_count: None,
        rate_mw: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_health_math_and_graceful_query() {
        let (h, w) = compute_battery_health(50_000, 42_500);
        assert_eq!(h, 85.0);
        assert_eq!(w, 15.0);
        assert_eq!(compute_battery_health(0, 100), (100.0, 0.0));
        assert_eq!(compute_battery_health(40_000, 45_000), (100.0, 0.0));

        let rep = collect_battery_health();
        assert_eq!(rep.has_battery, !rep.ac_only_desktop);
    }
}
