## What to look for in this group

- Tracking: `DRV.RollErr`, `DRV.PitchErr`, `DRV.YawErr` (wanted minus actual attitude). In good
  flight roll and pitch stay within a few degrees. Give the times and sizes of excursions, and
  whether the craft was asked to do something hard at that moment (large `ATT.DesRoll` or
  `ATT.DesPitch` change) or was disturbed while asked to stay level.
- Rates: `RATE.R` against `RATE.RDes` (and P, Y). The controller's outputs `RATE.ROut`,
  `POut`, `YOut` near plus or minus 1 mean it is asking for everything the motors have.
- PID terms (`PIDR`, `PIDP`, `PIDY`): an I term stuck at a large value means a constant
  disturbance (imbalance, trim); a D term much larger than P means noise is being amplified.
- `Dmod` below 1: the slew-rate limiter cut the gains because it saw fast oscillation that the
  8 Hz log itself cannot show. Treat it as direct evidence of oscillation at that time.
- `spectrum` of `RATE.R`, `RATE.P` or the errors: a slow oscillation (under 4 Hz at this
  logging rate) shows as a peak. Angle-loop oscillation is slow (about 1 to 3 Hz) and visible;
  rate-loop oscillation is fast and usually not visible here: say so.
- Report the gains (`ATC_RAT_*`, `ATC_ANG_*`, filters) as parameter citations where a finding
  concerns them. Whether they suit the frame is for the Analyzer and the config specialist.
