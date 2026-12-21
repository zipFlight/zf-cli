## What to look for in this group

- Resting voltage against the cell count, and sag under load: voltage dropping when throttle
  (`CTUN.ThO`) rises. `BAT.Res` is the autopilot's own estimate of the battery's resistance.
- Voltage at the end of the flight and at each failsafe; whether a battery failsafe was due
  (compare with `BATT_LOW_VOLT`, `BATT_CRT_VOLT`, `BATT_CAPACITY`).
- `MOTB.LiftMax` falling and `MOTB.ThLimit` below 1: thrust lost to a sagging battery.
- `POWR.Vcc`: the flight controller's 5 V supply. Dips mean brown-out risk and noisy sensors.
- Current: check `BATT_MONITOR` and the vehicle's description before you trust `BAT.Curr` and
  `BAT.CurrTot`. A monitor set for current on hardware without a current sensor logs numbers
  that only follow the voltage; say so instead of using them. A current that does not follow
  throttle at all is a sign of this (use `correlate`).
