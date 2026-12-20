## What to look for in this group

- `VIBE.VibeX/Y/Z`: below 15 m/s/s is good, up to 30 acceptable, above 30 a problem for
  altitude and position hold, above 60 serious. Which axis, when, and whether it follows
  throttle (`correlate` with `CTUN.ThO`) or appears at one moment (damage, something loose).
- `VIBE.Clip` rising: the accelerometer was driven past its range. Any rise in flight matters.
- Raw `IMU.Acc*` and `IMU.Gyr*`: their spread (`std`) per window shows noise growing or
  shrinking; a second IMU (`IMU[1]`) that disagrees with the first points at one sensor or
  its mounting rather than at the airframe.
- `spectrum` of a gyro axis during steady flight: a clear peak is a vibration source or an
  oscillation. Mind the logging rate: at 25 Hz nothing above 12 Hz is visible.
- Filters: `INS_GYRO_FILTER`, `INS_ACCEL_FILTER`, the harmonic notch (`INS_HNTCH_*`). A small,
  light quad with the notch off and default filters is a common finding; report the settings,
  the Analyzer judges them.
- If `INS_LOG_BAT_MASK` is 0 there is no high-rate sample of the IMU: say so in `data_gaps`,
  with the remedy (set it to log one IMU for a flight).
