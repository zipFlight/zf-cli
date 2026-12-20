## What to look for in this group

Your digest has no metrics: it lists the parameters that differ from the firmware defaults
(`{value, default}`), and `flight.vehicle` describes the hardware as the owner entered it
(frame, components, notes). Use the `params` tool for anything else.

- Does the configuration fit the described hardware? Battery cell count against the voltage
  limits (`BATT_LOW_VOLT`, `BATT_CRT_VOLT`, `MOT_BAT_VOLT_MAX/MIN`, `BATT_ARM_VOLT`); a battery
  monitor set for current on hardware without a current sensor; motor protocol against the
  ESC; frame class and type.
- Tuning against the frame's size: propeller size and weight decide what gains and filters
  are plausible. Small, light quads (5 inch and below) usually need higher `INS_GYRO_FILTER`
  and `ATC_RAT_*_FLTD/FLTT`, `MOT_THST_EXPO` near 0.5 to 0.6 rather than the default for large
  propellers, and often lower rate gains than a default tuned for a larger craft. Report what
  is set; say which settings look untouched since the defaults and which look hand-tuned.
- Safety settings: failsafes switched off, arming checks reduced (`ARMING_CHECK` not 1),
  geofence, `FS_EKF_ACTION`, `FS_THR_ENABLE`. A disabled check that would have caught what
  the flight shows is a high-severity finding.
- Sensors in use: compass (`COMPASS_USE*`, external or internal, orientation), GPS type,
  EKF sources (`EK3_SRC1_*`).
- Logging settings that limit the analysis (`LOG_BITMASK`, `INS_LOG_BAT_MASK`).
- Cite parameters with kind `param`. Do not list every changed parameter: only those that
  are inconsistent, risky, or likely to explain a flight problem. At most eight findings.
- You judge settings, not the flight: say what a setting would cause, and put what must be
  confirmed in the log into `questions` for the group that can see it.
