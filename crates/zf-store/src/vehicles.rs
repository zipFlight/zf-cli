// SPDX-License-Identifier: AGPL-3.0-or-later
//! Vehicles and the parameter sets (configs) they flew with.
//!
//! A vehicle is made the first time a log from its flight controller is imported and found
//! again by the controller's id. That is right until a controller moves to another frame, or
//! one frame gets a new controller; then the user says which flights belong together: flights
//! can be moved to another vehicle, and two vehicles can be merged. What the user decided is
//! kept: a merged-away vehicle leaves an alias, so later logs from its controller go to the
//! vehicle it was merged into, and a flight moved by hand stays put when it is imported again.
//!
//! A vehicle's configs are those its flights used, whatever vehicle they were first seen on.

use duckdb::params;
use serde::{Deserialize, Serialize};

use std::path::{Path, PathBuf};

use crate::Library;
use crate::catalog::{Catalog, is_learned_param, param_text};
use crate::error::{Result, StoreError};
use crate::query::VehicleRow;

/// Everything about one vehicle.
#[derive(Debug, Clone, Serialize)]
pub struct VehicleDetail {
    pub vehicle_id: String,
    pub name: String,
    pub kind: Option<String>,
    pub board: Option<String>,
    /// The flight controller's own id, by which its logs are recognised.
    pub board_uid: Option<String>,
    pub frame: Option<String>,
    pub notes: Option<String>,
    /// The parts list, as `vehicle_components.json` of ArduPilot Methodic Configurator.
    pub components: Option<serde_json::Value>,
    pub flights: i64,
    /// Time armed over all flights, in seconds; for a log that does not say when the craft was
    /// armed, its whole length.
    pub flight_s: f64,
    pub first_flight: Option<String>,
    pub last_flight: Option<String>,
    pub configs: i64,
    /// Its photos in their order, as paths inside the library; the first is shown in lists.
    pub photos: Vec<String>,
}

/// Changes to a vehicle; fields left out stay as they are, empty text clears.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct VehiclePatch {
    pub name: Option<String>,
    pub kind: Option<String>,
    pub frame: Option<String>,
    pub notes: Option<String>,
}

/// One parameter set in a vehicle's history.
#[derive(Debug, Clone, Serialize)]
pub struct ConfigRow {
    pub config_id: String,
    pub firmware: Option<String>,
    pub autopilot: Option<String>,
    /// Flights of this vehicle that used it, and when the first and last of them were.
    pub flights: i64,
    pub first_used: Option<String>,
    pub last_used: Option<String>,
    pub params: i64,
    /// Parameters that differ from the config before it in the history; none for the first.
    pub changed: Option<i64>,
}

/// A parameter that differs between two configs. A side is empty where the parameter is not
/// in that config at all.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParamDiff {
    pub name: String,
    pub before: Option<f64>,
    pub after: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParamRow {
    pub name: String,
    pub value: Option<f64>,
}

const DATE: &str = "'%Y-%m-%d %H:%M:%S'";

impl Catalog {
    fn vehicle_exists(&self, vehicle_id: &str) -> Result<bool> {
        let count: i64 = self.connection().query_row(
            "SELECT count(*) FROM vehicles WHERE vehicle_id = ?",
            params![vehicle_id],
            |r| r.get(0),
        )?;
        Ok(count > 0)
    }

    fn need_vehicle(&self, vehicle_id: &str) -> Result<()> {
        if self.vehicle_exists(vehicle_id)? {
            Ok(())
        } else {
            Err(StoreError::Invalid(
                "this vehicle is no longer in the library".into(),
            ))
        }
    }

    /// The vehicle an id stands for: itself, or the one it was merged into.
    pub(crate) fn resolve_vehicle(&self, vehicle_id: &str) -> Result<String> {
        let mut stmt = self
            .connection()
            .prepare("SELECT vehicle_id FROM vehicle_aliases WHERE alias_id = ?")?;
        let mut rows = stmt.query(params![vehicle_id])?;
        Ok(match rows.next()? {
            Some(row) => row.get(0)?,
            None => vehicle_id.to_string(),
        })
    }

    pub fn vehicle(&self, vehicle_id: &str) -> Result<Option<VehicleDetail>> {
        let sql = format!(
            "SELECT v.vehicle_id, v.name, v.kind, v.board, v.board_uid, v.frame, v.notes, v.components,
                    count(f.flight_id), coalesce(sum(CASE WHEN f.armed_s > 0 THEN f.armed_s ELSE f.duration_s END), 0),
                    strftime(min(f.start_utc), {DATE}), strftime(max(f.start_utc), {DATE}),
                    count(DISTINCT f.config_id)
             FROM vehicles v LEFT JOIN flights f USING (vehicle_id)
             WHERE v.vehicle_id = ? GROUP BY ALL"
        );
        let mut stmt = self.connection().prepare(&sql)?;
        let mut rows = stmt.query(params![vehicle_id])?;
        let Some(r) = rows.next()? else {
            return Ok(None);
        };
        let components: Option<String> = r.get(7)?;
        Ok(Some(VehicleDetail {
            vehicle_id: r.get(0)?,
            name: r.get(1)?,
            kind: r.get(2)?,
            board: r.get(3)?,
            board_uid: r.get(4)?,
            frame: r.get(5)?,
            notes: r.get(6)?,
            components: components.and_then(|text| serde_json::from_str(&text).ok()),
            flights: r.get(8)?,
            flight_s: r.get(9)?,
            first_flight: r.get(10)?,
            last_flight: r.get(11)?,
            configs: r.get(12)?,
            photos: self.vehicle_photos(vehicle_id)?,
        }))
    }

    pub fn update_vehicle(&self, vehicle_id: &str, patch: &VehiclePatch) -> Result<()> {
        self.need_vehicle(vehicle_id)?;
        let clean = |value: &str| {
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_string())
        };
        if let Some(name) = &patch.name {
            let name =
                clean(name).ok_or_else(|| StoreError::Invalid("a vehicle needs a name".into()))?;
            self.connection().execute(
                "UPDATE vehicles SET name = ? WHERE vehicle_id = ?",
                params![name, vehicle_id],
            )?;
        }
        for (column, value) in [
            ("kind", &patch.kind),
            ("frame", &patch.frame),
            ("notes", &patch.notes),
        ] {
            if let Some(value) = value {
                self.connection().execute(
                    &format!("UPDATE vehicles SET {column} = ? WHERE vehicle_id = ?"),
                    params![clean(value), vehicle_id],
                )?;
            }
        }
        Ok(())
    }

    /// Makes a vehicle by hand, for flights the controller's id does not tell apart.
    pub fn create_vehicle(&self, name: &str) -> Result<String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(StoreError::Invalid("a vehicle needs a name".into()));
        }
        let taken: i64 = self
            .connection()
            .query_row("SELECT count(*) FROM vehicles", [], |r| r.get(0))?;
        let seed = format!("user:{name}:{taken}:{:?}", std::time::SystemTime::now());
        let vehicle_id = format!("v{}", &blake3::hash(seed.as_bytes()).to_hex()[..12]);
        self.connection().execute(
            "INSERT INTO vehicles (vehicle_id, name, created_at) VALUES (?, ?, now()::TIMESTAMP)",
            params![vehicle_id, name],
        )?;
        Ok(vehicle_id)
    }

    /// Moves a flight to another vehicle and remembers that the user did so.
    pub fn set_flight_vehicle(&self, flight_id: &str, vehicle_id: &str) -> Result<()> {
        self.need_vehicle(vehicle_id)?;
        self.connection().execute(
            "UPDATE flights SET vehicle_id = ?, vehicle_by_user = true WHERE flight_id = ?",
            params![vehicle_id, flight_id],
        )?;
        Ok(())
    }

    /// The vehicle the user moved a flight to, if they did.
    pub(crate) fn flight_vehicle_by_user(&self, flight_id: &str) -> Result<Option<String>> {
        let mut stmt = self
            .connection()
            .prepare("SELECT vehicle_id FROM flights WHERE flight_id = ? AND vehicle_by_user")?;
        let mut rows = stmt.query(params![flight_id])?;
        Ok(match rows.next()? {
            Some(row) => row.get(0)?,
            None => None,
        })
    }

    /// Merges vehicle `from` into `into`: its flights move over, what `into` lacks (kind,
    /// frame, parts list, notes) is taken from it, and it is removed. Logs from its flight
    /// controller imported later go to `into`.
    pub fn merge_vehicles(&self, from: &str, into: &str) -> Result<()> {
        if from == into {
            return Err(StoreError::Invalid(
                "a vehicle cannot be merged into itself".into(),
            ));
        }
        self.need_vehicle(from)?;
        self.need_vehicle(into)?;
        let conn = self.connection();
        conn.execute_batch("BEGIN")?;
        let result = (|| -> Result<()> {
            conn.execute(
                "UPDATE flights SET vehicle_id = ? WHERE vehicle_id = ?",
                params![into, from],
            )?;
            conn.execute(
                "UPDATE configs SET vehicle_id = ? WHERE vehicle_id = ?",
                params![into, from],
            )?;
            conn.execute(
                "UPDATE vehicles AS t SET
                    kind = coalesce(t.kind, s.kind), frame = coalesce(t.frame, s.frame),
                    board = coalesce(t.board, s.board), board_uid = coalesce(t.board_uid, s.board_uid),
                    components = coalesce(t.components, s.components),
                    notes = CASE WHEN t.notes IS NULL THEN s.notes
                                 WHEN s.notes IS NULL THEN t.notes
                                 ELSE t.notes || chr(10) || chr(10) || s.notes END
                 FROM vehicles s WHERE t.vehicle_id = ? AND s.vehicle_id = ?",
                params![into, from],
            )?;
            // Whatever pointed at the old one, and the old one itself, now mean the new one.
            conn.execute(
                "UPDATE vehicle_aliases SET vehicle_id = ? WHERE vehicle_id = ?",
                params![into, from],
            )?;
            // Its photos follow the ones the other has; the files are moved by the library.
            conn.execute(
                "UPDATE vehicle_photos SET vehicle_id = ?,
                    seq = seq + 1 + (SELECT coalesce(max(seq), -1) FROM vehicle_photos WHERE vehicle_id = ?)
                 WHERE vehicle_id = ?",
                params![into, into, from],
            )?;
            conn.execute(
                "INSERT OR REPLACE INTO vehicle_aliases (alias_id, vehicle_id) VALUES (?, ?)",
                params![from, into],
            )?;
            conn.execute("DELETE FROM vehicles WHERE vehicle_id = ?", params![from])?;
            Ok(())
        })();
        match result {
            Ok(()) => Ok(conn.execute_batch("COMMIT")?),
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
    }

    /// Removes a vehicle that has no flights. One made from a log comes back when a log from
    /// its controller is imported again.
    pub fn delete_vehicle(&self, vehicle_id: &str) -> Result<()> {
        self.need_vehicle(vehicle_id)?;
        let flights: i64 = self.connection().query_row(
            "SELECT count(*) FROM flights WHERE vehicle_id = ?",
            params![vehicle_id],
            |r| r.get(0),
        )?;
        if flights > 0 {
            return Err(StoreError::Invalid(format!(
                "this vehicle has {flights} flights; move them to another vehicle or merge it first"
            )));
        }
        self.connection().execute(
            "DELETE FROM vehicle_photos WHERE vehicle_id = ?",
            params![vehicle_id],
        )?;
        self.connection().execute(
            "DELETE FROM vehicles WHERE vehicle_id = ?",
            params![vehicle_id],
        )?;
        Ok(())
    }

    /// A vehicle's photos in their order, as paths inside the library.
    pub fn vehicle_photos(&self, vehicle_id: &str) -> Result<Vec<String>> {
        let mut stmt = self.connection().prepare(
            "SELECT 'vehicles/' || vehicle_id || '/' || file FROM vehicle_photos
             WHERE vehicle_id = ? ORDER BY seq, file",
        )?;
        Ok(stmt
            .query_map(params![vehicle_id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Removes vehicles without flights that are not in `keep`. Used after importing a flight
    /// again, which can bring back a vehicle the user had emptied and removed.
    pub(crate) fn drop_new_empty_vehicles(&self, keep: &[String]) -> Result<()> {
        let empty: Vec<String> = {
            let mut stmt = self.connection().prepare(
                "SELECT vehicle_id FROM vehicles v
                 WHERE NOT EXISTS (SELECT 1 FROM flights f WHERE f.vehicle_id = v.vehicle_id)",
            )?;
            stmt.query_map([], |r| r.get(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        for vehicle_id in empty.iter().filter(|id| !keep.contains(id)) {
            self.connection().execute(
                "DELETE FROM vehicles WHERE vehicle_id = ?",
                params![vehicle_id],
            )?;
        }
        Ok(())
    }

    pub(crate) fn vehicle_ids(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .connection()
            .prepare("SELECT vehicle_id FROM vehicles")?;
        Ok(stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Stores a parts list: the text of a `vehicle_components.json` as ArduPilot Methodic
    /// Configurator writes it. `None` removes it.
    pub fn set_vehicle_components(&self, vehicle_id: &str, json: Option<&str>) -> Result<()> {
        self.need_vehicle(vehicle_id)?;
        if let Some(text) = json {
            let value: serde_json::Value = serde_json::from_str(text)
                .map_err(|err| StoreError::Invalid(format!("this is not a JSON file: {err}")))?;
            if !value.get("Components").is_some_and(|c| c.is_object()) {
                return Err(StoreError::Invalid(
                    "this file has no \"Components\" section; a vehicle_components.json from ArduPilot Methodic Configurator is expected".into(),
                ));
            }
        }
        self.connection().execute(
            "UPDATE vehicles SET components = ? WHERE vehicle_id = ?",
            params![json, vehicle_id],
        )?;
        Ok(())
    }

    /// The parameter sets a vehicle's flights used, oldest first; ones only used by flights
    /// without a date come last.
    pub fn vehicle_configs(&self, vehicle_id: &str) -> Result<Vec<ConfigRow>> {
        let sql = format!(
            "SELECT c.config_id, c.firmware, c.autopilot, count(f.flight_id),
                    strftime(min(f.start_utc), {DATE}), strftime(max(f.start_utc), {DATE}),
                    (SELECT count(*) FROM config_params p WHERE p.config_id = c.config_id)
             FROM flights f JOIN configs c USING (config_id)
             WHERE f.vehicle_id = ?
             GROUP BY c.config_id, c.firmware, c.autopilot, c.first_seen
             ORDER BY min(f.start_utc) NULLS LAST, c.first_seen, c.config_id"
        );
        let mut rows: Vec<ConfigRow> = {
            let mut stmt = self.connection().prepare(&sql)?;
            stmt.query_map(params![vehicle_id], |r| {
                Ok(ConfigRow {
                    config_id: r.get(0)?,
                    firmware: r.get(1)?,
                    autopilot: r.get(2)?,
                    flights: r.get(3)?,
                    first_used: r.get(4)?,
                    last_used: r.get(5)?,
                    params: r.get(6)?,
                    changed: None,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
        };
        for i in 1..rows.len() {
            let changed = self.config_diff(&rows[i - 1].config_id, &rows[i].config_id)?;
            rows[i].changed = Some(changed.len() as i64);
        }
        Ok(rows)
    }

    /// The parameters that differ between two configs, by name.
    pub fn config_diff(&self, before: &str, after: &str) -> Result<Vec<ParamDiff>> {
        let mut stmt = self.connection().prepare(
            "SELECT coalesce(a.name, b.name), a.value, b.value
             FROM (SELECT name, value FROM config_params WHERE config_id = ?) a
             FULL JOIN (SELECT name, value FROM config_params WHERE config_id = ?) b USING (name)
             WHERE a.name IS NULL OR b.name IS NULL OR a.value IS DISTINCT FROM b.value
             ORDER BY 1",
        )?;
        let rows = stmt.query_map(params![before, after], |r| {
            Ok(ParamDiff {
                name: r.get(0)?,
                before: r.get(1)?,
                after: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// All parameters of a config, by name. Parameters the autopilot adjusts by itself are
    /// not part of a config.
    pub fn config_params(&self, config_id: &str) -> Result<Vec<ParamRow>> {
        let mut stmt = self
            .connection()
            .prepare("SELECT name, value FROM config_params WHERE config_id = ? ORDER BY name")?;
        let rows = stmt.query_map(params![config_id], |r| {
            Ok(ParamRow {
                name: r.get(0)?,
                value: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// A config as a parameter file: one `NAME,value` a line, as ground stations read and
    /// write it, under two comment lines that say where it comes from.
    pub fn config_text(&self, config_id: &str) -> Result<String> {
        let params = self.config_params(config_id)?;
        if params.is_empty() {
            return Err(StoreError::Invalid(
                "this config is no longer in the library".into(),
            ));
        }
        let firmware: Option<String> = self.connection().query_row(
            "SELECT firmware FROM configs WHERE config_id = ?",
            params![config_id],
            |r| r.get(0),
        )?;
        let mut text = format!(
            "# ZipFlight config {config_id}{}\n# Without the values the autopilot adjusts by itself (calibration it learns in flight, statistics).\n",
            firmware.map(|f| format!(", {f}")).unwrap_or_default()
        );
        for p in params.iter().filter(|p| !is_learned_param(&p.name)) {
            if let Some(value) = p.value {
                text.push_str(&format!("{},{}\n", p.name, param_text(value)));
            }
        }
        Ok(text)
    }

    /// A vehicle as the lists show it.
    pub fn vehicle_row(&self, vehicle_id: &str) -> Result<Option<VehicleRow>> {
        Ok(self
            .vehicles()?
            .into_iter()
            .find(|v| v.vehicle_id == vehicle_id))
    }
}

/// Picture formats a web view shows.
const PHOTO_TYPES: [&str; 6] = ["jpg", "jpeg", "png", "webp", "gif", "avif"];

/// A file name that is safe inside the library and not taken in `dir`: the given one, or
/// that with a number added.
fn free_name(dir: &Path, wanted: &str) -> String {
    let clean: String = wanted
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "._- ".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clean = clean.trim_start_matches('.').to_string();
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((stem, ext)) => (stem.to_string(), format!(".{ext}")),
        None => (clean.clone(), String::new()),
    };
    let mut name = format!("{stem}{ext}");
    let mut n = 2;
    while dir.join(&name).exists() {
        name = format!("{stem}-{n}{ext}");
        n += 1;
    }
    name
}

impl Library {
    fn vehicle_dir(&self, vehicle_id: &str) -> PathBuf {
        self.root().join("vehicles").join(vehicle_id)
    }

    /// Copies pictures into the library as photos of a vehicle, after the ones it has.
    /// Returns the vehicle's photos. If one of the files is not a picture, none is added.
    pub fn add_vehicle_photos(&self, vehicle_id: &str, paths: &[PathBuf]) -> Result<Vec<String>> {
        if self.catalog().vehicle(vehicle_id)?.is_none() {
            return Err(StoreError::Invalid(
                "this vehicle is no longer in the library".into(),
            ));
        }
        for path in paths {
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !PHOTO_TYPES.contains(&ext.as_str()) {
                return Err(StoreError::Invalid(format!(
                    "{} is not a picture this app can show (jpg, png, webp, gif, avif)",
                    path.display()
                )));
            }
        }
        let dir = self.vehicle_dir(vehicle_id);
        std::fs::create_dir_all(&dir)?;
        let conn = self.catalog().connection();
        for path in paths {
            let wanted = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "photo".into());
            let name = free_name(&dir, &wanted);
            std::fs::copy(path, dir.join(&name))?;
            conn.execute(
                "INSERT INTO vehicle_photos (vehicle_id, file, seq)
                 VALUES (?, ?, (SELECT coalesce(max(seq), -1) + 1 FROM vehicle_photos WHERE vehicle_id = ?))",
                params![vehicle_id, name, vehicle_id],
            )?;
        }
        self.catalog().vehicle_photos(vehicle_id)
    }

    /// The file name of a photo given as a path inside the library, if it is one of this
    /// vehicle's.
    fn photo_file(&self, vehicle_id: &str, photo: &str) -> Result<String> {
        let file = photo.rsplit('/').next().unwrap_or(photo).to_string();
        let known: i64 = self.catalog().connection().query_row(
            "SELECT count(*) FROM vehicle_photos WHERE vehicle_id = ? AND file = ?",
            params![vehicle_id, file],
            |r| r.get(0),
        )?;
        if known == 0 {
            return Err(StoreError::Invalid(
                "this photo is no longer in the library".into(),
            ));
        }
        Ok(file)
    }

    /// Removes a photo and its file. Returns the vehicle's photos.
    pub fn remove_vehicle_photo(&self, vehicle_id: &str, photo: &str) -> Result<Vec<String>> {
        let file = self.photo_file(vehicle_id, photo)?;
        self.catalog().connection().execute(
            "DELETE FROM vehicle_photos WHERE vehicle_id = ? AND file = ?",
            params![vehicle_id, file],
        )?;
        let _ = std::fs::remove_file(self.vehicle_dir(vehicle_id).join(&file));
        self.catalog().vehicle_photos(vehicle_id)
    }

    /// Makes a photo the first, the one lists show. Returns the vehicle's photos.
    pub fn set_vehicle_cover(&self, vehicle_id: &str, photo: &str) -> Result<Vec<String>> {
        let file = self.photo_file(vehicle_id, photo)?;
        self.catalog().connection().execute(
            "UPDATE vehicle_photos SET seq = (SELECT min(seq) - 1 FROM vehicle_photos WHERE vehicle_id = ?)
             WHERE vehicle_id = ? AND file = ?",
            params![vehicle_id, vehicle_id, file],
        )?;
        self.catalog().vehicle_photos(vehicle_id)
    }

    /// Merges vehicle `from` into `into` (see [`Catalog::merge_vehicles`]) and moves its
    /// photo files along.
    pub fn merge_vehicles(&self, from: &str, into: &str) -> Result<()> {
        let files: Vec<String> = {
            let mut stmt = self
                .catalog()
                .connection()
                .prepare("SELECT file FROM vehicle_photos WHERE vehicle_id = ?")?;
            stmt.query_map(params![from], |r| r.get(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        let (old, new) = (self.vehicle_dir(from), self.vehicle_dir(into));
        // Names the other vehicle already has are changed first, so that no two rows clash.
        if !files.is_empty() {
            std::fs::create_dir_all(&new)?;
        }
        for file in &files {
            let name = free_name(&new, file);
            if &name != file {
                std::fs::rename(old.join(file), old.join(&name))?;
                self.catalog().connection().execute(
                    "UPDATE vehicle_photos SET file = ? WHERE vehicle_id = ? AND file = ?",
                    params![name, from, file],
                )?;
            }
        }
        self.catalog().merge_vehicles(from, into)?;
        if let Ok(entries) = std::fs::read_dir(&old) {
            for entry in entries.flatten() {
                let _ = std::fs::rename(entry.path(), new.join(entry.file_name()));
            }
        }
        let _ = std::fs::remove_dir(&old);
        Ok(())
    }

    /// Removes a vehicle that has no flights, with its photos.
    pub fn delete_vehicle(&self, vehicle_id: &str) -> Result<()> {
        self.catalog().delete_vehicle(vehicle_id)?;
        let _ = std::fs::remove_dir_all(self.vehicle_dir(vehicle_id));
        Ok(())
    }
}
