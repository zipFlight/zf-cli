// SPDX-License-Identifier: AGPL-3.0-or-later
//! Writes small PX4 ULog files for tests. Shared with the zf-store tests.
#![allow(dead_code)]

pub struct ULog(pub Vec<u8>);

impl ULog {
    /// A log whose logging started at `start_us`.
    pub fn new(start_us: u64) -> Self {
        let mut bytes = vec![b'U', b'L', b'o', b'g', 0x01, 0x12, 0x35, 0x01];
        bytes.extend(start_us.to_le_bytes());
        let mut log = ULog(bytes);
        log.record(b'B', &[0u8; 40]); // flag bits: nothing special, no appended data
        log
    }

    fn record(&mut self, kind: u8, payload: &[u8]) {
        self.0.extend((payload.len() as u16).to_le_bytes());
        self.0.push(kind);
        self.0.extend(payload);
    }

    /// Message format, for example `("battery_status", "uint64_t timestamp;float voltage_v;")`.
    pub fn format(&mut self, name: &str, fields: &str) {
        self.record(b'F', format!("{name}:{fields}").as_bytes());
    }

    fn keyed(&mut self, kind: u8, key: &str, value: &[u8]) {
        let mut payload = vec![key.len() as u8];
        payload.extend(key.as_bytes());
        payload.extend(value);
        self.record(kind, &payload);
    }

    pub fn info_text(&mut self, key: &str, value: &str) {
        self.keyed(
            b'I',
            &format!("char[{}] {key}", value.len()),
            value.as_bytes(),
        );
    }

    pub fn info_u32(&mut self, key: &str, value: u32) {
        self.keyed(b'I', &format!("uint32_t {key}"), &value.to_le_bytes());
    }

    pub fn param_f32(&mut self, name: &str, value: f32) {
        self.keyed(b'P', &format!("float {name}"), &value.to_le_bytes());
    }

    pub fn param_i32(&mut self, name: &str, value: i32) {
        self.keyed(b'P', &format!("int32_t {name}"), &value.to_le_bytes());
    }

    /// Subscribes instance `multi_id` of a topic under `msg_id`. Ends the definitions section.
    pub fn subscribe(&mut self, msg_id: u16, multi_id: u8, name: &str) {
        let mut payload = vec![multi_id];
        payload.extend(msg_id.to_le_bytes());
        payload.extend(name.as_bytes());
        self.record(b'A', &payload);
    }

    /// One data message; `fields` are the bytes after the message id, timestamp included.
    pub fn data(&mut self, msg_id: u16, fields: &[u8]) {
        let mut payload = msg_id.to_le_bytes().to_vec();
        payload.extend(fields);
        self.record(b'D', &payload);
    }

    /// A line of the autopilot's text log; `level` is a syslog level digit such as `b'6'`.
    pub fn text(&mut self, level: u8, t_us: u64, text: &str) {
        let mut payload = vec![level];
        payload.extend(t_us.to_le_bytes());
        payload.extend(text.as_bytes());
        self.record(b'L', &payload);
    }
}

/// Collects little-endian fields of one data message.
#[derive(Default)]
pub struct Fields(pub Vec<u8>);

impl Fields {
    pub fn at(t_us: u64) -> Self {
        Fields(t_us.to_le_bytes().to_vec())
    }
    pub fn u8(mut self, v: u8) -> Self {
        self.0.push(v);
        self
    }
    pub fn u64(mut self, v: u64) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    pub fn f32(mut self, v: f32) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    pub fn f64(mut self, v: f64) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    pub fn text(mut self, v: &str, width: usize) -> Self {
        let mut bytes = v.as_bytes().to_vec();
        bytes.resize(width, 0);
        self.0.extend(bytes);
        self
    }
}

pub const START_US: u64 = 100_000_000;
pub const SECONDS: u64 = 10;
/// 2024-03-18 14:49:10 UTC, in microseconds.
pub const UTC_AT_START_US: u64 = 1_710_773_350_000_000;

/// A ten-second quadcopter flight: armed at 1 s, Position mode, then Return with a failsafe at
/// 8 s, disarmed at 9.5 s. Flies north at 5 m/s and climbs 1 m/s, heading east. Two batteries.
pub fn sample_flight() -> Vec<u8> {
    let mut log = ULog::new(START_US);
    log.info_text("sys_name", "PX4");
    log.info_text("ver_hw", "PX4_FMU_V6C");
    log.info_text("ver_sw", "abcdef1234567890abcdef1234567890abcdef12");
    log.info_u32("ver_sw_release", 0x010E_00FF);
    log.info_text("sys_uuid", "000200000000393531305104001f0027");
    log.format(
        "vehicle_status",
        "uint64_t timestamp;uint8_t nav_state;uint8_t arming_state;bool failsafe;uint8_t system_type;",
    );
    log.format(
        "battery_status",
        "uint64_t timestamp;float voltage_v;float current_a;float discharged_mah;",
    );
    log.format(
        "vehicle_gps_position",
        "uint64_t timestamp;uint64_t time_utc_usec;double latitude_deg;double longitude_deg;\
         double altitude_msl_m;float vel_m_s;uint8_t fix_type;",
    );
    log.format("vehicle_attitude", "uint64_t timestamp;float[4] q;");
    log.format("vehicle_local_position", "uint64_t timestamp;float z;");
    log.format(
        "debug_key_value",
        "uint64_t timestamp;char[10] key;float value;",
    );
    log.param_f32("MPC_XY_VEL_MAX", 12.0);
    log.param_i32("MAV_TYPE", 2);
    log.param_i32("COM_FLIGHT_UUID", 41);

    log.subscribe(0, 0, "vehicle_status");
    log.subscribe(1, 0, "battery_status");
    log.subscribe(2, 1, "battery_status");
    log.subscribe(3, 0, "vehicle_gps_position");
    log.subscribe(4, 0, "vehicle_attitude");
    log.subscribe(5, 0, "vehicle_local_position");
    log.subscribe(6, 0, "debug_key_value");

    log.text(b'6', START_US, "[logger] Start file log");
    let half = std::f32::consts::FRAC_1_SQRT_2;
    for ms in (0..=SECONDS * 1000).step_by(10) {
        let t = START_US + ms * 1000;
        let secs = ms as f64 / 1000.0;
        // 100 Hz attitude: level, yaw 90 degrees.
        log.data(4, &Fields::at(t).f32(half).f32(0.0).f32(0.0).f32(half).0);
        if ms % 100 == 0 {
            let (nav, armed) = match ms {
                0..1000 => (2, 1),    // Position, standby
                1000..8000 => (2, 2), // Position, armed
                8000..9500 => (5, 2), // Return, armed
                _ => (5, 1),
            };
            let failsafe = u8::from((8000..9500).contains(&ms));
            log.data(0, &Fields::at(t).u8(nav).u8(armed).u8(failsafe).u8(2).0);
            log.data(5, &Fields::at(t).f32(-(secs as f32)).0);
        }
        if ms % 200 == 0 {
            let frac = (ms as f32) / (SECONDS * 1000) as f32;
            log.data(
                1,
                &Fields::at(t)
                    .f32(16.8 - 1.0 * frac)
                    .f32(12.0)
                    .f32(50.0 * frac)
                    .0,
            );
            log.data(2, &Fields::at(t).f32(25.2).f32(1.0).f32(5.0 * frac).0);
            let lat = 47.3977 + 5.0 * secs / 111_195.0;
            let fields = Fields::at(t)
                .u64(UTC_AT_START_US + ms * 1000)
                .f64(lat)
                .f64(8.5456)
                .f64(488.0 + secs)
                .f32(5.0)
                .u8(3);
            log.data(3, &fields.0);
        }
        if ms == 8000 {
            log.text(b'4', t, "Failsafe activated: battery low");
            log.data(6, &Fields::at(t).text("why", 10).f32(1.5).0);
        }
    }
    log.0
}
