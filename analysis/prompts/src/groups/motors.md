## What to look for in this group

- Saturation: `DRV.MotorMax` at or near `MOT_PWM_MAX` (often 2000) means a motor has no thrust
  left and attitude control is lost on that side; `DRV.MotorMin` at the lowest output means no
  authority downwards (typical in fast descents or when the craft is overpowered).
- Imbalance: compare the means of `RCOU.C1` to `C4` in steady flight. One motor consistently
  higher than the rest is a weak motor, propeller or ESC, or weight on that arm.
  `DRV.MotorFB` and `DRV.MotorLR` far from zero: centre of gravity off to the front/back or
  left/right. `DRV.MotorYaw` far from zero: the craft fights a constant yaw torque (twisted
  motor mount or arm, wrong propeller).
  The derived motor metrics assume ArduPilot's quad X order (1 front right, 2 back left,
  3 front left, 4 back right). Check `FRAME_CLASS` and `FRAME_TYPE` and say so if it differs.
- Hover throttle: `CTUN.ThH` and the mean `CTUN.ThO` in hover. Below about 0.2 the craft is
  overpowered (hard to tune, hard to descend); above about 0.6 there is little margin.
- `DRV.MotorSpread` spikes: strong corrections. Give their times: the control specialist and
  the Analyzer match them with attitude errors.
- Outputs at 8 Hz cannot show fast motor oscillation. Say so if oscillation is suspected.
