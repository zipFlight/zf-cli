// SPDX-License-Identifier: AGPL-3.0-or-later
// A made-up analysis for the sample data, so that the panel can be worked on and shown without
// a model. Its citations are read from the same made-up signals the small plots draw, so they
// agree with them, as real ones are checked against the real log.

import type { AnalysisRecord, AnalysisSeries, AnalysisStage, Citation, GroupOutcome, Statement } from "./api";

/** The value of a metric at a time, for a flight of the given length. */
function signal(metric: string, t: number, duration: number): number {
  // Something works loose two thirds into the flight and shakes for a quarter of a minute.
  const from = Math.round(duration * 0.62);
  const shake = t >= from && t <= from + 14 ? Math.sin(((t - from) / 14) * Math.PI) : 0;
  switch (metric) {
    case "VIBE.VibeX": return 12 + 3 * Math.sin(t / 3.1) + 27 * shake;
    case "VIBE.VibeY": return 10 + 2.5 * Math.sin(t / 2.7 + 1) + 6 * shake;
    case "VIBE.VibeZ": return 14 + 3 * Math.sin(t / 3.7 + 2) + 9 * shake;
    case "DRV.RollErr": return 1.2 * Math.sin(t / 1.9) + 11 * shake * Math.sin(t * 2.4);
    case "DRV.PitchErr": return 1.0 * Math.sin(t / 2.3 + 1) + 3 * shake * Math.sin(t * 2.1);
    case "RCOU.C3": return 1490 + 35 * Math.sin(t / 4.3) + 150 * shake;
    case "DRV.MotorSpread": return 70 + 25 * Math.sin(t / 3.3) + 330 * shake;
    case "CTUN.ThO": return 0.33 + 0.03 * Math.sin(t / 5.1);
    case "BAT.Volt": return 8.2 - 1.9 * (t / Math.max(duration, 1)) ** 1.3 + 0.03 * Math.sin(t * 1.3);
    case "XKF4.SM": return 0.18 + 0.06 * Math.sin(t / 6.3);
    case "PM.Load": return 380 + 40 * Math.sin(t / 7.7);
    default: return Math.sin(t / 4);
  }
}

const round = (v: number) => Number(v.toPrecision(4));

function range(metric: string, start: number, end: number, duration: number): [number, number] {
  let low = Infinity;
  let high = -Infinity;
  for (let t = start; t <= end; t += 0.1) {
    const v = signal(metric, t, duration);
    low = Math.min(low, v);
    high = Math.max(high, v);
  }
  return [round(low), round(high)];
}

export function sampleSeries(metric: string, start: number, end: number, duration: number): AnalysisSeries {
  const steps = 120;
  const t_s: number[] = [];
  const min: number[] = [];
  const mean: number[] = [];
  const max: number[] = [];
  for (let i = 0; i < steps; i++) {
    const a = start + ((end - start) * i) / steps;
    const b = start + ((end - start) * (i + 1)) / steps;
    const [low, high] = range(metric, a, b, duration);
    t_s.push(Number(((a + b) / 2).toFixed(2)));
    min.push(low);
    max.push(high);
    mean.push(round(signal(metric, (a + b) / 2, duration)));
  }
  const unit = metric.startsWith("VIBE") ? "m/s/s" : metric.endsWith("Err") ? "deg" : metric === "BAT.Volt" ? "V" : metric.startsWith("RCOU") || metric === "DRV.MotorSpread" ? "PWM" : null;
  return { metric, unit, t_s, min, mean, max };
}

export const SAMPLE_STAGES: Omit<AnalysisStage, "state" | "note">[] = [
  { stage: "power", title: "Battery and power supply" },
  { stage: "vibration", title: "Vibration and inertial sensors" },
  { stage: "motors", title: "Motor outputs and thrust" },
  { stage: "control", title: "Attitude and rate control" },
  { stage: "estimation", title: "Position and attitude estimate" },
  { stage: "pilot", title: "Pilot input, radio link and flight modes" },
  { stage: "system", title: "Flight controller health and logging" },
  { stage: "config", title: "Configuration" },
  { stage: "analyzer", title: "Analyzer" },
];

export function sampleAnalysis(flightId: string, duration: number, id: string, created: string): AnalysisRecord {
  const from = Math.round(duration * 0.62);
  const to = from + 14;
  const calm: [number, number] = [Math.round(duration * 0.2), Math.round(duration * 0.5)];
  const metric = (name: string, a: number, b: number, unit?: string): Citation => {
    const [min, max] = range(name, a, b, duration);
    return { kind: "metric", metric: name, min, max, unit, start_s: a, end_s: b, checked: { ok: true, note: "the log agrees", min, max } };
  };
  const param = (name: string, value: number): Citation => ({ kind: "param", name, value, checked: { ok: true, note: "the log agrees" } });
  const vibe = metric("VIBE.VibeX", from, to, "m/s/s");
  const vibeBefore = metric("VIBE.VibeX", calm[0], calm[1], "m/s/s");
  const roll = metric("DRV.RollErr", from, to, "deg");
  const motor = metric("RCOU.C3", from, to, "PWM");
  const spread = metric("DRV.MotorSpread", from, to, "PWM");
  const throttle = metric("CTUN.ThO", from, to);
  const [zLow, zHigh] = range("VIBE.VibeZ", from, to, duration);
  const wrong: Citation = {
    kind: "metric", metric: "VIBE.VibeZ", min: 41, max: 58, unit: "m/s/s", start_s: from, end_s: to,
    checked: { ok: false, note: `the log has ${zLow} to ${zHigh} there`, min: zLow, max: zHigh },
  };
  const group = (id: string, title: string, status: "ok" | "anomalies", summary: string, findings: Statement[], extra: Partial<GroupOutcome["report"] & object> = {}): GroupOutcome => {
    const all = findings.flatMap((f) => f.citations);
    return {
      group: id, title, seconds: 21 + id.length * 3, error: null, repaired: false,
      citations: { total: all.length, confirmed: all.filter((c) => c.checked?.ok).length },
      report: { group: id, status, summary, findings, data_gaps: [], questions: [], ...extra },
    };
  };
  const quiet = (id: string, title: string, summary: string, c: Citation) =>
    group(id, title, "ok", summary, [{ statement: summary, citations: [c], severity: "info", confidence: "high" }]);
  const groups: GroupOutcome[] = [
    quiet("power", "Battery and power supply", "The battery discharged evenly and the board's supply was steady; nothing here explains a disturbance.", metric("BAT.Volt", from - 20, to + 20, "V")),
    group("vibration", "Vibration and inertial sensors", "anomalies",
      "Vibration on the X axis is above the acceptable level for a quarter of a minute late in the flight and low before and after.",
      [
        { statement: "Vibration on the X axis rises above 30 m/s/s for about 14 seconds.", citations: [vibe], severity: "medium", confidence: "high" },
        { statement: "Before that it was low for minutes, so the frame and the mounting are sound in general.", citations: [vibeBefore], severity: "info", confidence: "high" },
        { statement: "The Z axis exceeds 40 m/s/s in the same seconds.", citations: [wrong], severity: "medium", confidence: "medium" },
      ],
      { data_gaps: ["There is no fast sample of the IMU (INS_LOG_BAT_MASK is 0), so the frequency of the vibration cannot be found."], questions: ["motors: does one motor's output change in the same seconds?"] }),
    group("motors", "Motor outputs and thrust", "anomalies",
      "One motor works much harder than the others for the same quarter of a minute; otherwise the four are balanced.",
      [
        { statement: "Motor 3 rises well above its level in the rest of the flight.", citations: [motor], severity: "medium", confidence: "high" },
        { statement: "The difference between the motors more than triples in those seconds.", citations: [spread], severity: "medium", confidence: "high" },
      ]),
    group("control", "Attitude and rate control", "anomalies",
      "Roll swings around what is asked while the vibration lasts; tracking is good in the rest of the flight.",
      [{ statement: "Roll is up to 11 degrees from what is asked, swinging to both sides.", citations: [roll], severity: "high", confidence: "high" }]),
    quiet("estimation", "Position and attitude estimate", "The EKF agrees with the compass and the GPS throughout.", metric("XKF4.SM", 0, Math.round(duration), undefined)),
    quiet("pilot", "Pilot input, radio link and flight modes", "The throttle was steady while the disturbance lasted: it was not commanded.", throttle),
    quiet("system", "Flight controller health and logging", "Processor load is moderate and no loop ran long.", metric("PM.Load", 0, Math.round(duration), undefined)),
    group("config", "Configuration", "ok", "The filter settings are the defaults for a larger frame.", [
      { statement: "The gyro filter is at its default of 20 Hz and the harmonic notch is off.", citations: [param("INS_GYRO_FILTER", 20), param("INS_HNTCH_ENABLE", 0)], severity: "low", confidence: "medium" },
    ]),
  ];
  const report = {
    verdict: "problem_found" as const,
    headline: "Something on one arm worked loose late in the flight: it shook the frame for a quarter of a minute and the roll control fought it.",
    problem: [
      { statement: "For about 14 seconds the craft rolls up to 11 degrees away from what is asked, to both sides, without the pilot commanding it.", citations: [roll, throttle], severity: "high" as const, confidence: "high" as const },
    ],
    manifestation: [
      { statement: "Vibration on the X axis climbs from a low level to above the acceptable 30 m/s/s.", citations: [vibeBefore, vibe], severity: "medium" as const, confidence: "high" as const },
      { statement: "In the same seconds motor 3 is driven much harder than the other three.", citations: [motor, spread], severity: "medium" as const, confidence: "high" as const },
    ],
    root_cause: [
      { statement: "A mechanical fault on the arm of motor 3 (a loose propeller, motor screw or arm) is the likely cause: the vibration starts and ends abruptly, sits mostly on one axis, and one motor has to compensate.", citations: [vibe, motor], confidence: "medium" as const },
      { statement: "Tuning is unlikely to be the cause: tracking and vibration are good for minutes before, with the same settings.", citations: [vibeBefore], confidence: "medium" as const },
    ],
    previous_recommendation: { provided: false, outcome: "none" as const, statements: [] },
    recommendations: [
      {
        action: "Check the propeller, the motor screws and the arm of motor 3 (front left) for play, and tighten or replace what is loose.",
        kind: "hardware" as const, params: [], rationale: "The fault is on that arm and came on in flight; flying on risks losing the propeller.",
        verify: "VIBE.VibeX stays below 30 m/s/s for the whole flight and DRV.MotorSpread below 200.", citations: [motor],
      },
      {
        action: "For one flight, record a fast sample of the IMU.",
        kind: "logging" as const, params: [{ name: "INS_LOG_BAT_MASK", from: 0, to: 1 }],
        rationale: "With it the next analysis can find the frequency of any vibration that is left and set the notch filter for it.",
        verify: "The log has ISBH and ISBD messages.", citations: [param("INS_LOG_BAT_MASK", 0)],
      },
    ],
    other_findings: [
      { statement: "The gyro filter is at the default for larger frames, which blurs fast corrections on a small quad.", citations: [param("INS_GYRO_FILTER", 20)], severity: "low" as const, confidence: "medium" as const },
    ],
    data_gaps: ["Attitude is logged at 10 Hz, so oscillation faster than 5 Hz cannot be seen."],
  };
  const cited = [...report.problem, ...report.manifestation, ...report.root_cause, ...report.other_findings].flatMap((s) => s.citations)
    .concat(report.recommendations.flatMap((r) => r.citations));
  return {
    schema: "zipflight.analysis/1", id, flight_id: flightId, created_utc: created, status: "complete", seconds: 196,
    runner: { runner: "sample", version: null }, groups, report, error: null,
    citations: { total: cited.length, confirmed: cited.filter((c) => c.checked?.ok).length }, previous: null,
  };
}
