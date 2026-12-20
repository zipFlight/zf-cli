## What to look for in this group

- Innovation test ratios `XKF4.SV` (GPS velocity), `SP` (GPS position), `SH` (height), `SM`
  (compass): below 0.5 is healthy, above 0.8 is trouble, above 1 the EKF rejects that sensor.
  Which one is high tells which sensor the EKF distrusts. Compare both cores (`XKF4` and
  `XKF4[1]`): both high points at the sensor, one high at that core's IMU.
- Compass: `DRV.MagField` is the length of the measured field. On Earth it is about 250 to
  650 mGauss and ArduPilot's arming check accepts 185 to 875. A field far outside that, or
  one that moves with throttle (`correlate` with `CTUN.ThO`), means interference: wiring,
  the battery, a magnet near the compass. A steady offset points at something fixed to the
  frame or a bad calibration; a throttle-dependent one at motor current. Report the compass
  settings (`COMPASS_USE*`, `COMPASS_EXTERNAL`, `COMPASS_ORIENT`, `COMPASS_MOTCT`,
  `EK3_SRC1_YAW`).
- GPS: `GPS.NSats`, `GPS.HDop`, and the receiver's own accuracy in `GPA.HAcc`, `VAcc`,
  `SAcc`. Zero satellites, HDop of 99.99, or accuracy jumping mean the fix was lost. A
  `GPS error (code 2)` event is a GPS glitch declared by the EKF.
- Events: `EKF primary changed` (lane switch), `EKF check error`, `EKF failsafe`. Give each
  with its time, and say what the innovations were just before it (`metric_stats` over the
  ten seconds before).
- Height: `BARO.Alt` against `CTUN.Alt`; innovations `XKF3.IPD`, `IVD`.
- Do not conclude what caused an EKF event beyond what the sensors show. Name the sensor the
  EKF disagreed with and when; the Analyzer connects it with the other groups.
