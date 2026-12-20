## What to look for in this group

- Loop timing: `PM.NLon` (long loops) against `PM.NL` (loops in the interval), `PM.MaxT`
  (longest loop, microseconds; the nominal loop is 1e6 / `SCHED_LOOP_RATE`), `PM.Load`
  (processor load, tenths of a percent). More than a few percent long loops, or load near
  100 percent, degrades control.
- `PM.InE` and `PM.ErC` rising: internal errors. Any rise matters; give its time.
- Supply and temperature of the board itself: `MCU.MVolt` with its min and max, `MCU.MTemp`,
  `POWR.Vcc`. A dip in `POWR.Vcc` at the time of a control problem is a lead for the Analyzer.
- Logging: `DSF.Dp` rising means log data was dropped (slow card): gaps in every other group's
  data at those times.
- What the log can show at all: the `logging_rates` in `flight` and `LOG_BITMASK`. Attitude
  and rate at 8 to 10 Hz cannot show oscillation above 4 to 5 Hz, which is where rate-loop
  oscillation and most vibration live. If that is the case, say so plainly in `data_gaps`
  with the remedy: fast attitude and PID logging in `LOG_BITMASK`, and a batch sample of the
  IMU (`INS_LOG_BAT_MASK`, `INS_LOG_BAT_OPT`) for one flight.
- Report as findings only what bears on the flight; a healthy board is one `info` finding.
