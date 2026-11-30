// SPDX-License-Identifier: AGPL-3.0-or-later
//! Lookup tables for ArduPilot logs: unit prefixes, flight modes, error subsystems.

/// SI prefix for a unit multiplier, as pymavlink shows it (`1e-6` and `s` give `µs`).
pub fn mult_prefix(mult: f64) -> Option<&'static str> {
    const TABLE: [(f64, &str); 7] = [
        (0.0, ""),
        (1.0, ""),
        (1e-1, "d"),
        (1e-2, "c"),
        (1e-3, "m"),
        (1e-6, "µ"),
        (1e-9, "n"),
    ];
    // Logs store multipliers after a round trip through single precision, so 1e-6 reads back
    // as 0.00000099999999747…; compare with a tolerance.
    TABLE
        .iter()
        .find(|(m, _)| (*m - mult).abs() <= m.abs() * 1e-6)
        .map(|(_, p)| *p)
}

/// Vehicle family, taken from the firmware banner (`ArduCopter V4.7.0 …`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vehicle {
    Copter,
    Plane,
    Rover,
    Sub,
    Other,
}

impl Vehicle {
    pub fn from_banner(text: &str) -> Option<Self> {
        let word = text.split_whitespace().next()?;
        Some(match word {
            "ArduCopter" => Vehicle::Copter,
            "ArduPlane" => Vehicle::Plane,
            "ArduRover" | "APM:Rover" => Vehicle::Rover,
            "ArduSub" => Vehicle::Sub,
            w if w.starts_with("Ardu") || w == "Blimp" || w == "AntennaTracker" => Vehicle::Other,
            _ => return None,
        })
    }
}

/// Flight-mode name for a mode number, or `None` when the table does not cover it.
pub fn mode_name(vehicle: Vehicle, mode: u64) -> Option<&'static str> {
    let table: &[(u64, &str)] = match vehicle {
        Vehicle::Copter => &[
            (0, "Stabilize"),
            (1, "Acro"),
            (2, "AltHold"),
            (3, "Auto"),
            (4, "Guided"),
            (5, "Loiter"),
            (6, "RTL"),
            (7, "Circle"),
            (9, "Land"),
            (11, "Drift"),
            (13, "Sport"),
            (14, "Flip"),
            (15, "AutoTune"),
            (16, "PosHold"),
            (17, "Brake"),
            (18, "Throw"),
            (19, "Avoid_ADSB"),
            (20, "Guided_NoGPS"),
            (21, "Smart_RTL"),
            (22, "FlowHold"),
            (23, "Follow"),
            (24, "ZigZag"),
            (25, "SystemID"),
            (26, "Autorotate"),
            (27, "Auto_RTL"),
            (28, "Turtle"),
        ],
        Vehicle::Plane => &[
            (0, "Manual"),
            (1, "Circle"),
            (2, "Stabilize"),
            (3, "Training"),
            (4, "Acro"),
            (5, "FBWA"),
            (6, "FBWB"),
            (7, "Cruise"),
            (8, "AutoTune"),
            (10, "Auto"),
            (11, "RTL"),
            (12, "Loiter"),
            (13, "Takeoff"),
            (14, "Avoid_ADSB"),
            (15, "Guided"),
            (17, "QStabilize"),
            (18, "QHover"),
            (19, "QLoiter"),
            (20, "QLand"),
            (21, "QRTL"),
            (22, "QAutoTune"),
            (23, "QAcro"),
            (24, "Thermal"),
            (25, "Loiter_Alt_QLand"),
        ],
        Vehicle::Rover => &[
            (0, "Manual"),
            (1, "Acro"),
            (3, "Steering"),
            (4, "Hold"),
            (5, "Loiter"),
            (6, "Follow"),
            (7, "Simple"),
            (10, "Auto"),
            (11, "RTL"),
            (12, "Smart_RTL"),
            (15, "Guided"),
        ],
        Vehicle::Sub | Vehicle::Other => &[],
    };
    table
        .iter()
        .find(|(n, _)| *n == mode)
        .map(|(_, name)| *name)
}

/// Kind of problem an `ERR` subsystem stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrClass {
    Failsafe,
    Crash,
    ModeChange,
    Other,
}

/// `ERR.Subsys` number to (stable code, readable name, class). Numbers follow ArduPilot's
/// `LogErrorSubsystem`.
pub fn err_subsystem(subsys: u64) -> Option<(&'static str, &'static str, ErrClass)> {
    use ErrClass::{Crash, Failsafe, ModeChange, Other};
    Some(match subsys {
        1 => ("main", "Main", Other),
        2 => ("radio", "Radio", Other),
        3 => ("compass", "Compass", Other),
        4 => ("optflow", "Optical flow", Other),
        5 => ("failsafe.radio", "Radio failsafe", Failsafe),
        6 => ("failsafe.battery", "Battery failsafe", Failsafe),
        7 => ("failsafe.gps", "GPS failsafe", Failsafe),
        8 => ("failsafe.gcs", "Ground station failsafe", Failsafe),
        9 => ("failsafe.fence", "Fence failsafe", Failsafe),
        10 => (
            "mode.change_failed",
            "Flight mode change failed",
            ModeChange,
        ),
        11 => ("gps", "GPS", Other),
        12 => ("crash", "Crash check", Crash),
        13 => ("flip", "Flip", Other),
        14 => ("autotune", "AutoTune", Other),
        15 => ("parachute", "Parachute", Other),
        16 => ("ekf.check", "EKF check", Other),
        17 => ("failsafe.ekf", "EKF failsafe", Failsafe),
        18 => ("baro", "Barometer", Other),
        19 => ("cpu", "CPU load", Other),
        20 => ("failsafe.adsb", "ADS-B failsafe", Failsafe),
        21 => ("terrain", "Terrain", Other),
        22 => ("navigation", "Navigation", Other),
        23 => ("failsafe.terrain", "Terrain failsafe", Failsafe),
        24 => ("ekf.primary", "EKF primary changed", Other),
        25 => ("thrust_loss", "Thrust loss check", Other),
        26 => ("failsafe.sensors", "Sensor failsafe", Failsafe),
        27 => ("failsafe.leak", "Leak failsafe", Failsafe),
        28 => ("pilot_input", "Pilot input", Other),
        29 => ("failsafe.vibration", "Vibration failsafe", Failsafe),
        30 => ("internal_error", "Internal error", Other),
        31 => ("failsafe.deadreckon", "Dead-reckoning failsafe", Failsafe),
        _ => return None,
    })
}

/// `EV.Id` values for arming and disarming (ArduPilot `LogEvent`).
pub const EV_ARMED: u64 = 10;
pub const EV_DISARMED: u64 = 11;
