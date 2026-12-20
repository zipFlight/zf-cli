## What to look for in this group

Your group answers one question for the others: was an event commanded, or did it happen to
the craft?

- Sticks: `RCIN.C1` roll, `C2` pitch, `C3` throttle, `C4` yaw (ArduPilot's default order; say
  so if `RCMAP_*` differs). Around each notable event, report whether the sticks moved first
  (`metric_series` over a few seconds before and after).
- Flight modes and who changed them: the events list has every mode change with its reason
  where logged. A mode changed by a failsafe is not the pilot's doing.
- Radio link: `RSSI.RXLQ` (link quality, percent) and `RSSI.RXRSSI`. Low link quality before a
  radio failsafe confirms it; a radio failsafe with a perfect link points at the receiver or
  its failsafe setting (`FS_THR_ENABLE`, `FS_THR_VALUE`).
- Arming and disarming: several arm cycles in one log are several flights; say which armed
  span the notable events fall into. A disarm in the air or a crash check are critical.
- Climb and descent: `CTUN.DCRt` (wanted) against `CTUN.CRt` (actual), `CTUN.DAlt` against
  `CTUN.Alt`: whether height followed what was asked.
- List every failsafe and error event with its time; other specialists refer to them.
